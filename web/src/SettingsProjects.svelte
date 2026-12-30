<script lang="ts">
  import { onMount } from "svelte";
  import AddProject from "./AddProject.svelte";
  import { askHost } from "./api";
  import { link } from "./link.svelte";
  import Menu from "./Menu.svelte";
  import { t } from "./words";
  import SettingsProject from "./SettingsProject.svelte";
  import ToolForm from "./ToolForm.svelte";
  import type { Vault } from "./wire";

  const workers = $derived([...link.workers.values()].filter((w) => w.projects.length));
  const online = $derived([...link.workers.values()].filter((w) => w.online));
  let adding = $state<string | null>(null);
  let serverFor = $state<string | null>(null);
  let vault = $state.raw<Vault | null>(null);
  let error = $state("");
  let count = 0;

  async function load() {
    const mine = ++count;
    try {
      const next = await askHost("vault", null);
      if (mine !== count) return;
      vault = next;
      error = "";
    } catch (e) {
      if (mine === count) error = (e as Error).message;
    }
  }

  onMount(() => void load());
</script>

<div class="row">
  <span class="grow"></span>
  {#if online.length > 1}
    <Menu label={t("Добавить проект")} class="btn">
      {#snippet button()}{t("Добавить проект")}{/snippet}
      {#snippet children(close)}
        {#each online as w (w.name)}<button class="mi" onclick={() => (close(), (adding = w.name))}>{w.name}</button>{/each}
      {/snippet}
    </Menu>
  {:else}
    <button class="btn" disabled={!online.length} onclick={() => (adding = online[0]!.name)}>{t("Добавить проект")}</button>
  {/if}
</div>
<p class="mu">{t("Хуки, MCP-серверы и команды из репозитория работают только после того, как вы доверяете проекту. Остальное работает и без этого.")}</p>
{#if error}<p class="er" role="alert">{error} <button class="btn2" onclick={load}>{t("Повторить")}</button></p>{/if}
{#each workers as worker (worker.name)}
  <h3>{worker.name}</h3>
  {#if worker.online}
    {#each worker.projects as dir (dir)}<SettingsProject worker={worker.name} {dir} {vault} addServer={() => (serverFor = dir)} reload={load} />{/each}
  {:else}
    <p class="wa">{t("Воркер не на связи.")}</p>
  {/if}
{:else}
  <p class="mu">{t("Проектов пока нет")}</p>
{/each}
{#if adding}
  <AddProject worker={adding} added={() => (adding = null)} close={() => (adding = null)} />
{/if}
{#if serverFor && vault}
  <ToolForm kind="tool" old={null} {vault} project={serverFor} saved={() => void load()} close={() => (serverFor = null)} />
{/if}
