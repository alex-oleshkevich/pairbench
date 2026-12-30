import { said as serverText } from "./words";
import { link } from "./link.svelte";
import type { Act, BrowserAbout, DeviceAbout, Room, View } from "./wire";

export const scale = () => Math.min(devicePixelRatio, 2);

/** What a panel sees of the worker's browser or device over one socket. */
export class Screen<About extends BrowserAbout | DeviceAbout> {
  about = $state.raw<About | null>(null);
  frame = $state.raw<{ width: number; height: number } | null>(null);
  lost = $state(false);
  problem = $state<string | null>(null);
  opening = $state(false);
  canvas: HTMLCanvasElement | undefined;

  #socket: WebSocket | null = null;
  #pause = 250;
  #retry = 0;
  #silence = 0;
  #sizing = 0;
  #sent = "";
  #room: Room | null = null;
  #held: Act | null = null;

  constructor(
    private worker: string,
    private hello: (room: Room) => Act,
    private measure: () => Room,
    private heard: (view: View) => void = () => {},
  ) {}

  send(act: Act | null) {
    if (this.#socket?.readyState === WebSocket.OPEN) this.#socket.send(JSON.stringify(act === null ? null : { act }));
  }

  /** Waits for the worker if it cannot hear now. */
  open(act: Act) {
    this.problem = null;
    this.opening = this.lost || !(this.about && "tabs" in this.about && this.about.tabs.length);
    if (this.lost || !this.about) this.#held = act;
    else this.send(act);
  }

  resize(room: Room) {
    if (!room.width || !room.height) return;
    this.#room = room;
    this.#sizing ||= setTimeout(() => {
      this.#sizing = 0;
      const next = JSON.stringify(this.#room);
      if (next === this.#sent || this.#socket?.readyState !== WebSocket.OPEN) return;
      this.#sent = next;
      this.send({ room: this.#room! });
    }, 150);
  }

  start(): () => void {
    this.#connect();
    const beat = setInterval(() => this.send(null), 10_000);
    return () => {
      clearInterval(beat);
      clearTimeout(this.#retry);
      clearTimeout(this.#sizing);
      this.#drop();
    };
  }

  #drop() {
    clearTimeout(this.#silence);
    const socket = this.#socket;
    this.#socket = null;
    socket?.close();
  }

  #broken() {
    this.#drop();
    this.lost = true;
    this.opening = this.#held !== null;
    this.#retry = setTimeout(() => this.#connect(), this.#pause);
    this.#pause = Math.min(10_000, this.#pause * 2);
  }

  #connect() {
    const own = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/ws/terminal`);
    this.#socket = own;
    const listen = () => {
      clearTimeout(this.#silence);
      this.#silence = setTimeout(() => this.#broken(), 25_000);
    };
    listen();
    own.onopen = () => {
      own.send(JSON.stringify({ token: link.key, worker: this.worker }));
      const room = this.#room ?? this.measure();
      this.#sent = JSON.stringify(room);
      this.send(this.hello(room));
    };
    own.onclose = () => {
      if (own === this.#socket) this.#broken();
    };
    own.onmessage = (event) => {
      if (own !== this.#socket) return;
      listen();
      const said = JSON.parse(event.data) as "beat" | { view: View } | { ended: string | null };
      if (said === "beat") return;
      this.#pause = 250;
      this.lost = false;
      if ("ended" in said) this.problem = said.ended && serverText(said.ended);
      if (!("view" in said)) return;
      const view = said.view;
      if ("problem" in view) this.opening = this.#held !== null;
      if ("about" in view) {
        this.about = view.about as About;
        if ("tabs" in this.about && this.about.tabs.length) this.opening = false;
        if (this.#held) this.send(this.#held);
        this.#held = null;
      } else if ("frame" in view) this.#paint(own, view.frame);
      else if ("problem" in view) this.problem = serverText(view.problem);
      else this.heard(view);
    };
  }

  // The worker sends the next frame only after "taken".
  async #paint(own: WebSocket, frame: { data: string; width: number; height: number }) {
    try {
      const bytes = Uint8Array.from(atob(frame.data), (c) => c.charCodeAt(0));
      const image = await createImageBitmap(new Blob([bytes], { type: "image/jpeg" }));
      if (own === this.#socket && this.canvas) {
        if (this.canvas.width !== image.width) this.canvas.width = image.width;
        if (this.canvas.height !== image.height) this.canvas.height = image.height;
        this.canvas.getContext("2d")!.drawImage(image, 0, 0);
        this.frame = { width: frame.width, height: frame.height };
      }
      image.close();
    } finally {
      if (own === this.#socket) this.send("taken");
    }
  }
}

interface Typed {
  text: (text: string) => void;
  compose?: (text: string) => void;
  /** Returns false to leave the key to this browser. */
  key: (event: KeyboardEvent) => boolean;
}

/** Handlers for a hidden textarea, which also brings up the keyboard of a phone. */
export function typing({ text, compose, key }: Typed) {
  return {
    onkeydown(event: KeyboardEvent) {
      if (event.key === "Escape" && event.shiftKey) return (event.currentTarget as HTMLElement).blur();
      if (event.isComposing || ["Process", "Unidentified", "Dead", "Shift", "Control", "Alt", "Meta", "AltGraph", "F12"].includes(event.key)) return;
      // Ctrl+K, B and J stay with the app, and Ctrl+V has to reach onpaste.
      if ((event.ctrlKey || event.metaKey) && ["KeyK", "KeyB", "KeyJ", "KeyV"].includes(event.code)) return;
      if (!key(event)) return;
      event.preventDefault();
      event.stopPropagation();
    },
    // A phone keyboard tells no keys, only what it changes.
    onbeforeinput(event: InputEvent) {
      if (event.isComposing || event.inputType.includes("Composition")) return;
      event.preventDefault();
      const named = { deleteContentBackward: "Backspace", deleteContentForward: "Delete", insertLineBreak: "Enter", insertParagraph: "Enter" }[event.inputType];
      if (named) key(new KeyboardEvent("keydown", { key: named }));
      else if (event.data) text(event.data);
    },
    oncompositionupdate(event: CompositionEvent) {
      compose?.(event.data);
    },
    oncompositionend(event: CompositionEvent) {
      if (event.data) text(event.data);
      else compose?.("");
      (event.currentTarget as HTMLTextAreaElement).value = "";
    },
    onpaste(event: ClipboardEvent) {
      event.preventDefault();
      const pasted = event.clipboardData?.getData("text/plain");
      if (pasted) text(pasted);
    },
  };
}

/** The largest place of this shape in the middle of an area. */
export function fit(area: [number, number], shape: [number, number], most = Infinity) {
  const by = Math.min(area[0] / shape[0], area[1] / shape[1], most) || 0;
  const [width, height] = [shape[0] * by, shape[1] * by];
  return { left: (area[0] - width) / 2, top: (area[1] - height) / 2, width, height };
}
