<script lang="ts">
  import { onMount } from "svelte";
  import { askHost } from "./api";
  import { t } from "./words";
  import { inProjects, rowActions } from "./SecretForm.svelte";
  import ToolForm from "./ToolForm.svelte";
  import type { Vault } from "./wire";

  type Kind = "tool" | "skill";

  let vault = $state.raw<Vault | null>(null);
  let error = $state("");
  let draft = $state.raw<{ kind: Kind; old: string | null } | null>(null);
  let asked = $state("");
  let count = 0;

  const tools = $derived(Object.entries(vault?.tools ?? {}));
  const skills = $derived(Object.entries(vault?.skills ?? {}));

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

  async function remove(kind: Kind, name: string) {
    asked = "";
    try {
      await askHost("drop", [kind, name]);
      await load();
    } catch (e) {
      error = (e as Error).message;
    }
  }

  function about(url: string, values: Record<string, string>) {
    const used = [...new Set([...JSON.stringify(values).matchAll(/\$\{secret:([^}]+)\}/g)].map((m) => m[1]))];
    return `${url ? t("Через хост, {0}", URL.parse(url)?.host ?? url) : t("Команда на хосте")}${used.length ? `, ${t("секрет {0}", used.join(", "))}` : ""}`;
  }

  onMount(() => void load());
</script>

<div class="row">
  <span class="grow"></span>
  <button class="btn" disabled={!vault} onclick={() => (draft = { kind: "tool", old: null })}>{t("Добавить")}</button>
</div>
{#if error}<p class="er" role="alert">{error}</p>{/if}
{#if vault}
  <h3>{t("MCP-серверы")}</h3>
  {#if tools.length}
    <ul class="card" aria-label={t("MCP-серверы")}>
      {#each tools as [name, tool] (name)}
        <li>
          <div class="grow">
            <p class="name">{name}</p>
            <p class="mu sm">{about(tool.url, tool.url ? tool.headers : tool.env)}. {tool.unassigned ? t("Ни в одном проекте") : inProjects(tool.projects)}</p>
          </div>
          {@render rowActions(name, asked === `tool ${name}`, () => (draft = { kind: "tool", old: name }), (on) => (asked = on ? `tool ${name}` : ""), () => remove("tool", name))}
        </li>
      {/each}
    </ul>
  {:else}
    <p class="mu">{t("Серверов пока нет.")}</p>
  {/if}
  <h3>{t("Скиллы")}</h3>
  {#if skills.length}
    <ul class="card" aria-label={t("Скиллы")}>
      {#each skills as [name, skill] (name)}
        <li>
          <div class="grow">
            <p class="name">{name}</p>
            <p class="mu sm">{skill.about.replace(/\.$/, "")}. {inProjects(skill.projects)}</p>
          </div>
          {@render rowActions(name, asked === `skill ${name}`, () => (draft = { kind: "skill", old: name }), (on) => (asked = on ? `skill ${name}` : ""), () => remove("skill", name))}
        </li>
      {/each}
    </ul>
  {:else}
    <p class="mu">{t("Скиллов пока нет.")}</p>
  {/if}
{:else if !error}
  <p class="mu">{t("Загрузка…")}</p>
{/if}

{#if draft && vault}
  <ToolForm {...draft} {vault} saved={() => void load()} close={() => (draft = null)} />
{/if}

<style>
  li { flex-wrap: nowrap !important; }
  li .grow { overflow-wrap: anywhere; }
  .name { font-weight: 500; }
</style>
