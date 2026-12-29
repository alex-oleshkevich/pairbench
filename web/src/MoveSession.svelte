<script lang="ts">
  import { onDestroy } from "svelte";
  import { askHost } from "./api";
  import { link } from "./link.svelte";
  import { many } from "./text.svelte";
  import type { Row } from "./wire";
  import { t } from "./words";

  interface Props { row: Row; close: () => void }
  let { row, close }: Props = $props();

  let dialog: HTMLDialogElement;
  let to = $state("");
  let busy = $state(false);
  let problem = $state("");
  let moved = $state("");
  let gone = false;

  const others = $derived([...link.workers.values()].filter((w) => w.online && w.name !== row.worker));
  const chosen = $derived(others.find((w) => w.name === to) ?? others[0]);
  const current = $derived(link.rows.get(row.id)?.state);
  const working = $derived(current === "running" || current === "waiting");
  const runs = (worker: string) => [...link.rows.values()].filter((r) => r.worker === worker && r.state === "running").length;

  $effect(() => dialog.showModal());
  onDestroy(() => (gone = true));

  async function move() {
    const name = chosen!.name;
    busy = true;
    problem = "";
    try {
      const id = await askHost("move", { session: row.id, to: name });
      if (gone) return;
      moved = name;
      link.open(id);
    } catch (e) {
      problem = (e as Error).message;
    }
    busy = false;
  }

  function finish() {
    link.to(row.id, { done: true });
    dialog.close();
  }
</script>

<dialog bind:this={dialog} aria-label={t("Перенести на другой воркер")} onclose={close} oncancel={(e) => busy && e.preventDefault()}>
  <div class="all">
    <h1>{t("Перенести на другой воркер")}</h1>
    {#if moved}
      <p role="status">{t("Сессия перенесена на {0}. Завершить старую на {1}?", moved, row.worker)}</p>
      <div class="row">
        <span class="grow"></span>
        <button class="btn2" onclick={() => dialog.close()}>{t("Оставить")}</button>
        <button class="btn" onclick={finish}>{t("Завершить старую")}</button>
      </div>
    {:else}
      <div class="choice" role="radiogroup" aria-label={t("Куда")}>
        {#each others as worker (worker.name)}
          <label>
            <input type="radio" name="worker" checked={worker === chosen} disabled={busy} onchange={() => (to = worker.name)} />
            <span>{worker.name}<br /><span class="mu sm">{runs(worker.name) ? t("Работает {0}", many(runs(worker.name), "сессия", "сессии", "сессий")) : t("Свободен")}</span></span>
          </label>
        {:else}
          <p class="mu">{t("Других воркеров на связи нет.")}</p>
        {/each}
      </div>
      <p class="mu">{t("Коммиты, незакоммиченные правки и разговор. Файлы, которых Git не видит, останутся.")}</p>
      {#if working}<p class="wa">{t("Агент работает. Дождитесь конца хода или остановите его, тогда сессию можно перенести.")}</p>{/if}
      {#if problem}<p class="er" role="alert">{problem}</p>{/if}
      <div class="row">
        <span class="grow"></span>
        <button class="btn2" disabled={busy} onclick={() => dialog.close()}>{t("Отмена")}</button>
        {#if working}<button class="btn2" onclick={() => link.to(row.id, "stop")}>{t("Остановить агента")}</button>{/if}
        <button class="btn" disabled={busy || working || !chosen} onclick={move}>{busy ? t("Переношу…") : chosen ? t("Перенести на {0}", chosen.name) : t("Перенести")}</button>
      </div>
    {/if}
  </div>
</dialog>

<style>
  .all { width: min(400px, 100vw - 78px); display: grid; gap: 12px; }
  h1 { font-size: 15px; font-weight: 600; }
  .choice { display: grid; border: 1px solid var(--ln); border-radius: 7px; }
  label { min-height: 44px; padding: 6px 12px; display: flex; align-items: center; gap: 10px; cursor: pointer; }
  label + label { border-top: 1px solid var(--ln); }
  .row { flex-wrap: wrap; justify-content: end; }
</style>
