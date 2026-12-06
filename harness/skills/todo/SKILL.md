---
name: todo
description: >-
  Restart-grade records for cross-turn work, waits, parked tasks, handoffs; recall past agent work or decisions from one known transcript.
grounded: 2026-11-10
written: 2026-11-10
metadata:
  kind: playbook
---

# Todo continuity

Use the flat `~/code/todo/` inventory only when work must survive the current
turn/process and Git plus conversation cannot safely recover its live state.
Ordinary plans, in-turn delegation, and recoverable worktrees need no record.

## Keep a resumable record

- One Markdown file with TOML front matter per independently resumable unit;
  no nested records or `main/`. `AGENTS.md` and `agent-coord.md` are singletons.
- Record the outcome, exact owner, current checkpoint, executable next actions,
  observed verification, and recovery/cleanup conditions. Include only needed
  dependencies, conversation IDs, coordination facts, and every live lane.
- Give independently required resumable execution one `[[attempt]]`.
  Forecast/staffing facts enter only when needed.
- Record a model only from concrete run/dispatch evidence. Unknown identity
  stays an evidence gap, never `self`, `parent`, `default`, or `auto`.
- Replace stale state at meaningful boundaries, including superseded holds.
  Distinguish operator restrictions from agent recommendations; notes do not
  grant or revoke authorization. Do not append a transcript.
- The product owner closes from terminal evidence; the run's host separately
  settles its process, delivery, driver, and child state.
- Delete only after owned changes, dependents, cleanup, continuity, and awaited
  acknowledgements are settled.

For exact fields, read `references/notes.md` and read its record
schema. Keep repository paths `repo:path` and runtime/worktree paths
`~`-anchored.

## Recall past work from a transcript

No transcript index exists, and the `corpus-scan-guard` hook refuses recursive
scans of transcript storage, which is too large to sweep. Read one known
transcript file instead.

- A Claude Code session is `$CLAUDE_CONFIG_DIR/projects/<project>/<session-id>.jsonl`
  (`~/.claude/projects` when unset), with its subagents under
  `<session-id>/subagents/agent-<id>.jsonl`; find it from a session ID with
  `fd -d 2 -g '<id>*.jsonl' <projects dir>`.
- Print its messages with `jq -r 'select(.type=="user" or .type=="assistant") | .message.content | if type=="string" then . else map(.text? // empty) | join("\n") end' FILE`.
- Treat a hit as a recorded claim: check the speaker, the date and any later
  reversal, and verify consequential facts against current source, because
  transcripts record what was said, not what is true now.
