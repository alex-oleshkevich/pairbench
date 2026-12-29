<script lang="ts">
  import { askSession, askWorker } from "./api";
  import type { Copy } from "./copy.svelte";
  import Icon from "./Icon.svelte";
  import { link } from "./link.svelte";
  import Menu from "./Menu.svelte";
  import { bytes } from "./text.svelte";
  import { view } from "./view.svelte";
  import type { Mode, Prompt, Row, Tuning, Worker } from "./wire";

  interface Props { copy: Copy; row: Row; worker: Worker | undefined }
  let { copy, row, worker }: Props = $props();

  const MODES: Record<Mode, [string, string]> = {
    ask: ["Спрашивает", "Перед каждой командой и правкой"],
    plan: ["Планирует", "Только читает и предлагает план"],
    code: ["Правит сам", "Файлы меняет сам, о командах спрашивает"],
    smart: ["Работает сам", "Спрашивает только о рискованном"],
    bypass: ["Полный доступ", "Без вопросов"],
  };
  const EFFORTS: Record<string, string> = { minimal: "минимум", low: "мало", medium: "средне", high: "много", xhigh: "очень много", max: "максимум" };
  const PART = 192 * 1024;

  interface File { name: string; path: string; image: boolean; done: number; size: number; error?: string }
  interface Hint { kind: "file" | "session" | "command"; label: string; about: string; insert: string }

  const uid = $props.id();
  // svelte-ignore state_referenced_locally
  const draft = `pairbench.draft.${row.id}`;
  let text = $state(localStorage.getItem(draft) ?? "");
  let box: HTMLTextAreaElement;
  let picker: HTMLInputElement;
  let files = $state<File[]>([]);
  let names = $state.raw<string[] | null>(null);
  let typed = $state("");
  let chosen = $state(0);
  let editing = $state<{ at: number; text: string } | null>(null);

  const meta = $derived(copy.head?.meta);
  const models = $derived(copy.head?.models ?? []);
  const model = $derived(models.find((m) => m.id === (copy.head?.current_model ?? meta?.model)));
  const agents = $derived(worker?.agents ?? []);
  const next = $derived(meta?.switch?.agent ?? row.agent);
  const loading = $derived(files.some((f) => !f.path && !f.error));

  $effect(() => {
    const wanted = view.insert;
    if (wanted?.session !== row.id) return;
    text = text.trim() ? `${text.trimEnd()}\n\n${wanted.text}` : wanted.text;
    for (const path of wanted.images ?? []) files.push({ name: path.split("/").pop()!, path, image: true, done: 0, size: 0 });
    view.insert = null;
    keep();
    box.focus();
  });

  const hints = $derived.by((): Hint[] => {
    const word = typed.slice(1).toLowerCase();
    if (typed.startsWith("/")) {
      const own = [
        { id: "goal", description: "Работать, пока условие не выполнено" },
        ...(copy.head?.agent_commands ?? []),
      ];
      return own
        .filter((c) => c.id.toLowerCase().includes(word))
        .map((c) => ({ kind: "command", label: `/${c.id}`, about: c.description, insert: `/${c.id} ` }) as const)
        .slice(0, 12);
    }
    if (!typed.startsWith("@")) return [];
    const found = (names ?? []).filter((name) => name.toLowerCase().includes(word));
    found.sort((a, b) => rank(a, word) - rank(b, word) || a.length - b.length);
    const sessions = [...link.rows.values()].filter((r) => r.id !== row.id && r.worker === row.worker && r.title.toLowerCase().includes(word));
    return [
      ...found.slice(0, 9).map((name) => ({ kind: "file", label: name.split("/").pop()!, about: name, insert: `@${name} ` }) as const),
      ...sessions.slice(0, 4).map((r) => ({ kind: "session", label: r.title, about: "Сессия", insert: `@session:${r.id} ` }) as const),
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
    const before = text.slice(0, box.selectionStart);
    typed = /(?:^|\s)([@/][^\s]*)$/.exec(before)?.[1] ?? "";
    if (typed.startsWith("/") && before.trimStart() !== typed) typed = "";
    chosen = 0;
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
    for (const file of list) {
      const shown = $state<File>({ name: file.name, path: "", image: file.type.startsWith("image/"), done: 0, size: file.size });
      files.push(shown);
      const unique = `${Date.now().toString(36)}-${file.name}`;
      try {
        let path = "";
        for (let from = 0; from === 0 || from < file.size; from += PART) {
          const part = new Uint8Array(await file.slice(from, from + PART).arrayBuffer());
          let raw = "";
          for (const byte of part) raw += String.fromCharCode(byte);
          path = await askSession(row, "keep", { name: unique, from, data: btoa(raw) });
          shown.done = Math.min(file.size, from + PART);
        }
        shown.path = path;
      } catch (e) {
        shown.error = (e as Error).message;
      }
    }
  }

  function pasted(event: ClipboardEvent) {
    const given = [...(event.clipboardData?.files ?? [])];
    if (!given.length) return;
    event.preventDefault();
    add(given);
  }

  function dropped(event: DragEvent) {
    event.preventDefault();
    add([...(event.dataTransfer?.files ?? [])]);
  }

  async function prompt(): Promise<Prompt> {
    const ready = files.filter((f) => f.path);
    const others = ready.filter((f) => !f.image).map((f) => `Приложен файл ${f.name}: ${f.path}`);
    const sessions = [...text.matchAll(/@session:([\w-]+)/g)].map((m) => m[1]!);
    const about = await Promise.all(sessions.map((id) => askWorker(row.worker, "history", id).catch(() => null)));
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
    if ((!text.trim() && !files.length) || loading) return;
    const what = await prompt();
    if (editing) link.to(row.id, { unqueue: editing });
    editing = null;
    link.to(row.id, { submit: { prompt: what, when, terminal: null } });
    text = "";
    files = [];
    typed = "";
    keep();
  }

  function pressed(event: KeyboardEvent) {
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

  function choose(agent: string) {
    link.switchTo(row.id, { agent, model: null });
  }

  function tune(id: string | null, tuning: Tuning) {
    link.to(row.id, { models: { model: id, team: { kind: "single" }, tuning } });
  }

  function edit(queued: { at: number; text: string }) {
    editing = queued;
    text = queued.text;
    link.to(row.id, { edit: queued });
    box.focus();
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="composer" ondragover={(e) => e.preventDefault()} ondrop={dropped}>
  {#if hints.length}
    <div class="hints" role="listbox" id="{uid}-hints" aria-label="Подсказки">
      {#each hints as hint, n (hint.insert)}
        <button class={["mi", { on: n === chosen }]} role="option" aria-selected={n === chosen} onpointerdown={(e) => e.preventDefault()} onclick={() => take(hint)}>
          <Icon name={hint.kind === "file" ? "file" : hint.kind === "session" ? "chat" : "play"} size={14} />
          <span>{hint.label}</span><span class="mu sm el grow">{hint.about}</span>
        </button>
      {/each}
    </div>
  {/if}
  {#each meta?.queue ?? [] as { text }, at (at)}
    <div class="row queued">
      <span class="grow el">{text}</span>
      <button class="btn2" onclick={() => link.to(row.id, { send_now: { at, text } })}>Отправить сейчас</button>
      <button class="ib" aria-label="Изменить" title="Изменить" onclick={() => edit({ at, text })}><Icon name="more" size={14} /></button>
      <button class="ib" aria-label="Убрать из очереди" title="Убрать" onclick={() => link.to(row.id, { unqueue: { at, text } })}><Icon name="x" size={14} /></button>
    </div>
  {/each}
  {#if meta?.queue_paused && meta.queue.length}
    <button class="btn2" onclick={() => link.to(row.id, "resume_queue")}>Продолжить очередь</button>
  {/if}
  {#if meta?.goal}
    <p class="row note sm">
      <span class="grow el" title={meta.goal}>Цель: {meta.goal}</span>
      <button onclick={() => link.to(row.id, "drop_goal")}>Снять</button>
    </p>
  {/if}
  {#if meta?.switch}
    <p class="row note sm">
      Следующее сообщение получит {name(meta.switch.agent)}
      <button onclick={() => choose(row.agent)}>Отменить</button>
    </p>
  {/if}
  {#if files.length}
    <div class="files">
      {#each files as file, n (n)}
        <span class={["file sm", { er: file.error }]} title={file.error ?? file.path}>
          <span class="el">{file.name}</span>
          <span class="mu">{file.error ? "не загружен" : file.path ? bytes(file.size) : `${Math.round((file.done / file.size) * 100)} %`}</span>
          <button aria-label="Убрать {file.name}" onclick={() => files.splice(n, 1)}><Icon name="x" size={12} /></button>
        </span>
      {/each}
    </div>
  {/if}
  <textarea
    bind:this={box}
    rows="2"
    aria-label="Сообщение агенту"
    aria-controls="{uid}-hints"
    placeholder="Напишите агенту"
    bind:value={text}
    oninput={changed}
    onclick={changed}
    onkeydown={pressed}
    onpaste={pasted}
    onblur={() => (typed = "")}
  ></textarea>
  <div class="row tools">
    <button class="ib" aria-label="Приложить файл" title="Приложить файл" onclick={() => picker.click()}><Icon name="clip" /></button>
    <input bind:this={picker} type="file" multiple hidden onchange={(e) => { add([...(e.currentTarget.files ?? [])]); e.currentTarget.value = ""; }} />
    {#if meta}
      <Menu label="Режим" class="acc" up>
        {#snippet button()}{MODES[meta.mode][0]} <Icon name="chevd" size={12} />{/snippet}
        {#snippet children(close)}
          {#each Object.entries(MODES) as [mode, [label, about]] (mode)}
            <button class={["mi two", { on: mode === meta.mode }]} onclick={() => { link.to(row.id, { mode: mode as Mode }); close(); }}>
              <span>{label}</span><span class="mu sm">{about}</span>
            </button>
          {/each}
        {/snippet}
      </Menu>
      <Menu label="Агент и модель" class="acc" up>
        {#snippet button()}{model?.name ?? name(next)} <Icon name="chevd" size={12} />{/snippet}
        {#snippet children(close)}
          {#each agents as agent (agent.id)}
            <button class={["mi", { on: agent.id === next }]} disabled={!agent.installed} onclick={() => { choose(agent.id); close(); }}>
              {agent.name}{#if !agent.installed}<span class="mu sm">не установлен</span>{/if}
            </button>
          {/each}
          {#if models.length}
            <div class="line"></div>
            {#each models as m (m.id)}
              <button class={["mi two", { on: m.id === model?.id }]} onclick={() => { tune(m.id, meta.tuning); close(); }}>
                <span>{m.name}</span><span class="mu sm">{m.description}</span>
              </button>
            {/each}
          {/if}
          {#if model?.efforts.length}
            <div class="line"></div>
            <label class="mi">Рассуждения <span class="grow"></span>
              <select value={meta.tuning.effort ?? ""} onchange={(e) => tune(meta.model, { ...meta.tuning, effort: e.currentTarget.value || null })}>
                <option value="">как обычно</option>
                {#each model.efforts as effort (effort)}<option value={effort}>{EFFORTS[effort] ?? effort}</option>{/each}
              </select>
            </label>
          {/if}
          {#if model?.fast}
            <label class="mi">{model.fast} <span class="grow"></span>
              <input type="checkbox" checked={meta.tuning.fast} onchange={(e) => tune(meta.model, { ...meta.tuning, fast: e.currentTarget.checked })} />
            </label>
          {/if}
        {/snippet}
      </Menu>
    {/if}
    <span class="grow"></span>
    {#if meta?.in_turn}
      <button class="ib" aria-label="Стоп" title="Остановить агента" disabled={copy.head?.interrupting} onclick={() => link.to(row.id, "stop")}><Icon name="stop" /></button>
    {/if}
    <button class="btn" disabled={(!text.trim() && !files.length) || loading} title="Enter. Ctrl+Enter отправляет сразу, не дожидаясь конца хода" onclick={() => send()}>{meta?.in_turn ? "В очередь" : "Отправить"}</button>
  </div>
</div>

<style>
  .composer { position: relative; width: calc(100% - 20px); max-width: 860px; margin: 0 auto 10px; padding: 8px 6px 6px 10px; display: grid; gap: 6px; border: 1px solid var(--ln); border-radius: 7px; background: var(--sf); }
  .composer:focus-within { border-color: var(--ac); }
  textarea { width: 100%; padding: 0; border: 0; outline: 0; background: none; resize: none; field-sizing: content; max-height: 40vh; }
  .hints { position: absolute; z-index: 3; left: 0; right: 0; bottom: calc(100% + 4px); padding: 4px; max-height: 320px; overflow: auto; border: 1px solid var(--ln); border-radius: 7px; background: var(--sf); box-shadow: 0 8px 24px rgb(16 20 21 / 0.18); }
  .tools { gap: 2px; margin-left: -5px; }
  .queued { padding-bottom: 6px; border-bottom: 1px solid var(--ln); }
  .note { color: var(--ac); }
  .note button { text-decoration: underline; }
  .files { display: flex; flex-wrap: wrap; gap: 6px; }
  .file { max-width: 260px; height: 24px; padding: 0 6px; display: inline-flex; align-items: center; gap: 6px; border: 1px solid var(--ln); border-radius: 5px; }
  .two { padding-block: 4px; flex-direction: column; align-items: start; gap: 0; }
  select { height: 24px; border: 1px solid var(--ln); border-radius: 4px; background: var(--sf); }
</style>
