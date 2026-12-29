<script lang="ts" module>
  import { link } from "./link.svelte";
  import { t } from "./words";
  import { view } from "./view.svelte";
  import type { Prompt } from "./wire";

  export interface Place { key: string; worker: string; dir: string; online: boolean }

  const places = (): Place[] =>
    [...link.workers.values()].flatMap((w) => w.projects.map((dir) => ({ key: `${w.name}\n${dir}`, worker: w.name, dir, online: w.online })));

  export function chosenPlace(): Place | undefined {
    const all = places();
    return all.find((p) => p.key === view.project) ?? all.find((p) => p.online) ?? all[0];
  }

  export async function startSession({ worker, dir }: Place, prompt: Prompt) {
    const agents = link.workers.get(worker)?.agents.filter((a) => a.installed) ?? [];
    const agent = [localStorage.getItem("pairbench.agent"), "claude"].map((id) => agents.find((a) => a.id === id)).find(Boolean) ?? agents[0];
    if (!agent) throw new Error(t("На воркере нет установленного агента."));
    const kept = (name: string) => localStorage.getItem(`pairbench.${name}.${agent.id}`) || null;
    const from = view.screen;
    try {
      const id = await link.create(
        worker,
        { dir, extra: [], agent: agent.id, mode: "smart", model: kept("model"), team: { kind: "single" }, tuning: { effort: kept("effort"), fast: false }, place: "new_worktree" },
        prompt,
      );
      if (view.screen === from) link.open(id);
    } catch (e) {
      if (link.problem === (e as Error).message) link.problem = null;
      throw e;
    }
  }

  /** A link to a file means nothing outside a session. */
  export function noFiles(event: MouseEvent) {
    const to = (event.target as HTMLElement).closest(".md a")?.getAttribute("href");
    if (!to || /^[a-z][a-z\d+.-]*:/i.test(to)) return;
    event.preventDefault();
    event.stopPropagation();
  }
</script>

<script lang="ts">
  import type { Snippet } from "svelte";
  import Icon from "./Icon.svelte";
  import Menu from "./Menu.svelte";
  import { folderName } from "./text.svelte";
  import { projectName } from "./rules";

  interface Props {
    title: string;
    open: boolean;
    back: () => void;
    tools?: Snippet;
    list: Snippet;
    bar?: Snippet;
    children: Snippet;
  }
  let { title, open, back, tools, list, bar, children }: Props = $props();

  const place = $derived(chosenPlace());
  const all = $derived(places());

  function choose(key: string) {
    view.project = key;
    view.keep("project");
  }
</script>

<div class={["screen", { open }]}>
  <div class="aside">
    <div class="head">
      <h2 class="grow">{title}</h2>
      {@render tools?.()}
    </div>
    {#if place}
      <Menu label={t("Проект: {0} на {1}", folderName(place.dir), place.worker)} title={place.dir} class="acc project">
        {#snippet button()}<Icon name="folder" size={13} /><span class="el">{projectName(place.dir, place.worker, link.workers.values())}</span><Icon name="chevd" size={12} />{/snippet}
        {#snippet children(close)}
          {#each all as p (p.key)}
            <button class={["mi", { on: p.key === place.key }]} onclick={() => (choose(p.key), close())}>
              <span>{folderName(p.dir)}</span><span class="mu sm el">{p.worker}{p.online ? "" : t(", не на связи")}</span>
            </button>
          {/each}
        {/snippet}
      </Menu>
    {/if}
    <div class="list">{@render list()}</div>
  </div>
  <section class="content" aria-label={title}>
    {#if open}
      <div class="bar">
        <button class="ib phone" aria-label={t("Назад к списку")} onclick={back}><Icon name="back" /></button>
        {@render bar?.()}
      </div>
    {/if}
    {@render children()}
  </section>
</div>

<style>
  .screen { grid-area: side / side / main / main; min-width: 0; min-height: 0; display: grid; grid-template: "aside content" minmax(0, 1fr) / 226px minmax(0, 1fr); }
  .aside { grid-area: aside; min-height: 0; display: flex; flex-direction: column; border-right: 1px solid var(--ln); background: var(--bg); }
  .head { height: 34px; flex: none; padding: 0 6px 0 14px; display: flex; align-items: center; gap: 2px; }
  h2 { font-size: 13px; font-weight: 600; }
  .aside :global(.project) { flex: none; margin: 0 8px 2px; justify-content: flex-start; min-width: 0; }
  .list { flex: 1; min-height: 0; overflow: auto; padding: 0 6px 6px; }
  .list :global(h3) { height: 24px; margin-top: 6px; padding: 0 8px; display: flex; align-items: center; font-size: 12px; font-weight: 400; color: var(--mu); }
  .list :global(.item) { width: 100%; min-height: 26px; padding: 0 8px; display: flex; align-items: center; gap: 7px; border-radius: 4px; }
  .list :global(.item:hover) { background: var(--hv); }
  .list :global(.item[aria-current="true"]) { background: var(--acs); font-weight: 500; }
  .list :global(.item > .num) { flex: none; color: var(--mu); font-size: 12px; font-weight: 400; }
  .list :global(.note) { padding: 8px; overflow-wrap: anywhere; }
  .content { grid-area: content; min-width: 0; min-height: 0; display: flex; flex-direction: column; background: var(--sf); }
  .bar { height: auto; min-height: 34px; flex-wrap: wrap; padding-block: 3px; }
  .phone { display: none; }
  .content :global(.body) { flex: 1; min-height: 0; overflow: auto; padding: 16px 24px 24px; }
  .content :global(.column) { max-width: 632px; display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px; }
  .content :global(h1) { font-size: 17px; font-weight: 600; overflow-wrap: anywhere; }
  .content :global(h2) { font-size: 14px; font-weight: 600; }
  .content :global(.frame) { padding: 0; list-style: none; border: 1px solid var(--ln); border-radius: 7px; }
  .content :global(.frame > * + *) { border-top: 1px solid var(--ln); }
  .content :global(.pre) { white-space: pre-wrap; overflow-wrap: anywhere; }
  .content :global(.box) { width: 100%; padding: 7px 10px; border: 1px solid var(--ln); border-radius: 7px; background: var(--sf); resize: vertical; }
  .content :global(.box:focus-visible) { border-color: var(--ac); outline: 0; }
  @media (pointer: coarse) {
    .head { height: 52px; }
    .list :global(.item) { min-height: 44px; }
    .list :global(h3) { font-size: 14px; }
    .content :global(.bar) { min-height: 52px; }
  }
  @media (width < 720px) {
    .screen { grid-area: main; grid-template-areas: "aside"; grid-template-columns: minmax(0, 1fr); }
    .screen.open { grid-template-areas: "content"; }
    .screen.open .aside, .screen:not(.open) .content { display: none; }
    .aside { border: 0; }
    .phone { display: inline-flex; }
    .content :global(.body) { padding: 12px; }
  }
</style>
