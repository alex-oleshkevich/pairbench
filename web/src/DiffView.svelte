<script lang="ts" module>
  export interface Note { id: string; path: string; key: string; from: number; to: number; code: string; text: string }
  export interface Draft { path: string; start: string; end: string; text: string }

  export const lineHeight = () => (matchMedia("(pointer: coarse)").matches ? 28 : 19);
  export const place = (note: { from: number; to: number }) => (note.from === note.to ? `${note.from}` : `${note.from}-${note.to}`);
</script>

<script lang="ts">
  import { SvelteSet } from "svelte/reactivity";
  import { fold, keyOf, pairs, type DiffFile, type Line, type Pair, type Shown } from "./DiffParse";
  import DiffPart from "./DiffPart.svelte";
  import Icon from "./Icon.svelte";
  import { many, t } from "./words";

  interface Props {
    file: DiffFile;
    split: boolean;
    notes: Note[];
    draft: Draft | null;
    add: (note: Omit<Note, "id">) => void;
    drop: (id: string) => void;
  }
  let { file, split, notes, draft = $bindable(), add, drop }: Props = $props();

  const PART = 100;
  const open = new SvelteSet<string>();

  const at = $derived(new Map(file.lines.map((line, i) => [keyOf(line), i])));
  const under = $derived(
    notes.reduce((map, n) => (at.has(n.key) ? map.set(n.key, [...(map.get(n.key) ?? []), n]) : map), new Map<string, Note[]>()),
  );
  const lost = $derived(notes.filter((n) => !at.has(n.key)));
  const mine = $derived(draft?.path === file.path ? draft : null);
  const range = $derived.by(() => {
    if (!mine) return null;
    const [a, b] = [at.get(mine.start), at.get(mine.end)];
    return a === undefined || b === undefined ? null : { from: Math.min(a, b), to: Math.max(a, b) };
  });
  const editorAt = $derived(range ? keyOf(file.lines[range.to]!) : null);
  const shown = $derived(fold(file.lines, open, (line) => under.has(keyOf(line)) || keyOf(line) === editorAt));
  const rows = $derived<(Shown | Pair)[]>(split ? pairs(file.lines, shown) : shown);
  const parts = $derived(Array.from({ length: Math.ceil(rows.length / PART) }, (_, i) => rows.slice(i * PART, (i + 1) * PART)));
  const widest = $derived(file.lines.reduce((most, l) => Math.max(most, l.text.length + 3 * (l.text.split("\t").length - 1)), 0));
  const tall = lineHeight();

  function chosen(i: number, event: MouseEvent) {
    const key = keyOf(file.lines[i]!);
    draft = event.shiftKey && mine ? { ...mine, end: key } : { path: file.path, start: key, end: key, text: mine?.start === key ? mine.text : "" };
  }

  const picked = (i: number) => (range && i >= range.from && i <= range.to ? "picked" : "");

  function save() {
    if (!mine || !range || !mine.text.trim()) return;
    const lines = file.lines.slice(range.from, range.to + 1).filter((l) => l.kind !== "@");
    const current = lines.some((l) => l.new);
    const numbers = lines.map((l) => (current ? l.new : l.old)).filter(Boolean);
    const code = lines.map((l) => (l.kind === " " ? " " : l.kind) + l.text).join("\n");
    add({ path: file.path, key: keyOf(file.lines[range.to]!), from: numbers[0]!, to: numbers.at(-1)!, code, text: mine.text.trim() });
    draft = null;
  }

  const focus = (box: HTMLElement) => box.focus({ preventScroll: false });

  function typed(event: KeyboardEvent) {
    if (event.key === "Escape") draft = null;
    else if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) save();
    else return;
    event.preventDefault();
  }
</script>

