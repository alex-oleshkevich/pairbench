<script lang="ts">
  import { link } from "./link.svelte";

  let chosenWorker = $state("");
  let agent = $state("claude");
  let dir = $state(localStorage.getItem("pairbench.dir") ?? "");
  let worktree = $state(false);
  let text = $state("");
  let error = $state("");
  let busy = $state(false);

  const workers = $derived([...link.workers.values()]);
  const worker = $derived(link.workers.get(chosenWorker) ?? workers.find((w) => w.online) ?? workers[0]);

  async function start(event: SubmitEvent) {
    event.preventDefault();
    if (!worker || busy) return;
    busy = true;
    error = "";
    localStorage.setItem("pairbench.dir", dir);
    try {
      const place = worktree ? "new_worktree" : "local";
      const session = { dir, extra: [], agent, mode: "smart", model: null, team: { kind: "single" }, tuning: {}, place } as const;
      link.open(await link.create(worker.name, { ...session, extra: [] }, text));
    } catch (e) {
      error = (e as Error).message;
    }
    busy = false;
  }
</script>

<form onsubmit={start}>
  <h1>Новая сессия</h1>
  {#if !workers.length}
    <p class="mu">Нет ни одного воркера. Запустите <code>pairbench worker</code> на машине с кодом.</p>
  {/if}
  <label>
    Воркер
    <select class="field" value={worker?.name} onchange={(e) => (chosenWorker = e.currentTarget.value)}>
      {#each workers as w (w.name)}<option value={w.name}>{w.name}{w.online ? "" : " (не на связи)"}</option>{/each}
    </select>
  </label>
  <label>
    Папка проекта
    <input class="field" list="projects" required placeholder="/home/me/project" bind:value={dir} />
    <datalist id="projects">{#each worker?.projects ?? [] as project (project)}<option value={project}></option>{/each}</datalist>
  </label>
  <label>
    Агент
    <select class="field" bind:value={agent}>
      {#each worker?.agents ?? [] as a (a.id)}<option value={a.id} disabled={!a.installed}>{a.name}</option>{/each}
    </select>
  </label>
  <label class="row"><input type="checkbox" bind:checked={worktree} /> В отдельном git worktree</label>
  <label>
    Задача
    <textarea class="field" rows="4" required bind:value={text}></textarea>
  </label>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  <button class="btn" disabled={busy || !worker}>{busy ? "Создаю" : "Начать"}</button>
</form>

<style>
  form { width: 100%; max-width: 520px; margin: 0 auto; padding: 24px 16px; display: grid; gap: 12px; overflow: auto; }
  h1 { font-size: 17px; font-weight: 600; }
  label:not(.row) { display: grid; gap: 4px; font-weight: 500; }
  textarea { height: auto; padding: 7px 9px; font-weight: 400; }
  .btn { justify-self: start; }
  .error { color: var(--er); }
</style>
