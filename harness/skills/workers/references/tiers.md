# Tier routing in full

Read this when the agent descriptions do not settle a tier or the next tier cannot run here. Haiku limits and planner triggers are in [notes.md](notes.md).

- Mechanical work (exact, fully specified edits, box ticks, rebases, regeneration, conflicts, running a named check) starts on `worker-haiku`, with one retry on `worker-sonnet`. Bisects and native checks go to `worker` or stay with the owning session.
- Features, tooling and known-cause fixes that name their files and Done when start on `worker-sonnet`; an unknown-cause bug with a `Repro:` line starts there and goes once to `worker` on failure, never a second Sonnet try. Everything else starts on `worker` (Opus medium).
- Restaff every stop on the same tier with a `Follows:` brief carrying the failed evidence, and climb one rung only on a reasoning failure (wrong cause, two failed fixes, twice the stated ETA), because most stops are brief, landing, capacity, client or leash faults. When the next tier cannot run here, bring the owner one recommendation.
