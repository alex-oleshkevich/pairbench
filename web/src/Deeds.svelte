<script lang="ts">
  import FeedItem from "./FeedItem.svelte";
  import Icon from "./Icon.svelte";
  import { many } from "./text.svelte";
  import type { Item } from "./wire";

  interface Props { items: Item[] }
  let { items }: Props = $props();

  type Tool = Extract<Item, { kind: "tool" }>;

  const tools = $derived(items.filter((i): i is Tool => i.kind === "tool"));
  const running = $derived(tools.findLast((t) => t.status === "running"));
  const failed = $derived(tools.filter((t) => t.status === "failed").length);
  const summary = $derived.by(() => {
    const files = new Set(tools.filter((t) => t.tool === "edit").map((t) => t.title)).size;
    const commands = tools.filter((t) => t.tool === "execute").length;
    const rest = tools.length - tools.filter((t) => t.tool === "edit" || t.tool === "execute").length;
    const parts = [
      files && `изменено ${many(files, "файл", "файла", "файлов")}`,
      commands && `выполнено ${many(commands, "команда", "команды", "команд")}`,
      rest && many(rest, "другое действие", "других действия", "других действий"),
    ].filter(Boolean);
    const text = parts.join(", ") || "рассуждения";
    return text[0]!.toUpperCase() + text.slice(1);
  });
</script>

<details>
  <summary class="mu sm">
    {#if running}
      <i></i><span class="el">{running.name}: {running.title}</span>
    {:else}
      <span>{summary}</span>{#if failed}<span class="er">с ошибкой: {failed}</span>{/if}
    {/if}
    <Icon name="chev" size={12} />
  </summary>
  <div class="all">
    {#each items as item (item.id)}<FeedItem {item} />{/each}
  </div>
</details>

<style>
  summary { min-height: 24px; display: flex; align-items: center; gap: 5px; cursor: pointer; list-style: none; }
  summary::-webkit-details-marker { display: none; }
  details[open] > summary :global(svg) { rotate: 90deg; }
  i { flex: none; width: 8px; height: 8px; border-radius: 50%; background: var(--ac); }
  .all { margin-top: 6px; display: grid; gap: 6px; }
  .all > :global(*) { min-width: 0; }
  @media (pointer: coarse) { summary { min-height: 44px; } }
</style>
