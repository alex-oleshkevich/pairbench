<script lang="ts" module>
  import DOMPurify from "dompurify";
  import { marked } from "marked";
  import { blocks } from "./blocks";

  marked.setOptions({ gfm: true, breaks: true });
  DOMPurify.addHook("afterSanitizeAttributes", (node) => {
    if (node.tagName !== "A") return;
    node.setAttribute("target", "_blank");
    node.setAttribute("rel", "noreferrer");
  });
</script>

<script lang="ts">
  import { view } from "./view.svelte";

  interface Props { text: string }
  let { text }: Props = $props();

  // Pictures from elsewhere would tell their owner that this was read.
  const SAFE = { FORBID_TAGS: ["style", "form", "input", "button", "select", "textarea", "img", "picture", "source", "svg", "video", "audio"], FORBID_ATTR: ["style", "class", "id", "background", "poster", "srcset", "popover", "popovertarget"], ALLOW_DATA_ATTR: false };
  const html = (part: string) => DOMPurify.sanitize(marked.parse(part, { async: false }), SAFE);

  const split = $derived(blocks(text));

  /** Links to files open here. */
  function clicked(event: MouseEvent) {
    const link = (event.target as HTMLElement).closest("a");
    const to = link?.getAttribute("href");
    if (!to || /^[a-z][a-z\d+.-]*:|^#/i.test(to)) return;
    event.preventDefault();
    const [, path, line] = /^(.*?)(?:#L|:)?(\d+)?$/.exec(decodeURI(to))!;
    view.openFile(path!, line ? Number(line) : undefined);
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="md" onclick={clicked}>
  {#each split.parts as part, at (at)}
    {const shown = $derived(html(split.defs + part))}
    {@html shown}
  {/each}
</div>

<style>
  .md { overflow-wrap: anywhere; }
  .md :global(:is(p, ul, ol, pre, blockquote, table, h1, h2, h3, h4) + *) { margin-top: 8px; }
  .md :global(:is(ul, ol)) { padding-left: 20px; }
  .md :global(li + li) { margin-top: 2px; }
  .md :global(:is(h1, h2, h3, h4)) { font-size: 14px; font-weight: 600; }
  .md :global(:not(pre) > code) { padding: 1px 4px; border-radius: 4px; background: var(--bg); }
  .md :global(pre) { padding: 8px 10px; overflow: auto; border-radius: 5px; background: var(--bg); }
  .md :global(a) { color: var(--ac); }
  .md :global(blockquote) { padding-left: 10px; border-left: 2px solid var(--ln); color: var(--mu); }
  .md :global(table) { display: block; overflow: auto; border-collapse: collapse; }
  .md :global(:is(td, th)) { padding: 3px 8px; border: 1px solid var(--ln); text-align: start; }
</style>
