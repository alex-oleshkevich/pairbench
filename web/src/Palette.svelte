<script lang="ts">
  import { untrack } from "svelte";
  import { askProject, askSession } from "./api";
  import { chosen as chosenDoc } from "./Docs.svelte";
  import { chosen as chosenIssue } from "./Issues.svelte";
  import Icon from "./Icon.svelte";
  import type { IconName } from "./icons";
  import { link } from "./link.svelte";
  import Search from "./Search.svelte";
  import { openSide } from "./SideChat.svelte";
  import { folderName } from "./text.svelte";
  import { view } from "./view.svelte";
  import type { Issue, Row } from "./wire";
  import { t } from "./words";

  interface Props { row: Row | undefined; rename: () => void }
  let { row, rename }: Props = $props();

  interface Entry { icon: IconName; label: string; about: string; said?: true; run: () => void }

  let dialog: HTMLDialogElement;
  let text = $state("");
  let chosen = $state(0);
  let files = $state.raw<string[]>([]);
  let issues = $state.raw<Issue[]>([]);
  let docs = $state.raw<string[]>([]);
  let asked = 0;
  let said = $state.raw<(Entry & { said: true })[]>([]);

  $effect(() => {
    if (!view.palette) return dialog.close();
    // A row that changes while the palette is open must not wipe what is typed.
    untrack(() => {
      text = "";
      chosen = 0;
      dialog.showModal();
      files = issues = docs = [];
      const mine = ++asked;
      if (!row) return;
      const { worker, project } = row;
      askSession(row, "files", null).then((all) => mine === asked && (files = all), () => {});
      askProject<Issue[]>(worker, project, "issues").then((all) => mine === asked && (issues = all), () => {});
      askProject<string[]>(worker, project, "docs").then((all) => mine === asked && (docs = all), () => {});
    });
  });

  const commands = $derived.by((): Entry[] => {
    const all: [IconName, string, string, () => void][] = [
      ["plus", t("Новая сессия"), "Alt N", () => link.open(null)],
      ["chat", t("Список сессий"), "Ctrl B", () => view.toggle("sidebar")],
      ["panel", t("Рабочая зона"), "Ctrl J", () => view.toggle("work")],
      ["gear", t("Настройки"), "", () => (view.settings = "")],
      ["phone", t("Подключить устройство"), "", () => (view.settings = "devices")],
    ];
    if (row) {
      const { id, archived, folder } = row;
      all.push(
        ["file", t("Файлы и изменения"), "", () => view.show("files")],
        ["max", t("Терминал"), "", () => view.show("terminal")],
        ["chat", t("Боковой чат"), "", openSide],
        ["pr", "Pull request", "", () => view.show("pull")],
        ["stop", t("Остановить агента"), "", () => link.to(id, "stop")],
        ["stop", t("Остановить всё в сессии"), "", () => link.to(id, "stop_all")],
        ["search", t("Проверить изменения другим взглядом"), t("Ревью агентом"), () => link.to(id, { review: null })],
        ["more", t("Переименовать сессию"), "", rename],
        ["pick", folder === "pinned" ? t("Открепить сессию") : t("Закрепить сессию"), "", () => link.to(id, { folder: folder === "pinned" ? null : "pinned" })],
        ["check", archived ? t("Вернуть сессию в работу") : t("Завершить сессию"), "", () => link.to(id, { done: !archived })],
        ["fork", t("Сделать копию сессии"), "", () => {
          const at = link.current;
          link.copyOf(id, "duplicate").then((copy) => link.current === at && link.open(copy), (e: Error) => (link.problem = e.message));
        }],
      );
    }
    all.push(
      ["pr", t("Ревью"), t("Pull request проекта"), () => (view.screen = "reviews")],
      ["issue", t("Задачи"), "", () => (view.screen = "issues")],
      ["docs", t("Доки"), "", () => (view.screen = "docs")],
      ["flow", t("Воркфлоу"), "", () => (view.screen = "flows")],
    );
    return all.map(([icon, label, about, run]) => ({ icon, label, about, run }));
  });

  const sessions = $derived(
    [...link.rows.values()]
      .filter((r) => !r.beside)
      .sort((a, b) => b.updated - a.updated)
      .map((r): Entry => ({ icon: "chat", label: r.title || t("Новая сессия"), about: folderName(r.project), run: () => link.open(r.id) })),
  );

  function openIn(screen: "issues" | "docs", id: string) {
    if (!row) return;
    const key = `${row.worker}\n${row.project}`;
    (screen === "docs" ? chosenDoc : chosenIssue).set(key, id);
    view.project = key;
    view.keep("project");
    view.screen = screen;
  }

  const found = $derived.by(() => {
    const words = text.toLowerCase().split(/\s+/).filter(Boolean);
    const fits = (entry: Entry) => words.every((w) => `${entry.label} ${entry.about}`.toLowerCase().includes(w));
    const names = files.map((path): Entry => ({ icon: "file", label: folderName(path), about: path, run: () => view.openFile(path) }));
    if (!words.length) return [...commands.slice(0, 9), ...sessions.slice(0, 6)];
    const tasks = issues.map((i): Entry => ({ icon: "issue", label: i.title, about: i.name, run: () => openIn("issues", i.id) }));
    const pages = docs.map((path): Entry => ({ icon: "docs", label: folderName(path), about: path, run: () => openIn("docs", path) }));
    return [...commands.filter(fits).slice(0, 9), ...sessions.filter(fits).slice(0, 8), ...names.filter(fits).slice(0, 12), ...tasks.filter(fits).slice(0, 8), ...pages.filter(fits).slice(0, 8), ...said];
  });

  function run(entry: Entry | undefined) {
    if (!entry) return;
    view.palette = false;
    entry.run();
  }

  function pressed(event: KeyboardEvent) {
    if (event.key === "Enter") run(found[chosen]);
    else if (event.key === "ArrowDown") chosen = Math.min(chosen + 1, found.length - 1);
    else if (event.key === "ArrowUp") chosen = Math.max(chosen - 1, 0);
    else return;
    event.preventDefault();
    requestAnimationFrame(() => dialog.querySelector(".on")?.scrollIntoView({ block: "nearest" }));
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
<dialog bind:this={dialog} aria-label={t("Команды")} onclose={() => (view.palette = false)} onclick={(e) => e.target === dialog && dialog.close()}>
  <input aria-label={t("Команда, сессия или файл")} placeholder={t("Команда, сессия, файл или слова из разговора")} role="combobox" aria-expanded="true" aria-controls="found" aria-activedescendant={found.length ? `found-${chosen}` : undefined} bind:value={text} oninput={() => (chosen = 0)} onkeydown={pressed} />
  <div id="found" role="listbox" aria-label={t("Найдено")}>
    {#each found as entry, n (n)}
      {#if entry.said && !found[n - 1]?.said}<p class="mu sm group" role="presentation">{t("В разговорах")}</p>{/if}
      <button class={["mi", { on: n === chosen, said: entry.said }]} role="option" id="found-{n}" aria-selected={n === chosen} onclick={() => run(entry)}>
        <Icon name={entry.icon} size={14} /><span class="el">{entry.label}</span><span class="grow"></span><span class="mu sm el">{entry.about}</span>
      </button>
    {:else}
      <p class="mu none">{t("Ничего не нашлось.")}</p>
    {/each}
  </div>
  {#if view.palette}<Search {text} bind:entries={said} />{/if}
</dialog>

<style>
  dialog { width: min(600px, 100vw - 24px); margin-top: 12vh; padding: 0; overflow: hidden; }
  input { width: 100%; height: 40px; padding: 0 14px; border: 0; border-bottom: 1px solid var(--ln); outline: 0; background: none; }
  @media (pointer: coarse) { input { height: 44px; } }
  [role="listbox"] { max-height: 50vh; overflow: auto; padding: 4px; }
  .mi .el { max-width: 60%; }
  .none { padding: 12px; }
  .said .mu { max-width: 35%; }
  .group { padding: 6px 9px 2px; }
</style>
