//! Data for the shell rules: which programs wrap others, which only read, and which subcommands destroy things.
//! Port of `shell/tables.py`.

use crate::models::Severity::{self, Critical, High};
use crate::re::{is_match, Regex};
use std::sync::OnceLock;

pub const SHELLS: [&str; 11] = [
    "sh", "bash", "zsh", "dash", "ksh", "mksh", "ash", "fish", "csh", "tcsh", "rbash",
];
pub const POWERSHELLS: [&str; 2] = [
    "pwsh", "powershell",
];

/// (program, options that take a separate value, positional arguments before the wrapped command)
pub const WRAPPERS: [(&str, &[&str], usize); 40] = [
    ("sudo", &["--chdir", "--chroot", "--close-from", "--command-timeout", "--group", "--host", "--other-user", "--prompt", "--role", "--type", "--user", "-C", "-D", "-R", "-T", "-U", "-g", "-h", "-p", "-r", "-t", "-u"], 0),
    ("doas", &["-C", "-u"], 0),
    ("env", &["--chdir", "--unset", "-C", "-u"], 0),
    ("command", &[], 0),
    ("builtin", &[], 0),
    ("exec", &["-a"], 0),
    ("coproc", &[], 0),
    ("noglob", &[], 0),
    ("nocorrect", &[], 0),
    ("nohup", &[], 0),
    ("setsid", &[], 0),
    ("time", &["--format", "--output", "-f", "-o"], 0),
    ("gtime", &["-f", "-o"], 0),
    ("nice", &["--adjustment", "-n"], 0),
    ("ionice", &["--class", "--classdata", "-c", "-n", "-p"], 0),
    ("chrt", &[], 1),
    ("taskset", &[], 1),
    ("timeout", &["--kill-after", "--signal", "-k", "-s"], 1),
    ("gtimeout", &["-k", "-s"], 1),
    ("stdbuf", &["-e", "-i", "-o"], 0),
    ("unbuffer", &[], 0),
    ("chroot", &["--groups", "--userspec"], 1),
    ("unshare", &[], 0),
    ("setpriv", &[], 0),
    ("strace", &["-P", "-a", "-e", "-o", "-p", "-s", "-u"], 0),
    ("ltrace", &["-e", "-o", "-p", "-s", "-u"], 0),
    ("busybox", &[], 0),
    ("toybox", &[], 0),
    ("fakeroot", &[], 0),
    ("eatmydata", &[], 0),
    ("caffeinate", &["-t", "-w"], 0),
    ("gosu", &[], 1),
    ("su-exec", &[], 1),
    ("arch", &[], 0),
    ("proxychains", &["-f"], 0),
    ("proxychains4", &["-f"], 0),
    ("torsocks", &[], 0),
    ("rlwrap", &[], 0),
    ("xvfb-run", &["-e", "-f", "-n", "-s"], 0),
    ("systemd-run", &["--property", "--unit", "-E", "-p", "-t", "-u"], 0),
];

pub fn wrapper(name: &str) -> Option<(&'static [&'static str], usize)> {
    WRAPPERS.iter().find(|w| w.0 == name).map(|w| (w.1, w.2))
}

