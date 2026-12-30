<script lang="ts">
  import { onMount } from "svelte";
  import { pair } from "./api";
  import { link, PAIR } from "./link.svelte";
  import { t } from "./words";

  let code = $state(link.code);
  let error = $state("");
  let busy = $state(false);
  // The camera of a phone opens the link here, and the code lets in only one of the two.
  let choosing = $state(!!link.code && navigator.userAgent.includes("Android"));

  function device() {
    const about = navigator.userAgent;
    const browser = ["Firefox", "Edg", "Chrome", "Safari"].find((name) => about.includes(name))?.replace("Edg", "Edge") ?? t("Браузер");
    const system = ["Android", "iPhone", "iPad", "Mac", "Windows", "Linux"].find((name) => about.includes(name));
    return system ? `${browser}, ${system}` : browser;
  }

  onMount(() => {
    if (link.code && !choosing) enter();
  });

  async function enter(event?: SubmitEvent) {
    event?.preventDefault();
    choosing = false;
    sessionStorage.removeItem(PAIR);
    const text = code.replace(/\s/g, "");
    busy = true;
    error = "";
    try {
      await pair(text, device());
      link.code = "";
    } catch (e) {
      error = (e as Error).message;
      link.code = code = "";
    }
    busy = false;
  }
</script>

<form onsubmit={enter}>
  <h1>{t("Подключить это устройство")}</h1>
  {#if choosing}
    <p class="mu">{t("Код одноразовый: он подключит либо приложение, либо этот браузер.")}</p>
    <a class="btn" href="pairbench://pair?host={encodeURIComponent(location.origin)}&code={link.code}">{t("Открыть в приложении")}</a>
    <button class="btn2">{t("Продолжить в браузере")}</button>
  {:else}
    <p class="mu">{t("Введите PIN. Его показывают «Настройки → Устройства» на уже подключённом устройстве или команда")} <code>pairbench pair</code> {t("на хосте.")}</p>
    {#if link.key && !link.code}<p class="wa" role="status">{t("Хост больше не пускает это устройство.")}</p>{/if}
    <input class="field" aria-label="PIN" autocomplete="one-time-code" inputmode="numeric" placeholder={t("6 цифр")} required bind:value={() => code, (v) => (code = v.replace(/[^\d\s]/g, ""))} />
    {#if error}<p class="er" role="alert">{error}</p>{/if}
    <button class="btn" disabled={busy || !/^\d{6}$/.test(code.replace(/\s/g, ""))}>{busy ? t("Подключаю") : t("Подключить")}</button>
  {/if}
</form>

<style>
  form { max-width: 380px; margin: 20vh auto 0; padding: 0 16px; display: grid; gap: 12px; }
  h1 { font-size: 17px; font-weight: 600; }
  .btn, .btn2 { justify-self: start; }
  a { display: flex; align-items: center; text-decoration: none; }
</style>
