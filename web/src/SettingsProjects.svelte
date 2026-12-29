<script lang="ts">
  import { link } from "./link.svelte";
  import { t } from "./words";
  import SettingsProject from "./SettingsProject.svelte";

  const workers = $derived([...link.workers.values()].filter((w) => w.projects.length));
</script>

<p class="mu">{t("Хуки, MCP-серверы и команды из репозитория работают только после того, как вы доверяете проекту. Остальное работает и без этого.")}</p>
{#each workers as worker (worker.name)}
  <h3>{worker.name}</h3>
  {#if worker.online}
    {#each worker.projects as dir (dir)}<SettingsProject worker={worker.name} {dir} />{/each}
  {:else}
    <p class="wa">{t("Воркер не на связи.")}</p>
  {/if}
{:else}
  <p class="mu">{t("Проектов пока нет. Они появятся после первой сессии.")}</p>
{/each}
