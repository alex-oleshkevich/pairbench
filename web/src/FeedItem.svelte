<script lang="ts">
  import type { Item } from "./wire";

  interface Props { item: Item }
  let { item }: Props = $props();

  const TOOL = { running: "идёт", done: "", failed: "ошибка", declined: "отклонено", stopped: "остановлено" };

  const handoff = $derived(item.id.startsWith("handoff-") && item.kind === "notice" ? item.text.split(" handed over to ") : null);
</script>

{#if item.kind === "user"}
  <div class="item me">{item.text}</div>
{:else if item.kind === "assistant"}
  {#if item.text}<div class="item text">{item.text}</div>{/if}
{:else if item.kind === "thought"}
  {#if item.text}
    <details class="item mu">
      <summary>Рассуждения</summary>
      <div class="text">{item.text}</div>
    </details>
  {/if}
{:else if item.kind === "tool"}
  <details class="item tool">
    <summary class="row">
      <span class="mu">{item.name}</span>
      <code class="grow el">{item.title}</code>
      <span class="sm {item.status}">{TOOL[item.status]}</span>
    </summary>
    {#if item.diff}<pre>{item.diff}</pre>{/if}
    {#if item.output}<pre>{item.output}</pre>{/if}
  </details>
{:else if handoff}
  <div class="item handoff mu sm"><span>{handoff[0]} передал разговор {handoff[1]}</span></div>
{:else}
  <p class="item sm {item.level}">{item.text}</p>
{/if}

<style>
  .item { content-visibility: auto; contain-intrinsic-size: auto 40px; }
  .me { align-self: flex-end; max-width: 84%; padding: 7px 10px; border-radius: 7px; background: var(--bg); }
  .me, .text { white-space: pre-wrap; overflow-wrap: anywhere; }
  .tool { border: 1px solid var(--ln); border-radius: 7px; }
  .tool summary { padding: 4px 10px; cursor: pointer; }
  pre { max-height: 320px; overflow: auto; padding: 8px 10px; border-top: 1px solid var(--ln); white-space: pre-wrap; overflow-wrap: anywhere; }
  .failed, .error { color: var(--er); }
  .declined, .stopped, .warning { color: var(--wa); }
  .running, .info { color: var(--mu); }
  .handoff { display: flex; align-items: center; gap: 10px; }
  .handoff::before, .handoff::after { content: ""; flex: 1; border-top: 1px solid var(--ln); }
</style>
