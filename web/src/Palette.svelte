<script lang="ts">
  import { untrack } from "svelte";
  import { askProject, askSession } from "./api";
  import { COMPACT, MODES, planned, unplan, waiting } from "./Composer.svelte";
  import { chosen as chosenDoc } from "./Docs.svelte";
  import { chosen as chosenIssue } from "./Issues.svelte";
  import Icon from "./Icon.svelte";
  import type { IconName } from "./icons";
  import { link } from "./link.svelte";
  import { notify } from "./notify.svelte";
  import Search from "./Search.svelte";
  import { applyTheme, type Theme } from "./Settings.theme";
  import { openSide } from "./SideChat.svelte";
  import { panelOf } from "./PullData.svelte";
  import { projectName } from "./rules";
  import { folderName } from "./text.svelte";
  import { doneLabel } from "./labels";
  import { view } from "./view.svelte";
  import type { Issue, Mode, Row } from "./wire";
  import { language, speak, t } from "./words";

  interface Props { row: Row | undefined; rename: () => void }
  let { row, rename }: Props = $props();

  interface Entry { icon: IconName; label: string; about: string; said?: true; here?: true; run: () => void }

  let dialog: HTMLDialogElement;
  let text = $state("");
  let chosen = $state(0);
  let files = $state.raw<string[]>([]);
  let issues = $state.raw<Issue[]>([]);
  let docs = $state.raw<string[]>([]);
  let asked = 0;
  let said = $state.raw<(Entry & { said: true })[]>([]);

  let shown = $state.raw<Entry[]>([]);

  function onScreen(): Entry[] {
    const buttons = [...document.querySelectorAll<HTMLButtonElement>("[data-commands] button:not(:disabled)")]
      .filter((b) => b.role !== "tab" && b.role !== "option" && !b.closest(".pop, li, .remark, .failed, .queued") && b.checkVisibility({ visibilityProperty: true }))
      .map((b): Entry => ({ icon: "play", label: (b.getAttribute("aria-label") ?? b.textContent ?? "").trim(), about: b.closest<HTMLElement>("[data-commands]")!.dataset.commands!, here: true, run: () => b.click() }))
      .filter((e) => e.label);
    const menu = (within: string, name: string, items: (string | [string, string] | false)[]): Entry[] => {
      const opener = document.querySelector<HTMLElement>(`${within} [aria-label="${CSS.escape(name)}"]`);
      if (!opener) return [];
      return items.filter((item) => item !== false).map((item) => {
        const [text, label] = typeof item === "string" ? [item, item] : item;
        const press = () => [...opener.nextElementSibling!.querySelectorAll("button")].find((b) => b.textContent?.trim() === text)?.click();
        // The menu draws what is in it only after it has opened.
        return { icon: "more", label, about: name, here: true, run: () => (opener.click(), setTimeout(press, 50)) };
      });
    };
    const of = row;
    const movable = !!of && !!link.workers.get(of.worker)?.online && [...link.workers.values()].some((w) => w.online && w.name !== of.worker);
    const put = !!of?.folder?.startsWith("later:");
    const box = document.querySelector<HTMLTextAreaElement>(".agent textarea");
    return [
      ...(box?.value.trim() ? [{ icon: "play", label: t("Отправить сразу"), about: "Ctrl Enter", here: true, run: () => box.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true })) } as Entry] : []),
      ...menu("header", t("Действия с сессией"), [
        !put && t("Отложить на 3 часа"),
        !put && t("Отложить до завтра"),
        put && t("Вернуть из отложенных"),
        t("Отметить непрочитанной"),
        t("Добавить папку…"),
        movable && t("Перенести на другой воркер…"),
        [t("Удалить"), t("Удалить сессию")],
      ]),
      ...menu(".work", t("Вид изменений"), [t("В две колонки"), t("В одну колонку"), t("Скрыть пробелы"), t("Отметить просмотренным")]),
      ...menu(".work", t("Действия с PR"), [t("Закрыть PR"), t("Открыть снова")]),
      ...buttons,
    ];
  }

  $effect(() => {
    if (!view.palette) return dialog.close();
    // A row that changes while the palette is open must not wipe what is typed.
    untrack(() => {
      text = "";
      chosen = 0;
      shown = onScreen();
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
    const keys = (name: string) => (matchMedia("(pointer: coarse)").matches ? "" : name);
    const all: [IconName, string, string, () => void][] = [
      ["plus", t("Новая сессия"), keys("Alt N"), () => (link.open(null), (view.composing = true))],
      ["chat", t("Список сессий"), keys("Ctrl B"), () => view.toggle("sidebar")],
      ["panel", t("Рабочая зона"), keys("Ctrl J"), () => view.toggle("work")],
      ["gear", t("Настройки"), "", () => (view.settings = "")],
      ["phone", t("Подключить устройство"), "", () => (view.settings = "devices")],
    ];
    const asking = [...link.rows.values()].find((r) => r.state === "waiting");
    if (row) {
      const { id, archived, folder } = row;
      all.push(
        ["file", t("Файлы и изменения"), "", () => view.show("files")],
        ["max", t("Терминал"), "", () => view.show("terminal")],
        ["chat", t("Боковой чат"), "", openSide],
        ...(panelOf(id, undefined).info?.remote === false ? [] : [["pr", "Pull request", "", () => view.show("pull")] as [IconName, string, string, () => void]]),
        ["ext", t("Браузер"), "", () => view.show("browser")],
        ...(link.workers.get(row.worker)?.android?.includes(row.project) ? [["phone", t("Эмулятор"), "", () => view.show("device")] as [IconName, string, string, () => void]] : []),
        ...(row.state === "running" || row.state === "waiting" || row.commands
          ? ([["stop", t("Остановить агента"), "", () => link.to(id, "stop")], ["stop", t("Остановить всё в сессии"), "", () => link.to(id, "stop_all")]] as [IconName, string, string, () => void][])
          : []),
        ["search", t("Проверить изменения вторым агентом"), t("Ревью агентом"), () => link.to(id, { review: null })],
        ["more", t("Переименовать сессию"), "", rename],
        ["pick", folder === "pinned" ? t("Открепить сессию") : t("Закрепить сессию"), "", () => link.to(id, { folder: folder === "pinned" ? null : "pinned" })],
        ["check", doneLabel(row), "", () => link.to(id, { done: !archived })],
        ["fork", t("Копия разговора"), t("Файлы общие с этой сессией"), () => {
          const at = link.current;
          link.copyOf(id, "duplicate").then((copy) => link.current === at && link.open(copy), (e: Error) => (link.problem = e.message));
        }],
      );
      const meta = link.copy.head?.meta.id === id ? link.copy.head.meta : undefined;
      if (meta) {
        const own = link.copy.head!.agent_modes;
        for (const mode of own) all.push(["edit", t("Режим: {0}", mode.name), "", () => link.to(id, { agent_mode: mode.id })]);
        if (!own.length && !link.workers.get(row.worker)?.agents.find((a) => a.id === row.agent)?.own_modes) for (const [mode, [name]] of Object.entries(MODES)) all.push(["edit", t("Режим: {0}", name), "", () => link.to(id, { mode: mode as Mode })]);
        if (!link.workers.get(row.worker)?.agents.find((a) => a.id === row.agent)?.own_modes) all.push(["max", t("Сжать разговор"), "", () => link.to(id, COMPACT)]);
        if (meta.queue_paused && meta.queue.length) all.push(["play", t("Продолжить очередь"), "", () => link.to(id, "resume_queue")]);
        if (meta.goal) all.push(["x", t("Снять цель"), "", () => link.to(id, "drop_goal")]);
        if (meta.switch) all.push(["x", t("Отменить смену агента"), "", () => link.switchTo(id, { agent: row.agent, model: null })]);
        for (const task of link.copy.head!.tasks) all.push(["stop", t("Остановить: {0}", task.title), "", () => link.to(id, { stop_task: task.id })]);
      }
      if (planned.get(id) && waiting(id)) all.push(["x", t("Отменить отложенное сообщение"), "", () => void unplan(row)]);
    }
    if (asking) all.push(["chat", t("К сессии, которая ждёт вас"), "", () => link.go(asking.id)]);
    all.push(
      ["pr", t("Ревью"), "", () => (view.screen = "reviews")],
      ["issue", t("Задачи"), "", () => (view.screen = "issues")],
      ["docs", t("Доки"), "", () => (view.screen = "docs")],
      ["flow", t("Воркфлоу"), "", () => (view.screen = "flows")],
    );
    const sections: [string, string][] = [["general", t("Общие")], ["devices", t("Устройства")], ["workers", t("Воркеры")], ["projects", t("Проекты")], ["tools", t("MCP и скиллы")], ["secrets", t("Секреты")], ["about", t("О программе")]];
    for (const [section, name] of sections) all.push(["gear", t("Настройки: {0}", name), "", () => (view.settings = section)]);
    const themes: [Theme, string][] = [["", t("Как в системе")], ["light", t("Светлая")], ["dark", t("Тёмная")]];
    for (const [theme, name] of themes) all.push(["gear", t("Тема: {0}", name), "", () => applyTheme(theme)]);
    const other = language === "ru" ? "en" : "ru";
    all.push(["gear", t("Язык: {0}", other === "en" ? "English" : "\u0420\u0443\u0441\u0441\u043a\u0438\u0439"), "", () => speak(other)]);
    if (notify.can) all.push(["gear", t("Уведомления"), "", () => void notify.set(!notify.on)]);
    return all.map(([icon, label, about, run]) => ({ icon, label, about, run }));
  });

  const sessions = $derived(
    [...link.rows.values()]
      .filter((r) => !r.beside)
      .sort((a, b) => b.updated - a.updated)
      .map((r): Entry => ({ icon: "chat", label: r.title || t("Новая сессия"), about: projectName(r.project, r.worker, link.workers.values()), run: () => link.open(r.id) })),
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
    const actions = [...commands, ...shown].filter((e, n, all) => all.findIndex((o) => o.label === e.label) === n);
    if (!words.length) return [...sessions.slice(0, 6), ...commands.slice(0, 9)];
    const tasks = issues.map((i): Entry => ({ icon: "issue", label: i.title, about: i.name, run: () => openIn("issues", i.id) }));
    const pages = docs.map((path): Entry => ({ icon: "docs", label: folderName(path), about: path, run: () => openIn("docs", path) }));
    return [...actions.filter(fits).slice(0, 20), ...sessions.filter(fits).slice(0, 8), ...names.filter(fits).slice(0, 12), ...tasks.filter(fits).slice(0, 8), ...pages.filter(fits).slice(0, 8), ...said];
  });

  function run(entry: Entry | undefined) {
    if (!entry) return;
    view.palette = false;
    // Closed first, or it would take the focus from what the command opens.
    dialog.close();
    if (!entry.here) view.settings = null;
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
