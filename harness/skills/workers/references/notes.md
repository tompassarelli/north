# Workers: notes

Detail behind `SKILL.md`. Read a section only when its question comes up.

## Haiku limits

- Keep Haiku away from judged art, bisects, native checks and waits longer than
  2 minutes. On 2026-10-10 it ended its turn mid-run twice, which killed the run.
- Docs-policy work is never given to Haiku: Tom wants policy, skill and
  documentation prose written carefully by Opus.

## Planner effort

- Staff it for a plan, not code, when an issue gets its second Not done, a
  category's last 10 runs fall below 40% closed, or the change is
  architectural.

## Review lenses and findings

- Give each adversarial reviewer one lens no other reviewer has, and have each
  report `Accepted flaws: N`, so the useful lenses are known.
- Price rewrite and maintenance effort at AI cost (10–100x cheaper than a
  human), and rank findings and alternatives by leverage, not human effort.
- Lenses: desync or determinism hunter, frame-time profiler, new player at a
  first match, Warcraft engine limits, maintainer six months later, cheapest
  alternative, attacker of the measurement itself. Record which lens found each
  accepted flaw.
- Weigh findings by evidence first and reviewer tier second. A finding with a
  failing scenario, test or measurement counts whichever model raised it.
  Investigate an unevidenced finding from Opus max or xhigh. Have a stronger model check an unevidenced finding from a smaller
  model (Haiku or Sonnet) once before anyone acts on it or
  dismisses it.

## Compute routing (agreed with Tom 2026-10-10)

- Send parallel batch work (balance and CPU fields, suites, soaks) to GitHub
  runners through `github`: the hosted runners and the `farm-big` runners on
  the host south:agents/orchestration.toml names for them.
- Run always-on Warcraft clients, the offline LAN pool and GPU work on the
  hosts south:agents/orchestration.toml names for them. Keep signed-in
  clients local unless you move them deliberately.
- Run a job longer than the 45-minute leash (renders, long captures) yourself
  under a capacity lease, then staff a short worker to use its output.

## Landing mechanics

- Autoland repository: the worker ends once `safe-push --to main` has pushed
  its `claude/land-*` branch, and reports `Done: queued <worktree> <branch> <sha>`. Autoland
  lands it, and a Haiku worker ticks its boxes after landing.
- Lander host (a repository whose committed `.safe-push` sets `landing.queue = lander`, on the host named by `landing.lander-host`): `safe-push --to main` queues the lane and writes only a ticket, and the worker reports `Done: queued <branch>`. The lander lands it, so the worker ends its turn instead of waiting. Any other host is refused, naming the setting to add.
- Elsewhere: the owning session runs `safe-push` in the foreground with a 10-minute
  timeout. A worker runs it in the background and reports once it exits. If the landing takes
  longer than 10 minutes, report the exact lane so the owning session lands it.
- While main is red, staff its fix first and keep queuing lanes behind it.
  Never cancel an Autoland run: a cancelled bisect half strands its lanes.
- Before a playtest's last blocker lands, prebuild its map with the fix applied
  and run the frame-cost compare, so the build cannot fail at playtest time.
- Before an issue closes, `worker-haiku` reruns each Done when check against
  origin/main and quotes the numbers. Close the issue only when every box
  reproduces.

## Recycling and waits

- The worker-wait-guard hook keeps workers out of foreground waits, so messages
  reach them at once.
- A recycled worker writes its handoff at a natural checkpoint. Check the fresh
  worker 5 minutes later for work it is rediscovering.
