<script module lang="ts">
  interface Tab { id: string; command: string | null; name: string }
</script>

<script lang="ts">
  import { tick, untrack } from "svelte";
  import { askWorker } from "./api";
  import Icon from "./Icon.svelte";
  import { arrows } from "./rules";
  import TerminalView from "./TerminalView.svelte";
  import { plain, t } from "./words";
  import { view } from "./view.svelte";
  import type { Project, Row } from "./wire";

  interface Props { row: Row }
  let { row }: Props = $props();

  const session = $derived(row.id);
  const worker = $derived(row.worker);
  const path = $derived(row.project);

  let tabs = $state<Tab[]>([]);
  let active = $state("");
  let loaded = $state(false);
  let failed = $state("");
  let project = $state.raw<Project | null>(null);
  let refused = $state("");
  let asked = $state.raw<{ name: string; command: string } | null>(null);
  let trusting = $state(false);
  let ctrl = $state(false);
  let tries = $state(0);
  let typing = false;
  const views: Record<string, TerminalView> = $state({});

  const KEYS = [["left", "←", t("Влево")], ["up", "↑", t("Вверх")], ["down", "↓", t("Вниз")], ["right", "→", t("Вправо")]] as const;

  $effect(() => {
    const [of, at, dir] = [session, worker, path];
    void tries;
    let stale = false;
    loaded = false;
    failed = refused = "";
    project = asked = null;
    tabs = [];
    askWorker(at, "terminals", of).then(
      (live) => {
        if (stale) return;
        const before: { tabs: Tab[]; active: string } | null = JSON.parse(sessionStorage.getItem(`pairbench.terminals.${of}`) ?? "null");
        const old = (id: string) => before?.tabs.findIndex((t) => t.id === id) ?? -1;
        for (const t of [...live].sort((a, b) => old(a.id) - old(b.id))) {
          tabs.push({ ...t, name: before?.tabs[old(t.id)]?.name ?? t.command ?? shell() });
        }
        if (!tabs.length && view.run?.session !== of) add(null);
        else active = tabs.find((t) => t.id === before?.active)?.id ?? tabs[0]?.id ?? "";
        loaded = true;
        if (typing && document.activeElement?.id === "work-tab-terminal") void choose(active);
        typing = false;
      },
      (error: Error) => {
        if (!stale) failed = error.message;
      },
    );
    askWorker(at, "project", dir).then(
      (answer) => {
        if (!stale) project = answer;
      },
      (error: Error) => {
        if (!stale) refused = error.message;
      },
    );
    return () => void (stale = true);
  });

  $effect(() => {
    if (loaded) sessionStorage.setItem(`pairbench.terminals.${session}`, JSON.stringify({ tabs, active }));
  });

  $effect(() => {
    const wanted = view.run;
    if (!loaded || !project || wanted?.session !== session) return;
    view.run = null;
    untrack(() => start(wanted.command, wanted.command));
  });

  function shell() {
    let n = 1;
    while (tabs.some((tab) => tab.name === t("Терминал {0}", n))) n++;
    return t("Терминал {0}", n);
  }

  const label = (tab: Tab) => Object.entries(project?.about.buttons ?? {}).find(([, c]) => c === tab.command)?.[0] ?? tab.name;

  function add(command: string | null) {
    const id = crypto.randomUUID();
    tabs.push({ id, command, name: command ?? shell() });
    active = id;
  }

  export function focus() {
    if (loaded) void choose(active);
    else typing = true;
  }

  async function choose(id: string) {
    active = id;
    await tick();
    views[id]?.focus();
  }

  function open(command: string | null) {
    add(command);
    choose(active);
  }

  function start(name: string, command: string) {
    refused = "";
    if (project?.trusted) open(command);
    else asked = { name, command };
  }

  async function trust() {
    const [wanted, of, at, dir] = [asked!, session, worker, path];
    trusting = true;
    refused = "";
    try {
      await askWorker(at, "trust", [dir, true]);
      if (of !== session || asked !== wanted) return;
      project = { ...project!, trusted: true };
      asked = null;
      open(wanted.command);
    } catch (error) {
      if (of === session) refused = (error as Error).message;
    } finally {
      trusting = false;
    }
  }

  function close(at: number) {
    const { id } = tabs[at]!;
    if (!views[id]?.close()) return;
    tabs.splice(at, 1);
    delete views[id];
    if (active === id) active = tabs[Math.min(at, tabs.length - 1)]?.id ?? "";
  }

  function again(at: number) {
    const id = crypto.randomUUID();
    delete views[tabs[at]!.id];
    tabs[at] = { ...tabs[at]!, id };
    choose(id);
  }

  function hand() {
    const text = views[active]?.output();
    if (!text) return;
    const fence = text.includes("```") ? "````" : "```";
    view.insert = { session, text: `${t("Вывод терминала:")}\n${fence}\n${text}\n${fence}` };
    view.part = "agent";
  }
</script>

