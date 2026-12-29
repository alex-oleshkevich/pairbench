<script lang="ts">
  import { onMount } from "svelte";
  import Icon from "./Icon.svelte";
  import Menu from "./Menu.svelte";
  import { fit, scale, Screen, typing } from "./screen.svelte";
  import type { DeviceAbout, Room, Row, View } from "./wire";
  import { said, t } from "./words";

  interface Props { row: Row }
  let { row }: Props = $props();

  const PHASES = { starting: t("Запускается"), booting: t("Загружается Android"), stopping: t("Выключается"), failed: t("Не запустился"), ready: t("Жду картинку") };
  const KEYS: Record<string, string> = { Enter: "enter", Backspace: "backspace", Delete: "delete", Tab: "tab", Escape: "escape", ArrowUp: "up", ArrowDown: "down", ArrowLeft: "left", ArrowRight: "right" };

  let stage: HTMLElement;
  let keys: HTMLTextAreaElement;
  let confirm = $state<HTMLDialogElement>();
  let wide = $state(0);
  let high = $state(0);
  let logged = $state(false);
  let log = $state.raw<{ lines: string[]; crashes: number } | null>(null);

  const room = (): Room => ({ width: stage.clientWidth || 400, height: stage.clientHeight || 800, scale: scale(), mobile: false });
  const screen = new Screen<DeviceAbout>(
    // svelte-ignore state_referenced_locally
    row.worker,
    (room) => ({ device: { session: row.id, room } }),
    room,
    (said: View) => {
      if ("record" in said && "crashes" in said.record) log = said.record;
    },
  );

  const about = $derived(screen.about);
  const device = $derived(about?.screen);
  const ready = $derived(device?.phase === "ready");
  const frame = $derived(screen.frame);
  const box = $derived(fit([Math.max(0, wide - 24), Math.max(0, high - 24)], frame ? [frame.width, frame.height] : (device?.size ?? [1, 2])));
  // The mark is in parts of the upright screen, so it means nothing on a turned picture.
  const mark = $derived(device?.mark && frame && frame.width < frame.height === device.size[0] < device.size[1] ? device.mark : null);

  $effect(() => {
    if (wide && high) screen.resize(room());
  });

  onMount(() => screen.start());

  const typed = typing({
    text: (text) => screen.send({ type: text }),
    key(event) {
      if (event.ctrlKey || event.metaKey) return false;
      const named = KEYS[event.key];
      if (named) screen.send({ key: named });
      else if (event.key.length === 1) screen.send({ type: event.key });
      else return false;
      return true;
    },
  });

  let held: number | null = null;
  let moved = 0;

  function touch(event: PointerEvent, down: boolean) {
    const shown = (event.currentTarget as HTMLElement).getBoundingClientRect();
    const part = (value: number) => Math.min(1, Math.max(0, value));
    screen.send({ touch: { x: part((event.clientX - shown.left) / shown.width), y: part((event.clientY - shown.top) / shown.height), down } });
  }

  function pressed(event: PointerEvent) {
    event.preventDefault();
    if (!event.isPrimary || event.button !== 0) return;
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    keys.focus({ preventScroll: true });
    held = event.pointerId;
    moved = event.timeStamp;
    touch(event, true);
  }

  function dragged(event: PointerEvent) {
    if (held !== event.pointerId || event.timeStamp - moved < 1000 / 60) return;
    moved = event.timeStamp;
    touch(event, true);
  }

  function released(event: PointerEvent) {
    if (held !== event.pointerId) return;
    held = null;
    touch(event, false);
  }

  function journal() {
    logged = !logged;
    log = null;
    if (logged) screen.send("log");
  }
</script>

