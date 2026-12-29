<script lang="ts">
  import { onMount } from "svelte";
  import { askHost } from "./api";
  import Icon from "./Icon.svelte";
  import { t } from "./words";
  import ProjectBoxes from "./ProjectBoxes.svelte";
  import { inProjects, rowActions } from "./SecretForm.svelte";
  import type { Vault } from "./wire";

  type Kind = "tool" | "skill";
  interface Pair { id: number; key: string; value: string }
  interface Draft { old: string | null; kind: Kind; name: string; target: string; pairs: Pair[]; about: string; text: string; projects: string[] }

  let vault = $state.raw<Vault | null>(null);
  let error = $state("");
  let draft = $state<Draft | null>(null);
  let wrong = $state("");
  let busy = $state(false);
  let asked = $state("");
  let count = 0;
  let ids = 0;

  const tools = $derived(Object.entries(vault?.tools ?? {}));
  const skills = $derived(Object.entries(vault?.skills ?? {}));
  const secrets = $derived(Object.keys(vault?.secrets ?? {}));
  const web = $derived(/^https?:\/\//i.test(draft?.target.trim() ?? ""));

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

  function edit(kind: Kind, old: string | null) {
    const tool = kind === "tool" && old !== null ? vault!.tools[old] : undefined;
    const skill = kind === "skill" && old !== null ? vault!.skills[old] : undefined;
    const pairs = Object.entries((tool?.url ? tool.headers : tool?.env) ?? {}).map(([key, value]) => ({ id: ++ids, key, value }));
    wrong = "";
    busy = false;
    draft = { old, kind, name: old ?? "", target: tool?.url || tool?.command || "", pairs, about: skill?.about ?? "", text: skill?.text ?? "", projects: [...((tool ?? skill)?.projects ?? [])] };
  }

  function pasted() {
    const d = draft!;
    const found = /^---\r?\n([\s\S]*?)\r?\n---[ \t]*(?:\r?\n|$)/.exec(d.text);
    if (!found) return;
    const field = (key: string) => {
      const at = new RegExp(`^${key}:[ \\t]*(.*(?:\\r?\\n[ \\t]+.*)*)`, "m").exec(found[1]!);
      return at?.[1]!.replace(/^[>|][+-]?/, "").replace(/\s+/g, " ").trim().replace(/^(["'])(.*)\1$/, "$2");
    };
    const name = field("name");
    const about = field("description");
    if (name === undefined && about === undefined) return;
    if (name && d.old === null) d.name = name.replace(/[^A-Za-z0-9_-]+/g, "-");
    if (about) d.about = about;
    d.text = d.text.slice(found[0].length).replace(/^\s*\n/, "");
  }

  async function save(event: SubmitEvent) {
    event.preventDefault();
    const d = draft!;
    const target = d.target.trim();
    const known = d.kind === "tool" ? vault!.tools : vault!.skills;
    if (d.old === null && Object.hasOwn(known, d.name)) return void (wrong = t("Такое имя уже есть."));
    if (d.kind === "tool" && !web && /^\S*:\/\//.test(target)) return void (wrong = t("Адрес начинается с http:// или https://."));
    busy = true;
    wrong = "";
    const projects = $state.snapshot(d.projects);
    try {
      if (d.kind === "skill") await askHost("set_skill", [d.name, { about: d.about.trim(), text: d.text, projects }]);
      else {
        const pairs = Object.fromEntries(d.pairs.filter((p) => p.key.trim()).map((p) => [p.key.trim(), p.value]));
        await askHost("set_tool", [d.name, { url: web ? target : "", command: web ? "" : target, headers: web ? pairs : {}, env: web ? {} : pairs, projects }]);
      }
      if (draft === d) draft = null;
      await load();
    } catch (e) {
      if (draft !== d) return;
      wrong = (e as Error).message;
      busy = false;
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

  const title = $derived(draft?.old === null ? t("Добавить") : draft?.kind === "tool" ? t("Изменить сервер") : t("Изменить скилл"));

  onMount(() => void load());
</script>

<div class="row">
  <span class="grow"></span>
  <button class="btn" disabled={!vault} onclick={() => edit("tool", null)}>{t("Добавить")}</button>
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
            <p class="mu sm">{about(tool.url, tool.url ? tool.headers : tool.env)}. {inProjects(tool.projects)}</p>
          </div>
          {@render rowActions(name, asked === `tool ${name}`, () => edit("tool", name), (on) => (asked = on ? `tool ${name}` : ""), () => remove("tool", name))}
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
          {@render rowActions(name, asked === `skill ${name}`, () => edit("skill", name), (on) => (asked = on ? `skill ${name}` : ""), () => remove("skill", name))}
        </li>
      {/each}
    </ul>
  {:else}
    <p class="mu">{t("Скиллов пока нет.")}</p>
  {/if}
{:else if !error}
  <p class="mu">{t("Загрузка…")}</p>
{/if}

{#if draft}
  <dialog aria-label={title} {@attach (d) => d.showModal()} onclose={() => (draft = null)}>
    <form onsubmit={save}>
      <div class="row">
        <h2 class="grow">{title}</h2>
        <button type="button" class="ib" aria-label={t("Закрыть")} onclick={() => (draft = null)}><Icon name="x" /></button>
      </div>
      {#if draft.old === null}
        <div><span class="seg">
          {#each [["tool", t("MCP-сервер")], ["skill", t("Скилл")]] as const as [kind, label] (kind)}
            <button type="button" aria-pressed={draft.kind === kind} onclick={() => (draft!.kind = kind)}>{label}</button>
          {/each}
        </span></div>
      {/if}
      <label>{t("Название")}
        <input class="field" bind:value={draft.name} readonly={draft.old !== null} required pattern="[A-Za-z0-9_\-]+" title={t("Латинские буквы, цифры, _ и -")} autocomplete="off" spellcheck="false" />
      </label>
      {#if draft.kind === "tool"}
        <label>{t("Адрес или команда запуска")}
          <input class="field code" bind:value={draft.target} required placeholder="https://mcp.sentry.dev/mcp" spellcheck="false" />
        </label>
        <fieldset>
          <legend>{web ? t("Заголовки") : t("Переменные окружения")}</legend>
          {#each draft.pairs as pair, n (pair.id)}
            <div class="pair">
              <input class="field code" aria-label={t("Имя {0}", n + 1)} bind:value={pair.key} placeholder={web ? "Authorization" : "TOKEN"} spellcheck="false" />
              <input class="field code" aria-label={t("Значение {0}", n + 1)} bind:value={pair.value} autocomplete="off" spellcheck="false" />
              {#if secrets.length}
                <select class="field" aria-label={t("Вставить секрет в значение {0}", n + 1)} onchange={(e) => { pair.value += `\${secret:${e.currentTarget.value}}`; e.currentTarget.value = ""; }}>
                  <option value="" disabled selected>{t("Секрет")}</option>
                  {#each secrets as secret (secret)}<option>{secret}</option>{/each}
                </select>
              {/if}
              <button type="button" class="ib" aria-label={t("Убрать строку {0}", n + 1)} onclick={() => draft!.pairs.splice(n, 1)}><Icon name="x" size={14} /></button>
            </div>
          {/each}
          <button type="button" class="btn2" onclick={() => draft!.pairs.push({ id: ++ids, key: "", value: "" })}>{web ? t("Добавить заголовок") : t("Добавить переменную")}</button>
        </fieldset>
      {:else}
        <label>{t("Когда нужен")}
          <input class="field" bind:value={draft.about} required />
        </label>
        <label>{t("Текст")}
          <textarea class="field code" rows="9" bind:value={draft.text} oninput={pasted} required placeholder={t("Можно вставить SKILL.md целиком")} spellcheck="false"></textarea>
        </label>
      {/if}
      <ProjectBoxes chosen={draft.projects} set={(next) => (draft!.projects = next)} />
      {#if wrong}<p class="er" role="alert">{wrong}</p>{/if}
      <div><button class="btn" disabled={busy}>{draft.old === null ? t("Добавить") : t("Сохранить")}</button></div>
    </form>
  </dialog>
{/if}

<style>
  li { flex-wrap: nowrap !important; }
  li .grow { overflow-wrap: anywhere; }
  .name { font-weight: 500; }
  dialog { width: min(560px, 100vw - 24px); }
  form { display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px; }
  h2 { font-size: 17px; font-weight: 600; }
  label { display: grid; gap: 4px; font-size: 12px; font-weight: 500; }
  label .field { font-size: 13px; font-weight: 400; }
  .code { font-family: var(--mono); }
  textarea.field { height: auto; padding: 6px 9px; resize: vertical; }
  fieldset { border: 0; padding: 0; min-width: 0; display: grid; gap: 6px; justify-items: start; }
  legend { padding: 0 0 4px; font-weight: 500; }
  .pair { width: 100%; display: flex; align-items: center; gap: 6px; }
  .pair input { flex: 1; min-width: 0; }
  .pair input:first-child { flex: .6; }
  select { width: auto; }
  @media (pointer: coarse) { label .field { font-size: 16px; } }
  @media (width < 500px) {
    .pair { flex-wrap: wrap; }
    .pair input:first-child, .pair input:nth-child(2) { flex: 1 1 100%; }
    .pair .ib { margin-left: auto; }
  }
</style>
