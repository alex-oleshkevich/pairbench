<script lang="ts">
  import { tick } from "svelte";
  import Icon from "./Icon.svelte";
  import { link } from "./link.svelte";
  import Menu from "./Menu.svelte";
  import { view } from "./view.svelte";
  import { nested } from "./nest";
  import { projectName, ready, shelf } from "./rules";
  import SessionMenu from "./SessionMenu.svelte";
  import { when } from "./Composer.svelte";
  import { ago, clock } from "./text.svelte";
  import { t } from "./words";
  import type { Row } from "./wire";

  interface Props { rename: (row: Row) => void }
  let { rename }: Props = $props();

  const STATES = { running: t("Работает"), waiting: t("Ждёт вас"), failed: t("Ошибка"), ready: t("Готово") };

  const all = $derived([...link.rows.values()].filter((r) => !r.beside).sort((a, b) => b.updated - a.updated));
  const pinned = $derived(all.filter((r) => shelf(r, clock.now) === "pinned"));
  const later = $derived(all.filter((r) => shelf(r, clock.now) === "later"));
  const done = $derived(all.filter((r) => shelf(r, clock.now) === "done"));
  const projects = $derived.by(() => {
    const groups = new Map<string, Row[]>();
    for (const row of all) {
      if (shelf(row, clock.now)) continue;
      const key = `${row.worker}\n${row.project}`;
      const own = groups.get(key);
      if (own) own.push(row);
      else groups.set(key, [row]);
    }
    return [...groups];
  });

  function newSession() {
    link.open(null);
    view.composing = true;
  }

  let list: HTMLElement;
  const shown = () => [...list.querySelectorAll<HTMLElement>(".session")].filter((s) => s.checkVisibility());

  // A row that moves or goes takes the focus with it, so the next one gets it.
  $effect.pre(() => {
    void [pinned, projects, later, done];
    const row = document.activeElement?.closest<HTMLElement>(".session");
    if (!row || !list.contains(row)) return;
    const ids = shown().map((s) => s.dataset.id);
    const at = ids.indexOf(row.dataset.id);
    const near = [...ids.slice(at + 1), ...ids.slice(0, at).reverse()];
    tick().then(() => {
      if (document.activeElement !== document.body) return;
      const all = shown();
      const next = near.map((id) => all.find((s) => s.dataset.id === id)).find(Boolean);
      // With no row left, the button of a new session.
      (next?.querySelector<HTMLElement>(".open") ?? list.querySelector("button"))?.focus();
    });
  });
</script>

{#snippet session(row: Row, depth: number)}
  <div class={["session", { on: row.id === link.current }]} data-id={row.id}>
    <button class="open" style:margin-left="{depth * 14}px" aria-current={row.id === link.current} onclick={(e) => (e.currentTarget.blur(), link.open(row.id))}>
      {const behind = $derived(row.state === "ready" && !ready(row))}
      {const state = $derived(behind ? t("Работает в фоне") : STATES[row.state])}
      <span class="dot {behind ? "behind" : row.state}" role="img" aria-label={state} title={state}></span>
      <span class={["grow el", { unread: row.unread }]} title={row.title}>{row.title || t("Новая сессия")}</span>
      <time class="mu sm">{shelf(row, clock.now) === "later" ? t("до {0}", when(Number(row.folder!.slice(6)))) : ago(row.updated)}</time>
    </button>
    <Menu label={t("Действия с сессией")} class="ib more">
      {#snippet button()}<Icon name="more" size={14} />{/snippet}
      {#snippet children(close)}<SessionMenu {row} {close} rename={() => rename(row)} />{/snippet}
    </Menu>
  </div>
{/snippet}

<nav bind:this={list} aria-label={t("Сессии")}>
  <div class="head">
    <h2 class="grow">{t("Сессии")}</h2>
    <button class="ib" aria-label={t("Новая сессия")} title={t("Новая сессия (Alt+N)")} onclick={newSession}><Icon name="plus" /></button>
  </div>
  {#if pinned.length}
    <h3>{t("Закреплённые")}</h3>
    {#each nested(pinned) as [row, depth] (row.id)}{@render session(row, depth)}{/each}
  {/if}
  {#each projects as [key, rows] (key)}
    <h3 title={rows[0]!.project}><span class="el">{projectName(rows[0]!.project, rows[0]!.worker, link.workers.values())}</span></h3>
    {#each nested(rows) as [row, depth] (row.id)}{@render session(row, depth)}{/each}
  {/each}
  {#if !all.length && link.state === "open"}<p class="mu none">{t("Сессий пока нет.")}</p>{/if}
  <div class="grow"></div>
  {#each [[t("Отложенные"), later], [t("Завершённые"), done]] as const as [name, rows] (name)}
    {#if rows.length}
      <details>
        <summary>{name} <span>{rows.length}</span></summary>
        {#each nested(rows) as [row, depth] (row.id)}{@render session(row, depth)}{/each}
      </details>
    {/if}
  {/each}
</nav>

<style>
  nav { height: 100%; padding: 0 6px 6px; overflow: auto; display: flex; flex-direction: column; background: var(--bg); }
  .head { height: 34px; flex: none; padding-left: 8px; display: flex; align-items: center; }
  h2 { font-size: 13px; font-weight: 600; }
  h3, summary { height: 24px; flex: none; margin-top: 6px; padding: 0 8px; display: flex; align-items: center; gap: 6px; font-size: 12px; font-weight: 400; color: var(--mu); }
  summary { cursor: pointer; }
  .session { position: relative; flex: none; display: flex; border-radius: 4px; }
  .session:hover { background: var(--hv); }
  .session.on { background: var(--acs); }
  .open { flex: 1; min-width: 0; min-height: 26px; padding: 0 8px 0 6px; display: flex; align-items: center; gap: 7px; }
  .on .open, .unread { font-weight: 500; }
  .unread { font-weight: 600; }
  time { font-weight: 400; }
  .session :global(.more) { position: absolute; right: 2px; top: 1px; opacity: 0; background: inherit; }
  .session:hover :global(.more), .session:focus-within :global(.more), .session :global(.more[aria-expanded="true"]) { opacity: 1; }
  .session:hover time, .session:focus-within time { visibility: hidden; }
  .dot { flex: none; width: 8px; height: 8px; border-radius: 50%; }
  .running { border: 2px solid var(--ac); border-right-color: transparent; animation: turn 1.2s linear infinite; }
  .waiting { background: var(--wa); }
  .failed { background: var(--er); }
  .behind { border: 2px solid var(--ac); }
  .none { padding: 8px; }
  @keyframes turn { to { transform: rotate(1turn); } }
  @media (prefers-reduced-motion: reduce) { .running { animation: none; } }
  @media (pointer: coarse) {
    .head { height: 52px; }
    .open { min-height: 48px; }
    .session :global(.more) { position: static; opacity: 1; }
    .session:hover time, .session:focus-within time { visibility: visible; }
    h3, summary { min-height: 32px; font-size: 14px; }
    summary { min-height: 44px; }
  }
</style>
