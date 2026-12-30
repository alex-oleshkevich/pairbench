<script lang="ts" module>
  import type { Item } from "./wire";

  export function shownPage(item: Item): { title: string; html: string } | null {
    if (item.kind !== "tool" || item.name !== "pairbench · show" || item.status === "failed" || item.status === "declined") return null;
    const { input } = item as { input?: { title?: unknown; html?: unknown; arguments?: unknown } };
    const about = (input?.arguments ?? input) as { title?: unknown; html?: unknown } | undefined;
    return typeof about?.html === "string" ? { title: String(about.title ?? ""), html: about.html } : null;
  }

  const CSP = `<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data:; font-src data:">`;
  const END = "</" + "script>";
  const TALL = `<script>new ResizeObserver(() => parent.postMessage(Math.ceil(document.documentElement.getBoundingClientRect().height), "*")).observe(document.documentElement)${END}`;
  const RELAY = `<script>onmessage = (e) => e.source === frames[0] && parent.postMessage(e.data, "*")${END}`;

  /** The page sits in a frame of a frame: only the policy around a frame keeps it from going to another address. */
  export function around(html: string, scheme: string) {
    const head = `<!doctype html><meta charset="utf-8">${CSP}<style>:root{color-scheme:${scheme}}body{margin:0}`;
    const inner = `${head}body{display:flow-root;padding:8px 10px;color:CanvasText;font:13px/1.5 system-ui,sans-serif}</style>${TALL}${html}`;
    const quoted = inner.replaceAll("&", "&amp;").replaceAll('"', "&quot;");
    return `${head}iframe{display:block;border:0;width:100%;height:100vh}</style>${RELAY}<iframe sandbox="allow-scripts" srcdoc="${quoted}"></iframe>`;
  }
</script>

<script lang="ts">
  import { MediaQuery } from "svelte/reactivity";
  import Icon from "./Icon.svelte";
  import { theme } from "./Settings.theme";
  import { t } from "./words";

  interface Props { title: string; html: string }
  let { title, html }: Props = $props();

  const dark = new MediaQuery("prefers-color-scheme: dark");
  const scheme = $derived(theme() || (dark.current ? "dark" : "light"));
  const page = $derived(around(html, scheme));
  const name = $derived(title || t("Страница от агента"));

  let frame: HTMLIFrameElement;
  let height = $state(80);
  let full = $state(false);

  function heard(event: MessageEvent) {
    if (event.source !== frame.contentWindow || !Number.isFinite(event.data)) return;
    height = Math.min(800, Math.max(80, event.data));
  }
</script>

<svelte:window onmessage={heard} />

<figure>
  <figcaption class="row">
    <span class="grow el">{name}</span>
    <button class="ib" aria-label={t("Открыть на весь экран")} title={t("Открыть на весь экран")} onclick={() => (full = true)}><Icon name="max" size={14} /></button>
  </figcaption>
  <iframe bind:this={frame} title={name} sandbox="allow-scripts" srcdoc={page} style:height="{height}px" style:color-scheme={scheme}></iframe>
</figure>

{#if full}
  <dialog aria-label={name} {@attach (d) => d.showModal()} onclose={() => (full = false)}>
    <div class="bar">
      <span class="grow el">{name}</span>
      <button class="ib" aria-label={t("Закрыть")} onclick={(e) => e.currentTarget.closest("dialog")!.close()}><Icon name="x" /></button>
    </div>
    <iframe title={name} sandbox="allow-scripts" srcdoc={page} style:color-scheme={scheme}></iframe>
  </dialog>
{/if}

<style>
  figure { flex: none; border: 1px solid var(--ln); border-radius: 7px; min-width: 0; }
  figcaption { min-height: 30px; padding: 2px 4px 2px 10px; border-bottom: 1px solid var(--ln); font-weight: 500; }
  iframe { display: block; width: 100%; border: 0; }
  figure iframe { border-radius: 0 0 7px 7px; }
  dialog { margin: 0; width: 100%; height: 100%; max-width: none; max-height: none; padding: 0; border: 0; border-radius: 0; }
  dialog[open] { display: flex; flex-direction: column; }
  dialog iframe { flex: 1; min-height: 0; }
</style>
