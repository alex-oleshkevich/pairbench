<script lang="ts">
  import { FitAddon } from "@xterm/addon-fit";
  import { Terminal } from "@xterm/xterm";
  import "@xterm/xterm/css/xterm.css";
  import { onMount } from "svelte";
  import { askWorker } from "./api";
  import { link } from "./link.svelte";
  import { view } from "./view.svelte";
  import { t, said as serverText } from "./words";
  import type { Shown, Term } from "./wire";

  interface Props { session: string; worker: string; id: string; command: string | null; ctrl: boolean; again: () => void }
  let { session, worker, id, command, ctrl = $bindable(), again }: Props = $props();

  let box: HTMLElement;
  let term: Terminal;
  let socket: WebSocket | null = null;
  let ended = $state<{ why: string | null } | null>(null);
  let lost = $state(false);
  let ready = false;
  let asked: Element | null = null;

  function send(message: Term | null) {
    if (socket?.readyState === WebSocket.OPEN) socket.send(JSON.stringify(message));
  }

  const encoded = (bytes: Uint8Array) => btoa(Array.from(bytes, (b) => String.fromCharCode(b)).join(""));
  const decoded = (text: string) => Uint8Array.from(atob(text), (c) => c.charCodeAt(0));

  function typed(data: string) {
    if (ctrl && data.length === 1) {
      data = String.fromCharCode(data.toUpperCase().charCodeAt(0) & 0x1f);
      ctrl = false;
    }
    send({ input: encoded(new TextEncoder().encode(data)) });
  }

  export function press(key: "esc" | "tab" | "left" | "up" | "down" | "right") {
    const arrow = { up: "A", down: "B", right: "C", left: "D" };
    if (key === "esc") typed("\x1b");
    else if (key === "tab") typed("\t");
    else typed(ctrl ? `\x1b[1;5${arrow[key]}` : `\x1b${term.modes.applicationCursorKeysMode ? "O" : "["}${arrow[key]}`);
    ctrl = false;
  }

  /** What is typed without a link would be lost, so the focus waits for it. */
  export function focus() {
    if (ready) term.focus();
    else asked = document.activeElement;
  }

  /** False if the worker cannot be told now. */
  export function close(): boolean {
    if (ended) return true;
    if (socket?.readyState !== WebSocket.OPEN) return false;
    send("close");
    return true;
  }

  export function output(): string {
    const selected = term.getSelection();
    if (selected.trim()) return selected;
    const buffer = term.buffer.active;
    const lines: string[] = [];
    let rest = "";
    for (let at = buffer.length - 1; at >= 0 && lines.length < 100; at--) {
      const line = buffer.getLine(at)!;
      rest = line.translateToString(!rest) + rest;
      if (line.isWrapped) continue;
      if (rest.trim()) lines.push(rest.trimEnd());
      rest = "";
    }
    return lines.reverse().join("\n");
  }

  function held(event: KeyboardEvent) {
    if ((event.ctrlKey || event.metaKey) && ["KeyK", "KeyB", "KeyJ"].includes(event.code)) event.stopPropagation();
  }

  function keys(event: KeyboardEvent) {
    if (event.key === "Escape" && event.shiftKey) {
      event.preventDefault();
      if (event.type === "keydown") document.getElementById("work-tab-terminal")!.focus();
      return false;
    }
    if (!event.ctrlKey || !event.shiftKey || (event.code !== "KeyC" && event.code !== "KeyV")) return true;
    // Ctrl+Shift+V stays with the browser, which pastes into xterm by itself.
    if (event.code === "KeyC") {
      event.preventDefault();
      if (event.type === "keydown") document.execCommand("copy");
    }
    return false;
  }

  onMount(() => {
    const root = getComputedStyle(document.documentElement);
    const theme = () => {
      const { backgroundColor: background, color: foreground } = getComputedStyle(box);
      return { background, foreground, cursor: foreground, cursorAccent: background, selectionBackground: "#6cc7ba55" };
    };
    term = new Terminal({ fontFamily: root.getPropertyValue("--mono"), fontSize: 12, lineHeight: 1.3, scrollback: 5000, theme: theme() });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(box);
    term.attachCustomKeyEventHandler(keys);
    const pasted = (event: ClipboardEvent) => {
      event.preventDefault();
      event.stopPropagation();
      // An escape in the text could end the paste, and the rest would run as typed.
      term.paste((event.clipboardData?.getData("text/plain") ?? "").replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/g, ""));
    };
    box.addEventListener("paste", pasted, true);

    let replaying = false;
    let sizing = 0;
    let pause = 250;
    let retry = 0;
    let silence = 0;
    let shown = false;
    let gone = false;

    const sizeSoon = () => {
      sizing ||= setTimeout(() => {
        sizing = 0;
        send({ size: { columns: term.cols, rows: term.rows } });
      }, 100);
    };
    const resize = () => {
      const fits = box.offsetWidth ? fit.proposeDimensions() : undefined;
      if (!fits?.cols || !fits.rows) return;
      term.resize(Math.min(400, Math.max(2, fits.cols)), Math.min(200, Math.max(1, fits.rows)));
    };
    resize();
    term.onResize(sizeSoon);
    term.onData((data) => replaying || typed(data));
    term.onBinary((data) => send({ input: btoa(data) }));
    const observer = new ResizeObserver(resize);
    observer.observe(box);
    const dark = matchMedia("(prefers-color-scheme: dark)");
    const recolor = () => (term.options.theme = theme());
    dark.addEventListener("change", recolor);

    function finish(why: string | null) {
      ended = { why: why && serverText(why) };
      lost = false;
      term.write("\x1b[?25l");
      drop();
    }

    function drop() {
      ready = false;
      clearTimeout(silence);
      socket?.close();
      socket = null;
    }

    function broken() {
      drop();
      lost = true;
      retry = setTimeout(reconnect, pause);
      pause = Math.min(10_000, pause * 2);
    }

    // Opening a command that has ended would run it once more.
    async function reconnect() {
      if (shown) {
        try {
          const live = await askWorker(worker, "terminals", session);
          if (gone) return;
          if (!live.some((t) => t.id === id)) return finish(null);
        } catch {
          if (!gone) broken();
          return;
        }
      }
      connect();
    }

    function connect() {
      const own = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/ws/terminal`);
      socket = own;
      const listen = () => {
        clearTimeout(silence);
        silence = setTimeout(broken, 25_000);
      };
      listen();
      own.onopen = () => {
        own.send(JSON.stringify({ token: link.key, worker }));
        send({ open: { session, id, command, columns: term.cols, rows: term.rows } });
      };
      own.onclose = () => {
        if (own === socket) broken();
      };
      const draw = (bytes: Uint8Array, then?: () => void) =>
        term.write(bytes, () => {
          then?.();
          if (own === socket) send({ taken: bytes.length });
        });
      own.onmessage = (event) => {
        if (own !== socket) return;
        listen();
        const said = JSON.parse(event.data) as Exclude<Shown, { view: unknown }>;
        if (said === "beat") return;
        pause = 250;
        lost = false;
        if ("ended" in said) finish(said.ended);
        else if ("more" in said) {
          if (session === link.current) view.mark("terminal");
          draw(decoded(said.more));
        }
        else {
          shown = true;
          // Not term.reset(), which would let writes still queued land after it. Replayed queries must not be answered.
          term.write("\x1bc", () => (replaying = true));
          draw(decoded(said.again), () => {
            replaying = false;
            if (own !== socket) return;
            ready = true;
            if (asked && asked === document.activeElement) term.focus();
            asked = null;
          });
          sizeSoon();
        }
      };
    }

    connect();
    const beat = setInterval(() => send(null), 10_000);

    return () => {
      gone = true;
      clearInterval(beat);
      clearTimeout(retry);
      clearTimeout(sizing);
      drop();
      observer.disconnect();
      dark.removeEventListener("change", recolor);
      term.dispose();
    };
  });
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="screen" onkeydown={held}>
  <div class="xt" bind:this={box}></div>
</div>
{#if ended}
  <div class="row foot" role="status">
    <span class="mu">{t("Завершено")}</span>
    <span class="er grow el" title={ended.why}>{ended.why}</span>
    <button class="btn2" onclick={again}>{t("Запустить снова")}</button>
  </div>
{:else if lost}
  <div class="row foot mu" role="status">{t("Нет связи, подключаюсь")}</div>
{/if}

<style>
  .screen { flex: 1; min-height: 0; padding: 8px 4px 4px 12px; background: var(--term); }
  .xt { height: 100%; overflow: hidden; background: var(--term); color: var(--termi); }
  .foot { flex: none; padding: 5px 8px 5px 12px; border-top: 1px solid var(--ln); }
</style>
