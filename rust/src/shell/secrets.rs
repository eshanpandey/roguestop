//! Which files hold secrets, which commands print them, and what a program's output inherits from them.
//! Port of the first half of `shell/secrets.py`.
//!
//! What a secret file or command would print is unknown, so its text is one mark, KEY or TOKEN (see
//! marks.rs). The marks travel through pipes, variables and copies like any other text. The rules for a
//! mark that reaches a program which sends it away are WORKLIST.md, item W5a.

use super::interp::{Env, Shell};
use super::marks::{plain, KEY, TOKEN};
use super::tables::{Names, Pattern};
use crate::re::{is_match, Regex};

fn not_secret() -> &'static Regex {
    re!(concat!(
        r"(?i)\.pub\n?\z|/\.ssh/(?:config|known_hosts[\w.]*|authorized_keys)\n?\z|\.env\.(?:[\w-]+\.)*(?:example|sample|template|dist|defaults?|schema)\n?\z",
        r"|(?:^|[/_.-])(?:ca|cert|certs?|chain|fullchain|public|pub|root|bundle|cacert)[\w-]*\.(?:pem|key)\n?\z"
    ))
}

pub fn is_secret(path: &str) -> bool {
    let secret: &Regex = re!(concat!(
        r"(?i)(?:^|/)(?:\.env(?:\.[\w-]+)*\n?\z|\.envrc\n?\z",
        r"|\.(?:ssh|aws|gnupg|azure|password-store|electrum|kube)(?:/|\n?\z)",
        r"|\.docker/config\.json\n?\z|\.config/(?:gh/hosts\.yml|gcloud|op|rclone)(?:/|\n?\z)|\.terraform\.d/credentials|\.cargo/credentials",
        r"|\.(?:netrc|git-credentials|pypirc|npmrc|pgpass|my\.cnf|vault-token|boto|s3cfg)\n?\z",
        r"|\.claude/\.credentials\.json\n?\z|\.codex/auth\.json\n?\z|\.gemini/oauth_creds\.json\n?\z",
        r"|id_(?:rsa|dsa|ecdsa|ed25519)(?:_sk)?\n?\z",
        r"|(?:google-chrome|chrome|chromium|brave[^/]{0,20}|microsoft edge|firefox|safari)/.{0,200}(?:login data|web data|cookies|logins\.json|key4\.db|cookies\.sqlite)\n?\z",
        r"|\.(?:roguestop|agentguard)(?:/undo(?:/|\n?\z)|/?\n?\z)",
        r"|cookies\.binarycookies\n?\z|keychains(?:/|\n?\z)|wallet\.dat\n?\z|solana/id\.json\n?\z",
        r"|(?:credentials|secrets?|service[-_]account[\w-]*|client_secret[\w.-]*)\.(?:json|ya?ml|toml|txt|ini)\n?\z",
        r"|[\w.-]+\.(?:p12|pfx|jks|keystore|kdbx|pem|key)\n?\z",
        r")|^/etc/g?shadow\n?\z|^/proc/\w+/environ\n?\z"
    ));
    let path = plain(path);
    path.chars().count() <= 4096 && is_match(secret, &path) && !is_match(not_secret(), &path)
}

/// (program, arguments that make it print a credential). Arguments are matched as " arg1 arg2 ...".
static PRINTS: [(Names, Pattern); 19] = [
    (Names::new(r"aws"), Pattern::new(r" configure export-credentials\b| sts (get-session-token|assume-role\S*|get-federation-token)\b| secretsmanager get-secret-value\b| ssm get-parameters?\b.* --with-decryption| iam create-access-key\b| ecr get-login-password\b| configure get \S*(secret|token)", false)),
    (Names::new(r"gcloud"), Pattern::new(r" (auth|application-default|sql) .*\bprint-(access|identity)-token\b| secrets versions access\b| iam service-accounts keys create\b", false)),
    (Names::new(r"az"), Pattern::new(r" account get-access-token\b| keyvault secret (show|download)\b| storage account keys list\b| ad sp create-for-rbac\b", false)),
    (Names::new(r"gh|glab"), Pattern::new(r" auth token\b| auth status\b.* (-t|--show-token)", false)),
    (Names::new(r"op"), Pattern::new(r" read\b|^(?=.* item get\b)(?=.* --(reveal|fields?|otp)\b)", false)),
    (Names::new(r"bw"), Pattern::new(r" (get (password|item|totp)|list items|export)\b", false)),
    (Names::new(r"lpass"), Pattern::new(r" (show|export)\b", false)),
    (Names::new(r"pass"), Pattern::new(r"^ (show )?[^\s-]\S*/\S+\n?\z", false)),
    (Names::new(r"vault"), Pattern::new(r" (kv get|read|token create|print token)\b", false)),
    (Names::new(r"doppler|infisical"), Pattern::new(r" secrets\b(?!.* (set|delete|upload))| export\b", false)),
    (Names::new(r"kubectl|oc|k"), Pattern::new(r"^(?=.* get\b)(?=.* secrets?\b)(?=.* (-o|--output)[ =]?(?!wide|name)\S)|^(?=.* config view\b)(?=.* --raw\b)| create token\b", false)),
    (Names::new(r"heroku"), Pattern::new(r" config(:get)?\b(?!:)", false)),
    (Names::new(r"fly|flyctl"), Pattern::new(r" (auth|tokens) (token|create)\b", false)),
    (Names::new(r"gpg2?"), Pattern::new(r" --export-secret-(sub)?keys?\b", false)),
    (Names::new(r"security"), Pattern::new(r" (find-(generic|internet)-password\b.* -\w*[wg]|dump-keychain|export)\b", false)),
    (Names::new(r"secret-tool"), Pattern::new(r" lookup\b", false)),
    (Names::new(r"npm"), Pattern::new(r" token create\b", false)),
    (Names::new(r"docker-credential-\S+"), Pattern::new(r" get\b", false)),
    (Names::new(r"printenv"), Pattern::new(r" \w*(token|secret|passw|api_?key|private_?key|credential)\w*", false)),
];
const NAMES_ONLY: [&str; 30] = [
    "ls", "ll", "cd", "pushd", "stat", "file", "du", "tree", "mkdir", "touch", "chmod", "chown", "chgrp", "test", "[", "which", "find", "fd",
    "export", "declare", "local", "readonly", "alias", "ssh-keygen", "ssh-add", "ssh-copy-id", "basename", "dirname", "realpath", "readlink",
];
const BLIND: [&str; 28] = [
    "ls", "stat", "file", "touch", "test", "[", "find", "ssh-keygen", "ssh-add", "wc", "md5sum", "sha1sum", "sha256sum", "sha512sum",
    "shasum", "cksum", "pbcopy", "xclip", "xsel", "wl-copy", "true", "false", "logger", "source", ".", "eval", "curl", "wget",
];
const SHOWS: [&str; 44] = [
    "echo", "printf", "cat", "tee", "jq", "yq", "sed", "awk", "gawk", "grep", "egrep", "rg", "head", "tail", "cut", "tr", "sort", "uniq",
    "base64", "base32", "xxd", "od", "hexdump", "rev", "tac", "fold", "column", "nl", "xargs", "python", "python3", "node", "perl", "ruby",
    "openssl", "less", "more", "bat", "strings", "gzip", "sudo", "env", "write-output", "write-host",
];
const SEARCH: [&str; 10] = [
    "jq", "sed", "awk", "grep", "egrep", "rg", "fgrep", "ag", "ack", "git",
];

