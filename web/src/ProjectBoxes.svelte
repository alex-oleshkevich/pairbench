<script lang="ts">
  import { untrack } from "svelte";
  import { link } from "./link.svelte";
  import { folderName } from "./rules";
  import { t } from "./words";

  interface Props { chosen: string[]; set: (next: string[], only: boolean) => void; only?: boolean; none?: string }
  let { chosen, set, only: start = chosen.length > 0, none }: Props = $props();

  const uid = $props.id();
  let only = $state(untrack(() => start));
  const choices = $derived.by(() => {
    const workers = [...link.workers.values()];
    const of = new Map(workers.flatMap((w) => w.projects.map((dir) => [dir, w.name] as const)));
    const dirs = [...new Set([...of.keys(), ...chosen])];
    return dirs.map((dir) => {
      const twin = dirs.some((other) => other !== dir && folderName(other) === folderName(dir));
      return [dir, twin && of.has(dir) ? `${folderName(dir)} · ${of.get(dir)}` : folderName(dir)] as const;
    });
  });
</script>

<fieldset>
  <legend>{t("Проекты")}</legend>
  <label><input type="radio" name={uid} checked={!only} onchange={() => ((only = false), set([], false))} />{t("Во всех проектах")}</label>
  <label><input type="radio" name={uid} checked={only} disabled={!choices.length && !none} onchange={() => ((only = true), set(chosen, true))} />{t("Только в выбранных")}</label>
  {#if only}
    <div>
      {#each choices as [dir, name] (dir)}
        <label title={dir}>
          <input type="checkbox" required={!chosen.length && !none} checked={chosen.includes(dir)} onchange={(e) => set(e.currentTarget.checked ? [...chosen, dir] : chosen.filter((p) => p !== dir), true)} />
          {name}
        </label>
      {/each}
    </div>
    {#if none && !chosen.length}<p class="mu sm">{none}</p>{/if}
  {/if}
</fieldset>

<style>
  fieldset { border: 0; padding: 0; min-width: 0; display: grid; gap: 4px; justify-items: start; }
  legend { padding: 0 0 4px; font-weight: 500; }
  div { padding-left: 22px; display: flex; flex-wrap: wrap; gap: 4px 14px; }
  p { padding-left: 22px; font-weight: 400; }
  label { display: flex; align-items: center; gap: 6px; min-height: 24px; font-weight: 400; font-size: 13px; }
  @media (pointer: coarse) { label { min-height: 44px; } }
</style>
