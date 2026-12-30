<script lang="ts">
  import { tick, untrack } from "svelte";
  import Browser from "./Browser.svelte";
  import { panelOf } from "./PullData.svelte";
  import Device from "./Device.svelte";
  import Files from "./Files.svelte";
  import Icon from "./Icon.svelte";
  import { link } from "./link.svelte";
  import { arrows } from "./rules";
  import Pull from "./Pull.svelte";
  import SideChat from "./SideChat.svelte";
  import Terminal from "./Terminal.svelte";
  import { t } from "./words";
  import { view, type Tab } from "./view.svelte";
  import type { Copy } from "./copy.svelte";
  import type { Row } from "./wire";

  interface Props { row: Row; copy: Copy }
  let { row, copy }: Props = $props();

  const dir = $derived(view.folder(row.id, copy.head?.meta));

  const TABS: [Tab, string][] = [["files", t("Файлы")], ["terminal", t("Терминал")], ["browser", t("Браузер")], ["device", t("Эмулятор")], ["pull", "PR"]];

  const panel = $derived(panelOf(row.id, dir));
  $effect(() => {
    const [of, at] = [panel, row];
    untrack(() => {
      if (!of.info && !of.busy) void of.load(at);
    });
  });
  const android = $derived(link.workers.get(row.worker)?.android?.includes(row.project));

  const hidden = (id: Tab) => (id === "pull" && panel.info?.remote === false) || (id === "device" && !android && view.tab !== "device");
  const tab = $derived((view.tab === "side" && !link.beside) || (view.tab === "pull" && hidden("pull")) ? "files" : view.tab);
  const own = $derived(TABS.filter(([id]) => !hidden(id)));
  const tabs = $derived<[Tab, string][]>(link.beside ? [...own, ["side", t("Боковой чат")]] : own);

  // A terminal that was opened stays, so that what it prints is heard of.
  let terminal = $state(false);
  let terminals = $state<Terminal>();

  async function choose(id: Tab) {
    view.show(id);
    if (id !== "terminal" || matchMedia("(pointer: coarse)").matches) return;
    await tick();
    terminals?.focus();
  }

  $effect(() => {
    if (tab === "terminal") terminal = true;
  });
  $effect(() => sessionStorage.setItem(`pairbench.tab.${row.id}`, view.tab));
  $effect(() => {
    if (view.sees(tab)) view.news.delete(tab);
  });
</script>

<section class="panel" aria-label={t("Рабочая зона")}>
  <!-- svelte-ignore a11y_interactive_supports_focus -->
  <div class="tabs" role="tablist" onkeydown={arrows}>
    {#each tabs as [id, name] (id)}
      <button role="tab" id="work-tab-{id}" aria-controls="work-panel" aria-selected={tab === id} tabindex={tab === id ? 0 : -1} onclick={() => choose(id)}>{name}{#if view.news.has(id)}<i role="img" aria-label={t("Есть новое")} title={t("Есть новое")}></i>{/if}</button>
      {#if id === "side"}
        <button class="ib close" aria-label={t("Закрыть боковой чат")} title={t("Закрыть")} {@attach (button) => button.scrollIntoView({ block: "nearest" })} onclick={() => link.openBeside(null)}><Icon name="x" size={12} /></button>
      {/if}
    {/each}
  </div>
  <div class="view" id="work-panel" role="tabpanel" aria-labelledby="work-tab-{tab}">
  {#if terminal || tab === "terminal"}
    <div class={["kept", { off: tab !== "terminal" }]}><Terminal {row} bind:this={terminals} /></div>
  {/if}
  {#if tab === "files"}
    {#key dir}<Files {row} {copy} {dir} />{/key}
  {:else if tab === "browser"}
    <Browser {row} />
  {:else if tab === "device"}
    <Device {row} />
  {:else if tab === "pull"}
    {#key dir}<Pull {row} {dir} />{/key}
  {:else if tab === "side"}
    <SideChat />
  {/if}
  </div>
</section>

<style>
  .tabs { height: 32px; flex: none; padding: 0 12px; display: flex; gap: 16px; border-bottom: 1px solid var(--ln); }
  .tabs button { color: var(--mu); }
  .tabs button[aria-selected="true"] { color: var(--ink); font-weight: 500; box-shadow: inset 0 -2px 0 var(--ac); }
  @media (pointer: coarse) { .tabs { height: 48px; } .tabs button { min-width: 44px; } .tabs .close { height: 44px; margin-left: -12px; } }
  .tabs { overflow-x: auto; }
  i { display: inline-block; width: 6px; height: 6px; margin-left: 5px; border-radius: 50%; background: var(--ac); }
  .tabs .close { align-self: center; margin-left: -12px; }
  .view { flex: 1; min-height: 0; display: flex; flex-direction: column; }
  .kept { display: contents; }
  .kept.off { display: none; }
  .tabs button { flex: none; }
</style>