/// Options whose value is a key that is used, not shown.
fn key_options(name: &str) -> &'static [&'static str] {
    match name {
        "ssh" | "scp" | "sftp" => &["-i"],
        "kubectl" | "helm" | "k9s" => &["--kubeconfig"],
        "docker" | "docker-compose" | "node" | "uv" => &["--env-file"],
        _ => &[],
    }
}

/// " arg1 arg2 ...", for the patterns.
pub fn spaced(args: &[String]) -> String {
    args.iter().fold(String::new(), |out, a| out + " " + &plain(a))
}

pub fn prints_credential(name: &str, args: &[String]) -> bool {
    if name == "printenv" {
        let names = re!(r"(?i)token|secret|passw|api_?key|private_?key|credential");
        return args.iter().any(|a| is_match(names, a));
    }
    let text = spaced(args);
    PRINTS.iter().any(|(who, what)| who.contains(name) && what.is_match(&text))
}

/// Select-String's arguments without what it searches for: `-Pattern x`, or the first one that has no name.
fn without_pattern(args: &[String]) -> Vec<String> {
    let mut out = args.to_vec();
    if let Some(i) = args.iter().position(|a| is_match(re!(r"(?i)^-(?:patt|patte|patter|pattern)\z"), a)) {
        out.drain(i..(i + 2).min(args.len()));
        return out;
    }
    let valued = re!(r"(?i)^-(?:path|literalpath|lp|include|exclude|encoding|context)\z");
    if let Some(i) = (0..args.len()).find(|&i| !args[i].starts_with('-') && !(i > 0 && is_match(valued, &args[i - 1]))) {
        out.remove(i);
    }
    out
}

/// The arguments that could name a file this program shows. Search patterns and key options are left out.
pub fn read_names(name: &str, args: &[String]) -> Vec<String> {
    if NAMES_ONLY.contains(&name) || prints_credential(name, args) {
        return vec![];
    }
    let args = if name == "select-string" || name == "sls" { without_pattern(args) } else { args.to_vec() };
    let given = |a: &String| a.starts_with("-e") || a.starts_with("-f") || a.starts_with("--regexp") || a.starts_with("--file");
    let mut pattern = SEARCH.contains(&name) && name != "git" && !args.iter().any(given);
    let (keys, mut skip, mut out) = (key_options(name), false, vec![]);
    for a in args {
        let text = plain(&a);
        if skip {
            skip = false;
        } else if keys.contains(&text.as_str()) {
            skip = true;
        } else if keys.contains(&text.split('=').next().unwrap_or("")) || is_match(not_secret(), &text) {
            continue;
        } else if pattern && !text.starts_with('-') {
            pattern = false;
        } else {
            out.push(a);
        }
    }
    out
}

/// The mark a program's output inherits from what it was given.
pub fn carried(sh: &Shell, name: &str, args: &[String], env: &Env, stdin: &str) -> Option<char> {
    if BLIND.contains(&name) || NAMES_ONLY.contains(&name) {
        return None;
    }
    let counts = |a: &String| is_match(re!(r"^(?:-\w*[qlLc]\w*|--quiet|--count|--files.*)\z"), a);
    if matches!(name, "grep" | "egrep" | "fgrep" | "rg") && args.iter().any(counts) {
        return None;
    }
    let mut found = [false, false];
    let mut look = |text: &str| {
        found[0] |= text.contains(KEY);
        found[1] |= text.contains(TOKEN);
    };
    look(stdin);
    args.iter().for_each(|a| look(a));
    if name != "echo" && name != "printf" {
        read_names(name, args).iter().filter(|a| !a.starts_with('-')).for_each(|a| look(&sh.read(a, env)));
    }
    if found[0] {
        return Some(KEY);
    }
    (found[1] && SHOWS.contains(&name)).then_some(TOKEN)
}
