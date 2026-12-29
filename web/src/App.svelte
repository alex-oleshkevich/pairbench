<script lang="ts">
  import { tick } from "svelte";
  import Composer from "./Composer.svelte";
  import Enter from "./Enter.svelte";
  import Feed from "./Feed.svelte";
  import Icon from "./Icon.svelte";
  import { link } from "./link.svelte";
  import Menu from "./Menu.svelte";
  import NewSession from "./NewSession.svelte";
  import Palette from "./Palette.svelte";
  import SessionMenu from "./SessionMenu.svelte";
  import SideChat, { openSide } from "./SideChat.svelte";
  import Settings from "./Settings.svelte";
  import Sidebar from "./Sidebar.svelte";
  import { folderName } from "./text.svelte";
  import Usage from "./Usage.svelte";
  import { view } from "./view.svelte";
  import type { Row } from "./wire";
  import Work from "./Work.svelte";

  const row = $derived(link.current ? link.rows.get(link.current) : undefined);
  const worker = $derived(row && link.workers.get(row.worker));
  const head = $derived(link.copy.head);
  const model = $derived(head?.models.find((m) => m.id === head.current_model)?.name ?? head?.current_model);
  const unsent = $derived(link.commands.filter((c) => !c.accepted).length);
  const waiting = $derived([...link.rows.values()].filter((r) => r.state === "waiting" && !r.archived));

  let main = $state<HTMLElement>();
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
    if (renamed && title.trim()) link.to(renamed.id, { rename: title.trim() });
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
    else if (event.altKey && event.code === "KeyN") link.open(null);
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
  <div class={["app", { open: row, bare: !view.sidebar }]}>
    <header>
      <button class="ib back" aria-label="К сессиям" onclick={() => link.open(null)}><Icon name="back" /></button>
      {#if row}
        <span class="mu project el">{folderName(row.project)}</span><span class="mu project">/</span>
        <Menu label="Действия с сессией" class="name">
          {#snippet button()}<h1 class="el">{row.title || "Новая сессия"}</h1><Icon name="chevd" size={12} />{/snippet}
          {#snippet children(close)}
            <button class="mi" onclick={() => (close(), openSide())}>Боковой чат</button>
            <SessionMenu {row} {close} rename={() => rename(row)} />
          {/snippet}
        </Menu>
        {#if row.branch}<span class="mu sm branch"><Icon name="branch" size={13} /><span class="el">{row.branch}</span></span>{/if}
      {:else}
        <h1>Pairbench</h1>
      {/if}
      <span class="grow"></span>
      <button class="mu find" onclick={() => (view.palette = true)}><Icon name="search" size={14} /><span>Команды</span> <kbd>Ctrl K</kbd></button>
      <button class="ib" aria-label="Настройки" title="Настройки" onclick={() => (view.settings = "")}><Icon name="gear" /></button>
    </header>
    {#if row}
      <div class="parts" role="tablist">
        <button role="tab" aria-selected={view.part === "agent"} onclick={() => (view.part = "agent")}>Агент</button>
        <button role="tab" aria-selected={view.part === "work"} onclick={() => (view.part = "work")}>Рабочая зона</button>
      </div>
    {/if}
    <div class="side"><Sidebar {rename} /></div>
    <main bind:this={main} data-part={view.part}>
      {#if link.current && row}
        {#key link.current}
          <section class="agent" aria-label="Агент" style:width={view.work ? `${view.split}%` : "100%"}>
            <Feed copy={link.copy} session={link.current} />
            <Composer copy={link.copy} {row} {worker} />
          </section>
          {#if view.work}
            <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
            <div
              class="divider"
              role="separator"
              tabindex="0"
              aria-label="Ширина агента"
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
        <SideChat />
      {:else}
        <NewSession />
      {/if}
    </main>
    <footer>
      <button class={["ib", { lit: view.sidebar }]} aria-label="Список сессий" title="Список сессий (Ctrl+B)" aria-pressed={view.sidebar} onclick={() => view.toggle("sidebar")}><Icon name="chat" size={14} /></button>
      <span class="el" role="status">
        {#if link.state !== "open"}
          Нет связи с хостом, подключаюсь{unsent ? `. Ждут отправки: ${unsent}` : ""}
        {:else if worker && !worker.online}
          Воркер {worker.name} не на связи
        {:else if row}
          {row.worker}
        {/if}
      </span>
      {#if waiting[0]}
        <button class="waits" onclick={() => link.go(waiting[0]!.id)}><i></i>{waiting.length} {waiting.length === 1 ? "ждёт" : "ждут"} вас</button>
      {/if}
      <span class="grow"></span>
      {#if row && head?.meta.id === row.id}{#key row.id}<Usage session={row.id} meta={head.meta} />{/key}{/if}
      {#if model}<span class="el model">{model}</span>{/if}
      {#if row}<button class={["ib work-button", { lit: view.work }]} aria-label="Рабочая зона" title="Рабочая зона (Ctrl+J)" aria-pressed={view.work} onclick={() => view.toggle("work")}><Icon name="panel" size={14} /></button>{/if}
    </footer>
  </div>
  <Palette {row} rename={() => row && rename(row)} />
{/if}

<dialog bind:this={dialog} aria-label="Название сессии" onclose={() => (renamed = null)}>
  <form method="dialog" onsubmit={renameNow}>
    <label>Название сессии <input class="field" bind:value={title} /></label>
    <div class="row"><span class="grow"></span><button type="button" class="btn2" onclick={() => dialog?.close()}>Отмена</button><button class="btn">Сохранить</button></div>
  </form>
</dialog>

{#if link.problem}
  <div class="problem ask" role="alert">
    <p>{link.problem}</p>
    <button class="btn2" onclick={() => (link.problem = null)}>Закрыть</button>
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
  .lit { background: var(--acs); color: var(--ac); }
  .waits { display: flex; align-items: center; gap: 5px; color: var(--wa); font-weight: 600; }
  .waits i { width: 8px; height: 8px; border-radius: 50%; background: var(--wa); }
  .back, .parts { display: none; }
  .problem { position: fixed; z-index: 5; right: 16px; bottom: 42px; max-width: 420px; }
  dialog form, dialog label { display: grid; gap: 12px; }
  dialog form { width: min(380px, 80vw); }
  dialog label { gap: 4px; }
  @media (pointer: coarse) {
    .app { grid-template-rows: 52px minmax(0, 1fr) 48px; }
    footer .ib { height: 44px; }
    header :global(.name), .find { height: 44px; }
    .divider::before { inset: 0 -12px; }
  }
  @media (width < 720px) {
    .app { grid-template: "head" 52px "parts" auto "main" minmax(0, 1fr) "foot" auto / minmax(0, 1fr); }
    .app:not(.open) { grid-template: "head" 52px "main" auto "side" minmax(0, 1fr) "foot" auto / minmax(0, 1fr); }
    .app.bare .side { visibility: visible; }
    .app.open .side { display: none; }
    .side { border: 0; }
    .app.open .back { display: inline-flex; }
    .project, .branch, .find kbd, .find span, .model, footer .ib { display: none; }
    footer { min-height: 26px; padding: 0 12px; }
    .parts { grid-area: parts; display: flex; border-bottom: 1px solid var(--ln); }
    .parts button { flex: 1; height: 44px; text-align: center; color: var(--mu); }
    .parts button[aria-selected="true"] { color: var(--ink); font-weight: 500; box-shadow: inset 0 -2px 0 var(--ac); }
    .divider, [data-part="agent"] .work, [data-part="work"] .agent { display: none; }
    .agent { width: 100% !important; }
  }
</style>
