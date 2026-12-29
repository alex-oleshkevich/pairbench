<script lang="ts">
  import { notify } from "./notify.svelte";
  import { applyTheme, theme, type Theme } from "./Settings.theme";

  const THEMES: [Theme, string][] = [["", "Как в системе"], ["light", "Светлая"], ["dark", "Тёмная"]];
  const KEYS = [
    ["Ctrl+K", "Палитра команд"],
    ["Ctrl+B", "Список сессий"],
    ["Ctrl+J", "Рабочая зона"],
    ["Alt+N", "Новая сессия"],
    ["Ctrl+Enter", "Отправить сразу"],
  ];

  let chosen = $state(theme());

  function choose(next: Theme) {
    chosen = next;
    applyTheme(next);
  }
</script>

<div class="card">
  <div>
    <div class="grow about"><b>Тема</b><p class="mu sm">Меняется сразу на этом устройстве</p></div>
    <div class="seg" role="group" aria-label="Тема">
      {#each THEMES as [value, name] (value)}
        <button aria-pressed={chosen === value} onclick={() => choose(value)}>{name}</button>
      {/each}
    </div>
  </div>
  <div>
    <div class="grow about">
      <b>Уведомления</b>
      <p class="mu sm">Когда агент ждёт вас, закончил или упал, а вы смотрите в другое место</p>
      {#if !notify.can}
        <p class="er sm">Этот браузер не умеет уведомления.</p>
      {:else if notify.permission === "denied"}
        <p class="er sm" role="alert">Браузер запретил уведомления. Разрешите их в настройках сайта.</p>
      {/if}
    </div>
    <input type="checkbox" role="switch" aria-label="Уведомления" checked={notify.on} disabled={!notify.can}
      onchange={async (e) => { const box = e.currentTarget; await notify.set(box.checked); box.checked = notify.on; }} />
  </div>
</div>

<h3>Клавиши</h3>
<ul class="card">
  {#each KEYS as [key, what] (key)}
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
