<script lang="ts" module>
  import type { Copy, Entry } from "./copy.svelte";

  export interface FeedContext {
    readonly copy: Copy;
    session: string;
    /** What a subagent did, by the call that started it. */
    readonly under: Map<string, Entry[]>;
    /** The notice that only repeats what the card below says. */
    readonly echo: string | null;
    readonly side: string | null;
    /** The names of artifacts by the entry that shows each. */
    readonly cards: Map<string, string>;
  }
</script>

<script lang="ts">
  import { setContext, tick, untrack } from "svelte";
  import { artifacts } from "./artifacts.svelte";
  import { later, planned, unplan, waiting, when } from "./Composer.svelte";
  import Doing from "./Doing.svelte";
  import FeedPart from "./FeedPart.svelte";
  import { cards as cardsOf } from "./handed";
  import { link } from "./link.svelte";
  import RequestCard from "./RequestCard.svelte";
  import { jump } from "./Search.svelte";
  import { sideStart } from "./rules";
  import { clock, money } from "./text.svelte";
  import { said, t } from "./words";

  interface Props { copy: Copy; session: string }
  let { copy, session }: Props = $props();

  /** Only the parts near the screen are drawn. */
  const PART = 30;

  let box: HTMLElement;
  let inner: HTMLElement;
  /** The feed follows the answer only while the person is at its end. */
  let atEnd = $state(true);
  /** A part that is drawn wherever it is, because something in it is to be shown. */
  let wanted = $state(-1);

  const parts = $derived(Math.ceil(copy.entries.length / PART));
  const head = $derived(copy.head);
  const sending = $derived(link.commands.filter((c) => c.message?.session === session));
  const sent = $derived(sending.at(-1)?.id);
  $effect(() => {
    if (sent) untrack(toEnd);
  });

  const under = $derived.by(() => {
    const entries = copy.entries;
    // Who started an item never changes, so a word more in one of them does not count.
    return untrack(() => {
      const seen = new Set<string>();
      const all = new Map<string, Entry[]>();
      for (const entry of entries) {
        const { id, parent } = entry.item;
        seen.add(id);
        if (!parent || !seen.has(parent)) continue;
        const own = all.get(parent);
        if (own) own.push(entry);
        else all.set(parent, [entry]);
      }
      return all;
    });
  });

  const end = $derived(head?.meta.last_end);
  const failed = $derived(!head?.meta.in_turn && !head?.meta.held && !head?.requests.length && typeof end === "object" && end ? end.failed : null);
  const echo = $derived.by(() => {
    const last = copy.entries.at(-1)?.item;
    return failed !== null && last?.kind === "notice" && last.text === failed ? last.id : null;
  });

  const sideAt = $derived(head && link.rows.get(session)?.beside ? sideStart(copy.entries, head.meta.created) : null);
  // A side chat begins with a copy of the conversation, but has no artifacts.
  const cards = $derived.by(() => {
    if (link.rows.get(session)?.beside) return new Map<string, string>();
    const all = copy.entries.map((entry) => ({ entry, handed: entry.handed }));
    return untrack(() => cardsOf(all.map(({ entry, handed }) => ({ id: entry.item.id, handed }))));
  });
  const given = $derived([...cards].join("\n"));
  const online = $derived(link.state === "open");
  $effect(() => {
    void [given, head?.meta.in_turn];
    if (online && session === link.current) untrack(() => void artifacts.load(session));
  });

  const side = $derived(sideAt === null ? null : (copy.entries[sideAt]?.item.id ?? null));

  // svelte-ignore state_referenced_locally
  setContext<FeedContext>("feed", {
    get copy() {
      return copy;
    },
    session,
    get under() {
      return under;
    },
    get echo() {
      return echo;
    },
    get side() {
      return side;
    },
    get cards() {
      return cards;
    },
  });

  function again() {
    const last = copy.entries.findLast((e) => e.item.kind === "user" && !e.item.parent)?.item;
    if (last?.kind !== "user") return;
    const { text, images, context, goal } = last;
    link.to(session, { submit: { prompt: { text, images, context, goal }, when: "next", terminal: null } });
    toEnd();
  }

  const row = $derived(link.rows.get(session));
  const plan = $derived(waiting(session));
  const reset = $derived.by(() => {
    const full = head?.limits?.filter((l) => (l.full || l.used >= 100) && l.resets * 1000 > clock.now) ?? [];
    return full.length ? Math.max(...full.map((l) => l.resets)) + 60 : null;
  });

  const shownAt = (parent: string | undefined) => !!parent && under.has(parent);

  async function show(id: string) {
    const at = copy.entries.findIndex((e) => e.item.id === id);
    if (at < 0) return;
    const { parent } = copy.entries[at]!.item;
    if (shownAt(parent)) {
      await show(parent!);
      // The card draws what is in it only after it has opened.
      await new Promise((done) => setTimeout(done, 50));
    }
    atEnd = false;
    wanted = Math.floor(at / PART);
    await tick();
    const found = box.querySelector<HTMLElement>(`[data-item="${CSS.escape(id)}"]`);
    if (!found) return;
    if (found instanceof HTMLDetailsElement) {
      found.open = true;
      found.querySelector("summary")?.focus({ preventScroll: true });
    } else {
      found.animate([{ outline: "2px solid var(--ac)" }, { outline: "2px solid var(--ac)", offset: 0.7 }, { outline: "2px solid transparent" }], 2500);
    }
    found.scrollIntoView({ block: "start" });
    // The parts around it take their real height only now.
    setTimeout(() => found.scrollIntoView({ block: "start" }), 100);
  }

  $effect(() => {
    const to = jump.to;
    if (to?.session !== session || !copy.entries.some((e) => e.item.id === to.item)) return;
    untrack(() => {
      jump.to = null;
      show(to.item);
    });
  });

  $effect(() => {
    const follow = new ResizeObserver(() => {
      if (atEnd) box.scrollTop = box.scrollHeight;
    });
    follow.observe(inner);
    follow.observe(box);
    return () => follow.disconnect();
  });

  let size = "";

  function scrolled() {
    // The browser scrolls as well when something grows or goes. Only a person leaves the end.
    const now = `${box.scrollHeight} ${box.clientHeight}`;
    const byHand = now === size;
    size = now;
    if (box.scrollHeight - box.scrollTop - box.clientHeight < 40) atEnd = true;
    else if (byHand) atEnd = false;
  }

  function toEnd() {
    atEnd = true;
    box.scrollTop = box.scrollHeight;
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<section class="feed" aria-label={t("Разговор")} tabindex="0" bind:this={box} onscroll={scrolled}>
  <div class="inner" bind:this={inner}>
    {#each { length: parts }, n (n)}
      <FeedPart entries={copy.entries} first={n * PART} count={Math.min(PART, copy.entries.length - n * PART)} last={n === parts - 1} wanted={n === wanted} />
    {/each}
    {#if sideAt !== null && sideAt === copy.entries.length}<p class="side mu sm">{t("Дальше боковой чат")}</p>{/if}
    {#each sending as command (command.id)}
      <div class="me sending">
        {command.message?.text}
        {#if command.message?.files?.length}<span class="mu sm">{command.message.files.join(", ")}</span>{/if}
        <span class="mu sm">{link.state !== "open" ? t("Уйдёт, когда появится связь") : command.accepted ? t("Ждёт воркер {0}", command.worker) : t("Отправляется")}</span>
      </div>
    {/each}
    {#each head?.requests ?? [] as request (request.id)}
      {#key JSON.stringify(request)}<RequestCard {request} {session} />{/key}
    {/each}
    {#if (head?.meta.in_turn || head?.meta.held) && !head.requests.length}
      <p class="mu" role="status">{head.interrupting ? t("Останавливаю") : head.meta.held ? t("Ждёт свободного места на воркере") : said(head.status_line) || t("Работает")}</p>
    {/if}
    {#if failed !== null}
      <section class="ask" data-commands={t("Разговор")} aria-label={t("Ход не закончился")}>
        <strong>{t("Ход не закончился")}</strong>
        <p class="why">{said(failed)}</p>
        {#if plan}<p role="status">{t("Продолжит в {0}", when(plan[0]))}</p>{/if}
        {#if planned.get(session)?.problem}<p class="er" role="alert">{planned.get(session)!.problem}</p>{/if}
        <div class="row">
          {#if plan}
            <button class="btn2" onclick={() => unplan(row!)}>{t("Отменить")}</button>
          {:else if reset && row}
            <button class="btn" onclick={() => later(row!, [reset!, "Continue."])}>{t("Продолжить в {0}", when(reset))}</button>
          {/if}
          <button class={reset || plan ? "btn2" : "btn"} disabled={sending.length > 0} onclick={again}>{t("Повторить")}</button>
        </div>
      </section>
    {/if}
    {#if head?.meta.limit_hit}
      <section class="ask" data-commands={t("Разговор")} aria-label={t("Предел расходов")}>
        <strong>{t("Сессия дошла до предела {0}", money(head.meta.limit!))}</strong>
        <div><button class="btn" onclick={() => link.to(session, { limit: null })}>{t("Продолжить без предела")}</button></div>
      </section>
    {/if}
  </div>
</section>
{#if !atEnd}
  <button class="btn2 end" onclick={toEnd}>{head?.requests.length ? t("Агент ждёт ответа") : t("К концу")}</button>
{/if}
<Doing {copy} {session} {show} />

<style>
  .feed { flex: 1; min-height: 0; overflow: auto; overflow-anchor: auto; }
  .inner { max-width: 860px; margin: 0 auto; padding: 14px 16px; display: flex; flex-direction: column; gap: 10px; }
  .me { align-self: flex-end; max-width: 84%; padding: 7px 10px; border-radius: 7px; background: var(--bg); white-space: pre-wrap; overflow-wrap: anywhere; }
  .sending span { display: block; }
  .side { display: flex; align-items: center; gap: 10px; }
  .side::before, .side::after { content: ""; flex: 1; border-top: 1px solid var(--ln); }
  .why { white-space: pre-wrap; overflow-wrap: anywhere; }
  .end { align-self: center; margin-bottom: 6px; }
</style>
