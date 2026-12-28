import { SvelteMap } from "svelte/reactivity";
import { Copy } from "./copy.svelte";
import type { Do, FromClient, NewSession, Place, Result, Row, Switch, ToClient, What, Worker } from "./wire";

const KEY = "pairbench.key";
const OUTBOX = "pairbench.outbox";
/** The host says something every ten seconds. */
const SILENCE = 25_000;
const LONGEST_PAUSE = 10_000;

interface Command {
  id: string;
  worker: string;
  what: What;
  /** A message to an agent, which is shown until it comes back in the conversation. */
  message?: { session: string; text: string };
  accepted?: boolean;
  done?: boolean;
}

function takeKey(): string {
  const key = new URLSearchParams(location.hash.slice(1)).get("key");
  if (key) {
    localStorage.setItem(KEY, key);
    // It must not stay in the address, which people copy.
    history.replaceState(null, "", location.pathname);
  }
  return key ?? localStorage.getItem(KEY) ?? "";
}

class Link {
  state: "connecting" | "open" | "refused" = $state("connecting");
  workers = new SvelteMap<string, Worker>();
  rows = new SvelteMap<string, Row>();
  /** The session on screen. */
  current: string | null = $state(null);
  copy: Copy = $state.raw(new Copy());
  commands: Command[] = $state.raw([]);
  problem: string | null = $state(null);

  #copies = new Map<string, Copy>();
  #answers = new Map<string, (answer: Result) => void>();
  #socket: WebSocket | null = null;
  #pause = 250;
  #silence = 0;
  #retry = 0;
  #key = takeKey();

  constructor() {
    try {
      this.commands = JSON.parse(localStorage.getItem(OUTBOX) ?? "[]");
    } catch {
      localStorage.removeItem(OUTBOX);
    }
    this.#connect();
    setInterval(() => this.#send("beat"), 10_000);
    addEventListener("online", () => this.#hurry());
    document.addEventListener("visibilitychange", () => {
      if (!document.hidden) this.#hurry();
    });
  }

  useKey(key: string) {
    localStorage.setItem(KEY, key);
    this.#key = key;
    this.state = "connecting";
    this.#connect();
  }

  open(id: string | null) {
    this.current = id;
    let copy = id ? this.#copies.get(id) : new Copy();
    if (!copy) this.#copies.set(id!, (copy = new Copy()));
    this.copy = copy;
    this.#watch();
    if (id && this.rows.get(id)?.unread) this.to(id, { unread: false });
  }

  to(session: string, what: Do) {
    const worker = this.rows.get(session)?.worker;
    if (!worker) return;
    const message = typeof what === "object" && "submit" in what ? { session, text: what.submit.prompt.text } : undefined;
    this.#command(worker, { ask: { to: [session, what] } }, message);
  }

  switchTo(session: string, to: Switch) {
    const worker = this.rows.get(session)?.worker;
    if (worker) this.#command(worker, { own: { switch: { session, to } } });
  }

  /** Answers with the id of the session, or fails with why there is none. */
  async create(worker: string, session: NewSession, text: string): Promise<string> {
    const id = this.#command(worker, { ask: { create: [session, { text }] } });
    const answer = await new Promise<Result>((resolve) => this.#answers.set(id, resolve));
    if ("Err" in answer) throw new Error(answer.Err);
    return answer.Ok;
  }

  #command(worker: string, what: What, message?: Command["message"]): string {
    const command: Command = { id: crypto.randomUUID(), worker, what, ...(message && { message }) };
    this.#keep([...this.commands, command]);
    if (this.state === "open") this.#send({ command: { id: command.id, worker, what } });
    return command.id;
  }

  #keep(commands: Command[]) {
    this.commands = commands;
    localStorage.setItem(OUTBOX, JSON.stringify(commands));
  }

  #send(message: FromClient) {
    if (this.#socket?.readyState === WebSocket.OPEN) this.#socket.send(JSON.stringify(message));
  }

  #watch() {
    if (this.state !== "open") return;
    const place: Place = this.copy.place;
    this.#send({ watch: this.current ? { [this.current]: place } : {} });
  }

