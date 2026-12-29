<script lang="ts">
  import { askHost } from "./api";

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
  <span class="sm">Он потеряет доступ.</span>
  <button class="btn2 er" disabled={busy} aria-label="Да, отключить {name}" onclick={revoke}>Да, отключить</button>
  <button class="btn2" {@attach (b) => b.focus()} onclick={() => (asked = false)}>Отмена</button>
{:else}
  <button class="btn2" aria-label="Отключить {name}" onclick={() => (asked = true)}>Отключить</button>
{/if}
{#if error}<span class="er sm" role="alert">{error}</span>{/if}
