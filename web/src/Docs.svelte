<script lang="ts" module>
  import { SvelteMap } from "svelte/reactivity";
  import { t } from "./words";

  export const chosen = new SvelteMap<string, string>();

  interface Folder { folders: Map<string, Folder>; files: string[] }

  function tree(paths: string[]): Folder {
    const root: Folder = { folders: new Map(), files: [] };
    for (const path of paths) {
      let at = root;
      for (const name of path.split("/").slice(0, -1)) {
        if (!at.folders.has(name)) at.folders.set(name, { folders: new Map(), files: [] });
        at = at.folders.get(name)!;
      }
      at.files.push(path);
    }
    return root;
  }

  function target(from: string, to: string): string {
    const parts = to.startsWith("/") ? [] : from.split("/").slice(0, -1);
    for (const part of to.split("/")) {
      if (part === "..") parts.pop();
      else if (part && part !== ".") parts.push(part);
    }
    return parts.join("/");
  }

  // ponytail: a regex, which also changes picture syntax quoted in code; a marked renderer if that matters.
  const unpictured = (text: string) =>
    text
      .replace(/!\[([^\]]*)\](\([^)]*\)|\[[^\]]*\])/g, (_, alt) => `*(${t("картинка не показана")}${alt ? `: ${alt}` : ""})*`)
      .replace(/<img\b[^>]*>/gi, `*(${t("картинка не показана")})*`);
</script>

<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { askProject } from "./api";
  import Icon from "./Icon.svelte";
  import { link } from "./link.svelte";
  import Markdown from "./Markdown.svelte";
  import Screen, { type Place } from "./Screen.svelte";
  import { folderName } from "./text.svelte";
  import { view } from "./view.svelte";

  interface Props { at: Place }
  let { at }: Props = $props();

  let paths = $state.raw<string[] | null>(null);
  let listError = $state("");
  let doc = $state.raw<string | null>(null);
  let error = $state("");
  let query = $state("");
  let body = $state<HTMLElement>();
  let asked = 0;

  const path = $derived(chosen.get(at.key) ?? null);
  const off = $derived(view.sources.get(at.key)?.docs === null);
  const found = $derived.by(() => {
    const words = query.toLowerCase().split(/\s+/).filter(Boolean);
    return (paths ?? []).filter((p) => words.every((w) => p.toLowerCase().includes(w)));
  });
  const root = $derived(tree(found));

  async function load() {
    listError = "";
    try {
      paths = await askProject(at.worker, at.dir, "docs");
    } catch (e) {
      listError = (e as Error).message;
    }
  }

  async function read(of: string) {
    const mine = ++asked;
    error = "";
    try {
      const text = await askProject<string>(at.worker, at.dir, { doc: of });
      if (mine !== asked) return;
      doc = text;
      body?.scrollTo(0, 0);
    } catch (e) {
      if (mine === asked) error = (e as Error).message;
    }
  }

  const show = (of: string) => chosen.set(at.key, of);

  $effect(() => {
    const of = path;
    if (of === null) return;
    untrack(() => {
      doc = null;
      void read(of);
    });
  });

  onMount(() => void load());

  function clicked(event: MouseEvent) {
    const to = (event.target as HTMLElement).closest(".md a")?.getAttribute("href");
    if (!to || /^[a-z][a-z\d+.-]*:/i.test(to)) return;
    event.preventDefault();
    event.stopPropagation();
    const name = decodeURI(to.replace(/[#?].*$/, ""));
    if (path && /\.md$/i.test(name)) show(target(path, name));
  }

  function ask() {
    const draft = localStorage.getItem("pairbench.new") ?? "";
    localStorage.setItem("pairbench.new", `${draft}${draft && !/\s$/.test(draft) ? " " : ""}@${path} `);
    localStorage.setItem("pairbench.dir", at.dir);
    link.open(null);
  }
</script>

{#snippet folder(of: Folder)}
  {#each of.folders as [name, inner] (name)}
    <details open>
      <summary class="item"><Icon name="folder" size={13} /><span class="el">{name}</span></summary>
      <div class="inner">{@render folder(inner)}</div>
    </details>
  {/each}
  {#each of.files as file (file)}
    <button class="item" aria-current={file === path} title={file} onclick={() => show(file)}><Icon name="file" size={13} /><span class="el">{folderName(file)}</span></button>
  {/each}
{/snippet}

<Screen title={t("Доки")} open={path !== null} back={() => chosen.delete(at.key)}>
  {#snippet tools()}
    <button class="ib" aria-label={t("Обновить список")} title={t("Обновить")} onclick={() => (void load(), path !== null && void read(path))}><Icon name="reload" size={14} /></button>
  {/snippet}

  {#snippet list()}
    {#if off}
      <p class="mu note">{t("Документы не показываются.")} <button class="btn2" onclick={() => (view.settings = "projects")}>{t("Настроить")}</button></p>
    {:else}
      {#if listError}<p class="er sm note" role="alert">{listError}</p>{/if}
      {#if paths?.length}
        <input class="field" type="search" aria-label={t("Найти документ")} placeholder={t("Найти документ")} bind:value={query} />
      {/if}
      {#if paths && !paths.length}
        <p class="mu note">{t("В проекте нет файлов .md.")}</p>
      {:else if paths && !found.length}
        <p class="mu note">{t("Ничего не нашлось.")}</p>
      {:else if !paths && !listError}
        <p class="mu note">{t("Загружаю…")}</p>
      {/if}
      {@render folder(root)}
    {/if}
  {/snippet}

  {#snippet bar()}
    <span class="mu el grow">{path}</span>
    <button class="btn" onclick={ask}>{t("Спросить агента")}</button>
  {/snippet}

  {#if path === null}
    {#if paths?.length && !off}<p class="empty">{t("Выберите документ слева.")}</p>{/if}
  {:else}
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div class="body" bind:this={body} onclickcapture={clicked}>
      <div class="column">
        {#if error}
          <p class="er" role="alert">{error} <button class="btn2" onclick={() => read(path)}>{t("Повторить")}</button></p>
        {:else if doc === null}
          <p class="mu">{t("Загружаю…")}</p>
        {:else if !doc.trim()}
          <p class="mu">{t("Файл пуст.")}</p>
        {:else}
          <Markdown html text={unpictured(doc)} />
        {/if}
      </div>
    </div>
  {/if}
</Screen>

<style>
  input { margin: 4px 0 6px; }
  summary { cursor: pointer; }
  summary::-webkit-details-marker { display: none; }
  .inner { padding-left: 12px; }
</style>
