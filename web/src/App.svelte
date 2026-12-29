<script lang="ts">
  import { tick, untrack } from "svelte";
  import { askProject } from "./api";
  import Composer from "./Composer.svelte";
  import Docs from "./Docs.svelte";
  import Enter from "./Enter.svelte";
  import Feed from "./Feed.svelte";
  import Flows from "./Flows.svelte";
  import Icon from "./Icon.svelte";
  import type { IconName } from "./icons";
  import Issues from "./Issues.svelte";
  import { link } from "./link.svelte";
  import Menu from "./Menu.svelte";
  import { modelsOf } from "./models.svelte";
  import NewSession from "./NewSession.svelte";
  import Palette from "./Palette.svelte";
  import { panelOf } from "./PullData.svelte";
  import AddProject from "./AddProject.svelte";
  import Reviews from "./Reviews.svelte";
  import { chosenPlace } from "./Screen.svelte";
  import SessionMenu from "./SessionMenu.svelte";
  import { openSide } from "./SideChat.svelte";
  import Settings from "./Settings.svelte";
  import Sidebar from "./Sidebar.svelte";
  import { folderName, many } from "./text.svelte";
  import { arrows, projectName } from "./rules";
  import Usage from "./Usage.svelte";
  import { view, type Screen } from "./view.svelte";
  import type { Row, Sources } from "./wire";
  import Work from "./Work.svelte";
  import { t } from "./words";

  const row = $derived(link.current ? link.rows.get(link.current) : undefined);
  const worker = $derived(row && link.workers.get(row.worker));
  const head = $derived(link.copy.head);
  const model = $derived.by(() => {
    if (!head || !row) return null;
    const id = head.current_model ?? head.meta.model;
    return modelsOf(head, row.worker, row.agent).find((m) => m.id === id)?.name ?? head.current_model;
  });
  const unsent = $derived(link.commands.filter((c) => !c.accepted).length);
  const waiting = $derived([...link.rows.values()].filter((r) => r.state === "waiting"));

  const SCREENS: [Screen, string, IconName][] = [["reviews", t("Ревью"), "pr"], ["issues", t("Задачи"), "issue"], ["docs", t("Доки"), "docs"], ["flows", t("Воркфлоу"), "flow"]];
  const place = $derived(chosenPlace());
  // The project on a screen stays when its worker goes away.
  $effect(() => {
    if (view.screen && place) view.project = place.key;
  });
  const sources = $derived(place && view.sources.get(place.key));
  const screens = $derived(SCREENS.filter(([id]) => !(id === "issues" && sources?.issues === "none") && !(id === "docs" && sources?.docs === null)));
  const flowsWaiting = $derived([...link.workers.values()].reduce((sum, w) => sum + (w.waiting ?? 0), 0));
  const asking = $derived(waiting.length + flowsWaiting);
  const unknown = $derived(link.state === "open" && place?.online && !sources ? place.key : null);

  $effect(() => {
    if (!unknown) return;
    const [worker, dir] = unknown.split("\n") as [string, string];
    askProject<Sources>(worker, dir, { sources: null }).then((said) => view.sources.set(`${worker}\n${dir}`, said), () => {});
  });

  function sessions() {
    const phone = matchMedia("(width < 720px)").matches;
    if (phone) link.open(null);
    else if (view.screen) {
      view.screen = null;
      if (!view.sidebar) view.toggle("sidebar");
    } else view.toggle("sidebar");
  }

  const composing = $derived(view.composing || !link.rows.size);
  const info = $derived(row ? panelOf(row.id, undefined).info : null);
  const local = $derived(head && row && head.meta.id === row.id && !head.meta.worktree);

  $effect(() => {
    const of = row;
    if (!of || link.state !== "open") return;
    untrack(() => {
      const panel = panelOf(of.id, undefined);
      if (!panel.info && !panel.busy) void panel.load(of);
    });
  });

  let main = $state<HTMLElement>();
  let adding = $state<string | null>(null);
  const online = $derived([...link.workers.values()].find((w) => w.online));
  const part = $derived(view.work ? view.part : "agent");
  let renamed = $state<Row | null>(null);
  let title = $state("");
  let dialog = $state<HTMLDialogElement>();

  async function rename(of: Row) {
    renamed = of;
    title = of.title;
    await tick();
    dialog?.showModal();
  }

  function renameNow() {
    if (renamed && title.trim() && title.trim() !== renamed.title) link.to(renamed.id, { rename: title.trim() });
  }

  function dragged(event: PointerEvent) {
    const divider = event.currentTarget as HTMLElement;
    if (!divider.hasPointerCapture(event.pointerId) || !main) return;
    const at = main.getBoundingClientRect();
    view.split = Math.min(75, Math.max(25, ((event.clientX - at.left) / at.width) * 100));
  }

  function nudged(event: KeyboardEvent) {
    const by = { ArrowLeft: -2, ArrowRight: 2 }[event.key];
    if (!by) return;
    view.split = Math.min(75, Math.max(25, view.split + by));
    view.keep("split");
  }

  function pressed(event: KeyboardEvent) {
    const held = event.ctrlKey || event.metaKey;
    if (held && event.code === "KeyK") view.palette = !view.palette;
    else if (held && event.code === "KeyB") view.toggle("sidebar");
    else if (held && event.code === "KeyJ") view.toggle("work");
    else if (event.altKey && event.code === "KeyN") {
      link.open(null);
      view.composing = true;
    }
    else return;
    event.preventDefault();
  }
