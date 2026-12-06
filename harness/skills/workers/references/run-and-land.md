# Run and land

Read this when you wait on a long run, a child's report is late, you land or own lanes, landings fail across lanes, or staff native workers.

## Throughput

- Run independent unknown-cause hypotheses in parallel (a `Done: ruled out` with evidence closes one), and render 2–4 variants and judge them once.
- Key every generated record, digest and gate only to the inputs it checks, so landing unrelated work never invalidates another lane.
- Hand Tom the artifact he is waiting for the moment it is usable, and run checks that cannot change it afterwards; only release and landing gates block, and a native capture is never one (see warcraft-modding).

## Waits

- A worker that starts a farm run, an Autoland landing, a capture batch or a background job runs it with `run_in_background` and acts on its exit notification; a run past its leash goes back in a `Not done:` report naming the run, so the owning session picks it up.
- Run at most as many native workers as free client slots (machine-capacity allows 4 Warcraft clients, 2 per pair), and give each a box that fits 45 minutes, because on 19 Oct three native workers queued on slots and five hit leash or context limits mid-run.

## Landing

- Batch ready lanes into one landing: push them together and never stage a pre-landing full-suite run for a worker, because the landing runs every land check once on one candidate for all queued lanes; a reviewer judges from the diff and the tests on the risk it names, never a suite rerun.
- When landings fail across many lanes for one infrastructure refusal (as the worker definitions list it), hold new landings, move checks off the failing runner onto a warm build host, and land the ready lanes as one train; never let each worker retry its own, because per-lane retries keep GitHub's secondary limit tripped (north docs/rationale/landing-train.md, "Incident, 2026-11-04: landing storm").
- Land as [notes](notes.md#landing-mechanics) describes for Autoland and other repositories. Lane lifecycle and `north lane gc` belong to `repo-safety`; the owning session continues, lands or archives every unlanded lane `north lane gc --unlanded` lists for it.
- File an unproven process idea as an issue and promote it to policy only after a measured result.

## Reports

- A worker commits each step, runs `safe-push --check-only` so every deterministic gate passes before any review, hands in with `north hand-in` (or `safe-push --to main`), reports `Done: queued <worktree> <branch> <sha>` once the ticket is queued, and ends (north#1650).
- Report a landing-machinery fix (safe-push, the train, land checks) as working only once the installed runtime contains it: `readlink -f "$(command -v safe-push)"` and `readlink ~/.local/state/north/current` name a runtime `<sha>` for which `git merge-base --is-ancestor <fix> <sha>` succeeds, because in the 2026-11-04 retry storm the installed safe-push ran from a stuck main checkout.
- A worker that finds independent parts, or projects past twice its ETA, reports `Split:` with the parts as boxes, each with a Done when and what it learned, after filing each part as a sub-issue of its own task issue (see `github`). Fix a finding that fits in 20 minutes in the current lane and land it with the task instead of filing it, and put ideas under `Ideas:` in the final report (Tom, 2026-10-30).
