<script lang="ts">
  import Icon from "./Icon.svelte";
  import { t } from "./words";
  import SettingsOffer from "./SettingsOffer.svelte";

  interface Props { kind: "client" | "worker"; close: () => void }
  let { kind, close }: Props = $props();

  const title = $derived(kind === "client" ? t("Подключить устройство") : t("Подключить воркер"));
</script>

<dialog aria-label={title} {@attach (d) => d.showModal()} onclose={close}>
  <div class="row">
    <h2 class="grow">{title}</h2>
    <button class="ib" aria-label={t("Закрыть")} onclick={(e) => e.currentTarget.closest("dialog")!.close()}><Icon name="x" /></button>
  </div>
  {#if kind === "worker"}<p>{t("Выполните на машине, где будут работать агенты:")}</p>{/if}
  <SettingsOffer {kind} />
</dialog>

<style>
  dialog { width: min(560px, 100vw - 24px); }
  dialog[open] { display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px; }
  h2 { font-size: 17px; font-weight: 600; }
</style>
