---
name: work-in-team
description: Brief, review and merge Pairbench work done by worker agents. Use when more than one task is in flight, when an epic or several issues are worked with agents, or when writing a brief for a builder or tester.
---

# Work in team

The session that gives the brief plans, reviews every diff and decides; workers write the code.

## Brief

A worker has none of your context. `spec-precision` sizes the brief; on top of it, every brief says:

- the Denrei issue pasted verbatim from `issue_get`, with its acceptance criteria;
- the worktree and branch; the main checkout is read only;
- the skills to load, from the list in `AGENTS.md`;
- `cargo` waits in a queue of three: wait, and collect changes into one build;
- format with the edition and width of the crate, only your own lines in `crates/core`;
- a live check follows `live-testing` on a stand of its own, never the owner's service, data or port;
- the report: files changed, what ran with its result, what did not run and why.

## In flight

- Workers who share a worktree own separate files; a failure in a file a worker did not touch is either a sibling mid-edit or its own change to a shared API: find out which.
- A change that crosses the wire (`wire-change`) goes to one worker, all languages together.
- Desktop and Android builds are heavy: put waiting branches on one train (`build-train`), a Linux desktop check can take the `pairbench-linux` artifact of a pushed branch instead.

## Done

The diff is read and its findings fixed, the live check passed and its criteria are marked in Denrei, the pull request is approved on its current commit, green and merged, the issue has a closing comment, the worktree and branch are gone.
