<script lang="ts">
  import { askHost } from "./api";
  import ToolForm from "./ToolForm.svelte";
  import { folderName } from "./text.svelte";
  import { t } from "./words";
  import type { Tool, Vault } from "./wire";

  interface Props { dir: string; vault: Vault; reload: () => Promise<void> }
  let { dir, vault, reload }: Props = $props();

  const uid = $props.id();
  let adding = $state(false);
  let error = $state("");
  let before = Promise.resolve();

  const tools = $derived(Object.entries(vault.tools));
  const everywhere = (tool: Tool) => !tool.unassigned && !tool.projects.length;

  function assign(name: string, box: HTMLInputElement) {
    const on = box.checked;
    before = before.then(async () => {
      error = "";
      try {
        await askHost("assign", [name, dir, on]);
      } catch (e) {
        error = (e as Error).message;
        box.checked = !on;
      }
      await reload();
    });
  }
</script>

<div>
  <div class="grow">
    <p class="sm mu" id={uid}>{t("MCP с хоста")}</p>
    {#if tools.length}
      <ul aria-labelledby={uid}>
        {#each tools as [name, tool] (name)}
          <li>
            <label>
              <input type="checkbox" checked={everywhere(tool) || tool.projects.includes(dir)} disabled={everywhere(tool)} onchange={(e) => assign(name, e.currentTarget)} />
              <span>{name}</span>
              {#if everywhere(tool)}<span class="mu sm">{t("во всех проектах")}</span>{/if}
            </label>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="mu sm">{t("Серверов пока нет.")}</p>
    {/if}
    {#if error}<p class="er sm" role="alert">{error}</p>{/if}
  </div>
  <button class="btn2" aria-label={t("Добавить MCP-сервер в {0}", folderName(dir))} onclick={() => (adding = true)}>{t("Добавить сервер")}</button>
</div>

{#if adding}
  <ToolForm kind="tool" old={null} {vault} project={dir} saved={() => void reload()} close={() => (adding = false)} />
{/if}

<style>
  .grow { min-width: 220px; }
  ul { list-style: none; margin: 0; padding: 0; }
  label { display: flex; align-items: center; gap: 6px; min-height: 26px; }
  label span { overflow-wrap: anywhere; }
  input { flex: none; accent-color: var(--ac); }
  @media (pointer: coarse) { label { min-height: 44px; } }
</style>
