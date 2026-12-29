<script lang="ts">
  import FeedItem from "./FeedItem.svelte";
  import Icon from "./Icon.svelte";
  import { many } from "./text.svelte";
  import { planFile, stopped as wasStopped } from "./rules";
  import type { Item } from "./wire";
  import { t } from "./words";

  interface Props { items: Item[] }
  let { items }: Props = $props();

  type Tool = Extract<Item, { kind: "tool" }>;

  const tools = $derived(items.filter((i): i is Tool => i.kind === "tool"));
  const running = $derived(tools.findLast((t) => t.status === "running"));
  const failed = $derived(tools.filter((t) => t.status === "failed" && !wasStopped(t)).length);
  const declined = $derived(tools.filter((t) => t.status === "declined"));
  const halted = $derived(tools.filter(wasStopped));
  const form = (n: number) => {
    if (n % 10 === 1 && n % 100 !== 11) return 0;
    return n % 10 >= 2 && n % 10 <= 4 && (n % 100 < 12 || n % 100 > 14) ? 1 : 2;
  };
  function refused(list: Tool[], commands: [string, string, string], other: [string, string, string]): string {
    const count = list.length;
    const command = list.every((t) => t.tool === "execute");
    const what = command ? many(count, "команда", "команды", "команд") : many(count, "действие", "действия", "действий");
    return (command ? commands : other)[form(count)]!.replace("{0}", what);
  }
  const summary = $derived.by(() => {
    const done = tools.filter((t) => t.status !== "declined" && t.status !== "failed" && !wasStopped(t));
    const files = new Set(done.filter((t) => t.tool === "edit" && !planFile(t.title)).map((t) => t.title)).size;
    const commands = done.filter((t) => t.tool === "execute").length;
    const rest = done.length - done.filter((t) => t.tool === "edit" || t.tool === "execute").length;
    const changed = many(files, "файл", "файла", "файлов");
    const ran = many(commands, "команда", "команды", "команд");
    const parts: [string | 0 | false, string][] = [
      [files && [t("изменён {0}", changed), t("изменены {0}", changed), t("изменено {0}", changed)][form(files)]!, ""],
      [commands && [t("выполнена {0}", ran), t("выполнены {0}", ran), t("выполнено {0}", ran)][form(commands)]!, ""],
      [rest && many(rest, "другое действие", "других действия", "других действий"), ""],
      [declined.length > 0 && refused(declined, [t("отклонена {0}"), t("отклонены {0}"), t("отклонено {0}")], [t("отклонено {0}"), t("отклонено {0}"), t("отклонено {0}")]), "wa"],
      [halted.length > 0 && refused(halted, [t("остановлена {0}"), t("остановлены {0}"), t("остановлено {0}")], [t("остановлено {0}"), t("остановлено {0}"), t("остановлено {0}")]), ""],
      [failed && t("не удалось: {0}", failed), "er"],
    ];
    const shown = parts.filter((part): part is [string, string] => !!part[0]);
    if (!shown.length && !tools.length) shown.push([t("рассуждения"), ""]);
    if (shown[0]) shown[0] = [shown[0][0].charAt(0).toUpperCase() + shown[0][0].slice(1), shown[0][1]];
    return shown;
  });
</script>

<details>
  <summary class="mu sm">
    {#if running}
      <i></i><span class="el">{running.name}{running.title ? `: ${running.title}` : ""}</span>
    {:else}
      <span>{#each summary as [text, tone], n (n)}{n ? ", " : ""}<span class={tone}>{text}</span>{/each}</span>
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