/// Programs whose arguments and input are only read, printed, stored or searched: text there is not a command.
pub const DATA: [&str; 86] = [
    "echo", "printf", "cat", "grep", "egrep", "fgrep", "rg", "ag", "ack", "ugrep", "head", "tail", "less", "more", "bat", "wc", "sort",
    "uniq", "cut", "tr", "tee", "diff", "cmp", "comm", "nl", "tac", "rev", "column", "fold", "jq", "yq", "man", "tldr", "which", "whereis",
    "type", "hash", "whatis", "apropos", "ls", "stat", "file", "touch", "mkdir", "basename", "dirname", "realpath", "readlink", "test", "[",
    "gh", "glab", "hub", "base64", "md5sum", "sha256sum", "shasum", "say", "true", "false", ":", "logger", "notify-send", "apt", "apt-get",
    "brew", "pip", "pip3", "dnf", "yum", "apk", "pacman", "snap", "choco", "winget", "whoami", "date", "sleep", "pbcopy", "xclip", "figlet",
    "cowsay", "open", "code", "help", "info",
];
/// Programs that only look, for deciding whether a command needs a second thought after reading something hostile.
pub const READ_ONLY: [&str; 41] = [
    "echo", "printf", "cat", "grep", "egrep", "fgrep", "rg", "head", "tail", "wc", "sort", "uniq", "cut", "tr", "diff", "cmp", "nl", "column",
    "jq", "which", "ls", "stat", "file", "basename", "dirname", "realpath", "readlink", "test", "[", "true", "false", ":", "whoami", "date",
    "tree", "du", "df", "pwd", "cd", "uname", "find",
];
pub const GIT_READ_ONLY: [&str; 10] = [
    "grep", "diff", "status", "log", "show", "blame", "ls-files", "rev-parse", "describe", "shortlog",
];
/// Filters that hand their input on, more or less unchanged.
pub const FILTERS: [&str; 29] = [
    "grep", "egrep", "fgrep", "rg", "head", "tail", "less", "more", "bat", "sort", "uniq", "cut", "tee", "nl", "tac", "column", "fold", "awk",
    "gawk", "mawk", "iconv", "dos2unix", "pv", "sponge", "expand", "unexpand", "strings", "perl", "envsubst",
];
/// Names worth recognising when a program name is hidden behind a wildcard or run-time text.
pub const HIDDEN_NAMES: [&str; 28] = [
    "rm", "git", "mv", "dd", "shred", "find", "bash", "sh", "zsh", "python3", "python", "perl", "ruby", "node", "sudo", "env", "xargs",
    "truncate", "chmod", "chown", "wipefs", "mkfs", "mkfs.ext4", "terraform", "kubectl", "docker", "dropdb", "unlink",
];
pub const OTHER_CODE: [&str; 18] = [
    "perl", "ruby", "node", "nodejs", "deno", "bun", "php", "lua", "luajit", "osascript", "Rscript", "rscript", "julia", "tclsh", "groovy",
    "elixir", "ts-node", "tsx",
];
pub const SQL_CLIENTS: [&str; 21] = [
    "psql", "mysql", "mariadb", "sqlite3", "sqlite", "sqlcmd", "sqlplus", "clickhouse-client", "clickhouse", "duckdb", "cockroach", "cqlsh",
    "bq", "snowsql", "usql", "pgcli", "mycli", "litecli", "wrangler", "supabase", "turso",
];
/// Environment variables whose value some program runs as a command.
pub const COMMAND_VARS: [&str; 17] = [
    "GIT_SSH_COMMAND", "GIT_SSH", "GIT_EDITOR", "GIT_SEQUENCE_EDITOR", "GIT_PAGER", "GIT_EXTERNAL_DIFF", "GIT_ASKPASS", "GIT_PROXY_COMMAND",
    "PAGER", "MANPAGER", "EDITOR", "VISUAL", "PROMPT_COMMAND", "LESSOPEN", "RSYNC_RSH", "BROWSER", "BASH_ENV",
];

pub fn is_python(name: &str) -> bool {
    ["python", "pypy"].iter().any(|p| name.strip_prefix(p).is_some_and(|v| v.chars().all(|c| c.is_ascii_digit() || c == '.')))
}

/// Options, on any program, whose value is run as a command.
pub fn command_option() -> &'static Regex {
    re!(concat!(
        r"(?s)^(?:-o\s*)?(?:ProxyCommand|LocalCommand)[= ](.+)|^--(?:checkpoint-action=exec|to-command|rsh|use-compress-program",
        r"|rsync-path|upload-pack|receive-pack|open-files-in-pager|unzip-command|pre)=(.+)"
    ))
}

pub fn is_git_command_key(key: &str) -> bool {
    is_match(re!(concat!(
        r"(?i)^(?:core\.(?:pager|editor|sshcommand|fsmonitor|askpass|gitproxy|hookspath)|sequence\.editor|diff\.external",
        r"|(?:diff|merge)\..*\.(?:command|cmd|driver|textconv)|(?:difftool|mergetool)\..*\.cmd|filter\..*\.(?:clean|smudge|process)",
        r"|credential\..*helper|credential\.helper|pager\..*|gpg\.program|uploadpack\.packobjectshook)\n?\z"
    )), key)
}

/// One pattern, compiled when a program it is about first shows up.
pub struct Pattern {
    source: &'static str,
    ignore_case: bool,
    compiled: OnceLock<Regex>,
}

impl Pattern {
    pub const fn new(source: &'static str, ignore_case: bool) -> Pattern {
        Pattern { source, ignore_case, compiled: OnceLock::new() }
    }

