<script lang="ts">
  import { onMount } from "svelte";
  import { askHost } from "./api";
  import { link } from "./link.svelte";
  import SettingsConnect from "./SettingsConnect.svelte";
  import SettingsRevoke from "./SettingsRevoke.svelte";
  import SettingsTrees from "./SettingsTrees.svelte";
  import { ago } from "./text.svelte";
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

  onMount(() => void load());
</script>

<div class="row"><span class="grow"></span><button class="btn" onclick={() => (adding = true)}>Подключить воркер</button></div>
{#if error}<p class="er" role="alert">{error}</p>{/if}
{#each list as { name, worker, own } (name)}
  <section aria-label={name}>
    <div class="card">
      <div>
        <div class="grow">
          <h3 class="el">{name}</h3>
          <p class={["sm", worker?.online ? "mu" : "wa"]}>
            {worker?.online ? "На связи" : own[0] ? `Не на связи, был: ${ago(own[0].seen)}` : "Не на связи"}
          </p>
          {#if worker?.agents.length}
            <p class="mu sm">{worker.agents.map((a) => `${a.name}: ${a.installed ? "установлен" : "не установлен"}`).join(" · ")}</p>
          {/if}
        </div>
        {#each own as key (key.id)}<SettingsRevoke id={key.id} {name} done={load} />{/each}
      </div>
    </div>
    {#if worker?.online}<SettingsTrees worker={name} />{/if}
  </section>
{:else}
  <p class="mu">Воркеров пока нет.</p>
{/each}
{#if adding}
  <SettingsConnect kind="worker" close={() => { adding = false; load(); }} />
{/if}

<style>
  section { display: grid; gap: 8px; grid-template-columns: minmax(0, 1fr); }
  section + section { margin-top: 10px; }
</style>
