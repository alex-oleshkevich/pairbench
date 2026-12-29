<script lang="ts" module>
  import { link } from "./link.svelte";
  import { t } from "./words";

  let asking = false;

  /** Opens the side chat of the session on screen, and makes one if it has none. */
  export async function openSide() {
    const of = link.current;
    if (!of || asking) return;
    const [old] = [...link.rows.values()].filter((r) => r.beside === of).sort((a, b) => b.updated - a.updated);
    if (old) return link.openBeside(old.id);
    asking = true;
    try {
      const id = await link.copyOf(of, "side_chat");
      if (link.current === of) link.openBeside(id);
    } catch (e) {
      link.problem = (e as Error).message || t("Боковой чат не открылся.");
    } finally {
      asking = false;
    }
  }
</script>

<script lang="ts">
  import Composer from "./Composer.svelte";
  import Feed from "./Feed.svelte";
  import { view } from "./view.svelte";

  const row = $derived(link.beside ? link.rows.get(link.beside) : undefined);
  const worker = $derived(row && link.workers.get(row.worker));

  const answer = $derived.by(() => {
    const born = (link.besideCopy.head?.meta.created ?? Infinity) * 1000;
    const last = link.besideCopy.entries.findLast(({ item }) => item.kind === "assistant" && !item.parent && (item.started ?? 0) >= born);
    return last?.item.kind === "assistant" ? last.item.text : "";
  });

  let panel = $state<HTMLElement>();

  const shown = $derived(row?.id);
  // By the id, or every change of the row would take the focus back.
  $effect(() => {
    if (shown) panel?.querySelector("textarea")?.focus();
  });

  function bringBack() {
    if (!row?.beside) return;
    view.insert = { session: row.beside, text: answer };
    view.part = "agent";
  }

  function pressed(event: KeyboardEvent) {
    if (event.key === "Escape" && !event.defaultPrevented) link.openBeside(null);
  }
</script>

{#if row}
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <div class="side-chat" role="tabpanel" tabindex="-1" bind:this={panel} aria-label={t("Боковой чат")} onkeydown={pressed}>
    <div class="bar">
      <span class="grow el" title={t("Боковой чат: основной агент его не видит")}><b>{t("Боковой чат:")}</b> <span class="mu">{t("основной агент его не видит")}</span></span>
      {#if answer}
        <button class="btn2" title={t("Добавить последний ответ в поле сообщения основной сессии")} onclick={bringBack}>{t("В основной разговор")}</button>
      {/if}
    </div>
    {#key row.id}
      <Feed copy={link.besideCopy} session={row.id} />
      <Composer copy={link.besideCopy} {row} {worker} />
    {/key}
  </div>
{/if}

<style>
  .side-chat { flex: 1; min-height: 0; display: flex; flex-direction: column; outline: 0; }
  b { font-weight: 500; }
</style>
