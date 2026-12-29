<script lang="ts">
  import type { Attachment } from "svelte/attachments";
  import Markdown from "./Markdown.svelte";
  import { t } from "./words";

  interface Props { text: string }
  let { text }: Props = $props();

  let open = $state(false);
  let tall = $state(false);

  const measure: Attachment<HTMLElement> = (box) => {
    const observer = new ResizeObserver(() => {
      if (!open) tall = box.scrollHeight > box.clientHeight + 1;
    });
    observer.observe(box);
    observer.observe(box.firstElementChild!);
    return () => observer.disconnect();
  };
</script>

<div>
  <div class={["fold", { open, cut: tall && !open }]} {@attach measure}><Markdown html {text} /></div>
  {#if tall}
    <button class="acc" aria-expanded={open} onclick={() => (open = !open)}>{open ? t("Свернуть") : t("Показать полностью")}</button>
  {/if}
</div>

<style>
  .fold { max-height: 12lh; overflow: hidden; }
  .fold.open { max-height: none; }
  .cut { mask-image: linear-gradient(to bottom, #000 70%, transparent); }
</style>
