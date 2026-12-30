<script lang="ts">
  import { untrack } from "svelte";
  import { askHost } from "./api";
  import Icon from "./Icon.svelte";
  import { shapeOf, takeKeys } from "./keys";
  import { link } from "./link.svelte";
  import Markdown from "./Markdown.svelte";
  import { view } from "./view.svelte";
  import { plain, said, t } from "./words";
  import { asksSecret } from "./rules";
  import type { Answer, Request } from "./wire";

  interface Props { request: Request; session: string }
  let { request, session }: Props = $props();

  // An agent may use the number of a request again, so the choice belongs to all of it.
  const picked = $derived(`pairbench.answers.${session}.${request.id}`);
  const whole = $derived(JSON.stringify(request));
  const hidden = $derived(request.kind.kind === "questions" && request.kind.questions.some((q) => q.secret));
  let answers: string[][] = $state(
    untrack(() => {
      const [of, kept] = JSON.parse(sessionStorage.getItem(picked) ?? "[]");
      return of === whole ? kept : [];
    }),
  );
  $effect(() => {
    if (answers.length && !hidden && !answered) sessionStorage.setItem(picked, JSON.stringify([whole, answers]));
    else sessionStorage.removeItem(picked);
  });
  const kind = $derived(request.kind);
  let value = $state("");
  let instead = $state("");
  let busy = $state(false);
  let card: HTMLElement | undefined;
  let error = $state("");

  const secret = $derived(asksSecret(request));
  const shape = $derived(secret?.site ? shapeOf(secret.site) : undefined);
  const other = $derived(secret?.site ? takeKeys(value.trim()).keys.find((key) => key.site && key.site !== secret.site)?.site : undefined);
  let shown = $state(false);
  let field = $state<HTMLInputElement>();
  $effect(() => {
    if (!secret?.fresh || view.key?.session !== session || view.key.request !== request.id) return;
    value = view.key.value;
    view.key = null;
    field?.focus();
  });

  async function save(event: SubmitEvent) {
    event.preventDefault();
    const project = link.rows.get(session)?.project;
    if (!secret || !project || !value) return;
    const { name, site } = secret;
    const [to, id] = [session, request.id];
    busy = true;
    error = "";
    try {
      // Saving replaces the whole secret, so one that another project has must not be lost.
      const old = (await askHost("vault", null)).secrets[name];
      if (old?.projects.length && !old.projects.includes(project)) {
        throw new Error(t("Секрет {0} уже есть у других проектов. Добавьте этот проект в настройках секретов или отклоните запрос.", name));
      }
      await askHost("set_secret", [name, { value: takeKeys(value.trim()).keys[0]?.value ?? value, sites: site ? [site] : [], header: shape?.header ?? "", give: !site, projects: old ? old.projects : [project] }]);
      value = "";
      link.to(to, { answer: { request: id, answer: { allow: { command: null } }, remember: "once" } });
      if (to === session) write();
    } catch (e) {
      error = (e as Error).message;
      busy = false;
    }
  }
  const detail = $derived.by(() => {
    switch (kind.kind) {
      case "command":
      case "outside":
        return kind.command;
      case "edit":
        return kind.diff || kind.paths.join("\n");
      case "read":
        return kind.path;
      case "link":
        return kind.url;
      case "other":
        return kind.detail;
      default:
        return "";
    }
  });

  // Until the host says otherwise, one answer is on its way and a second would contradict it.
  const answered = $derived(
    link.commands.some((c) => {
      if (c.done || !("ask" in c.what) || !("to" in c.what.ask)) return false;
      const to = c.what.ask.to[1];
      return typeof to === "object" && "answer" in to && to.answer.request === request.id && c.what.ask.to[0] === session;
    }),
  );

  function answer(answer: Answer, remember: "once" | "session" = "once") {
    link.to(session, { answer: { request: request.id, answer, remember } }, hidden);
    write();
  }

  function write() {
    if (!matchMedia("(pointer: coarse)").matches) card?.closest(".agent, .side-chat")?.querySelector("textarea")?.focus();
  }

  function choose(question: number, value: string, multiple: boolean) {
    const old = answers[question] ?? [];
    const added = old.includes(value) ? old.filter((v) => v !== value) : [...old, value];
    answers[question] = multiple ? added : [value];
  }

  /** An answer of one's own stands beside the chosen ones, or instead of the only one. */
  function own(n: number, question: { options: [string, string][]; multiple: boolean }, value: string) {
    const picked = question.multiple ? (answers[n] ?? []).filter((v) => question.options.some(([label]) => label === v)) : [];
    answers[n] = value ? [...picked, value] : picked;
  }

  const chosenAny = $derived(answers.some((a) => a?.length));

  function send() {
    if (kind.kind !== "questions") return;
    answer({ questions: kind.questions.map((_, n) => $state.snapshot(answers[n]) ?? []) });
  }
</script>

