<script lang="ts">
  import type { Attachment } from "svelte/attachments";
  import type { Entry } from "./copy.svelte";
  import FeedItem from "./FeedItem.svelte";

  interface Props { entries: Entry[]; first: number; count: number; last: boolean }
  let { entries, first, count, last }: Props = $props();

  /** What a part takes that nobody has seen yet. */
  const GUESS = 80;

  let near = $state(false);
  let height = $state(0);

  // ponytail: the search of the browser finds only what is near; the feed needs a search of its own for the rest.
  const watch: Attachment<HTMLElement> = (part) => {
    const observer = new IntersectionObserver(
      ([seen]) => {
        if (!seen) return;
        if (near) height = seen.boundingClientRect.height;
        near = seen.isIntersecting;
      },
      { root: part.closest(".feed"), rootMargin: "1200px 0px" },
    );
    observer.observe(part);
    return () => observer.disconnect();
  };
</script>

{#if near || last}
  <div class="part" {@attach watch}>
    {#each entries.slice(first, first + count) as entry (entry.item.id)}
      <FeedItem item={entry.item} />
    {/each}
  </div>
{:else}
  <div class="part" style:height="{height || count * GUESS}px" {@attach watch}></div>
{/if}

<style>
  .part { flex: none; display: flex; flex-direction: column; gap: 10px; contain: layout style; }
</style>
