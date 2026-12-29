<script lang="ts">
  import { onMount } from "svelte";
  import { pair } from "./api";
  import { link } from "./link.svelte";
  import { t } from "./words";

  let code = $state(link.code);
  let error = $state("");
  let busy = $state(false);

  function device() {
    const about = navigator.userAgent;
    const browser = ["Firefox", "Edg", "Chrome", "Safari"].find((name) => about.includes(name))?.replace("Edg", "Edge") ?? t("Браузер");
    const system = ["Android", "iPhone", "iPad", "Mac", "Windows", "Linux"].find((name) => about.includes(name));
    return system ? `${browser}, ${system}` : browser;
  }

  onMount(() => {
    if (link.code) enter();
  });

  async function enter(event?: SubmitEvent) {
    event?.preventDefault();
    const text = code.replace(/\s/g, "");
    busy = true;
    error = "";
    try {
      await pair(text, device());
    } catch (e) {
      error = (e as Error).message;
      link.code = code = "";
    }
    busy = false;
  }
</script>

<form onsubmit={enter}>
  <h1>{t("Подключить это устройство")}</h1>
  <p class="mu">{t("Введите PIN. Его показывают «Настройки → Устройства» на уже подключённом устройстве или команда")} <code>pairbench pair</code> {t("на хосте.")}</p>
  {#if link.key && !link.code}<p class="wa" role="status">{t("Хост больше не пускает это устройство.")}</p>{/if}
  <input class="field" aria-label="PIN" autocomplete="one-time-code" inputmode="numeric" placeholder={t("6 цифр")} required bind:value={() => code, (v) => (code = v.replace(/[^\d\s]/g, ""))} />
  {#if error}<p class="er" role="alert">{error}</p>{/if}
  <button class="btn" disabled={busy || !/^\d{6}$/.test(code.replace(/\s/g, ""))}>{busy ? t("Подключаю") : t("Подключить")}</button>
</form>

<style>
  form { max-width: 380px; margin: 20vh auto 0; padding: 0 16px; display: grid; gap: 12px; }
  h1 { font-size: 17px; font-weight: 600; }
  .btn { justify-self: start; }
</style>
