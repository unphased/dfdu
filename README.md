<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/jordond/dfdu/main/assets/logo/dfdu-logo-dark.svg">
  <img width="320" src="https://raw.githubusercontent.com/jordond/dfdu/main/assets/logo/dfdu-logo.svg" alt="dfdu">
</picture>

[![CI](https://github.com/jordond/dfdu/actions/workflows/ci.yml/badge.svg)](https://github.com/jordond/dfdu/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/jordond/dfdu)](https://github.com/jordond/dfdu/releases/latest)
[![crates.io](https://img.shields.io/crates/v/dfdu)](https://crates.io/crates/dfdu)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](https://github.com/jordond/dfdu/blob/main/LICENSE)
[![MSRV](https://img.shields.io/badge/MSRV-1.95-orange)](https://github.com/jordond/dfdu/blob/main/Cargo.toml)
[![OpenSSF Scorecard](https://api.scorecard.dev/projects/github.com/jordond/dfdu/badge)](https://scorecard.dev/viewer/?uri=github.com/jordond/dfdu)

A disk usage browser for the terminal and the desktop. Browse, sort and delete, see what your space is made of (caches, build output, emulators, containers), and get a list of what is safe to remove.

## This fork: peers

This is a fork of [jordond/dfdu](https://github.com/jordond/dfdu), branch `peer`. Two dfdu
instances, on one machine or two, bind as a pair to check backups by eye: as you walk files on
the **master**, the **slave** finds each file in its own scan and jumps to it. Design and
status: [peer/PLAN.md](peer/PLAN.md).

```mermaid
sequenceDiagram
  participant M as Mac (master)
  participant N as NAS (slave)
  M-->>N: UDP probe (LAN + tailnet)
  N-->>M: beacon: host, user, ids
  Note over M: footer: ◆ NAS found · B to connect
  M->>N: B, Enter: ssh NAS dfdu peer-attach ID
  loop each move on the master
    M->>N: nav {path, name, size, mtime, parents, sample hash}
    N-->>M: verdict ✓ / ✗ / none, best path
  end
  M->>N: W: swap roles
```

**Differences from upstream**

- **Peer mode is on by default** in the interactive browser (`--no-peer` turns it off). Each
  instance registers a private Unix socket in `~/.local/state/dfdu/peers/` (mode 0700/0600)
  and answers discovery probes on UDP 47839.
- **Discovery** by LAN broadcast and by unicast to online tailnet peers (`tailscale status
  --json`). A beacon carries no paths. It only offers a host to connect to.
- **Transport is always ssh** between hosts (`ssh -T -o BatchMode=yes HOST ~/.local/bin/dfdu
  peer-attach ID`), so a compromised LAN can't bind to you. Same host connects to the socket
  directly. Your own user only.
- **Matching on the slave:** same size, plus same name at any size, ranked by name, matching
  parent folders and mtime. Same-size candidates are checked in parallel with a sampled hash
  (xxh3-128 of the first and last 50 KiB plus the length).
- **Recent caches only:** cached scans load for 1 hour by default; set `DFDU_CACHE_MAX_AGE` to a duration such as `20m`, `1h` or `2d`.
- **Multiple roots:** `dfdu PATH PATH...` scans and browses several roots in one tree.
- **Image preview:** JPEG, PNG, ARW and the first page of PDFs get a Kitty graphics preview beside
  the selected row (`DFDU_IMAGE_PREVIEW=1` forces it on, `=0` off). Cargo builds the same pinned
  [kitty-preview](https://github.com/unphased/kitty-preview) library used by lf. No local vim
  checkout, Poppler or preview executable is required.
- **Builds:** dev and test builds use `line-tables-only` debug info; opt in to full debug info
  with `CARGO_PROFILE_DEV_DEBUG=true`. `make test` runs the suite, `make` (or `make install`) builds and
  copies to `~/.local/bin/dfdu`, and `make clean-debug` drops `target/debug`.

**Keys:** `B` opens the peers panel (on a slave: unbinds) · in the panel, Enter binds or
unbinds the selected peer and `u` unbinds all · `W` swap roles (master with one slave) · `g`
focus the candidate list on the slave, Enter jumps, Esc returns · `P` image previews on/off.
`/` filters fuzzily; `n` / `N` jump between visible case-insensitive substring hits, wrapping.
`s` / `S` step through the sorts (size, Δ since the last scan, name, items, times), `R` reverses; `c` / `C` cycle the time column (modified, created, changed, accessed) forwards / backwards, `#` the item count.

**Install** on each machine: `make` from this fork's checkout. Put `~/.local/bin`
before any upstream `dfdu` on your PATH. The remote side is always called as
`~/.local/bin/dfdu` (`--peer-remote-bin` overrides it). This fork uses a Git-only preview
crate and is not packaged for crates.io.

**Try it**

1. **Image preview:** in Ghostty run `dfdu ~/Pictures` and move onto an image. A thumbnail
   appears after the name and goes away on other rows and views.
2. **Pair:** on the NAS run `~/.local/bin/dfdu --cross-mounts /pool/a /pool/b` (ZFS datasets
   are separate mounts). On the Mac run `dfdu ~/some/backed/up/folder`. Within seconds both
   footers show `◆ <host> found · B to connect`. Press `B` then Enter on the Mac. The Mac shows
   `master →`, the NAS `slave ←`.
3. **Walk:** move through files on the Mac. The NAS jumps to the best match, and its Candidates
   panel marks each with ✓ (sampled hash matches), ✗ (differs) or … (hashing). The Mac footer
   shows the verdict (`✓ 3 /path`, `none 0`). Browse the NAS freely; the next master move takes
   it back.
4. **Trawl several machines:** bind more slaves from the master's panel (it stays open after
   each Enter). Every slave searches its own tree; the master's Found on dock lists each one's
   verdict and best path, matches first.
5. **Swap and leave:** `W` on a master with one slave flips roles. `u` in the master's panel,
   or `B` on a slave, unbinds; quitting either side leaves the other running unbound.

## Upstream dfdu

![Browsing a home directory, the treemap and the cleanup view](https://raw.githubusercontent.com/jordond/dfdu/main/assets/demos/browse.gif)

## Features

- **Fast.** Parallel scanning tuned to the storage device, and you can start browsing before it finishes.
- **Cleanup view.** Recognises caches, build folders, SDKs and old installers, says how safe each is to delete and how much it frees. [Rules](https://dfdu.app/docs/rules/) are extendable.
- **Treemap, tree mode, duplicates and largest files**, one key away from the list.
- **Opens last time's scan at once.** A repeat `dfdu PATH` shows the cached scan and refreshes only what changed.
- **History.** Every scan is recorded, so you can ask what grew since last week.
- **Remote.** Browse and delete on another machine over ssh.
- **Desktop app.** The same browser in a window for macOS, Linux and Windows, with the same keys as the terminal browser and a command palette.
- **Scriptable.** JSON and NDJSON output, a CI mode that fails above a size limit, and ncdu export import.
- **Safe by default.** Deletes go to the Trash; permanent deletes ask you to type `delete`. `--read-only` removes the delete keys.

## Install

```sh
curl -fsSL https://dfdu.app/install.sh | sh                 # macOS, Linux
brew install jordond/tap/dfdu                               # macOS, Linux
yay -S dfdu-bin                                             # Arch Linux
```

Windows:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/jordond/dfdu/releases/latest/download/dfdu-installer.ps1 | iex"
```

The desktop app:

```sh
brew install --cask jordond/tap/dfdu-gui                    # macOS
curl -fsSL https://dfdu.app/install.sh | sh -s -- --gui     # macOS, Linux, with the CLI
```

[The install docs](https://dfdu.app/docs/install/) cover release binaries, cargo, Nix, the install script's options, and the desktop app's downloads for Linux and Windows.

With an AI assistant, paste this prompt:

```text
Install dfdu for me. Follow the instructions at https://dfdu.app/llms.txt and pick the method that fits this machine.
```

## Usage

```sh
dfdu ~                    # browse a directory
dfdu --disks              # pick a disk first
dfdu --remote server /srv # another host over ssh
```

Keys follow ncdu. Press `?` in the app for the full list, or see [Browsing](https://dfdu.app/docs/usage/).

```sh
dfdu report ~/dev         # what the cleanup rules found
dfdu clean ~/dev          # dry run of the recommended deletes
dfdu diff ~ --since 7d    # what grew in the last week
```

[Command line](https://dfdu.app/docs/cli/) has the commands for scripts and CI, with JSON output and size limits.

## Docs

- [Install](https://dfdu.app/docs/install/): every install method, options and uninstalling
- [Browsing](https://dfdu.app/docs/usage/): keys, views, mounts and the scan cache
- [Command line](https://dfdu.app/docs/cli/): the commands for scripts and CI
- [Desktop app](https://dfdu.app/docs/desktop/): installing and using the desktop app
- [Cleanup rules](https://dfdu.app/docs/rules/): the built-in rules and how to write your own
- [Themes](https://dfdu.app/docs/themes/): five built-in themes and custom TOML themes
- [Benchmarks](https://dfdu.app/docs/benchmarks/): scan time and memory against other tools
- [Contributing](https://github.com/jordond/dfdu/blob/main/CONTRIBUTING.md): building, testing and releasing

## Similar tools

Other disk usage tools worth a look:

- [ncdu](https://dev.yorhel.nl/ncdu): the classic ncurses disk usage browser, whose keys dfdu follows
- [gdu](https://github.com/dundee/gdu): a fast disk usage analyzer with a console interface, written in Go
- [dua](https://github.com/Byron/dua-cli): disk usage analyzer with an interactive mode, written in Rust
- [Dust](https://github.com/bootandy/dust): a more intuitive version of `du`, written in Rust
- [pdu](https://github.com/KSXGitHub/parallel-disk-usage): parallel disk usage, written in Rust

## License

[MIT](https://github.com/jordond/dfdu/blob/main/LICENSE)
