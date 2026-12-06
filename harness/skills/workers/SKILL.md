---
name: workers
description: >-
  Staff, brief, restaff, review or land work done by subagents (the Agent tool) or north cloud sessions; tiers, ETAs, briefs, reports.
grounded: 2026-12-06
written: 2026-12-06
---
# Workers

A worker is an in-process subagent started with the Agent tool, or a cloud session that `north cloud` reads and lands. The session that starts a worker owns it until its report arrives and its lane lands; nothing else watches, wakes or restaffs it. Throughput is lost to serialized long waits, not thinking: cut the longest wait on the critical path first, and run independent work in parallel.

## Staff

- One task per worker, and one worker per scarce client or device instance, because shared instances corrupt each other's runs. Check open issues and `north lane gc --unlanded`; never duplicate held work.
- Pick the agent type by its description: `worker-haiku` for mechanical work, `worker-sonnet` for middle-band work naming its files and Done when, `worker` (Opus medium) by default, `planner` for a plan; `worker-high` and `worker-xhigh` only escalate a reasoning failure ([tiers.md](references/tiers.md)). A Haiku brief says to wait on any run over a minute with Monitor, because Haiku ended its turn mid-run.
- Admit a run only when it produces part of the artifact, or its result changes the next action and you can name that fork first; uncertainty, confidence, completeness and idle capacity admit none. No scout, reviewer, verifier, judge, watchdog or status collector shadows ordinary delivery unless asked for that deliverable or an external boundary's answer changes the decision.
- A leaf needs the owner only for a direction choice or a subjective feel judgment; send the owner no test checklist unless they asked for a playtest.
- Restaff every stop as a fresh worker with `Follows: <agent id and tier>` and the failed evidence, on the same tier unless the stop was a reasoning failure ([tiers.md](references/tiers.md)). Message a running subagent (SendMessage) only with its own task's follow-up; never revive a finished one, because its context is spent.
- Brief: goal, Sources, files, the state checked at spawn (main SHA, live lanes, what landed), `Done when:` (first line an outside oracle with a backticked command), `ETA:` sized to 20 minutes or less (or say why; mark a guess `(uncalibrated)`), and any `Follows:`, `Needs:`, `Item:` and `Box:`, the last two copied into its commit as trailers. Read [brief.md](references/brief.md) whenever you write a brief, queue a box behind another lane, or do research Tom asks for inline.
- Code-only work can run as a cloud session; read [cloud.md](references/cloud.md) before starting, reading, resuming or landing one.
- Read [runtime-incidents.md](references/runtime-incidents.md) when a worker fails to start, dies, stops answering or misreports.

## Review

- Read [review.md](references/review.md) before you land a lane, staff a reviewer or planner, or weigh findings; reviews run only for planner designs, trust-boundary code and judged lanes.

## Run and land

- Read [run-and-land.md](references/run-and-land.md) when you wait on a long run, a report is late, you land or own lanes, landings fail across lanes, or staff native workers.
- Finish a parent's last open child before new work, and after an hour with no closure start nothing new until an open leaf closes.
- Tell Tom only what changes his next action: a landed fix (with its build), a result, or a decision; never relay a worker's interim "still waiting".

## Reports

- Every report begins `Done:`, `Not done:`, `Blocked:` or `Split:` and ends `Next: none` or `Next: REPO#N`, and every Not done or handoff names `Stop: landing|capacity|client|leash|reasoning|decision|wait until YYYY-MM-DDTHH:MMZ`. The last message is the report: keep no status files and never resume a worker to check on it.
- Upward messages are by exception: a Done, a landing, a refusal or red it cannot fix, or a blocker needing authority it lacks.
- Decide routine calls yourself. A decision for Tom parks only its own box: the worker reports `Blocked: decision` with the problem, its recommendation and one alternative, and the owning session files it as an issue and puts it to Tom.
- A worker reports `Done: queued <worktree> <branch> <sha>` once its ticket is queued, then ends: it never waits on its own landing and never calls queued work landed, because the lander checks the landing and the owning session fixes forward on a refusal or revert (north#1632).
- A `Split:` files its parts as sub-issues of its own issue; read [run-and-land.md](references/run-and-land.md#reports) when a worker splits or reports findings.
