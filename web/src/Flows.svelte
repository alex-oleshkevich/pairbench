<script lang="ts" module>
  import { SvelteMap } from "svelte/reactivity";

  type Selected =
    | { kind: "run"; worker: string; id: string }
    | { kind: "file"; worker: string; project: string; file: string }
    | { kind: "new"; worker: string; project: string };

  let kept: Selected | null = null;
  /** Edits that are not saved yet, so that looking elsewhere does not lose them. */
  const drafts = new SvelteMap<string, string>();

  const EXAMPLE = `name: Разбор новых задач
when:
  schedule: workdays 09:00
steps:
  - agent: |
      Прочитай новые задачи. Для каждой найди причину в коде и напиши, что менять.
  - ask: Начать работу над этими задачами?
  - run: npm test
`;
</script>

<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { askWorker } from "./api";
  import Icon from "./Icon.svelte";
  import { link } from "./link.svelte";
  import Screen, { type Place } from "./Screen.svelte";
  import { folderName } from "./text.svelte";
  import type { FlowFile, FlowRun, FlowStep, Query } from "./wire";

  interface Props { at: Place }
  let { at }: Props = $props();

  type Told = Query["flows"][1];
  const STATES: Record<FlowRun["state"], string> = {
    running: "Идёт", waiting: "Ждёт вас", interrupted: "Прерван", failed: "Ошибка", done: "Готово", stopped: "Остановлен",
  };
  const WHEN = new Intl.DateTimeFormat("ru", { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });

  const told = new SvelteMap<string, Told>();
  const errors = new SvelteMap<string, string>();
  const seqs = new Map<string, number>();
  // What belongs to another project is not shown under the one chosen now.
  let selected = $state.raw<Selected | null>(
    untrack(() => (kept && kept.kind !== "run" && (kept.worker !== at.worker || kept.project !== at.dir) ? null : kept)),
  );
  let busy = $state("");
  let failed = $state("");
  let name = $state("");
  let copied = $state(false);
  let dialog = $state<HTMLDialogElement>();

  const online = $derived([...link.workers.values()].filter((w) => w.online).map((w) => w.name));
  const runs = $derived(online.flatMap((worker) => (told.get(worker)?.runs ?? []).map((run) => ({ worker, run }))));
  const going = $derived(runs.filter(({ run }) => ["running", "waiting", "interrupted"].includes(run.state)));
  const files = $derived(told.get(at.worker)?.flows.filter((f) => f.project === at.dir));
  const run = $derived.by(() => {
    const s = selected;
    return s?.kind === "run" ? runs.find((r) => r.worker === s.worker && r.run.id === s.id)?.run : undefined;
  });
  const file = $derived.by(() => {
    const s = selected;
    return s?.kind === "file" ? told.get(s.worker)?.flows.find((f) => f.project === s.project && f.file === s.file) : undefined;
  });
  const draftKey = $derived(
    selected?.kind === "file" ? `${selected.worker}\n${selected.project}\n${selected.file}` : selected?.kind === "new" ? `${selected.worker}\n${selected.project}` : "",
  );
  const text = $derived(drafts.get(draftKey) ?? file?.text ?? (selected?.kind === "new" ? EXAMPLE : ""));
  const dirty = $derived(!!file && text !== file.text);
  const past = $derived(
    file && selected?.kind === "file"
      ? runs.filter((r) => r.worker === selected!.worker && r.run.project === file.project && r.run.file === file.file).sort((a, b) => b.run.started - a.run.started)
      : [],
  );
  const hook = $derived(file?.hook && selected?.kind === "file" ? `${location.origin}/hook/${encodeURIComponent(selected.worker)}/${file.hook}` : "");

  async function read(worker: string) {
    const mine = (seqs.get(worker) ?? 0) + 1;
    seqs.set(worker, mine);
    try {
      const said = await askWorker(worker, "flows", null);
      if (seqs.get(worker) !== mine) return;
      told.set(worker, said);
      errors.delete(worker);
    } catch (e) {
      if (seqs.get(worker) === mine) errors.set(worker, (e as Error).message);
    }
  }

  onMount(() => {
    let timer = 0;
    let gone = false;
    let reading = false;
    async function poll() {
      clearTimeout(timer);
      if (reading || gone) return;
      reading = true;
      if (!document.hidden) await Promise.all(online.map(read));
      reading = false;
      if (!gone) timer = window.setTimeout(poll, 3000);
    }
    const seen = () => !document.hidden && void poll();
    document.addEventListener("visibilitychange", seen);
    void poll();
    return () => {
      gone = true;
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", seen);
    };
  });

  // A worker that comes online is asked at once, not at the next tick.
  $effect(() => {
    for (const worker of online) if (!seqs.has(worker)) void read(worker);
  });

  function show(next: Selected | null) {
    selected = kept = next;
    failed = name = "";
    copied = false;
  }

  async function act(what: string, worker: string, job: () => Promise<unknown>) {
    if (busy) return;
    const on = selected;
    busy = what;
    failed = "";
    try {
      await job();
    } catch (e) {
      if (selected === on) failed = (e as Error).message;
    }
    await read(worker);
    busy = "";
  }

  function onRun(what: string, job: (worker: string, id: string) => Promise<unknown>) {
    const s = selected;
    if (s?.kind === "run") void act(what, s.worker, () => job(s.worker, s.id));
  }

  const answer = (yes: boolean) => onRun("answer", (w, id) => askWorker(w, "answer_flow", { run: id, yes }));
  const resume = (skip: boolean) => onRun("resume", (w, id) => askWorker(w, "resume_flow", { run: id, skip }));
  const stop = () => onRun("stop", (w, id) => askWorker(w, "stop_flow", id));

  function save() {
    const s = selected;
    if (!s || s.kind === "run") return;
    const key = draftKey;
    const written = text;
    const fileName = s.kind === "file" ? s.file : /\.ya?ml$/.test(name.trim()) ? name.trim() : `${name.trim()}.yaml`;
    if (s.kind === "new" && files?.some((f) => f.file === fileName)) {
      failed = `Файл ${fileName} уже есть.`;
      return;
    }
    void act("save", s.worker, async () => {
      await askWorker(s.worker, "write_flow", { project: s.project, file: fileName, text: written });
      await read(s.worker);
      drafts.delete(key);
      if (s.kind === "new" && selected === s) show({ kind: "file", worker: s.worker, project: s.project, file: fileName });
    });
  }

  function remove() {
    const s = selected;
    if (s?.kind !== "file") return;
    void act("remove", s.worker, async () => {
      await askWorker(s.worker, "write_flow", { project: s.project, file: s.file, text: null });
      drafts.delete(draftKey);
      if (selected === s) show(null);
    });
  }

  function start() {
    const s = selected;
    if (s?.kind !== "file") return;
    void act("start", s.worker, async () => {
      const id = await askWorker(s.worker, "start_flow", { project: s.project, file: s.file });
      await read(s.worker);
      if (selected === s) show({ kind: "run", worker: s.worker, id });
    });
  }

  function trust(of: FlowFile) {
    const s = selected;
    if (s?.kind === "file") void act("trust", s.worker, () => askWorker(s.worker, "trust", [of.project, true]));
  }

  async function copy() {
    try {
      await navigator.clipboard.writeText(hook);
      copied = true;
    } catch {
      failed = "Не получилось скопировать, выделите адрес вручную.";
    }
  }

  const DAYS: Record<string, string> = { daily: "Каждый день", workdays: "По будням", weekdays: "По будням" };
  const WEEK: Record<string, string> = { mon: "пн", tue: "вт", wed: "ср", thu: "чт", fri: "пт", sat: "сб", sun: "вс" };

  function schedule(written: string): string {
    const [first = "", rest = ""] = written.trim().toLowerCase().split(/\s+(.*)/);
    if (first === "every") {
      const [, count, unit] = /^(\d+)\s*([a-z]+)/.exec(rest) ?? [];
      return count ? `Каждые ${count} ${unit!.startsWith("m") ? "мин" : unit!.startsWith("h") ? "ч" : "дн."}` : written;
    }
    const days = DAYS[first] ?? `По дням: ${first.split(",").map((d) => WEEK[d.slice(0, 3)] ?? d).join(", ")}`;
    return `${days} в ${rest.includes(":") ? rest : `${rest}:00`}`;
  }

  const causes = (f: FlowFile) => {
    const when = f.flow?.when;
    if (!when) return [];
    return [
      when.schedule && `${schedule(when.schedule)}.`,
      when.webhook && "По запросу на вебхук.",
      when.pull && "Когда открывают pull request.",
      when.issue && "Когда заводят задачу.",
    ].filter(Boolean) as string[];
  };

  function cause(said: string) {
    if (!said) return "вручную";
    if (said === "webhook") return "вебхуком";
    const [, kind, number] = /^(pull|issue) (#\d+)$/.exec(said) ?? [];
    return kind ? `${kind === "pull" ? "по PR" : "по задаче"} ${number}` : "по расписанию";
  }

  const title = (step: FlowStep) => step.name ?? step.ask ?? (step.agent ?? step.run ?? "").trim().split("\n")[0]!;
  const about = (step: FlowStep) =>
    step.run !== null && step.run !== undefined ? `Команда ${step.run.trim().split("\n")[0]}` : step.agent ? `Агент${step.model ? `, ${step.model}` : ""}` : "Вопрос вам";

  function stateOf(of: FlowRun, i: number): FlowRun["state"] | "pending" {
    if (i < of.done.length) return of.state === "failed" && i === of.done.length - 1 ? "failed" : "done";
    return i === of.done.length && of.state !== "done" && of.state !== "failed" ? of.state : "pending";
  }

  function took(from: number, to: number) {
    const s = to - from;
    return s < 60 ? `${s} с` : s < 3600 ? `${Math.round(s / 60)} мин` : `${(s / 3600).toFixed(1)} ч`;
  }

  const short = (f: FlowFile) => (f.error ? "ошибка" : f.next ? WHEN.format(f.next * 1000) : "");
</script>

{#snippet wrong()}
  {#if failed}<p class="er pre" role="alert">{failed}</p>{/if}
{/snippet}

<Screen title="Воркфлоу" open={selected !== null} back={() => show(null)}>
  {#snippet tools()}
    <button class="ib" aria-label="Новый воркфлоу" title="Новый воркфлоу" disabled={!at.online} onclick={() => show({ kind: "new", worker: at.worker, project: at.dir })}><Icon name="plus" /></button>
  {/snippet}

  {#snippet list()}
    {#each errors as [worker, error] (worker)}
      {#if online.includes(worker)}<p class="er sm note" role="alert">{worker}: {error}</p>{/if}
    {/each}
    {#if going.length}
      <h3>Идут</h3>
      {#each going as { worker, run: r } (`${worker} ${r.id}`)}
        <button class="item" aria-current={selected?.kind === "run" && selected.id === r.id} title="{folderName(r.project)} на {worker}" onclick={() => show({ kind: "run", worker, id: r.id })}>
          <i class={["dot", r.state]} title={STATES[r.state]}></i><span class="grow el">{r.flow.name || r.file}</span>
          {#if r.project !== at.dir}<span class="num">{folderName(r.project)}</span>{/if}
        </button>
      {/each}
    {/if}
    <h3>Файлы</h3>
    {#if !at.online}
      <p class="mu note">Воркер {at.worker} не на связи.</p>
    {:else if !files}
      {#if !errors.has(at.worker)}<p class="mu note">Загружаю…</p>{/if}
    {:else}
      {#each files as f (f.file)}
        <button class="item" aria-current={selected?.kind === "file" && selected.file === f.file && selected.project === f.project} onclick={() => show({ kind: "file", worker: at.worker, project: f.project, file: f.file })}>
          <span class="grow el">{f.flow?.name || f.file}</span><span class={["num", { er: f.error }]}>{short(f)}</span>
        </button>
      {:else}
        <p class="mu note">В проекте нет воркфлоу. Они лежат в .pairbench/workflows.</p>
      {/each}
    {/if}
  {/snippet}

  {#snippet bar()}
    {#if run}
      <span class="mu el grow">Запущен {cause(run.cause)}, {WHEN.format(run.started * 1000)}</span>
      {#if run.state === "running" || run.state === "waiting" || run.state === "interrupted"}<button class="btn2" disabled={!!busy} onclick={stop}>Остановить</button>{/if}
    {:else if file}
      <span class="mu el grow">.pairbench/workflows/{file.file}</span>
      <button class="btn2" disabled={!!busy} onclick={() => dialog?.showModal()}>Удалить</button>
      {#if dirty}<button class="btn2" onclick={() => drafts.delete(draftKey)}>Отменить правки</button>{/if}
      <button class={dirty ? "btn" : "btn2"} disabled={!!busy || !dirty} onclick={save}>Сохранить</button>
      <button class={dirty ? "btn2" : "btn"} disabled={!!busy || dirty || !file.trusted || !!file.error} title={dirty ? "Сначала сохраните" : ""} onclick={start}><Icon name="play" size={12} /> Запустить</button>
    {:else if selected?.kind === "new"}
      <span class="mu el grow">Новый воркфлоу в {folderName(selected.project)}</span>
      <button class="btn" disabled={!!busy || !name.trim()} onclick={save}>Создать</button>
    {/if}
  {/snippet}

  {#if selected === null}
    <p class="empty">Выберите запуск или файл слева. Воркфлоу это цепочка шагов: агент, команда или вопрос вам.</p>
  {:else if selected.kind === "new"}
    <div class="body editing">
      <input class="field" aria-label="Имя файла" placeholder="Имя файла, например triage.yaml" bind:value={name} />
      {@render wrong()}
      <textarea aria-label="YAML воркфлоу" spellcheck="false" bind:value={() => text, (v) => drafts.set(draftKey, v)}></textarea>
    </div>
  {:else if run}
    {const step = $derived(run.flow.steps[run.done.length])}
    <div class="body">
      <div class="column">
        <h1>{run.flow.name || run.file}</h1>
        <p class={["sm", run.state === "failed" ? "er" : "mu"]}>{STATES[run.state]}, {folderName(run.project)} на {selected.worker}</p>
        {@render wrong()}
        {#if run.state === "waiting"}
          <div class="ask">
            <h2 class="pre">{step?.ask}</h2>
            <div class="row">
              <button class="btn" disabled={!!busy} onclick={() => answer(true)}>Да, продолжить</button>
              <button class="btn2" disabled={!!busy} onclick={() => answer(false)}>Остановить</button>
            </div>
          </div>
        {:else if run.state === "interrupted" || run.state === "failed"}
          <div class="ask">
            <p>{run.state === "interrupted" ? "Запуск прервался, и шаг мог выполниться наполовину. Проверьте, что он успел сделать." : "Шаг закончился ошибкой, она в его выводе."}</p>
            <div class="row">
              <button class="btn" disabled={!!busy} onclick={() => resume(false)}>Повторить шаг</button>
              <button class="btn2" disabled={!!busy} onclick={() => resume(true)}>Дальше</button>
              {#if run.state === "interrupted"}<button class="btn2" disabled={!!busy} onclick={stop}>Остановить</button>{/if}
            </div>
          </div>
        {/if}
        <ol class="frame">
          {#each run.flow.steps as s, i (i)}
            {const state = $derived(stateOf(run, i))}
            {const done = $derived(run.done[i])}
            {const session = $derived(done?.session ?? (i === run.done.length ? run.session : null))}
            <li class={state}>
              <div class="step">
                <span class="mark">{#if state === "done"}<Icon name="check" size={13} />{:else if state === "failed"}<Icon name="x" size={13} />{:else if state !== "pending"}<i class={["dot", state]}></i>{/if}</span>
                <div class="grow"><p class="el">{title(s)}</p><p class="mu sm el">{about(s)}</p></div>
                <span class="sm mu status">{state === "pending" ? "" : STATES[state]}{done ? `, ${took(done.from, done.to)}` : ""}</span>
                {#if session && link.rows.has(session)}
                  <button class="acc" aria-label="Сессия шага {i + 1}" onclick={() => link.go(session)}>Сессия</button>
                {/if}
              </div>
              {#if done?.output}
                <details open={state === "failed"}>
                  <summary class="mu sm">Вывод</summary>
                  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
                  <pre tabindex="0">{done.output}</pre>
                </details>
              {/if}
            </li>
          {/each}
        </ol>
      </div>
    </div>
  {:else if file}
    <div class="file">
      <div class="body editing">
        {#if !file.trusted}
          <div class="ask">
            <p>Вы не доверяете этому проекту. Воркфлоу выполняет команды из файлов репозитория, поэтому без доверия он не запускается.</p>
            <div><button class="btn" disabled={!!busy} onclick={() => trust(file)}>Доверять проекту</button></div>
          </div>
        {/if}
        {#if file.error}<p class="er pre" role="alert">{file.error}</p>{/if}
        {@render wrong()}
        <textarea aria-label="YAML воркфлоу" spellcheck="false" bind:value={() => text, (v) => drafts.set(draftKey, v)}></textarea>
      </div>
      <div class="about">
        <h2>Когда запускать</h2>
        {#each causes(file) as line (line)}<p class="mu">{line}</p>{:else}<p class="mu">Только вручную.</p>{/each}
        {#if file.next}<p class="mu">Следующий раз {WHEN.format(file.next * 1000)}.</p>{/if}
        {#if hook}
          <p class="hook"><code>{hook}</code><button class="btn2" onclick={copy}>{copied ? "Скопировано" : "Копировать"}</button></p>
        {/if}
        <h2>Прошлые запуски</h2>
        {#if past.length}
          <div class="frame">
            {#each past as { worker, run: r } (r.id)}
              <button class="past" onclick={() => show({ kind: "run", worker, id: r.id })}>
                <span>{WHEN.format(r.started * 1000)}</span><span class={["sm", r.state === "failed" ? "er" : "mu"]}>{STATES[r.state]}, {cause(r.cause)}</span>
              </button>
            {/each}
          </div>
        {:else}
          <p class="mu">Ещё не запускался.</p>
        {/if}
      </div>
    </div>
  {:else}
    <p class="empty">{told.has(selected.worker) ? "Этого больше нет." : "Загружаю…"}</p>
  {/if}
</Screen>

<dialog bind:this={dialog} aria-label="Удалить воркфлоу">
  <form method="dialog" onsubmit={(e) => (e.submitter as HTMLButtonElement | null)?.value === "yes" && remove()}>
    <p>Удалить файл {file?.file}?</p>
    <div class="row">
      <span class="grow"></span>
      <button class="btn2">Отмена</button>
      <button class="btn" value="yes">Удалить</button>
    </div>
  </form>
</dialog>

<style>
  .dot { flex: none; width: 8px; height: 8px; border-radius: 50%; }
  .dot.running { border: 2px solid var(--ac); border-right-color: transparent; animation: turn 1.2s linear infinite; }
  .dot.waiting, .dot.interrupted { background: var(--wa); }
  .dot.stopped { background: var(--mu); }
  @keyframes turn { to { transform: rotate(1turn); } }
  @media (prefers-reduced-motion: reduce) { .dot.running { animation: none; } }
  ol { margin: 0; }
  li.pending { color: var(--mu); }
  .step { min-height: 44px; padding: 5px 12px; display: flex; align-items: center; gap: 10px; }
  .mark { width: 14px; flex: none; display: flex; justify-content: center; }
  .status { white-space: nowrap; }
  li.waiting .status, li.interrupted .status { color: var(--wa); }
  li.failed .status, li.failed .mark { color: var(--er); }
  details { padding: 0 12px 6px 36px; }
  summary { cursor: pointer; }
  pre { max-height: 40vh; overflow: auto; margin-top: 4px; padding: 8px 10px; border-radius: 5px; background: var(--bg); white-space: pre-wrap; overflow-wrap: anywhere; color: var(--ink); }
  .file { flex: 1; min-height: 0; display: grid; grid-template-columns: minmax(0, 1fr) 320px; grid-template-rows: minmax(0, 1fr); }
  .editing { display: flex; flex-direction: column; gap: 8px; padding: 12px 16px; }
  .editing > :not(textarea) { flex: none; }
  .editing textarea { flex: 1; min-height: 240px; width: 100%; padding: 0; border: 0; outline: 0; background: none; resize: none; font: 12px/1.75 var(--mono); tab-size: 2; white-space: pre; }
  .editing textarea:focus-visible { outline: 2px solid var(--ac); outline-offset: 4px; }
  .about { min-height: 0; overflow: auto; padding: 14px 16px; display: flex; flex-direction: column; gap: 6px; border-left: 1px solid var(--ln); }
  .about > * { flex: none; }
  .about h2:not(:first-child) { margin-top: 8px; }
  .hook { display: grid; gap: 6px; justify-items: start; }
  .hook code { overflow-wrap: anywhere; user-select: all; }
  .past { width: 100%; padding: 6px 12px; display: grid; }
  .past:hover { background: var(--hv); }
  dialog form { display: grid; gap: 14px; min-width: min(320px, 80vw); }
  @media (width < 1000px) {
    .file { display: flex; flex-direction: column; overflow: auto; }
    .file > * { flex: none; overflow: visible; }
    .about { border-left: 0; border-top: 1px solid var(--ln); }
    .editing textarea { min-height: 320px; }
  }
  @media (pointer: coarse) {
    summary { min-height: 44px; align-content: center; }
    .past { min-height: 48px; }
  }
</style>
