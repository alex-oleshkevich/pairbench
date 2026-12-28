<script lang="ts">
  import { link } from "./link.svelte";
  import type { Answer, Request } from "./wire";

  interface Props { request: Request; session: string }
  let { request, session }: Props = $props();

  let answers: string[][] = $state([]);
  const kind = $derived(request.kind);
  const detail = $derived.by(() => {
    switch (kind.kind) {
      case "command":
      case "outside":
        return kind.command;
      case "edit":
        return kind.diff || kind.paths.join("\n");
      case "read":
        return kind.path;
      case "plan":
        return kind.text;
      case "link":
        return kind.url;
      case "other":
        return kind.detail;
      default:
        return "";
    }
  });

  function answer(answer: Answer, remember: "once" | "session" = "once") {
    link.to(session, { answer: { request: request.id, answer, remember } });
  }

  function choose(question: number, value: string, multiple: boolean) {
    const old = answers[question] ?? [];
    const added = old.includes(value) ? old.filter((v) => v !== value) : [...old, value];
    answers[question] = multiple ? added : [value];
  }

  function send() {
    if (kind.kind !== "questions") return;
    answer({ questions: kind.questions.map((_, n) => $state.snapshot(answers[n]) ?? []) });
  }
</script>

<section class="ask" aria-label="Агент ждёт ответа">
  <strong>{request.title}</strong>
  {#if request.reason}<p>{request.reason}</p>{/if}
  {#if kind.kind === "questions"}
    {#each kind.questions as question, n (question.id)}
      <fieldset>
        <legend>{question.text}</legend>
        {#each question.options as [label, about] (label)}
          <button class="btn2" aria-pressed={answers[n]?.includes(label) ?? false} title={about} onclick={() => choose(n, label, question.multiple)}>{label}</button>
        {/each}
        <input class="field" aria-label="Свой ответ" placeholder="Свой ответ" onchange={(e) => (answers[n] = [e.currentTarget.value])} />
      </fieldset>
    {/each}
    <div class="row">
      <button class="btn" onclick={send}>Ответить</button>
      <button class="btn2" onclick={() => answer({ deny: { feedback: null } })}>Пропустить</button>
    </div>
  {:else}
    {#if detail}<pre>{detail}</pre>{/if}
    <div class="row">
      {#if request.options?.length}
        {#each request.options as option (option.id)}
          <button class="btn2" onclick={() => answer({ option: option.id })}>{option.label}</button>
        {/each}
      {:else}
        <button class="btn" onclick={() => answer({ allow: { command: null } })}>Разрешить</button>
        {#if kind.kind !== "plan"}
          <button class="btn2" onclick={() => answer({ allow: { command: null } }, "session")}>Для всей сессии</button>
        {/if}
        <button class="btn2" onclick={() => answer({ deny: { feedback: null } })}>Отклонить</button>
      {/if}
    </div>
  {/if}
</section>

<style>
  pre { max-height: 240px; overflow: auto; white-space: pre-wrap; overflow-wrap: anywhere; }
  .row { flex-wrap: wrap; }
  fieldset { border: 0; padding: 0; display: flex; flex-wrap: wrap; gap: 6px; }
  legend { padding: 0 0 6px; }
  [aria-pressed="true"] { border-color: var(--ac); background: var(--acs); }
</style>
