<script lang="ts">
  import { askHost } from "./api";
  import { t } from "./words";

  interface Props { id?: string; name: string; done: () => void }
  let { id, name, done }: Props = $props();

  let asked = $state(false);
  let busy = $state(false);
  let error = $state("");

  async function revoke() {
    busy = true;
    error = "";
    try {
      await (id === undefined ? askHost("forget", name) : askHost("revoke", id));
      done();
    } catch (e) {
      error = (e as Error).message;
      busy = false;
    }
  }
</script>

{#if asked}
  <span class="sm">{id === undefined ? t("Его сессии пропадут из списка здесь и останутся на том компьютере.") : t("Он потеряет доступ.")}</span>
  <button class="btn2 er" disabled={busy} aria-label={id === undefined ? t("Да, убрать {0}", name) : t("Да, отключить {0}", name)} onclick={revoke}>{id === undefined ? t("Да, убрать") : t("Да, отключить")}</button>
  <button class="btn2" {@attach (b) => b.focus()} onclick={() => (asked = false)}>{t("Отмена")}</button>
{:else}
  <button class="btn2" aria-label={id === undefined ? t("Убрать из списка {0}", name) : t("Отключить {0}", name)} onclick={() => (asked = true)}>{id === undefined ? t("Убрать из списка") : t("Отключить")}</button>
{/if}
{#if error}<span class="er sm" role="alert">{error}</span>{/if}
