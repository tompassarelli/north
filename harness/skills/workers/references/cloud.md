# Cloud workers (Claude-only)

Read [Placement](#placement) for where a box runs, and the rest before starting, reading, resuming or landing a cloud session. Cloud sessions run Claude in Anthropic's cloud.

## Placement

- A cloud session is an option for code-only work, beside local subagents; a box that needs a local client, a GPU, a TUI, sign-ins, private data or local state stays local and says so on a `Needs:` line.
- A broken or slow cloud lane is an incident to fix the same tick.
- Send a worker's native-window or GPU work to the remote Warcraft host (south:agents/skills/battlenet-accounts/) while Tom is present, because an agent's 5696x3680 native window held the laptop GPU at 100% and made his desktop choppy (2026-10-31); capacity admission queues it on the laptop.

## Running a cloud box

The account, login, host and environment IDs are in south:agents/skills/claude-accounts/.

- Run on the host whose login owns the session, with `CLAUDE_CONFIG_DIR=$HOME/.local/state/north/profiles/claude-LABEL` set so `claude` and `north cloud` use that account's login, and never change or copy a login.
- Start: `claude --cloud DESCRIPTION` with the brief as its description; record the session ID it prints in the issue the box serves.
- A brief that closes a box tells the session to end its commit with the brief's `Item:` and `Box:` lines as trailers: the handback's landing keeps them (it drops only `Claude-Session:` and `Co-Authored-By:`); the landing ticks no box.
- While cloud sessions are out, run `north cloud sweep /tmp/cloud/swept` on the cloud host each time you check on them, so a prompt never sits waiting on Tom; it never touches a Remote Control session (kind `bridge`), because archiving one cut the owner's link to Tom on 15 Oct. Restaff a swept box with the blocked step named.
- Never teleport a cloud session, because `claude --teleport <id>` stops it (4 of 6 on 15 Oct ended `Interrupted` and lost their work). Read sessions with `north cloud list` and `north cloud events <id> OUT.jsonl` (whole transcript, without stopping it). One still `running` at twice its ETA is restaffed with `Follows:` and a smaller scope.
- Wait for a session with `north cloud wait <id> OUT.jsonl [--after UUID] [--timeout SECS]`, which lands its handback, and never watch for `Done:` wording instead, because a report whose `Done:` paragraph came before trailing notes delivered the #53 handback about 2 h late. Land a handback from saved events with `north cloud land EVENTS.jsonl`.
- A session that went `idle` mid-task without pushing or handing back is resumed with `north cloud send <id> FILE` (FILE is the next instruction, for example "finish the brief and push its land branch"); pass the printed uuid to `wait --after`, then `wait` again. Never restaff it instead, because that loses its unpushed work.
- A patch that does not apply, a failed check or a refused enqueue prints `Stop:` with the reason and the lane path and queues nothing; finish the work in that lane or abandon it. A corrupt or empty handback exits 1 (restaff the box).
- Whoever collects a landed or abandoned `claude/land-*` branch deletes it with `git push origin --delete` from a host with GitHub write access.
