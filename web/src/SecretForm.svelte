<script lang="ts" module>
  import Icon from "./Icon.svelte";
  import { link } from "./link.svelte";
  import Menu from "./Menu.svelte";
  import { folderName } from "./text.svelte";
  import { t } from "./words";

  export { projectBoxes, rowActions };

  export function inProjects(projects: string[]) {
    return t("Проекты: {0}", projects.map(folderName).join(", ") || t("все"));
  }

  function choices(extra: string[]) {
    return [...new Set([...[...link.workers.values()].flatMap((w) => w.projects), ...extra])];
  }
</script>

<script lang="ts">
  import { onDestroy, untrack } from "svelte";
  import { askHost } from "./api";
  import type { Vault } from "./wire";

  interface Props { name: string | null; vault: Vault; close: () => void }
  let { name, vault, close }: Props = $props();

  const old = untrack(() => (name === null ? undefined : vault.secrets[name]));
  let called = $state(untrack(() => name ?? ""));
  let value = $state("");
  let give = $state(old?.give ?? false);
  let sites = $state(old?.sites.join(", ") ?? "");
  let header = $state(old?.header ?? "");
  let projects = $state([...(old?.projects ?? [])]);
  let error = $state("");
  let busy = $state(false);
  let dialog: HTMLDialogElement;
  let gone = false;

  onDestroy(() => (gone = true));

  async function save(event: SubmitEvent) {
    event.preventDefault();
    const to = sites.split(",").map((s) => s.trim().replace(/^https?:\/\//, "").replace(/\/.*$/, "")).filter(Boolean);
    if (name === null && called in vault.secrets) return void (error = t("Такое имя уже есть."));
    if (!give && !to.length) return void (error = t("Укажите хотя бы один сайт."));
    if (!give && header && !(header.includes(":") && header.includes("{}"))) return void (error = t("Заголовок пишется как «X-Api-Key: {}»."));
    busy = true;
    error = "";
    try {
      await askHost("set_secret", [called, { value, sites: give ? [] : to, header: give ? "" : header.trim(), give, projects: $state.snapshot(projects) }]);
      if (!gone) dialog.close();
    } catch (e) {
      error = (e as Error).message;
      busy = false;
    }
  }
</script>

{#snippet projectBoxes(chosen: string[], set: (next: string[]) => void)}
  <fieldset class="projects">
    <legend>{t("Проекты")} <span class="mu">{t("(ничего не отмечено — все)")}</span></legend>
    {#each choices(chosen) as dir (dir)}
      <label title={dir}>
        <input type="checkbox" checked={chosen.includes(dir)} onchange={(e) => set(e.currentTarget.checked ? [...chosen, dir] : chosen.filter((p) => p !== dir))} />
        {folderName(dir)}
      </label>
    {/each}
  </fieldset>
{/snippet}

{#snippet rowActions(label: string, asked: boolean, edit: () => void, ask: (on: boolean) => void, remove: () => void)}
  {#if asked}
    <button class="btn2 er" aria-label={t("Да, удалить {0}", label)} onclick={remove}>{t("Да, удалить")}</button>
    <button class="btn2" {@attach (b) => b.focus()} onclick={() => ask(false)}>{t("Отмена")}</button>
  {:else}
    <Menu label={t("Действия: {0}", label)} title={t("Действия")} class="ib">
      {#snippet button()}<Icon name="more" />{/snippet}
      {#snippet children(hide)}
        <button class="mi" onclick={() => (hide(), edit())}>{t("Изменить")}</button>
        <button class="mi bad" onclick={() => (hide(), ask(true))}>{t("Удалить")}</button>
      {/snippet}
    </Menu>
  {/if}
{/snippet}

<dialog bind:this={dialog} class="form" aria-label={name === null ? t("Добавить секрет") : t("Изменить секрет")} {@attach (d) => d.showModal()} onclose={close}>
  <form onsubmit={save}>
    <div class="row">
      <h2 class="grow">{name === null ? t("Добавить секрет") : t("Изменить секрет")}</h2>
      <button type="button" class="ib" aria-label={t("Закрыть")} onclick={() => dialog.close()}><Icon name="x" /></button>
    </div>
    <div class="two">
      <label>{t("Название")}
        <input class="field code" bind:value={called} readonly={name !== null} required pattern={name === null ? "[A-Z0-9_]+" : undefined} title={t("Заглавные латинские буквы, цифры и _")} placeholder="SENTRY_TOKEN" autocomplete="off" spellcheck="false" />
      </label>
      <label>{t("Значение")}
        <input class="field" type="password" bind:value required={name === null} placeholder={name === null ? "" : t("Пусто — оставить старое")} autocomplete="new-password" />
      </label>
    </div>
    <fieldset>
      <legend>{t("Как использовать")}</legend>
      <label class="radio"><input type="radio" name="how" checked={!give} onchange={() => (give = false)} /><span>{t("Подставляет хост")}<br /><span class="sm mu">{t("Агент значение не увидит. Работает для HTTP и MCP")}</span></span></label>
      <label class="radio"><input type="radio" name="how" checked={give} onchange={() => (give = true)} /><span>{t("Выдавать агенту с разрешения")}<br /><span class="sm mu">{t("Для паролей базы и файлов .env")}</span></span></label>
    </fieldset>
    {#if !give}
      <div class="two">
        <label>{t("Только для сайтов")}
          <input class="field" bind:value={sites} placeholder="sentry.io, api.github.com" spellcheck="false" />
        </label>
        <label>{t("Заголовок, если нужен")}
          <input class="field code" bind:value={header} placeholder={"Authorization: Bearer {}"} spellcheck="false" />
        </label>
      </div>
    {/if}
    {@render projectBoxes(projects, (next) => (projects = next))}
    {#if error}<p class="er" role="alert">{error}</p>{/if}
    <div><button class="btn" disabled={busy}>{t("Сохранить")}</button></div>
  </form>
</dialog>

<style>
  .form { width: min(560px, 100vw - 24px); }
  form { display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px; }
  h2 { font-size: 17px; font-weight: 600; }
  .two { display: grid; grid-template-columns: repeat(auto-fit, minmax(200px, 1fr)); gap: 12px; }
  .two label { display: grid; gap: 4px; align-content: start; font-size: 12px; font-weight: 500; }
  .two input { font-size: 13px; font-weight: 400; }
  .code { font-family: var(--mono); }
  fieldset { border: 0; padding: 0; min-width: 0; }
  legend { padding: 0 0 4px; font-weight: 500; }
  .radio { display: flex; align-items: flex-start; gap: 8px; padding: 3px 0; }
  .radio input { margin-top: 3px; }
  input { accent-color: var(--ac); }
  .projects { display: flex; flex-wrap: wrap; gap: 4px 14px; }
  .projects legend span { font-weight: 400; }
  .projects label { display: flex; align-items: center; gap: 6px; min-height: 24px; }
  @media (pointer: coarse) {
    .radio, .projects label { min-height: 44px; }
    .two input { font-size: 16px; }
  }
</style>
