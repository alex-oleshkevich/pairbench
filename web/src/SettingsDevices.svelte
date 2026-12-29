<script lang="ts">
  import { onMount } from "svelte";
  import { askHost } from "./api";
  import SettingsConnect from "./SettingsConnect.svelte";
  import SettingsRevoke from "./SettingsRevoke.svelte";
  import { ago, since } from "./text.svelte";
  import { language, t } from "./words";
  import type { Key } from "./wire";

  let keys = $state.raw<Key[] | null>(null);
  let error = $state("");
  let adding = $state(false);
  let asked = 0;

  async function load() {
    const mine = ++asked;
    try {
      const all = await askHost("keys", null);
      if (mine !== asked) return;
      keys = all.filter((k) => k.kind === "client");
      error = "";
    } catch (e) {
      if (mine === asked) error = (e as Error).message;
    }
  }

  onMount(() => void load());
</script>

<div class="row"><span class="grow"></span><button class="btn" onclick={() => (adding = true)}>{t("Подключить устройство")}</button></div>
{#if error}<p class="er" role="alert">{error}</p>{/if}
{#if keys?.length}
  <ul class="card" aria-label={t("Устройства")}>
    {#each keys as key (key.id)}
      <li>
        <div class="grow"><p class="el">{key.name}{#if key.own}{" "}<span class="mu">({t("это устройство")})</span>{/if}</p><p class="mu sm">{t("Подключено: {0}", new Date(key.created * 1000).toLocaleString(language, { day: "numeric", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit" }))}</p><p class="mu sm">{ago(key.seen) === t("сейчас") ? t("На связи сейчас") : t("Было на связи: {0}", since(key.seen))}</p></div>
        <SettingsRevoke id={key.id} name={key.name} done={load} />
      </li>
    {/each}
  </ul>
{:else if keys}
  <p class="mu">{t("Других устройств нет")}</p>
{:else if !error}
  <p class="mu">{t("Загружаю")}</p>
{/if}
{#if adding}
  <SettingsConnect kind="client" close={() => { adding = false; load(); }} />
{/if}
