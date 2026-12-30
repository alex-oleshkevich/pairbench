---
name: wire-change
description: Every place that has to change together when a message, field, setting or server text goes between host, worker, web, desktop and Android. Use before editing wire.rs, look.rs, host/api.rs, wire.ts, Wire.kt or words/said.ru.json.
---

# Wire change

The types are written by hand in three languages, so a change is done when all of them have it.

1. **Rust** is the origin: `crates/pairbench/src/wire.rs` (messages), `look.rs` (`Query`, what a worker is asked), `host/api.rs` (what the host is asked). The desktop uses these types directly.
2. **Web**: `web/src/wire.ts`.
3. **Android**: `android/app/src/main/java/dev/pairbench/Wire.kt`. Names go through `@SerialName`.
4. **All three clients** use it, or the reason why one does not is in your report.

Rules that hold on this wire:

- A new field has `#[serde(default)]` and a default in both other languages: host and worker are updated at different times.
- A person's command goes as a numbered `Command` and is safe to repeat. What waits for an answer is a `Query` over `POST /api/worker/{name}`.
- Everything about one session goes through `Outbox` with that session as its subject. Large messages are cut into pieces there, and only messages about something else may pass them.
- A saved file read by an older or newer version must still load.

Texts that the server writes are English in Rust. Their Russian is in `words/said.ru.json`: one pair per line, sorted by the English text, `{0}` for what varies, and `{0!}` in the Russian if that is one more text of the server. The web's own texts are Russian in the code with English in `web/src/en/*.json`; the desktop's English is in `crates/desktop/src/en.json`; Android has `values` and `values-en`.

Done when: a test covers the new message, `just check` passes, and a client of each kind was seen using it.
