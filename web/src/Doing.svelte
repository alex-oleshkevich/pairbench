<script lang="ts">
  import { untrack } from "svelte";
  import type { Copy } from "./copy.svelte";
  import Icon from "./Icon.svelte";
  import { link } from "./link.svelte";
  import { many } from "./text.svelte";
  import type { Task } from "./wire";
  import { t } from "./words";

  interface Props { copy: Copy; session: string; show: (item: string) => void }
  let { copy, session, show }: Props = $props();

  const MARKS = { done: t("Сделано"), active: t("Идёт"), pending: t("Впереди") };

  const plan = $derived(copy.head?.plan ?? []);
  const tasks = $derived(copy.head?.tasks ?? []);
  const now = $derived.by(() => {
    const active = plan.findIndex((e) => e.status === "active");
    return active >= 0 ? active : plan.findIndex((e) => e.status === "pending");
  });
  const count = $derived.by(() => {
    const agents = tasks.filter((t) => t.agent).length;
    const commands = tasks.length - agents;
    const text = [agents && t("субагенты {0}", agents), commands && t("работает в фоне: {0}", many(commands, "команда", "команды", "команд"))].filter(Boolean).join(", ");
    return text && text[0]!.toUpperCase() + text.slice(1);
  });

  // A task has no id of its call, only the same words.
  const cards = $derived.by(() => {
    const entries = copy.entries;
    const agents = tasks.filter((t) => t.agent);
    return untrack(() => {
      const found = new Map<Task["id"], string>();
      for (let at = entries.length - 1; at >= 0 && found.size < agents.length; at--) {
        const item = entries[at]!.item;
        if (item.kind !== "tool" || item.tool !== "agent" || item.parent) continue;
        const task = agents.find((t) => !found.has(t.id) && t.title === item.title.split("\n")[0]);
        if (task) found.set(task.id, item.id);
      }
      return found;
    });
  });
</script>

{#if plan.length || tasks.length}
  <div class="doing">
    {#if plan.length}
      <details>
        <summary>
          <Icon name="chev" size={12} />
          {#if now < 0}
            <span>{t("План выполнен, {0} из {1}", plan.length, plan.length)}</span>
          {:else}
            <span class="el">{t("План {0} из {1}: {2}", now + 1, plan.length, plan[now]!.text)}</span>
          {/if}
        </summary>
        <ol>
          {#each plan as entry, n (n)}
            <li class={entry.status}>
              <span class="mark" role="img" aria-label={MARKS[entry.status]} title={MARKS[entry.status]}>{#if entry.status === "done"}<Icon name="check" size={12} />{:else}<i></i>{/if}</span>
              <span>{entry.text}</span>
            </li>
          {/each}
        </ol>
      </details>
    {/if}
    {#if tasks.length}
      <details>
        <summary><Icon name="chev" size={12} /><span>{count}</span></summary>
        <ul>
          {#each tasks as task (task.id)}
            <li>
              <span class="grow el" title={task.title}>{task.title || (task.agent ? t("Субагент") : t("Команда"))}</span>
              {#if cards.has(task.id)}<button class="btn2" aria-label={t("Показать: {0}", task.title)} onclick={() => show(cards.get(task.id)!)}>{t("Показать")}</button>{/if}
              <button class="btn2" aria-label={t("Остановить: {0}", task.title)} onclick={() => link.to(session, { stop_task: task.id })}>{t("Остановить")}</button>
            </li>
          {/each}
        </ul>
      </details>
    {/if}
  </div>
{/if}

<style>
  .doing { flex: none; width: calc(100% - 20px); max-width: 860px; max-height: 35vh; overflow: auto; margin: 0 auto 6px; border: 1px solid var(--ln); border-radius: 7px; }
  details + details { border-top: 1px solid var(--ln); }
  summary { min-height: 26px; padding: 0 10px; display: flex; align-items: center; gap: 7px; cursor: pointer; list-style: none; }
  summary::-webkit-details-marker { display: none; }
  summary > :global(svg) { flex: none; color: var(--mu); }
  details[open] > summary > :global(svg) { rotate: 90deg; }
  ol, ul { padding: 0 10px 6px; list-style: none; }
  li { min-height: 26px; display: flex; align-items: center; gap: 8px; }
  ol li { align-items: baseline; min-height: 22px; overflow-wrap: anywhere; }
  .mark { flex: none; width: 12px; display: inline-flex; justify-content: center; align-self: center; }
  i { width: 7px; height: 7px; border-radius: 50%; border: 1px solid var(--mu); }
  .active i { background: var(--ac); border-color: var(--ac); }
  .active { font-weight: 500; }
  .done { color: var(--mu); }
  ul .btn2 { height: 22px; font-weight: 400; }
  @media (pointer: coarse) {
    summary, li, ol li { min-height: 44px; }
    ul .btn2 { height: 44px; }
  }
</style>
