<script lang="ts">
  import { another, canReplace, change, heldIn, how, type Held } from "./held.svelte";
  import Icon from "./Icon.svelte";
  import { mentioned, renamed } from "./keys";
  import Menu from "./Menu.svelte";
  import { t } from "./words";

  interface Props { owner: string; text: string; project: string; write: (text: string) => void }
  let { owner, text, project, write }: Props = $props();

  const keys = $derived(heldIn(owner, text));
  let error = $state("");

  const reader = ({ secret }: Held) => (secret.give ? t("агент увидит, если разрешите") : secret.sites.length ? t("только для {0}", secret.sites.join(", ")) : t("только для MCP-серверов"));

  function put(key: Held, by: string) {
    write(renamed(text, key.name, by));
    change(owner, key.name, null);
  }

  async function settle(work: Promise<unknown>) {
    error = "";
    await work.catch((e) => (error = (e as Error).message));
  }

  const rename = (key: Held) => settle(another(owner, key.name).then((next) => write(renamed(text, key.name, mentioned(next)))));
</script>

{#if keys.length}
  <div class="keys">
    {#each keys as key (key.name)}
      <span class={["key sm", { wa: key.taken }]}>
        <Menu label={t("Секрет {0}: {1}", key.name, reader(key))} class="acc" up>
          {#snippet button()}<Icon name="lock" size={12} /><span class="el name">{key.name}</span><span class="el mu">{key.saved ? t("уже сохранён") : key.replace ? t("{0}, заменит старый", reader(key)) : reader(key)}</span><Icon name="chevd" size={12} />{/snippet}
          {#snippet children(close)}
            <p class="mu sm head">{t("Заканчивается на {0}", `…${key.value.slice(-4)}`)}</p>
            {#if !key.saved && !key.taken}
              {#if key.site}
                <button class={["mi two", { on: !key.secret.give }]} onclick={() => (change(owner, key.name, { secret: how(key, false) }), close())}>
                  <span>{t("Подставляет хост")}</span><span class="mu sm">{t("Агент значение не увидит. Только для {0}", key.site)}</span>
                </button>
              {/if}
              <button class={["mi two", { on: key.secret.give }]} onclick={() => (change(owner, key.name, { secret: how(key, true) }), close())}>
                <span>{t("Выдавать агенту с разрешения")}</span><span class="mu sm">{t("Для паролей базы и файлов .env")}</span>
              </button>
              <div class="line"></div>
            {/if}
            <button class="mi two bad" onclick={() => (close(), put(key, key.value))}>
              <span>{t("Вставить как текст")}</span><span class="mu sm">{t("Ключ останется в разговоре")}</span>
            </button>
          {/snippet}
        </Menu>
        <button class="ib" aria-label={t("Убрать {0}", key.name)} title={t("Убрать")} onclick={() => put(key, "")}><Icon name="x" size={12} /></button>
      </span>
    {/each}
  </div>
  {#each keys.filter((key) => key.taken) as key (key.name)}
    <p class="row note sm wa" role="status">
      <span class="grow">{canReplace(key, project) ? t("Секрет {0} уже есть, значение другое.", key.name) : t("Секрет {0} уже есть у других проектов.", key.name)}</span>
      {#if canReplace(key, project)}<button onclick={() => (change(owner, key.name, { replace: true, taken: undefined }), write(text))}>{t("Заменить")}</button>{/if}
      <button onclick={() => rename(key)}>{t("Сохранить под другим именем")}</button>
    </p>
  {/each}
  {#if error}<p class="er sm" role="alert">{error}</p>{/if}
{/if}

<style>
  .keys { display: flex; flex-wrap: wrap; gap: 6px; }
  .key { max-width: 100%; min-width: 0; display: inline-flex; align-items: center; border: 1px solid var(--ln); border-radius: 5px; }
  .key.wa { border-color: var(--wa); }
  .key :global(.acc) { min-width: 0; color: var(--ink); }
  .name { font-family: var(--mono); flex-shrink: 0; max-width: 70%; }
  .two { padding-block: 4px; flex-direction: column; align-items: start; gap: 0; }
  .head { padding: 4px 9px; }
  .note { flex-wrap: wrap; }
  .note .grow { flex-basis: 220px; }
  .note button { text-decoration: underline; }
  @media (pointer: coarse) {
    .note button { min-height: 44px; min-width: 44px; }
  }
</style>
