<script lang="ts">
  import { tick, untrack } from "svelte";
  import { MediaQuery } from "svelte/reactivity";
  import { askHost, askSession, download } from "./api";
  import DiffPart from "./DiffPart.svelte";
  import { lineHeight } from "./DiffView.svelte";
  import Icon from "./Icon.svelte";
  import { theme } from "./Settings.theme";
  import { around } from "./Shown.svelte";
  import { bytes, since } from "./text.svelte";
  import type { Artifact, Row } from "./wire";
  import { t } from "./words";

  interface Props { row: Row; dir: string | undefined; version: number; target: { path: string; line?: number } | null;
    /** These instead of the files of the folder, by their names. `null` as long as nothing is known. */
    artifacts?: Artifact[] | null }
  let { row, dir, version, target = $bindable(), artifacts }: Props = $props();

  const MOST = 2 * 1024 * 1024;
  const PART = 200;
  const MATCHES = 500;
  const IMAGES: Record<string, string> = { png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp", svg: "image/svg+xml" };

  type Content = { size: number } & ({ lines: string[] } | { image: Blob | string } | { page: string } | { other: string });

  let found = $state.raw<string[] | null>(null);
  let listFailed = $state<string | null>(null);
  let find = $state("");
  let content = $state.raw<Content | null>(null);
  let failed = $state<string | null>(null);
  let said = $state<{ text: string; address?: string; bad?: boolean } | null>(null);
  let box = $state<HTMLElement>();

  const path = $derived(target?.path);
  const names = $derived(artifacts === undefined ? found : (artifacts?.map((a) => a.name) ?? null));
  const handed = $derived(artifacts?.find((a) => a.name === path));
  const gone = $derived(!!artifacts && !!path && !handed);
  /** Where it lies: another place for each version of an artifact. */
  const at = $derived(artifacts === undefined ? path : handed?.path);
  const dark = new MediaQuery("prefers-color-scheme: dark");
  const scheme = $derived(theme() || (dark.current ? "dark" : "light"));
  const line = $derived(target?.line);
  const matches = $derived(names?.filter((n) => n.toLowerCase().includes(find.trim().toLowerCase())) ?? []);
  const lines = $derived(content && "lines" in content ? content.lines : []);
  const parts = $derived(Array.from({ length: Math.ceil(lines.length / PART) }, (_, i) => i * PART));
  const widest = $derived(lines.reduce((most, l) => Math.max(most, l.length + 3 * (l.split("\t").length - 1)), 0));
  const url = $derived(content && "image" in content ? (typeof content.image === "string" ? content.image : URL.createObjectURL(content.image)) : null);
  const tall = lineHeight();

  $effect(() => {
    const made = url;
    if (made?.startsWith("blob:")) return () => URL.revokeObjectURL(made);
  });

  async function list() {
    try {
      found = await askSession(row, "files", null, dir);
      listFailed = null;
    } catch (e) {
      listFailed = (e as Error).message;
    }
  }

  let asked = 0;
  let raw: { path: string; size: number; data: Uint8Array } | null = null;

  async function read(of: string) {
    const mine = ++asked;
    try {
      const got: Uint8Array<ArrayBuffer>[] = [];
      const type = IMAGES[of.split(".").pop()!.toLowerCase()];
      let from = 0, size = 0;
      do {
        const part = await askSession(row, "read", { path: of, from }, dir);
        if (mine !== asked) return;
        const data = Uint8Array.from(atob(part.data), (c) => c.charCodeAt(0));
        got.push(data);
        from += data.length;
        size = part.size;
        if (!data.length || (type && size > MOST)) break;
      } while (from < size && from < MOST);
      const whole = new Uint8Array(await new Blob(got).arrayBuffer());
      if (mine !== asked) return;
      failed = null;
      const same = raw?.path === of && raw.size === size && raw.data.length === whole.length && raw.data.every((byte, i) => byte === whole[i]);
      if (same && content) return;
      raw = { path: of, size, data: whole };
      content = { size, ...shown(whole, size, type) };
    } catch (e) {
      if (mine !== asked) return;
      failed = (e as Error).message;
    }
  }

  function shown(data: Uint8Array<ArrayBuffer>, size: number, type: string | undefined) {
    // A blob of SVG opened in a tab of its own would run its scripts as this site; a data address cannot.
    const image = () => (type === "image/svg+xml" ? `data:${type};charset=utf-8,${encodeURIComponent(new TextDecoder().decode(data))}` : new Blob([data], { type }));
    if (type) return size > MOST ? { other: t("Картинка слишком большая, чтобы показать.") } : { image: image() };
    if (!data.subarray(0, 8000).includes(0)) {
      try {
        // As a stream, so that a letter cut in half at the limit is not an error.
        const text = new TextDecoder("utf-8", { fatal: true }).decode(data, { stream: size > data.length });
        if (artifacts && /\.html?$/i.test(path!) && size <= MOST) return { page: text };
        return { lines: text.replace(/\n$/, "").split("\n") };
      } catch {}
    }
    return { other: t("Это не текст, здесь его не показать.") };
  }

  $effect(() => {
    void version;
    untrack(() => {
      if (artifacts !== undefined) return;
      list();
      if (path) read(path);
    });
  });

  $effect(() => {
    const of = at;
    untrack(() => {
      content = null;
      failed = said = null;
      asked++;
      if (of) read(of);
    });
  });

  const marked = $derived(line && lines.length ? Math.min(line, lines.length) : 0);

  $effect(() => {
    if (!marked || !box) return;
    void target;
    tick().then(() => box?.querySelector(`[data-line="${marked}"]`)?.scrollIntoView({ block: "center" }));
  });

  // The host's ticket knows nothing of folders.
  const whole = (of: string) => (dir && !of.startsWith("/") ? `${dir}/${of}` : of);

  async function link() {
    const of = path!;
    said = null;
    let address: string;
    try {
      const ticket = await askHost("ticket", { worker: row.worker, session: row.id, path: whole(at!), shared: true });
      address = location.origin + ticket.path;
    } catch (e) {
      if (of === path) said = { text: (e as Error).message, bad: true };
      return;
    }
    if (of !== path) return;
    try {
      await navigator.clipboard.writeText(address);
      said = { text: t("Ссылка скопирована. 24 часа файл откроет любой, у кого она есть") };
    } catch {
      said = { text: t("Скопируйте ссылку. 24 часа файл откроет любой, у кого она есть"), address };
    }
  }

  async function save() {
    try {
      await download(row, whole(at!));
    } catch (e) {
      said = { text: (e as Error).message, bad: true };
    }
  }

  const folder = (of: string) => of.slice(0, Math.max(0, of.lastIndexOf("/")));
  const base = (of: string) => of.slice(of.lastIndexOf("/") + 1);
</script>

<div class={["all", { picked: path }]}>
  <div class="names">
    {#if artifacts === undefined}<input class="field" type="search" aria-label={t("Найти файл")} placeholder={t("Найти файл")} bind:value={find} />{/if}
    <div class="list">
      {#if listFailed}
        <p class="er note" role="alert">{listFailed}</p>
        <button class="btn2" onclick={list}>{t("Повторить")}</button>
      {:else if !names}
        <p class="mu note">{t("Загружаю…")}</p>
      {:else if !matches.length}
        <p class="mu note">{names.length ? t("Ничего не нашлось.") : artifacts ? t("Агент пока ничего не отдал.") : t("Файлов нет.")}</p>
      {/if}
      {#each matches.slice(0, MATCHES) as name (name)}
        <button class={["mi", { on: name === path }]} title={name} aria-current={name === path} onclick={() => (target = { path: name })}>
          <Icon name="file" size={13} /><span class="el name">{base(name)}</span><span class="el mu sm dir">{folder(name)}</span>{#if artifacts}<span class="mu sm size">{bytes(artifacts.find((a) => a.name === name)!.size)}</span>{/if}
        </button>
      {/each}
      {#if matches.length > MATCHES}<p class="mu note">{t("Ещё {0}, уточните поиск.", matches.length - MATCHES)}</p>{/if}
    </div>
  </div>
  <div class="view">
    {#if path}
      <div class="bar">
        <button class="ib back" aria-label={t("К списку файлов")} onclick={() => (target = null)}><Icon name="back" /></button>
        <span class="grow el" title={path}>{base(path)} {#if content}<span class="mu sm">{bytes(content.size)}{handed ? `, ${since(handed.time)}` : ""}</span>{/if}</span>
        {#if at}<button class="btn2" aria-label={t("Ссылка на 24 часа")} title={t("Ссылка на 24 часа")} onclick={link}><Icon name="link" size={13} /><span>{t("Ссылка на 24 часа")}</span></button>
        <button class="btn2" aria-label={t("Скачать")} title={t("Скачать")} onclick={save}><Icon name="down" size={13} /><span>{t("Скачать")}</span></button>{/if}
      </div>
      {#if said}
        <div class={["said", { er: said.bad }]} role="status">
          {said.text}
          {#if said.address}<input class="field" readonly aria-label={t("Ссылка")} value={said.address} onfocus={(e) => e.currentTarget.select()} />{/if}
        </div>
      {/if}
      {#if failed}
        <div class="said er" role="alert">{failed} <button class="btn2" onclick={() => read(at!)}>{t("Повторить")}</button></div>
      {/if}
      {#if gone}
        <p class="empty">{t("Агент удалил этот файл.")}</p>
      {:else if !content}
        {#if !failed}<p class="empty">{t("Загружаю…")}</p>{/if}
      {:else if "image" in content}
        <div class="picture"><img src={url} alt={base(path)} /></div>
      {:else if "page" in content}
        <iframe title={base(path)} sandbox="allow-scripts" srcdoc={around(content.page, scheme)} style:color-scheme={scheme}></iframe>
      {:else if "other" in content}
        <div class="empty"><p>{content.other}</p><button class="btn2" onclick={save}>{t("Скачать файл")}</button></div>
      {:else}
        {#if content.size > MOST}<div class="said wa">{t("Показано начало файла: первые 2 МБ.")}</div>{/if}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div class="scroll" bind:this={box} tabindex="0" role="region" aria-label={t("Содержимое файла")}>
          <div class="code" style:--widest="{widest}ch">
            {#each parts as first (first)}
              <DiffPart guess={Math.min(PART, lines.length - first) * tall} force={marked > first && marked <= first + PART}>
                {#each lines.slice(first, first + PART) as text, i (i)}
                  <div class={["src", { marked: marked === first + i + 1 }]} data-line={first + i + 1}><span class="no">{first + i + 1}</span><span class="text">{text}</span></div>
                {/each}
              </DiffPart>
            {/each}
          </div>
        </div>
      {/if}
    {:else}
      <p class="empty">{t("Выберите файл.")}</p>
    {/if}
  </div>
</div>

<style>
  .all { flex: 1; min-height: 0; display: flex; }
  .names { width: 200px; flex: none; display: flex; flex-direction: column; border-right: 1px solid var(--ln); }
  .names > input { flex: none; width: auto; margin: 6px 6px 2px; height: 26px; }
  .list { flex: 1; overflow: auto; padding: 4px 6px; }
  .mi { min-height: 24px; padding: 0 7px; gap: 6px; }
  .name { flex: 0 1 auto; }
  .dir { flex: 1 100 0; min-width: 0; }
  .size { flex: none; }
  iframe { flex: 1; min-height: 0; border: 0; }
  .note { padding: 4px 7px; }
  .view { flex: 1; min-width: 0; min-height: 0; display: flex; flex-direction: column; }
  .view .btn2 { display: inline-flex; align-items: center; gap: 6px; }
  .back { display: none; }
  .said { flex: none; padding: 4px 12px; font-size: 12px; border-bottom: 1px solid var(--ln); overflow-wrap: anywhere; }
  .scroll { flex: 1; min-height: 0; overflow: auto; }
  .code { min-width: calc(var(--widest) + 70px); padding: 6px 0; font: 12px/19px var(--mono); tab-size: 4; }
  .src { display: flex; gap: 14px; padding-right: 10px; }
  .no { flex: none; width: 46px; text-align: end; color: var(--mu); user-select: none; }
  .text { white-space: pre; }
  .marked { background: var(--acs); }
  .picture { flex: 1; min-height: 0; overflow: auto; padding: 16px; display: flex; background: var(--bg); }
  .picture img { margin: auto; max-width: 100%; max-height: 100%; }
  .empty { display: grid; gap: 10px; justify-items: center; }
  .view .bar span { white-space: nowrap; }
  @container files (width < 600px) {
    .view .btn2 span { display: none; }
  }
  @container files (width < 520px) {
    .names { width: auto; flex: 1; border: 0; }
    .view, .picked .names { display: none; }
    .picked .view { display: flex; }
    .back { display: inline-flex; }
  }
  @media (pointer: coarse) {
    .names > input { height: 44px; }
    .mi { min-height: 44px; }
    .code { line-height: 28px; }
    .view .btn2 { min-width: 44px; justify-content: center; }
  }
</style>
