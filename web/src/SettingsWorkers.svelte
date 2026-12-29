<script lang="ts">
  import { askHost } from "./api";
  import { link } from "./link.svelte";
  import SettingsConnect from "./SettingsConnect.svelte";
  import SettingsRevoke from "./SettingsRevoke.svelte";
  import SettingsTrees from "./SettingsTrees.svelte";
  import { ago } from "./text.svelte";
  import { t } from "./words";
  import type { Key } from "./wire";

  let keys = $state.raw<Key[]>([]);
  let error = $state("");
  let adding = $state(false);
  let asked = 0;

  const names = $derived([...new Set([...link.workers.keys(), ...keys.map((k) => k.name)])]);
  const list = $derived(names.map((name) => ({ name, worker: link.workers.get(name), own: keys.filter((k) => k.name === name) })));

  async function load() {
    const mine = ++asked;
    try {
      const all = await askHost("keys", null);
      if (mine !== asked) return;
      keys = all.filter((k) => k.kind === "worker");
      error = "";
    } catch (e) {
      if (mine === asked) error = (e as Error).message;
    }
  }

  const online = $derived([...link.workers.values()].filter((w) => w.online).map((w) => w.name).join("\n"));
  $effect(() => {
    void [online, link.workers.size];
    void load();
  });
</script>

<div class="row"><span class="grow"></span><button class="btn" onclick={() => (adding = true)}>{t("Подключить воркер")}</button></div>
{#if error}<p class="er" role="alert">{error}</p>{/if}
{#each list as { name, worker, own } (name)}
  <section aria-label={name}>
    <div class="card">
      <div class="who">
        <div class="grow">
          <h3 class="el">{name}</h3>
          <p class={["sm", worker?.online ? "mu" : "wa"]}>
            {worker?.online ? t("На связи") : own[0] ? t("Не на связи, был: {0}", ago(own[0].seen)) : t("Не на связи")}
          </p>
          {#if worker?.agents.length}
            <p class="mu sm">{worker.agents.map((a) => `${a.name}: ${a.installed ? t("установлен") : t("не установлен")}`).join(", ")}</p>
          {/if}
        </div>
        {#each own as key (key.id)}<SettingsRevoke id={key.id} {name} done={load} />{/each}
        {#if worker && !worker.online}<SettingsRevoke {name} done={load} />{/if}
      </div>
    </div>
    {#if worker?.online}<SettingsTrees worker={name} />{/if}
  </section>
{:else}
  <p class="mu">{t("Воркеров пока нет.")}</p>
{/each}
{#if adding}
  <SettingsConnect kind="worker" close={() => { adding = false; load(); }} />
{/if}

<style>
  section { display: grid; gap: 8px; grid-template-columns: minmax(0, 1fr); }
  .who { display: flex; flex-wrap: wrap; align-items: center; gap: 6px 8px; }
  .who > .grow { min-width: 160px; }
  section + section { margin-top: 10px; }
</style>
