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
  import Icon from "./Icon.svelte";

  const row = $derived(link.beside ? link.rows.get(link.beside) : undefined);
  const worker = $derived(row && link.workers.get(row.worker));

  let panel = $state<HTMLElement>();

  const shown = $derived(row?.id);
  // By the id, or every change of the row would take the focus back.
  $effect(() => {
    if (shown) panel?.querySelector("textarea")?.focus();
  });

  function pressed(event: KeyboardEvent) {
    if (event.key === "Escape" && !event.defaultPrevented) link.openBeside(null);
  }
</script>

{#if row}
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <aside bind:this={panel} aria-label={t("Боковой чат")} onkeydown={pressed}>
    <div class="bar">
      <span class="grow el" title={t("Боковой чат: основной агент его не видит")}><b>{t("Боковой чат:")}</b> <span class="mu">{t("основной агент его не видит")}</span></span>
      <button class="ib" aria-label={t("Закрыть боковой чат")} title={t("Закрыть")} onclick={() => link.openBeside(null)}><Icon name="x" /></button>
    </div>
    {#key row.id}
      <Feed copy={link.besideCopy} session={row.id} />
      <Composer copy={link.besideCopy} {row} {worker} />
    {/key}
  </aside>
{/if}

<style>
  aside { position: absolute; z-index: 2; top: 0; bottom: 0; right: 0; width: min(420px, 100%); display: flex; flex-direction: column; background: var(--sf); border-left: 1px solid var(--ln); box-shadow: -8px 0 24px rgb(16 20 21 / 0.12); }
  b { font-weight: 500; }
  @media (width < 720px) {
    aside { position: fixed; z-index: 4; inset: 0; width: auto; border: 0; }
  }
</style>
