<script lang="ts">
  import Icon from "./Icon.svelte";
  import { t } from "./words";
  import SettingsDevices from "./SettingsDevices.svelte";
  import SettingsGeneral from "./SettingsGeneral.svelte";
  import SettingsProjects from "./SettingsProjects.svelte";
  import SettingsSecrets from "./SettingsSecrets.svelte";
  import SettingsTools from "./SettingsTools.svelte";
  import SettingsWorkers from "./SettingsWorkers.svelte";
  import { view } from "./view.svelte";
  import { link } from "./link.svelte";

  const SECTIONS = [
    ["general", t("Общие")],
    ["devices", t("Устройства")],
    ["workers", t("Воркеры")],
    ["projects", t("Проекты")],
    ["tools", t("MCP и скиллы")],
    ["secrets", t("Секреты")],
    ["about", t("О программе")],
  ] as const;

  const section = $derived(SECTIONS.find(([id]) => id === view.settings) ?? SECTIONS[0]);

  function pressed(event: KeyboardEvent) {
    if (event.key !== "Escape" || event.defaultPrevented || document.querySelector("dialog[open], :popover-open")) return;
    view.settings = null;
  }
</script>

<svelte:window onkeydown={pressed} />

<div class={["settings", { list: !view.settings }]}>
  <header>
    <button class="ib phone" aria-label={t("Назад")} onclick={() => (view.settings = view.settings ? "" : null)}><Icon name="back" /></button>
    <h1 class="wide">{t("Настройки")}</h1>
    <h1 class="phone">{view.settings ? section[1] : t("Настройки")}</h1>
  </header>
  <nav aria-label={t("Разделы настроек")}>
    <button class="mi mu wide" {@attach (b) => b.focus()} onclick={() => (view.settings = null)}><Icon name="back" size={14} />{t("К сессиям")}</button>
    {#each SECTIONS as [id, name] (id)}
      <button class={["mi", { on: id === section[0] }]} aria-current={id === section[0] ? "page" : undefined} onclick={() => (view.settings = id)}>
        <span class="grow">{name}</span><span class="phone"><Icon name="chev" /></span>
      </button>
    {/each}
  </nav>
  <main>
    <div class="content" data-commands={t("Настройки")}>
      <h2 class="wide">{section[1]}</h2>
      {#if section[0] === "general"}
        <SettingsGeneral />
      {:else if section[0] === "devices"}
        <SettingsDevices />
      {:else if section[0] === "workers"}
        <SettingsWorkers />
      {:else if section[0] === "projects"}
        <SettingsProjects />
      {:else if section[0] === "tools"}
        <SettingsTools />
      {:else if section[0] === "secrets"}
        <SettingsSecrets />
      {:else}
        {#if link.version}<p>{t("Версия {0}", link.version)}</p>{/if}
        <p>{t("Телеметрии нет, все данные на вашем хосте.")}</p>
      {/if}
    </div>
  </main>
</div>

<style>
  .settings { height: 100%; display: grid; grid-template: "head head" 34px "side main" minmax(0, 1fr) / 226px minmax(0, 1fr); }
  header { grid-area: head; padding: 0 12px; display: flex; align-items: center; gap: 8px; border-bottom: 1px solid var(--ln); }
  h1 { font-size: 13px; font-weight: 500; }
  nav { grid-area: side; padding: 6px; overflow: auto; display: flex; flex-direction: column; gap: 1px; border-right: 1px solid var(--ln); }
  nav .mi { flex: none; }
  nav .on { font-weight: 500; }
  main { grid-area: main; min-width: 0; overflow: auto; background: var(--sf); }
  .content { max-width: 760px; padding: 20px 24px; display: grid; gap: 14px; grid-template-columns: minmax(0, 1fr); }
  h2 { font-size: 17px; font-weight: 600; }
  .content :global(h3) { font-size: 14px; font-weight: 600; }
  .content :global(.card) { padding: 0; list-style: none; border: 1px solid var(--ln); border-radius: 7px; }
  .content :global(.card > *) { min-height: 42px; padding: 6px 12px; display: flex; flex-wrap: wrap; align-items: center; gap: 4px 12px; }
  .content :global(.card > * + *) { border-top: 1px solid var(--ln); }
  .phone { display: none; }
  @media (pointer: coarse) {
    .settings { grid-template-rows: 52px minmax(0, 1fr); }
  }
  @media (width < 720px) {
    .settings { grid-template: "head" 52px "main" minmax(0, 1fr) / minmax(0, 1fr); }
    .settings.list { grid-template-areas: "head" "side"; }
    .settings.list main, .settings:not(.list) nav, .wide, nav .wide { display: none; }
    header { padding: 0 6px; }
    .phone { display: inline-flex; }
    header .ib { width: 44px; height: 44px; }
    nav { border: 0; padding: 0; gap: 0; background: var(--sf); }
    nav .mi { min-height: 52px; padding: 0 16px; border-radius: 0; border-bottom: 1px solid var(--ln); background: none; font-weight: 400; }
    .content { padding: 14px 12px; }
  }
</style>
