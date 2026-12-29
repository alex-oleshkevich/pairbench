<script lang="ts">
  import { askHost } from "./api";
  import { t } from "./words";

  interface Props { id: string; name: string; done: () => void }
  let { id, name, done }: Props = $props();

  let asked = $state(false);
  let busy = $state(false);
  let error = $state("");

  async function revoke() {
    busy = true;
    error = "";
    try {
      await askHost("revoke", id);
      done();
    } catch (e) {
      error = (e as Error).message;
      busy = false;
    }
  }
</script>

{#if asked}
  <span class="sm">{t("Он потеряет доступ.")}</span>
  <button class="btn2 er" disabled={busy} aria-label={t("Да, отключить {0}", name)} onclick={revoke}>{t("Да, отключить")}</button>
  <button class="btn2" {@attach (b) => b.focus()} onclick={() => (asked = false)}>{t("Отмена")}</button>
{:else}
  <button class="btn2" aria-label={t("Отключить {0}", name)} onclick={() => (asked = true)}>{t("Отключить")}</button>
{/if}
{#if error}<span class="er sm" role="alert">{error}</span>{/if}
