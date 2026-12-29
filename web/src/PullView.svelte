<script lang="ts">
  import { untrack } from "svelte";
  import { SvelteMap } from "svelte/reactivity";
  import { askSession, askWorker } from "./api";
  import Icon from "./Icon.svelte";
  import type { IconName } from "./icons";
  import { link } from "./link.svelte";
  import type { Panel } from "./PullData.svelte";
  import { fixText, remarksText } from "./PullText";
  import { many } from "./text.svelte";
  import { view } from "./view.svelte";
  import type { Check, Pull, PullInfo, Row } from "./wire";

  interface Props { row: Row; panel: Panel; info: PullInfo; pull: Pull }
  let { row, panel, info, pull }: Props = $props();

  const STATES = { open: "Открыт", draft: "Черновик", merged: "Слит", closed: "Закрыт" };
  const REVIEWS: Record<string, string> = { Approved: "Одобрен", "Changes requested": "Нужны правки", "Review required": "Ждёт ревью" };
  const OUTCOMES: Record<Check["outcome"], [IconName, string]> = {
    Failed: ["x", "Упала"],
    Pending: ["reload", "Идёт"],
    Passed: ["check", "Прошла"],
    Skipped: ["min", "Пропущена"],
  };
  const ORDER = Object.keys(OUTCOMES);
  const HOWS = { squash: "Одним коммитом", merge: "Коммитом слияния", rebase: "Перебазированием" };
  type How = keyof typeof HOWS;

  const checks = $derived(pull.checks.toSorted((a, b) => ORDER.indexOf(a.outcome) - ORDER.indexOf(b.outcome)));
  const passed = $derived(checks.filter((c) => c.outcome === "Passed").length);
  const run = $derived(checks.filter((c) => c.outcome !== "Skipped").length);
  const unresolved = $derived(pull.remarks.filter((r) => !r.resolved));
  const resolved = $derived(pull.remarks.filter((r) => r.resolved));
  const live = $derived(pull.state === "open" || pull.state === "draft");
  const hard = $derived(
    pull.state === "draft" ? "Черновик слить нельзя: сначала отметьте, что он готов к ревью."
    : pull.conflicts ? `Есть конфликты с ${pull.base}. Разрешите их и отправьте коммиты.`
    : "",
  );
  const soft = $derived(
    checks.some((c) => c.outcome === "Failed") ? "Есть упавшие проверки."
    : checks.some((c) => c.outcome === "Pending") ? "Проверки ещё идут."
    : "",
  );
  const busy = $derived(!!panel.busy);

  const saved = localStorage.getItem("pairbench.merge");
  let how = $state<How>(saved && saved in HOWS ? (saved as How) : "squash");
  /** The commit a person agreed to merge although the checks say no. */
  let sure = $state("");
  let logs = new SvelteMap<string, { open: boolean; text?: string; error?: string }>();

  const keyOf = (check: Check) => `${check.name} ${check.url}`;

  async function logOf(check: Check) {
    const key = keyOf(check);
    const at = row;
    logs.set(key, { open: true });
    try {
      const text = await askSession(at, "pull_log", $state.snapshot(check), panel.dir);
      logs.set(key, { open: logs.get(key)?.open ?? true, text });
      return text;
    } catch (error) {
      logs.set(key, { open: true, error: (error as Error).message });
      return "";
    }
  }

  function toggle(check: Check) {
    const log = logs.get(keyOf(check));
    if (!log || log.error) void logOf(check);
    else logs.set(keyOf(check), { ...log, open: !log.open });
  }

  function tell(session: string, text: string) {
    view.insert = { session, text };
    view.part = "agent";
  }

  let fixing = $state("");

  async function fix(check: Check) {
    const session = row.id;
    const number = pull.number;
    fixing = keyOf(check);
    const log = logs.get(fixing)?.text ?? (await logOf(check));
    fixing = "";
    tell(session, fixText(number, check.name, log, panel.dir));
  }

  function merge() {
    const at = row;
    const what = { number: pull.number, how, commit: pull.commit };
    sure = "";
    void panel.act("merge", at, () => askSession(at, "merge_pull", what, panel.dir));
  }

  function ready() {
    const at = row;
    const number = pull.number;
    void panel.act("ready", at, () => askSession(at, "change_pull", { number, what: "ready" }, panel.dir));
  }

  let watched = $state<boolean | null>(null);
  let unwatched = $state("");
  let asked = 0;

  async function watch(on: boolean | null) {
    const mine = ++asked;
    const before = watched;
    if (on !== null) watched = on;
    unwatched = "";
    try {
      const now = await askWorker(row.worker, "watch", { session: row.id, on });
      if (mine === asked) watched = now;
    } catch (error) {
      if (mine !== asked) return;
      watched = before;
      unwatched = (error as Error).message;
    }
  }

  const session = $derived(row.id);
  $effect(() => {
    void session;
    untrack(() => {
      watched = null;
      watch(null);
    });
  });

  const answers = $state<Record<string, string>>({});

  function reply(thread: NonNullable<Pull["remarks"][number]["thread"]>, text: string, resolve: boolean) {
    const at = row;
    const what = { pull: $state.snapshot(pull), thread: $state.snapshot(thread), text, resolve };
    void panel.act(`reply ${thread.id}`, at, async () => {
      await askSession(at, "reply", what, panel.dir);
      if (text) delete answers[thread.id];
    });
  }

  function push() {
    const at = row;
    void panel.act("push", at, () => askSession(at, "push", null, panel.dir));
  }
