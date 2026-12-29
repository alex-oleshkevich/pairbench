<script lang="ts">
  import { untrack } from "svelte";
  import { artifacts } from "./artifacts.svelte";
  import { askPulls, askSession } from "./api";
  import type { Copy } from "./copy.svelte";
  import { parse, type DiffFile } from "./DiffParse";
  import DiffView, { place, type Draft, type Note } from "./DiffView.svelte";
  import FilesAll from "./FilesAll.svelte";
  import FolderMenu from "./FolderMenu.svelte";
  import Icon from "./Icon.svelte";
  import { link } from "./link.svelte";
  import Menu from "./Menu.svelte";
  import { many } from "./text.svelte";
  import { named } from "./rules";
  import { view } from "./view.svelte";
  import { panelOf } from "./PullData.svelte";
  import type { Commit, Row, Span } from "./wire";
  import { t } from "./words";

  interface Props { row: Row; copy: Copy; dir: string | undefined }
  let { row, copy, dir }: Props = $props();

  const EVERY = 2000;
  const NOTES = untrack(() => `pairbench.notes.${row.id}${dir ? `:${dir}` : ""}`);

  let span = $state.raw<Span | "last">("all");
  let spaces = $state(true);
  let columns = $state(localStorage.getItem("pairbench.diff") === "split");
  let width = $state(0);
  let screen = $state(0);
  let onScreen = $state(false);
  let hidden = $state(document.hidden);
  let version = $state(0);

  let changes = $state.raw<{ files: DiffFile[]; generated: Set<string>; text: string } | null>(null);
  let commits = $state.raw<Commit[]>([]);
  let failed = $state<string | null>(null);
  let unfolded = $state(false);
  const DRAFT = `${NOTES}.draft`;
  let notes = $state.raw<Note[]>(kept(NOTES, []));
  let draft = $state<Draft | null>(kept(DRAFT, null));
  $effect(() => {
    if (draft) localStorage.setItem(DRAFT, JSON.stringify(draft));
    else localStorage.removeItem(DRAFT);
  });
  // svelte-ignore state_referenced_locally
  let chosen = $state<string | null>(draft?.path ?? null);
  let target = $state.raw<{ path: string; line?: number } | null>(null);
  let picked = $state.raw<{ path: string } | null>(null);
  const handed = $derived(artifacts.of(row.id));

  const narrow = $derived(width < 520);
  const split = $derived(columns && !narrow && screen >= 720);

  const snapshots = $derived(dir ? copy.head?.meta.extra.find((e) => e.dir === dir)?.snapshots : copy.head?.meta.snapshots);
  const turns = $derived.by(() => {
    const [entries, known] = [copy.entries, snapshots];
    // What a person wrote does not change, so a word more in an answer must not walk the conversation.
    return untrack(() => entries.flatMap(({ item }) => (item.kind === "user" && known?.[item.id] ? [{ id: item.id, text: named(item.text, link.rows) }] : [])).reverse());
  });
  const short = (text: string) => (text.length > 40 ? `${text.slice(0, 40).trimEnd()}…` : text);
  const spanName = $derived.by(() => {
    if (span === "all") return t("За всю сессию");
    if (span === "unseen") return t("Непросмотренное");
    if (span === "last") return t("Последний ход");
    if ("turn" in span) {
      const { turn } = span;
      return short(turns.find((t) => t.id === turn)?.text ?? t("Ход"));
    }
    const { commit } = span;
    return short(commits.find((c) => c.hash === commit)?.subject ?? commit);
  });
  const spanIs = (other: Span | "last") => JSON.stringify(span) === JSON.stringify(other);

  const files = $derived(changes?.files ?? []);
  const plain = $derived(files.filter((f) => !changes?.generated.has(f.path)));
  const made = $derived(files.filter((f) => changes?.generated.has(f.path)));
  const file = $derived(files.find((f) => f.path === chosen) ?? plain[0] ?? made[0]);
  const shared = $derived(new Set(files.map((f) => base(f.path)).filter((name, i, all) => all.indexOf(name) !== i)));
  const lost = $derived(notes.filter((n) => !files.some((f) => f.path === n.path)));
  const count = (path: string) => notes.filter((n) => n.path === path).length;
  const base = (path: string) => path.slice(path.lastIndexOf("/") + 1);

  function kept<T>(name: string, first: T): T {
    try {
      return JSON.parse(localStorage.getItem(name) ?? "null") ?? first;
    } catch {
      return first;
    }
  }

  function keep(next: Note[]) {
    notes = next;
    if (next.length) localStorage.setItem(NOTES, JSON.stringify(next));
    else localStorage.removeItem(NOTES);
  }

  function send() {
    const text = notes
      .map((n) => {
        const fence = "`".repeat(Math.max(3, ...[...n.code.matchAll(/`+/g)].map((m) => m[0].length + 1)));
        return `${dir ? `${dir}/` : ""}${n.path}:${place(n)}\n${fence}diff\n${n.code}\n${fence}\n${n.text}`;
      })
      .join("\n\n");
    link.to(row.id, { submit: { prompt: { text }, when: "next", terminal: null } });
    keep([]);
  }

  const panel = $derived(panelOf(row.id, dir));
  const alone = $derived(panel.info?.remote === false);
  const origin = $derived(dir ? undefined : copy.head?.meta.worktree?.origin);
  let checkedOut = $state<string | null>(null);
  const main = $derived(panel.info?.base ?? checkedOut);
  $effect(() => {
    if (!alone || !origin || panel.info?.base) return;
    const [worker, at] = [row.worker, row.project];
    untrack(() => askPulls(worker, at, "pull", null).then((said) => (checkedOut = said.branch), () => {}));
  });

  function tell(text: string) {
    view.insert = { session: row.id, text };
    view.part = "agent";
  }

  function arrange(two: boolean) {
    columns = two;
    localStorage.setItem("pairbench.diff", two ? "split" : "one");
  }

  let asked = 0;
  let query = "";

  async function load() {
    const mine = ++asked;
    const now = JSON.stringify([span, spaces]);
    if (now !== query) {
      changes = null;
      failed = null;
      query = now;
    }
    const wanted: Span | null = span === "last" ? (turns[0] ? { turn: turns[0].id } : null) : span;
    askSession(row, "commits", null, dir).then(
      (all) => (commits = all),
      () => {},
    );
    if (!wanted) return void (changes = { files: [], generated: new Set(), text: "" });
    try {
      const got = await askSession(row, "changes", { span: wanted, spaces }, dir);
      if (mine !== asked) return;
      failed = null;
      const generated = new Set(got.generated);
      if (got.text !== changes?.text) changes = { files: parse(got.text), generated, text: got.text };
    } catch (e) {
      if (mine === asked) failed = (e as Error).message;
    }
  }

  const stamp = $derived(`${copy.head?.meta.updated}:${copy.head?.meta.in_turn}:${copy.head?.meta.seen}`);
  let loaded = "";
  let last = 0;

  $effect(() => {
    const now = stamp;
    if (!onScreen || hidden || now === loaded) return;
    const timer = setTimeout(() => {
      loaded = now;
      last = Date.now();
      version++;
    }, Math.max(0, last + EVERY - Date.now()));
    return () => clearTimeout(timer);
  });

  $effect(() => {
    void [span, spaces];
    if (version) untrack(load);
  });

  $effect(() => {
    const at = view.file;
    if (!at) return;
    const own = untrack(() => handed?.find((a) => a.path === at.path));
    if (own) {
      picked = { path: own.name };
      view.listing = "artifacts";
      view.file = null;
      return;
    }
    const meta = copy.head?.meta;
    const full = meta && !at.path.startsWith("/") ? `${meta.cwd}/${at.path}` : at.path;
    const roots = meta ? [meta.cwd, ...meta.extra.map((e) => e.dir)] : [];
    const root = roots.filter((r) => full.startsWith(`${r}/`)).sort((a, b) => b.length - a.length)[0];
    const other = root === meta?.cwd ? undefined : root;
    // Another folder remounts this panel, which then takes the file.
    if (root && other !== dir) return void (other ? view.dirs.set(row.id, other) : view.dirs.delete(row.id));
    target = { path: root ? full.slice(root.length + 1) : at.path, line: at.line };
    view.listing = "all";
    view.file = null;
  });

  function seen(box: HTMLElement) {
    const observer = new IntersectionObserver(([entry]) => (onScreen = !!entry?.isIntersecting));
    observer.observe(box);
    return () => observer.disconnect();
  }
</script>

<svelte:window bind:innerWidth={screen} />
<svelte:document onvisibilitychange={() => (hidden = document.hidden)} />

{#snippet entry(f: DiffFile)}
  <button class={["mi", { on: f === file }]} title={f.from ? `${f.from} → ${f.path}` : f.path} aria-current={f === file} onclick={() => (chosen = f.path)}>
    <Icon name="file" size={13} />
    <span class={["el name", { gone: f.status === "deleted" }]}>{base(f.path)}</span>
    <span class="el mu sm dir">{shared.has(base(f.path)) ? f.path.slice(0, f.path.lastIndexOf("/") + 1) || "./" : ""}</span>
    {#if count(f.path)}<span class="cnt" title={many(count(f.path), "замечание", "замечания", "замечаний")}>{count(f.path)}</span>{/if}
    <span class="sm stat"><span class="plus">+{f.added}</span> <span class="minus">−{f.removed}</span></span>
  </button>
{/snippet}

{#snippet option(f: DiffFile)}
  <option value={f.path}>{shared.has(base(f.path)) ? f.path : base(f.path)} +{f.added} −{f.removed}{count(f.path) ? t(", замечаний: {0}", count(f.path)) : ""}</option>
{/snippet}

{#snippet hand(style: string)}
  {#if alone}
    <button class={origin ? "btn2" : style} onclick={() => tell(t("Закоммить изменения."))}>{t("Закоммитить")}</button>
    {#if origin}
      <button class={style} onclick={() => tell(t("Закоммить изменения и влей эту ветку в {0} в папке проекта {1}. Если есть конфликты, спроси меня.", main ?? t("основную ветку"), origin))}>{main ? t("Влить в {0}", main) : t("Влить в основную ветку")}</button>
    {/if}
  {:else if row.pull && !dir}
    <button class={style} onclick={() => view.show("pull")}>{t("Открыть PR #{0}", row.pull.number)}</button>
  {:else}
    <button class={style} onclick={() => view.show("pull")}>{t("Создать PR")}</button>
  {/if}
{/snippet}

{#snippet pick(value: Span | "last", name: string, close: () => void)}
  <button class={["mi", { on: spanIs(value) }]} aria-pressed={spanIs(value)} disabled={value === "last" && !turns.length} onclick={() => ((span = value), close())}><span class="el">{name}</span></button>
{/snippet}

<div class="files" data-commands={t("Файлы")} bind:clientWidth={width} {@attach seen}>
  <div class="bar top">
    <FolderMenu session={row.id} {dir} />
    <div class="seg" role="group" aria-label={t("Какие файлы")}>
      <button aria-pressed={view.listing === "changed"} onclick={() => (view.listing = "changed")}>{t("Изменённые")}{changes ? ` ${files.length}` : ""}</button>
      <button aria-pressed={view.listing === "all"} onclick={() => (view.listing = "all")}>{t("Все")}</button>
      {#if handed?.length || view.listing === "artifacts"}
        <button aria-pressed={view.listing === "artifacts"} onclick={() => (view.listing = "artifacts")}>{t("Артефакты")}{handed?.length ? ` ${handed.length}` : ""}</button>
      {/if}
    </div>
    {#if view.listing === "changed"}
      <Menu label={t("Что показать: {0}", spanName)} class="acc span">
        {#snippet button()}<span class="el">{spanName}</span><Icon name="chevd" size={12} />{/snippet}
        {#snippet children(close)}
          {@render pick("all", t("За всю сессию"), close)}
          {@render pick("unseen", t("Непросмотренное"), close)}
          {@render pick("last", t("Последний ход"), close)}
          {#if turns.length > 1}
            <div class="line"></div>
            <p class="head mu sm">{t("Ходы")}</p>
            {#each turns as turn (turn.id)}{@render pick({ turn: turn.id }, short(turn.text), close)}{/each}
          {/if}
          {#if commits.length}
            <div class="line"></div>
            <p class="head mu sm">{t("Коммиты")}</p>
            {#each commits as commit (commit.hash)}{@render pick({ commit: commit.hash }, short(commit.subject), close)}{/each}
          {/if}
        {/snippet}
      </Menu>
      <span class="grow"></span>
      <Menu label={t("Вид изменений")} class="ib">
        {#snippet button()}<Icon name="more" />{/snippet}
        {#snippet children(close)}
          {#if !narrow && screen >= 720}
            <button class={["mi", { on: columns }]} aria-pressed={columns} onclick={() => (arrange(true), close())}>{t("В две колонки")}</button>
            <button class={["mi", { on: !columns }]} aria-pressed={!columns} onclick={() => (arrange(false), close())}>{t("В одну колонку")}</button>
            <div class="line"></div>
          {/if}
          <button class={["mi", { on: !spaces }]} aria-pressed={!spaces} onclick={() => ((spaces = !spaces), close())}>{t("Скрыть пробелы")}</button>
          <button class="mi" onclick={() => (link.to(row.id, "accept"), close())}>{t("Отметить просмотренным")}</button>
        {/snippet}
      </Menu>
      {#if notes.length}
        {#if !narrow}{@render hand("btn2")}{/if}
        <button class="btn" onclick={send}>{t("Отправить {0}", many(notes.length, "замечание", "замечания", "замечаний"))}</button>
      {:else}
        {@render hand("btn")}
      {/if}
    {/if}
  </div>

  {#if view.listing === "all"}
    <FilesAll {row} {dir} {version} bind:target />
  {:else if view.listing === "artifacts"}
    <FilesAll {row} {dir} {version} artifacts={handed} bind:target={picked} />
  {:else}
    {#if failed}
      <div class="failed" role="alert"><span class="er">{failed}</span> <button class="btn2" onclick={load}>{t("Повторить")}</button></div>
    {/if}
    {#each lost as note (note.id)}
      <div class="failed">
        <span class="grow"><span class="mu sm">{note.path}:{place(note)}</span> {note.text}</span>
        <button class="ib" aria-label={t("Удалить замечание")} onclick={() => keep(notes.filter((n) => n.id !== note.id))}><Icon name="x" size={14} /></button>
      </div>
    {/each}
    {#if !changes}
      {#if !failed}<p class="empty">{t("Загружаю…")}</p>{/if}
    {:else if !file}
      <p class="empty">{span === "unseen" ? t("Непросмотренных изменений нет.") : t("Изменений пока нет.")}</p>
    {:else}
      <div class="changed">
        {#if narrow}
          <select class="field" aria-label={t("Файл")} value={file.path} onchange={(e) => (chosen = e.currentTarget.value)}>
            {#each plain as f (f.path)}{@render option(f)}{/each}
            {#if made.length}<optgroup label={t("Сгенерированные")}>{#each made as f (f.path)}{@render option(f)}{/each}</optgroup>{/if}
          </select>
        {:else}
          <nav class="list" aria-label={t("Изменённые файлы")}>
            {#each plain as f (f.path)}{@render entry(f)}{/each}
            {#if made.length}
              <button class="mi mu sm" aria-expanded={unfolded} onclick={() => (unfolded = !unfolded)}>
                <Icon name={unfolded ? "chevd" : "chev"} size={12} />{t("Сгенерированные: {0}", made.length)}
              </button>
              {#if unfolded}{#each made as f (f.path)}{@render entry(f)}{/each}{/if}
            {/if}
          </nav>
        {/if}
        {#key file.path}
          <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
          <div class="scroll" tabindex="0" role="region" aria-label={t("Изменения в {0}", file.path)}>
            <DiffView
              {file}
              {split}
              bind:draft
              notes={notes.filter((n) => n.path === file.path)}
              add={(note) => keep([...notes, { ...note, id: crypto.randomUUID() }])}
              drop={(id) => keep(notes.filter((n) => n.id !== id))}
            />
          </div>
        {/key}
      </div>
    {/if}
  {/if}
</div>

<style>
  .files { flex: 1; min-width: 0; min-height: 0; display: flex; flex-direction: column; container: files / inline-size; }
  .top { height: auto; min-height: 34px; padding-block: 3px; flex-wrap: wrap; }
  .seg button { white-space: nowrap; }
  .top :global(.span) { min-width: 0; max-width: 210px; white-space: nowrap; }
  .head { padding: 2px 9px; }
  .failed { flex: none; padding: 4px 8px 4px 12px; display: flex; align-items: center; gap: 8px; border-bottom: 1px solid var(--ln); overflow-wrap: anywhere; }
  .changed { flex: 1; min-height: 0; display: flex; }
  .list { width: 188px; flex: none; overflow: auto; padding: 6px; border-right: 1px solid var(--ln); }
  .list .mi { min-height: 24px; padding: 0 7px; gap: 6px; }
  .name { flex: 0 1 auto; }
  .gone { text-decoration: line-through; }
  .dir { flex: 1 100 0; min-width: 0; }
  .stat { flex: none; margin-left: auto; white-space: nowrap; }
  .plus { color: var(--addi); }
  .minus { color: var(--deli); }
  .cnt { flex: none; min-width: 16px; padding: 0 4px; border-radius: 8px; background: var(--was); color: var(--wa); font-size: 11px; font-weight: 600; text-align: center; line-height: 16px; }
  .scroll { flex: 1; min-width: 0; min-height: 0; overflow: auto; container-type: inline-size; }
  @container files (width < 520px) {
    .changed { flex-direction: column; }
    .changed > select { flex: none; width: auto; margin: 6px 8px; }
  }
  @media (pointer: coarse) {
    .top { min-height: 52px; }
    .top .seg button { min-width: 44px; }
    .list .mi { min-height: 44px; }
  }
</style>
