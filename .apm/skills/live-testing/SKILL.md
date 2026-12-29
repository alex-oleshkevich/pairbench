---
name: live-testing
description: How to run Pairbench for real, with a host, a worker, real agents and each client (web, desktop without a screen, Android without a device), and what to try. Use for every live check, before a feature is called done, and in a brief for a tester.
---

# Live testing

A live check is a real host, a real worker, a real agent and a client driven as a person would drive it, with the effect looked up where it is real: the file, git, the database, the answer. A step that did not run is reported as not run.

## A stand of your own

Never the owner's service, data or port. In your scratch folder:

```sh
D=<folder>; mkdir -p $D/data
PAIRBENCH_BROWSER=<chromium> setsid nohup target/debug/pairbench up --data $D/data --listen 127.0.0.1:<port> --web web/dist > $D/log 2>&1 &
```

Projects are small git repositories in `$D`. Set `XDG_CONFIG_HOME` to a folder in `$D` when you need ACP agents or settings of your own. Agents are the owner's subscriptions: Haiku and the smallest Codex model, one or two tool calls per turn, about 25 turns per check. Outbound actions (a pull request, a push) go to a local bare repository and a fake `gh` in `PATH`.

## The clients

- **Web:** Playwright with Chromium, by roles and names. `web/dist` comes from `npx vite build`; use `--outDir` of your own when others work in the repository.
- **Desktop:** build with `--features pairbench-desktop/driver`. `scripts/desk.py` starts it on Xvfb and drives it: `do`, `click`, `find`, `until`, `shot`; `REPO`, `BIN` and `DESK_ENV` name the repository, the program and a file with the environment. Xvfb needs `-extension Composite`, otherwise the picture is black. Without a graphics card point `VK_DRIVER_FILES` to lavapipe.
- **Android:** without `/dev/kvm` there is no emulator. `LiveTest.kt` runs the real interface in Robolectric against a real host. The Linux runners of GitHub have `/dev/kvm`: a workflow on a branch of your own starts an emulator there, with the host beside it at `10.0.2.2`. What only a phone can show (camera, microphone, notifications in sleep, real 120 Hz) is named in the report.

## What to try

The happy path by mouse and by keyboard, then:

- the link cut in the middle, the host and the worker killed and started again, two clients at once;
- a line of 50 KB/s with 300 ms: small things pass while a large history loads. The proxy needs a receive buffer of 64 KB, its own buffer hides the effect otherwise;
- a history of 5 MB, 60 sessions, a file of 200 MB, a title of 300 characters;
- a worktree that was tidied away, an agent that fails, a server that does not start, a refused permission;
- a stop, an edit and a rewind while the agent works;
- Russian and English, light and dark, 390 px, a tablet in both directions.

Open every screenshot and judge it: cut text, overlap, a wrong word, a state that lies.

## The end

Stop your own processes, delete your data, keep scripts and pictures until the report is read. Report: a table of what works, what was fixed (`file:line`), what is broken with exact steps and cause, what did not run and why.
