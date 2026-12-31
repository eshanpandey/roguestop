//! Where copies are kept and how they are taken.
//!
//! `<home>/copies/<project>/snaps/<id>.jsonl` lists a project's files at one moment: a header line, then
//! one line per entry. Contents are in `packs/<id>.pack`, one new pack per copy holding only what had not
//! been copied before. One file per copy, not one per project file, so that Windows scans one new file.

use super::walk::{self, Found, Kind};
use super::Limits;
use crate::home;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;

/// Where a file's contents are.
#[derive(Clone, Debug)]
pub struct Blob {
    pub hash: String,
    pub pack: String,
    pub offset: u64,
    pub stored: u64,
    pub packed: bool,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub found: Found,
    pub blob: Option<Blob>,
}

#[derive(Clone, Debug, Default)]
pub struct Header {
    pub id: String,
    /// Milliseconds since 1970.
    pub time: u64,
    pub reason: String,
    pub session: String,
    pub files: u64,
    pub bytes: u64,
    pub new_files: u64,
    pub new_bytes: u64,
    /// The entries are those of this earlier copy: nothing had changed.
    pub same_as: String,
    /// Why this copy does not hold everything. Empty when it does.
    pub missing: Vec<String>,
    /// The project had more files than are copied, so what is not listed says nothing.
    pub cut: bool,
    /// Folders not copied because what is in them can be made again.
    pub left_out: Vec<String>,
}

impl Header {
    pub fn to_json(&self) -> Value {
        json!({"id": self.id, "time": self.time, "reason": self.reason, "session": self.session, "files": self.files,
               "bytes": self.bytes, "new_files": self.new_files, "new_bytes": self.new_bytes, "same_as": self.same_as,
               "missing": self.missing, "cut": self.cut,
               "left_out": self.left_out})
    }

    fn from_json(v: &Value) -> Option<Header> {
        let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        let number = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or_default();
        let list = |k: &str| v.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
        Some(Header {
            left_out: list("left_out"),
            id: v.get("id")?.as_str()?.to_string(),
            time: number("time"),
            reason: text("reason"),
            session: text("session"),
            files: number("files"),
            bytes: number("bytes"),
            new_files: number("new_files"),
            new_bytes: number("new_bytes"),
            same_as: text("same_as"),
            cut: v.get("cut").and_then(Value::as_bool).unwrap_or_default(),
            missing: list("missing"),
        })
    }
}

