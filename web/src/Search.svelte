<script lang="ts" module>
  export const jump = $state<{ to: { session: string; item: string } | null }>({ to: null });
</script>

<script lang="ts">
  import { askHost } from "./api";
  import type { IconName } from "./icons";
  import { link } from "./link.svelte";
  import { t } from "./words";
  import { view } from "./view.svelte";

  interface Entry { icon: IconName; label: string; about: string; said: true; run: () => void }
  interface Props { text: string; entries: Entry[] }
  let { text, entries = $bindable() }: Props = $props();

  let problem = $state("");
  // The host answers with no more sessions than this.
  const FOUND = 50;
  let cut = $state(false);

  function open(session: string, item: string) {
    link.go(session);
    view.part = "agent";
    jump.to = { session, item };
  }

  $effect(() => {
    const wanted = text.trim();
    entries = [];
    problem = "";
    cut = false;
    if (wanted.length < 2) return;
    let stale = false;
    const timer = setTimeout(async () => {
      try {
        const found = await askHost("search", wanted);
        if (stale) return;
        cut = found.length === FOUND;
        entries = found.flatMap(({ session, hits }) =>
          hits.map((hit): Entry => ({ icon: "chat", label: hit.text, about: link.rows.get(session)?.title || t("Новая сессия"), said: true, run: () => open(session, hit.item) })),
        );
      } catch (e) {
        if (!stale) problem = (e as Error).message;
      }
    }, 200);
    return () => {
      stale = true;
      clearTimeout(timer);
    };
  });
</script>

{#if cut}<p class="mu sm problem" role="status">{t("Показаны первые {0}", FOUND)}</p>{/if}
{#if problem}<p class="er problem" role="alert">{problem}</p>{/if}

<style>
  .problem { padding: 6px 14px; }
</style>
