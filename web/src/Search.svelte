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

  function open(session: string, item: string) {
    link.go(session);
    view.part = "agent";
    jump.to = { session, item };
  }

  $effect(() => {
    const wanted = text.trim();
    entries = [];
    problem = "";
    if (wanted.length < 2) return;
    let stale = false;
    const timer = setTimeout(async () => {
      try {
        const found = await askHost("search", wanted);
        if (stale) return;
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

{#if problem}<p class="er problem" role="alert">{problem}</p>{/if}

<style>
  .problem { padding: 6px 14px; }
</style>
