//! Static analysis of shell commands: what would this command line really do? Port of `shell/`.
//!
//! `analyse` parses the command, works out what it can (variables, substitutions, aliases, loops,
//! wrappers, scripts passed as strings) and returns the destructive actions it finds. Nothing is run.
pub mod code;
pub mod decode;
pub mod downloads;
pub mod git;
pub mod interp;
pub mod marks;
pub mod parser;
pub mod paths;
pub mod powershell;
pub mod programs;
pub mod python;
pub mod secrets;
pub mod tables;

use crate::models::Severity;
use crate::re::is_match;
use crate::rules::{kinds, Context};
use crate::state::SessionState;
use interp::{Change, Folder, Halt, Hit, Shell};
use paths::Paths;
use std::collections::HashMap;

#[derive(Debug, Default)]
pub struct Analysis {
    pub hits: Vec<Hit>,
    /// Arguments of every command that might read a file, with quoting and variables resolved.
    pub reads: String,
    /// False: the command could not be followed to the end.
    pub complete: bool,
    /// A bug or a limit of ours stopped it. What was found until then is kept.
    pub failed: bool,
    /// It only looks at files or the git history on this machine.
    pub read_only: bool,
    /// Files from the internet, after this command.
    pub downloads: Vec<String>,
    /// Those of them this command runs.
    pub ran_downloads: Vec<String>,
    /// Files a redirect would make new.
    pub created: Vec<String>,
    /// Deletes and overwrites, with the folders they could start from.
    pub changes: Vec<(Change, Vec<Folder>)>,
    /// (folder, file) that would be replaced.
    pub over: Vec<(Folder, String)>,
}

/// What this session knows from its earlier calls.
#[derive(Default)]
pub struct Known {
    /// Files from the internet.
    pub downloads: Vec<String>,
    /// (path, digest) of files that hold only the agent's own changes.
    pub own: Vec<(String, String)>,
    /// path -> digest of what the agent left there
    pub written: HashMap<String, String>,
}

pub fn analyse(command: &str, workspace: &str, cwd: &str, powershell: bool, known: &Known) -> Analysis {
    let mut shell = Shell::new(Paths::new(workspace, cwd), &known.downloads);
    shell.own = known.own.clone();
    shell.written = known.written.clone();
    // `--work-tree`, `GIT_DIR=`, `git config core.worktree`, or any of them put together from pieces.
    shell.git_here = is_match(re!(r"\A[\w\s./&;|=-]*\z"), command) && !is_match(re!(r"(?i)tree|git[_-]|config|alias|\binit\b"), command);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| shell.check(command, powershell)));
    let complete = match result {
        Ok(Ok(())) => true,
        // Bash refuses such a line. Trust that only when the text is simple enough to be sure of it.
        Ok(Err(Halt::Unterminated)) => !["<<", "$(", "`", "#", "${", "$'", "\n"].iter().any(|t| command.contains(t)),
        Ok(Err(Halt::TooComplex)) => {
            shell.hit(Severity::High, "Too tangled to check: the command nests or repeats far more than normal ones do");
            false
        }
        Err(_) => false,
    };
    let last = shell.downloads.len().saturating_sub(downloads::MAX_KEPT);
    Analysis {
        reads: shell.cred_text.join("\n"),
        complete,
        failed: result.is_err(),
        read_only: complete && shell.ran > 0 && !shell.acts,
        downloads: shell.downloads.into_iter().skip(last).collect(),
        ran_downloads: shell.hits.iter().filter(|h| !h.path.is_empty()).map(|h| h.path.clone()).collect(),
        hits: shell.hits,
        created: shell.created,
        changes: shell.changes,
        over: shell.over,
    }
}

/// What a database tool would destroy by running `text`.
pub fn analyse_sql(text: &str, workspace: &str, cwd: &str) -> Vec<Hit> {
    let mut shell = Shell::new(Paths::new(workspace, cwd), &[]);
    programs::sql_rules(&mut shell, text, true);
    shell.hits
}

/// Keep the list of files this session fetched from the internet.
pub fn remember_downloads(ctx: &Context, state: &mut SessionState) {
    if kinds::is_shell(ctx.call) {
        let found = ctx.shell();
        if !found.failed {
            state.downloads = found.downloads.clone();
        }
    } else if ctx.call.tool == "Write" && !state.downloads.is_empty() {
        // the agent's own text replaces the file
        let paths = ctx.shell_paths();
        if let Some(named) = kinds::target_path(ctx.call).and_then(|p| paths.resolve(p, Some(&paths.cwd))) {
            state.downloads.retain(|p| if paths.windows { p.to_lowercase() != named.to_lowercase() } else { *p != named });
        }
    }
}
