<script lang="ts">
  import { onMount } from "svelte";
  import { askHost } from "./api";
  import SecretForm, { inProjects, rowActions } from "./SecretForm.svelte";
  import { ago } from "./text.svelte";
  import { t, titled } from "./words";
  import type { Vault } from "./wire";

  const together = ["localhost", "127.0.0.1", "[::1]"].includes(location.hostname);

  let vault = $state.raw<Vault | null>(null);
  let error = $state("");
  /** `undefined` while no form is open, `null` for a new secret. */
  let editing = $state<string | null | undefined>(undefined);
  let asked = $state("");
  let count = 0;

  const secrets = $derived(Object.entries(vault?.secrets ?? {}));

  async function load() {
    const mine = ++count;
    try {
      const next = await askHost("vault", null);
      if (mine !== count) return;
      vault = next;
      error = "";
    } catch (e) {
      if (mine === count) error = (e as Error).message;
    }
  }

  async function remove(name: string) {
    asked = "";
    try {
      await askHost("drop", ["secret", name]);
      await load();
    } catch (e) {
      error = (e as Error).message;
    }
  }

  onMount(() => void load());
</script>

<div class="row">
  <span class="grow"></span>
  <button class="btn" disabled={!vault} onclick={() => (editing = null)}>{t("Добавить секрет")}</button>
</div>
{#if together}<p class="wa">{t("Хост и воркер на одной машине: агент может прочитать базу хоста вместе с секретами.")}</p>{/if}
{#if error}<p class="er" role="alert">{error}</p>{/if}
{#if vault}
  {#if secrets.length}
    <ul class="card" aria-label={t("Секреты")}>
      {#each secrets as [name, secret] (name)}
        <li>
          <div class="grow">
            <p class="name">{name}</p>
            <p class="mu sm">
              {secret.give ? t("Выдаётся агенту после разрешения") : secret.sites.length ? t("Хост подставляет в запросы к {0}", secret.sites.join(", ")) : t("Только для MCP-серверов")}. {inProjects(secret.projects)}
            </p>
          </div>
          {@render rowActions(name, asked === name, () => (editing = name), (on) => (asked = on ? name : ""), () => remove(name))}
        </li>
      {/each}
    </ul>
  {:else}
    <p class="mu">{t("Секретов пока нет. Агент попросит нужный сам, или добавьте его заранее.")}</p>
  {/if}
  {#if vault.uses.length}
    <h3>{t("Последние обращения")}</h3>
    <ul class="card" aria-label={t("Последние обращения")}>
      {#each vault.uses as used, n (n)}
        <li>
          <div class="grow">
            <p class="name">{used.secret}</p>
            <p class="mu sm">{used.title === null ? t("Сессия удалена") : titled(used.title)}, {used.by === "agent" ? t("выдан агенту") : used.by === "restart" ? t("воркеру после перезапуска, чтобы скрывать значение") : t("для {0}", used.by)}</p>
          </div>
          <span class="mu sm">{ago(used.time)}</span>
        </li>
      {/each}
    </ul>
  {/if}
{:else if !error}
  <p class="mu">{t("Загрузка…")}</p>
{/if}
{#if editing !== undefined && vault}
  <SecretForm name={editing} {vault} close={() => { editing = undefined; load(); }} />
{/if}

<style>
  .name { font-weight: 500; overflow-wrap: anywhere; }
  li .grow { overflow-wrap: anywhere; }
  li { flex-wrap: nowrap !important; }
</style>
