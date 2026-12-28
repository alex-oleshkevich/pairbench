// ponytail: the part of wire.rs and event.rs that is shown here, by hand; generate it once more of it is used.

export interface Place { epoch: string; number: number }

export type Level = "info" | "warning" | "error";
export type ToolStatus = "running" | "done" | "failed" | "declined" | "stopped";

export type Body =
  | { kind: "user"; text: string; images?: string[] }
  | { kind: "assistant"; text: string }
  | { kind: "thought"; text: string }
  | { kind: "tool"; name: string; title: string; tool: string; status: ToolStatus; output?: string; diff?: string; exit_code?: number }
  | { kind: "notice"; level: Level; text: string };

export type Item = { id: string; parent?: string; started?: number; updated?: number } & Body;

export interface Question {
  id: string;
  header: string;
  text: string;
  options: [string, string][];
  multiple: boolean;
}

export type RequestKind =
  | { kind: "command"; command: string }
  | { kind: "outside"; command: string }
  | { kind: "edit"; paths: string[]; diff: string }
  | { kind: "read"; path: string }
  | { kind: "plan"; text: string }
  | { kind: "questions"; questions: Question[] }
  | { kind: "link"; url: string }
  | { kind: "other"; subject: string; detail: string };

export interface Request {
  id: string;
  title: string;
  reason: string;
  kind: RequestKind;
  options?: { id: string; label: string; allows: boolean }[];
}

export type Answer =
  | { allow: { command: string | null } }
  | { deny: { feedback: string | null } }
  | { option: string }
  | { questions: string[][] };

export type Mode = "code" | "smart" | "ask" | "plan" | "bypass";

export interface Switch { agent: string; model: string | null }
export interface Prompt { text: string }

export interface Head {
  meta: {
    id: string;
    title: string;
    agent: string;
    cwd: string;
    mode: Mode;
    model: string | null;
    in_turn: boolean;
    unread: boolean;
    queue: Prompt[];
    queue_paused: boolean;
    switch: Switch | null;
    usage: { context: number; window: number };
  };
  requests: Request[];
  tasks: { id: string; title: string; agent: boolean }[];
  current_model: string | null;
  status_line: string;
  interrupting: boolean;
}

export type Change = { whole: Item } | { more: { text: string; updated: number } };

export interface Step {
  epoch: string;
  from: number;
  to: number;
  update: { session: string; head: Head | null; items: [number, Change][]; all: boolean };
}

export type State = "running" | "waiting" | "failed" | "ready";

export interface Row {
  id: string;
  worker: string;
  title: string;
  agent: string;
  project: string;
  branch: string | null;
  state: State;
  unread: boolean;
  archived: boolean;
  updated: number;
}

export interface Worker {
  name: string;
  agents: { id: string; name: string; installed: boolean }[];
  projects: string[];
  online: boolean;
}

export type Result = { Ok: string } | { Err: string };

export type Do =
  | { submit: { prompt: Prompt; when: "now" | "next"; terminal: null } }
  | { answer: { request: string; answer: Answer; remember: "once" | "session" } }
  | { mode: Mode }
  | { unread: boolean }
  | { send_now: { at: number; text: string } }
  | { unqueue: { at: number; text: string } }
  | "stop"
  | "resume_queue"
  | "delete";

export interface NewSession {
  dir: string;
  extra: string[];
  agent: string;
  mode: Mode;
  model: string | null;
  team: { kind: "single" };
  tuning: Record<string, never>;
  place: "local" | "new_worktree";
}

export type What =
  | { ask: { to: [string, Do] } | { create: [NewSession, Prompt] } }
  | { own: { switch: { session: string; to: Switch } } };

export type FromClient =
  | { hello: { token: string } }
  | { watch: Record<string, Place> }
  | { command: { id: string; worker: string; what: What } }
  | "beat";

export type ToClient =
  | { list: { workers: Record<string, Worker>; sessions: Row[] } }
  | { worker: Worker }
  | { row: Row }
  | { gone: string }
  | { step: Step }
  | { accepted: string }
  | { done: { id: string; answer: Result } }
  | { news: { worker: string; news: Record<string, unknown> } }
  | { refused: string }
  | "beat";
