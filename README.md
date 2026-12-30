# Pairbench

Pairbench запускает кодинг-агентов (Claude Code и Codex) на ваших машинах, а управлять ими можно из браузера, с рабочего стола и с Android. Хост хранит сессии и отдаёт веб, воркер стоит там, где лежит код, и запускает агентов; обычно оба на одной машине. Название рабочее. Что и зачем: [план](docs/PLAN.md) (копия, дальше план ведётся в трекере).

## Что поставить заранее

- Rust 1.100, Node 24, компилятор C, `git`.
- `claude` и (или) `codex` с выполненным входом, на каждой машине с воркером.
- Другие агенты работают через ACP. Установленные `gemini`, `opencode`, `grok`, `goose`, `qwen`, `kimi` и `omp` воркер находит сам, остальные добавляются в `~/.local/share/pairbench/config/acp/registry.json` в формате [реестра ACP](https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json).
- `gh` с выполненным входом, если нужны pull request на GitHub.
- `just`, если удобнее рецепты из `justfile`.

## Установка

Из клона репозитория, на Linux с systemd:

```sh
./install.sh
```

Собирает программу и веб, кладёт их в `~/.local`, заводит пользовательский сервис `pairbench` и печатает ссылку с ключом. Чтобы сервис жил после выхода из системы: `loginctl enable-linger`.

Хост и воркер под одним пользователем означают, что агент может прочитать базу хоста вместе с секретами. Чтобы этого не было:

```sh
./install.sh --separate-host
```

Хост работает под системным пользователем `pairbench` (данные в `/var/lib/pairbench`), воркер под вашим. Нужен `sudo`. В конце печатаются QR, PIN и ссылка для входа; постоянный ключ в журнал не пишется. Если агенту доступен `sudo` без пароля, разделение не защищает. Сессии от прежней установки без разделения в новый хост сами не переедут: у него своя база.

Опции программы передаются после `--`: `./install.sh -- --sessions 3 --backup /mnt/backup`. Повторный запуск заменяет настройки сервиса, поэтому перечисляйте все нужные опции. `--dry-run` показывает команды без выполнения, `--program` и `--web` берут готовые сборки, `--remove` убирает сервисы, программу и веб, но не данные.

### Готовая сборка

