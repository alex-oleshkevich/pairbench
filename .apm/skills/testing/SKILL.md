---
name: testing
description: Where a Pairbench test goes, how to run it and when it counts. Use before writing or judging a test in any of the four parts (Rust, web, desktop, Android), and before claiming a change is verified.
---

# Testing

| Code | Test lives in | Run |
| --- | --- | --- |
| `crates/pairbench`, `crates/desktop` | `#[cfg(test)] mod tests` at the end of the file | `cargo test -p <crate> <filter>` |
| host, worker and wire together | `crates/pairbench/tests/link.rs` | `cargo test -p pairbench --test link` |
| `crates/core` | `crates/core/tests` | `cargo test -p debil-core` |
| web logic | `web/tests/*.test.ts` | in `web`: `node --test 'tests/*.test.ts'` |
| Android | `android/app/src/test/java/dev/pairbench` | in `android`: `./gradlew testDebugUnitTest` |

- `just test` runs Rust only. CI also runs the web tests and `npm run check`; CI does not run the Android tests, so run them yourself after a change there.
- Ignored tests in `link.rs` are measurements: `just measure`.
- A test never touches the owner's data, port or agents: a folder of its own, and a fake agent or `gh` in place of the real one.
- A test of a security or behaviour decision is proven once: break the code it covers and see it fail.
- Passing tests do not finish a feature: the `live-testing` skill does.
