<script lang="ts" module>
  import DOMPurify from "dompurify";
  import { blocks } from "./blocks";
  import { spoken, written } from "./md";

  DOMPurify.addHook("afterSanitizeAttributes", (node) => {
    if (node.tagName !== "A") return;
    node.setAttribute("target", "_blank");
    node.setAttribute("rel", "noreferrer");
  });
</script>

<script lang="ts">
  import { t } from "./words";
  import { view } from "./view.svelte";

  interface Props { text: string; html?: boolean }
  let { text, html: rich = false }: Props = $props();

  // Pictures from elsewhere would tell their owner that this was read.
  const SAFE = { FORBID_TAGS: ["style", "form", "input", "button", "select", "textarea", "img", "picture", "source", "svg", "video", "audio"], FORBID_ATTR: ["style", "class", "id", "background", "poster", "srcset", "popover", "popovertarget"], ALLOW_DATA_ATTR: false };
  // The button comes after the cleaning, which takes every button away, and never as text into cleaned HTML.
  function html(part: string) {
    const clean = DOMPurify.sanitize((rich ? written : spoken).parse(part, { async: false }), { ...SAFE, RETURN_DOM: true });
    if (!clean) return "";
    for (const pre of clean.querySelectorAll("pre")) {
      const box = document.createElement("div");
      const button = document.createElement("button");
      box.className = "code";
      button.type = "button";
      button.className = "btn2 copy";
      button.textContent = t("Копировать");
      pre.replaceWith(box);
      box.append(pre, button);
    }
    return clean.innerHTML;
  }

  function copy(button: HTMLButtonElement) {
    const code = button.previousElementSibling!;
    if (navigator.clipboard) navigator.clipboard.writeText(code.textContent!.replace(/\n$/, ""));
    else {
      // A page that is not served over HTTPS has no clipboard.
      getSelection()!.selectAllChildren(code);
      document.execCommand("copy");
    }
    button.textContent = t("Скопировано");
    setTimeout(() => (button.textContent = t("Копировать")), 1500);
  }

  const split = $derived(blocks(text));

  /** Links to files open here. */
  function clicked(event: MouseEvent) {
    const button = (event.target as HTMLElement).closest<HTMLButtonElement>("button.copy");
    if (button) return copy(button);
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
  .md :global(:is(p, ul, ol, pre, .code, blockquote, table, h1, h2, h3, h4) + *) { margin-top: 8px; }
  .md :global(:is(ul, ol)) { padding-left: 20px; }
  .md :global(li + li) { margin-top: 2px; }
  .md :global(:is(h1, h2, h3, h4)) { font-size: 14px; font-weight: 600; }
  .md :global(:not(pre) > code) { padding: 1px 4px; border-radius: 4px; background: var(--bg); }
  .md :global(pre) { padding: 8px 10px; overflow: auto; border-radius: 5px; background: var(--bg); }
  .md :global(.code) { position: relative; }
  .md :global(.copy) { position: absolute; top: 4px; right: 4px; opacity: 0; font-size: 12px; }
  .md :global(.code:hover .copy), .md :global(.copy:focus-visible) { opacity: 1; }
  @media (hover: none) { .md :global(.copy) { opacity: 1; } .md :global(pre) { padding-top: 52px; } }
  .md :global(a) { color: var(--ac); }
  .md :global(blockquote) { padding-left: 10px; border-left: 2px solid var(--ln); color: var(--mu); }
  .md :global(table) { display: block; overflow: auto; border-collapse: collapse; overflow-wrap: normal; }
  .md :global(:is(td, th)) { padding: 3px 8px; border: 1px solid var(--ln); text-align: start; }
</style>
