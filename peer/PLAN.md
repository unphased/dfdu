# dfdu peers

A lean fork of dfdu in which two dfdu instances, on the same machine or on different hosts,
bind as a pair. The **master** reports where you navigate. The **slave** finds the same file
in its own tree and navigates to it, with a list of other candidates. Purpose: walk a source
drive and confirm that every file has a backup on the NAS, by eye and by sampled hash.

This replaces the `scanner` branch design (shell orchestration of fzf, lf, ssh and env vars).
That branch stays as an archive.

## Shape

```mermaid
flowchart LR
  subgraph Mac["Mac: dfdu (master)"]
    MN[you navigate] --> MS["nav event<br/>{path, name, size, mtime, parents, b3 sample}"]
  end
  subgraph NAS["NAS: dfdu (slave)"]
    SI[size + name index] --> SH["parallel b3 samples<br/>of candidates"]
    SH --> SL[candidate list] --> SB[navigate to best]
  end
  MS -- "ssh stdio, master to slave only" --> SI
  Mac -. "swap (master's key)" .-> NAS
```

## Transport: always ssh

Peer transport has no network listener. Each instance in peer mode listens on a Unix socket that
only you can open (`0600`, in `~/.local/state/dfdu/peers/`, one per instance).
The directory is `0700`, fixed so a non-interactive ssh shell can find it.

- **Remote peer:** the master runs `ssh -T -o BatchMode=yes HOST ~/.local/bin/dfdu peer-attach ID`.
  `--peer-remote-bin` overrides the executable; `DFDU_SSH` overrides ssh for tests. The
  `peer-attach` subcommand connects that socket to stdin and stdout. Your ssh setup does the
  authentication: keys, host-key checks, `~/.ssh/config`.
- **Same host:** the master connects to the socket directly. Going through ssh would end at
  the same socket with the same file permissions, so it would add nothing.
- **Protocol:** newline-delimited JSON over that stream.
- **Scope:** your own user only. Other users over the internet are a later problem; ssh keys
  don't fit that case.

## Discovery: beacons are hints, never trust

```mermaid
sequenceDiagram
  participant M as master (peers panel)
  participant L as LAN / tailnet
  participant H as host H
  M->>L: UDP probe (LAN broadcast + unicast to each online tailnet peer)
  L-->>M: beacon {host, user, instance ids}
  M->>H: ssh H dfdu peers --json
  H-->>M: instances: roots, role, started
  M->>H: ssh H dfdu peer-attach ID
  Note over M,H: bound: master sends nav, slave replies with status
```

- Each peer-mode instance answers probes on a fixed UDP port.
- The peers panel probes the LAN by broadcast, and each online tailnet peer by unicast. The
  list of tailnet peers comes from `tailscale status --json`.
- A beacon carries no paths, roots or secrets. A fake beacon can only add a host to the list.
  Anything beyond that goes through ssh, so the host key is checked first.
- Fallback: a manual `HOST` or `HOST ID` entry in the panel.

## Roles

```mermaid
stateDiagram-v2
  [*] --> Unbound
  Unbound --> Master: you bind from the peers panel
  Unbound --> Slave: a peer binds to you
  Master --> Slave: swap (master's key)
  Slave --> Master: swap (from the peer)
  Master --> Unbound: unbind / connection lost
  Slave --> Unbound: unbind / connection lost
```

- Only the master sends nav events. Your moves on the slave are never sent, so there is no echo.
- You can browse the slave freely. The next nav event from the master takes it over again.
- Only the master can trigger a swap. Afterwards the old slave sends and the old master follows.

## Matching on the slave

1. Candidates come from the in-memory index: the same size, plus the same name at any size.
2. Ranking: same size and name, then matching parent names (nearest first), then mtime.
3. The master sends its file's sampled b3 hash (first and last 50 KiB) as soon as it has it.
   The slave hashes its same-size candidates in parallel and marks each one ✓, ✗ or pending.