</script>

{#snippet failed(at: string)}
  {#if panel.failed?.at === at}<p class="er said" role="alert">{panel.failed.text}</p>{/if}
{/snippet}

<div class="about">
  <span class={["state", pull.state]}>{STATES[pull.state]}</span>
  <code>{pull.base} ← {pull.head}</code>
  {#if pull.review}<span class="mu">{REVIEWS[pull.review] ?? pull.review}</span>{/if}
  {#if pull.conflicts && live}<span class="er"><Icon name="x" size={12} /> Конфликты</span>{/if}
</div>

{#if info.dirty > 0 && live}<p class="wa">Не закоммичено файлов: {info.dirty}</p>{/if}

{#if pull.unpushed > 0 && live}
  <div class="do">
    <button class="btn2" disabled={busy} onclick={push}>{panel.busy === "push" ? "Отправляю…" : `Отправить ${many(pull.unpushed, "коммит", "коммита", "коммитов")}`}</button>
  </div>
  {@render failed("push")}
{/if}

{#if live && !panel.dir}
  <div>
    <label class="watch"><input type="checkbox" role="switch" checked={watched === true} disabled={watched === null} onchange={(e) => watch(e.currentTarget.checked)} />Агент следит за PR</label>
    <p class="mu sm">Сообщу агенту об упавшей проверке или конфликте</p>
    {#if unwatched}<p class="er said" role="alert">{unwatched}</p>{/if}
  </div>
{/if}

{#if checks.length}
  <section aria-label="Проверки">
    <h2>Проверки <span class="mu sm">Прошли {passed} из {run}</span></h2>
    <ul class="card">
      {#each checks as check (keyOf(check))}
        {const [icon, word] = $derived(OUTCOMES[check.outcome])}
        {const log = $derived(logs.get(keyOf(check)))}
        <li>
          <div class="check">
            <span class={["outcome", check.outcome]}><Icon name={icon} size={13} /></span>
            <span class="name">{check.name}</span>
            <span class={["sm word", check.outcome]}>{word}</span>
            {#if check.outcome === "Failed"}
              <span class="acts">
                <button class="acc" aria-label="{log?.open ? 'Скрыть' : 'Показать'} вывод: {check.name}" aria-expanded={!!log?.open} onclick={() => toggle(check)}>{log?.open ? "Скрыть вывод" : "Показать вывод"}</button>
                <button class="btn2" aria-label="Починить: {check.name}" disabled={!!fixing} onclick={() => fix(check)}>{fixing === keyOf(check) ? "Читаю…" : "Починить"}</button>
              </span>
            {/if}
          </div>
          {#if log?.open}
            {#if log.error}
              <p class="er said log" role="alert">{log.error}</p>
            {:else}
              <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
              <pre class="log" tabindex="0" aria-label="Вывод проверки {check.name}">{log.text ?? "Читаю…"}</pre>
            {/if}
          {/if}
        </li>
      {/each}
    </ul>
  </section>
{/if}

{#snippet remark(r: Pull["remarks"][number])}
  <li class="remark">
    <div class="who">
      <b>{r.author}</b>
      {#if r.place}
        {const [path, line] = $derived(r.place)}
        <button class="place" onclick={() => view.openFile(panel.dir ? `${panel.dir}/${path}` : path, line ?? undefined)}>{path}{line ? `:${line}` : ""}</button>
      {/if}
    </div>
    <p class="said">{r.text}</p>
    {#if r.thread}
      {const thread = $derived(r.thread)}
      {#if answers[thread.id] === undefined}
        <div class="do">
          <button class="acc" aria-label="Ответить: {r.author}" onclick={() => (answers[thread.id] = "")}>Ответить</button>
          {#if thread.resolvable && !r.resolved}
            <button class="acc" aria-label="Решено: {r.author}" disabled={busy} onclick={() => reply(thread, "", true)}>Решено</button>
          {/if}
        </div>
      {:else}
        <textarea class="field" rows="2" aria-label="Ответ: {r.author}" bind:value={answers[thread.id]} {@attach (box) => box.focus()}></textarea>
        <div class="do">
          <button class="btn2" disabled={busy || !answers[thread.id]?.trim()} onclick={() => reply(thread, answers[thread.id]!.trim(), false)}>{panel.busy === `reply ${thread.id}` ? "Отправляю…" : "Отправить ответ"}</button>
          <button class="acc" onclick={() => delete answers[thread.id]}>Отмена</button>
        </div>
      {/if}
      {@render failed(`reply ${thread.id}`)}
    {/if}
  </li>
{/snippet}

{#if pull.remarks.length}
  <section aria-label="Замечания">
    <h2>Замечания <span class="mu sm">{unresolved.length ? `Не решены: ${unresolved.length}` : "Все решены"}</span></h2>
    {#if unresolved.length}
      <ul class="card">
        {#each unresolved as r, n (n)}{@render remark(r)}{/each}
      </ul>
      <div class="do"><button class="btn2" onclick={() => tell(row.id, remarksText(pull, panel.dir))}>Отправить агенту все нерешённые</button></div>
    {/if}
    {#if resolved.length}
      <details>
        <summary class="mu">Решённые: {resolved.length}</summary>
        <ul class="card">
          {#each resolved as r, n (n)}{@render remark(r)}{/each}
        </ul>
      </details>
    {/if}
  </section>
{/if}

{#if live}
  <section class="merge" aria-label="Слияние">
    {#if pull.state === "draft"}
      <div class="do"><button class="btn" disabled={busy} onclick={ready}>{panel.busy === "ready" ? "Отмечаю…" : "Готов к ревью"}</button></div>
      {@render failed("ready")}
    {/if}
    <div class="do">
      <button class={pull.state === "draft" ? "btn2" : "btn"} disabled={busy || !!hard || !!soft} aria-describedby={hard || soft ? "why-not" : undefined} onclick={merge}>{panel.busy === "merge" ? "Сливаю…" : "Слить"}</button>
      <select aria-label="Способ слияния" bind:value={how} onchange={() => localStorage.setItem("pairbench.merge", how)}>
        {#each Object.entries(HOWS) as [value, name] (value)}<option {value}>{name}</option>{/each}
      </select>
    </div>
    {#if hard || soft}
      <p class="mu" id="why-not">{hard || soft}</p>
      {#if !hard}
        {#if sure === pull.commit}
          <div class="ask" role="group" aria-label="Подтверждение слияния">
            <p>{soft} Всё равно слить в {pull.base}?</p>
            <div class="do">
              <button class="btn2" disabled={busy} onclick={merge}>Да, слить</button>
              <button class="btn2" onclick={() => (sure = "")}>Отмена</button>
            </div>
          </div>
        {:else}
          <div class="do"><button class="btn2" disabled={busy} onclick={() => (sure = pull.commit)}>Слить всё равно</button></div>
        {/if}
      {/if}
    {/if}
    {@render failed("merge")}
  </section>
{:else if pull.state === "merged"}
  <section class="merge" aria-label="Слияние">
    <p role="status"><span class="outcome Passed"><Icon name="check" size={13} /></span> Слито в {pull.base}</p>
    {#if row.archived}
      <p class="mu">Сессия завершена.</p>
    {:else}
      <div class="do"><button class="btn" onclick={() => link.to(row.id, { done: true })}>Завершить сессию</button></div>
    {/if}
  </section>
{/if}

<style>
  h2 { font-size: 13px; font-weight: 600; margin-bottom: 6px; display: flex; align-items: baseline; gap: 8px; }
  h2 span { font-weight: 400; }
  .about { display: flex; flex-wrap: wrap; align-items: center; gap: 4px 10px; }
  .about code { overflow-wrap: anywhere; }
  .state { padding: 0 7px; border-radius: 4px; border: 1px solid var(--ln); font-size: 12px; font-weight: 500; }
  .state.open { border-color: transparent; background: var(--add); color: var(--addi); }
  .state.merged { border-color: transparent; background: var(--acs); color: var(--ac); }
  .state.closed { border-color: transparent; background: var(--del); color: var(--deli); }
  .card { list-style: none; padding: 0; border: 1px solid var(--ln); border-radius: 7px; }
  li + li { border-top: 1px solid var(--ln); }
  .check { min-height: 36px; padding: 4px 8px 4px 12px; display: flex; flex-wrap: wrap; align-items: center; gap: 4px 8px; }
  .name { flex: 1; min-width: 80px; overflow-wrap: anywhere; }
  .acts { display: flex; gap: 4px; margin-left: auto; }
  .outcome { display: inline-flex; vertical-align: -2px; color: var(--mu); }
  .Failed { color: var(--er); }
  .Pending { color: var(--wa); }
  .outcome.Passed { color: var(--addi); }
  .word.Passed, .word.Skipped { color: var(--mu); }
  .log { margin: 0 8px 8px; }
  pre.log { max-height: 240px; overflow: auto; padding: 8px 10px; border-radius: 5px; background: var(--bg); }
  .remark { padding: 7px 12px; }
  .who { display: flex; flex-wrap: wrap; align-items: center; gap: 2px 8px; }
  .who b { font-weight: 600; }
  .place { font-family: var(--mono); font-size: 12px; color: var(--ac); overflow-wrap: anywhere; }
  .place:hover { text-decoration: underline; }
  .said { white-space: pre-wrap; overflow-wrap: anywhere; }
  .do { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
  section .card + .do, details { margin-top: 8px; }
  summary { cursor: pointer; margin-bottom: 6px; }
  .watch { display: flex; align-items: center; gap: 7px; cursor: pointer; }
  .remark textarea { height: auto; margin-top: 6px; padding-block: 5px; resize: vertical; }
  .remark .do { margin-top: 4px; gap: 4px; }
  .merge { display: flex; flex-direction: column; gap: 8px; }
  select { height: 26px; border: 0; border-radius: 4px; background: var(--sf); color: var(--mu); cursor: pointer; }
  select:hover { background: var(--hv); }
  @media (pointer: coarse) {
    select, summary, .place, .watch { min-height: 44px; }
    summary { line-height: 44px; }
    .acts .acc { font-size: 14px; }
  }
  @media (width < 720px) {
    .merge .do > button { flex: 1 1 100%; text-align: center; }
  }
</style>
