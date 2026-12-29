<script lang="ts">
  import FeedItem from "./FeedItem.svelte";
  import Icon from "./Icon.svelte";
  import { many } from "./text.svelte";
  import type { Item } from "./wire";
  import { t } from "./words";

  interface Props { items: Item[] }
  let { items }: Props = $props();

  type Tool = Extract<Item, { kind: "tool" }>;

  const tools = $derived(items.filter((i): i is Tool => i.kind === "tool"));
  const running = $derived(tools.findLast((t) => t.status === "running"));
  const failed = $derived(tools.filter((t) => t.status === "failed").length);
  const declined = $derived(tools.filter((t) => t.status === "declined").length);
  const summary = $derived.by(() => {
    const tried = tools.filter((t) => t.status !== "declined");
    const files = new Set(tried.filter((t) => t.tool === "edit").map((t) => t.title)).size;
    const commands = tried.filter((t) => t.tool === "execute").length;
    const rest = tried.length - tried.filter((t) => t.tool === "edit" || t.tool === "execute").length;
    const form = (n: number) => {
      if (n % 10 === 1 && n % 100 !== 11) return 0;
      return n % 10 >= 2 && n % 10 <= 4 && (n % 100 < 12 || n % 100 > 14) ? 1 : 2;
    };
    const changed = many(files, "файл", "файла", "файлов");
    const ran = many(commands, "команда", "команды", "команд");
    const parts = [
      files && [t("изменён {0}", changed), t("изменены {0}", changed), t("изменено {0}", changed)][form(files)],
      commands && [t("выполнена {0}", ran), t("выполнены {0}", ran), t("выполнено {0}", ran)][form(commands)],
      rest && many(rest, "другое действие", "других действия", "других действий"),
    ].filter(Boolean);
    const text = parts.join(", ") || (tools.length ? "" : t("рассуждения"));
    return text.charAt(0).toUpperCase() + text.slice(1);
  });
</script>

<details>
  <summary class="mu sm">
    {#if running}
      <i></i><span class="el">{running.name}{running.title ? `: ${running.title}` : ""}</span>
    {:else}
      {#if summary}<span>{summary}</span>{/if}{#if declined}<span class="wa">{t("Отклонено: {0}", declined)}</span>{/if}{#if failed}<span class="er">{t("с ошибкой: {0}", failed)}</span>{/if}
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
