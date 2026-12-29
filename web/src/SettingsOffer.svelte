<script lang="ts">
  import { onMount } from "svelte";
  import { askHost } from "./api";
  import { localOnly } from "./rules";
  import { t } from "./words";
  import type { HostQuery } from "./wire";

  interface Props { kind: "client" | "worker" }
  let { kind }: Props = $props();

  let offer = $state.raw<HostQuery["offer"][1] | null>(null);
  let error = $state("");
  let busy = $state(false);
  let copied = $state("");
  let now = $state(Date.now());

  const left = $derived(offer ? Math.max(0, Math.round(offer.until - now / 1000)) : 0);
  const time = $derived(`${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}`);
  const command = $derived(offer ? `pairbench worker --host ${offer.url.replace(/^http/, "ws")} --code ${offer.code}` : "");

  const local = $derived(offer && localOnly(offer.url));
  const commands = $derived(local ? `tailscale serve --bg ${local.port}\n./install.sh -- --name-as ${t("<машина>.<сеть>.ts.net")}` : "");
  let joined = $state("");

  async function get() {
    busy = true;
    error = copied = "";
    try {
      offer = await askHost("offer", kind);
      now = Date.now();
    } catch (e) {
      error = (e as Error).message;
    }
    busy = false;
  }

  async function copy(text: string) {
    try {
      await navigator.clipboard.writeText(text);
      copied = t("Скопировано");
    } catch {
      copied = t("Не скопировалось, выделите вручную");
    }
  }

  onMount(() => {
    get();
    const timer = setInterval(() => (now = Date.now()), 1000);
    let before: Set<string> | null = null;
    async function look() {
      const keys = (await askHost("keys", null)).filter((k) => k.kind === "client");
      const came = before && keys.find((k) => !before!.has(k.id));
      if (came) joined = came.name;
      before ??= new Set(keys.map((k) => k.id));
    }
    const watch = kind === "client" ? setInterval(() => !document.hidden && look(), 3000) : 0;
    if (kind === "client") look();
    return () => {
      clearInterval(timer);
      clearInterval(watch);
    };
  });
</script>

{#if joined}
  <p role="status">{t("Подключено: {0}", joined)}</p>
{:else if offer && left}
  {#if local}
    <p>{t("Хост виден только с этого компьютера. Откройте его для своей сети, например через Tailscale:")}</p>
    <code class="command">{commands}</code>
  {/if}
  {#if kind === "client"}
    {#if local}
      <p class="mu sm">{t("Для браузера на этом компьютере")}</p>
      <p class="pin">{offer.pin.slice(0, 3)} {offer.pin.slice(3)}</p>
    {:else}
      <div class="pair">
        {#if offer.qr}<img src="data:image/svg+xml,{encodeURIComponent(offer.qr)}" alt={t("QR-код для подключения")} width="140" height="140" />{/if}
        <div class="how">
          <p>{t("Наведите камеру телефона на код или введите PIN:")}</p>
          <p class="pin">{offer.pin.slice(0, 3)} {offer.pin.slice(3)}</p>
          <code class="link">{offer.link}</code>
          <button class="btn2" onclick={() => copy(offer!.link)}>{t("Скопировать ссылку")}</button>
        </div>
      </div>
    {/if}
    <p class="mu sm">{t("Код действует ещё {0}, для одного устройства.", time)} <span role="status">{copied}</span></p>
  {:else}
    {#if !local}
      <p>{t("Сначала установите там Pairbench")}</p>
      <code class="command">{command}</code>
    {/if}
    <div class="row wrap">
      <button class="btn" onclick={() => copy(local ? commands : command)}>{t("Скопировать")}</button>
      {#if !local}<span class="mu sm">{t("Код одноразовый, действует ещё {0}.", time)}</span>{/if}
      <span class="mu sm" role="status">{copied}</span>
    </div>
  {/if}
{:else if busy}
  <p class="mu">{t("Получаю код")}</p>
{:else}
  <div class="row wrap">
    <button class="btn" onclick={get}>{t("Получить новый код")}</button>
    {#if !error}<span class="mu sm">{t("Старый код истёк.")}</span>{/if}
  </div>
{/if}
{#if error}<p class="er" role="alert">{error}</p>{/if}

<style>
  .pair { display: flex; flex-wrap: wrap; align-items: center; justify-content: center; gap: 20px; }
  img { padding: 6px; background: #fff; border-radius: 5px; }
  .how { flex: 1; min-width: 220px; display: grid; gap: 8px; justify-items: start; }
  .pin { font-family: var(--mono); font-size: 28px; letter-spacing: 0.08em; white-space: pre; }
  .link { overflow-wrap: anywhere; user-select: all; }
  .command { display: block; white-space: pre-wrap; padding: 12px 14px; border-radius: 7px; background: var(--bg); overflow-wrap: anywhere; user-select: all; }
  .wrap { flex-wrap: wrap; }
</style>
