<script lang="ts" module>
  import { SvelteMap } from "svelte/reactivity";

  const chosen = new SvelteMap<string, number>();
  const summaries = new Map<string, string>();
  const replies = new Map<string, Record<string, string>>();
</script>

<script lang="ts">
  import { onMount } from "svelte";
  import { askPulls } from "./api";
  import { parse } from "./DiffParse";
  import DiffView, { place, type Draft, type Note } from "./DiffView.svelte";
  import Icon from "./Icon.svelte";
  import PullBody from "./PullBody.svelte";
  import Markdown from "./Markdown.svelte";
  import Screen, { noFiles, startSession, type Place } from "./Screen.svelte";
  import { folderName, many } from "./text.svelte";
  import { t } from "./words";
  import type { Of, Pull } from "./wire";

  interface Props { at: Place }
  let { at }: Props = $props();

  type Brief = Of["pulls"][1][number];
  type Verdict = Of["submit"][0]["review"]["verdict"];
  const VERDICTS: [Verdict, string][] = [["comment", t("Комментарий")], ["approve", t("Одобрить")], ["request_changes", t("Нужны правки")]];
  const STATES = { open: t("Открыт"), draft: t("Черновик"), merged: t("Слит"), closed: t("Закрыт") };
  const REVIEWS: Record<string, string> = { Approved: t("Одобрен"), "Changes requested": t("Нужны правки"), "Review required": t("Ждёт ревью") };
  const OUTCOMES = { Failed: t("Упала"), Pending: t("Идёт"), Passed: t("Прошла"), Skipped: t("Пропущена") };

  let pulls = $state.raw<Brief[] | null>(null);
  let listError = $state("");
  let pull = $state.raw<Pull | null>(null);
  let diff = $state.raw<string | null>(null);
  let error = $state("");
  let notes = $state.raw<Note[]>([]);
  let draft = $state<Draft | null>(null);
  let path = $state("");
  let side = $state<"about" | "diff">("about");
  let verdict = $state<Verdict>("comment");
  let summary = $state("");
  let sending = $state(false);
  let sendError = $state("");
  let answers = $state.raw<Record<string, string>>({});
  let replying = $state("");
  let replyError = $state.raw<{ id: string; text: string } | null>(null);
  let starting = $state(false);
  let startError = $state("");
  let dialog = $state<HTMLDialogElement>();
  let asked = 0;

  const number = $derived(chosen.get(at.key) ?? null);
  const brief = $derived(pulls?.find((p) => p.number === number));
  const files = $derived(diff === null ? [] : parse(diff));
  const file = $derived(files.find((f) => f.path === path) ?? files[0]);
  const groups = $derived(
    [[t("Открытые"), pulls?.filter((p) => !p.draft) ?? []], [t("Черновики"), pulls?.filter((p) => p.draft) ?? []]] as const,
  );

  const store = (n: number) => `pairbench.review.${at.key}.${n}`;

  async function load() {
    listError = "";
    try {
      pulls = await askPulls(at.worker, at.dir, "pulls", null);
    } catch (e) {
      listError = (e as Error).message;
    }
  }

  async function read(n: number) {
    const mine = ++asked;
    error = "";
    try {
      const [of, text] = await Promise.all([askPulls(at.worker, at.dir, "pull_of", n), askPulls(at.worker, at.dir, "pull_diff", n)]);
      if (mine !== asked) return;
      pull = of;
      diff = text;
      if (!of) error = t("Такого pull request больше нет.");
    } catch (e) {
      if (mine === asked) error = (e as Error).message;
    }
  }

  function show(n: number) {
    chosen.set(at.key, n);
    pull = diff = draft = replyError = null;
    path = sendError = startError = "";
    summary = summaries.get(store(n)) ?? "";
    verdict = "comment";
    side = "about";
    let kept = replies.get(store(n));
    if (!kept) {
      const fresh = $state({});
      replies.set(store(n), (kept = fresh));
    }
    answers = kept;
    try {
      notes = JSON.parse(localStorage.getItem(store(n)) ?? "[]");
    } catch {
      notes = [];
    }
    void read(n);
  }

  onMount(() => {
    void load();
    if (number !== null) show(number);
  });

  function keep(next: Note[]) {
    notes = next;
    if (number === null) return;
    if (next.length) localStorage.setItem(store(number), JSON.stringify(next));
    else localStorage.removeItem(store(number));
  }

  async function submit() {
    const of = pull;
    if (!of || sending) return;
    sending = true;
    sendError = "";
    const sent = notes;
    const comments: Of["submit"][0]["review"]["comments"] = sent.map((n) => {
      const old = n.code.split("\n").every((line) => line.startsWith("-"));
      return [{ path: n.path, line: n.to, old, start: n.from === n.to ? null : [old, n.from] }, n.text];
    });
    try {
      await askPulls(at.worker, at.dir, "submit", { pull: of, review: { verdict, text: summary.trim(), comments } });
      // A note left while it was being sent stays.
      const rest = (JSON.parse(localStorage.getItem(store(of.number)) ?? "[]") as Note[]).filter((n) => !sent.some((s) => s.id === n.id));
      if (rest.length) localStorage.setItem(store(of.number), JSON.stringify(rest));
      else localStorage.removeItem(store(of.number));
      summaries.delete(store(of.number));
      if (number === of.number) {
        notes = rest;
        summary = "";
        dialog?.close();
        void read(of.number);
      }
    } catch (e) {
      if (number === of.number) sendError = (e as Error).message;
    }
    sending = false;
  }

  async function reply(thread: { id: string; resolvable: boolean }, resolve: boolean) {
    const of = pull;
    if (!of || replying) return;
    const text = answers[thread.id]?.trim() ?? "";
    replying = thread.id;
    replyError = null;
    try {
      await askPulls(at.worker, at.dir, "reply", { pull: of, thread, text, resolve });
      if (number === of.number) {
        delete answers[thread.id];
        await read(of.number);
      }
    } catch (e) {
      replyError = { id: thread.id, text: (e as Error).message };
    }
    replying = "";
  }

  async function hand() {
    const of = pull ?? brief;
    if (!of) return;
    starting = true;
    startError = "";
    try {
      await startSession(at, {
        text: t("Проверь pull request #{0} «{1}». Возьми его ветку через gh pr checkout {0}, прочитай изменения и напиши, что в них не так.\n{2}", of.number, of.title, of.url ?? ""),
      });
    } catch (e) {
      startError = (e as Error).message;
    }
    starting = false;
  }
