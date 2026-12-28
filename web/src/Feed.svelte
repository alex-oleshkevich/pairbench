<script lang="ts">
  import type { Copy } from "./copy.svelte";
  import FeedPart from "./FeedPart.svelte";
  import { link } from "./link.svelte";
  import RequestCard from "./RequestCard.svelte";

  interface Props { copy: Copy; session: string }
  let { copy, session }: Props = $props();

  /** Only the parts near the screen are drawn. */
  const PART = 30;

  let box: HTMLElement;
  let inner: HTMLElement;
  /** The feed follows the answer only while the person is at its end. */
  let atEnd = $state(true);

  const parts = $derived(Math.ceil(copy.entries.length / PART));
  const head = $derived(copy.head);
  const sending = $derived(link.commands.filter((c) => c.message?.session === session));

  $effect(() => {
    const follow = new ResizeObserver(() => {
      if (atEnd) box.scrollTop = box.scrollHeight;
    });
    follow.observe(inner);
    follow.observe(box);
    return () => follow.disconnect();
  });

  let size = "";

  function scrolled() {
    // The browser scrolls as well when something grows or goes. Only a person leaves the end.
    const now = `${box.scrollHeight} ${box.clientHeight}`;
    const byHand = now === size;
    size = now;
    if (box.scrollHeight - box.scrollTop - box.clientHeight < 40) atEnd = true;
    else if (byHand) atEnd = false;
  }

  function toEnd() {
    atEnd = true;
    box.scrollTop = box.scrollHeight;
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<section class="feed" aria-label="Разговор" tabindex="0" bind:this={box} onscroll={scrolled}>
  <div class="inner" bind:this={inner}>
    {#each { length: parts }, n (n)}
      <FeedPart entries={copy.entries} first={n * PART} count={Math.min(PART, copy.entries.length - n * PART)} last={n === parts - 1} />
    {/each}
    {#each sending as command (command.id)}
      <div class="me sending">
        {command.message?.text}
        <span class="mu sm">{command.accepted ? "Доставлено хосту" : "Отправляется"}</span>
      </div>
    {/each}
    {#each head?.requests ?? [] as request (request.id)}
      <RequestCard {request} {session} />
    {/each}
    {#if head?.meta.in_turn && !head.requests.length}
      <p class="mu" role="status">{head.interrupting ? "Останавливаю" : head.status_line || "Работает"}</p>
    {/if}
  </div>
</section>
{#if !atEnd}
  <button class="btn2 end" onclick={toEnd}>{head?.requests.length ? "Агент ждёт ответа" : "К концу"}</button>
{/if}

<style>
  .feed { flex: 1; min-height: 0; overflow: auto; overflow-anchor: auto; }
  .inner { max-width: 860px; margin: 0 auto; padding: 14px 16px; display: flex; flex-direction: column; gap: 10px; }
  .me { align-self: flex-end; max-width: 84%; padding: 7px 10px; border-radius: 7px; background: var(--bg); white-space: pre-wrap; overflow-wrap: anywhere; }
  .sending span { display: block; }
  .end { align-self: center; margin-bottom: 6px; }
</style>