<div class="bar" data-commands={t("Терминал")}>
  <div class="buttons">
    {#each Object.entries(project?.about.buttons ?? {}) as [name, command], n (name)}
      <button class="btn2" title={command} disabled={!loaded} onclick={() => start(name, command)}>
        {#if !n}<Icon name="play" size={12} />{/if}
        {name}
      </button>
    {/each}
  </div>
  <span class="grow"></span>
  <button class="btn2" title={t("Выделенное или последние 100 строк")} disabled={!active} onclick={hand}>{t("Вставить в сообщение")}</button>
</div>

<div class="names" data-commands={t("Терминал")}>
  <!-- svelte-ignore a11y_interactive_supports_focus -->
  <div class="list" role="tablist" aria-label={t("Терминалы")} onkeydown={arrows}>
    {#each tabs as tab, at (tab.id)}
      <span class={["name", { on: tab.id === active }]} role="presentation">
        <button role="tab" class="el" id="term-tab-{tab.id}" aria-controls="term-{tab.id}" aria-selected={tab.id === active} tabindex={tab.id === active ? 0 : -1} title={tab.command ?? tab.name} onclick={() => choose(tab.id)}>{label(tab)}</button>
        <button class="ib" aria-label={t("Закрыть {0}", label(tab))} title={t("Закрыть")} onclick={() => close(at)}><Icon name="x" size={12} /></button>
      </span>
    {/each}
  </div>
  <button class="ib" aria-label={t("Новый терминал")} title={t("Новый терминал")} disabled={!loaded} onclick={() => open(null)}><Icon name="plus" size={14} /></button>
</div>

{#if asked}
  <div class="ask trust" role="group" aria-label={t("Доверие проекту")}>
    <p>{t("Проект ещё не доверенный. «{0}» выполнит на воркере:", asked.name)}</p>
    <pre>{plain(asked.command)}</pre>
    <div class="row">
      <span class="grow"></span>
      <button class="btn2" onclick={() => (asked = null)}>{t("Отмена")}</button>
      <button class="btn" disabled={trusting} onclick={trust}>{t("Доверять и запустить")}</button>
    </div>
  </div>
{/if}
{#if refused}<p class="er note" role="alert">{refused}</p>{/if}

<div class="stack">
  {#if failed}
    <div class="empty">
      <p class="er" role="alert">{failed}</p>
      <button class="btn2" onclick={() => tries++}>{t("Повторить")}</button>
    </div>
  {:else if loaded && !tabs.length}
    <p class="empty">{t("Терминалов нет")}</p>
  {/if}
  {#each tabs as tab, at (tab.id)}
    <div class={["one", { off: tab.id !== active }]} id="term-{tab.id}" role="tabpanel" aria-labelledby="term-tab-{tab.id}">
      <TerminalView bind:this={views[tab.id]} bind:ctrl {session} {worker} id={tab.id} command={tab.command} again={() => again(at)} />
    </div>
  {/each}
</div>

{#if active}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="keys" onpointerdown={(e) => e.preventDefault()}>
    <button onclick={() => views[active]?.press("esc")}>Esc</button>
    <button onclick={() => views[active]?.press("tab")}>Tab</button>
    <button aria-pressed={ctrl} onclick={() => (ctrl = !ctrl)}>Ctrl</button>
    {#each KEYS as [key, sign, name] (key)}
      <button aria-label={name} onclick={() => views[active]?.press(key)}>{sign}</button>
    {/each}
  </div>
{/if}

<style>
  .bar { height: auto; min-height: 34px; padding-block: 3px; }
  .buttons { min-width: 0; display: flex; flex-wrap: wrap; gap: 6px; }
  .buttons button { display: flex; align-items: center; gap: 5px; }
  .names { flex: none; display: flex; align-items: center; gap: 2px; padding: 2px 8px; border-bottom: 1px solid var(--ln); }
  .list { min-width: 0; display: flex; gap: 2px; overflow-x: auto; scrollbar-width: none; }
  .name { flex: none; display: flex; align-items: center; border-radius: 4px; color: var(--mu); }
  .name.on { background: var(--hv); color: var(--ink); font-weight: 500; }
  .name [role="tab"] { max-width: 180px; height: 24px; padding: 0 4px 0 8px; }
  .name .ib { width: 22px; }
  .trust { flex: none; margin: 8px; }
  .trust pre { max-height: 120px; overflow: auto; white-space: pre-wrap; overflow-wrap: anywhere; }
  .trust .row { flex-wrap: wrap; justify-content: end; }
  .note { flex: none; padding: 4px 12px; }
  .stack { position: relative; flex: 1; min-height: 0; display: flex; }
  .one { position: absolute; inset: 0; display: flex; flex-direction: column; }
  .one.off { visibility: hidden; }
  .empty button { margin-top: 8px; }
  .keys { display: none; }
  @media (pointer: coarse) {
    .bar { min-height: 52px; }
    .name [role="tab"] { height: 44px; }
    .name .ib { width: 44px; }
    .keys { flex: none; display: flex; background: var(--term); color: var(--termi); }
    .keys button { flex: 1; min-width: 44px; height: 48px; text-align: center; font-family: var(--mono); border-radius: 4px; }
    .keys button[aria-pressed="true"] { background: var(--acs); color: var(--ac); }
  }
</style>
