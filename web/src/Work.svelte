<script lang="ts">
  import Browser from "./Browser.svelte";
  import Device from "./Device.svelte";
  import Files from "./Files.svelte";
  import Pull from "./Pull.svelte";
  import Terminal from "./Terminal.svelte";
  import { t } from "./words";
  import { view, type Tab } from "./view.svelte";
  import type { Copy } from "./copy.svelte";
  import type { Row } from "./wire";

  interface Props { row: Row; copy: Copy }
  let { row, copy }: Props = $props();

  const dir = $derived(view.folder(row.id, copy.head?.meta));

  const TABS: [Tab, string][] = [["files", t("Файлы")], ["terminal", t("Терминал")], ["browser", t("Браузер")], ["device", t("Эмулятор")], ["pull", "PR"]];
</script>

<section class="panel" aria-label={t("Рабочая зона")}>
  <div class="tabs" role="tablist">
    {#each TABS as [tab, name] (tab)}
      <button role="tab" aria-selected={view.tab === tab} onclick={() => view.show(tab)}>{name}</button>
    {/each}
  </div>
  {#if view.tab === "files"}
    {#key dir}<Files {row} {copy} {dir} />{/key}
  {:else if view.tab === "terminal"}
    <Terminal {row} />
  {:else if view.tab === "browser"}
    <Browser {row} />
  {:else if view.tab === "device"}
    <Device {row} />
  {:else}
    {#key dir}<Pull {row} {dir} />{/key}
  {/if}
</section>

<style>
  .tabs { height: 32px; flex: none; padding: 0 12px; display: flex; gap: 16px; border-bottom: 1px solid var(--ln); }
  .tabs button { color: var(--mu); }
  .tabs button[aria-selected="true"] { color: var(--ink); font-weight: 500; box-shadow: inset 0 -2px 0 var(--ac); }
  @media (pointer: coarse) { .tabs { height: 48px; } .tabs button { min-width: 44px; } }
  .tabs { overflow-x: auto; }
  .tabs button { flex: none; }
</style>
