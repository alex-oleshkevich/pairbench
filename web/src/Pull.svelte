<script lang="ts">
  import { onMount } from "svelte";
  import { askSession } from "./api";
  import FolderMenu from "./FolderMenu.svelte";
  import Icon from "./Icon.svelte";
  import Menu from "./Menu.svelte";
  import { panelOf } from "./PullData.svelte";
  import PullNew from "./PullNew.svelte";
  import PullView from "./PullView.svelte";
  import type { Row } from "./wire";
  import { t } from "./words";

  interface Props { row: Row; dir: string | undefined }
  let { row, dir }: Props = $props();

  const panel = $derived(panelOf(row.id, dir));
  const info = $derived(panel.info);
  const pull = $derived(info?.pull);
  const live = $derived(pull?.state === "open" || pull?.state === "draft");
  const pending = $derived(live && pull!.checks.some((c) => c.outcome === "Pending"));

  let box: HTMLElement;

  onMount(() => {
    if (!panel.busy) void panel.load(row);
  });

  $effect(() => {
    if (!pending) return;
    const timer = setInterval(() => {
      if (!document.hidden && !panel.busy && box.checkVisibility()) void panel.load(row);
    }, 60_000);
    return () => clearInterval(timer);
  });

  function change(what: "close" | "reopen") {
    const at = row;
    const number = pull!.number;
    void panel.act(what, at, () => askSession(at, "change_pull", { number, what }, panel.dir));
  }
</script>

<div class="pull" data-commands="PR" bind:this={box}>
  <div class="bar">
    <FolderMenu session={row.id} {dir} />
    {#if pull}
      <a class="name grow" href={pull.url} target="_blank" rel="noreferrer" title={pull.title}>
        <span class="mu">#{pull.number}</span><span class="el">{pull.title}</span><Icon name="ext" size={13} />
      </a>
    {:else}
      <span class="grow el title">{info?.remote ? t("Новый PR") : "Pull request"}</span>
    {/if}
    <button class={["ib", { turning: panel.loading }]} aria-label={t("Обновить")} title={t("Обновить")} disabled={panel.loading || !!panel.busy} onclick={() => panel.load(row)}><Icon name="reload" size={14} /></button>
    {#if pull && pull.state !== "merged"}
      <Menu label={t("Действия с PR")} class="ib">
        {#snippet button()}<Icon name="more" />{/snippet}
        {#snippet children(close)}
          {#if live}
            <button class="mi bad" disabled={!!panel.busy} onclick={() => { close(); change("close"); }}>{t("Закрыть PR")}</button>
          {:else}
            <button class="mi" disabled={!!panel.busy} onclick={() => { close(); change("reopen"); }}>{t("Открыть снова")}</button>
          {/if}
        {/snippet}
      </Menu>
    {/if}
  </div>
  <div class="body">
    {#if panel.lost}
      <div class="lost" role="alert">
        <p class="er">{panel.lost}</p>
        <button class="btn2" disabled={panel.loading} onclick={() => panel.load(row)}>{t("Повторить")}</button>
      </div>
    {/if}
    {#if panel.failed?.at === "close" || panel.failed?.at === "reopen"}
      <p class="er said" role="alert">{panel.failed.text}</p>
    {/if}
    {#if !info}
      {#if !panel.lost}<p class="mu" role="status">{t("Загружаю…")}</p>{/if}
    {:else if !info.remote}
      <div>
        <p>{t("У проекта нет удалённого репозитория.")}</p>
        <p class="mu">{t("Добавьте его и обновите панель:")}</p>
        <pre>git remote add origin …</pre>
      </div>
    {:else if pull}
      <PullView {row} {panel} {info} {pull} />
    {:else}
      <PullNew {row} {panel} {info} />
    {/if}
  </div>
</div>

<style>
  .pull { flex: 1; min-height: 0; display: flex; flex-direction: column; }
  .name { display: flex; align-items: center; gap: 6px; font-weight: 600; color: inherit; text-decoration: none; }
  .name:hover .el { text-decoration: underline; }
  .title { font-weight: 600; }
  .body { flex: 1; min-height: 0; overflow: auto; padding: 14px 16px; display: flex; flex-direction: column; gap: 14px; }
  .body > :global(*) { max-width: 560px; flex: none; }
  .lost { display: grid; gap: 8px; justify-items: start; }
  .lost p, .said { white-space: pre-wrap; overflow-wrap: anywhere; }
  .turning :global(svg) { animation: turn 0.8s linear infinite; }
  @keyframes turn { to { transform: rotate(360deg); } }
  @media (prefers-reduced-motion: reduce) { .turning :global(svg) { animation: none; } }
  @media (pointer: coarse) { .name { min-height: 44px; } }
</style>