</script>

<svelte:window onkeydown={pressed} />

{#if link.state === "refused"}
  <Enter />
{:else if view.settings !== null}
  <Settings />
{:else}
  <div class={["app", { open: (row || composing) && !view.screen, bare: !view.sidebar, screened: view.screen }]}>
    <header>
      <button class="ib back" aria-label={t("К сессиям")} onclick={() => link.open(null)}><Icon name="back" /></button>
      {#if view.screen}
        {#if place}<span class="mu project el">{folderName(place.dir)}</span><span class="mu project">/</span>{/if}
        <h1>{SCREENS.find(([id]) => id === view.screen)![1]}</h1>
      {:else if row}
        <span class="mu project el">{projectName(row.project, row.worker, link.workers.values())}</span><span class="mu project">/</span>
        <Menu label={t("Действия с сессией")} class="name">
          {#snippet button()}<h1 class="el" title={row.title}>{row.title || t("Новая сессия")}</h1><Icon name="chevd" size={12} />{/snippet}
          {#snippet children(close)}
            <button class="mi" onclick={() => (close(), openSide())}>{t("Боковой чат")}</button>
            <SessionMenu {row} {close} rename={() => rename(row)} />
          {/snippet}
        </Menu>
        {#if local}
          <span class="mu sm branch"><Icon name="branch" size={13} /><span class="el">{[row.branch ?? info?.branch, t("папка проекта")].filter(Boolean).join(", ")}</span></span>
        {:else if row.branch}<span class="mu sm branch"><Icon name="branch" size={13} /><span class="el">{row.branch}</span></span>{/if}
      {:else}
        <h1>Pairbench</h1>
      {/if}
      <span class="grow"></span>
      <button class="mu find" aria-label={t("Поиск и команды")} onclick={() => (view.palette = true)}><Icon name="search" size={14} /><span>{t("Поиск и команды")}</span> <kbd>Ctrl K</kbd></button>
      <button class="ib" aria-label={t("Настройки")} title={t("Настройки")} onclick={() => (view.settings = "")}><Icon name="gear" /></button>
    </header>
    {#if row && !view.screen}
      <!-- svelte-ignore a11y_interactive_supports_focus -->
      <div class="parts" role="tablist" onkeydown={arrows}>
        <button role="tab" tabindex={part === "agent" ? 0 : -1} aria-selected={part === "agent"} onclick={() => (view.part = "agent")}>{t("Агент")}</button>
        <button role="tab" tabindex={part === "work" ? 0 : -1} aria-selected={part === "work"} onclick={() => view.show(view.tab)}>{t("Рабочая зона")}</button>
      </div>
    {/if}
    {#if view.screen}
      {#if !place && link.state === "open"}
        <div class="empty none">
          <p>{t("Проектов пока нет")}</p>
          <button class="btn" disabled={!online} onclick={() => (adding = online!.name)}>{t("Добавить проект")}</button>
        </div>
      {:else if place}
        {#key `${view.screen}\n${place.key}`}
          {#if view.screen === "reviews"}<Reviews at={place} />{:else if view.screen === "issues"}<Issues at={place} />{:else if view.screen === "docs"}<Docs at={place} />{:else}<Flows at={place} />{/if}
        {/key}
      {/if}
    {:else}
      <div class="side"><Sidebar {rename} /></div>
      <main bind:this={main} data-part={part}>
        {#if link.current && row}
          {#key link.current}
            <section class="agent" aria-label={t("Агент")} style:width={view.work ? `${view.split}%` : "100%"}>
              <Feed copy={link.copy} session={link.current} />
              <Composer copy={link.copy} {row} {worker} />
            </section>
            {#if view.work}
              <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
              <div
                class="divider"
                role="separator"
                tabindex="0"
                aria-label={t("Ширина агента")}
                aria-orientation="vertical"
                aria-valuenow={Math.round(view.split)}
                onpointerdown={(e) => e.currentTarget.setPointerCapture(e.pointerId)}
                onpointermove={dragged}
                onpointerup={() => view.keep("split")}
                onkeydown={nudged}
              ></div>
              <div class="work"><Work {row} copy={link.copy} /></div>
            {/if}
          {/key}
        {:else}
          <NewSession />
        {/if}
      </main>
    {/if}
    <footer>
      <nav class="places" aria-label={t("Разделы")}>
        <button class={["ib", { lit: view.sidebar && !view.screen }]} aria-label={t("Список сессий")} title={t("Список сессий (Ctrl+B)")} aria-pressed={view.sidebar && !view.screen} onclick={sessions}><Icon name="chat" size={14} /><span>{t("Сессии")}</span></button>
        {#each screens as [id, name, icon] (id)}
          {const count = $derived(id === "flows" ? flowsWaiting : 0)}
          <button class={["ib", { lit: view.screen === id }]} aria-label={count ? t("{0}, ждут вас: {1}", name, count) : name} title={name} aria-pressed={view.screen === id} onclick={() => (view.screen = id)}>
            <Icon name={icon} size={14} /><span>{name}</span>{#if count}<b>{count}</b>{/if}
          </button>
        {/each}
      </nav>
      <span class={["el", { lost: link.state !== "open" }]} role="status">
        {#if link.state !== "open"}
          {t("Нет связи с хостом {0}, подключаюсь", location.host)}{unsent ? `. ${t("Ждут отправки: {0}", unsent)}` : ""}
        {:else if worker && !worker.online}
          {t("Воркер {0} не на связи", worker.name)}
        {:else if view.screen}
          {place?.worker ?? ""}
        {:else if row}
          {row.worker}
        {/if}
      </span>
      {#if asking}
        <button class="waits" onclick={() => (waiting[0] ? link.go(waiting[0].id) : (view.screen = "flows"))}><i></i>{many(asking, "ждёт вас", "ждут вас", "ждут вас")}</button>
      {/if}
      <span class="grow"></span>
      {#if !view.screen && row && head?.meta.id === row.id}<span class="all" data-commands={t("Статус")}>{#key row.id}<Usage session={row.id} meta={head.meta} compacts={!link.workers.get(row.worker)?.agents.find((a) => a.id === row.agent)?.own_modes} />{/key}</span>{/if}
      {#if !view.screen && model}<span class="el model">{model}</span>{/if}
      {#if !view.screen && row}<button class={["ib work-button", { lit: view.work }]} aria-label={t("Рабочая зона")} title={t("Рабочая зона (Ctrl+J)")} aria-pressed={view.work} onclick={() => view.toggle("work")}><Icon name="panel" size={14} /></button>{/if}
    </footer>
  </div>
{/if}
{#if adding}
  <AddProject worker={adding} added={() => (adding = null)} close={() => (adding = null)} />
{/if}
{#if link.state !== "refused"}
  <Palette {row} rename={() => row && rename(row)} />
{/if}

<dialog bind:this={dialog} aria-label={t("Название сессии")} onclose={() => (renamed = null)}>
  <form method="dialog" onsubmit={renameNow}>
    <label>{t("Название сессии")} <input class="field" bind:value={title} /></label>
    <div class="row"><span class="grow"></span><button type="button" class="btn2" onclick={() => dialog?.close()}>{t("Отмена")}</button><button class="btn">{t("Сохранить")}</button></div>
  </form>
</dialog>

{#if link.problem}
  <div class="problem ask" role="alert">
    <p>{link.problem}</p>
    <button class="btn2" onclick={() => (link.problem = null)}>{t("Закрыть")}</button>
  </div>
{/if}

<style>
  h1 { font-size: 13px; font-weight: 500; }
  .app { height: 100%; display: grid; grid-template: "head head" 34px "side main" minmax(0, 1fr) "foot foot" 26px / 226px minmax(0, 1fr); }
  .app.bare { grid-template-columns: 0 minmax(0, 1fr); }
  .bare .side { visibility: hidden; }
  header { grid-area: head; padding: 0 6px 0 8px; display: flex; align-items: center; gap: 4px; border-bottom: 1px solid var(--ln); min-width: 0; }
  header :global(.name) { min-width: 0; height: 24px; padding: 0 7px; display: flex; align-items: center; gap: 5px; border-radius: 4px; }
  header :global(.name:hover), .find:hover { background: var(--hv); }
  .project { padding-left: 7px; }
  .branch { min-width: 0; margin-left: 6px; display: flex; align-items: center; gap: 4px; }
  .find { height: 24px; padding: 0 7px; display: flex; align-items: center; gap: 5px; border-radius: 4px; white-space: nowrap; }
  kbd { font: inherit; font-size: 12px; }
  .side { grid-area: side; min-height: 0; overflow: hidden; border-right: 1px solid var(--ln); }
  main { position: relative; grid-area: main; min-width: 0; min-height: 0; display: flex; background: var(--sf); }
  .agent { min-width: 0; display: flex; flex-direction: column; }
  .divider { position: relative; flex: none; width: 1px; background: var(--ln); cursor: col-resize; touch-action: none; }
  .divider::before { content: ""; position: absolute; inset: 0 -4px; z-index: 1; }
  .divider::after { content: ""; position: absolute; top: calc(50% - 18px); left: -2px; width: 5px; height: 36px; border-radius: 3px; background: var(--ln); }
  .divider:hover::after, .divider:focus-visible::after { background: var(--ac); }
  .work { flex: 1; min-width: 0; display: flex; flex-direction: column; }
  footer { grid-area: foot; padding: 0 6px; display: flex; align-items: center; gap: 10px; border-top: 1px solid var(--ln); background: var(--bg); font-size: 12px; color: var(--mu); white-space: nowrap; min-width: 0; }
  footer .ib { height: 20px; }
  .places { display: flex; align-items: center; gap: 2px; }
  .places span { display: none; }
  .all { display: contents; }
  .places b { margin-left: 2px; color: var(--wa); font-size: 11px; }
  .none { grid-area: side / side / main / main; display: grid; gap: 10px; justify-items: center; align-content: start; }
  .lit { background: var(--acs); color: var(--ac); }
  .lost { color: var(--wa); font-weight: 600; }
  .waits { display: flex; align-items: center; gap: 5px; color: var(--wa); font-weight: 600; }
  .waits i { width: 8px; height: 8px; border-radius: 50%; background: var(--wa); }
  .back, .parts { display: none; }
  .problem { position: fixed; z-index: 5; right: 16px; bottom: 42px; max-width: 420px; }
  dialog form, dialog label { display: grid; gap: 12px; }
  dialog form { width: min(380px, 80vw); }
  dialog label { gap: 4px; }
  @media (pointer: coarse) {
    .app { grid-template-rows: 52px minmax(0, 1fr) 48px; }
    .waits { min-height: 44px; }
    footer .ib { height: 44px; }
    header :global(.name), .find { height: 44px; }
    .find { min-width: 44px; justify-content: center; }
    .divider::before { inset: 0 -12px; }
  }
  @media (pointer: coarse) and (width >= 720px) {
    .app { grid-template-columns: 280px minmax(0, 1fr); }
    .app.bare { grid-template-columns: 0 minmax(0, 1fr); }
  }
  @media (720px <= width < 1000px) {
    .app { grid-template: "head head" auto "side parts" auto "side main" minmax(0, 1fr) "foot foot" auto / 226px minmax(0, 1fr); }
    .app.bare { grid-template-columns: 0 minmax(0, 1fr); }
    .app.screened { grid-template-rows: auto 0 minmax(0, 1fr) auto; }
    header { min-height: 34px; }
    footer { min-height: 26px; }
    .parts { grid-area: parts; display: flex; border-bottom: 1px solid var(--ln); }
    .parts button { flex: 1; height: 44px; text-align: center; color: var(--mu); }
    .parts button[aria-selected="true"] { color: var(--ink); font-weight: 500; box-shadow: inset 0 -2px 0 var(--ac); }
    .find span, .find kbd, .divider, .work-button, [data-part="agent"] .work, [data-part="work"] .agent { display: none; }
    .find { min-width: 44px; justify-content: center; }
    .agent { width: 100% !important; }
  }
  @media (width < 720px) {
    .app, .app.bare { grid-template: "head" 52px "parts" auto "main" minmax(0, 1fr) "foot" auto / minmax(0, 1fr); }
    .app.bare .side { visibility: visible; }
    .app.open .side { display: none; }
    .app:not(.open) main { display: none; }
    .app:not(.open):not(.screened) { grid-template: "head" 52px "side" minmax(0, 1fr) "foot" auto / minmax(0, 1fr); }
    .side { border: 0; }
    .app.open .back { display: inline-flex; }
    .app.screened { grid-template: "head" 52px "main" minmax(0, 1fr) "foot" auto / minmax(0, 1fr); }
    .project, .branch, .find kbd, .find span, .model, .work-button { display: none; }
    footer { min-height: 26px; padding: 0 12px; flex-wrap: wrap; row-gap: 0; }
    .none { grid-area: main; }
    .places { order: 1; width: 100%; }
    footer .places .ib { flex: 1; width: auto; height: 48px; flex-direction: column; gap: 2px; font-size: 11px; }
    .places span { display: block; }
    .places b { position: absolute; margin: -22px 0 0 26px; }
    .app.open .places, .app:has(:global(.screen.open)) .places { display: none; }
    .parts { grid-area: parts; display: flex; border-bottom: 1px solid var(--ln); }
    .parts button { flex: 1; height: 44px; text-align: center; color: var(--mu); }
    .parts button[aria-selected="true"] { color: var(--ink); font-weight: 500; box-shadow: inset 0 -2px 0 var(--ac); }
    .divider, [data-part="agent"] .work, [data-part="work"] .agent { display: none; }
    .agent { width: 100% !important; }
  }
</style>