<section class="ask" bind:this={card} aria-label={t("Агент ждёт ответа")}>
  <strong>{plain(said(request.title))}</strong>
  {#if request.reason}<p>{plain(said(request.reason))}</p>{/if}
  {#if answered}<p class="mu" role="status">{t("Отправляется")}</p>{/if}
  <fieldset class="all" disabled={answered}>
  {#if secret?.fresh}
    <p>
      {#if secret.site}
        {t("Хост подставит его в запросы к")} <b>{secret.site}</b>{t(". Агент значение не увидит.")}
      {:else}
        {t("Агент увидит значение только после вашего разрешения.")}
      {/if}
    </p>
    <form onsubmit={save}>
      <label>{t("Значение")}<span class="row value"><input class="field grow" type={shown ? "text" : "password"} bind:this={field} bind:value required autocomplete="new-password" spellcheck="false" /><button type="button" class="acc" aria-pressed={shown} onclick={() => (shown = !shown)}>{shown ? t("Скрыть") : t("Показать")}</button></span></label>
      {#if other && secret.site}<p class="wa sm" role="status">{t("Похоже на ключ для {0}, а уйдёт он на {1}.", other, secret.site)}</p>{/if}
      {#if shape?.page}<a class="sm" href={shape.page} target="_blank" rel="noreferrer">{t("Где взять: {0}", shape.page.replace("https://", ""))}</a>{/if}
      {#if error}<p class="er" role="alert">{error}</p>{/if}
      <div class="row">
        <button class="btn" disabled={busy}>{t("Сохранить")}</button>
        <button type="button" class="btn2" disabled={busy} onclick={() => answer({ deny: { feedback: null } })}>{t("Отклонить")}</button>
      </div>
    </form>
  {:else if secret}
    <p>{t("Агент увидит значение и сможет его скопировать.")}</p>
    <div class="row">
      <button class="btn" onclick={() => answer({ allow: { command: null } })}>{t("Выдать этой сессии")}</button>
      <button class="btn2" onclick={() => answer({ deny: { feedback: null } })}>{t("Отклонить")}</button>
    </div>
  {:else if kind.kind === "questions"}
    {#each kind.questions as question, n (question.id)}
      <fieldset>
        <legend>{plain(question.text)}</legend>
        {#each question.options as [label, about] (label)}
          <button class="btn2 option" aria-pressed={answers[n]?.includes(label) ?? false} onclick={() => choose(n, label, question.multiple)}><span>{#if answers[n]?.includes(label)}<Icon name="check" size={12} /> {/if}{plain(label)}</span>{#if about}<span class="mu sm">{plain(about)}</span>{/if}</button>
        {/each}
        <input class="field" type={question.secret ? "password" : "text"} autocomplete="off" aria-label={t("Свой ответ")} placeholder={t("Свой ответ")} value={answers[n]?.find((v) => !question.options.some(([label]) => label === v)) ?? ""} oninput={(e) => own(n, question, e.currentTarget.value.trim())} />
      </fieldset>
    {/each}
    <div class="row">
      <button class="btn" disabled={!chosenAny} onclick={send}>{t("Ответить")}</button>
      <button class="btn2" onclick={() => answer({ deny: { feedback: null } })}>{t("Пропустить")}</button>
    </div>
  {:else}
    {#if kind.kind === "plan"}<div class="plan"><Markdown text={kind.text} /></div>{:else if detail}<pre>{plain(detail)}</pre>{/if}
    {#if !request.options?.length}
      <input class="field" aria-label={t("Что сделать вместо этого")} placeholder={t("Что сделать вместо этого")} bind:value={instead} />
    {/if}
    <div class="row">
      {#if request.options?.length}
        {#each request.options as option (option.id)}
          <button class="btn2" onclick={() => answer({ option: option.id })}>{plain(said(option.label))}</button>
        {/each}
      {:else}
        <button class={instead.trim() ? "btn2" : "btn"} onclick={() => answer({ allow: { command: null } })}>{kind.kind === "plan" ? t("Выполнить") : t("Разрешить")}</button>
        {#if kind.kind !== "plan"}
          <button class="btn2" onclick={() => answer({ allow: { command: null } }, "session")}>{kind.kind === "command" || kind.kind === "outside" ? t("Разрешать такие команды до конца сессии") : t("Разрешать такое до конца сессии")}</button>
        {/if}
        <button class={instead.trim() ? "btn" : "btn2"} onclick={() => answer({ deny: { feedback: instead.trim() || null } })}>{instead.trim() ? t("Отклонить и ответить") : t("Отклонить")}</button>
      {/if}
    </div>
    {#if kind.kind === "plan" && !request.options?.length}<p class="mu sm">{t("Дальше режим «Правит сам»")}</p>{/if}
  {/if}
  </fieldset>
</section>

<style>
  pre { max-height: 240px; overflow: auto; white-space: pre-wrap; overflow-wrap: anywhere; }
  .row { flex-wrap: wrap; }
  .value { flex-wrap: nowrap; }
  form a { color: var(--ac); }
  .plan { max-height: 40vh; overflow: auto; overflow-wrap: anywhere; }
  form { display: grid; gap: 8px; }
  label { display: grid; gap: 4px; font-size: 12px; font-weight: 500; }
  fieldset { min-width: 0; border: 0; padding: 0; display: flex; flex-wrap: wrap; gap: 6px; }
  .all { display: grid; gap: 8px; min-width: 0; }
  legend { padding: 0 0 6px; }
  .option { max-width: 100%; overflow-wrap: anywhere; height: auto; min-height: 26px; padding-block: 3px; display: grid; justify-items: start; text-align: left; white-space: normal; }
  [aria-pressed="true"] { border: 2px solid var(--ac); background: var(--acs); color: var(--ac); font-weight: 600; }
</style>
