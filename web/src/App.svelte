<script lang="ts">
  import Composer from "./Composer.svelte";
  import Feed from "./Feed.svelte";
  import NewSession from "./NewSession.svelte";
  import { link } from "./link.svelte";
  import type { Row } from "./wire";

  const STATES = { running: "Работает", waiting: "Ждёт вас", failed: "Ошибка", ready: "Готово" };

  let key = $state("");
  const row = $derived(link.current ? link.rows.get(link.current) : undefined);
  const worker = $derived(row && link.workers.get(row.worker));
  const usage = $derived(link.copy.head?.meta.usage);
  const waiting = $derived(link.commands.filter((c) => !c.accepted).length);
  const projects = $derived.by(() => {
    const groups = new Map<string, Row[]>();
    const rows = [...link.rows.values()].filter((r) => !r.archived).sort((a, b) => b.updated - a.updated);
    for (const r of rows) groups.set(r.project, [...(groups.get(r.project) ?? []), r]);
    return [...groups];
  });

  function name(path: string) {
    return path.split("/").pop() || path;
  }

  function enter(event: SubmitEvent) {
    event.preventDefault();
    link.useKey(key.trim());
  }
</script>

{#if link.state === "refused"}
  <form class="key" onsubmit={enter}>
    <h1>Нужен ключ хоста</h1>
    <p class="mu">Откройте ссылку, которую напечатал <code>pairbench up</code>, или вставьте ключ.</p>
    <input class="field" type="password" aria-label="Ключ хоста" autocomplete="off" bind:value={key} />
    <button class="btn">Войти</button>
  </form>
{:else}
  <div class={["app", { open: row }]}>
    <nav aria-label="Сессии">
      <button class="btn2 new" onclick={() => link.open(null)}>Новая сессия</button>
      {#each projects as [project, rows] (project)}
        <h2 class="mu sm" title={project}>{name(project)}</h2>
        {#each rows as r (r.id)}
          <button class={["session", { on: r.id === link.current }]} onclick={() => link.open(r.id)}>
            <span class="dot {r.state}" title={STATES[r.state]}></span>
            <span class={["grow el", { unread: r.unread }]}>{r.title || "Новая сессия"}</span>
            {#if r.state === "waiting"}<span class="sm wa">ждёт</span>{/if}
          </button>
        {/each}
      {/each}
    </nav>
    <main>
      {#if link.current && row}
        <header class="row">
          <button class="btn2 back" onclick={() => link.open(null)}>Назад</button>
          <h1 class="grow el">{row.title || "Новая сессия"}</h1>
          <span class="mu sm">{STATES[row.state]}</span>
        </header>
        {#key link.current}
          <Feed copy={link.copy} session={link.current} />
          <Composer copy={link.copy} {row} {worker} />
        {/key}
      {:else}
        <NewSession />
      {/if}
    </main>
    <footer class="mu sm">
      <span role="status">
        {#if link.state !== "open"}
          Нет связи с хостом, подключаюсь{waiting ? `. Ждут отправки: ${waiting}` : ""}
        {:else if worker && !worker.online}
          Воркер {worker.name} не на связи
        {:else}
          На связи
        {/if}
      </span>
      <span class="grow"></span>
      {#if row}<span>{row.worker}</span>{/if}
      {#if row?.branch}<span class="el">{row.branch}</span>{/if}
      {#if usage?.window}<span>Контекст {Math.round((usage.context / usage.window) * 100)} %</span>{/if}
    </footer>
  </div>
{/if}

{#if link.problem}
  <div class="problem ask" role="alert">
    <p>{link.problem}</p>
    <button class="btn2" onclick={() => (link.problem = null)}>Закрыть</button>
  </div>
{/if}

<style>
  .key { max-width: 380px; margin: 20vh auto 0; padding: 0 16px; display: grid; gap: 12px; }
  h1 { font-size: 14px; font-weight: 600; }
  .app { height: 100%; display: grid; grid-template: 1fr 26px / 226px 1fr; }
  nav { overflow: auto; padding: 6px; background: var(--bg); border-right: 1px solid var(--ln); }
  .new { width: 100%; text-align: center; }
  h2 { font-weight: 400; padding: 8px 8px 2px; }
  .session { width: 100%; min-height: 26px; padding: 0 8px 0 6px; display: flex; align-items: center; gap: 7px; border-radius: 4px; }
  .session:hover { background: var(--hv); }
  .session.on { background: var(--acs); }
  .unread { font-weight: 600; }
  .wa { color: var(--wa); }
  .dot { flex: none; width: 8px; height: 8px; border-radius: 50%; }
  .running { background: var(--ac); }
  .waiting { background: var(--wa); }
  .failed { background: var(--er); }
  .ready { border: 1px solid var(--mu); }
  main { min-width: 0; min-height: 0; display: flex; flex-direction: column; background: var(--sf); }
  header { height: 34px; flex: none; padding: 0 12px; border-bottom: 1px solid var(--ln); }
  .back { display: none; }
  footer { grid-column: 1 / -1; display: flex; align-items: center; gap: 12px; padding: 0 10px; border-top: 1px solid var(--ln); background: var(--bg); white-space: nowrap; }
  .problem { position: fixed; right: 16px; bottom: 42px; max-width: 420px; }
  @media (width < 720px) {
    .app { grid-template-columns: 1fr; }
    .app.open nav, .app:not(.open) nav { border: 0; }
    .app.open nav { display: none; }
    .app:not(.open) { grid-template-rows: minmax(0, 1fr) auto 26px; }
    .back { display: block; }
    header { height: 52px; }
    .session { min-height: 44px; }
  }
  @media (pointer: coarse) {
    .app { grid-template-rows: 1fr 32px; }
  }
</style>
