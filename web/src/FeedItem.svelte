<script lang="ts">
  import { getContext } from "svelte";
  import ArtifactCard from "./ArtifactCard.svelte";
  import { carried, names } from "./attach";
  import type { FeedContext } from "./Feed.svelte";
  import FeedItem from "./FeedItem.svelte";
  import Icon from "./Icon.svelte";
  import { link } from "./link.svelte";
  import { findings, named, refusal, reply, review, stopped, written } from "./rules";
  import Markdown from "./Markdown.svelte";
  import Menu from "./Menu.svelte";
  import Shown, { shownPage } from "./Shown.svelte";
  import { view } from "./view.svelte";
  import { money, many } from "./text.svelte";
  import type { Item } from "./wire";
  import { plain, said, t } from "./words";

  interface Props { item: Item }
  let { item }: Props = $props();

  const SECRET = /@secret:([A-Za-z0-9_-]+)/;
  const TOOL = { running: t("идёт"), done: "", failed: t("ошибка"), declined: t("отклонено"), stopped: t("остановлено") };

  const handoff = $derived(item.id.startsWith("handoff-") && item.kind === "notice" ? item.text.split(" handed over to ") : null);

  const LEVEL: Record<string, string> = { high: t("серьёзно"), medium: t("средне"), low: t("мелочь") };
  const RECAP = "What the main session is about:";

  const status = $derived(item.kind !== "tool" ? "done" : stopped(item) ? "stopped" : item.status);
  const output = $derived(item.kind === "tool" && !(status !== "done" && refusal(item.output ?? "")) ? item.output : "");
  const answer = $derived(item.kind === "tool" ? reply(item) : null);
  const auto = $derived(item.kind === "user" ? written(item.text) : null);
  const found = $derived(item.kind === "assistant" ? review(item.text) : null);
  const spent = $derived(item.kind === "notice" ? /^Stopped, because this session has reached its limit of \$([\d.]+)$/.exec(item.text) : null);

  const feed = getContext<FeedContext>("feed");
  const known = $derived(feed.copy.head?.meta.snapshots?.[item.id]);
  const under = $derived(feed.under.get(item.id) ?? []);
  let open = $state(false);
  const page = $derived(shownPage(item));
  // Claude tells the answers only in the text of the result, as "question"="answer".
  const asked = $derived(item.kind === "tool" && item.name === "AskUserQuestion" ? [...(item.output ?? "").matchAll(/"([^"]*)"="([^"]*)"/g)] : null);

  const attached = $derived(item.kind === "user" ? names(item.images, item.context) : []);

  let whole = $state(false);
  const short = $derived.by(() => {
    if (item.kind !== "user") return "";
    const lines = item.text.split("\n");
    if (item.text.length <= 4000 && lines.length <= 40) return item.text;
    return `${lines.slice(0, 20).join("\n").slice(0, 2000)}…`;
  });

  function goto(place: string) {
    const [, path, line] = /^(.*?)(?::(\d+)(?:-\d+)?)?$/.exec(place)!;
    view.openFile(path!, line ? Number(line) : undefined);
  }

  function fix(list: NonNullable<ReturnType<typeof findings>>) {
    const lines = list.map((f) => `- ${f.place}: ${f.title}${f.fix ? `\n  ${f.fix}` : ""}`);
    view.insert = { session: feed.session, text: plain([t("Исправь замечания ревью:"), ...lines].join("\n")) };
    view.part = "agent";
  }

  function rewrite(files: boolean) {
    if (item.kind !== "user") return;
    view.rewrite = { session: feed.session, item: item.id, files, text: item.text, attached: carried(item.images, item.context) };
    view.part = "agent";
  }
</script>