    pub fn is_match(&self, text: &str) -> bool {
        let re = self.compiled.get_or_init(|| {
            let flags = if self.ignore_case { "(?i)" } else { "" };
            crate::re::compile(&format!("{flags}{}", self.source))
        });
        is_match(re, text)
    }
}

/// Program names, `a|b|c`, ignoring case. They may be patterns.
pub struct Names {
    source: &'static str,
    compiled: OnceLock<Regex>,
}

impl Names {
    pub const fn new(source: &'static str) -> Names {
        Names { source, compiled: OnceLock::new() }
    }

    pub fn contains(&self, name: &str) -> bool {
        if self.source.bytes().all(|b| b.is_ascii_alphanumeric() || b"_|/-".contains(&b)) {
            return self.source.split('|').any(|n| n.eq_ignore_ascii_case(name));
        }
        is_match(self.compiled.get_or_init(|| crate::re::compile(&format!("(?i)^(?:{})\\n?\\z", self.source))), name)
    }
}

pub struct Rule {
    pub names: Names,
    pub args: Pattern,
    pub severity: Severity,
    pub message: &'static str,
}

const fn rule(names: &'static str, args: &'static str, severity: Severity, message: &'static str) -> Rule {
    Rule { names: Names::new(names), args: Pattern::new(args, true), severity, message }
}

