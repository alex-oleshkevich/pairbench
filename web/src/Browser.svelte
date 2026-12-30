<script lang="ts">
  import { onMount } from "svelte";
  import { askHost, askSession } from "./api";
  import Icon from "./Icon.svelte";
  import { arrows } from "./rules";
  import { fit, scale, Screen, typing } from "./remote.svelte";
  import { view } from "./view.svelte";
  import type { BrowserAbout, BrowserInput, BrowserRecord, Room, Row, View } from "./wire";
  import { t } from "./words";

  interface Props { row: Row }
  let { row }: Props = $props();

  const PART = 192 * 1024;
  type Element = NonNullable<Extract<View, { element: unknown }>["element"]>;

  let stage: HTMLElement;
  let keys: HTMLTextAreaElement;
  let addressBox = $state<HTMLInputElement>();
  let wide = $state(0);
  let high = $state(0);
  let mobile = $state(false);
  let address = $state<string | null>(null);
  let pick = $state.raw<"armed" | "sent" | { element: Element; url: string } | null>(null);
  let question = $state("");
  let logged = $state(false);
  let record = $state.raw<BrowserRecord | null>(null);
  let uploading = $state(false);

  const room = (): Room => ({ ...(mobile ? { width: 390, height: 844 } : { width: stage.clientWidth || 800, height: stage.clientHeight || 600 }), scale: scale(), mobile });
  const screen = new Screen<BrowserAbout>(
    // svelte-ignore state_referenced_locally
    row.worker,
    (room) => ({ browser: { session: row.id, room } }),
    room,
    heard,
  );

  const about = $derived(screen.about);
  const tab = $derived(about?.tabs.find((t) => t.id === about.tab));
  const id = $derived(tab?.id);
  const url = $derived(tab?.url);
  const errors = $derived(tab?.errors);
  const size = $derived<[number, number]>(tab?.size ?? [1, 1]);
  const box = $derived(fit([wide, high], size, 1));
  const local = $derived.by(() => {
    const at = url ? URL.parse(url) : null;
    return at && ["localhost", "127.0.0.1", "[::1]"].includes(at.hostname) && at.protocol.startsWith("http") ? at : null;
  });

  $effect(() => {
    mobile;
    if (wide && high) screen.resize(room());
  });

  $effect(() => {
    id;
    url;
    address = null;
    pick = null;
  });

  $effect(() => {
    errors;
    if (logged && id) screen.send("record");
  });

  onMount(() => screen.start());

  function heard(said: View) {
    if ("element" in said) {
      if (pick !== "sent") return;
      pick = said.element && { element: said.element, url: url ?? "" };
      if (!pick) screen.problem = t("В этом месте нет элемента.");
      question = "";
    } else if ("picture" in said) {
      const data = Uint8Array.from(atob(said.picture.split(",").pop()!), (c) => c.charCodeAt(0));
      view.insert = { session: row.id, text: "", fresh: [new File([data], "snapshot.png", { type: "image/png" })] };
      view.part = "agent";
    } else if ("record" in said && "loads" in said.record) record = said.record;
  }

  const input = (what: BrowserInput) => screen.send({ input: what });

  const typed = typing({
    text: (text) => input({ text }),
    compose: (text) => input({ compose: text }),
    key(event) {
      if (pick && event.key === "Escape") pick = null;
      else if (event.key.length === 1 && !event.ctrlKey && !event.metaKey) input({ text: event.key });
      else input({ key: { key: event.key, modifiers: (event.altKey ? 1 : 0) | (event.ctrlKey ? 2 : 0) | (event.metaKey ? 4 : 0) | (event.shiftKey ? 8 : 0) } });
      return true;
    },
  });

  function at(event: MouseEvent) {
    const shown = (event.currentTarget as HTMLElement).getBoundingClientRect();
    const part = (value: number, of: number, to: number) => Math.round(Math.min(to - 1, Math.max(0, (value / of) * to)));
    return { x: part(event.clientX - shown.left, shown.width, size[0]), y: part(event.clientY - shown.top, shown.height, size[1]) };
  }

  let pressed = { time: 0, x: 0, y: 0, clicks: 0 };
  let finger: { id: number; x: number; y: number; scrolled: boolean } | null = null;
  let moving: { x: number; y: number; held: boolean } | null = null;

  function down(event: PointerEvent) {
    event.preventDefault();
    if (!event.isPrimary || event.button !== 0) return;
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    if (event.pointerType === "touch") {
      finger = { id: event.pointerId, x: event.clientX, y: event.clientY, scrolled: false };
      return;
    }
    keys.focus({ preventScroll: true });
    if (pick) return choosing(event);
    const near = event.timeStamp - pressed.time < 500 && Math.hypot(event.clientX - pressed.x, event.clientY - pressed.y) < 5;
    pressed = { time: event.timeStamp, x: event.clientX, y: event.clientY, clicks: near ? pressed.clicks + 1 : 1 };
    input({ down: { ...at(event), clicks: pressed.clicks } });
  }

  function choosing(event: PointerEvent) {
    if (pick !== "armed") return;
    pick = "sent";
    screen.send({ pick: at(event) });
  }

  function move(event: PointerEvent) {
    if (event.pointerType === "touch") {
      if (finger?.id !== event.pointerId) return;
      const [dx, dy] = [finger.x - event.clientX, finger.y - event.clientY];
      if (!finger.scrolled && Math.hypot(dx, dy) < 8) return;
      finger = { ...finger, x: event.clientX, y: event.clientY, scrolled: true };
      const by = size[0] / box.width;
      input({ wheel: { ...at(event), dx: Math.round(dx * by), dy: Math.round(dy * by) } });
      return;
    }
    if (pick) return;
    const waiting = moving;
    moving = { ...at(event), held: (event.buttons & 1) === 1 };
    if (!waiting) requestAnimationFrame(flush);
  }

  function flush() {
    if (moving) input({ move: moving });
    moving = null;
  }

  function up(event: PointerEvent) {
    if (event.pointerType === "touch") {
      const tapped = finger?.id === event.pointerId && !finger.scrolled;
      finger = null;
      if (!tapped) return;
      keys.focus({ preventScroll: true });
      if (pick) return choosing(event);
      input({ down: { ...at(event), clicks: 1 } });
    } else if (pick || event.button !== 0) return;
    flush();
    input({ up: { ...at(event), clicks: event.pointerType === "touch" ? 1 : pressed.clicks } });
  }

  function wheel(event: WheelEvent) {
    event.preventDefault();
    const by = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? size[1] : 1;
    input({ wheel: { ...at(event), dx: Math.round(event.deltaX * by), dy: Math.round(event.deltaY * by) } });
  }

  function go(event: SubmitEvent) {
    event.preventDefault();
    const to = (address ?? url ?? "").trim();
    if (!to) return;
    screen.open(tab ? { go: to } : { open: to });
    addressBox?.blur();
  }

  function another() {
    screen.open({ open: "about:blank" });
    addressBox?.focus();
  }

  async function openHere(of: URL) {
    // Opened at once, or the browser takes it for a popup.
    const other = window.open("about:blank");
    try {
      const port = await askHost("port", { worker: row.worker, port: Number(of.port || (of.protocol === "https:" ? 443 : 80)) });
      const to = `${of.protocol}//${location.hostname}:${port}${of.pathname}${of.search}${of.hash}`;
      if (!other) screen.problem = t("Браузер не открыл вкладку. Адрес: {0}", to);
      else {
        other.opener = null;
        other.location.href = to;
      }
    } catch (error) {
      other?.close();
      screen.problem = (error as Error).message;
    }
  }

  function fenced(text: string, language = "") {
    const fence = text.includes("```") ? "````" : "```";
    return `${fence}${language}\n${text}\n${fence}`;
  }

  function hand(text: string) {
    view.insert = { session: row.id, text };
    view.part = "agent";
  }

  function describe(event: SubmitEvent) {
    event.preventDefault();
    if (typeof pick !== "object" || !pick) return;
    const { element, url } = pick;
    hand([
      t("Элемент на странице {0}", url),
      t("Селектор: `{0}`", element.selector),
      element.components.length ? t("Компоненты: {0}", element.components.join(" > ")) : "",
      fenced(element.html, "html"),
      question.trim(),
    ].filter(Boolean).join("\n"));
    pick = null;
  }

  const bad = (load: BrowserRecord["loads"][number]) => !!load.failure || load.status >= 400;

  function handErrors() {
    if (!record) return;
    const lines = [
      ...record.lines.filter((l) => l.level === "error").map((l) => `${l.text}${l.place ? ` (${l.place})` : ""}`),
      ...record.loads.filter(bad).map((l) => `${l.method} ${l.url}: ${l.failure || l.status}`),
    ];
    hand(`${t("Ошибки на странице {0}", url ?? "")}\n${fenced(lines.join("\n"))}`);
  }

  const failed = $derived(!!record && (record.lines.some((l) => l.level === "error") || record.loads.some(bad)));

  function answer(accept: boolean, form: HTMLFormElement | null) {
    const field = form?.elements.namedItem("said") as HTMLInputElement | null;
    screen.send({ answer: { accept, text: field?.value ?? null } });
  }

  async function give(picker: HTMLInputElement) {
    const [of, on] = [id, row];
    const chosen = [...(picker.files ?? [])];
    picker.value = "";
    uploading = true;
    try {
      const paths: string[] = [];
      for (const file of chosen) {
        const name = `${Date.now().toString(36)}-${file.name}`;
        let path = "";
        for (let from = 0; from === 0 || from < file.size; from += PART) {
          const part = new Uint8Array(await file.slice(from, from + PART).arrayBuffer());
          let raw = "";
          for (const byte of part) raw += String.fromCharCode(byte);
          path = await askSession(on, "keep", { name, from, data: btoa(raw) });
        }
        paths.push(path);
      }
      if (of === id && tab?.files != null) screen.send({ give: paths });
    } catch (error) {
      screen.problem = (error as Error).message;
    } finally {
      uploading = false;
    }
  }

  const percent = (value: number, of: number) => `${(value / of) * 100}%`;
  const place = ([x, y, width, height]: [number, number, number, number]) => `left:${percent(x, size[0])};top:${percent(y, size[1])};width:${percent(width, size[0])};height:${percent(height, size[1])}`;
  const focused = (element: HTMLElement) => element.focus();