{#if item.kind === "user" && item.text === "/compact"}
  <p class="item mu sm" data-item={item.id}>{t("Сжатие разговора")}</p>
{:else if item.kind === "user" && item.text === "Keep working on the goal"}
  <p class="item mu sm" data-item={item.id}>{t("Продолжает работу над целью")}</p>
{:else if auto?.more}
  <details class="item mu sm" data-item={item.id}>
    <summary>{said(auto.line)}</summary>
    <div class="text">{item.kind === "user" ? item.text : ""}</div>
  </details>
{:else if auto}
  <p class="item mu sm" data-item={item.id}>{said(auto.line)}</p>
{:else if item.kind === "user"}
  <div class="item me" data-item={item.id}>
    <div class="text">{#each named(whole ? item.text : short, link.rows).split(SECRET) as part, n (n)}{#if n % 2}<span class="key" title={t("Значение в хранилище секретов")}><Icon name="lock" size={12} />{part}</span>{:else}{part}{/if}{/each}</div>{#if short !== item.text}<button class="acc sm" aria-expanded={whole} onclick={() => (whole = !whole)}>{whole ? t("Свернуть") : t("Показать полностью")}</button>{/if}{#if attached.length}<span class="attached mu sm">{#each attached as name, n (n)}<span><Icon name="clip" size={12} />{plain(name)}</span>{/each}</span>{/if}
    <span class="again">
      <Menu label={t("Изменить сообщение")} class="ib">
        {#snippet button()}<Icon name="edit" size={14} />{/snippet}
        {#snippet children(close)}
          <button class="mi" onclick={() => (close(), rewrite(false))}>{t("Изменить сообщение")}</button>
          {#if known}<button class="mi" onclick={() => (close(), rewrite(true))}>{t("Изменить и вернуть файлы")}</button>{/if}
          <button class="mi" onclick={() => (close(), navigator.clipboard?.writeText(item.kind === "user" ? item.text : ""))}>{t("Копировать")}</button>
        {/snippet}
      </Menu>
    </span>
  </div>
{:else if found}
  <div class="item review" data-item={item.id}>
    {#if found.before.trim()}<Markdown text={found.before} />{/if}
    <ul>
      {#each found.list as f, n (n)}
        <li>
          <button class="acc" onclick={() => goto(f.place)}>{plain(f.place)}</button>
          <span class="sm {f.level}">{LEVEL[f.level] ?? plain(f.level)}</span>
          <div class="text">{plain(f.title)}</div>
          {#if f.fix}<div class="text mu">{plain(f.fix)}</div>{/if}
        </li>
      {/each}
    </ul>
    {#if found.complete && found.list.length}<div><button class="btn2" onclick={() => fix(found.list)}>{t("Починить")}</button></div>{/if}
    {#if found.after.trim()}<Markdown text={found.after} />{/if}
  </div>
{:else if item.kind === "assistant"}
  {#if item.text}<div class="item" data-item={item.id}><Markdown text={item.text} /></div>{/if}
{:else if item.kind === "thought"}
  {#if item.text}
    <details class="item mu">
      <summary>{t("Рассуждения")}</summary>
      <div class="text">{item.text}</div>
    </details>
  {/if}
{:else if page}
  <Shown {...page} />
{:else if feed.cards.has(item.id)}
  <ArtifactCard id={item.id} name={feed.cards.get(item.id)!} session={feed.session} />
{:else if asked}
  {#if item.kind === "tool" && item.status !== "running"}
    <p class="item mu sm" data-item={item.id}>{#each asked as [, question, answer], n (n)}<span class="qa">{question} <b>{answer}</b></span>{:else}{t("Вопрос остался без ответа")}{/each}</p>
  {/if}
{:else if item.kind === "tool" && item.name === "ExitPlanMode" && item.input?.plan}
  <details class="item tool" data-item={item.id}>
    <summary class="row"><span class="grow">{t("План")}</span><span class="sm {status}">{status === "declined" ? t("отклонён") : status === "stopped" ? t("остановлен") : TOOL[status]}</span></summary>
    <div class="under"><Markdown text={item.input.plan} /></div>
  </details>
  {#if answer}<div class="item me"><div class="text">{answer}</div></div>{/if}
{:else if item.kind === "tool" && (item.tool === "agent" || under.length)}
  <details class="item tool" data-item={item.id} bind:open>
    <summary class="row">
      <span class="mu">{t("Субагент")}</span>
      <span class="grow el">{item.title}</span>
      {#if under.length}<span class="mu sm">{many(under.length, "запись", "записи", "записей")}</span>{/if}
      <span class="sm {status}">{status === "done" ? t("готово") : TOOL[status]}</span>
    </summary>
    {#if open}
      <div class="under">
        {#each under as child (child.item.id)}<FeedItem item={child.item} />{/each}
        {#if item.output}<Markdown text={item.output} />{/if}
        {#if !under.length && !item.output}<p class="mu sm">{t("Пока ничего не видно.")}</p>{/if}
      </div>
    {/if}
  </details>
{:else if item.kind === "tool"}
  <details class="item tool">
    <summary class="row">
      <span class="mu">{item.name}</span>
      <code class="grow el">{item.title}</code>
      <span class="sm {status}">{TOOL[status]}</span>
    </summary>
    {#if item.diff}<pre>{item.diff}</pre>{/if}
    {#if output}<pre>{output}</pre>{/if}
  </details>
  {#if answer}<div class="item me"><div class="text">{answer}</div></div>{/if}
{:else if handoff}
  <div class="item handoff mu sm"><span>{t("{0} передал разговор {1}", handoff[0]!, handoff[1]!)}</span></div>
{:else if item.text.startsWith(RECAP)}
  <details class="item mu sm">
    <summary>{t("Агент получил пересказ основной сессии")}</summary>
    <div class="text">{item.text.slice(RECAP.length).trim()}</div>
  </details>
{:else}
  <p class="item sm {item.level}">{spent ? t("Остановлено: сессия дошла до предела {0}", money(Number(spent[1]))) : said(item.text)}</p>
{/if}

<style>
  .me { align-self: flex-end; max-width: 84%; padding: 7px 10px; border-radius: 7px; background: var(--bg); }
  .me { position: relative; justify-self: end; }
  .key { display: inline-flex; vertical-align: middle; align-items: center; gap: 4px; padding: 0 5px; border: 1px solid var(--ln); border-radius: 4px; background: var(--sf); font-family: var(--mono); font-size: 12px; overflow-wrap: anywhere; }
  .again { position: absolute; right: 100%; top: 2px; padding-right: 4px; opacity: 0; white-space: normal; }
  .me:hover .again, .again:focus-within { opacity: 1; }
  @media (hover: none) { .again { opacity: .6; } }
  .review { display: grid; gap: 8px; }
  .review > :global(*) { min-width: 0; }
  .review ul { display: grid; gap: 8px; list-style: none; padding: 0; }
  .review li { border: 1px solid var(--ln); border-radius: 7px; padding: 6px 10px; overflow-wrap: anywhere; }
  .review li button { text-align: start; margin-right: 8px; }
  .high { color: var(--er); }
  .medium { color: var(--wa); }
  .low { color: var(--mu); }
  .attached { display: flex; flex-wrap: wrap; gap: 4px 10px; white-space: normal; }
  .attached span { display: inline-flex; align-items: center; gap: 4px; }
  .text { white-space: pre-wrap; overflow-wrap: anywhere; }
  .qa { display: block; overflow-wrap: anywhere; }
  .qa b { font-weight: 600; color: var(--ink); }
  .tool { border: 1px solid var(--ln); border-radius: 7px; }
  .tool summary { padding: 4px 10px; cursor: pointer; }
  .under { padding: 8px 10px; display: grid; gap: 6px; border-top: 1px solid var(--ln); }
  .under > :global(*) { min-width: 0; }
  @media (pointer: coarse) { summary, .review li button { min-height: 44px; } }
  pre { max-height: 320px; overflow: auto; padding: 8px 10px; border-top: 1px solid var(--ln); white-space: pre-wrap; overflow-wrap: anywhere; }
  .failed, .error { color: var(--er); }
  .declined, .stopped, .warning { color: var(--wa); }
  .running, .info { color: var(--mu); }
  .handoff { display: flex; align-items: center; gap: 10px; }
  .handoff::before, .handoff::after { content: ""; flex: 1; border-top: 1px solid var(--ln); }
</style>
