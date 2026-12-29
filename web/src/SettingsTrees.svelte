<script lang="ts">
  import { onMount } from "svelte";
  import { askWorker } from "./api";
  import { link } from "./link.svelte";
  import { bytes, many } from "./text.svelte";
  import { t, said } from "./words";
  import { view } from "./view.svelte";
  import type { Rules, Tree } from "./wire";

  interface Props { worker: string }
  let { worker }: Props = $props();

  const KEPT: Record<string, string> = {
    "It is in use.": t("Используется"),
    "Something is running in it.": t("В нём что-то работает"),
    "It is locked with git worktree lock.": t("Заблокирован через git worktree lock"),
    "No session is known for it, so it is left alone.": t("Сессии нет, сам не удаляется"),
  };

  let trees = $state.raw<Tree[] | null>(null);
  let counting = $state(false);
  let removing = $state("");
  let treesError = $state("");
  let rules = $state<Rules | null>(null);
  let rulesError = $state("");
  let saved = 0;

  const total = $derived(trees?.reduce((sum, t) => sum + t.size, 0) ?? 0);

  function why(kept: string) {
    const dirty = /(\d+) files are not committed/.exec(kept);
    return KEPT[kept] ?? (dirty ? t("Не закоммичено файлов: {0}", dirty[1]!) : said(kept));
  }

  async function count() {
    counting = true;
    treesError = "";
    try {
      trees = await askWorker(worker, "trees", null);
    } catch (e) {
      treesError = (e as Error).message;
    }
    counting = false;
  }

  async function tidy(path: string) {
    removing = path;
    treesError = "";
    try {
      await askWorker(worker, "tidy", path);
      trees = trees?.filter((t) => t.path !== path) ?? null;
    } catch (e) {
      treesError = (e as Error).message;
    }
    removing = "";
  }

  async function ask(change: Rules | null) {
    const mine = ++saved;
    try {
      const answer = await askWorker(worker, "rules", change);
      if (mine !== saved) return;
      rules = answer;
      rulesError = "";
    } catch (e) {
      if (mine === saved) rulesError = (e as Error).message;
    }
  }

  function save(change: Partial<Rules>) {
    if (!rules) return;
    rules = { ...rules, ...change };
    ask(rules);
  }

  function days(name: "done_days" | "idle_days", input: HTMLInputElement) {
    if (input.value && input.validity.valid) save({ [name]: input.valueAsNumber });
    else input.value = String(rules![name]);
  }

  function show(id: string) {
    link.open(id);
    view.settings = null;
  }

  onMount(() => void ask(null));
</script>

<div class="row">
  <span class="grow">{t("Место worktree")}{trees ? `: ${bytes(total)}, ${many(trees.length, "папка", "папки", "папок")}` : ""}</span>
  <button class="btn2" disabled={counting} onclick={count}>{counting ? t("Считаю") : t("Посчитать место")}</button>
</div>
{#if treesError}<p class="er" role="alert">{treesError}</p>{/if}
{#if trees?.length}
  <ul class="card" aria-label={t("Worktree на {0}", worker)}>
    {#each trees as tree (tree.path)}
      <li>
        <div class="grow">
          <code class="path">{tree.path}</code>
          <p class="mu sm about">
            <span>{tree.branch ?? t("без ветки")}</span><span>{bytes(tree.size)}</span>
            {#each tree.sessions as id (id)}
              {#if link.rows.has(id)}<button class="go" onclick={() => show(id)}>{link.rows.get(id)!.title || t("Новая сессия")}</button>{:else}<span>{id}</span>{/if}
            {/each}
          </p>
          {#if tree.kept}<p class="sm wa">{why(tree.kept)}</p>{/if}
        </div>
        {#if !tree.kept}
          <button class="btn2" disabled={!!removing} aria-label={t("Убрать сейчас {0}", tree.path)} onclick={() => tidy(tree.path)}>{removing === tree.path ? t("Убираю") : t("Убрать сейчас")}</button>
        {/if}
      </li>
    {/each}
  </ul>
{:else if trees}
  <p class="mu">{t("Worktree нет.")}</p>
{/if}

{#if rules}
  <fieldset>
    <legend class="mu sm">{t("Правила уборки")}</legend>
    <label class="row"><input type="checkbox" checked={rules.on} onchange={(e) => save({ on: e.currentTarget.checked })} />{t("Убирать worktree самому")}</label>
    <label class="row">{t("Через")} <input class="field" type="number" min="0" step="1" disabled={!rules.on} value={rules.done_days} onchange={(e) => days("done_days", e.currentTarget)} /> {t("дней после завершения сессии")}</label>
    <label class="row">{t("Через")} <input class="field" type="number" min="0" step="1" disabled={!rules.on} value={rules.idle_days} onchange={(e) => days("idle_days", e.currentTarget)} /> {t("дней без работы")}</label>
  </fieldset>
{/if}
{#if rulesError}<p class="er" role="alert">{rulesError}</p>{/if}

<style>
  .path { display: block; overflow-wrap: anywhere; }
  .about { display: flex; flex-wrap: wrap; column-gap: 12px; }
  .go { color: var(--ac); }
  fieldset { border: 0; padding: 0; display: grid; gap: 4px; }
  legend { margin-bottom: 4px; }
  input[type="number"] { width: 64px; height: 24px; }
  @media (pointer: coarse) {
    label, .go { min-height: 44px; }
    input[type="number"] { height: 44px; }
    input[type="checkbox"] { width: 22px; height: 22px; }
  }
</style>