4. The candidate list view shows path, size, mtime and the hash mark, and updates as hashes
   finish. The cursor goes to the best candidate; Enter jumps to any other.
5. When a scan finishes, the last nav event is re-run unless you have moved since.

## Image preview

When the highlighted file is a JPEG, PNG or ARW, dfdu draws a kitty graphics placement next
to its row with one fixed image id, and deletes it when the selection moves.
Both sides do this, so you can compare the pictures. The decoder is
`~/.vim/jpg-preview`, split into a library and used as a path dependency.
Layout is deliberately simple for now.

### Part C: UI wiring (complete)

The Files view (including tree mode) previews local, nonimported files. Previews are on by default
(terminal detection missed ssh sessions); `P` toggles them and `DFDU_IMAGE_PREVIEW=0` starts them off.
Placement starts after the displayed name and notes, beside the selected row, and is at most
30 by 12 cells, clipped to the screen. Other views, overlays and the debug panel hide it.
Decode errors leave no image.

```mermaid
flowchart LR
  F[draw and flush frame] --> S[select path and cell rectangle]
  S --> W[one background decoder]
  W --> R[generation-checked result]
  R --> F
  F --> G[write cached kitty stream]
  S --> D[delete on change or hide]
```

The UI writes graphics only after drawing. One worker decodes at a time; rapid moves retain
only the latest request, not a queue of old selections. Results carry the request and generation,
so changing away and back cannot accept old work. Unchanged frames do not resend the stream.
Selection or placement changes invalidate it. Quit, errors and reopen clear it; terminal
restoration and the panic hook also delete the fixed id before leaving the alternate screen.
A decoder still running at exit has no terminal writer and is not joined.

Tests cover asynchronous work, unchanged frames, stale results, resize, failure and local-only
eligibility. A real PNG scan through the run loop checks completion wakeup, output after the
frame flush, and deletion on selection, view, overlay, quit and the reopen/suspend boundary.
No live kitty screenshot assertion is automated.

## Carried over from `scanner`

| Keep (cherry-pick or port) | Drop |
|---|---|
| Size/name match index, rebuilt on tree version change (`468bd15`, `24058e6`, `ac068d3`) | `DFDU_ON_SELECT` hook |
| Multiple roots (`5a215c2`..`ba6e16a`) | TCP `DFDU_LISTEN` / `DFDU_PEER` / `DFDU_PEER_FOLLOW` / `DFDU_PEER_KEY` |
| Channel into the TUI `select!` loop; JSON line envelopes | Two-way follow, yank key, echo guard |
| Re-match after a scan | scanner shell, preview.js, fzf and lf glue in `~/util` |

## Builds

`.cargo/config.toml` sets `debug = "line-tables-only"` for dev and test builds: small
artifacts and fast links. For real debugging, opt in with `CARGO_PROFILE_DEV_DEBUG=true`.
`make clean-debug` removes `target/debug`.

## Phases

Each phase starts with failing tests in their own commit, then green commits at each seam.

1. **Base + image preview.** Carry over the match index and multiple roots. Split jpg-preview
   into a library. Kitty placement next to image rows.
2. **Peer mode and transport (complete).** `dfdu [PATH]...` registers an eight-hex-digit
   random ID by default in the local interactive browser on a terminal. `--no-peer` opts out;
   `--peer` is accepted for compatibility. Subcommands and piped output do not register. `dfdu peers [--json]` lists live instances; `dfdu peer-attach ID` bridges stdio.
   `--bind TARGET` or `B` binds to `ID`, `HOST ID` or `HOST:ID`; `B` unbinds either side.
   The footer shows role and partner. No navigation, discovery or swap yet.
   NDJSON frames are `{"hello":{"proto":1,"id":"...","host":"...","role":"master"}}`,
   answered with role `slave`, then `{"ping":{}}` or `{"bye":{}}`. Lines are at most
   64 KiB. Before the hello exchange a link waits 30 seconds (ssh may stall on key
   fallbacks); once bound, ten seconds without a valid frame disconnects. Another binder is refused with
   `{"bye":{"reason":"peer is already bound or connecting"}}`.
   All I/O is on transport workers; events enter the TUI's existing select loop.
   Registration cleanup handles Drop, panic and termination signals. SIGKILL leaves stale
   entries for the next listing. On macOS refused sockets with live PIDs are retained:
   a full live backlog also reports refusal, so deleting it would break the live instance.
   Local and fake-SSH two-instance tests exercise the same connection path.
