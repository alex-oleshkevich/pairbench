<script lang="ts">
  import { mount, unmount } from "svelte";
  import { link } from "./link.svelte";
  import MoveSession from "./MoveSession.svelte";
  import { askSession, askWorker } from "./api";
  import { doneLabel } from "./labels";
  import { folderName } from "./text.svelte";
  import { t } from "./words";
  import type { Row } from "./wire";

  interface Props { row: Row; close: () => void; rename: () => void }
  let { row, close, rename }: Props = $props();

  let sure = $state(false);
  let adding = $state(false);

  // Only a session on screen tells which folders it has.
  const meta = $derived([link.copy.head, link.besideCopy.head].find((h) => h?.meta.id === row.id)?.meta);
  const extra = $derived(meta?.extra.map((e) => e.dir) ?? []);
  const free = $derived(link.workers.get(row.worker)?.projects.filter((d) => d !== row.project && d !== meta?.cwd && !extra.includes(d)) ?? []);
  const working = $derived(row.state === "running" || row.state === "waiting");
  const movable = $derived([...link.workers.values()].some((w) => w.online && w.name !== row.worker) && !!link.workers.get(row.worker)?.online);

  let dirty = $state<{ count: number; path: string } | "asking" | "unknown" | null>(null);

  async function ask() {
    sure = true;
    dirty = "asking";
    try {
      const count = await askSession(row, "dirty", null);
      if (!count) {
        dirty = null;
        return;
      }
      const tree = meta || !row.branch ? undefined : (await askWorker(row.worker, "trees", null).catch(() => [])).find((t) => t.sessions.includes(row.id));
      dirty = { count, path: meta?.worktree?.path ?? meta?.cwd ?? tree?.path ?? row.project };
    } catch {
      dirty = "unknown";
    }
  }

  // The menu is gone as soon as it closes, so the dialog stands on its own.
  function move() {
    const dialog = mount(MoveSession, { target: document.body, props: { row, close: () => void unmount(dialog) } });
  }

  function run(work: () => void) {
    close();
    work();
  }

  function unread() {
    // The session on screen is read again at once.
    const { id } = row;
    if (link.current === id) link.open(null);
    link.to(id, { unread: true });
  }

  function later(hours: number) {
    const time = new Date();
    if (hours) time.setHours(time.getHours() + hours);
    else {
      time.setDate(time.getDate() + 1);
      time.setHours(9, 0, 0, 0);
    }
    link.to(row.id, { folder: `later:${Math.floor(time.getTime() / 1000)}` });
  }

  async function fork() {
    try {
      const at = link.current;
      const copy = await link.copyOf(row.id, "duplicate");
      if (link.current === at) link.open(copy);
    } catch (e) {
      link.problem = (e as Error).message;
    }
  }
</script>

{#if sure}
  <p class="sure">{t("Удалить сессию, разговор и артефакты? Коммиты останутся в ветке.")}</p>
  {#if dirty === "asking"}
    <p class="sure mu" role="status">{t("Проверяю незакоммиченные файлы…")}</p>
  {:else if dirty === "unknown"}
    <p class="sure wa" role="status">{t("Не удалось проверить незакоммиченные файлы. Если они есть, то останутся в папке сессии.")}</p>
  {:else if dirty}
    <p class="sure wa" role="status">{t("Не закоммичено файлов: {0}. Они останутся в папке сессии: {1}", dirty.count, dirty.path)}</p>
  {/if}
  <button class="mi bad" onclick={() => run(() => link.to(row.id, "delete"))}>{t("Удалить")}</button>
  <button class="mi" onclick={() => (sure = false)}>{t("Отмена")}</button>
{:else if adding}
  {#each free as dir (dir)}
    <button class="mi" title={dir} onclick={() => run(() => link.to(row.id, { add_folder: dir }))}>{folderName(dir)}<span class="mu sm el">{dir}</span></button>
  {:else}
    <p class="mu sure">{t("Других проектов на этом воркере нет.")}</p>
  {/each}
  <button class="mi" onclick={() => (adding = false)}>{t("Назад")}</button>
{:else}
  <button class="mi" onclick={() => run(rename)}>{t("Переименовать")}</button>
  <button class="mi" onclick={() => run(() => link.to(row.id, { folder: row.folder === "pinned" ? null : "pinned" }))}>
    {row.folder === "pinned" ? t("Открепить") : t("Закрепить")}
  </button>
  {#if row.folder?.startsWith("later:")}
    <button class="mi" onclick={() => run(() => link.to(row.id, { folder: null }))}>{t("Вернуть из отложенных")}</button>
  {:else}
    <button class="mi" onclick={() => run(() => later(3))}>{t("Отложить на 3 часа")}</button>
    <button class="mi" onclick={() => run(() => later(0))}>{t("Отложить до завтра")}</button>
  {/if}
  <button class="mi" onclick={() => run(unread)}>{t("Отметить непрочитанной")}</button>
  <button class="mi two" onclick={() => run(fork)}><span>{t("Копия разговора")}</span><span class="mu sm">{t("Файлы общие с этой сессией")}</span></button>
  {#if meta}
    <button class="mi" disabled={working} onclick={() => (adding = true)}>{t("Добавить папку…")}</button>
    {#each extra as dir (dir)}
      <button class="mi" title={dir} disabled={working} onclick={() => run(() => link.to(row.id, { drop_folder: dir }))}>{t("Убрать папку {0}", folderName(dir))}</button>
    {/each}
    {#if working && extra.length}<p class="mu sm sure">{t("Папки меняются, когда агент не работает.")}</p>{/if}
  {/if}
  {#if movable}<button class="mi" onclick={() => run(move)}>{t("Перенести на другой воркер…")}</button>{/if}
  <button class="mi" onclick={() => run(() => link.to(row.id, { done: !row.archived }))}>{doneLabel(row)}</button>
  <div class="line"></div>
  <button class="mi bad" onclick={ask}>{t("Удалить")}</button>
{/if}

<style>
  .sure { padding: 6px 9px; max-width: 240px; overflow-wrap: anywhere; }
  .two { padding-block: 4px; flex-direction: column; align-items: start; gap: 0; }
</style>
