<script lang="ts">
  import { link } from "./link.svelte";
  import type { Row } from "./wire";

  interface Props { row: Row; close: () => void; rename: () => void }
  let { row, close, rename }: Props = $props();

  let sure = $state(false);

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
  <button class="mi" onclick={() => run(() => link.to(row.id, { done: !row.archived }))}>{row.archived ? "Вернуть в работу" : "Завершить"}</button>
  <div class="line"></div>
  <button class="mi bad" onclick={() => (sure = true)}>Удалить</button>
{/if}

<style>
  .sure { padding: 6px 9px; max-width: 240px; }
</style>
