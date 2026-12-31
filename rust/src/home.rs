//! Where RogueStop keeps its files, and which folders count as the project. Port of the path helpers in `audit.py`.

use std::path::{Component, Path, PathBuf};

pub fn user_home() -> PathBuf {
    std::env::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

pub fn env_set(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// `os.path.realpath`: resolves links as far as the path exists, and never fails.
pub fn real(path: &Path) -> PathBuf {
    resolve(path, 40)
}

fn resolve(path: &Path, links: usize) -> PathBuf {
    let full = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut clean = PathBuf::new();
    for part in full.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            other => clean.push(other),
        }
        // Resolve as we go, so that `..` after a link leaves the link's target, as Python does.
        if let Ok(resolved) = dunce::canonicalize(&clean) {
            clean = resolved;
        } else if let Some(target) = std::fs::read_link(&clean).ok().filter(|_| links > 0) {
            // A link to something that isn't there yet: writing through it makes the target.
            clean = resolve(&clean.parent().unwrap_or(Path::new("/")).join(target), links - 1);
        }
    }
    clean
}

/// Where state and the audit log live. Falls back to the pre-rename ~/.agentguard if that is all there is.
pub fn home() -> PathBuf {
    if let Some(set) = env_set("ROGUESTOP_HOME").or_else(|| env_set("AGENTGUARD_HOME")) {
        return set.into();
    }
    let new = user_home().join(".roguestop");
    let legacy = user_home().join(".agentguard");
    if legacy.is_dir() && !new.exists() { legacy } else { new }
}

/// True if a path is inside the project that `cwd` is in, where a cloned repository could have supplied it.
pub fn in_project(path: &Path, cwd: &Path) -> bool {
    let (target, folder) = (real(path), real(cwd));
    let top = folder.ancestors().find(|p| p.join(".git").exists()).unwrap_or(&folder);
    if real(&user_home()).starts_with(top) {
        return false; // the home folder itself, not a project
    }
    target.starts_with(top)
}

/// False if ROGUESTOP_HOME points into the project, so approvals and policies in it can't be taken as the user's.
pub fn home_is_users(cwd: &Path) -> bool {
    real(&home()) == real(&user_home().join(".roguestop")) || !in_project(&home(), cwd)
}

/// Create a RogueStop folder that only the user can open.
pub fn ensure_home(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        ensure_home(parent)?;
    }
    #[allow(unused_mut)] // Windows sets no mode
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    match builder.create(path) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(e),
        _ => Ok(()),
    }
}

/// Open a file for writing so that only the user can read it, tightening one made by an older version.
pub fn private(path: &Path, options: &mut std::fs::OpenOptions) -> std::io::Result<std::fs::File> {
    options.create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    // A pipe here must not hang the hook.
    if std::fs::metadata(path).is_ok_and(|m| !m.is_file()) {
        return Err(std::io::Error::other(format!("{} is not a file", path.display())));
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if file.metadata()?.permissions().mode() & 0o077 != 0 {
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
    }
    Ok(file)
}

/// Hold the lock file next to `path`. After a short wait, or if locking is impossible, go on without it.
/// Interoperates with 0.5.1: flock on Unix, a byte-range lock on Windows. Dropping the file releases it.
pub fn lock(path: &Path) -> Option<std::fs::File> {
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    let file = private(Path::new(&name), std::fs::OpenOptions::new().append(true).read(true)).ok()?;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while let Err(std::fs::TryLockError::WouldBlock) = file.try_lock() {
        if std::time::Instant::now() > until {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    Some(file)
}
