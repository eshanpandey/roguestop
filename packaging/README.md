# Installing the Rust version without Python

## Recommendation

1. **Claude Code plugin: one zip per release, attached to the GitHub release**, holding the program for every
   system. The marketplace entry points at it with an `archive` source pinned by SHA-256. Claude Code downloads
   it, checks the hash and installs it. No Python, no Node, no download on first use.
2. **pip, pipx and uv users: wheels with the same program**, under the same project name and command. Upgrading
   keeps their hooks, settings, log and undo copies.
3. **Sign nothing for the first Rust release.** See "Signing" below.

## What else was considered

| Way | Why not |
| --- | --- |
| Programs committed inside the plugin's git repository | Every release adds all builds to the history that each user clones. |
| A small script that downloads on first run | Needs a POSIX and a PowerShell version, leaves the first call unchecked or blocked, and we would write the download, hash and proxy handling ourselves. Claude Code already does this for `archive`. |
| npm package (how esbuild and Biome ship) | Needs npm on the machine, which the native Claude Code installer doesn't require, and an npm account. |
| PyPI wheel only (how Ruff ships) | Still needs pip, pipx or uv, so it doesn't help a new plugin user. |

## Moving from 0.5.x

Settings, log, allow list and undo copies live in `~/.roguestop` (and hooks in each agent's settings), outside
anything an install replaces.

- **Plugin:** `claude plugin marketplace update roguestop`, then `claude plugin update roguestop@roguestop`.
  Marketplaces like this one don't auto-update unless the user turned that on.
- **pip, pipx, uv:** the normal upgrade. `roguestop hook <agent>` stays on PATH, so no settings change.
- **Python library users** (`roguestop.sdk`, the LangChain, CrewAI and OpenAI Agents adapters): a wheel that
  holds only the program **removes these**. Decide before publishing wheels: keep a thin Python wrapper around
  the program in the wheel, or leave library users on 0.5.x.

## How it works

`hooks.json` starts `${CLAUDE_PLUGIN_ROOT}/native/roguestop` directly, with no shell. On macOS and Linux that is
a few lines of `sh` that pick the right build (one universal build for Macs, static builds for Linux x64 and
arm64). On Windows the same path resolves to `roguestop.exe`, so the hooks should not need Git
Bash (not yet tried on a PC without it).

## Real machines

- **Claude Code version:** `archive` sources need a recent one. 2.1.230 installs the zip; 2.1.220 refuses with
  "Update Claude Code". Someone on an old version keeps the Python plugin until they update.
- **No internet:** needed once, to install. The program makes no downloads of its own.
- **Company laptops:** the zip comes from GitHub's release download host, which a proxy may block even when
  `git clone` from github.com works. AppLocker or similar may refuse any unsigned program in the home folder.
  Those users can stay on 0.5.x, which runs under their signed Python.
- **Update while the old version runs:** the plugin installs into a new folder, so nothing in use is replaced;
  running sessions keep the old one until `/reload-plugins` or a restart. With pip on Windows, a running
  `roguestop.exe` (a proxy or dashboard) has to be closed before upgrading.
- **The program is missing or quarantined:** Claude Code shows a "hook failed" notice and lets the call through,
  the same fail-open behaviour as today.

## Signing

Nothing here costs money or needs an account unless we choose to sign.

- **Windows.** The program is unsigned. SmartScreen's prompt is for files people open themselves, which does not
  happen here, but **Smart App Control** (some Windows 11 PCs) can block any unsigned program, and antivirus
  sometimes wrongly flags new unsigned Rust programs. Python is signed, so this is a real step back on those
  PCs. Options: [SignPath Foundation](https://signpath.org/terms) (free for open source; needs an application, a
  project with some reputation, and manual approval of each release), a certificate (about $150 to $300 a
  year), or Azure Artifact Signing (about $10 a month, individuals only in the US and Canada). Even signed
  programs [build SmartScreen trust slowly](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options).
- **macOS.** Notarizing needs the Apple Developer Program ($99 a year). It isn't needed for these two install
  paths, because neither marks the file as quarantined, which is what triggers Gatekeeper.

## Releasing (not done here)

`release.yml` is untouched and the Python version is still the product. Switching over later needs: jobs that
build the zip and wheels and attach them to the release; wheels published by the same workflow and `pypi`
environment; and then a second commit that sets the marketplace entry to the released zip's URL and SHA-256
(the hash is only known once the zip exists). The entry must never point at a zip that isn't there yet.

## Checking it

`.github/workflows/rust-dist.yml` builds every target and, on Linux x64 and arm64, macOS Apple silicon and
Intel, and Windows, runs with the real Claude Code and a scripted model:

- `prove_plugin.py`: a fresh home, install from the zip over HTTPS, a dangerous call is stopped.
- `prove_plugin.py --from-python`: today's plugin, then update; the audit log survives.
- `prove_pip_upgrade.py`: pipx 0.5.1 from PyPI, then the wheel; hooks, settings and log carry over.

Until `rust/` exists, `placeholder/` stands in for it. The same proofs also passed on 30 December with the
first build of the real program (PR 57) on Linux, Windows and Apple silicon.
