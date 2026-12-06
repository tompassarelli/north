# Automation Chrome

Read this for unattended web work: browsing, form filling, screenshots or moving a secret from one page to another.

- Use `automation-chrome` for unattended browser actions, because it runs headless with its own persistent profile under the user's state directory and exposes CDP only on loopback.
- Never ask Tom to unlock a keyring, because Chrome starts with `--password-store=basic` and keeps the profile's sign-ins in the profile itself, so it makes no Secret Service call and no unlock dialog can stall it.
- Sign in to sites only inside this profile, and when the task needs a sign-in the operator has not completed, ask them to sign in in their own Chrome and copy it with `north ops credentials import-cookies SITE`, because sign-in is his credential decision.
- Run `automation-chrome --help` for the JSON action interface; `automation-chrome tool` reads one request from stdin and returns one reply, and tab IDs stay stable across calls.
- Pass screenshots an absolute path inside the owned lane and inspect the saved file under [image context budget](image-context-budget.md), because attached images accumulate in history.
- Use `transfer` to copy a field value from one tab into another inside the tool, because its result and errors omit the value.
- Never use `read`, `evaluate`, screenshots, shell arguments or tool logs to extract secrets, because each of those lands the value in the transcript.
- Close every tab you create when the task ends, because the browser service is shared with later work.
- Keep the shared browser service running; `stop` ends Chrome and keeps authentication in the dedicated profile.
- Never touch Tom's ordinary Chrome profile, windows or focus, because he is using them.
