<script lang="ts">
  import { askSession } from "./api";
  import type { Panel } from "./PullData.svelte";
  import { slug } from "./PullText";
  import { view } from "./view.svelte";
  import type { PullInfo, Row } from "./wire";
  import { t } from "./words";

  interface Props { row: Row; panel: Panel; info: PullInfo }
  let { row, panel, info }: Props = $props();

  const draft = $derived(panel.draft);
  const title = $derived(draft.title ?? "");
  const base = $derived(draft.base ?? info.base ?? "");
  const branch = $derived(draft.branch ?? (info.branch && info.branch !== info.base ? info.branch : slug(title)));
  const message = $derived(draft.message ?? title);
  const commits = $derived(info.dirty > 0 && draft.all);
  const busy = $derived(!!panel.busy);

  function create(event: SubmitEvent) {
    event.preventDefault();
    const at = row;
    const to = panel;
    const commit = commits ? message.trim() : null;
    const made = { title: title.trim(), body: draft.body, base: base.trim(), branch: branch.trim(), from: info.branch, draft: draft.draft };
    void to.act("create", at, async () => {
      if (commit !== null) await askSession(at, "commit", commit, to.dir);
      await askSession(at, "create_pull", made, to.dir);
    });
  }

  function agent() {
    view.insert = { session: row.id, text: t("Подготовь pull request{0}: закоммить изменения, напиши заголовок и описание и создай PR через gh.", panel.dir ? t(" в папке {0}", panel.dir) : "") };
    view.part = "agent";
  }
</script>

<form onsubmit={create}>
  <label>{t("Название")} <input class="field" required pattern=".*\S.*" placeholder={t("Название")} bind:value={() => title, (v) => (draft.title = v)} /></label>
  <label>{t("Описание")} <textarea class="field" rows="6" placeholder={t("Что сделано и зачем")} bind:value={draft.body}></textarea></label>
  <div class="two">
    <label>{t("Ветка")} <input class="field mono" required spellcheck="false" autocapitalize="off" bind:value={() => branch, (v) => (draft.branch = v)} /></label>
    <label>{t("Куда")} <input class="field mono" required spellcheck="false" autocapitalize="off" bind:value={() => base, (v) => (draft.base = v)} /></label>
  </div>
  <label class="check"><input type="checkbox" bind:checked={draft.draft} /> {t("Черновик")}</label>
  {#if info.dirty > 0}
    <div class="dirty">
      <p class="wa">{t("Не закоммичено файлов: {0}", info.dirty)}</p>
      <label class="check"><input type="checkbox" bind:checked={draft.all} /> {t("Закоммитить всё перед созданием")}</label>
      {#if draft.all}
        <label>{t("Сообщение коммита")} <input class="field" required pattern=".*\S.*" bind:value={() => message, (v) => (draft.message = v)} /></label>
      {:else}
        <p class="mu sm">{t("Эти изменения не попадут в PR.")}</p>
      {/if}
    </div>
  {/if}
  <div class="do">
    <button class="btn" disabled={busy} aria-busy={panel.busy === "create"}>{panel.busy === "create" ? t("Создаю…") : t("Создать PR")}</button>
    <button type="button" class="btn2" disabled={busy} onclick={agent}>{t("Поручить PR агенту")}</button>
  </div>
  {#if panel.failed?.at === "create"}<p class="er said" role="alert">{panel.failed.text}</p>{/if}
</form>

<style>
  form, .dirty { display: flex; flex-direction: column; gap: 12px; }
  .dirty { gap: 6px; }
  label { display: grid; gap: 4px; min-width: 0; font-size: 12px; font-weight: 500; }
  input, textarea { font-size: 13px; font-weight: 400; }
  textarea { height: auto; padding: 6px 9px; resize: vertical; }
  .mono { font-family: var(--mono); font-size: 12px; }
  .two { display: grid; grid-template-columns: minmax(0, 2fr) minmax(0, 1fr); gap: 8px; }
  .check { display: flex; align-items: center; gap: 8px; min-height: 24px; font-size: inherit; font-weight: 400; }
  .check input { accent-color: var(--ac); }
  .do { display: flex; flex-wrap: wrap; gap: 8px; }
  .said { white-space: pre-wrap; overflow-wrap: anywhere; }
  @media (pointer: coarse) {
    label { font-size: 14px; }
    input, textarea, .mono { font-size: 16px; }
    .check { min-height: 44px; font-size: 16px; }
    .check input { width: 20px; height: 20px; }
  }
  @media (width < 720px) {
    .two { grid-template-columns: minmax(0, 1fr); }
    .do button { flex: 1 1 100%; text-align: center; }
  }
</style>
