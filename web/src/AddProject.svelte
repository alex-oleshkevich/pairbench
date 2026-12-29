<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { askWorker } from "./api";
  import Icon from "./Icon.svelte";
  import { link } from "./link.svelte";
  import { answered } from "./rules";
  import type { Query } from "./wire";
  import { t } from "./words";

  interface Props { worker: string; added: (dir: string) => void; close: () => void }
  let { worker, added, close }: Props = $props();

  let tab = $state<"folder" | "clone">("folder");
  let path = $state("~");
  let here = $state.raw<Query["folders"][1] | null>(null);
  let address = $state("");
  let into = $state("~/projects");
  let error = $state("");
  let busy = $state(false);
  let asked = 0;
  let gone = false;

  onDestroy(() => (gone = true));

  async function browse(to: string) {
    const mine = ++asked;
    const sent = path;
    error = "";
    try {
      const found = await askWorker(worker, "folders", to);
      if (mine !== asked) return;
      here = found;
      path = answered(path, sent, found.dir);
    } catch (e) {
      if (mine === asked) error = (e as Error).message;
    }
  }

  async function finish(work: () => Promise<string>) {
    busy = true;
    error = "";
    try {
      const dir = await work();
      link.addProject(worker, dir);
      if (!gone) added(dir);
    } catch (e) {
      error = (e as Error).message;
    }
    busy = false;
  }

  // A folder that was only typed is looked at first, so that the warning is read before the second press.
  async function choose() {
    if (error || here?.dir !== path) {
      busy = true;
      await browse(path.trim() || "~");
      busy = false;
      if (error || !here?.git || here.dir !== path) return;
    }
    finish(async () => here!.dir);
  }

  function clone(event: SubmitEvent) {
    event.preventDefault();
    finish(async () => {
      let to = into.trim();
      if (to === "~" || to.startsWith("~/")) to = (await askWorker(worker, "folders", "~")).dir + to.slice(1);
      return askWorker(worker, "clone", { address: address.trim(), into: to });
    });
  }

  function typed(event: SubmitEvent) {
    event.preventDefault();
    browse(path.trim() || "~");
  }

  const listed = $derived(error ? [] : (here?.folders ?? []));
  const child = (name: string) => `${here!.dir.replace(/\/$/, "")}/${name}`;

  onMount(() => void browse("~"));
</script>

<dialog aria-label={t("Добавить проект")} {@attach (d) => d.showModal()} onclose={close}>
  <div class="row">
    <h2 class="grow">{t("Добавить проект")}</h2>
    <button class="ib" aria-label={t("Закрыть")} onclick={close}><Icon name="x" /></button>
  </div>
  <div class="seg" role="group" aria-label={t("Откуда")}>
    <button aria-pressed={tab === "folder"} onclick={() => { tab = "folder"; error = ""; }}>{t("Папка на {0}", worker)}</button>
    <button aria-pressed={tab === "clone"} onclick={() => { tab = "clone"; error = ""; }}>{t("Клонировать")}</button>
  </div>
  {#if tab === "folder"}
    <form class="row" onsubmit={typed}>
      <button type="button" class="ib" aria-label={t("Наверх")} title={t("Наверх")} disabled={!here || here.dir === "/"} onclick={() => browse(here!.dir.replace(/\/[^/]+\/?$/, "") || "/")}><Icon name="up" /></button>
      <input class="field path" aria-label={t("Папка")} spellcheck="false" autocapitalize="off" bind:value={path} oninput={() => (error = "")} />
    </form>
    <ul aria-label={t("Папки")}>
      {#each listed as [name, git] (name)}
        <li>
          <button class="mi" onclick={() => browse(child(name))}>
            <Icon name="folder" size={14} /><span class="grow el">{name}</span>{#if git}<span class="git sm">git</span>{/if}
          </button>
        </li>
      {:else}
        <li class={["none", error ? "er" : "mu"]} role={error ? "alert" : undefined}>{error || (here ? t("Вложенных папок нет.") : t("Загружаю"))}</li>
      {/each}
    </ul>
    {#if !error && here && !here.git && here.dir === path}<p class="wa sm">{t("Это не репозиторий Git: изменений, веток и PR не будет.")}</p>{/if}
    <div class="row">
      <span class="grow mu sm">{!error && here?.git && here.dir === path ? t("Это репозиторий git") : ""}</span>
      <button class="btn" disabled={busy || !path.trim()} onclick={choose}>{t("Добавить")}</button>
    </div>
  {:else}
    <form class="clone" onsubmit={clone}>
      <label>{t("Адрес репозитория")} <input class="field path" required spellcheck="false" autocapitalize="off" placeholder="git@github.com:team/app.git" bind:value={address} /></label>
      <label>{t("В папку")} <input class="field path" required spellcheck="false" autocapitalize="off" bind:value={into} /></label>
      {#if error}<p class="er" role="alert">{error}</p>{/if}
      <div class="row"><span class="grow"></span><button class="btn" disabled={busy}>{busy ? t("Клонирую") : t("Клонировать")}</button></div>
    </form>
  {/if}
</dialog>

<style>
  dialog { width: min(520px, 100vw - 24px); max-height: calc(100dvh - 24px); }
  dialog[open] { display: grid; grid-template-columns: minmax(0, 1fr); gap: 10px; }
  h2 { font-size: 17px; font-weight: 600; }
  .seg { justify-self: start; }
  .path { font-family: var(--mono); font-size: 12px; }
  ul { height: min(240px, 40dvh); overflow: auto; margin: 0; padding: 4px; list-style: none; border: 1px solid var(--ln); border-radius: 7px; }
  .git { color: var(--ac); }
  .none { padding: 4px 9px; }
  .clone, label { display: grid; gap: 10px; }
  label { gap: 4px; }
  @media (pointer: coarse) { .path { font-size: 16px; } }
</style>