</script>

<svelte:window onkeydown={(e) => e.key === "Escape" && (pick = null)} />

{#if about && about.tabs.length > 1}
  <!-- svelte-ignore a11y_interactive_supports_focus -->
  <div class="pages" role="tablist" aria-label={t("Страницы")} onkeydown={arrows}>
    {#each about.tabs as page (page.id)}
      <span class={["page", { on: page.id === about.tab }]} role="presentation">
        <button role="tab" class="el" aria-selected={page.id === about.tab} tabindex={page.id === about.tab ? 0 : -1} title={page.url} onclick={() => screen.send({ tab: page.id })}>
          {#if page.agent}<i title={t("Страница агента")}></i>{/if}{page.title || page.url || t("Новая страница")}
        </button>
        <button class="ib" aria-label={t("Закрыть {0}", page.title || page.url)} title={t("Закрыть")} onclick={() => screen.send({ close: page.id })}><Icon name="x" size={12} /></button>
      </span>
    {/each}
    <button class="ib" aria-label={t("Новая страница")} title={t("Новая страница")} onclick={another}><Icon name="plus" size={14} /></button>
  </div>
{/if}

<div class={["tools", { local }]} data-commands={t("Браузер")}>
  <button class="ib" aria-label={t("Назад")} title={t("Назад")} disabled={!tab} onclick={() => screen.send({ step: -1 })}><Icon name="back" /></button>
  <button class="ib" aria-label={t("Вперёд")} title={t("Вперёд")} disabled={!tab} onclick={() => screen.send({ step: 1 })}><Icon name="chev" /></button>
  {#if tab?.loading}
    <button class="ib" aria-label={t("Остановить")} title={t("Остановить загрузку")} onclick={() => screen.send("release")}><Icon name="x" /></button>
  {:else}
    <button class="ib" aria-label={t("Обновить")} title={t("Обновить")} disabled={!tab} onclick={() => screen.send("reload")}><Icon name="reload" /></button>
  {/if}
  <form onsubmit={go}>
    <input
      bind:this={addressBox}
      class="field"
      aria-label={t("Адрес")}
      placeholder={t("Адрес")}
      autocapitalize="off"
      autocomplete="off"
      spellcheck="false"
      disabled={about?.available === false}
      value={address ?? (url === "about:blank" ? "" : (url ?? ""))}
      oninput={(e) => (address = e.currentTarget.value)}
      onfocus={(e) => e.currentTarget.select()}
      onkeydown={(e) => e.key === "Escape" && (address = null)}
    />
  </form>
  {#if about && about.tabs.length === 1}
    <button class="ib" aria-label={t("Новая страница")} title={t("Новая страница")} onclick={another}><Icon name="plus" /></button>
  {/if}
  <button class={["ib", { lit: mobile }]} aria-label={mobile ? t("Компьютер") : t("Телефон")} title={mobile ? t("Показать как на компьютере") : t("Показать как на телефоне")} aria-pressed={mobile} onclick={() => (mobile = !mobile)}><Icon name="phone" /></button>
  <button class={["ib", { lit: pick }]} aria-label={t("Указать элемент")} title={t("Указать элемент")} aria-pressed={!!pick} disabled={!tab} onclick={() => (pick = pick ? null : "armed")}><Icon name="pick" /></button>
  <button class={["acc", { lit: logged }]} aria-pressed={logged} disabled={!tab} onclick={() => ((logged = !logged), (record = null))}>{t("Консоль")}{#if errors}<b class="er" aria-label={t("ошибок: {0}", errors)}>{errors}</b>{/if}</button>
  <button class="acc" disabled={!tab} onclick={() => screen.send("picture")}>{t("Снимок в сообщение")}</button>
  {#if local}
    <button class="btn2 here" aria-label={t("Открыть на этом устройстве")} title={t("Открыть на этом устройстве")} onclick={() => openHere(local)}><Icon name="ext" size={14} /><span>{t("Открыть на этом устройстве")}</span></button>
  {/if}
</div>

{#if screen.lost}<p class="note mu" role="status">{t("Нет связи, подключаюсь")}</p>{/if}
{#if screen.problem}
  <div class="row note" role="alert">
    <span class="er grow">{screen.problem}</span>
    <button class="ib" aria-label={t("Скрыть")} title={t("Скрыть")} onclick={() => (screen.problem = null)}><Icon name="x" size={12} /></button>
  </div>
{/if}

<div class="stage" bind:this={stage} bind:clientWidth={wide} bind:clientHeight={high}>
  <textarea bind:this={keys} class="keys" aria-label={t("Клавиатура страницы, Shift+Escape, чтобы выйти")} autocapitalize="off" autocomplete="off" spellcheck="false" tabindex={tab ? 0 : -1} {...typed}></textarea>
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class={["page-box", { off: !tab || !screen.frame, picking: pick }]}
    style="left:{box.left}px;top:{box.top}px;width:{box.width}px;height:{box.height}px"
    onpointerdown={down}
    onpointermove={move}
    onpointerup={up}
    onpointercancel={() => (finger = null)}
    onmousedown={(e) => e.preventDefault()}
    oncontextmenu={(e) => e.preventDefault()}
    onwheel={wheel}
  >
    <canvas bind:this={screen.canvas} aria-label={tab?.title || t("Страница")}></canvas>
    {#if tab?.busy && tab.pointer}
      {#key tab.pointer.turn}<i class="pointer" style="left:{percent(tab.pointer.x, size[0])};top:{percent(tab.pointer.y, size[1])}"></i>{/key}
    {/if}
    {#if typeof pick === "object" && pick}
      <div class="rect" style={place(pick.element.rect)}></div>
    {/if}
  </div>

  {#if !about}
    <p class="empty over">{t("Подключаюсь")}</p>
  {:else if !about.available}
    <p class="empty over">{t("На воркере нет Chromium. Установите Chromium, Chrome, Brave или Edge.")}</p>
  {:else if !tab}
    <p class="empty over">{screen.opening ? t("Открываю страницу") : t("Откройте сайт или попросите агента.")}</p>
  {/if}

  {#if tab?.busy}<p class="float caption" role="status">{t("Агент работает в браузере")}</p>{/if}
  {#if pick === "armed" || pick === "sent"}
    <p class="float caption" role="status">{t("Щёлкните по элементу. Escape отменяет.")}</p>
  {:else if pick}
    <form class="float ask-about" onsubmit={describe}>
      <code class="el">{pick.element.selector}</code>
      <div class="row">
        <input class="field" aria-label={t("Что с ним сделать?")} placeholder={t("Что с ним сделать?")} bind:value={question} {@attach focused} />
        <button class="btn">{t("Вставить в сообщение")}</button>
        <button type="button" class="ib" aria-label={t("Отменить")} title={t("Отменить")} onclick={() => (pick = null)}><Icon name="x" /></button>
      </div>
    </form>
  {/if}

  {#if tab?.choice}
    {const [x, y, width, height] = $derived(tab.choice.place)}
    {const above = $derived(box.top + ((y + height / 2) / size[1]) * box.height > high / 2)}
    <button class="shade clear" aria-label={t("Закрыть список")} onclick={() => screen.send({ choose: null })}></button>
    <div
      class="choice"
      role="listbox"
      aria-label={t("Выбор на странице")}
      tabindex="-1"
      {@attach (list) => (list.querySelector<HTMLElement>('[aria-selected="true"]') ?? list.querySelector<HTMLElement>("button:not(:disabled)"))?.focus()}
      style="left:{Math.max(4, Math.min(box.left + (x / size[0]) * box.width, wide - 204))}px;min-width:{Math.max(200, (width / size[0]) * box.width)}px;{above
        ? `bottom:${high - box.top - (y / size[1]) * box.height}px;max-height:${box.top + (y / size[1]) * box.height - 4}px`
        : `top:${box.top + ((y + height) / size[1]) * box.height}px;max-height:${high - box.top - ((y + height) / size[1]) * box.height - 4}px`}"
      onkeydown={(e) => {
        if (e.key === "Escape") screen.send({ choose: null });
        if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
        e.preventDefault();
        const all = [...e.currentTarget.querySelectorAll<HTMLElement>("button:not(:disabled)")];
        all.at((all.indexOf(document.activeElement as HTMLElement) + (e.key === "ArrowDown" ? 1 : -1)) % all.length)?.focus();
      }}
    >
      {#each tab.choice.options as option, n (n)}
        {#if option.group && option.group !== tab.choice.options[n - 1]?.group}<p class="mu sm group">{option.group}</p>{/if}
        <button class={["mi", { on: option.chosen }]} role="option" aria-selected={option.chosen} disabled={option.disabled} onclick={() => screen.send({ choose: n })}>{option.text}</button>
      {/each}
    </div>
  {/if}

  {#if tab?.crashed}
    <div class="shade">
      <div class="card" role="alert">
        <p>{t("Страница упала")}</p>
        <div class="row end"><button class="btn" onclick={() => screen.send("reload")}>{t("Открыть снова")}</button></div>
      </div>
    </div>
  {:else if tab?.dialog}
    {const dialog = $derived(tab.dialog)}
    <div class="shade">
      {#key `${tab.id} ${dialog.kind} ${dialog.text}`}
        <div class="card" role="alertdialog" aria-label={t("Сообщение страницы")}>
        <form onsubmit={(e) => (e.preventDefault(), answer(true, e.currentTarget))} {@attach (form) => form.querySelector<HTMLElement>("input, .btn")?.focus()}>
          <p>{dialog.text}</p>
          {#if dialog.kind === "prompt"}
            <input class="field" name="said" aria-label={t("Ответ")} value={dialog.answer} />
          {/if}
          <div class="row end">
            {#if dialog.kind !== "alert"}<button type="button" class="btn2" onclick={(e) => answer(false, e.currentTarget.form)}>{t("Отмена")}</button>{/if}
            <button class="btn">{dialog.kind === "alert" ? t("Понятно") : t("ОК")}</button>
          </div>
        </form>
        </div>
      {/key}
    </div>
  {:else if tab && tab.files !== null}
    <div class="shade">
      <div class="card" role="dialog" aria-label={t("Выбор файла")}>
        <p>{tab.files ? t("Страница ждёт файлы") : t("Страница ждёт файл")}</p>
        <div class="row end">
          <button class="btn2" onclick={() => screen.send({ give: [] })}>{t("Отмена")}</button>
          <label class="btn pick-file">{uploading ? t("Загружаю") : t("Выбрать")}<input type="file" multiple={tab.files} disabled={uploading} onchange={(e) => give(e.currentTarget)} /></label>
        </div>
      </div>
    </div>
  {/if}
</div>

{#if logged}
  <section class="console" aria-label={t("Консоль")}>
    <div class="bar">
      <span class="grow">{t("Консоль")}</span>
      <button class="btn2" onclick={() => screen.send("record")}>{t("Обновить")}</button>
      <button class="btn2" disabled={!failed} onclick={handErrors}>{t("Вставить в сообщение")}</button>
      <button class="ib" aria-label={t("Закрыть консоль")} title={t("Закрыть")} onclick={() => (logged = false)}><Icon name="x" size={12} /></button>
    </div>
    <div class="lines">
      {#if !record}
        <p class="mu">{t("Жду ответа")}</p>
      {:else}
        {#each record.lines as line, n (n)}
          <p class={{ er: line.level === "error", wa: line.level === "warning" }}>{line.text} <span class="mu">{line.place}</span></p>
        {/each}
        {#each record.loads as load, n (n)}
          <p class={["load", { er: bad(load) }]}><span>{load.failure || load.status || "…"}</span><span>{load.method}</span><span class="el grow" title={load.url}>{load.url}</span><span class="mu">{load.time === null ? "" : t("{0} мс", Math.round(load.time))}</span></p>
        {/each}
        {#if !record.lines.length && !record.loads.length}<p class="mu">{t("Пусто")}</p>{/if}
      {/if}
    </div>
  </section>
{/if}

<style>
  .pages { flex: none; display: flex; align-items: center; gap: 2px; padding: 3px 8px; border-bottom: 1px solid var(--ln); overflow-x: auto; }
  .page { display: flex; align-items: center; min-width: 0; max-width: 200px; flex: 0 1 auto; border-radius: 5px; color: var(--mu); }
  .page.on { background: var(--hv); color: var(--ink); }
  .page [role="tab"] { padding: 0 4px 0 9px; min-width: 40px; height: 24px; }
  .page i { display: inline-block; width: 6px; height: 6px; margin-right: 5px; border-radius: 50%; background: var(--ac); }
  .tools { flex: none; display: flex; flex-wrap: wrap; align-items: center; gap: 2px; padding: 3px 8px; border-bottom: 1px solid var(--ln); container-type: inline-size; }
  .tools form { flex: 1 1 140px; min-width: 0; margin: 0 4px; }
  .tools .field { height: 28px; }
  .tools b { font-weight: 600; }
  .here { display: inline-flex; align-items: center; gap: 6px; margin-left: 4px; }
  @container (width < 720px) {
    .here { padding: 0 6px; }
    .here span { display: none; }
  }
  .lit { background: var(--acs); color: var(--ac); }
  .note { flex: none; padding: 4px 12px; border-bottom: 1px solid var(--ln); }
  .stage { position: relative; flex: 1; min-height: 0; overflow: hidden; background: var(--bg); }
  .keys { position: absolute; top: 0; left: 0; width: 1px; height: 1px; opacity: 0; font-size: 16px; pointer-events: none; }
  .page-box { position: absolute; touch-action: none; cursor: default; user-select: none; background: #fff; }
  .page-box.off { visibility: hidden; }
  .page-box.picking { cursor: crosshair; }
  .keys:focus-visible + .page-box { outline: 2px solid var(--ac); outline-offset: -2px; }
  canvas { display: block; width: 100%; height: 100%; }
  .pointer { position: absolute; width: 18px; height: 18px; margin: -9px; border: 2px solid #fff; border-radius: 50%; background: var(--ac); box-shadow: 0 0 0 2px var(--ac); pointer-events: none; animation: tap 0.4s ease-out; }
  @keyframes tap { from { transform: scale(2); opacity: 0.3; } }
  @media (prefers-reduced-motion: reduce) { .pointer { animation: none; } }
  .rect { position: absolute; outline: 2px solid var(--ac); outline-offset: 3px; border-radius: 3px; pointer-events: none; }
  .over { position: absolute; inset: 0; height: fit-content; }
  .float { position: absolute; bottom: 14px; left: 50%; translate: -50%; width: max-content; max-width: calc(100% - 20px); border: 1px solid var(--ln); border-radius: 7px; background: var(--sf); box-shadow: 0 8px 24px rgb(16 20 21 / 0.18); }
  .caption { padding: 6px 12px; pointer-events: none; }
  .ask-about { display: grid; gap: 6px; padding: 8px; width: 440px; }
  .shade { position: absolute; inset: 0; display: grid; place-items: center; background: rgb(16 20 21 / 0.35); overflow: auto; }
  .clear { background: none; cursor: default; }
  .card { display: grid; gap: 12px; width: min(340px, calc(100% - 24px)); padding: 16px; border: 1px solid var(--ln); border-radius: 9px; background: var(--sf); box-shadow: 0 16px 48px rgb(16 20 21 / 0.28); }
  .card form { display: grid; gap: 12px; }
  .card p { overflow-wrap: anywhere; white-space: pre-wrap; }
  .end { justify-content: flex-end; }
  .pick-file { position: relative; display: inline-flex; align-items: center; cursor: pointer; }
  .pick-file input { position: absolute; inset: 0; opacity: 0; cursor: pointer; }
  .pick-file:focus-within { outline: 2px solid var(--ac); outline-offset: 1px; }
  .choice { position: absolute; overflow: auto; padding: 4px; max-width: calc(100% - 8px); border: 1px solid var(--ln); border-radius: 7px; background: var(--sf); box-shadow: 0 8px 24px rgb(16 20 21 / 0.18); }
  .group { padding: 4px 9px 0; }
  .console { flex: none; height: 38%; display: flex; flex-direction: column; border-top: 1px solid var(--ln); }
  .lines { overflow: auto; padding: 4px 12px; font-family: var(--mono); font-size: 12px; }
  .lines p { overflow-wrap: anywhere; padding: 1px 0; }
  .load { display: flex; gap: 8px; }
  @media (pointer: coarse) {
    .tools .field { height: 44px; }
    .tools form { flex-basis: 100%; order: -2; margin: 0; }
    .tools.local form { flex-basis: calc(100% - 46px); }
    .here { order: -1; width: 44px; margin: 0; justify-content: center; }
    .page [role="tab"] { height: 44px; }
    .tools .acc:disabled { opacity: 0.5; }
  }
</style>
