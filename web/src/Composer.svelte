<script lang="ts" module>
  import { SvelteMap } from "svelte/reactivity";
  import { askSession, askWorker } from "./api";
  import { clock, many } from "./text.svelte";
  import { view } from "./view.svelte";
  import { plain, language, said, t } from "./words";
  import type { Mode, Row } from "./wire";

  export const MODES: Record<Mode, [string, string]> = {
    ask: [t("Только отвечает"), t("Файлы не меняет, команды не запускает")],
    plan: [t("Планирует"), t("Только читает и предлагает план")],
    code: [t("Правит сам"), t("Файлы меняет сам, о командах спрашивает")],
    smart: [t("Работает сам"), t("Спрашивает только о рискованном")],
    bypass: [t("Полный доступ"), t("Без вопросов")],
  };

  const LONG = 200_000;
  const FORGOTTEN = 70 * 60;
  export const COMPACT = { submit: { prompt: { text: "/compact" }, when: "next" as const, terminal: null } };

  type Editing = { at: number; text: string; images?: string[]; context?: string; goal?: string; was: { text: string; files: Attached[] } };

  export const planned = new SvelteMap<string, { what?: [number, string] | null; problem?: string }>();
  const asked = new Map<string, number>();

  export async function later(row: Row, what: [number, string] | null): Promise<boolean> {
    const mine = (asked.get(row.id) ?? 0) + 1;
    asked.set(row.id, mine);
    try {
      const now = await askWorker(row.worker, "later", { session: row.id, what });
      if (asked.get(row.id) === mine) planned.set(row.id, { what: now });
      return true;
    } catch (e) {
      if (asked.get(row.id) === mine) planned.set(row.id, { ...planned.get(row.id), problem: (e as Error).message });
      return false;
    }
  }

  export function waiting(session: string): [number, string] | null {
    const what = planned.get(session)?.what;
    return what && what[0] * 1000 > clock.now ? what : null;
  }

  export async function unplan(row: Row) {
    const was = waiting(row.id)?.[1];
    if ((await later(row, [0, ""])) && was && was !== "Continue.") view.insert = { session: row.id, text: was };
  }

  export function when(second: number, day = false): string {
    const date = new Date(second * 1000);
    const near = !day && date.toDateString() === new Date(clock.now).toDateString();
    const far = second * 1000 - clock.now > 6 * 86_400_000;
    return date.toLocaleString(language, { ...(!near && (far ? { day: "numeric", month: "short" } : { weekday: "short" })), hour: "2-digit", minute: "2-digit" });
  }
</script>

