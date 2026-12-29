<script lang="ts">
  import { onMount } from "svelte";
  import { askWorker } from "./api";
  import Icon from "./Icon.svelte";
  import { link } from "./link.svelte";
  import { ago, folderName } from "./text.svelte";
  import type { Talk } from "./wire";
  import { t } from "./words";

  interface Props { worker: string; dir: string; close: () => void }
  let { worker, dir, close }: Props = $props();

  let talks = $state.raw<Talk[] | null>(null);
  let word = $state("");
  let error = $state("");
  let waited = $state("");

  const shown = $derived((talks ?? []).filter((t) => t.title.toLowerCase().includes(word.trim().toLowerCase())));

  $effect(() => {
    if (link.rows.has(waited)) {
      link.open(waited);
      close();
    }
  });
  $effect(() => {
    if (link.problem) waited = "";
  });

  onMount(async () => {
    try {
      talks = await askWorker(worker, "talks", dir);
    } catch (e) {
      error = (e as Error).message;
    }
  });
</script>

<dialog aria-label={t("Продолжить старый разговор")} {@attach (d) => d.showModal()} onclose={close}>
  <div class="row">
    <h2 class="grow">{t("Продолжить старый разговор")}</h2>
    <button class="ib" aria-label={t("Закрыть")} onclick={close}><Icon name="x" /></button>
  </div>
  <p class="mu sm">{t("Разговоры Claude Code и Codex из папки {0}. Откроется копия, исходный останется как есть.", folderName(dir))}</p>
  <input class="field" aria-label={t("Найти разговор")} placeholder={t("Найти")} bind:value={word} />
  <ul aria-label={t("Разговоры")}>
    {#each shown as talk (talk.file)}
      <li>
        <button class="mi" disabled={!!waited} title={talk.title} onclick={() => { link.problem = null; waited = link.importTalk(worker, talk.file); }}>
          <span class="grow el">{talk.title}</span>
          <span class="mu sm">{talk.agent === "claude" ? "Claude" : "Codex"}, {ago(talk.updated)}</span>
        </button>
      </li>
    {:else}
      <li class="mu none">{error || (talks ? t("Разговоров нет.") : t("Ищу"))}</li>
    {/each}
  </ul>
</dialog>

<style>
  dialog { width: min(600px, 100vw - 24px); max-height: calc(100dvh - 24px); }
  dialog[open] { display: grid; grid-template-columns: minmax(0, 1fr); gap: 10px; }
  h2 { font-size: 17px; font-weight: 600; }
  ul { height: min(360px, 50dvh); overflow: auto; margin: 0; padding: 4px; list-style: none; border: 1px solid var(--ln); border-radius: 7px; }
  .none { padding: 4px 9px; }
</style>
