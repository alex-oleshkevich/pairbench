<script lang="ts">
  import { notify } from "./notify.svelte";
  import { applyTheme, theme, type Theme } from "./Settings.theme";
  import { language, speak, t } from "./words";

  const THEMES: [Theme, string][] = [["", t("Как в системе")], ["light", t("Светлая")], ["dark", t("Тёмная")]];
  const KEYS = [
    ["Ctrl+K", t("Палитра команд")],
    ["Ctrl+B", t("Список сессий")],
    ["Ctrl+J", t("Рабочая зона")],
    ["Alt+N", t("Новая сессия")],
    ["Enter", t("Отправить")],
    ["Shift+Enter", t("Новая строка")],
    ["Ctrl+Enter", t("Отправить сразу, не дожидаясь конца хода")],
    ["Ctrl+Enter", t("Сохранить замечание к строке")],
    ["↑ ↓", t("Выбор в подсказках, меню и палитре")],
    ["Tab", t("Принять подсказку")],
    ["Esc", t("Закрыть меню, окно или панель, отменить диктовку")],
    ["Shift+Esc", t("Выйти из терминала или эмулятора")],
    ["Ctrl+Shift+C", t("Копировать из терминала")],
    ["Ctrl+Shift+V", t("Вставить в терминал")],
    ["← →", t("Ширина агента, когда выбран разделитель")],
  ];

  let chosen = $state(theme());

  function choose(next: Theme) {
    chosen = next;
    applyTheme(next);
  }
</script>

<div class="card">
  <div>
    <div class="grow about"><b>{t("Тема")}</b><p class="mu sm">{t("Меняется сразу на этом устройстве")}</p></div>
    <div class="seg" role="group" aria-label={t("Тема")}>
      {#each THEMES as [value, name] (value)}
        <button aria-pressed={chosen === value} onclick={() => choose(value)}>{name}</button>
      {/each}
    </div>
  </div>
  <div>
    <div class="grow about"><b>{t("Язык")}</b><p class="mu sm">{t("Страница откроется заново")}</p></div>
    <div class="seg" role="group" aria-label={t("Язык")}>
      <button lang="ru" aria-pressed={language === "ru"} onclick={() => speak("ru")}>{"\u0420\u0443\u0441\u0441\u043a\u0438\u0439"}</button>
      <button lang="en" aria-pressed={language === "en"} onclick={() => speak("en")}>English</button>
    </div>
  </div>
  <div>
    <div class="grow about">
      <b>{t("Уведомления")}</b>
      <p class="mu sm">{t("Когда агент ждёт вас, закончил или упал, а вы смотрите в другое место")}</p>
      {#if !notify.can}
        <p class="er sm">{t("Этот браузер не умеет уведомления.")}</p>
      {:else if notify.permission === "denied"}
        <p class="er sm" role="alert">{t("Браузер запретил уведомления. Разрешите их в настройках сайта.")}</p>
      {/if}
    </div>
    <input type="checkbox" role="switch" aria-label={t("Уведомления")} checked={notify.on} disabled={!notify.can}
      onchange={async (e) => { const box = e.currentTarget; await notify.set(box.checked); box.checked = notify.on; }} />
  </div>
</div>

<h3>{t("Клавиши")}</h3>
<ul class="card">
  {#each KEYS as [key, what] (what)}
    <li class="key"><span class="grow">{what}</span><kbd class="mu">{key}</kbd></li>
  {/each}
</ul>

<style>
  b { font-weight: 500; }
  kbd { font-family: var(--mono); font-size: 12px; }
  .about { flex-basis: 200px; }
  input { width: 16px; height: 16px; accent-color: var(--ac); }
  @media (pointer: coarse) { input { width: 44px; height: 44px; } }
  .card > li.key { min-height: 30px; padding-block: 3px; }
</style>
