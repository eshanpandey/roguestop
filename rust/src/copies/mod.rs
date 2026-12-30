//! Automatic copies of the project, so that files can be got back whatever deleted or changed them.
//!
//! A copy is taken when the user sends a prompt, before the agent acts, and again when it stops. Unlike
//! `undo/`, which reads a command and copies what it expects to lose, nothing here has to be guessed.

mod gitrefs;
pub mod hook;
pub mod list;
pub mod restore;
pub mod saved;
pub mod store;
pub mod walk;

use crate::home;
use std::path::{Path, PathBuf};
use store::{Header, Store};

#[derive(Clone, Debug)]
pub struct Limits {
    /// Bytes of one file.
    pub max_file: u64,
    /// Bytes of all the files of a project.
    pub max_total: u64,
    pub max_files: usize,
    /// Bytes the copies of one project may take on disk.
    pub max_store: u64,
    pub keep_days: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_file: 100 << 20, max_total: 5 << 30, max_files: 200_000, max_store: 5 << 30, keep_days: 7 }
    }
}

impl Limits {
    /// The defaults, changed by the environment. For tests and unusual projects.
    pub fn from_env() -> Limits {
        let get = |name: &str, or: u64| home::env_set(name).and_then(|v| v.trim().parse().ok()).unwrap_or(or);
        let d = Limits::default();
        Limits {
            max_file: get("ROGUESTOP_COPY_MAX_FILE", d.max_file),
            max_total: get("ROGUESTOP_COPY_MAX_TOTAL", d.max_total),
            max_files: get("ROGUESTOP_COPY_MAX_FILES", d.max_files as u64) as usize,
            max_store: get("ROGUESTOP_COPY_MAX_STORE", d.max_store),
            keep_days: get("ROGUESTOP_COPY_KEEP_DAYS", d.keep_days),
        }
    }
}

pub fn size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / f64::from(1 << 30)),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / f64::from(1 << 20)),
        b if b >= 1 << 10 => format!("{:.1} KB", b as f64 / 1024.0),
        b => format!("{b} bytes"),
    }
}

/// The folder to copy: the one named, else the one Claude Code was started in, else the git work tree
/// around `cwd`, else `cwd`. A home folder or a drive root is never a project.
pub fn project(named: Option<&str>, cwd: &Path) -> Result<PathBuf, String> {
    let chosen = named.map(String::from).or_else(|| home::env_set("CLAUDE_PROJECT_DIR"));
    let user = home::real(&home::user_home());
    let root = match chosen {
        Some(folder) => home::real(&cwd.join(folder)),
        None => {
            let here = home::real(cwd);
            here.ancestors().take_while(|p| !user.starts_with(p)).find(|p| p.join(".git").exists()).unwrap_or(&here).to_path_buf()
        }
    };
    // A deleted project can still be listed and restored.
    if !root.is_dir() && !Store::open(&root).dir.join("snaps").is_dir() {
        return Err(format!("{} is not a folder", root.display()));
    }
    if root.parent().is_none() || user.starts_with(&root) {
        return Err(format!("{} is your home folder or a whole drive, not a project, so it is not copied", root.display()));
    }
    if root.starts_with(home::real(&home::home())) {
        return Err("RogueStop's own folder is not copied".into());
    }
    Ok(root)
}

/// Take a copy now and delete what is too old.
pub fn take(root: &Path, reason: &str, session: &str, limits: &Limits) -> std::io::Result<Header> {
    if !root.is_dir() {
        return Err(std::io::Error::other(format!("{} is not a folder", root.display())));
    }
    let store = Store::open(root);
    store.create()?;
    let _lock = store.lock()?;
    let header = store.take(reason, session, limits)?;
    store.prune(limits);
    Ok(header)
}