{#snippet number(i: number, line: Line, value: number)}
  <button class="no" aria-label={t("Замечание к строке {0}", value)} onclick={(e) => chosen(i, e)}>{value || ""}</button>
{/snippet}

{#snippet code(line: Line)}
  <span class="text">{line.text}{#if line.noeol}<span class="mu" title={t("Нет перевода строки в конце файла")}> ⊘</span>{/if}</span>
{/snippet}

{#snippet card(note: Note)}
  <div class="card">
    <div class="grow">
      <div class="mu sm">{t("Вы, строка {0}", place(note))}</div>
      <div class="said">{note.text}</div>
    </div>
    <button class="ib" aria-label={t("Удалить замечание")} onclick={() => drop(note.id)}><Icon name="x" size={14} /></button>
  </div>
{/snippet}

{#snippet below(i: number)}
  {const key = $derived(keyOf(file.lines[i]!))}
  {#each under.get(key) ?? [] as note (note.id)}{@render card(note)}{/each}
  {#if mine && key === editorAt}
    <div class="card editor">
      <textarea rows="2" {@attach focus} aria-label={t("Замечание")} placeholder={t("Что здесь не так?")} bind:value={draft!.text} onkeydown={typed}></textarea>
      <div class="row">
        <span class="grow"></span>
        <button class="btn2" onclick={() => (draft = null)}>{t("Отмена")}</button>
        <button class="btn2" disabled={!mine.text.trim()} onclick={save}>{t("Оставить замечание")}</button>
      </div>
    </div>
  {/if}
{/snippet}

<div class={["diff", { split }]} style:--widest="{widest}ch">
  {#each lost as note (note.id)}{@render card(note)}{/each}
  {#if file.from}<p class="about">{t("Переименован из {0}", file.from)}</p>{/if}
  {#if file.binary}
    <p class="about">{t("Двоичный файл, изменения не показать.")}</p>
  {:else if !file.lines.length}
    <p class="about">{file.status === "added" ? t("Пустой новый файл.") : file.status === "deleted" ? t("Пустой файл удалён.") : t("Содержимое не изменилось.")}</p>
  {/if}
  {#each parts as part, p (p)}
    <DiffPart guess={part.length * tall} force={under.size > 0 && part.some((r) => "at" in r && under.has(keyOf(file.lines[r.at]!)))}>
      {#each part as row, r (r)}
        {#if "from" in row}
          <button class="gap" onclick={() => open.add(keyOf(file.lines[row.from - 3]!))}>{t("Показать {0}", many(row.to - row.from, "строку", "строки", "строк"))}</button>
        {:else if "at" in row}
          {const line = $derived(file.lines[row.at]!)}
          {#if line.kind === "@"}
            <div class="hunk">{line.text}</div>
          {:else}
            <div class="src {line.kind === '+' ? 'add' : line.kind === '-' ? 'del' : ''} {picked(row.at)}">
              {@render number(row.at, line, line.new || line.old)}<span class="sign">{line.kind}</span>{@render code(line)}
            </div>
            {@render below(row.at)}
          {/if}
        {:else if row.left !== null && file.lines[row.left]!.kind === "@"}
          <div class="hunk">{file.lines[row.left]!.text}</div>
        {:else}
          <div class="pair">
            {#each [row.left, row.right] as i, side (side)}
              {#if i === null}
                <div class="half none"></div>
              {:else}
                {const line = $derived(file.lines[i]!)}
                <div class="half {line.kind === '+' ? 'add' : line.kind === '-' ? 'del' : ''} {picked(i)}">
                  {@render number(i, line, side ? line.new : line.old)}{@render code(line)}
                </div>
              {/if}
            {/each}
          </div>
          {#if row.left !== null}{@render below(row.left)}{/if}
          {#if row.right !== null && row.right !== row.left}{@render below(row.right)}{/if}
        {/if}
      {/each}
    </DiffPart>
  {/each}
</div>

<style>
  .diff { min-width: calc(var(--widest) + 80px); padding: 6px 0; font: 12px/19px var(--mono); tab-size: 4; }
  .diff.split { min-width: 0; }
  .src, .half { display: flex; gap: 8px; padding: 0 10px 0 0; }
  .add { background: var(--add); }
  .add .text, .add .sign { color: var(--addi); }
  .del { background: var(--del); }
  .del .text, .del .sign { color: var(--deli); }
  .picked { box-shadow: inset 2px 0 0 var(--ac); background: var(--acs); }
  .no { flex: none; width: 44px; padding-right: 2px; text-align: end; color: var(--mu); font: inherit; user-select: none; }
  .no:hover { color: var(--ac); background: var(--hv); }
  .sign { flex: none; width: 1ch; white-space: pre; user-select: none; }
  .text { white-space: pre; }
  .pair { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); }
  .half + .half { border-left: 1px solid var(--ln); }
  .half .text { min-width: 0; white-space: pre-wrap; overflow-wrap: anywhere; }
  .half .no { width: 34px; }
  .none { background: var(--bg); }
  .gap, .hunk { display: block; width: 100%; padding: 0 10px 0 52px; background: var(--bg); color: var(--mu); white-space: pre; }
  .gap { font: 12px/24px inherit; }
  .gap:hover { color: var(--ac); }
  .about { padding: 6px 12px; font: 13px/1.5 system-ui, sans-serif; color: var(--mu); }
  .card { position: sticky; left: 46px; width: calc(100cqw - 56px); margin: 6px 0 6px 46px; padding: 8px 10px; display: flex; align-items: center; gap: 8px; border: 1px solid var(--ln); border-radius: 7px; background: var(--sf); font: 13px/1.5 "IBM Plex Sans", system-ui, sans-serif; }
  .said { white-space: pre-wrap; overflow-wrap: anywhere; }
  .editor { display: grid; }
  textarea { width: 100%; border: 0; outline: 0; background: none; resize: vertical; }
  .editor:focus-within { border-color: var(--ac); }
  @media (pointer: coarse) {
    .diff { line-height: 28px; }
    .gap { line-height: 44px; }
    .half .no { width: 44px; }
  }
</style>
