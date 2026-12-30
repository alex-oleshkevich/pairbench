<script lang="ts">
  import { onMount } from "svelte";
  import { askWorker } from "./api";
  import ProjectServers from "./ProjectServers.svelte";
  import SettingsSources from "./SettingsSources.svelte";
  import { folderName } from "./text.svelte";
  import { plain, t } from "./words";
  import type { Project, Vault } from "./wire";

  interface Props { worker: string; dir: string; vault: Vault | null; addServer: () => void; reload: () => Promise<void> }
  let { worker, dir, vault, addServer, reload }: Props = $props();

  const EXAMPLE = `prepare: npm ci
copy: [.env]
buttons:
  ${t("Запустить")}: npm run dev
  ${t("Тесты")}: npm test`;

  let project = $state.raw<Project | null>(null);
  let error = $state("");
  let busy = $state(false);

  const buttons = $derived(Object.entries(project?.about.buttons ?? {}));
  const empty = $derived(!project?.about.prepare && !project?.about.copy.length && !buttons.length);

  async function load() {
    error = "";
    try {
      project = await askWorker(worker, "project", dir);
    } catch (e) {
      error = (e as Error).message;
    }
  }

  async function trust(on: boolean) {
    busy = true;
    error = "";
    try {
      await askWorker(worker, "trust", [dir, on]);
      await load();
    } catch (e) {
      error = (e as Error).message;
    }
    busy = false;
  }

  async function drop() {
    busy = true;
    error = "";
    try {
      await askWorker(worker, "drop_project", dir);
    } catch (e) {
      error = (e as Error).message;
    }
    busy = false;
  }

  onMount(() => void load());
</script>

<section class="card" aria-label={t("{0} на {1}", folderName(dir), worker)}>
  <div>
    <div class="grow">
      <p><b>{folderName(dir)}</b> <code class="mu">{dir}</code></p>
      {#if project}<p class={["sm", project.trusted ? "mu" : "wa"]}>{project.trusted ? t("Доверяете: хуки, MCP и команды проекта работают") : t("Не доверяете: хуки, MCP и команды проекта выключены")}</p>{/if}
    </div>
    {#if project}
      <button class="btn2" disabled={busy} onclick={() => trust(!project!.trusted)}>{project.trusted ? t("Отозвать доверие") : t("Доверять")}</button>
    {/if}
  </div>
  {#if error}<div><p class="er" role="alert">{error}</p></div>{/if}
  <SettingsSources {worker} {dir} />
  {#if vault}<ProjectServers {dir} {vault} add={addServer} {reload} />{/if}
  <div>
    <p class="grow mu sm">{t("Папка на диске останется")}</p>
    <button class="btn2" disabled={busy} onclick={drop}>{t("Убрать из списка")}</button>
  </div>
  {#if project}
    <div>
      {#if empty}
        <details>
          <summary class="mu sm">{t("Настроек нет. Пример")} <code>.pairbench/project.yaml</code></summary>
          <pre>{EXAMPLE}</pre>
        </details>
      {:else}
        <dl class="sm">
          {#if project.about.prepare}<dt class="mu">{t("Подготовка")}</dt><dd><code>{plain(project.about.prepare)}</code></dd>{/if}
          {#if project.about.copy.length}<dt class="mu">{t("Копируются")}</dt><dd><code>{project.about.copy.join(", ")}</code></dd>{/if}
          {#each buttons as [name, command] (name)}<dt class="mu">{t("Кнопка «{0}»", name)}</dt><dd><code>{plain(command)}</code></dd>{/each}
        </dl>
      {/if}
    </div>
  {:else if !error}
    <div><p class="mu sm">{t("Загружаю")}</p></div>
  {/if}
</section>

<style>
  .grow { min-width: 220px; }
  b { font-weight: 500; }
  code { overflow-wrap: anywhere; }
  dl { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 2px 12px; }
  dd { margin: 0; }
  details { min-width: 0; }
  summary { cursor: pointer; }
  pre { margin-top: 6px; overflow: auto; }
  @media (pointer: coarse) { summary { min-height: 44px; align-content: center; } }
</style>