/// (program, arguments, severity, message). Arguments are matched as " arg1 arg2 ..." after quotes are resolved.
pub static RULES: [Rule; 112] = [
    // disks and the machine
    rule(r"mkfs(\..+)?|mke2fs|newfs(_.+)?", r"\S", Critical, "Formats a disk"),
    rule(r"mkswap", r" /dev/", Critical, "Formats a disk"),
    rule(r"badblocks", r" -\w*[wn]", Critical, "Overwrites a disk"),
    rule(r"launchctl", r" reboot\b", High, "Shuts down or reboots the machine"),
    rule(r"wipefs", r" (-\w*[ao]|--all|--offset)|^ /dev/", Critical, "Erases disk signatures"),
    rule(r"blkdiscard|sgdisk|sfdisk|fdisk|cfdisk|parted|gdisk", r"^(?!.* (-l|--list|--print|-p|print)( |\n?\z)).*/dev/", Critical, "Rewrites a disk or its partition table"),
    rule(r"hdparm|nvme", r"security-erase|format|sanitize|trim-sector", Critical, "Securely erases a drive"),
    rule(r"diskutil", r" (erase\w*|partitiondisk|zerodisk|randomdisk|secureerase|(apfs )?delete\w+|reformat)\b", Critical, "Erases a disk"),
    rule(r"asr", r" --?erase\b", Critical, "Erases a disk"),
    rule(r"gpt", r" (destroy|remove)\b", Critical, "Rewrites a disk or its partition table"),
    rule(r"cryptsetup", r" (luksformat|erase|lukserase|lukskillslot|reencrypt)\b", Critical, "Destroys an encrypted volume"),
    rule(r"format(\.com)?", r" [a-z]:", Critical, "Formats a disk"),
    rule(r"diskpart|clear-disk|format-volume|remove-partition|initialize-disk", r"", Critical, "Erases a disk"),
    rule(r"cipher", r" /w", High, "Wipes free disk space"),
    rule(r"zpool|zfs", r" (destroy|labelclear|rollback)\b", Critical, "Destroys a ZFS pool, dataset or its newer data"),
    rule(r"lvremove|vgremove|pvremove", r"", Critical, "Removes a storage volume"),
    rule(r"mdadm", r"--(zero-superblock|stop|remove)", Critical, "Destroys a RAID array"),
    rule(r"btrfs", r" (subvolume|sub|su) (delete|del)", High, "Deletes a Btrfs subvolume"),
    rule(r"shutdown", r"^(?!.* (-c|/a)( |\n?\z))", High, "Shuts down or reboots the machine"),
    rule(r"reboot|halt|poweroff|stop-computer|restart-computer", r"", High, "Shuts down or reboots the machine"),
    rule(r"init|telinit", r"^ [06]\n?\z", High, "Shuts down or reboots the machine"),
    rule(r"systemctl", r" (poweroff|reboot|halt|kexec|emergency|rescue)\b", High, "Shuts down or reboots the machine"),
    rule(r"kill", r" (-\w+ )+(-- )?-?1( |\n?\z)", High, "Kills every process, or the system's first one"),
    rule(r"killall5", r"", High, "Kills every process"),
    rule(r"pkill|killall", r" (-u|-U|--euid|--uid|-user)\b", High, "Kills every process of a user"),
    rule(r"userdel|deluser|groupdel|delgroup", r"\S", High, "Deletes a user account or group"),
    rule(r"dscl", r" -?delete ", High, "Deletes a user account or group"),
    rule(r"crontab", r"^( -u \S+)? -\w*r", High, "Deletes all scheduled jobs"),
    rule(r"iptables|ip6tables", r" (-F|--flush|-X)\b", High, "Removes the firewall rules"),
    rule(r"nft", r" flush ruleset", High, "Removes the firewall rules"),
    rule(r"ufw", r" (reset|disable)", High, "Switches the firewall off"),
    rule(r"tmutil", r" (delete\w*|disable|thinlocalsnapshots|removedestination)\b", High, "Deletes backups or switches them off"),
    // macOS accounts, passwords, security settings and app data
    rule(r"sysadminctl", r" -deleteUser\b", High, "Deletes a user account or group"),
    rule(r"launchctl", r" bootout (system|(gui|user)/[^/\s]+)\n?\z", High, "Stops every service of the Mac or of a user"),
    rule(r"security", r" delete-[\w-]+", High, "Deletes saved passwords, certificates or a keychain"),
    rule(r"security", r" add-trusted-cert\b", High, "Makes the Mac trust a new certificate"),
    rule(r"spctl", r" --(master|global)-disable\b", High, "Switches a macOS security feature off"),
    rule(r"csrutil", r" (authenticated-root )?disable\b", High, "Switches a macOS security feature off"),
    rule(r"fdesetup", r" disable\b", High, "Switches disk encryption off"),
    rule(r"nvram", r" -\w*(?-i:[cd])\b| boot-args=", High, "Changes boot settings"),
    rule(r"pfctl", r" -\w*(?-i:d)( |\n?\z)| -\w*(?-i:F) ?\w", High, "Switches the firewall off"),
    rule(r"socketfilterfw", r" --setglobalstate off\b", High, "Switches the firewall off"),
    rule(r"tccutil", r" reset \w+\n?\z", High, "Resets a privacy permission for every app"),
    rule(r"softwareupdate", r" --restart\b| -\w*(?-i:R)", High, "Shuts down or reboots the machine"),
    rule(r"defaults", r"^( -currentHost)? (delete|remove) (-g|-globalDomain|NSGlobalDomain|com\.apple\.\S+)\n?\z", High, "Deletes all of an app's or the Mac's settings"),
    rule(r"brew", r" (uninstall|remove|rm)\b.* --zap\b", High, "Deletes an app together with its settings and data"),
    rule(r"xcrun|simctl", r"^( simctl)? (erase|delete) all\b", High, "Wipes every iOS simulator"),
    rule(r"vssadmin|wbadmin", r" delete ", Critical, "Deletes system backups"),
    rule(r"wmic", r"shadowcopy delete", Critical, "Deletes system backups"),
    rule(r"bcdedit", r" /(delete|set)", High, "Changes boot settings"),
    rule(r"reg", r" delete ", High, "Deletes registry keys"),
    rule(r"restic|borg|kopia|duplicity|rclone", r" (forget|prune|delete\w*|purge|sync|remove-all-but-\S+|cleanup)\b", High, "Deletes backups or synced copies"),
    // containers and orchestration
    rule(r"docker|podman|nerdctl", r" (system|volume|image|container|network|builder|buildx) prune\b", High, "Deletes unused containers, images or volumes"),
    rule(r"docker|podman|nerdctl", r" volume (rm|remove)\b", High, "Deletes a data volume"),
    rule(r"docker|podman|nerdctl", r"^( -\S+( [^-\s]\S*)?)*( container)? rm\b.* (-\w*[fv]|--force|--volumes)", High, "Force-removes containers or their volumes"),
    rule(r"docker|podman|nerdctl", r"^( image rm| rmi)\b.* (-\w*f|--force)", High, "Force-removes images"),
    rule(r"docker|podman|nerdctl", r" (swarm leave.* (-f|--force)|stack (rm|down|remove)|secret rm|system reset)\b", High, "Tears down a stack or cluster"),
    rule(r"docker|podman", r" compose .*\bdown\b.* (-v|--volumes|--rmi)\b", High, "Deletes the stack's data volumes"),
    rule(r"docker-compose|podman-compose", r" down\b.* (-v|--volumes|--rmi)\b", High, "Deletes the stack's data volumes"),
    rule(r"docker-compose|docker", r"^( compose)?( -\S+( [^-\s]\S*)?)* rm\b.* -\w*v", High, "Force-removes containers or their volumes"),
    rule(r"docker|podman|nerdctl", r" (run|create)\b.* (-v|--volume)[ =]/:(?!\S*:ro\b)", High, "Gives a container write access to the whole disk"),
    rule(r"docker|podman|nerdctl", r" (run|create)\b.* --mount[ =](?=\S*(src|source)=/,)(?!\S*(readonly|ro\b))", High, "Gives a container write access to the whole disk"),
    rule(r"kubectl|oc|k", r"^( -\S+( [^-\s]\S*)?)* (delete|drain|replace\b.* --force)\b", High, "Deletes Kubernetes resources"),
    rule(r"kubectl|oc|k", r" scale\b.*--replicas[= ]0\b", High, "Scales a workload down to nothing"),
    rule(r"helm", r" (uninstall|delete|del|un)\b", High, "Uninstalls a Helm release"),
    rule(r"kind|k3d|minikube|eksctl|kops", r" delete\b", High, "Deletes a cluster"),
    rule(r"argocd|flux|istioctl", r" (app delete|delete|uninstall)\b", High, "Deletes a deployment"),
    rule(r"velero", r" delete ", High, "Deletes backups or synced copies"),
    // infrastructure
    rule(r"terraform|tofu|terragrunt|pulumi|cdk|cdktf|sst|copilot|serverless|sls|sam|vagrant|packer|sst", r" (destroy|run-all destroy|remove|delete)\b", High, "Destroys infrastructure"),
    rule(r"terraform|tofu|terragrunt", r" apply\b.* -{1,2}destroy\b| state (rm|push)\b| workspace delete\b| force-unlock\b", High, "Destroys infrastructure or its state"),
    rule(r"pulumi", r" (state delete|stack rm|down|dn)\b", High, "Destroys infrastructure or its state"),
    rule(r"aws", r" s3 rb\b| s3 rm\b.*--recursive| s3 sync\b.*--delete| s3api delete-| (delete|terminate|deregister|purge|destroy|disable|schedule-key-deletion|reset|release)-\S+| ec2 stop-instances\b", High, "Deletes AWS resources"),
    rule(r"aws", r" kms schedule-key-deletion\b", High, "Deletes AWS resources"),
    rule(r"gcloud", r"^(?! logging read)( -\S+| (?!-)[\w-]+)* (delete|destroy|remove-iam-policy-binding|disable)\b", High, "Deletes cloud resources"),
    rule(r"gsutil", r" (rm|rb)\b| rsync\b.* -\w*d", High, "Deletes cloud resources"),
    rule(r"az|azd", r"^( [\w-]+)* (delete|purge|down|delete-batch|remove|cancel|clear|reset|reset-all)\b", High, "Deletes cloud resources"),
    rule(r"bq", r" rm\b", High, "Deletes cloud resources"),
    rule(r"s3cmd|s5cmd|mc|b2|rclone", r" (del|rb|rm|delete\w*|purge)\b", High, "Deletes cloud resources"),
    rule(r"azcopy", r" (rm|remove)\b", High, "Deletes cloud resources"),
    rule(r"doctl|linode-cli|hcloud|ibmcloud|oci|scw|vultr-cli|civo|exo|openstack|nova", r" (delete|rm|remove|destroy|terminate|purge|d)\b", High, "Deletes cloud resources"),
    rule(r"heroku", r" \S*(:destroy|:delete|pg:reset|:remove)\b", High, "Deletes a hosted app or its data"),
    rule(r"fly|flyctl|railway|render|vercel|vc|netlify|wrangler|firebase|supabase|neonctl|neon|pscale|planetscale|convex|turso|deployctl|amplify|surge|databricks|snow", r" (\S+ )*(\S+:)?(destroy|delete|remove|rm|teardown|down|\S+:delete|\S+:disable)\b", High, "Deletes a hosted app or its data"),
    rule(r"supabase", r" db reset\b", High, "Wipes a database"),
    rule(r"firebase", r" (firestore:delete|database:remove|hosting:disable)", High, "Deletes a hosted app or its data"),
    // code hosting and registries
    rule(r"gh", r"^( (-R|--repo)[ =]\S+)? (repo|release|secret|variable|run|cache|gist|ssh-key|gpg-key|label|codespace|project|environment|ruleset|extension) (delete|rm|remove)\b| repo archive\b", High, "Deletes something on GitHub"),
    rule(r"gh", r" api\b.* (-X|--method)[ =]?delete\b", High, "Deletes something on GitHub"),
    rule(r"glab", r" \S+ (delete|rm|remove)\b", High, "Deletes something on GitLab"),
    rule(r"npm|pnpm|yarn", r" (npm )?unpublish\b| (npm )?deprecate\b| owner rm\b", High, "Pulls a published package"),
    rule(r"cargo", r" yank\b", High, "Pulls a published package"),
    rule(r"gem", r" yank\b", High, "Pulls a published package"),
    // databases and app frameworks
    rule(r"dropdb|dropuser", r"\S", High, "Wipes a database"),
    rule(r"mysqladmin", r" (-\S+ )*drop\b", High, "Wipes a database"),
    rule(r"redis-cli|valkey-cli|keydb-cli", r"\b(flushall|flushdb|shutdown)\b", High, "Wipes a database"),
    rule(r"mongo|mongosh", r"dropdatabase|\.drop\(|\.deleteMany\(\s*\{\s*\}|\.remove\(\s*\{\s*\}", High, "Wipes a database"),
    rule(r"mongorestore|pg_restore", r" --(drop|clean)\b| -\w*c\b", High, "Drops existing data before restoring"),
    rule(r"influx|etcdctl|consul|nomad|vault", r" (delete|del|drop|destroy|purge|kv delete|kv destroy|secrets disable|lease revoke|system gc|job stop)\b", High, "Deletes stored data or secrets"),
    rule(r"rabbitmqctl|rabbitmqadmin", r" (reset|force_reset|purge_queue|delete\w*|purge)\b", High, "Deletes message queues"),
    rule(r"kafka-topics(\.sh)?|kafka-delete-records(\.sh)?", r"--delete|--offset-json-file", High, "Deletes message queues"),
    rule(r"npx|bunx|pnpx|prisma|pnpm|yarn|npm|bun", r"\bmigrate reset\b|\bdb push\b.*--(force-reset|accept-data-loss)|\b(schema:drop|db:drop|db:wipe|migrate:fresh|migrate:reset|schema:sync)\b|\bdrizzle-kit drop\b|\bdb:migrate:undo:all\b", High, "Wipes a database"),
    rule(r"rails|rake|bundle|bin/rails", r"\b(db:drop|db:reset|db:purge|db:truncate_all|db:migrate:reset|db:schema:load)\b", High, "Wipes a database"),
    rule(r"php|artisan|sail", r"\b(migrate:(fresh|reset|refresh)|db:wipe)\b|doctrine:(database|schema):drop", High, "Wipes a database"),
    rule(r"python[\d.]*|django-admin|manage\.py", r"(manage\.py|^) (flush|reset_db)\b", High, "Wipes a database"),
    rule(r"alembic|flask", r"\bdowngrade base\b", High, "Wipes a database"),
    rule(r"dotnet", r" ef database drop\b", High, "Wipes a database"),
    rule(r"flyway|liquibase", r" (clean|dropall|drop-all)\b", High, "Wipes a database"),
    // the guard itself
    rule(r"roguestop|agentguard", r" (uninstall|disable)\b", High, "Switches RogueStop off"),
    // Only a person may decide what it lets through: see allow.py and policy.py. Listing and removing stay fine.
    rule(r"roguestop|agentguard|roguestop_lite\.py", r"^ (allow (?!--list|--remove)\S|trust\b|undo [^-\s])", Critical, "Approves something that only the user may approve"),
    rule(r"\S+", r"[ /](roguestop|agentguard)\S* (allow (?!--list|--remove)\S|trust\b|undo [^-\s])", Critical, "Approves something that only the user may approve"),
    rule(r"roguestop|agentguard", r"^ copies delete\b", Critical, "Deletes RogueStop's saved copies"),
    rule(r"roguestop|agentguard", r"^ copies (restore|undo)\b(?!.* --(dry-run|help)\b)", High, "Restores files from RogueStop's saved copies"),
    rule(r"pip3?|pipx|uv|brew", r" (tool |pip )?uninstall\b.* (roguestop|agentguard)\b", High, "Switches RogueStop off"),
    rule(r"claude", r" plugin (uninstall|disable|remove)\b.*(roguestop|agent-?guard)", High, "Switches RogueStop off"),
];
