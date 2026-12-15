---
title: Browsing
description: Open a directory in dfdu, the keys, the views, mounts and the scan cache.
---

```sh
dfdu                      # browse the current directory
dfdu ~                    # browse a directory
dfdu ~/dev ~/Downloads    # browse multiple directories
dfdu --disks              # pick a disk first
dfdu --type video ~       # only video files
dfdu --remote server /srv # another host over ssh (dfdu installed there)
```

Multiple paths start independent local scans in the interactive terminal browser. Deleting items is disabled for multi-root scans; scan one root at a time to delete. Native cleanup commands remain available. Use `Ctrl-G` to go to a folder in any of the scanned roots. Multiple paths are not supported with `--remote` or when stdout is not a terminal. The `--disks`, `--file` and `--resume-from` options cannot be combined with paths. Subcommands such as `dfdu scan` accept one path, not multiple paths. On Windows, `--mft` is not used for multiple roots; dfdu lists directories instead.

## Keys

Keys follow ncdu. Press `?` in the app for the full list.

| Key | Action | Key | Action |
| --- | --- | --- | --- |
| `↑↓←→` / `hjkl` | Move, open, go back | `1` `2` | List, treemap |
| `s` `S` `R` | Next sort, previous sort, reverse | `3` | Cleanup |
| `T` | Tree mode | `4` | Duplicates |
| `/` `t` | Filter by name, by file type | `5` | Largest files |
| `v` | Mark a range | `d` | Move to Trash |
| `o` `y` | Open in file manager, copy path | `D` | Delete permanently |
| `r` | Rescan | `q` | Quit |
| `Ctrl-G` | Go to a folder | `?` | All keys |
| `B` | Bind or unbind (peer mode) | | |
| `W` | Swap peer roles (master only) | | |

In Files, `/` filters names fuzzily. With a filter kept, `n` and `N` jump to the next and previous visible name containing the whole filter text as a case-insensitive substring, wrapping at the ends. This also works in tree mode. The status shows `exact 3/7`, or `no exact match for "foo"`. With no filter, both keys do nothing.

`s` steps through the sorts: size, change since the last scan (Δ), name, items, modified, created, changed, accessed, then back to size; `S` steps back. Each sort starts in its natural direction (largest, most grown, A to Z, most items, newest first), and `R` reverses whichever is active. The command palette (`:`) can also jump straight to one sort. `=` re-sorts now while a scan streams in, and in Duplicates compares the files again.

Sorting automatically shows the relevant values: the items sort keeps the item-count column visible, and sorting by a timestamp shows that timestamp in the time column through seconds, labelled UTC, whatever `c` chose. A folder's modified timestamp is its own filesystem timestamp, not the newest timestamp of its contents. Entries without a timestamp have a blank cell.

`c` cycles the time column: none, then modified, created (the birth time at this path; blank where the filesystem keeps none), changed (the inode change time; not on Windows) and accessed timestamps, in UTC through seconds. The scan records only modified times; created, changed and accessed times are read from the files of the directory shown when the column or the sort needs them, so they are current rather than as of the scan, and they stay blank for `--remote` scans and imported snapshots. `#` shows or hides the item count. The change in size since the last recorded scan shows whenever something changed. When the window is too narrow for the time, the time column shows the date alone; the date outlasts the bar, the item count and the size changes. The active sort column stays visible regardless of these choices, and switching sorts restores them. In narrow windows, bars and other optional columns give way before the active sort column.

Unreadable entries are marked `!` with the reason. Press `!` to list them all.

## Peer mode (Unix)