{#if about && device}
<div class="tools" data-commands={t("Эмулятор")}>
  <Menu label={t("Устройство")} class="acc">
    {#snippet button()}{device?.name ?? t("Устройство")} <Icon name="chevd" size={12} />{/snippet}
    {#snippet children(close)}
      {#each about.devices as one (one.id)}
        <button class={["mi", { on: one.id === device?.id }]} onclick={() => (screen.send({ start: one.id }), close())}>{one.name}<span class="mu sm">{one.version}</span></button>
      {/each}
    {/snippet}
  </Menu>
  <span class="grow"></span>
  {#each [["back", "back", t("Назад")], ["home", "home", t("Домой")], ["recents", "max", t("Недавние")]] as const as [key, icon, name] (key)}
    <button class="ib" aria-label={name} title={name} disabled={!ready} onclick={() => screen.send({ key })}><Icon name={icon} /></button>
  {/each}
  <button class="ib" aria-label={t("Повернуть")} title={t("Повернуть")} disabled={!ready} onclick={() => screen.send("rotate")}><Icon name="rotate" /></button>
  <button class="ib" aria-label={t("Тише")} title={t("Тише")} disabled={!ready} onclick={() => screen.send({ key: "volume_down" })}><Icon name="min" /></button>
  <button class="ib" aria-label={t("Громче")} title={t("Громче")} disabled={!ready} onclick={() => screen.send({ key: "volume_up" })}><Icon name="plus" /></button>
  <button class={["acc", { lit: logged }]} aria-pressed={logged} onclick={journal}>{t("Журнал")}{#if device.crashes}<b class="er" aria-label={t("падений: {0}", device.crashes)}>{device.crashes}</b>{/if}</button>
  <button class="acc" disabled={device.phase === "stopping"} onclick={() => confirm?.showModal()}>{t("Выключить")}</button>
</div>
{/if}

{#if screen.lost}<p class="note mu" role="status">{t("Нет связи, подключаюсь")}</p>{/if}
{#if screen.problem}
  <div class="row note" role="alert">
    <span class="er grow">{said(screen.problem)}</span>
    <button class="ib" aria-label={t("Скрыть")} title={t("Скрыть")} onclick={() => (screen.problem = null)}><Icon name="x" size={12} /></button>
  </div>
{/if}
{#if device?.waiting}
  <div class="row note waiting" role="status">
    <span class="wa grow">{t("Агент ждёт, пока вы закончите")}</span>
    <button class="btn" onclick={() => screen.send("release")}>{t("Готово")}</button>
  </div>
{/if}

<div class="stage" bind:this={stage} bind:clientWidth={wide} bind:clientHeight={high}>
  <textarea bind:this={keys} class="keys" aria-label={t("Клавиатура эмулятора, Shift+Escape, чтобы выйти")} autocapitalize="off" autocomplete="off" spellcheck="false" tabindex={ready ? 0 : -1} {...typed}></textarea>
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class={["device", { off: !ready || !frame }]}
    style="left:{box.left + 12}px;top:{box.top + 12}px;width:{box.width}px;height:{box.height}px"
    onpointerdown={pressed}
    onpointermove={dragged}
    onpointerup={released}
    onpointercancel={released}
    onmousedown={(e) => e.preventDefault()}
    oncontextmenu={(e) => e.preventDefault()}
  >
    <canvas bind:this={screen.canvas} aria-label={t("Экран устройства")}></canvas>
    {#if mark}
      {const [x, y, width, height] = $derived(mark.area)}
      <div class="mark" style="left:{x * 100}%;top:{y * 100}%;width:{width * 100}%;height:{height * 100}%"><span class="sm">{mark.name}</span></div>
    {/if}
  </div>

  {#if !about}
    <p class="empty over">{t("Подключаюсь")}</p>
  {:else if !about.available}
    <p class="empty over">{t("На воркере нет Android SDK с эмулятором.")}</p>
  {:else if !device}
    <div class="list">
      {#if about.obstacle}<p class="er" role="alert">{said(about.obstacle)}</p>{/if}
      {#each about.devices as one (one.id)}
        <div class="row one">
          <span class="grow el">{one.name} <span class="mu">{one.version}</span></span>
          <button class="btn2" disabled={!!about.obstacle} aria-label={t("Запустить {0}", one.name)} onclick={() => screen.send({ start: one.id })}>{t("Запустить")}</button>
        </div>
      {:else}
        <p class="empty">{t("Эмуляторов нет")}</p>
      {/each}
    </div>
  {:else if !ready || !frame}
    <div class="empty over" role="status">
      <p>{PHASES[device.phase]}</p>
      {#if device.error}<p class="er">{said(device.error)}</p>{/if}
      {#if about.obstacle && about.obstacle !== device.error}<p class="er">{said(about.obstacle)}</p>{/if}
      {#if device.phase === "failed"}<button class="btn2" disabled={!!about.obstacle} onclick={() => screen.send({ start: device.id })}>{t("Запустить снова")}</button>{/if}
    </div>
  {/if}
</div>

{#if logged && device}
  <section class="log" aria-label={t("Журнал")}>
    <div class="bar">
      <span class="grow">{t("Журнал")}{#if log?.crashes}<span class="er">, {t("падений: {0}", log.crashes)}</span>{/if}</span>
      <button class="btn2" onclick={() => screen.send("log")}>{t("Обновить")}</button>
      <button class="ib" aria-label={t("Закрыть журнал")} title={t("Закрыть")} onclick={journal}><Icon name="x" size={12} /></button>
    </div>
    <pre>{log ? log.lines.join("\n") || t("Пусто") : t("Жду ответа")}</pre>
  </section>
{/if}

<dialog bind:this={confirm} aria-label={t("Выключить эмулятор")}>
  <form method="dialog" onsubmit={() => device && screen.send({ stop: device.id })}>
    <p>{t("Выключить {0}?", device?.name ?? "")}</p>
    <div class="row end"><button type="button" class="btn2" onclick={() => confirm?.close()}>{t("Отмена")}</button><button class="btn">{t("Выключить")}</button></div>
  </form>
</dialog>

<style>
  .tools { flex: none; min-height: 34px; display: flex; flex-wrap: wrap; align-items: center; gap: 2px; padding: 3px 8px; border-bottom: 1px solid var(--ln); }
  .tools b { font-weight: 600; }
  .lit { background: var(--acs); color: var(--ac); }
  .note { flex: none; padding: 4px 12px; border-bottom: 1px solid var(--ln); }
  .waiting { background: var(--was); }
  .stage { position: relative; flex: 1; min-height: 0; overflow: hidden; background: var(--bg); }
  .keys { position: absolute; top: 0; left: 0; width: 1px; height: 1px; opacity: 0; font-size: 16px; pointer-events: none; }
  .device { position: absolute; touch-action: none; user-select: none; box-shadow: 0 0 0 6px #23292b; border-radius: 8px; background: #000; }
  .device.off { visibility: hidden; }
  .keys:focus-visible + .device { outline: 2px solid var(--ac); outline-offset: 8px; }
  canvas { display: block; width: 100%; height: 100%; border-radius: inherit; }
  .mark { position: absolute; border: 2px solid var(--ac); border-radius: 4px; pointer-events: none; }
  .mark span { position: absolute; left: -2px; top: 100%; padding: 0 6px; border-radius: 0 0 4px 4px; background: var(--ac); color: var(--on); white-space: nowrap; }
  .over { position: absolute; inset: 0; height: fit-content; display: grid; gap: 8px; justify-items: center; }
  .list { position: absolute; inset: 0; overflow: auto; padding: 8px 12px; }
  .list .one { min-height: 34px; border-bottom: 1px solid var(--ln); }
  .log { flex: none; height: 38%; display: flex; flex-direction: column; border-top: 1px solid var(--ln); }
  pre { overflow: auto; padding: 4px 12px; white-space: pre-wrap; overflow-wrap: anywhere; }
  dialog form { display: grid; gap: 14px; min-width: min(280px, 80vw); }
  .end { justify-content: flex-end; }
  @media (pointer: coarse) { .list .one { min-height: 52px; } }
</style>