pub struct Store {
    pub root: PathBuf,
    pub dir: PathBuf,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Ids and pack names come from files a person can edit; they must not be able to name another folder.
pub fn plain_name(name: &str) -> bool {
    !name.is_empty() && name.len() < 64 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// A path from a list must stay inside the project.
pub fn inside(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\0')
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
        && Path::new(path).components().all(|c| matches!(c, std::path::Component::Normal(_)))
}

pub fn copies_dir() -> PathBuf {
    home::home().join("copies")
}

impl Store {
    pub fn open(root: &Path) -> Store {
        let key = hex(&Sha256::digest(root.as_os_str().as_encoded_bytes())[..8]);
        Store { root: root.to_path_buf(), dir: copies_dir().join(key) }
    }

    pub fn create(&self) -> std::io::Result<()> {
        home::ensure_home(&self.dir.join("snaps"))?;
        home::ensure_home(&self.dir.join("packs"))?;
        home::private(&self.dir.join("project"), std::fs::OpenOptions::new().write(true).truncate(true))?
            .write_all(self.root.to_string_lossy().as_bytes())
    }

    /// Held while a copy is taken, restored or deleted. Unlike `home::lock` it waits as long as it takes.
    pub fn lock(&self) -> std::io::Result<std::fs::File> {
        let file = home::private(&self.dir.join("lock"), std::fs::OpenOptions::new().read(true).append(true))?;
        file.lock()?;
        Ok(file)
    }

    fn snap_path(&self, id: &str) -> PathBuf {
        self.dir.join("snaps").join(format!("{id}.jsonl"))
    }

    pub fn pack_path(&self, name: &str) -> PathBuf {
        self.dir.join("packs").join(format!("{name}.pack"))
    }

    /// Newest last.
    pub fn headers(&self) -> Vec<Header> {
        let Ok(files) = std::fs::read_dir(self.dir.join("snaps")) else { return vec![] };
        let mut all: Vec<Header> = files.flatten().filter_map(|f| {
            let path = f.path();
            if path.extension().is_none_or(|e| e != "jsonl") {
                return None;
            }
            let mut first = String::new();
            std::io::BufReader::new(std::fs::File::open(path).ok()?).read_line(&mut first).ok()?;
            Header::from_json(&serde_json::from_str(&first).ok()?).filter(|h| plain_name(&h.id))
        }).collect();
        all.sort_by(|a, b| a.id.cmp(&b.id));
        all
    }

    pub fn entries(&self, header: &Header) -> std::io::Result<Vec<Entry>> {
        let id = if header.same_as.is_empty() { &header.id } else { &header.same_as };
        if !plain_name(id) {
            return Err(std::io::Error::other("bad copy id"));
        }
        let mut lines = std::io::BufReader::new(std::fs::File::open(self.snap_path(id))?).lines();
        lines.next();
        let mut all = vec![];
        for line in lines {
            let entry = parse_entry(&line?).ok_or_else(|| std::io::Error::other(format!("copy {id} is damaged")))?;
            all.push(entry);
        }
        Ok(all)
    }

    /// The contents of one file, checked against what was copied.
    pub fn read(&self, blob: &Blob) -> std::io::Result<Vec<u8>> {
        let bad = || std::io::Error::other("the saved copy of this file is damaged");
        if !plain_name(&blob.pack) {
            return Err(bad());
        }
        let mut pack = std::fs::File::open(self.pack_path(&blob.pack))?;
        if blob.offset.saturating_add(blob.stored) > pack.metadata()?.len() {
            return Err(bad());
        }
        pack.seek(SeekFrom::Start(blob.offset))?;
        let mut data = vec![0; blob.stored as usize];
        pack.read_exact(&mut data)?;
        if blob.packed {
            data = lz4_flex::decompress_size_prepended(&data).map_err(|_| bad())?;
        }
        if hex(&Sha256::digest(&data)) != blob.hash {
            return Err(bad());
        }
        Ok(data)
    }

    fn write_snap(&self, header: &Header, entries: &[Entry]) -> std::io::Result<()> {
        let temporary = self.dir.join("snaps").join(format!("{}.part", header.id));
        let file = home::private(&temporary, std::fs::OpenOptions::new().write(true).truncate(true))?;
        let mut out = std::io::BufWriter::new(file);
        writeln!(out, "{}", header.to_json())?;
        for entry in entries {
            let f = &entry.found;
            let blob = entry.blob.as_ref().map(|b| json!([b.hash, b.pack, b.offset, b.stored, u8::from(b.packed)]));
            writeln!(out, "{}", json!([f.path, f.kind.letter(), f.size, f.mtime, f.ctime, f.inode, f.mode, f.note, blob]))?;
        }
        out.into_inner().map_err(std::io::IntoInnerError::into_error)?.sync_data()?;
        std::fs::rename(temporary, self.snap_path(&header.id))
    }

    fn new_id(&self, time: u64) -> String {
        let mut n = 0;
        loop {
            let id = format!("{time:013}-{n}");
            if !self.snap_path(&id).exists() {
                return id;
            }
            n += 1;
        }
    }

    /// Copy the project as it is now. The caller holds the lock.
    pub fn take(&self, reason: &str, session: &str, limits: &Limits) -> std::io::Result<Header> {
        let time = now_ms();
        let mut header = Header { id: self.new_id(time), time, reason: reason.into(), session: session.into(), ..Header::default() };
        let previous = self.headers().pop();
        // A damaged earlier list only means copying everything again.
        let old = previous.as_ref().and_then(|h| self.entries(h).ok()).unwrap_or_default();
        let by_path: HashMap<&str, &Entry> = old.iter().map(|e| (e.found.path.as_str(), e)).collect();
        let by_hash: HashMap<&str, &Blob> = old.iter().filter_map(|e| e.blob.as_ref()).map(|b| (b.hash.as_str(), b)).collect();
        // A file written within the clock's grain of the last copy can change again without its time moving.
        let racy = previous.as_ref().map_or(i64::MAX, |h| (h.time as i64 - 2000).saturating_mul(1_000_000));

        let (found, full) = walk::walk(&self.root, &home::real(&home::home()), limits.max_files);
        let mut entries: Vec<Entry> = found.into_iter().map(|found| Entry { found, blob: None }).collect();
        let mut wanted = vec![];
        let mut total = 0;
        for (i, entry) in entries.iter_mut().enumerate() {
            let f = &entry.found;
            if f.kind != Kind::File {
                continue;
            }
            if f.size > limits.max_file {
                (entry.found.kind, entry.found.note) = (Kind::Unread, format!("larger than {}", super::size(limits.max_file)));
            } else if total + f.size > limits.max_total {
                (entry.found.kind, entry.found.note) = (Kind::Unread, format!("the project is larger than {}", super::size(limits.max_total)));
            } else {
                total += f.size;
                let same = by_path.get(f.path.as_str()).filter(|old| {
                    let o = &old.found;
                    o.kind == Kind::File && (o.size, o.mtime, o.ctime, o.inode) == (f.size, f.mtime, f.ctime, f.inode) && f.mtime < racy
                });
                match same.and_then(|old| old.blob.clone()) {
                    Some(blob) => entry.blob = Some(blob),
                    None => wanted.push(i),
                }
            }
        }

        let pack = Mutex::new((None::<std::fs::File>, 0_u64, HashMap::<String, Blob>::new()));
        let failed = Mutex::new(None::<std::io::Error>);
        let next = AtomicUsize::new(0);
        let (new_files, new_bytes) = (AtomicU64::new(0), AtomicU64::new(0));
        let results: Vec<Mutex<Option<Result<Blob, String>>>> = wanted.iter().map(|_| Mutex::new(None)).collect();
        std::thread::scope(|scope| {
            for _ in 0..walk::threads() {
                scope.spawn(|| loop {
                    let n = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&i) = wanted.get(n) else { break };
                    let f = &entries[i].found;
                    let data = match read_file(&self.root.join(&f.path), limits.max_file) {
                        Ok(data) => data,
                        Err(e) => {
                            *results[n].lock().unwrap() = Some(Err(e.to_string()));
                            continue;
                        }
                    };
                    let hash = hex(&Sha256::digest(&data));
                    if let Some(&blob) = by_hash.get(hash.as_str()) {
                        *results[n].lock().unwrap() = Some(Ok(blob.clone()));
                        continue;
                    }
                    let small = lz4_flex::compress_prepend_size(&data);
                    let packed = small.len() < data.len();
                    let bytes = if packed { &small } else { &data };
                    let mut pack = pack.lock().unwrap();
                    if let Some(blob) = pack.2.get(&hash) {
                        *results[n].lock().unwrap() = Some(Ok(blob.clone()));
                        continue;
                    }
                    let written = (|| {
                        if pack.0.is_none() {
                            pack.0 = Some(home::private(&self.pack_path(&header.id), std::fs::OpenOptions::new().write(true).truncate(true))?);
                        }
                        pack.0.as_mut().expect("just opened").write_all(bytes)
                    })();
                    if let Err(e) = written {
                        // Out of space or the like: no copy at all is better than one that says it has files it lost.
                        *failed.lock().unwrap() = Some(e);
                        next.store(usize::MAX / 2, Ordering::Relaxed);
                        break;
                    }
                    let blob = Blob { hash: hash.clone(), pack: header.id.clone(), offset: pack.1, stored: bytes.len() as u64, packed };
                    pack.1 += bytes.len() as u64;
                    pack.2.insert(hash, blob.clone());
                    new_files.fetch_add(1, Ordering::Relaxed);
                    new_bytes.fetch_add(bytes.len() as u64, Ordering::Relaxed);
                    *results[n].lock().unwrap() = Some(Ok(blob));
                });
            }
        });
        let pack = pack.into_inner().unwrap().0;
        if let Some(e) = failed.into_inner().unwrap() {
            drop(pack);
            let _ = std::fs::remove_file(self.pack_path(&header.id));
            return Err(e);
        }
        if let Some(pack) = pack {
            pack.sync_data()?;
        }
        for (&i, result) in wanted.iter().zip(results) {
            match result.into_inner().unwrap() {
                Some(Ok(blob)) => entries[i].blob = Some(blob),
                other => {
                    entries[i].found.kind = Kind::Unread;
                    entries[i].found.note = other.and_then(Result::err).unwrap_or_else(|| "not read".into());
                }
            }
        }

        for e in &entries {
            if matches!(e.found.kind, Kind::File | Kind::Link) {
                header.files += 1;
                header.bytes += e.found.size;
            }
        }
        header.new_files = new_files.into_inner();
        header.new_bytes = new_bytes.into_inner();
        header.cut = full;
        header.left_out = entries.iter().filter(|e| e.found.kind == Kind::LeftOut).take(50).map(|e| e.found.path.clone()).collect();
        header.missing = missing(&entries, full, limits);
        header.missing.extend(databases_in_use(&entries));
        let unchanged = old.len() == entries.len() && old.iter().zip(&entries).all(|(a, b)| same_entry(a, b));
        if let (true, Some(previous)) = (unchanged, previous) {
            header.same_as = if previous.same_as.is_empty() { previous.id } else { previous.same_as };
            self.write_snap(&header, &[])?;
        } else {
            self.write_snap(&header, &entries)?;
        }
        Ok(header)
    }

    /// Delete old copies, then contents that no remaining copy uses. The newest copy and the one from
    /// before the latest task always stay, even over the size limit.
    /// The caller holds the lock.
    pub fn prune(&self, limits: &Limits) {
        let mut headers = self.headers();
        let oldest = now_ms().saturating_sub(limits.keep_days.saturating_mul(86_400_000));
        let newest = headers.pop().map(|h| h.id);
        headers = self.headers();
        let task = headers.iter().rev().find(|h| matches!(h.reason.as_str(), "prompt" | "manual")).map(|h| h.id.clone());
        // So do those the latest list can still undo from, which an undo's own copy must not push out.
        let listed = std::fs::read_dir(&self.dir).into_iter().flatten().flatten().map(|f| f.path())
            .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("list-")))
            .max().and_then(|p| super::list::List::load(self, p.file_stem()?.to_str()?.strip_prefix("list-")?));
        let listed: HashSet<String> = listed.into_iter().flat_map(|l| l.lines.into_iter().map(|line| line.copy)).collect();
        let stays = |h: &Header| Some(&h.id) == newest.as_ref() || Some(&h.id) == task.as_ref() || listed.contains(&h.id);
        let mut keep: Vec<Header> = headers.into_iter().filter(|h| h.time >= oldest || stays(h)).collect();
        loop {
            self.drop_all_but(&keep);
            if self.used() <= limits.max_store {
                break;
            }
            let Some(go) = keep.iter().position(|h| !stays(h)) else { break };
            keep.remove(go);
        }
    }

    pub fn drop_all_but(&self, keep: &[Header]) {
        let ids: HashSet<&str> = keep.iter().map(|h| h.id.as_str()).collect();
        // A kept copy that found nothing new takes its list from an earlier one. Before that one goes,
        // the list moves to the first copy that uses it, and the others point there.
        let mut moved: HashMap<String, String> = HashMap::new();
        for header in keep.iter().filter(|h| !h.same_as.is_empty() && !ids.contains(h.same_as.as_str())) {
            let mut header = header.clone();
            let source = header.same_as.clone();
            let written = match moved.get(&source) {
                Some(to) => {
                    header.same_as.clone_from(to);
                    self.write_snap(&header, &[])
                }
                None => self.entries(&header).and_then(|entries| {
                    header.same_as.clear();
                    self.write_snap(&header, &entries)?;
                    moved.insert(source, header.id.clone());
                    Ok(())
                }),
            };
            // Better to keep everything than to lose a list.
            if written.is_err() {
                return;
            }
        }
        let mut dropped: HashMap<(String, u64), u64> = HashMap::new();
        for header in self.headers() {
            if !ids.contains(header.id.as_str()) {
                if header.same_as.is_empty() {
                    let blobs = self.entries(&header).unwrap_or_default().into_iter().filter_map(|e| e.blob);
                    dropped.extend(blobs.map(|b| ((b.pack, b.offset), b.stored)));
                }
                let _ = std::fs::remove_file(self.snap_path(&header.id));
            }
        }
        for file in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = file.file_name();
            let listed = name.to_str().and_then(|n| n.strip_prefix("list-")?.strip_suffix(".json"));
            if listed.is_some_and(|id| !ids.contains(id)) {
                let _ = std::fs::remove_file(file.path());
            }
        }
        let keep: Vec<Header> = self.headers();
        let mut packs = HashSet::new();
        let mut unreadable = false;
        for header in &keep {
            match self.entries(header) {
                Ok(entries) => {
                    for blob in entries.into_iter().filter_map(|e| e.blob) {
                        dropped.remove(&(blob.pack.clone(), blob.offset));
                        packs.insert(blob.pack);
                    }
                }
                Err(_) => unreadable = true,
            }
        }
        // A list that can't be read may need any pack.
        if unreadable {
            return;
        }
        // A pack stays while any of it is used. What only deleted copies used is overwritten, so that
        // an old password or key does not outlive the copies that held it.
        for ((pack, offset), stored) in dropped {
            if packs.contains(&pack) && plain_name(&pack) {
                let _ = std::fs::OpenOptions::new().write(true).open(self.pack_path(&pack)).and_then(|mut f| {
                    f.seek(SeekFrom::Start(offset))?;
                    std::io::copy(&mut std::io::repeat(0).take(stored), &mut f)
                });
            }
        }
        let Ok(files) = std::fs::read_dir(self.dir.join("packs")) else { return };
        for file in files.flatten() {
            let path = file.path();
            if !path.file_stem().and_then(|s| s.to_str()).is_some_and(|s| packs.contains(s)) {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    /// Bytes on disk.
    pub fn used(&self) -> u64 {
        ["snaps", "packs"].iter().filter_map(|d| std::fs::read_dir(self.dir.join(d)).ok()).flat_map(Iterator::flatten)
            .filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum()
    }
}

fn read_file(path: &Path, max: u64) -> std::io::Result<Vec<u8>> {
    // The entry may have become a link or a pipe since it was listed.
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Err(std::io::Error::other("changed while it was being copied"));
    }
    for _ in 0..3 {
        let before = walk::stat(String::new(), Kind::File, &std::fs::symlink_metadata(path)?);
        let mut data = vec![];
        std::fs::File::open(path)?.take(max + 1).read_to_end(&mut data)?;
        if data.len() as u64 > max {
            return Err(std::io::Error::other("grew while it was being copied"));
        }
        let after = walk::stat(String::new(), Kind::File, &std::fs::symlink_metadata(path)?);
        if (before.size, before.mtime, before.ctime) == (after.size, after.mtime, after.ctime) && data.len() as u64 == after.size {
            return Ok(data);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Err(std::io::Error::other("kept changing while it was being copied"))
}

/// A database with an open journal is copied a piece at a time, and the pieces may not fit together.
fn databases_in_use(entries: &[Entry]) -> Vec<String> {
    let by_path: HashSet<&str> = entries.iter().filter(|e| e.found.size > 0).map(|e| e.found.path.as_str()).collect();
    entries.iter().map(|e| e.found.path.as_str())
        .filter(|p| ["-journal", "-wal"].iter().any(|end| by_path.contains(format!("{p}{end}").as_str())))
        .take(10)
        .map(|p| format!("{p}: the database was in use, so its copy may not open"))
        .collect()
}

fn same_entry(a: &Entry, b: &Entry) -> bool {
    let (x, y) = (&a.found, &b.found);
    x.path == y.path && x.kind == y.kind && x.note == y.note && x.mode == y.mode
        && a.blob.as_ref().map(|b| &b.hash) == b.blob.as_ref().map(|b| &b.hash)
        // A folder's times move whenever something is added or removed in it, which the entries show.
        && (x.kind == Kind::Folder || (x.size, x.mtime, x.ctime, x.inode) == (y.size, y.mtime, y.ctime, y.inode))
}

fn missing(entries: &[Entry], full: bool, limits: &Limits) -> Vec<String> {
    let mut all = vec![];
    if full {
        all.push(format!("the project has more than {} files, so most of it was not copied", limits.max_files));
    }
    let unread: Vec<&Found> = entries.iter().map(|e| &e.found).filter(|f| f.kind == Kind::Unread).collect();
    all.extend(unread.iter().take(20).map(|f| format!("{}: {}", if f.path.is_empty() { "." } else { &f.path }, f.note)));
    if unread.len() > 20 {
        all.push(format!("and {} more", unread.len() - 20));
    }
    all
}

fn parse_entry(line: &str) -> Option<Entry> {
    let v: Value = serde_json::from_str(line).ok()?;
    let v = v.as_array()?;
    let number = |i: usize| v.get(i)?.as_u64();
    let signed = |i: usize| v.get(i)?.as_i64();
    let mut found = Found::new(v.first()?.as_str()?.to_string(), Kind::from_letter(v.get(1)?.as_str()?)?);
    (found.size, found.mtime, found.ctime) = (number(2)?, signed(3)?, signed(4)?);
    (found.inode, found.mode) = (number(5)?, number(6)? as u32);
    found.note = v.get(7)?.as_str()?.to_string();
    let blob = match v.get(8)? {
        Value::Null => None,
        b => Some(Blob {
            hash: b.get(0)?.as_str()?.into(),
            pack: b.get(1)?.as_str()?.into(),
            offset: b.get(2)?.as_u64()?,
            stored: b.get(3)?.as_u64()?,
            packed: b.get(4)?.as_u64()? == 1,
        }),
    };
    Some(Entry { found, blob })
}