Start two independent browsers with `dfdu PATH`. Peer mode is on by default for local
interactive browsers on a terminal. Use `--no-peer` to opt out; `--peer` remains accepted.
Subcommands and piped output do not start peer mode. Each browser gets a short random ID.
While unbound, the browser discovers hosts at startup and about every 10 seconds.
The footer shows `◆ HOST found · B to connect`, or a count when several hosts answer.
Hosts disappear after three unanswered rounds. Binding stops these background probes
and hides the notice; unbinding starts discovery again.
Press `B` to open the peers panel with discovered hosts already selected while it refreshes.
Enter binds directly when the host advertises one instance. With several instances,
Enter fetches the list through SSH; select an instance and press Enter again.
Local instances bind without SSH. The browser where you press Enter becomes master. The panel
stays open, so a master can bind several slaves: each searches its own tree for the file you
select, and a Found on dock lists every slave's verdict and best path, matches first. Enter on
a bound instance (marked `●`) unbinds only that one, and `u` unbinds them all. A slave works through
the master's selections in order rather than jumping to the latest: each shows its verdict until
it settles, plus 50 ms, so a tranche sent with key repeat can be watched hit by hit. Both sides show
the backlog as a gauge (`▕███░░░░░▏ 54 queued`); past 200 waiting, the oldest are dropped and
counted. A slave whose best candidate is not the master's file says `NOT AN EXACT MATCH` in its
Candidates title, draws the dock with a thick bright yellow border, and shows no image preview
for it.
Press `r` to refresh or `m` for manual `ID`, `HOST ID` or `HOST:ID` entry.
On a slave, `B` unbinds; on a master it opens the panel again. Escape closes the panel or prompt. The footer shows the local ID when unbound, or the role and
partner's host/ID when bound. A second binder is refused. Connection errors appear first in
the status line, before peer details. Remote connection errors include the SSH host and
SSH's error output, such as authentication failures or a missing remote executable.
Browsing remains independent: navigation sync and role swapping
are not implemented yet. `--bind TARGET` binds at startup.

```sh
dfdu peers                    # list live instances on this host
dfdu peers --json             # metadata for scripts
dfdu peers --discover         # LAN and online tailnet hosts
dfdu --bind ab12cd34 /backup
dfdu --bind 'nas ab12cd34' /source
dfdu --peer-remote-bin /opt/bin/dfdu /source
make install                  # copy the release binary to ~/.local/bin/dfdu
```

Local binding opens the instance's Unix socket directly. Remote binding runs
`ssh -T -o BatchMode=yes HOST ~/.local/bin/dfdu peer-attach ID`. Install this fork on both
hosts. The fixed binary path avoids an unrelated upstream dfdu on the remote PATH.
`--peer-remote-bin` overrides it; the remote shell expands a leading `~/`.
`DFDU_SSH` can select another ssh executable, mainly for testing. Authentication and
host-key checks use your normal ssh configuration. There is no TCP listener.

Discovery uses UDP port 47839 (`DFDU_DISCOVERY_PORT` overrides it). Beacons contain only
host, user and instance IDs. They are hints, not authentication. Probes use LAN broadcast
and online IPv4 tailnet peers from `tailscale status --json`. Missing tailscale is silent;
`DFDU_TAILSCALE` overrides its executable. Details and binding always use SSH.

Registrations live in `~/.local/state/dfdu/peers/`, independent of the temporary and XDG
runtime directories. The directory is owner-only (`0700`), sockets and JSON metadata are
`0600`. Metadata contains ID, hostname, PID, roots, start time (Unix seconds) and role.
Normal exit, panic and termination signals clean registrations; `dfdu peers` also removes
stale entries. SIGKILL cannot run cleanup. A socket path longer than 103 bytes is refused
with a clear error. On macOS a refused endpoint with a still-live PID is retained because a
full listener backlog can also refuse connections.

`dfdu peer-attach ID` bridges standard input/output to the local socket and stops when
either side closes. It is the remote ssh entry point, not an interactive browser.
The stream uses bounded newline-delimited JSON, a version-1 hello, heartbeats and bye.
Connections time out after ten seconds without a valid frame. No paths or navigation
requests are sent in this phase.

## Views

![The cleanup view](/demos/cleanup.gif)

The cleanup view (`3`) lists what the [cleanup rules](/docs/rules/) found, with how safe each match is to delete and how much it frees. The treemap (`2`), tree mode (`T`), duplicates (`4`) and largest files (`5`) are one key away from the list.

## Image previews

Highlighting a JPEG, PNG, ARW or PDF file in the Files view (`1`, including tree mode) shows a preview beside its row. No key or option is needed. The preview starts one cell after the selected row's displayed name and notes, at the same row. It fits the image into the space to the right of the name, stopping before the scrollbar. It uses the space above or below the selected row, whichever gives a larger image, and prefers below on a tie. The image keeps its aspect ratio and its left corner touches the selected row. Headers and status rows stay clear. If the available region is less than two cells wide or high, no preview is shown.

