<script lang="ts" module>
  let box: HTMLTextAreaElement | undefined;

  // On a phone the keyboard would cover the list of sessions below.
  const focus = () => matchMedia("(pointer: coarse)").matches || box?.focus();

  export function openNew() {
    link.open(null);
    view.composing = true;
    void tick().then(focus);
  }
</script>

<script lang="ts">
  import { onDestroy, tick, untrack } from "svelte";
  import { askPulls, askWorker } from "./api";
  import { MODES } from "./Composer.svelte";
  import AddProject from "./AddProject.svelte";
  import { look, release, store, swap } from "./held.svelte";
  import Icon from "./Icon.svelte";
  import KeyChips from "./KeyChips.svelte";
  import ImportTalks from "./ImportTalks.svelte";
  import { link, NEW_DRAFT as DRAFT } from "./link.svelte";
  import Menu from "./Menu.svelte";
  import { askModels, EFFORTS, modelName, offered } from "./models.svelte";
  import SettingsOffer from "./SettingsOffer.svelte";
  import { folderName } from "./text.svelte";
  import { view } from "./view.svelte";
  import type { Mode } from "./wire";
  import { t } from "./words";

  const last = localStorage.getItem("pairbench.dir") ?? "";

  let chosenWorker = $state("");
  let chosenAgent = $state(localStorage.getItem("pairbench.agent") ?? "");
  let picked = $state("");
  let mode = $state<Mode>("smart");
  let worktree = $state(localStorage.getItem("pairbench.worktree") !== "false");
  let text = $state(localStorage.getItem(DRAFT) ?? "");
  let error = $state("");
  let busy = $state(false);
  let adding = $state(false);
  let importing = $state(false);
  let more = $state<string[]>([]);
  let gone = false;
  /** The folder that was found to be no git repository. */
  let plain = $state("");
  let tuned = $state<Record<string, string>>({});

  onDestroy(() => (gone = true));

  const workers = $derived([...link.workers.values()]);
  const used = localStorage.getItem("pairbench.worker");
  const worker = $derived(
    link.workers.get(chosenWorker) ??
      workers.find((w) => w.online && w.name === used) ??
      workers.find((w) => w.online) ??
      workers[0],
  );
  const dir = $derived(picked || (worker?.projects.includes(last) ? last : worker?.projects[0]) || "");
  const dirs = $derived([...new Set([...(worker?.projects ?? []), ...(dir ? [dir] : [])])]);
  const others = $derived(worker?.projects.filter((d) => d !== dir) ?? []);
  const extra = $derived(others.filter((d) => more.includes(d)));
  const installed = $derived(worker?.agents.filter((a) => a.installed) ?? []);
  const agent = $derived(installed.find((a) => a.id === chosenAgent) ?? installed.find((a) => a.id === "claude") ?? installed[0]);
  // Still in the outbox after a reload.
  const sent = $derived(link.commands.some((c) => !c.done && "ask" in c.what && "create" in c.what.ask && c.what.ask.create[1].text === text));
  const ready = $derived(!busy && !sent && !!text.trim() && !!dir && !!agent);
  let was = false;
  $effect(() => {
    if (sent) was = true;
    else if (was) {
      was = false;
      if (!localStorage.getItem(DRAFT)) text = "";
    }
  });

  const folder = $derived(worker?.online && dir ? `${worker.name}\n${dir}` : "");
  const noGit = $derived(!!folder && plain === folder);
  $effect(() => {
    const key = folder;
    const [of, at] = key.split("\n");
    if (!of || !at) return;
    untrack(() =>
      askWorker(of, "folders", at).then(
        (said) => {
          if (!said.git) plain = key;
          else if (plain === key) plain = "";
        },
        () => {},
      ),
    );
  });

  const asked = $derived(worker?.online && agent ? `${worker.name}\n${agent.id}` : "");
  $effect(() => {
    const [of, id] = asked.split("\n");
    if (of && id) untrack(() => askModels(of, id));
  });
  const offer = $derived(worker && agent ? offered(worker.name, agent.id) : undefined);

  let from = $state<{ of: string; branch: string | null } | null>(null);
  $effect(() => {
    const key = folder;
    const [of, at] = key.split("\n");
    if (!of || !at) return;
    untrack(() => askPulls(of, at, "pull", null).then((said) => (from = { of: key, branch: said.branch }), () => {}));
  });

  const kept = (name: string) => tuned[name] ?? localStorage.getItem(`pairbench.${name}.${agent?.id}`) ?? "";

  function tune(name: "model" | "effort", value: string) {
    tuned[name] = value;
    localStorage.setItem(`pairbench.${name}.${agent?.id}`, value);
  }

  function pick(id: string, efforts: string[] = []) {
    tune("model", id);
    if (!efforts.includes(kept("effort"))) tune("effort", "");
  }

  const model = $derived(offer?.list?.find((m) => m.id === kept("model")));
  const modelId = $derived((offer?.list ? model?.id : kept("model")) || null);
  const usual = $derived(offer?.list?.find((m) => m.id === "default"));
  const shownModel = $derived(model ?? (modelId ? undefined : usual));
  const modelLabel = $derived(shownModel ? modelName(shownModel) : (modelId ?? t("Как у агента")));
  const effort = $derived((!offer?.list || shownModel?.efforts.includes(kept("effort")) ? kept("effort") : "") || null);

  function keep() {
    if (text) localStorage.setItem(DRAFT, text);
    else localStorage.removeItem(DRAFT);
  }

  function move(name: string) {
    if (!link.workers.get(name)?.projects.includes(dir)) picked = "";
    chosenWorker = name;
  }

  async function start() {
    if (!ready || !worker || !agent) return;
    busy = true;
    error = "";
    const task = text;
    localStorage.setItem("pairbench.dir", dir);
    localStorage.setItem("pairbench.worker", worker.name);
    try {
      // The keys go to the project that was chosen when they were sent, and so does the session.
      const place = worktree && !noGit ? "new_worktree" : "local";
      const [to, order] = [worker.name, { dir, extra, agent: agent.id, mode, model: modelId, team: { kind: "single" as const }, tuning: { effort, fast: false }, place } as const];
      if (!(await store(DRAFT, task, dir))) return void (busy = false);
      const id = await link.create(to, order, { text: task });
      release(DRAFT);
      if (!gone) link.open(id);
    } catch (e) {
      error = (e as Error).message;
      if (!gone && link.problem === error) link.problem = null;
    }
    busy = false;
  }

  let raw = false;

  function pasted(event: ClipboardEvent) {
    const whole = event.clipboardData?.getData("text/plain") ?? "";
    const next = raw ? whole : swap(DRAFT, whole, text);
    raw = false;
    if (next === whole) return;
    event.preventDefault();
    // Unlike a new value, this can be undone.
    document.execCommand("insertText", false, next);
    look(DRAFT, text, dir).catch(() => {});
  }

  function pressed(event: KeyboardEvent) {
    raw = (event.ctrlKey || event.metaKey) && event.shiftKey && event.code === "KeyV";
    if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
    event.preventDefault();
    start();
  }

  function entered(element: HTMLTextAreaElement) {
    box = element;
    focus();
    return () => (box = undefined);
  }