</script>

<Screen title={t("Ревью")} open={number !== null} back={() => chosen.delete(at.key)}>
  {#snippet tools()}
    <button class="ib" aria-label={t("Обновить список")} title={t("Обновить")} onclick={() => (void load(), number !== null && void read(number))}><Icon name="reload" size={14} /></button>
  {/snippet}

  {#snippet list()}
    {#if listError}<p class="er sm note" role="alert">{listError}</p>{/if}
    {#if pulls && !pulls.length}
      <p class="mu note">{t("Открытых pull request нет.")}</p>
    {:else if !pulls && !listError}
      <p class="mu note">{t("Загружаю…")}</p>
    {/if}
    {#each groups as [name, of] (name)}
      {#if of.length}
        <h3>{name}</h3>
        {#each of as p (p.number)}
          <button class="item" aria-current={p.number === number} title="{p.title}, {p.author}, {p.day}" onclick={() => show(p.number)}>
            <span class="grow el">{p.title}</span><span class="num">{p.number}</span>
          </button>
        {/each}
      {/if}
    {/each}
  {/snippet}

  {#snippet bar()}
    <span class="mu el grow">PR {number}{brief ? `, ${brief.author}` : ""}</span>
    {#if pull?.url || brief?.url}
      <a class="ib" href={pull?.url || brief?.url} target="_blank" rel="noreferrer" aria-label={t("Открыть на сайте")} title={t("Открыть на сайте")}><Icon name="ext" size={14} /></a>
    {/if}
    <button class="btn2" disabled={starting || !at.online || (!pull && !brief)} onclick={hand}>{starting ? t("Создаю…") : t("Поручить агенту")}</button>
    <button class="btn" disabled={!pull} onclick={() => dialog?.showModal()}>{notes.length ? t("Отправить {0}", many(notes.length, "замечание", "замечания", "замечаний")) : t("Отправить ревью")}</button>
  {/snippet}

  {#if number === null}
    <p class="empty">{t("Выберите pull request слева.")}</p>
  {:else}
    {#if startError}<p class="er line" role="alert">{startError}</p>{/if}
    {#if error}
      <p class="er line" role="alert">{error} <button class="btn2" onclick={() => read(number)}>{t("Повторить")}</button></p>
    {/if}
    {#if !pull}
      {#if !error}<p class="empty">{t("Загружаю…")}</p>{/if}
    {:else}
      <div class="review" data-side={side}>
        <div class="seg switch">
          <button aria-pressed={side === "about"} onclick={() => (side = "about")}>{t("О PR")}</button>
          <button aria-pressed={side === "diff"} onclick={() => (side = "diff")}>{t("Изменения")}</button>
        </div>
        <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
        <div class="about" onclickcapture={noFiles}>
          <h1>{pull.title}</h1>
          <p class="mu sm">{STATES[pull.state]}, {pull.head} → {pull.base}{pull.review && (pull.state === "open" || pull.state === "draft") ? `, ${REVIEWS[pull.review] ?? pull.review}` : ""}</p>
          {#if pull.conflicts}<p class="er sm">{t("Есть конфликты с {0}.", pull.base)}</p>{/if}
          {#if pull.body.trim()}
            {#key pull.number}<PullBody text={pull.body} />{/key}
          {/if}
          {#if pull.checks.length}
            <h2>{t("Проверки")}</h2>
            <ul class="frame">
              {#each pull.checks as check (`${check.name} ${check.url}`)}
                <li class="check">
                  <span class="grow el">{check.name}</span>
                  <span class={["sm", check.outcome === "Failed" ? "er" : "mu"]}>{OUTCOMES[check.outcome]}</span>
                </li>
              {/each}
            </ul>
          {/if}
          <h2>{t("Замечания")}</h2>
          {#each pull.remarks as r, n (r.thread?.id ?? n)}
            <article class="frame remark" aria-label={t("Замечание от {0}", r.author)}>
              <div>
                <p class="sm"><b>{r.author}</b> <span class="mu">{r.place ? `${folderName(r.place[0])}${r.place[1] ? `, ${t("строка {0}", r.place[1])}` : ""}` : ""}{r.resolved ? ` ${t("(решено)")}` : ""}</span></p>
                <Markdown html text={r.text} />
              </div>
              {#if r.thread}
                {const thread = $derived(r.thread!)}
                <div class="answer">
                  <textarea class="box" rows="1" aria-label={t("Ответ для {0}", r.author)} placeholder={t("Ответить")} bind:value={answers[thread.id]}></textarea>
                  <button class="btn2" disabled={!!replying || !answers[thread.id]?.trim()} onclick={() => reply(thread, false)}>{t("Ответить")}</button>
                  {#if thread.resolvable && !r.resolved}
                    <button class="btn2" disabled={!!replying} onclick={() => reply(thread, true)}>{t("Отметить решённым")}</button>
                  {/if}
                  {#if replyError?.id === thread.id}<p class="er sm" role="alert">{replyError.text}</p>{/if}
                </div>
              {/if}
            </article>
          {:else}
            <p class="mu">{t("Замечаний нет.")}</p>
          {/each}
        </div>
        <div class="changes">
          {#if !file}
            <p class="empty">{t("Изменений нет.")}</p>
          {:else}
            <nav aria-label={t("Файлы pull request")}>
              {#each files as f (f.path)}
                {const count = $derived(notes.filter((n) => n.path === f.path).length)}
                <button class={["mi", { on: f.path === file.path }]} aria-current={f.path === file.path} title={f.path} onclick={() => ((path = f.path), (draft = null))}>
                  <Icon name="file" size={13} /><span class="el grow">{folderName(f.path)}</span>{#if count}<span class="mu sm">{count}</span>{/if}
                </button>
              {/each}
            </nav>
            {#key file.path}
              <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
              <div class="scroll" tabindex="0" role="region" aria-label={t("Изменения в {0}", file.path)}>
                <DiffView
                  {file}
                  split={false}
                  bind:draft
                  notes={notes.filter((n) => n.path === file.path)}
                  add={(note) => keep([...notes, { ...note, id: crypto.randomUUID() }])}
                  drop={(id) => keep(notes.filter((n) => n.id !== id))}
                />
              </div>
            {/key}
          {/if}
        </div>
      </div>
    {/if}
  {/if}
</Screen>

<dialog bind:this={dialog} aria-label={t("Отправить ревью")}>
  <form onsubmit={(e) => (e.preventDefault(), void submit())}>
    <h2>{t("Отправить ревью в PR {0}", number ?? "")}</h2>
    <fieldset>
      <legend class="mu sm">{t("Вердикт")}</legend>
      {#each VERDICTS as [value, name] (value)}
        <label><input type="radio" {value} bind:group={verdict} />{name}</label>
      {/each}
    </fieldset>
    <textarea class="field" rows="4" aria-label={t("Общий текст")} placeholder={t("Что сказать в целом")} bind:value={summary} oninput={() => number !== null && summaries.set(store(number), summary)}></textarea>
    {#if notes.length}
      <ul>
        {#each notes as note (note.id)}
          <li>
            <span class="grow"><span class="mu sm">{note.path}:{place(note)}</span> {note.text}</span>
            <button type="button" class="ib" aria-label={t("Убрать замечание к {0}", `${note.path}:${place(note)}`)} onclick={() => keep(notes.filter((n) => n.id !== note.id))}><Icon name="x" size={14} /></button>
          </li>
        {/each}
      </ul>
    {/if}
    {#if sendError}<p class="er" role="alert">{sendError}</p>{/if}
    <div class="row">
      <span class="grow"></span>
      <button type="button" class="btn2" onclick={() => dialog?.close()}>{t("Отмена")}</button>
      <button class="btn" disabled={sending || (verdict !== "approve" && !summary.trim() && !notes.length)}>{sending ? t("Отправляю…") : t("Отправить")}</button>
    </div>
  </form>
</dialog>

<style>
  .line { flex: none; padding: 6px 12px; border-bottom: 1px solid var(--ln); overflow-wrap: anywhere; }
  .review { flex: 1; min-height: 0; display: grid; grid-template: "about changes" minmax(0, 1fr) / minmax(260px, 2fr) minmax(0, 3fr); container: review / inline-size; }
  .about { grid-area: about; min-height: 0; overflow: auto; padding: 14px 16px; display: flex; flex-direction: column; gap: 10px; border-right: 1px solid var(--ln); }
  .about > * { flex: none; }
  .changes { grid-area: changes; min-width: 0; min-height: 0; display: flex; }
  nav { width: 168px; flex: none; overflow: auto; padding: 6px; border-right: 1px solid var(--ln); }
  .scroll { flex: 1; min-width: 0; min-height: 0; overflow: auto; container-type: inline-size; }
  .check { min-height: 30px; padding: 4px 10px; display: flex; align-items: center; gap: 8px; }
  .remark > div { padding: 8px 10px; }
  b { font-weight: 600; }
  .answer { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; }
  .answer textarea { flex: 1 1 140px; padding-block: 3px; }
  .answer p { flex-basis: 100%; }
  .switch { display: none; }
  form { width: min(440px, 80vw); display: grid; grid-template-columns: minmax(0, 1fr); gap: 10px; }
  h2 { font-size: 14px; font-weight: 600; }
  fieldset { padding: 0; border: 0; display: flex; flex-wrap: wrap; gap: 4px 14px; }
  label { display: flex; align-items: center; gap: 5px; }
  form textarea { height: auto; padding-block: 6px; resize: vertical; }
  ul:not(.frame) { padding: 0; list-style: none; max-height: 30vh; overflow: auto; }
  li { display: flex; align-items: center; gap: 8px; overflow-wrap: anywhere; }
  @media (width < 1100px) {
    .review { grid-template: "switch" auto "view" minmax(0, 1fr) / minmax(0, 1fr); }
    .switch { grid-area: switch; display: inline-flex; justify-self: start; margin: 6px 12px; }
    .about, .changes { grid-area: view; border: 0; }
    .review[data-side="about"] > .changes, .review[data-side="diff"] > .about { display: none; }
  }
  @media (width < 720px) {
    .changes { flex-direction: column; }
    nav { display: flex; flex: none; width: auto; border-right: 0; border-bottom: 1px solid var(--ln); }
    nav .mi { width: auto; flex: none; }
  }
  @media (pointer: coarse) {
    label { min-height: 44px; }
    .answer textarea { min-height: 44px; }
  }
</style>
