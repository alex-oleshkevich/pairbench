<script lang="ts">
  import type { Copy } from "./copy.svelte";
  import { link } from "./link.svelte";
  import type { Row, Worker } from "./wire";

  interface Props { copy: Copy; row: Row; worker: Worker | undefined }
  let { copy, row, worker }: Props = $props();

  // svelte-ignore state_referenced_locally
  const draft = `pairbench.draft.${row.id}`;
  let text = $state(localStorage.getItem(draft) ?? "");

  const meta = $derived(copy.head?.meta);
  const agents = $derived(worker?.agents ?? []);
  const next = $derived(meta?.switch?.agent ?? row.agent);

  function name(id: string) {
    return agents.find((a) => a.id === id)?.name ?? id;
  }

  function keep() {
    if (text) localStorage.setItem(draft, text);
    else localStorage.removeItem(draft);
  }

  function send() {
    if (!text.trim()) return;
    link.to(row.id, { submit: { prompt: { text }, when: "next", terminal: null } });
    text = "";
    keep();
  }

  function pressed(event: KeyboardEvent) {
    if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
    event.preventDefault();
    send();
  }

  function choose(agent: string) {
    link.switchTo(row.id, { agent, model: null });
  }
</script>

<div class="composer">
  {#each meta?.queue ?? [] as { text }, at (at)}
    <div class="row queued">
      <span class="grow el">{text}</span>
      <button class="btn2" onclick={() => link.to(row.id, { send_now: { at, text } })}>Отправить сейчас</button>
      <button class="btn2" onclick={() => link.to(row.id, { unqueue: { at, text } })}>Убрать</button>
    </div>
  {/each}
  {#if meta?.queue_paused && meta.queue.length}
    <button class="btn2" onclick={() => link.to(row.id, "resume_queue")}>Продолжить очередь</button>
  {/if}
  {#if meta?.switch}
    <p class="switch sm">
      Следующее сообщение получит {name(meta.switch.agent)}
      <button onclick={() => choose(row.agent)}>Отменить</button>
    </p>
  {/if}
  <textarea rows="2" aria-label="Сообщение агенту" placeholder="Сообщение агенту" bind:value={text} oninput={keep} onkeydown={pressed}></textarea>
  <div class="row">
    <select class="sm" aria-label="Агент" value={next} onchange={(e) => choose(e.currentTarget.value)}>
      {#each agents as agent (agent.id)}
        <option value={agent.id} disabled={!agent.installed}>{agent.name}</option>
      {/each}
    </select>
    <span class="grow"></span>
    {#if meta?.in_turn}
      <button class="btn2" disabled={copy.head?.interrupting} onclick={() => link.to(row.id, "stop")}>Стоп</button>
    {/if}
    <button class="btn" disabled={!text.trim()} onclick={send}>{meta?.in_turn ? "В очередь" : "Отправить"}</button>
  </div>
</div>

<style>
  .composer { width: calc(100% - 20px); max-width: 860px; margin: 0 auto 10px; padding: 8px; display: grid; gap: 6px; border: 1px solid var(--ln); border-radius: 7px; }
  .composer:focus-within { border-color: var(--ac); }
  textarea { width: 100%; padding: 2px; border: 0; outline: 0; background: none; resize: none; field-sizing: content; max-height: 40vh; }
  select { height: 26px; border: 0; background: none; color: var(--mu); }
  .queued { padding-bottom: 6px; border-bottom: 1px solid var(--ln); }
  .switch { color: var(--ac); }
  .switch button { text-decoration: underline; }
</style>
