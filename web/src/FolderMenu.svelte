<script lang="ts">
  import Icon from "./Icon.svelte";
  import { link } from "./link.svelte";
  import Menu from "./Menu.svelte";
  import { folderName } from "./text.svelte";
  import { view } from "./view.svelte";
  import { t } from "./words";

  interface Props { session: string; dir: string | undefined }
  let { session, dir }: Props = $props();

  const meta = $derived(link.copy.head?.meta.id === session ? link.copy.head.meta : undefined);
  const dirs = $derived(meta?.extra.length ? [meta.cwd, ...meta.extra.map((e) => e.dir)] : []);
  const now = $derived(dir ?? meta?.cwd ?? "");

  function choose(to: string) {
    if (to === meta?.cwd) view.dirs.delete(session);
    else view.dirs.set(session, to);
  }
</script>

{#if dirs.length}
  <Menu label={t("Папка: {0}", folderName(now))} title={now} class="acc folder">
    {#snippet button()}<Icon name="folder" size={13} /><span class="el">{folderName(now)}</span><Icon name="chevd" size={12} />{/snippet}
    {#snippet children(close)}
      {#each dirs as d (d)}
        <button class={["mi", { on: d === now }]} aria-pressed={d === now} title={d} onclick={() => (choose(d), close())}>
          <span>{folderName(d)}</span><span class="mu sm el">{d}</span>
        </button>
      {/each}
    {/snippet}
  </Menu>
{/if}

<style>
  :global(.acc.folder) { min-width: 0; max-width: 150px; white-space: nowrap; }
</style>
