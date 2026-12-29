<script lang="ts">
  import type { Snippet } from "svelte";
  import type { Attachment } from "svelte/attachments";

  interface Props { guess: number; force: boolean; children: Snippet }
  let { guess, force, children }: Props = $props();

  let near = $state(false);
  let height = $state(0);

  const watch: Attachment<HTMLElement> = (part) => {
    const observer = new IntersectionObserver(
      ([seen]) => {
        if (!seen) return;
        if (near) height = seen.boundingClientRect.height;
        near = seen.isIntersecting;
      },
      { root: part.closest(".scroll"), rootMargin: "1200px 0px" },
    );
    observer.observe(part);
    return () => observer.disconnect();
  };
</script>

<div class="part" style:height={near || force ? null : `${height || guess}px`} {@attach watch}>
  {#if near || force}{@render children()}{/if}
</div>

<style>
  .part { display: flow-root; }
</style>
