<script lang="ts">
  import { askHost } from "./api";
  import { t } from "./words";

  interface Props { id?: string; keys?: string[]; name: string; done: () => void }
  let { id, keys, name, done }: Props = $props();

  let asked = $state(false);
  let busy = $state(false);
  let error = $state("");

  async function revoke() {
    busy = true;
    error = "";
    try {
      if (id !== undefined) await askHost("revoke", id);
      else await forget();
      done();
    } catch (e) {
      error = (e as Error).message;
      busy = false;
    }
  }

  async function forget() {
    for (const key of keys ?? []) await askHost("revoke", key);
    for (let left = 10; ; left--) {
      try {
        await askHost("forget", name);
        return;
      } catch (e) {
        if (!left) throw e;
        await new Promise((again) => setTimeout(again, 500));
      }
    }
  }
</script>

{#if asked}
  <span class="sm">{id === undefined ? t("Доступ будет закрыт, его сессии пропадут из списка") : t("Он потеряет доступ.")}</span>
  <button class="btn2 er" disabled={busy} aria-label={id === undefined ? t("Да, убрать {0}", name) : t("Да, отключить {0}", name)} onclick={revoke}>{id === undefined ? t("Да, убрать") : t("Да, отключить")}</button>
  <button class="btn2" {@attach (b) => b.focus()} onclick={() => (asked = false)}>{t("Отмена")}</button>
{:else}
  <button class="btn2" aria-label={id === undefined ? t("Убрать {0}", name) : t("Отключить {0}", name)} onclick={() => (asked = true)}>{id === undefined ? t("Убрать") : t("Отключить")}</button>
{/if}
{#if error}<span class="er sm" role="alert">{error}</span>{/if}
