<script lang="ts" module>
  type Seen = (entry: IntersectionObserverEntry) => void;
  const observers = new WeakMap<Element, IntersectionObserver>();
  const heard = new WeakMap<Element, Seen>();

  function observerIn(root: Element) {
    let observer = observers.get(root);
    if (!observer) {
      observer = new IntersectionObserver((all) => all.forEach((entry) => heard.get(entry.target)?.(entry)), { root, rootMargin: "1200px 0px" });
      observers.set(root, observer);
    }
    return observer;
  }
</script>

<script lang="ts">
  import { getContext, untrack } from "svelte";
  import type { Attachment } from "svelte/attachments";
  import type { Entry } from "./copy.svelte";
  import Deeds from "./Deeds.svelte";
  import type { FeedContext } from "./Feed.svelte";
  import FeedItem from "./FeedItem.svelte";
  import { reply } from "./rules";
  import { shownPage } from "./Shown.svelte";
  import type { Item } from "./wire";
  import { t } from "./words";

  interface Props { entries: Entry[]; first: number; count: number; last: boolean; wanted: boolean }
  let { entries, first, count, last, wanted }: Props = $props();

  /** What a part takes that nobody has seen yet. */
  const GUESS = 80;

  const feed = getContext<FeedContext>("feed");

  const shown = $derived.by(() => {
    const list = entries.slice(first, first + count);
    const { under, echo } = feed;
    return untrack(() => list.filter(({ item }) => item.id !== echo && !(item.kind === "tool" && item.name === "ExitPlanMode" && item.status === "running") && !(item.parent && under.has(item.parent))));
  });

  const blocks = $derived.by(() => {
    const all: { key: string; deeds: Item[] | null; entry: Entry }[] = [];
    if (!near && !last && !wanted) return all;
    for (const entry of shown) {
      const { kind, id } = entry.item;
      // The card of a subagent stands by itself, so that it can be found, and a page is there to be seen.
      const card = entry.item.kind === "tool" && (entry.item.tool === "agent" || feed.under.has(id) || entry.item.name === "AskUserQuestion" || entry.item.name === "ExitPlanMode" || !!shownPage(entry.item) || !!reply(entry.item) || feed.cards.has(id));
      if (card || (kind !== "tool" && kind !== "thought")) all.push({ key: id, deeds: null, entry });
      else if (all.at(-1)?.deeds && id !== feed.side) all.at(-1)!.deeds!.push(entry.item);
      else all.push({ key: id, deeds: [entry.item], entry });
    }
    return all;
  });

  let near = $state(false);
  let height = $state(0);

  // ponytail: the search of the browser finds only what is near; the feed needs a search of its own for the rest.
  const watch: Attachment<HTMLElement> = (part) => {
    const observer = observerIn(part.closest(".feed")!);
    heard.set(part, (seen) => {
      if (near) height = seen.boundingClientRect.height;
      near = seen.isIntersecting;
    });
    observer.observe(part);
    return () => observer.unobserve(part);
  };
</script>

{#if !shown.length}
  <!-- All of it is inside a card further up. -->
{:else if near || last || wanted}
  <div class="part" {@attach watch}>
    {#each blocks as { key, deeds, entry } (key)}
      {#if key === feed.side}<p class="side mu sm">{t("Дальше боковой чат")}</p>{/if}
      {#if deeds}<Deeds items={deeds} />{:else}<FeedItem item={entry.item} />{/if}
    {/each}
  </div>
{:else}
  <div class="part" style:height="{height || shown.length * GUESS}px" {@attach watch}></div>
{/if}

<style>
  .part { flex: none; display: flex; flex-direction: column; gap: 10px; contain: layout style; }
  .side { display: flex; align-items: center; gap: 10px; }
  .side::before, .side::after { content: ""; flex: 1; border-top: 1px solid var(--ln); }
</style>
