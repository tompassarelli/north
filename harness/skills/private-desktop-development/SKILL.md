---
name: private-desktop-development
description: >-
  Graphical tools or games beside Tom's Niri desktop; repeated screenshots; image request-size failures; unattended automation-chrome or Playwright work.
grounded: 2026-12-06
written: 2026-12-06
metadata:
  kind: playbook
---

# Private desktop development

Tom's Niri desktop keeps its focus, clipboard and input. The clipboard-guard hook refuses clipboard reads, writes and Niri screenshot actions, and the north-hook desktop action guard refuses or wraps commands aimed at Tom's desktop while he uses it.

- North has no private desktop launcher since north-desktop was removed (north#1650, north#1658); a game or graphical tool that needs a desktop runs on the remote Warcraft host or waits for Tom's go-ahead to use his.
- Never switch Niri or inject input globally, because that reaches Tom's windows.
- Never use `ydotool`, the normal desktop's DISPLAY or X authority, or normal-desktop focus or window targets, because each reaches Tom's desktop.

## Which reference

- About to take repeated screenshots or run any capture loop, or a request just failed on size after images: read [image context budget](references/image-context-budget.md) first.
- About to browse, fill forms, screenshot pages or move a secret between pages without Tom: read [automation Chrome](references/automation-chrome.md).
