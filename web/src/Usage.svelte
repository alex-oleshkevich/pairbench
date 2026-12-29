<script lang="ts">
  import { COMPACT, when } from "./Composer.svelte";
  import { link } from "./link.svelte";
  import Menu from "./Menu.svelte";
  import { money } from "./text.svelte";
  import { language, t } from "./words";
  import type { Head } from "./wire";

  interface Props { session: string; meta: Head["meta"]; compacts: boolean }
  let { session, meta, compacts }: Props = $props();

  const usage = $derived(meta.usage);
  const full = $derived(usage.window ? Math.round((usage.context / usage.window) * 100) : null);
  const limits = $derived(link.copy.head?.meta.id === session ? (link.copy.head.limits ?? []) : []);
  const span = (minutes: number) => (minutes === 300 ? t("5 часов") : minutes === 10080 ? t("Неделя") : t("{0} ч", Math.round(minutes / 60)));
  const count = new Intl.NumberFormat(language);

  function time(seconds: number) {
    const [h, m, s] = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60];
    return h ? t("{0} ч {1} мин", h, m) : m ? t("{0} мин {1} с", m, s) : t("{0} с", s);
  }

  let wrong = $state(false);

  function limit(event: SubmitEvent, close: () => void) {
    event.preventDefault();
    const text = String(new FormData(event.currentTarget as HTMLFormElement).get("limit")).trim().replace(",", ".");
    const value = text ? Math.round(Number(text) * 100) / 100 : null;
    wrong = value !== null && !(value >= 0.01);
    if (wrong) return;
    link.to(session, { limit: value });
    close();
  }
</script>

<Menu label={full === null ? t("Расход") : t("Расход, контекст {0} %", full)} title={t("Расход")} class="usage" up>
  {#snippet button()}<span class={{ wa: full !== null && full >= 80 }}>{full === null ? t("Расход") : t("Контекст {0} %", full)}</span>{/snippet}
  {#snippet children(close)}
    <div class="sheet">
      {#if full !== null}
        <div class="line2"><span>{t("Контекст")}</span><span class="mu">{t("{0} из {1}", count.format(usage.context), count.format(usage.window))}</span></div>
        <progress max={usage.window} value={usage.context} aria-label={t("Заполнен контекст")}></progress>
        {#if compacts}<button class="btn2 compact" onclick={() => (link.to(session, COMPACT), close())}>{t("Сжать разговор")}</button><p class="mu sm">{t("Останется пересказ, подробности агент забудет")}</p>{/if}
        <hr />
      {/if}
      {#each limits as limit, n (n)}
        <div>{span(limit.minutes)}: {t("{0} %", Math.round(limit.used))}, <span class="mu">{t("сброс {0}", when(limit.resets, true))}</span></div>
        <progress class={{ spent: limit.full || limit.used >= 100 }} max="100" value={limit.used} aria-label={t("Лимит: {0}", span(limit.minutes))}></progress>
      {/each}
      {#if limits.length}<hr />{/if}
      <div class="line2"><span>{t("Прочитано токенов")}</span><span>{count.format(usage.input)}</span></div>
      <div class="line2 mu"><span>{t("из них из кэша")}</span><span>{count.format(usage.cached)}</span></div>
      <div class="line2"><span>{t("Написано токенов")}</span><span>{count.format(usage.output)}</span></div>
      <hr />
      <div class="line2"><span>{t("Эта сессия")}</span><span>{usage.cost === null ? t("неизвестно") : money(usage.cost)}</span></div>
      {#if usage.estimated}<p class="mu sm">{t("Оценка по ценам API")}</p>{/if}
      {#if usage.unpriced}<p class="mu sm">{usage.cost === null ? t("Цена этой модели неизвестна") : t("Цена части моделей неизвестна, сумма неполная")}</p>{/if}
      {#if meta.last_turn?.seconds}<div class="line2"><span>{t("Последний ход")}</span><span>{time(meta.last_turn.seconds)}</span></div>{/if}
      <hr />
      <form class="row" onsubmit={(e) => limit(e, close)}>
        <label class="grow">{t("Остановить на сумме")}<span class="row"><input class="field" name="limit" aria-invalid={wrong} oninput={() => (wrong = false)} inputmode="decimal" autocomplete="off" placeholder={t("не задано")} value={meta.limit?.toLocaleString(language, { useGrouping: false }) ?? ""} /> $</span></label>
        <button class="btn2">{t("Задать")}</button>
      </form>
      {#if wrong}<p class="er sm" role="alert">{t("Введите сумму не меньше {0}", money(0.01))}</p>{/if}
    </div>
  {/snippet}
</Menu>

<style>
  :global(.usage) { height: 20px; padding: 0 5px; border-radius: 4px; }
  :global(.usage:hover) { background: var(--hv); }
  .sheet { width: min(288px, 100vw - 26px); padding: 7px 8px; display: grid; gap: 4px; font-size: 13px; color: var(--ink); white-space: normal; }
  .line2 { display: flex; justify-content: space-between; gap: 12px; font-variant-numeric: tabular-nums; }
  progress { width: 100%; height: 4px; border: 0; border-radius: 2px; overflow: hidden; background: var(--ln); appearance: none; }
  progress::-webkit-progress-bar { background: var(--ln); }
  progress::-webkit-progress-value { background: var(--ac); }
  progress::-moz-progress-bar { background: var(--ac); }
  .spent::-webkit-progress-value { background: var(--er); }
  .spent::-moz-progress-bar { background: var(--er); }
  hr { margin: 4px 0; border: 0; border-top: 1px solid var(--ln); }
  .field { height: 26px; min-width: 0; flex: 1; }
  form { align-items: flex-end; }
  label { display: grid; gap: 4px; }
  [aria-invalid="true"] { border-color: var(--er); }
  @media (pointer: coarse) {
    :global(.usage) { height: 44px; }
    .field { height: 44px; }
  }
</style>
