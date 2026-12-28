# Pairbench

Кодинг-агенты на своих машинах: хост, воркеры и клиенты. Рабочее имя. Сейчас этап 0, проверка рискованного: [план](docs/PLAN.md).

```sh
just web     # собрать веб
just up      # хост и воркер на этой машине, печатает ссылку с ключом
just desktop # клиент на GPUI
just test
```

Нужны Rust 1.100, Node 24, `just`, а для агентов `claude` или `codex` с выполненным входом.

- `crates/core`: копия `debil-core` с коммита `880af7c`. Наши правки видны как `git diff 8a12fcb -- crates/core`.
- `crates/pairbench`: хост и воркер.
- `crates/desktop`: клиент на GPUI.
- `web`: веб на Svelte.

Данные лежат в `~/.local/share/pairbench`, `debil` они не касаются.
