<script lang="ts">
  import { download } from "./api";
  import { artifacts } from "./artifacts.svelte";
  import Icon from "./Icon.svelte";
  import { link } from "./link.svelte";
  import { bytes } from "./text.svelte";
  import { view } from "./view.svelte";
  import { t } from "./words";

  interface Props { id: string; name: string; session: string }
  let { id, name, session }: Props = $props();

  const list = $derived(artifacts.of(session));
  const found = $derived(list?.find((a) => a.name === name));

  async function save() {
    try {
      await download(link.rows.get(session)!, found!.path);
    } catch (e) {
      link.problem = (e as Error).message;
    }
  }
</script>

<div class="row" data-item={id}>
  <Icon name="file" />
  {#if found}
    <button class="name el" title={name} onclick={() => view.openFile(found.path)}>{name}</button>
    <span class="grow mu sm">{bytes(found.size)}</span>
    <button class="btn2" aria-label={t("Скачать {0}", name)} onclick={save}><Icon name="down" size={13} />{t("Скачать")}</button>
  {:else}
    <span class="grow el mu" title={name}>{name}</span>
    {#if list}<span class="mu sm">{t("Файла здесь нет")}</span>{/if}
  {/if}
</div>

<style>
  .row { flex: none; min-height: 40px; padding: 5px 8px 5px 12px; border: 1px solid var(--ln); border-radius: 7px; }
  .name { color: var(--ac); font-weight: 500; min-width: 0; }
  .btn2 { flex: none; display: inline-flex; align-items: center; gap: 6px; }
  span.sm { flex-shrink: 0; }
  @media (pointer: coarse) { .name { min-height: 44px; } }
</style>
