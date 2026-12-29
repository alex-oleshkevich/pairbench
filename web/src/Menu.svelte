<script lang="ts">
  import { onDestroy, type Snippet } from "svelte";

  interface Props { label: string; title?: string; up?: boolean; class?: string; button: Snippet; children: Snippet<[() => void]> }
  let { label, title, up = false, class: style = "", button, children }: Props = $props();

  const id = $props.id();
  let box: HTMLElement;
  let opener: HTMLElement;
  let open = $state(false);

  function place() {
    if (!opener) return;
    const at = opener.getBoundingClientRect();
    const size = box.getBoundingClientRect();
    const above = up || at.bottom + size.height + 8 > innerHeight;
    box.style.left = `${Math.max(8, Math.min(at.left, innerWidth - size.width - 8))}px`;
    box.style.top = `${above ? Math.max(8, at.top - size.height - 4) : at.bottom + 4}px`;
  }

  function toggled(event: ToggleEvent) {
    open = event.newState === "open";
    if (!open) sizes.disconnect();
    if (open) requestAnimationFrame(() => {
      place();
      // What is in it may arrive later.
      sizes.observe(box);
      box.querySelector<HTMLElement>("button:not(:disabled), input, select")?.focus();
    });
  }

  const sizes = new ResizeObserver(() => open && place());
  onDestroy(() => sizes.disconnect());

  function moved(event: KeyboardEvent) {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    const all = [...box.querySelectorAll<HTMLElement>("button:not(:disabled)")];
    const at = all.indexOf(document.activeElement as HTMLElement) + (event.key === "ArrowDown" ? 1 : -1);
    all.at(at % all.length)?.focus();
    event.preventDefault();
  }
</script>

<button type="button" bind:this={opener} class={style} aria-label={label} title={title ?? label} aria-expanded={open} popovertarget={id}>{@render button()}</button>
<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div bind:this={box} {id} popover="auto" class="pop" ontoggle={toggled} onkeydown={moved} role="group" aria-label={label}>
  {#if open}{@render children(() => box.hidePopover())}{/if}
</div>
