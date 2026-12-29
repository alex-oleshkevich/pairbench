<script lang="ts">
  import { mount, unmount } from "svelte";
  import { link } from "./link.svelte";
  import MoveSession from "./MoveSession.svelte";
  import { folderName } from "./text.svelte";
  import type { Row } from "./wire";

  interface Props { row: Row; close: () => void; rename: () => void }
  let { row, close, rename }: Props = $props();

  let sure = $state(false);
  let adding = $state(false);

  // Only a session on screen tells which folders it has.
  const meta = $derived([link.copy.head, link.besideCopy.head].find((h) => h?.meta.id === row.id)?.meta);
  const extra = $derived(meta?.extra.map((e) => e.dir) ?? []);
  const free = $derived(link.workers.get(row.worker)?.projects.filter((d) => d !== row.project && d !== meta?.cwd && !extra.includes(d)) ?? []);
  const working = $derived(row.state === "running" || row.state === "waiting");
  const movable = $derived([...link.workers.values()].some((w) => w.online && w.name !== row.worker) && !!link.workers.get(row.worker)?.online);

  // The menu is gone as soon as it closes, so the dialog stands on its own.
  function move() {
    const dialog = mount(MoveSession, { target: document.body, props: { row, close: () => void unmount(dialog) } });
  }

  function run(work: () => void) {
    close();
    work();
  }

  function later(hours: number) {
    const time = new Date();
    if (hours) time.setHours(time.getHours() + hours);
    else {
      time.setDate(time.getDate() + 1);
      time.setHours(9, 0, 0, 0);
    }
    link.to(row.id, { folder: `later:${Math.floor(time.getTime() / 1000)}` });
  }

  async function fork() {
    try {
      link.open(await link.copyOf(row.id, "duplicate"));
    } catch (e) {
      link.problem = (e as Error).message;
    }
  }
</script>

{#if sure}
  <p class="sure">Удалить сессию и разговор? Коммиты останутся в ветке.</p>
  <button class="mi bad" onclick={() => run(() => link.to(row.id, "delete"))}>Удалить</button>
  <button class="mi" onclick={() => (sure = false)}>Отмена</button>
{:else if adding}
  {#each free as dir (dir)}
    <button class="mi" title={dir} onclick={() => run(() => link.to(row.id, { add_folder: dir }))}>{folderName(dir)}<span class="mu sm el">{dir}</span></button>
  {:else}
    <p class="mu sure">Других проектов на этом воркере нет.</p>
  {/each}
  <button class="mi" onclick={() => (adding = false)}>Назад</button>
{:else}
  <button class="mi" onclick={() => run(rename)}>Переименовать</button>
  <button class="mi" onclick={() => run(() => link.to(row.id, { folder: row.folder === "pinned" ? null : "pinned" }))}>
    {row.folder === "pinned" ? "Открепить" : "Закрепить"}
  </button>
  {#if row.folder?.startsWith("later:")}
    <button class="mi" onclick={() => run(() => link.to(row.id, { folder: null }))}>Вернуть из отложенных</button>
  {:else}
    <button class="mi" onclick={() => run(() => later(3))}>Отложить на 3 часа</button>
    <button class="mi" onclick={() => run(() => later(0))}>Отложить до завтра</button>
  {/if}
  <button class="mi" onclick={() => run(() => link.to(row.id, { unread: true }))}>Отметить непрочитанной</button>
  <button class="mi" onclick={() => run(fork)}>Сделать копию</button>
  {#if meta}
    <button class="mi" disabled={working} onclick={() => (adding = true)}>Добавить папку…</button>
    {#each extra as dir (dir)}
      <button class="mi" title={dir} disabled={working} onclick={() => run(() => link.to(row.id, { drop_folder: dir }))}>Убрать папку {folderName(dir)}</button>
    {/each}
    {#if working && extra.length}<p class="mu sm sure">Папки меняются, когда агент не работает.</p>{/if}
  {/if}
  {#if movable}<button class="mi" onclick={() => run(move)}>Перенести на другой воркер…</button>{/if}
  <button class="mi" onclick={() => run(() => link.to(row.id, { done: !row.archived }))}>{row.archived ? "Вернуть в работу" : "Завершить"}</button>
  <div class="line"></div>
  <button class="mi bad" onclick={() => (sure = true)}>Удалить</button>
{/if}

<style>
  .sure { padding: 6px 9px; max-width: 240px; }
</style>