  #hurry() {
    if (this.state === "connecting" && this.#retry) {
      this.#pause = 250;
      this.#connect();
    }
  }

  #connect() {
    clearTimeout(this.#retry);
    this.#retry = 0;
    const socket = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/ws/client`);
    this.#socket = socket;
    this.#listen(socket);
    socket.onopen = () => this.#send({ hello: { token: this.#key } });
    socket.onmessage = (event) => {
      if (socket !== this.#socket) return;
      this.#listen(socket);
      this.#hear(JSON.parse(event.data) as ToClient);
    };
    socket.onclose = () => this.#lost(socket);
  }

  #listen(socket: WebSocket) {
    clearTimeout(this.#silence);
    this.#silence = window.setTimeout(() => {
      socket.close();
      // Closing waits for the other side, which may be gone.
      this.#lost(socket);
    }, SILENCE);
  }

  #lost(socket: WebSocket) {
    if (socket !== this.#socket) return;
    this.#socket = null;
    clearTimeout(this.#silence);
    if (this.state === "refused") return;
    this.state = "connecting";
    this.#retry = window.setTimeout(() => this.#connect(), this.#pause);
    this.#pause = Math.min(this.#pause * 2, LONGEST_PAUSE);
  }

  #hear(message: ToClient) {
    if (message === "beat") return;
    if ("list" in message) {
      this.#pause = 250;
      const first = this.state !== "open";
      this.state = "open";
      const rows = new Map(message.list.sessions.map((row) => [row.id, row]));
      for (const id of this.rows.keys()) if (!rows.has(id)) this.#forget(id);
      for (const [id, row] of rows) this.rows.set(id, row);
      for (const worker of Object.values(message.list.workers)) this.workers.set(worker.name, worker);
      if (!first) return;
      this.#watch();
      for (const { id, worker, what, done } of this.commands) if (!done) this.#send({ command: { id, worker, what } });
    } else if ("step" in message) {
      const { session } = message.step.update;
      const copy = this.#copies.get(session);
      if (copy && !copy.apply(message.step) && session === this.current) this.#watch();
      if (copy) this.#settle(session, copy);
    } else if ("row" in message) {
      const { row } = message;
      this.rows.set(row.id, row);
      if (row.unread && row.id === this.current && !document.hidden) this.to(row.id, { unread: false });
    } else if ("worker" in message) {
      this.workers.set(message.worker.name, message.worker);
    } else if ("gone" in message) {
      this.#forget(message.gone);
    } else if ("accepted" in message) {
      const mark = (c: Command) => (c.id === message.accepted ? { ...c, accepted: true } : c);
      this.#keep(this.commands.map(mark));
    } else if ("done" in message) {
      this.#done(message.done.id, message.done.answer);
    } else if ("news" in message) {
      this.#news(message.news.news);
    } else if ("refused" in message) {
      this.state = "refused";
    }
  }

  #done(id: string, answer: Result) {
    this.#answers.get(id)?.(answer);
    this.#answers.delete(id);
    if ("Err" in answer) this.problem = answer.Err;
    const keep = (c: Command) => c.id !== id || (c.message && "Ok" in answer);
    this.#keep(this.commands.filter(keep).map((c) => (c.id === id ? { ...c, accepted: true, done: true } : c)));
    // It is in the conversation by then, or will never be.
    setTimeout(() => this.#keep(this.commands.filter((c) => c.id !== id)), 3000);
  }

  /** Messages that have arrived in the conversation are not shown as on their way any more. */
  #settle(session: string, copy: Copy) {
    if (!this.commands.some((c) => c.done && c.message?.session === session)) return;
    const recent = copy.entries.slice(-20).flatMap(({ item }) => (item.kind === "user" ? [item.text] : []));
    const there = new Set([...recent, ...(copy.head?.meta.queue ?? []).map((p) => p.text)]);
    this.#keep(this.commands.filter((c) => !(c.done && c.message?.session === session && there.has(c.message.text))));
  }

  #news(news: Record<string, unknown>) {
    const message = news.message as [string, string] | undefined;
    if (message && message[0] !== "info") this.problem = message[1];
  }

  #forget(id: string) {
    this.rows.delete(id);
    this.#copies.delete(id);
    if (this.current === id) this.open(null);
  }
}

export const link = new Link();