<script lang="ts">
  import { onDestroy, untrack } from "svelte";
  import { attachedTo, carried, keepAttached, type Attached } from "./attach";
  import type { Copy } from "./copy.svelte";
  import { canDictate, Dictation } from "./dictate.svelte";
  import { change as changeKey, held, look, release, store, swap } from "./held.svelte";
  import Icon from "./Icon.svelte";
  import KeyChips from "./KeyChips.svelte";
  import { mentioned, names as namesKey } from "./keys";
  import { link } from "./link.svelte";
  import { mentions } from "./mention";
  import { asksSecret } from "./rules";
  import Menu from "./Menu.svelte";
  import { askModels, EFFORTS, FAST, modelName, modelsOf, offered } from "./models.svelte";
  import { bytes } from "./text.svelte";
  import type { Prompt, Tuning, Worker } from "./wire";

  interface Props { copy: Copy; row: Row; worker: Worker | undefined }
  let { copy, row, worker }: Props = $props();

  const PART = 192 * 1024;

  interface Hint { kind: "file" | "session" | "command" | "terminal" | "pr"; label: string; about: string; insert: string }

  const uid = $props.id();
  // svelte-ignore state_referenced_locally
  const draft = `pairbench.draft.${row.id}`;
  let text = $state(localStorage.getItem(draft) ?? "");
  let box: HTMLTextAreaElement;
  let picker: HTMLInputElement;
  // svelte-ignore state_referenced_locally
  let files = $state<Attached[]>(attachedTo(row.id));
  $effect(() => keepAttached(row.id, files));
  let names = $state.raw<string[] | null>(null);
  let typed = $state("");
  let chosen = $state(0);
  let terminal = $state(false);
  let sending = $state(false);
  // svelte-ignore state_referenced_locally
  const changing = `pairbench.editing.${row.id}`;
  let editing = $state.raw<Editing | null>(JSON.parse(localStorage.getItem(changing) ?? "null"));

  function change(next: Editing | null) {
    editing = next;
    if (next) localStorage.setItem(changing, JSON.stringify(next));
    else localStorage.removeItem(changing);
  }

  const meta = $derived(copy.head?.meta);
  const agents = $derived(worker?.agents ?? []);
  const next = $derived(meta?.switch?.agent ?? row.agent);
  const offer = $derived(meta?.switch ? offered(row.worker, next) : undefined);
  const models = $derived(!copy.head ? [] : meta?.switch ? (offer?.list ?? []) : modelsOf(copy.head, row.worker, row.agent));
  const model = $derived(models.find((m) => m.id === ((meta?.switch ? meta.switch.model : (copy.head?.current_model ?? meta?.model)) ?? "default")));
  const effort = $derived((meta?.switch ? meta.switch.effort : meta?.tuning.effort) ?? null);
  const options = $derived(meta?.switch ? [] : (copy.head?.agent_options ?? []));
  const switching = $derived(meta?.switch && worker?.online ? `${row.worker}\n${meta.switch.agent}` : "");
  $effect(() => {
    const [of, agent] = switching.split("\n");
    if (of && agent) untrack(() => askModels(of, agent));
  });
  const ownModes = $derived(copy.head?.agent_modes);
  const loading = $derived(files.some((f) => !f.path && !f.error));
  const plan = $derived(waiting(row.id));

  type Rewriting = { item: string; files: boolean; was: { text: string; files: Attached[] } };
  // svelte-ignore state_referenced_locally
  const rewritten = `pairbench.rewrite.${row.id}`;
  let rewriting = $state.raw<Rewriting | null>(JSON.parse(localStorage.getItem(rewritten) ?? "null"));

  function remember(next: Rewriting | null) {
    rewriting = next;
    if (next) localStorage.setItem(rewritten, JSON.stringify(next));
    else localStorage.removeItem(rewritten);
  }

  const deferrable = $derived(!!text.trim() && !files.length && !rewriting);

  $effect(() => {
    const wanted = view.rewrite;
    if (wanted?.session !== row.id) return;
    untrack(() => {
      view.rewrite = null;
      if (editing) {
        link.to(row.id, { edit: null });
        change(null);
      }
      remember({ item: wanted.item, files: wanted.files, was: rewriting?.was ?? { text, files: $state.snapshot(files) } });
      text = wanted.text;
      files.splice(0, files.length, ...wanted.attached);
      keep();
      box.focus();
    });
  });

  function give(was: { text: string; files: Attached[] }) {
    text = was.text;
    files.splice(0, files.length, ...was.files);
    keep();
  }

  function leaveQueued() {
    link.to(row.id, { edit: null });
    give(editing!.was);
    change(null);
    box.focus();
  }

  function keepAsItWas() {
    give(rewriting!.was);
    remember(null);
    box.focus();
  }

  const unlisted = $derived(copy.head && !copy.head.models.length && worker?.online ? `${row.worker}\n${row.agent}` : "");
  $effect(() => {
    const [of, agent] = unlisted.split("\n");
    if (of && agent) untrack(() => askModels(of, agent));
  });

  const id = $derived(row.id);
  const reached = $derived(link.state === "open" && worker?.online);
  $effect(() => {
    void [id, reached];
    untrack(() => later(row, null));
  });

  const dictation = new Dictation();
  let warned = $state(false);
  onDestroy(() => {
    if (dictation.on) heard(true);
  });

  function dictate() {
    warned = !localStorage.getItem("pairbench.dictated");
    localStorage.setItem("pairbench.dictated", "true");
    dictation.start();
  }

  function heard(take: boolean) {
    const words = dictation.stop();
    if (take && words) {
      text = text.trim() ? `${text.trimEnd()} ${words}` : words;
      keep();
    }
    queueMicrotask(() => box.focus());
  }

  function escaped(event: KeyboardEvent) {
    if (!dictation.on || event.key !== "Escape") return;
    event.preventDefault();
    event.stopPropagation();
    heard(false);
  }

  function times(): [string, number][] {
    const now = new Date();
    const at = (days: number, hour: number) => new Date(now.getFullYear(), now.getMonth(), now.getDate() + days, hour).getTime() / 1000;
    const all: [string, number][] = [[t("Через час"), Math.floor(now.getTime() / 1000) + 3600], [t("Сегодня вечером"), at(0, 19)], [t("Завтра в 9"), at(1, 9)]];
    return all.filter(([, second]) => second * 1000 > now.getTime());
  }

  async function defer(second: number) {
    if (!deferrable || sending || !(second * 1000 > Date.now())) return;
    const sent = text;
    const of = row;
    sending = true;
    try {
      if (!(await stored())) return;
      const { context } = await prompt();
      const done = await later(of, [second, context ? `${sent.trim()}\n\n${context}` : sent.trim()]);
      if (done && text === sent) {
        text = "";
        keep();
      }
    } finally {
      sending = false;
    }
  }

  let past = $state(false);

  function chosenTime(event: SubmitEvent, close: () => void) {
    event.preventDefault();
    const second = new Date(String(new FormData(event.currentTarget as HTMLFormElement).get("time"))).getTime() / 1000;
    past = !(second * 1000 > Date.now());
    if (past) return;
    defer(second);
    close();
  }

  $effect(() => {
    const wanted = view.insert;
    if (wanted?.session !== row.id) return;
    if (wanted.text) text = text.trim() ? `${text.trimEnd()}\n\n${wanted.text}` : wanted.text;
    if (wanted.fresh) untrack(() => add(wanted.fresh!));
    for (const file of wanted.files ?? []) if (!files.some((f) => f.path === file.path)) files.push(file);
    view.insert = null;
    keep();
    box.focus();
  });

  const hints = $derived.by((): Hint[] => {
    const word = typed.slice(1).toLowerCase();
    if (typed.startsWith("/")) {
      const own = [
        { id: "goal", description: t("Работать, пока условие не выполнено") },
        ...(copy.head?.agent_commands ?? []).filter((c) => c.id !== "goal"),
      ];
      const firsts = ["clear", "compact", "goal"];
      const ours: Record<string, string> = { clear: t("Начать разговор заново"), compact: t("Сжать разговор: останется пересказ") };
      return own
        .sort((a, b) => firsts.indexOf(b.id) - firsts.indexOf(a.id))
        .filter((c) => c.id.toLowerCase().includes(word))
        .map((c) => ({ kind: "command", label: `/${c.id}`, about: ours[c.id] ?? c.description, insert: `/${c.id} ` }) as const)
        .slice(0, 12);
    }
    if (!typed.startsWith("@")) return [];
    const found = (names ?? []).filter((name) => name.toLowerCase().includes(word));
    found.sort((a, b) => rank(a, word) - rank(b, word) || a.length - b.length);
    const sessions = [...link.rows.values()].filter((r) => r.id !== row.id && r.worker === row.worker && r.title.toLowerCase().includes(word));
    const places: Hint[] = [];
    const fits = (...names: string[]) => names.some((name) => name.toLowerCase().startsWith(word));
    if (terminal && fits("terminal", t("Терминал"))) places.push({ kind: "terminal", label: t("Терминал"), about: t("Что сейчас на экране"), insert: "@terminal " });
    if (row.pull && fits("pr", "pull request")) places.push({ kind: "pr", label: "Pull request", about: `#${row.pull.number}`, insert: "@pr " });
    return [
      ...places,
      ...found.slice(0, 9).map((name) => ({ kind: "file", label: name.split("/").pop()!, about: name, insert: `@${name} ` }) as const),
      ...sessions.slice(0, 4).map((r) => ({ kind: "session", label: r.title, about: t("Сессия"), insert: `@session:${r.id} ` }) as const),
    ];
  });

  function rank(name: string, word: string) {
    return name.split("/").pop()!.toLowerCase().startsWith(word) ? 0 : 1;
  }

  function name(id: string) {
    return agents.find((a) => a.id === id)?.name ?? id;
  }

  function keep() {
    if (text) localStorage.setItem(draft, text);
    else localStorage.removeItem(draft);
  }

  function changed() {
    keep();
    if (!text && editing) {
      link.to(row.id, { edit: null });
      change(null);
    }
    const at = typed.startsWith("@");
    const before = text.slice(0, box.selectionStart);
    // The pattern tries every place, which is slow on a long text.
    typed = /(?:^|\s)([@/][^\s]*)$/.exec(before.slice(-500))?.[1] ?? "";
    if (typed.startsWith("/") && before.trimStart() !== typed) typed = "";
    chosen = 0;
    if (typed.startsWith("@") && !at) askWorker(row.worker, "terminals", row.id).then((all) => (terminal = all.length > 0), () => (terminal = false));
    if (typed.startsWith("@") && !names) {
      names = [];
      askSession(row, "files", null).then((all) => (names = all), () => (names = null));
    }
  }

  function take(hint: Hint) {
    const end = box.selectionStart;
    const start = end - typed.length;
    text = text.slice(0, start) + hint.insert + text.slice(end);
    typed = "";
    keep();
    queueMicrotask(() => {
      box.focus();
      box.selectionStart = box.selectionEnd = start + hint.insert.length;
    });
  }

  async function add(list: Iterable<globalThis.File>) {
    const of = row;
    for (const file of list) {
      const shown = $state<Attached>({ name: file.name, path: "", image: file.type.startsWith("image/"), done: 0, size: file.size });
      files.push(shown);
      const unique = `${Date.now().toString(36)}-${file.name}`;
      try {
        let path = "";
        for (let from = 0; from === 0 || from < file.size; from += PART) {
          const part = new Uint8Array(await file.slice(from, from + PART).arrayBuffer());
          let raw = "";
          for (const byte of part) raw += String.fromCharCode(byte);
          path = await askSession(of, "keep", { name: unique, from, data: btoa(raw) });
          shown.done = Math.min(file.size, from + PART);
        }
        shown.path = path;
        // The box may be gone by now.
        keepAttached(of.id, attachedTo(of.id));
      } catch (e) {
        shown.error = (e as Error).message;
      }
    }
  }

  let raw = false;

  async function stored() {
    try {
      return await store(row.id, text, row.project);
    } catch (e) {
      link.problem = (e as Error).message;
      return false;
    }
  }

  function pasted(event: ClipboardEvent) {
    const given = [...(event.clipboardData?.files ?? [])];
    if (!given.length) {
      const whole = event.clipboardData?.getData("text/plain") ?? "";
      const asIs = raw;
      raw = false;
      const next = asIs ? whole : swap(row.id, whole, text);
      if (next === whole) return;
      event.preventDefault();
      const only = held.get(row.id)?.find((key) => mentioned(key.name) === next.trim() && !namesKey(text, key.name));
      const asked = (copy.head?.requests ?? []).filter((r) => asksSecret(r)?.fresh);
      if (only && asked.length === 1 && (!only.site || only.site === asksSecret(asked[0]!)!.site)) {
        changeKey(row.id, only.name, null);
        view.key = { session: row.id, request: asked[0]!.id, value: only.value };
        return;
      }
      // Unlike a new value, this can be undone.
      document.execCommand("insertText", false, next);
      look(row.id, text, row.project).catch(() => {});
      return;
    }
    event.preventDefault();
    add(given);
  }

  function dropped(event: DragEvent) {
    event.preventDefault();
    add([...(event.dataTransfer?.files ?? [])]);
  }

  let whole = $state(false);
  const cold = $derived.by(() => {
    const cools = worker?.compact === "return" && worker.agents.some((a) => a.id === row.agent && a.cools);
    const rests = meta && !meta.in_turn && !meta.queue.length && !meta.switch && clock.now / 1000 - meta.updated > FORGOTTEN;
    return cools && rests && meta.usage.context >= LONG ? meta.usage.context : 0;
  });

  async function prompt(): Promise<Prompt> {
    const ready = files.filter((f) => f.path);
    const others = ready.filter((f) => !f.image).map((f) => t("Приложен файл {0}: {1}", f.name, f.path));
    const sessions = [...text.matchAll(/@session:([\w-]+)/g)].map((m) => m[1]!);
    const [at, of] = [row.worker, row.id];
    const missed = (what: string) => (e: Error) => {
      link.problem = t("{0} не приложено: {1}", what, said(e.message));
      return null;
    };
    const about = await Promise.all([
      ...sessions.map((id) => askWorker(at, "history", id).catch(missed(`@session:${link.rows.get(id)?.title ?? id}`))),
      ...mentions(text).map(([name, what]) => askWorker(at, "mention", { session: of, what }).catch(missed(name))),
    ]);
    const context = [...others, ...about.filter((line) => line !== null)].join("\n\n");
    const goal = /^\/goal\s+([\s\S]+)/.exec(text.trim())?.[1];
    return {
      text: (goal ?? text).trim(),
      ...(ready.some((f) => f.image) && { images: ready.filter((f) => f.image).map((f) => f.path) }),
      ...(context && { context }),
      ...(goal && { goal }),
    };
  }

  async function send(when: "now" | "next" = "next") {
    if ((!text.trim() && !files.length) || loading || sending) return;
    const of = row.id;
    sending = true;
    if (!(await stored())) return void (sending = false);
    const what = await prompt();
    const rewind = rewriting && copy.entries.some((e) => e.item.id === rewriting!.item) ? rewriting : null;
    if (rewind) {
      try {
        await link.rewind(of, rewind.item, rewind.files);
      } catch {
        sending = false;
        return;
      }
    }
    sending = false;
    let place: { place: number } | undefined;
    const was = editing?.was ?? rewriting?.was;
    if (editing) {
      const { at, text: was, images, context, goal } = editing;
      // A message taken out of the queue keeps what it had besides its text.
      what.context ??= context;
      if (goal && goal === was) what.goal ??= what.text;
      if (when === "now") link.to(of, { unqueue: { at, text: was } });
      else {
        // Again, as another window or a restarted worker may have let it go.
        link.to(of, { edit: { at, text: was } });
        place = { place: at };
      }
      change(null);
    }
    if (cold && !whole && !rewriting && !what.text.startsWith("/")) link.to(of, COMPACT);
    if (rewriting) remember(null);
    link.to(of, { submit: { prompt: what, when: place ?? when, terminal: null } });
    typed = "";
    release(of, was?.text);
    give(was ?? { text: "", files: [] });
  }

  function pressed(event: KeyboardEvent) {
    raw = (event.ctrlKey || event.metaKey) && event.shiftKey && event.code === "KeyV";
    if (hints.length) {
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        chosen = (chosen + (event.key === "ArrowDown" ? 1 : hints.length - 1)) % hints.length;
        return event.preventDefault();
      }
      if (event.key === "Escape") {
        typed = "";
        return event.preventDefault();
      }
      if (event.key === "Tab" || (event.key === "Enter" && !event.shiftKey)) {
        take(hints[chosen]!);
        return event.preventDefault();
      }
    }
    if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
    event.preventDefault();
    send(event.ctrlKey || event.metaKey ? "now" : "next");
  }

  function choose(agent: string, model: string | null = null, effort: string | null = null) {
    link.switchTo(row.id, { agent, model, effort });
  }

  function tune(id: string | null, tuning: Tuning) {
    link.to(row.id, { models: { model: id, team: { kind: "single" }, tuning } });
  }

  function edit(at: number, queued: Prompt) {
    change({ at, ...queued, was: editing?.was ?? { text, files: $state.snapshot(files) } });
    text = queued.text;
    files.splice(0, files.length, ...carried(queued.images));
    keep();
    link.to(row.id, { edit: { at, text: queued.text } });
    box.focus();
  }