</script>

{#if workers.length}
  <div class="new" data-commands={t("Новая сессия")}>
    <h1>{t("Новая сессия")}</h1>
    <div class="box">
      <textarea aria-label={t("Задача")} placeholder={t("Что сделать?")} rows="4" bind:value={text} oninput={keep} onkeydown={pressed} onkeyup={() => (raw = false)} onpaste={pasted} {@attach entered}></textarea>
      <div class="held"><KeyChips owner={DRAFT} {text} project={dir} write={(next) => { text = next; keep(); box?.focus(); }} /></div>
      <div class="tools">
        <Menu label={t("Проект: {0}", dir || t("не выбран")) + (extra.length ? t(", ещё папок: {0}", extra.length) : "")} title={[dir, ...extra].join("\n") || t("Проект")} class="acc">
          {#snippet button()}<Icon name="folder" size={13} /><span class="el">{dir ? folderName(dir) : t("Проект")}</span>{#if extra.length}<span>+{extra.length}</span>{/if}<Icon name="chevd" size={12} />{/snippet}
          {#snippet children(close)}
            {#each dirs as d (d)}
              <button type="button" class={["mi", { on: d === dir }]} onclick={() => { picked = d; close(); }}>
                <span>{folderName(d)}</span><span class="mu sm el">{d}</span>
              </button>
            {/each}
            {#if dirs.length}<div class="line"></div>{/if}
            {#if others.length}
              <p class="mu sm also">{t("Ещё папки")}</p>
              {#each others as d (d)}
                <label class="mi" title={d}>
                  <input type="checkbox" checked={more.includes(d)} onchange={(e) => (more = e.currentTarget.checked ? [...more, d] : more.filter((m) => m !== d))} />
                  <span>{folderName(d)}</span><span class="mu sm el">{d}</span>
                </label>
              {/each}
              <div class="line"></div>
            {/if}
            <button type="button" class="mi" disabled={!worker?.online} onclick={() => { close(); adding = true; }}><Icon name="plus" size={13} />{t("Добавить проект…")}</button>
          {/snippet}
        </Menu>
        {#if workers.length > 1}
          <Menu label={t("Воркер: {0}", worker?.name ?? "")} title={t("Воркер")} class="acc">
            {#snippet button()}<span class="el">{worker?.name}</span><Icon name="chevd" size={12} />{/snippet}
            {#snippet children(close)}
              {#each workers as w (w.name)}
                <button type="button" class={["mi", { on: w.name === worker?.name }]} onclick={() => { move(w.name); close(); }}>
                  {w.name}{#if !w.online}<span class="wa sm">{t("не на связи")}</span>{/if}
                </button>
              {/each}
            {/snippet}
          </Menu>
        {/if}
        {#if dir}
        <Menu label={t("Агент: {0}", agent?.name ?? t("нет"))} title={t("Агент")} class="acc">
          {#snippet button()}<span class="el">{agent?.name ?? t("Нет агента")}</span><Icon name="chevd" size={12} />{/snippet}
          {#snippet children(close)}
            {#each worker?.agents ?? [] as a (a.id)}
              <button type="button" class={["mi", { on: a.id === agent?.id }]} disabled={!a.installed} onclick={() => { chosenAgent = a.id; localStorage.setItem("pairbench.agent", a.id); tuned = {}; close(); }}>
                {a.name}{#if !a.installed}<span class="sm">{t("не установлен")}</span>{/if}
              </button>
            {/each}
          {/snippet}
        </Menu>
        <Menu label={t("Модель: {0}", modelLabel)} title={t("Модель")} class="acc">
          {#snippet button()}<span class="el">{modelLabel}</span><Icon name="chevd" size={12} />{/snippet}
          {#snippet children(close)}
            {#if !usual}<button type="button" class={["mi", { on: !modelId }]} onclick={() => { pick(""); close(); }}>{t("Как у агента")}</button>{/if}
            {#each offer?.list ?? [] as m (m.id)}
              <button type="button" class={["mi two", { on: m === shownModel }]} onclick={() => { pick(m.id, m.efforts); close(); }}>
                <span>{modelName(m)}</span><span class="mu sm">{m.description}</span>
              </button>
            {/each}
            {#if offer?.problem}<p class="er sm also">{offer.problem}</p>{:else if !offer && worker?.online}<p class="mu sm also">{t("Загружаю…")}</p>{/if}
          {/snippet}
        </Menu>
        {#if shownModel?.efforts.length}
          <Menu label={t("Рассуждения: {0}", effort ? (EFFORTS[effort] ?? effort) : t("как обычно"))} title={t("Рассуждения")} class="acc">
            {#snippet button()}<span>{effort ? t("Рассуждения: {0}", EFFORTS[effort] ?? effort) : t("Рассуждения")}</span><Icon name="chevd" size={12} />{/snippet}
            {#snippet children(close)}
              {#each ["", ...shownModel!.efforts] as value (value)}
                <button type="button" class={["mi", { on: value === (effort ?? "") }]} onclick={() => { tune("effort", value); close(); }}>{value ? (EFFORTS[value] ?? value) : t("как обычно")}</button>
              {/each}
            {/snippet}
          </Menu>
        {/if}
        {#if !agent?.own_modes}
          <Menu label={t("Режим: {0}", MODES[mode][0])} title={t("Режим")} class={["acc", mode === "bypass" ? "danger" : ""].join(" ")}>
            {#snippet button()}<span>{MODES[mode][0]}</span><Icon name="chevd" size={12} />{/snippet}
            {#snippet children(close)}
              {#each Object.entries(MODES) as [value, [name, about]] (value)}
                <button type="button" class={["mi two", { on: value === mode, bad: value === "bypass" }]} onclick={() => { mode = value as Mode; close(); }}><span>{name}</span><span class="mu sm">{about}</span></button>
              {/each}
            {/snippet}
          </Menu>
        {/if}
        {/if}
        <div class="end">
          {#if dir}
            <label class="acc" title={noGit ? t("Папка не git-репозиторий") : undefined}><input type="checkbox" disabled={noGit} bind:checked={() => worktree && !noGit, (on) => (worktree = on)} onchange={() => localStorage.setItem("pairbench.worktree", String(worktree))} /><span>{t("Отдельный worktree")}{#if !noGit && worktree && from?.of === folder && from.branch}<span class="mu sm">{" "}{t("от {0}", from.branch)}</span>{/if}</span></label>
            <button class="btn" disabled={!ready} onclick={start}>{busy || sent ? t("Создаю") : t("Начать")}</button>
          {:else}
            <button class="btn" disabled={!worker?.online} onclick={() => (adding = true)}>{t("Добавить проект")}</button>
          {/if}
        </div>
      </div>
    </div>
    {#if noGit}<p class="mu sm">{t("Отдельный worktree выключен: папка не git-репозиторий.")}</p>{/if}
    {#if dir && worker?.online}<button class="btn2 old" onclick={() => (importing = true)}>{t("Продолжить разговор из Claude Code или Codex")}</button>{/if}
    {#if error}<p class="er" role="alert">{error}</p>{/if}
    {#if worker && !worker.online}<p class="wa">{t("Воркер {0} не на связи.", worker.name)}</p>{/if}
  </div>
  {#if adding && worker}
    <AddProject worker={worker.name} added={(d) => { picked = d; adding = false; }} close={() => (adding = false)} />
  {/if}
  {#if importing && worker}<ImportTalks worker={worker.name} {dir} close={() => (importing = false)} />{/if}
{:else if link.state === "open"}
  <section>
    <h1>{t("Подключите первый воркер")}</h1>
    <p class="mu">{t("Воркер запускает агентов на вашей машине.")}</p>
    <SettingsOffer kind="worker" />
  </section>
{/if}

<style>
  .new, section { width: 100%; max-width: 640px; margin: 0 auto; padding: 24px 20px; display: grid; grid-template-columns: minmax(0, 1fr); gap: 10px; align-content: start; overflow: auto; }
  .new { padding-top: min(18vh, 150px); }
  h1 { font-size: 17px; font-weight: 600; }
  .box { border: 1px solid var(--ln); border-radius: 7px; background: var(--sf); }
  .box:focus-within { border-color: var(--ac); }
  textarea { display: block; width: 100%; min-height: 84px; padding: 9px 10px; border: 0; outline: 0; background: none; resize: vertical; }
  .held { padding: 0 8px; display: grid; gap: 6px; }
  .tools { padding: 6px; display: flex; flex-wrap: wrap; align-items: center; gap: 2px; }
  .tools :global(.acc) { min-width: 0; max-width: 180px; }
  .end { display: flex; flex-wrap: wrap; justify-content: flex-end; align-items: center; gap: 8px; margin-left: auto; }
  .tools :global(.danger) { color: var(--er); }
  .tools .end label { max-width: none; }
  label { gap: 5px; cursor: pointer; white-space: nowrap; }
  label:has(:disabled) { opacity: 0.5; cursor: default; }
  .two { padding-block: 4px; flex-direction: column; align-items: start; gap: 0; }
  @media (pointer: coarse) {
    input[type="checkbox"] { width: 20px; height: 20px; }
  }
  @media (width < 720px) {
    .new, section { padding: 12px; }
  }
  .old { justify-self: start; height: auto; min-height: 26px; padding-block: 3px; white-space: normal; }
  .also { padding: 2px 9px; }
  @media (pointer: coarse) {
    .old { min-height: 44px; }
  }
</style>
