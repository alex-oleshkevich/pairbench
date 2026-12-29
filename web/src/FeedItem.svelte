<script lang="ts">
  import { getContext } from "svelte";
  import type { FeedContext } from "./Feed.svelte";
  import FeedItem from "./FeedItem.svelte";
  import Icon from "./Icon.svelte";
  import { link } from "./link.svelte";
  import Markdown from "./Markdown.svelte";
  import Menu from "./Menu.svelte";
  import Shown, { shownPage } from "./Shown.svelte";
  import { view } from "./view.svelte";
  import { many } from "./text.svelte";
  import type { Item } from "./wire";

  interface Props { item: Item }
  let { item }: Props = $props();

  const TOOL = { running: "идёт", done: "", failed: "ошибка", declined: "отклонено", stopped: "остановлено" };

  const handoff = $derived(item.id.startsWith("handoff-") && item.kind === "notice" ? item.text.split(" handed over to ") : null);

  const feed = getContext<FeedContext>("feed");
  const known = $derived(feed.copy.head?.meta.snapshots?.[item.id]);
  const under = $derived(feed.under.get(item.id) ?? []);
  let open = $state(false);
  const page = $derived(shownPage(item));

  function rewrite(files: boolean) {
    const { session } = feed;
    if (item.kind !== "user") return;
    link.rewind(session, item.id, files);
    view.insert = { session, text: item.text, images: item.images };
  }
</script>

{#if item.kind === "user"}
  <div class="item me" data-item={item.id}>
    {item.text}
    <span class="again">
      <Menu label="Изменить сообщение" class="ib">
        {#snippet button()}<Icon name="back" />{/snippet}
        {#snippet children(close)}
          <button class="mi" onclick={() => (close(), rewrite(false))}>Изменить, файлы оставить</button>
          {#if known}<button class="mi" onclick={() => (close(), rewrite(true))}>Изменить и вернуть файлы</button>{/if}
          <button class="mi" onclick={() => (close(), navigator.clipboard?.writeText(item.kind === "user" ? item.text : ""))}>Копировать</button>
          <p class="mu sm note">Разговор после этого сообщения исчезнет.</p>
        {/snippet}
      </Menu>
    </span>
  </div>
{:else if item.kind === "assistant"}
  {#if item.text}<div class="item" data-item={item.id}><Markdown text={item.text} /></div>{/if}
{:else if item.kind === "thought"}
  {#if item.text}
    <details class="item mu">
      <summary>Рассуждения</summary>
      <div class="text">{item.text}</div>
    </details>
  {/if}
{:else if page}
  <Shown {...page} />
{:else if item.kind === "tool" && (item.tool === "agent" || under.length)}
  <details class="item tool" data-item={item.id} bind:open>
    <summary class="row">
      <span class="mu">Субагент</span>
      <span class="grow el">{item.title}</span>
      {#if under.length}<span class="mu sm">{many(under.length, "запись", "записи", "записей")}</span>{/if}
      <span class="sm {item.status}">{item.status === "done" ? "готово" : TOOL[item.status]}</span>
    </summary>
    {#if open}
      <div class="under">
        {#each under as child (child.item.id)}<FeedItem item={child.item} />{/each}
        {#if item.output}<Markdown text={item.output} />{/if}
        {#if !under.length && !item.output}<p class="mu sm">Пока ничего не видно.</p>{/if}
      </div>
    {/if}
  </details>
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
  .me { align-self: flex-end; max-width: 84%; padding: 7px 10px; border-radius: 7px; background: var(--bg); }
  .me { position: relative; }
  .again { position: absolute; right: 100%; top: 2px; padding-right: 4px; opacity: 0; }
  .me:hover .again, .again:focus-within { opacity: 1; }
  @media (hover: none) { .again { opacity: .6; } }
  .note { padding: 4px 9px; max-width: 240px; }
  .me, .text { white-space: pre-wrap; overflow-wrap: anywhere; }
  .tool { border: 1px solid var(--ln); border-radius: 7px; }
  .tool summary { padding: 4px 10px; cursor: pointer; }
  .under { padding: 8px 10px; display: grid; gap: 6px; border-top: 1px solid var(--ln); }
  .under > :global(*) { min-width: 0; }
  @media (pointer: coarse) { .tool summary { min-height: 44px; } }
  pre { max-height: 320px; overflow: auto; padding: 8px 10px; border-top: 1px solid var(--ln); white-space: pre-wrap; overflow-wrap: anywhere; }
  .failed, .error { color: var(--er); }
  .declined, .stopped, .warning { color: var(--wa); }
  .running, .info { color: var(--mu); }
  .handoff { display: flex; align-items: center; gap: 10px; }
  .handoff::before, .handoff::after { content: ""; flex: 1; border-top: 1px solid var(--ln); }
</style>