</script>

<!-- A second window shows the same draft, so that it is not sent from both. -->
<svelte:window onkeydowncapture={escaped} onstorage={(e) => e.key === draft && !sending && (text = e.newValue ?? "")} />

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="composer" data-commands={t("Поле ввода")} ondragover={(e) => e.preventDefault()} ondrop={dropped}>
  {#if hints.length}
    <div class="hints" role="listbox" id="{uid}-hints" aria-label={t("Подсказки")}>
      {#each hints as hint, n (hint.insert)}
        <button class={["mi", { on: n === chosen }]} role="option" id="{uid}-hint-{n}" aria-selected={n === chosen} onpointerdown={(e) => e.preventDefault()} onclick={() => take(hint)}>
          <Icon name={({ file: "file", session: "chat", command: "play", terminal: "max", pr: "pr" } as const)[hint.kind]} size={14} />
          <span>{hint.label}</span><span class="mu sm el grow">{hint.about}</span>
        </button>
      {/each}
    </div>
  {/if}
  {#each meta?.queue ?? [] as queued, at (at)}
    {const { text } = $derived(queued)}
    <div class="row queued">
      <span class="grow el">{text}</span>
      <button class="btn2" disabled={copy.head?.meta.limit_hit} onclick={() => link.to(row.id, { send_now: { at, text } })}>{t("Отправить сейчас")}</button>
      <button class="ib" aria-label={t("Изменить")} title={t("Изменить")} onclick={() => edit(at, queued)}><Icon name="edit" size={14} /></button>
      <button class="ib" aria-label={t("Убрать из очереди")} title={t("Убрать")} onclick={() => link.to(row.id, { unqueue: { at, text } })}><Icon name="x" size={14} /></button>
    </div>
  {/each}
  {#if meta?.limit_hit && meta.queue.length}<p class="wa sm" role="status">{t("Сначала поднимите предел расходов")}</p>{/if}
  {#if meta?.queue_paused && !meta.held && meta.queue.length}
    <div class="row">
      <span class="wa sm grow" role="status">{t("Очередь остановлена. {0}", many(meta.queue.length, "сообщение ждёт", "сообщения ждут", "сообщений ждут"))}</span>
      <button class="btn2" onclick={() => link.to(row.id, "resume_queue")}>{t("Продолжить")}</button>
    </div>
  {/if}
  {#if meta?.goal}
    <p class="row note sm">
      <span class="grow el" title={meta.goal}>{t("Цель: {0}", meta.goal)}</span>
      <button onclick={() => link.to(row.id, "drop_goal")}>{t("Снять")}</button>
    </p>
  {/if}
  {#if meta?.switch}
    <p class="row note sm">
      {t("Следующее сообщение получит {0}", name(meta.switch.agent))}
      <button onclick={() => choose(row.agent)}>{t("Отменить")}</button>
    </p>
  {/if}
  {#if plan}
    <p class="row note sm">
      <span class="grow el" title={plan[1]}>{t("Отправится {0}: {1}", when(plan[0]), plan[1])}</span>
      <button onclick={() => unplan(row)}>{t("Отменить")}</button>
    </p>
  {/if}
  {#if editing}
    <p class="row note sm" role="status">
      <span class="grow">{t("Вы меняете сообщение из очереди.")}</span>
      <button disabled={sending} onclick={leaveQueued}>{t("Отменить")}</button>
    </p>
  {/if}
  {#if rewriting}
    <p class="row note sm" role="status">
      <span class="grow">{rewriting.files ? t("Вы меняете сообщение. После отправки всё, что ниже, исчезнет, файлы вернутся к тому времени.") : t("Вы меняете сообщение. После отправки всё, что ниже, исчезнет.")}</span>
      <button disabled={sending} onclick={keepAsItWas}>{t("Отменить")}</button>
    </p>
  {/if}
  {#if planned.get(row.id)?.problem}<p class="er sm" role="alert">{planned.get(row.id)!.problem}</p>{/if}
  {#if files.length}
    <div class="files">
      {#each files as file, n (n)}
        <span class={["file sm", { er: file.error }]} title={plain(file.error ?? file.path)}>
          <span class="el">{plain(file.name)}</span>
          <span class="mu size">{file.error ? t("не загружен") : file.path ? (file.size ? bytes(file.size) : "") : `${Math.round((file.done / file.size) * 100)} %`}</span>
          <button aria-label={t("Убрать {0}", plain(file.name))} onclick={() => files.splice(n, 1)}><Icon name="x" size={12} /></button>
        </span>
      {/each}
    </div>
  {/if}
  <div class="still" inert={sending}><KeyChips owner={row.id} {text} project={row.project} write={(next) => { text = next; keep(); box.focus(); }} /></div>
  {#if dictation.on}
    <p class="said" aria-live="polite">{text} <span class="mu">{dictation.text}</span></p>
    <div class="row">
      {#if dictation.problem}
        <span class="er sm grow" role="alert">{dictation.problem}</span>
      {:else}
        <i class="rec"></i><span class="grow">{t("Слушаю, {0}", `${Math.floor(dictation.seconds / 60)}:${String(dictation.seconds % 60).padStart(2, "0")}`)}</span>
      {/if}
      <button class="btn2" onclick={() => heard(false)}>{t("Отмена")}</button>
      <button class="btn" onclick={() => heard(true)} {@attach (button) => button.focus()}>{t("Готово")}</button>
    </div>
    {#if warned}<p class="mu sm">{t("Речь распознаёт браузер, запись может уйти его разработчику.")}</p>{/if}
  {/if}
  {#if cold && (text.trim() || files.length)}
    <label class="row sm cold">
      <input type="checkbox" checked={!whole} onchange={(e) => (whole = !e.currentTarget.checked)} />
      <span>{t("Сначала сжать разговор ({0} тыс. токенов)", Math.round(cold / 1000).toLocaleString(language))}<br /><span class="mu">{t("Дешевле, но подробности агент забудет")}</span></span>
    </label>
  {/if}
  <textarea
    class={{ off: dictation.on }}
    bind:this={box}
    {@attach (b) => { if (document.activeElement === document.body && !matchMedia("(pointer: coarse)").matches) b.focus(); }}
    rows="2"
    readonly={sending}
    aria-label={t("Сообщение агенту")}
    aria-controls="{uid}-hints"
    aria-activedescendant={hints.length ? `${uid}-hint-${chosen}` : undefined}
    placeholder={t("Напишите агенту")}
    bind:value={text}
    oninput={changed}
    onclick={changed}
    onkeydown={pressed}
    onkeyup={() => (raw = false)}
    onpaste={pasted}
    onblur={() => (typed = "")}
  ></textarea>
  <div class={["row tools", { off: dictation.on }]}>
    <button class="ib" aria-label={t("Приложить файл")} title={t("Приложить файл")} onclick={() => picker.click()}><Icon name="clip" /></button>
    <input bind:this={picker} type="file" multiple hidden onchange={(e) => { add([...(e.currentTarget.files ?? [])]); e.currentTarget.value = ""; }} />
    {#if meta}
      {#if ownModes?.length || !agents.find((a) => a.id === row.agent)?.own_modes}
        <Menu label={t("Режим")} class="acc mode" up>
          {#snippet button()}<span class="el">{ownModes?.length ? (ownModes.find((m) => m.id === meta.agent_mode)?.name ?? t("Режим")) : MODES[meta.mode][0]}</span><Icon name="chevd" size={12} />{/snippet}
          {#snippet children(close)}
            {#each ownModes ?? [] as mode (mode.id)}
              <button class={["mi two", { on: mode.id === meta.agent_mode }]} onclick={() => { link.to(row.id, { agent_mode: mode.id }); close(); }}>
                <span>{mode.name}</span><span class="mu sm">{mode.description}</span>
              </button>
            {:else}
              {#each Object.entries(MODES) as [mode, [label, about]] (mode)}
                <button class={["mi two", { on: mode === meta.mode }]} onclick={() => { link.to(row.id, { mode: mode as Mode }); close(); }}>
                  <span>{label}</span><span class="mu sm">{about}</span>
                </button>
              {/each}
            {/each}
          {/snippet}
        </Menu>
      {/if}
      {const shown = $derived(model ? modelName(model) : ((!meta.switch && meta.model) || name(next)))}
      {const thinking = $derived(effort && (EFFORTS[effort] ?? effort))}
      <Menu label={t("Агент и модель")} title={thinking ? `${shown}. ${t("Рассуждения: {0}", thinking)}` : shown} class="acc" up>
        {#snippet button()}<span class="el">{shown}{thinking ? ` · ${thinking}` : ""}</span><Icon name="chevd" size={12} />{/snippet}
        {#snippet children(close)}
          {#each agents as agent (agent.id)}
            <button class={["mi", { on: agent.id === next }]} disabled={!agent.installed} onclick={() => agent.id !== next && choose(agent.id)}>
              {agent.name}{#if !agent.installed}<span class="mu sm">{t("не установлен")}</span>{/if}
            </button>
          {/each}
          {#if model?.efforts.length}
            <div class="line"></div>
            <label class="mi">{t("Рассуждения")} <span class="grow"></span>
              <select value={effort ?? ""} onchange={(e) => { const value = e.currentTarget.value || null; if (meta.switch) choose(next, model.id, value); else tune(meta.model, { ...meta.tuning, effort: value }); }}>
                <option value="">{t("как обычно")}</option>
                {#each model.efforts as effort (effort)}<option value={effort}>{EFFORTS[effort] ?? effort}</option>{/each}
              </select>
            </label>
          {/if}
          {#if models.length}
            <div class="line"></div>
            {#each models as m (m.id)}
              <button class={["mi two", { on: m.id === model?.id }]} onclick={() => { if (meta.switch) choose(next, m.id, effort && m.efforts.includes(effort) ? effort : null); else tune(m.id, { effort: effort && m.efforts.includes(effort) ? effort : null, fast: meta.tuning.fast && !!m.fast }); close(); }}>
                <span>{modelName(m)}</span><span class="mu sm">{m.description}</span>
              </button>
            {/each}
          {:else if meta.switch}
            <div class="line"></div>
            {#if offer?.problem}
              <p class="er sm head" role="alert">{t("Список моделей не пришёл")}</p>
              <button class="mi" onclick={() => askModels(row.worker, next)}>{t("Повторить")}</button>
            {:else}
              <p class="mu sm head">{t("Загружаю…")}</p>
            {/if}
          {/if}
          {#if !meta.switch && model?.fast}
            <label class="mi">{FAST[model.fast] ?? model.fast} <span class="grow"></span>
              <input type="checkbox" checked={meta.tuning.fast} onchange={(e) => tune(meta.model, { ...meta.tuning, fast: e.currentTarget.checked })} />
            </label>
          {/if}
          {#each options as option (option.id)}
            <label class="mi">{option.name} <span class="grow"></span>
              {#if option.values.map((v) => v.id).join() === "true,false"}
                <input type="checkbox" checked={option.value === "true"} onchange={(e) => link.to(row.id, { agent_option: [option.id, `${e.currentTarget.checked}`] })} />
              {:else}
                <select value={option.value} onchange={(e) => link.to(row.id, { agent_option: [option.id, e.currentTarget.value] })}>
                  {#each option.values as value (value.id)}<option value={value.id}>{value.name}</option>{/each}
                </select>
              {/if}
            </label>
          {/each}
        {/snippet}
      </Menu>
    {/if}
    <div class="end">
      {#if meta?.in_turn || meta?.held}
        <button class="ib" aria-label={t("Стоп")} title={t("Остановить агента")} disabled={copy.head?.interrupting} onclick={() => link.to(row.id, "stop")}><Icon name="stop" /></button>
      {/if}
      {#if canDictate && !text.trim() && !files.length}
        <button class="ib" aria-label={t("Продиктовать")} title={t("Продиктовать")} onclick={dictate}><Icon name="mic" /></button>
      {:else}
        <button class="btn" disabled={(!text.trim() && !files.length) || loading || sending} title={t("Enter. Ctrl+Enter отправляет сразу, не дожидаясь конца хода")} onclick={() => send()}>{!rewriting && (meta?.in_turn || meta?.held) ? t("В очередь") : t("Отправить")}</button>
        <Menu label={t("Отправить позже")} class="ib" up>
          {#snippet button()}<Icon name="chevd" size={14} />{/snippet}
          {#snippet children(close)}
            <p class="mu sm head">{files.length ? t("Отложить можно только текст, без файлов") : text.trim() ? t("Отправить позже") : t("Отправить позже: сначала напишите")}</p>
            {#each times() as [label, second] (label)}
              <button class="mi" disabled={!deferrable} onclick={() => (close(), defer(second))}>{label}<span class="grow"></span><span class="mu sm">{when(second)}</span></button>
            {/each}
            <form class="own" onsubmit={(e) => chosenTime(e, close)}>
              <label>{t("Своё время")} <input type="datetime-local" name="time" required aria-invalid={past} oninput={() => (past = false)} /></label>
              <button class="btn2" disabled={!deferrable}>{t("Назначить")}</button>
              {#if past}<p class="er sm" role="alert">{t("Это время уже прошло")}</p>{/if}
            </form>
          {/snippet}
        </Menu>
      {/if}
    </div>
  </div>
</div>

<style>
  .still { display: contents; }
  .composer { container-type: inline-size; position: relative; width: calc(100% - 20px); max-width: 860px; margin: 0 auto 10px; padding: 8px 6px 6px 10px; display: grid; grid-template-columns: minmax(0, 1fr); gap: 6px; border: 1px solid var(--ln); border-radius: 7px; background: var(--sf); }
  .composer:focus-within { border-color: var(--ac); }
  textarea { width: 100%; padding: 0; border: 0; outline: 0; background: none; resize: none; field-sizing: content; max-height: 40vh; }
  .hints { position: absolute; z-index: 3; left: 0; right: 0; bottom: calc(100% + 4px); padding: 4px; max-height: 320px; overflow: auto; border: 1px solid var(--ln); border-radius: 7px; background: var(--sf); box-shadow: 0 8px 24px rgb(16 20 21 / 0.18); }
  .tools { gap: 2px; margin-left: -5px; }
  .tools :global(.acc) { min-width: 0; }
  .tools :global(.mode) { flex: none; max-width: 60%; }
  @container (width < 400px) {
    .tools { flex-wrap: wrap; }
    .tools :global(.acc), .tools::after { order: -1; }
    .tools::after { content: ""; flex-basis: 100%; }
  }
  .end { display: flex; align-items: center; gap: 2px; margin-left: auto; }
  .queued { padding-bottom: 6px; border-bottom: 1px solid var(--ln); }
  @media (width < 720px) { .queued { flex-wrap: wrap; justify-content: flex-end; } .queued .grow { flex-basis: 100%; } }
  .note { color: var(--ac); }
  .note button { text-decoration: underline; }
  .files { display: flex; flex-wrap: wrap; gap: 6px; }
  .file { max-width: 260px; height: 24px; padding: 0 6px; display: inline-flex; align-items: center; gap: 6px; border: 1px solid var(--ln); border-radius: 5px; }
  .size { flex: none; white-space: nowrap; }
  .two { padding-block: 4px; flex-direction: column; align-items: start; gap: 0; }
  .off { display: none; }
  .said { white-space: pre-wrap; overflow-wrap: anywhere; max-height: 40vh; overflow: auto; }
  .rec { flex: none; width: 8px; height: 8px; border-radius: 50%; background: var(--er); }
  .head { padding: 4px 9px; }
  .own { padding: 4px 9px; display: flex; flex-wrap: wrap; align-items: end; gap: 6px; }
  .own label { display: grid; gap: 2px; }
  .own input { height: 26px; border: 1px solid var(--ln); border-radius: 4px; background: var(--sf); }
  .own input[aria-invalid="true"] { border-color: var(--er); }
  select { height: 24px; border: 1px solid var(--ln); border-radius: 4px; background: var(--sf); }
  @media (pointer: coarse) {
    .own input, textarea, select { min-height: 44px; }
    .note button { min-height: 44px; min-width: 44px; }
    .cold { min-height: 44px; }
    .file { height: 44px; padding-right: 0; }
    .file button { width: 44px; height: 44px; text-align: center; }
  }
</style>
