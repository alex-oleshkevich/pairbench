<script lang="ts">
  import AddProject from "./AddProject.svelte";
  import { link } from "./link.svelte";
  import Menu from "./Menu.svelte";
  import { t } from "./words";
  import SettingsProject from "./SettingsProject.svelte";

  const workers = $derived([...link.workers.values()].filter((w) => w.projects.length));
  const online = $derived([...link.workers.values()].filter((w) => w.online));
  let adding = $state<string | null>(null);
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
{#each workers as worker (worker.name)}
  <h3>{worker.name}</h3>
  {#if worker.online}
    {#each worker.projects as dir (dir)}<SettingsProject worker={worker.name} {dir} />{/each}
  {:else}
    <p class="wa">{t("Воркер не на связи.")}</p>
  {/if}
{:else}
  <p class="mu">{t("Проектов пока нет")}</p>
{/each}
{#if adding}
  <AddProject worker={adding} added={() => (adding = null)} close={() => (adding = null)} />
{/if}