3. **Discovery (complete).** UDP port 47839 (`DFDU_DISCOVERY_PORT` override). One responder
   per host answers for all live local IDs; other instances retry ownership. Versioned probes
   carry an instance ID so its own responder ignores them. Beacons contain host, user and IDs
   only. One-second discovery uses IPv4 LAN broadcast and online tailnet unicast from
   `tailscale status --json` (`DFDU_TAILSCALE` override). Missing tailscale is silent.
   `dfdu peers --discover [--json]` lists hints. `B` opens the peers panel; `r` refreshes,
   Enter selects a host for SSH instance listing or binds an instance, `m` opens manual
   TARGET entry. Hostname resolution falls back to the beacon source IP. SSH still does
   authentication and host-key checks. External discovery commands have five-second limits.
4. **Nav and matching.** Nav events, the candidate list view, parallel sampled hashes,
   re-match after a scan.
5. **Swap (complete).** Master-only `W` sends `swap`; the receiver replies `swap_ok`
   and becomes master, and the sender becomes slave on the ack. Both clear stale nav,
   candidates and verdict; the new master sends its current selection immediately.
   Duplicate and wrong-role requests are ignored. Link and two-loop tests cover the
   handshake and reversed navigation. Live Mac `/tmp` ↔ NAS `/tank-mini` check passed:
   Mac master → NAS slave, then Mac slave ← NAS master. Help and footer show `W`.

## Phase 6: one master, many slaves (complete)

You navigate on the master, and every bound slave searches its own tree at the same time. The
master lists where each slave found the file, for when you don't know which machine has it.

```mermaid
flowchart LR
  M["master<br/>(you navigate)"] -- "nav, hash" --> A["slave: nas"]
  M -- "nav, hash" --> B["slave: imac"]
  M -- "nav, hash" --> C["slave: mini"]
  A -- status --> M
  B -- status --> M
  C -- status --> M
  M --> D["found-on dock<br/>nas ✓ 1 /tank/…<br/>imac ✗ 2 /Users/…<br/>mini none"]
```

- **Wire unchanged.** Every slave still has exactly one master and sees the same frames, so
  slaves running an older build keep working. A slave still refuses a second binder.
- **Worker.** The peer worker holds `links: Vec<Link>`. Nav and hash frames go to every
  ready link. Each link keeps its own latest-only slot, so a slow slave never holds up the
  others.
- **Status.** `Status { role, peers: Vec<String> }` replaces `peer: Option<String>`. The
  master becomes unbound when its last slave leaves. A dropped slave leaves the others bound.
- **Events.** `Event::NavStatus { from, status }`. The master keeps the latest status from
  each slave for the current `seq`.
- **Master UI.** The one-line verdict in the footer becomes a dock with one row per slave:
  host, mark, number of candidates, best path. Matches (✓) sort first.
- **Keys.** On a master, `B` opens the peers panel to add another slave; it stays open after each Enter, and `u` unbinds all. Bound instances are
  marked `●`, and Enter on one unbinds only that slave. On a slave, `B` unbinds as before.
  `W` swaps only with exactly one slave; with more, the status line says so.

Tests first: two slaves both get a nav and both report back, tagged with who they are. Unbinding
one keeps the other. `W` is refused with two slaves. The panel adds a second slave. The dock
draws one row per slave.