Previews read local files only, not `--remote` scans or imported snapshots. Previews use Kitty graphics and are on by default, including over ssh, where the terminal cannot be recognised from its environment. In a terminal or multiplexer that does not pass Kitty graphics through, press `P` to turn them off (and on again); the choice holds until dfdu exits. `DFDU_IMAGE_PREVIEW=0` starts with them off. Decoding runs in the background; selecting another file before it finishes discards the old result. Photos and images upload at full resolution. PDFs preview page one at up to 1600 pixels per axis, without Poppler or a separate helper. Resizing or moving a preview only updates the terminal placement, without decoding or uploading it again. An unreadable or invalid file has no preview.

Changing the selection or view, opening an overlay or the debug panel, leaving the browser, or handing the terminal back for a connection clears the image. Closing the overlay or returning to Files restores it.

## Other folders

The scan starts at the folder you named, but you can leave it. At the top of the scan, `←` says so; press it again within a second or so to scan the folder above. `Ctrl-G` opens a prompt with the current folder: type a path (absolute, or relative to the current folder) and press Enter. On a scan of this computer, a path can also start with `~` for your home folder. A folder inside the scan opens at once; one outside it is scanned, with the same options. A folder inside the scan that the scan has not reached, or a mount it did not enter, keeps you where you are, and the status line says why. `Tab` completes a folder name, and Esc closes the prompt.

Clear the prompt, or leave only `/` (or a drive such as `C:` on Windows), and it lists the host's mounts with their filesystem type and how much of each is used. `↑` and `↓` pick one, and `Tab` or Enter puts it in the prompt.

After going up, the folder you came from is selected in the new scan once it appears. When the scan's folder is empty, the list says so and how to go up (`←` twice) or elsewhere (`Ctrl-G`).

The new scan starts before the old one stops, so if it cannot start you stay where you were and the status line says why. Going up from `/mnt/cache` scans `/mnt` on its own filesystem only, so the other disks mounted there are listed but not entered; press `m` on one to scan it.

On this computer, a scan of a folder above the old one keeps what the old scan read. Only the rest of the folder is listed. Each folder already read is checked by its modification time and read again if it changed, as in a scan opened from the cache. A file edited in place inside a folder that did not change can show its old size until you rescan (`r`). The old scan can still be running: the folders it had not finished are read again. It must not have ended incomplete, and nothing can be being deleted or waiting to be undone. When the old folder is a disk or volume of its own, the new scan goes into it and keeps it, even when it does not cross into other filesystems. Otherwise, or when the folder's scan is in the cache, or another disk or volume lies between the two folders, the folder is scanned as usual.

On a scan of another host (`--remote`), going up or to a folder outside the scan connects again with the new folder. dfdu gives the terminal back while it connects, so ssh can ask for a password. `Tab` asks the host for its folders and shows them when they arrive, and the mount list is the host's. The prompt does not wait for the answer: you can keep typing. A scan read from a file (`dfdu --import`) cannot leave the file: run `dfdu` with a folder instead.

## Mounts

Like `ncdu -x`, a scan stays on one filesystem. Add `--cross-mounts` for other local filesystems and `--network` for network mounts.

## The scan cache

Single-root scans that took 3 s or more are cached, so the next `dfdu PATH` opens at once and refreshes in the background (`cached 3 h ago, refreshing` in the header). On macOS, Windows and btrfs only the changed directories are read again. Multi-root scans do not read or write the scan cache and are not recorded in scan history.

A cached scan is loaded only when it is at most 1 hour old. Set `DFDU_CACHE_MAX_AGE` to a whole number with `s`, `m`, `h` or `d` (for example `20m`, `1h` or `2d`) to change this limit. An invalid value warns on stderr and uses 1 hour. Older scans are scanned afresh. Cached files are kept for 14 days, with at most 1 GiB in total, readable only by you. `--no-cache` scans afresh, `DFDU_CACHE=0` turns it off, `dfdu cache list` and `dfdu cache clear` manage it.

## Deleting

Deletes go to the Trash. Permanent deletes (`D`) ask you to type `delete`. `--read-only` removes the delete keys.