Архивы для Linux x86_64 и macOS arm64 лежат в [релизах](https://github.com/alex-oleshkevich/pairbench/releases). В распакованном архиве:

```sh
./install.sh --program bin/pairbench --web share/pairbench/web   # Linux
bin/pairbench up                                                 # macOS
```

Программы для macOS не подписаны, после загрузки браузером нужен `xattr -dr com.apple.quarantine <папка>`. Проверить, что архив собран в этом репозитории: `gh attestation verify <архив> --repo alex-oleshkevich/pairbench`.

## Открыть с телефона

Микрофону, уведомлениям и буферу обмена в браузере нужен HTTPS. Два способа:

- Tailscale: `tailscale serve --bg 4100`, затем `./install.sh -- --name-as машина.ваша-сеть.ts.net`.
- Свой домен с Caddy (`reverse_proxy 127.0.0.1:4100`), затем `./install.sh -- --name-as bench.example.com`.

Без HTTPS можно указать имя вместе с `http://`, например `--listen 100.64.0.1:4100 --name-as http://машина:4100`.

Подключить устройство: `pairbench pair` на хосте (или «Настройки → Устройства» на уже подключённом) покажет QR, PIN из 6 цифр и ссылку. Код живёт 5 минут. Если `~/.local/bin` не в `PATH`, пишите полный путь. При отдельном пользователе:

```sh
sudo -u pairbench -H /usr/local/bin/pairbench pair --data /var/lib/pairbench
```

Если меняли `--listen`, передайте его и в `pair`, и в `pair-worker`.

## Второй воркер

Хост должен быть доступен с другой машины (`--name-as`). На хосте `pairbench pair-worker` покажет адрес и код. На другой машине, из клона репозитория:

```sh
./install.sh --worker wss://bench.example.com <код> [имя]
```

Входящие порты воркеру не нужны. `-- --sessions 2` ограничивает число одновременно работающих сессий, остальные ждут очереди; без опции ограничения нет.

## Резервная копия

`--backup /полный/путь` задаётся хосту. Копия базы `pairbench-<номер дня>.db` переписывается каждый час, хранятся семь дней. В ней есть секреты, закройте папку от чужих. Артефактов (`host/artifacts`) в ней нет. При отдельном пользователе папка должна быть доступна на запись пользователю `pairbench`.

Восстановление:

```sh
systemctl --user stop pairbench
cp /путь/pairbench-N.db ~/.local/share/pairbench/host/host.db
rm -f ~/.local/share/pairbench/host/host.db-wal ~/.local/share/pairbench/host/host.db-shm
systemctl --user start pairbench
```

При отдельном пользователе: `sudo systemctl stop pairbench`, `sudo install -o pairbench -g pairbench -m 600 копия /var/lib/pairbench/host/host.db`, удалить там же `-wal` и `-shm`, `sudo systemctl start pairbench`.

Воркеры сами заново передают хосту свои сессии. Устройства и воркеры, подключённые после снятия копии, придётся подключить снова.

## Где данные

`~/.local/share/pairbench`: `host` (база, ключ и артефакты), `worker` (сессии и ключ воркера), `config`. При отдельном пользователе хост хранит своё в `/var/lib/pairbench`. Данные `debil` Pairbench не трогает.

## Клиент для рабочего стола

Пакеты для сборки и запуска (драйвер Vulkan берите под свою видеокарту):

- Debian: `build-essential pkg-config libwayland-dev libx11-dev libx11-xcb-dev libxcb1-dev libxcb-xkb-dev libxkbcommon-dev libxkbcommon-x11-dev libfontconfig-dev libfreetype-dev libvulkan1 mesa-vulkan-drivers`
- Arch: `base-devel wayland libx11 libxcb libxkbcommon libxkbcommon-x11 fontconfig freetype2 vulkan-icd-loader` и `vulkan-radeon`, `vulkan-intel` или `nvidia-utils`

```sh
just desktop
just desktop --host https://bench.example.com --code <PIN>
```

На машине с хостом без отдельного пользователя ключ берётся сам. Иначе первый раз нужны `--host` и `--code`.

## Эмулятор Android

Воркеру нужны Android SDK с `emulator` и `adb` (в `~/Android/Sdk` или в `PATH`) и `/dev/kvm`.

## Приложение для Android

Нужны JDK 17 или новее и Android SDK (`ANDROID_HOME` или `android/local.properties`).

```sh
cd android && ./gradlew assembleRelease
```

APK: `android/app/build/outputs/apk/release/app-release.apk`. Он подписан отладочным ключом этой машины (`~/.android/debug.keystore`): сборку с другой машины поверх не поставить. В приложении вводят адрес хоста и PIN или вставляют ссылку. Можно навести на QR камеру телефона: страница хоста предложит открыть приложение.

### Уведомления

Чтобы хост будил телефон, когда приложение закрыто, нужен свой проект [Firebase](https://console.firebase.google.com) с приложением Android `dev.pairbench` и служебным аккаунтом с ролью Firebase Cloud Messaging Admin. Файл `~/.local/share/pairbench/host/push.json` с правами `600` (при отдельном пользователе `/var/lib/pairbench/host/push.json`):

```json
{
  "account": { "…": "ключ служебного аккаунта, как его скачивают" },
  "app": { "app_id": "1:…:android:…", "api_key": "…", "project_id": "…", "sender_id": "…" }
}
```

Значения `app` есть в `google-services.json` проекта. После перезапуска хоста откройте приложение один раз. Без файла в настройках приложения есть «Держать связь в фоне».

## Разработка

```sh
just web    # собрать веб
just up     # хост и воркер из исходников
just check
just test
```

`just pair` и `just pair-worker` показывают коды подключения, `just install` то же, что `./install.sh`.

Релиз выпускает тег: `git tag v0.1.0 && git push origin v0.1.0`. Тег с дефисом (`v0.2.0-rc.1`) выходит как предварительный.

- `crates/core`: копия `debil-core` с коммита `880af7c`. Наши правки видны как `git diff 8a12fcb -- crates/core`.
- `crates/pairbench`: программа `pairbench`, хост и воркер.
- `crates/desktop`: клиент на GPUI.
- `web`: веб на Svelte.
- `android`: приложение на Kotlin и Compose.
- `words`: переводы сообщений программы, их читают все клиенты.
- `docs`: план, уроки, макеты.
- `assets`: значок.
- `install.sh`, `justfile`: установка и рецепты.
