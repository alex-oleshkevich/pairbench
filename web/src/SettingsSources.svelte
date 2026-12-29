<script lang="ts">
  import { onMount } from "svelte";
  import { askProject } from "./api";
  import { view } from "./view.svelte";
  import type { Sources } from "./wire";

  interface Props { worker: string; dir: string }
  let { worker, dir }: Props = $props();

  let saved = $state.raw<Sources | null>(null);
  let issues = $state<Sources["issues"]>("github");
  let team = $state("");
  let shown = $state(true);
  let folder = $state("");
  let error = $state("");
  let busy = $state(false);

  const next = $derived<Sources>({ issues, team: team.trim(), docs: shown ? folder.trim() : null });
  const changed = $derived(!!saved && (next.issues !== saved.issues || next.team !== saved.team || next.docs !== saved.docs));

  async function ask(sources: Sources | null) {
    busy = true;
    error = "";
    try {
      const said = await askProject<Sources>(worker, dir, { sources });
      saved = said;
      ({ issues, team } = said);
      shown = said.docs !== null;
      folder = said.docs ?? "";
      view.sources.set(`${worker}\n${dir}`, said);
    } catch (e) {
      error = (e as Error).message;
    }
    busy = false;
  }

  onMount(() => void ask(null));
</script>

<div>
  {#if saved}
    <form class="sm" onsubmit={(e) => (e.preventDefault(), void ask(next))}>
      <label><span class="mu">Задачи</span>
        <select class="field" bind:value={issues}>
          <option value="github">GitHub</option>
          <option value="linear">Linear</option>
          <option value="none">Не подключать</option>
        </select>
      </label>
      {#if issues === "linear"}
        <label><span class="mu">Ключ команды</span><input class="field" placeholder="PAY" bind:value={team} required /></label>
        <p class="mu">Нужен секрет <code>LINEAR_API_KEY</code> для <code>api.linear.app</code> с заголовком <code>Authorization: {"{}"}</code></p>
      {/if}
      <label><span class="mu">Доки</span>
        <select class="field" bind:value={() => String(shown), (v) => (shown = v === "true")}>
          <option value="true">Папка в репозитории</option>
          <option value="false">Не показывать</option>
        </select>
      </label>
      {#if shown}
        <label><span class="mu">Папка с доками</span><input class="field" placeholder="Весь репозиторий" bind:value={folder} /></label>
      {/if}
      {#if changed}<button class="btn2" disabled={busy}>{busy ? "Сохраняю…" : "Сохранить источники"}</button>{/if}
    </form>
  {:else if !error}
    <p class="mu sm">Загружаю источники</p>
  {/if}
  {#if error}<p class="er sm" role="alert">{error} {#if !saved}<button class="btn2" onclick={() => ask(null)}>Повторить</button>{/if}</p>{/if}
</div>

<style>
  form { width: 100%; display: grid; gap: 6px; justify-items: start; }
  label { width: 100%; display: grid; grid-template-columns: 110px minmax(0, 260px); align-items: center; gap: 8px; }
  p { overflow-wrap: anywhere; }
  @media (width < 720px) {
    label { grid-template-columns: minmax(0, 1fr); gap: 2px; }
  }
</style>
