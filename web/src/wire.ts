// ponytail: the part of wire.rs and event.rs that is shown here, by hand; generate it once more of it is used.

export interface Place { epoch: string; number: number }

export type Level = "info" | "warning" | "error";
export type ToolStatus = "running" | "done" | "failed" | "declined" | "stopped";

export type Body =
  | { kind: "user"; text: string; images?: string[]; context?: string; goal?: string }
  | { kind: "assistant"; text: string }
  | { kind: "thought"; text: string }
  | { kind: "tool"; name: string; title: string; tool: string; status: ToolStatus; input?: { plan?: string }; output?: string; diff?: string; exit_code?: number }
  | { kind: "notice"; level: Level; text: string };

export type Item = { id: string; parent?: string; started?: number; updated?: number } & Body;

export interface Question {
  id: string;
  header: string;
  text: string;
  options: [string, string][];
  multiple: boolean;
  secret: boolean;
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

export interface Switch { agent: string; model: string | null; effort?: string | null }
export interface Prompt { text: string; images?: string[]; context?: string; goal?: string }
export interface Tuning { effort: string | null; fast: boolean }
export interface Badge { number: number; url: string; state: PullState; failing: boolean }
export interface Model { id: string; name: string; description: string; efforts: string[]; default_effort: string | null; fast: string | null }
export interface Task { id: string; title: string; agent: boolean; movable: boolean }
export interface PlanEntry { text: string; status: "pending" | "active" | "done" }

export interface Head {
  meta: {
    id: string;
    title: string;
    agent: string;
    cwd: string;
    worktree: { path: string; branch: string | null; origin: string } | null;
    extra: { dir: string; snapshots?: Record<string, string> }[];
    tuning: Tuning;
    goal: string | null;
    snapshots: Record<string, string>;
    pull: Badge | null;
    limit: number | null;
    limit_hit: boolean;
    /** The session waits because the worker runs its most sessions; the row says `running`. */
    held: boolean;
    last_turn: { seconds: number; before?: { input: number; cached: number; output: number; cost: number | null } } | null;
    last_end?: "completed" | "interrupted" | { failed: string } | null;
    archived: boolean;
    created: number;
    updated: number;
    seen?: string | null;
    mode: Mode;
    agent_mode?: string | null;
    model: string | null;
    in_turn: boolean;
    unread: boolean;
    queue: Prompt[];
    queue_paused: boolean;
    switch: Switch | null;
    usage: { context: number; window: number; input: number; output: number; cached: number; cost: number | null; estimated?: boolean; unpriced?: boolean };
  };
  requests: Request[];
  tasks: Task[];
  plan: PlanEntry[];
  models: Model[];
  agent_commands: Model[];
  agent_modes: Model[];
  agent_options: { id: string; name: string; values: Model[]; value: string }[];
  current_model: string | null;
  status_line: string;
  interrupting: boolean;
  limits?: Limit[];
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
  commands?: number;
  unread: boolean;
  archived: boolean;
  updated: number;
  /** `pinned`, or `later:` with the second until which it waits. */
  folder: string | null;
  /** The session it is a side chat of. */
  beside: string | null;
  /** The session that started this one. */
  parent: string | null;
  pull: Badge | null;
}

export interface Worker {
  name: string;
  /** One with modes of its own does not know ours. */
  agents: { id: string; name: string; installed: boolean; own_modes?: boolean; cools?: boolean }[];
  projects: string[];
  online: boolean;
  /** Runs of workflows that wait for a person. */
  waiting?: number;
  failed?: number;
  android?: string[];
  compact?: Compact;
}

export interface Talk { agent: string; id: string; title: string; cwd: string; updated: number; file: string }

export type Result = { Ok: string } | { Err: string };

export type Do =
  | { submit: { prompt: Prompt; when: "now" | "next" | { place: number }; terminal: null } }
  | { answer: { request: string; answer: Answer; remember: "once" | "session" } }
  | { mode: Mode }
  | { agent_mode: string }
  | { agent_option: [string, string] }
  | { unread: boolean }
  | { send_now: { at: number; text: string } }
  | { unqueue: { at: number; text: string } }
  | { edit: { at: number; text: string } | null }
  | { stop_task: string }
  | { rename: string }
  | { folder: string | null }
  | { done: boolean }
  | { models: { model: string | null; team: { kind: "single" }; tuning: Tuning } }
  | { limit: number | null }
  | { revert: [string, string][] }
  | { review: string | null }
  | { add_folder: string }
  | { drop_folder: string }
  | "stop"
  | "stop_all"
  | "implement"
  | "drop_goal"
  | "duplicate"
  | "side_chat"
  | "resume_queue"
  | "accept"
  | "delete";

export interface NewSession {
  dir: string;
  extra: string[];
  agent: string;
  mode: Mode;
  model: string | null;
  team: { kind: "single" };
  tuning: Tuning;
  place: "local" | "new_worktree";
}

export type What =
  | { ask: { to: [string, Do] } | { create: [NewSession, Prompt] } | { add_space: string } }
  | { own: { switch: { session: string; to: Switch } } | { rewind: { session: string; item: string; files: boolean } } | { import: { session: string; file: string } } };

export type FromClient =
  | { hello: { token: string } }
  | { watch: Record<string, Place> }
  | { command: { id: string; worker: string; what: What } }
  | "beat";

/** A `list` or a `step` that is large comes as binary frames of 32 KB, the last one shorter: the same JSON, gzip. The order of all frames holds. */
export type ToClient =
  | { list: { workers: Record<string, Worker>; sessions: Row[]; version?: string } }
  | { worker: Worker }
  /** The worker was removed. */
  | { no_worker: string }
  | { row: Row }
  | { gone: string }
  | { step: Step }
  | { accepted: string }
  | { done: { id: string; answer: Result } }
  | { news: { worker: string; news: Record<string, unknown> } }
  | { refused: string }
  | "beat";

export type PullState = "open" | "draft" | "merged" | "closed";
export interface Check { name: string; outcome: "Failed" | "Pending" | "Passed" | "Skipped"; url: string }
export interface Pull {
  number: number;
  title: string;
  /** Markdown, may be empty. */
  body: string;
  url: string;
  state: PullState;
  base: string;
  head: string;
  commit: string;
  unpushed: number;
  /** Approved, changes requested or review required, in words. Empty if nobody has to look. */
  review: string;
  conflicts: boolean;
  checks: Check[];
  remarks: { author: string; text: string; place: [string, number | null] | null; url: string; resolved: boolean; thread?: { id: string; resolvable: boolean } | null }[];
}
export interface PullInfo { remote: boolean; branch: string | null; base: string | null; dirty: number; pull: Pull | null }
export interface NewPull { title: string; body: string; base: string; branch: string; from: string | null; draft: boolean }

export type Span = "all" | "unseen" | { turn: string } | { commit: string };
export interface Changes { text: string; generated: string[]; tree: string | null }
export interface Commit { hash: string; time: number; subject: string }

/** What a worker is asked about one session, and what it answers. */
/** The path is another one for each version. */
export interface Artifact { name: string; path: string; size: number; time: number }

export interface Of {
  changes: [{ span: Span; spaces: boolean }, Changes];
  commits: [null, Commit[]];
  files: [null, string[]];
  /** Paths are absolute or within the folder of the session. */
  size: [string, { path: string; size: number }];
  /** At most 256 KiB from there on, as base64. */
  read: [{ path: string; from: number }, { size: number; data: string }];
  /** Answers with the path of the file on the worker. */
  keep: [{ name: string; from: number; data: string }, string];
  commit: [string, string];
  push: [null, null];
  dirty: [null, number];
  pull: [null, PullInfo];
  create_pull: [NewPull, Pull | null];
  merge_pull: [{ number: number; how: "merge" | "squash" | "rebase"; commit: string }, null];
  change_pull: [{ number: number; what: "ready" | "close" | "reopen" }, null];
  pull_log: [Check, string];
  pull_diff: [number, string];
  pull_of: [number, Pull | null];
  /** Sends a whole review. Lines are those of the new file, unless `old`. */
  submit: [{ pull: Pull; review: { verdict: "comment" | "approve" | "request_changes"; text: string; comments: [{ path: string; line: number | null; old: boolean; start: [boolean, number] | null }, string][] } }, null];
  /** An empty text only resolves. */
  reply: [{ pull: Pull; thread: { id: string; resolvable: boolean }; text: string; resolve: boolean }, null];
  pulls: [null, { number: number; title: string; author: string; head: string; url: string; draft: boolean; review: string; day: string }[]];
}

export interface Tree { path: string; origin: string | null; branch: string | null; sessions: string[]; size: number; kept: string | null }
export type Compact = "return" | "before" | "never";
export interface Rules { on: boolean; done_days: number; idle_days: number; compact: Compact }
export interface Project { trusted: boolean; about: { prepare: string | null; copy: string[]; buttons: Record<string, string> } }

/** What a worker is asked, and what it answers. */
export interface Query {
  /** By the id of an agent. May take a few seconds the first time. */
  models: [string, Model[]];
  /** What `@terminal`, `@pr` (`number: null`) and `@pr:12` stand for, as text for the agent. */
  mention: [{ session: string; what: "terminal" | { pull: number | null } }, string];
  folders: [string, { dir: string; git: boolean; folders: [string, boolean][] }];
  clone: [{ address: string; into: string }, string];
  trees: [null, Tree[]];
  tidy: [{ path: string; files: boolean }, null];
  drop_project: [string, null];
  rules: [Rules | null, Rules];
  project: [string, Project];
  trust: [[string, boolean], null];
  terminals: [string, { id: string; command: string | null }[]];
  /** What to tell an agent about another session. */
  history: [string, string];
  talks: [string, Talk[]];
  /** Sources of a project: issues and documents. */
  about: [{ project: string; what: ProjectAsk }, never];
  /** What `Of` answers, for a project instead of a session. Only what is about pull requests. */
  pulls: [{ project: string; what: unknown }, never];
  flows: [null, { flows: FlowFile[]; runs: FlowRun[] }];
  /** `text: null` deletes the file. */
  write_flow: [{ project: string; file: string; text: string | null }, null];
  start_flow: [{ project: string; file: string }, string];
  answer_flow: [{ run: string; step: number; yes: boolean }, null];
  /** For a run that was interrupted or failed: does its step again, or goes on after it. */
  resume_flow: [{ run: string; skip: boolean }, null];
  stop_flow: [string, null];
  seen_flow: [string, null];
  /** Whether the agent hears of failed checks and conflicts of its pull request. `null` only asks. */
  watch: [{ session: string; on: boolean | null }, boolean];
  /** A message for a time to come, a second and the text. `null` only asks, an empty text takes it back. */
  later: [{ session: string; what: [number, string] | null }, [number, string] | null];
}

export interface Key { id: string; kind: "client" | "worker"; name: string; created: number; seen: number; own: boolean }

/** What the host is asked, and what it answers. */
export interface HostQuery {
  offer: ["client" | "worker", { pin: string; code: string; until: number; url: string; link: string; qr: string | null }];
  keys: [null, Key[]];
  revoke: [string, null];
  /** Removes a worker that is offline, with its sessions in the list and its key. */
  forget: [string, null];
  ticket: [{ worker: string; session: string; path: string; shared: boolean }, { path: string; until: number; size: number }];
  /** Opens a port of the worker at the host, only for the address of this device. Answers with the port there. */
  port: [{ worker: string; port: number }, number];
  vault: [null, Vault];
  set_tool: [[string, Tool], null];
  /** Gives a project a server or takes it away. One that all projects have stays as it is. */
  assign: [[string, string, boolean], null];
  set_skill: [[string, Skill], null];
  /** Without a value the old one stays. */
  set_secret: [[string, Secret & { value: string }], null];
  /** Whether the secret of this name has this value. */
  same_secret: [[string, string], boolean];
  /** All or none. Answers with the names that have another value. The last is whether to replace a secret of only this project. */
  add_secrets: [[string, Secret & { value: string }, boolean][], string[]];
  drop: [["tool" | "skill" | "secret", string], null];
  search: [string, { session: string; hits: { item: string; text: string }[] }[]];
  /** What the agent of a session handed over, the newest first. The host has them, without the worker too. */
  artifacts: [string, Artifact[]];
  /** Copies a session to another worker. Answers with the id of the new one. */
  move: [{ session: string; to: string }, string];
}

export type Term =
  | { open: { session: string; id: string; command: string | null; columns: number; rows: number } }
  /** Base64. */
  | { input: string }
  | { size: { columns: number; rows: number } }
  /** So many bytes were drawn. Without this no more come. */
  | { taken: number }
  | { act: Act }
  | "close";
/** Base64, except why it ended. `again` replaces everything that was drawn. */
export type Shown = { again: string } | { more: string } | { ended: string | null } | { view: View } | "beat";

export interface Room { width: number; height: number; scale: number; mobile: boolean }

export type BrowserInput =
  | { move: { x: number; y: number; held: boolean } }
  | { down: { x: number; y: number; clicks: number } }
  | { up: { x: number; y: number; clicks: number } }
  | { wheel: { x: number; y: number; dx: number; dy: number } }
  | { text: string }
  | { compose: string }
  | { key: { key: string; modifiers: number } };

/** Sent over `/ws/terminal` as `{ act: … }`. The first one says what is looked at. */
export type Act =
  | { browser: { session: string; room: Room } }
  | { device: { session: string; room: Room } }
  | { room: Room }
  | "taken"
  | { input: BrowserInput }
  | { tab: string }
  | { open: string }
  | { go: string }
  | { step: number }
  | "reload"
  | { close: string }
  | { answer: { accept: boolean; text: string | null } }
  | { choose: number | null }
  | { give: string[] }
  | { pick: { x: number; y: number } }
  | "picture"
  | "record"
  | { start: string }
  | { touch: { x: number; y: number; down: boolean } }
  | { key: string }
  | { type: string }
  | "rotate"
  | { stop: string }
  | "release"
  | "log";

/** Comes back over `/ws/terminal` as `{ view: … }`. */
export type View =
  | { about: BrowserAbout | DeviceAbout }
  | { frame: { data: string; width: number; height: number } }
  | { element: { selector: string; html: string; components: string[]; rect: [number, number, number, number] } | null }
  | { picture: string }
  | { record: BrowserRecord | { lines: string[]; crashes: number } }
  | { problem: string };

export interface BrowserTab {
  id: string;
  url: string;
  title: string;
  loading: boolean;
  /** CSS pixels, which are also those of the input. */
  size: [number, number];
  mobile: boolean;
  /** The agent uses it right now. */
  busy: boolean;
  agent: boolean;
  crashed: boolean;
  dialog: { kind: string; text: string; answer: string } | null;
  choice: { place: [number, number, number, number]; options: { text: string; group: string; chosen: boolean; disabled: boolean }[]; turn: number } | null;
  /** The page waits for files: whether it takes many. */
  files: boolean | null;
  pointer: { x: number; y: number; turn: number } | null;
  errors: number;
}

export interface BrowserAbout { available: boolean; tab: string; tabs: BrowserTab[] }

export interface BrowserRecord {
  lines: { level: "info" | "warning" | "error"; text: string; place: string }[];
  loads: { method: string; url: string; kind: string; status: number; failure: string; bytes: number; time: number | null }[];
}

export interface DeviceAbout {
  available: boolean;
  /** Why this computer cannot run an emulator. */
  obstacle: string | null;
  devices: { id: string; name: string; version: string; on: boolean }[];
  screen: {
    id: string;
    name: string;
    size: [number, number];
    phase: "starting" | "booting" | "ready" | "stopping" | "failed";
    error: string | null;
    /** An agent wants to go on and waits until the person is done, which "release" says. */
    waiting: boolean;
    /** What the agent pressed last, in parts of the upright screen. */
    mark: { area: [number, number, number, number]; name: string } | null;
    crashes: number;
  } | null;
}

/** A limit of the subscription: `used` in percent, `resets` a second. */
export interface Limit { minutes: number; used: number; resets: number; full: boolean }

/** `url` or `command`. `${secret:NAME}` in a value of `env` or `headers` stands for a secret. No projects means all. */
export interface Tool { url: string; command: string; env: Record<string, string>; headers: Record<string, string>; projects: string[]; unassigned?: boolean }
export interface Skill { about: string; text: string; projects: string[] }
/** With `give` the agent gets the value if the person agrees. Otherwise the host adds `header` (`{}` is the value,
 * empty is `Authorization: Bearer {}`) to requests to `sites`. */
export interface Secret { sites: string[]; header: string; give: boolean; projects: string[] }
export interface Vault {
  tools: Record<string, Tool>;
  skills: Record<string, Skill>;
  secrets: Record<string, Secret>;
  uses: { secret: string; by: string; time: number; session: string; title: string | null }[];
}

export type ProjectAsk =
  | { sources: Sources | null }
  | "issues"
  | { issue: string }
  | { comment: { issue: string; text: string } }
  | { close: string }
  | "docs"
  | { doc: string };
export interface Sources { issues: "github" | "linear" | "none"; team: string; docs: string | null }
export interface Issue {
  id: string;
  name: string;
  title: string;
  url: string;
  updated: string;
  author: string | null;
  labels: string[];
  assignees: string[];
  state: string;
  /** Only when one is asked for. */
  text: string | null;
  comments: { author: string | null; text: string; time: string }[];
}

export interface FlowStep { name: string | null; agent: string | null; run: string | null; ask: string | null; with: string | null; model: string | null; worktree: boolean | null }
export interface Flow { name: string; when: { schedule: string | null; webhook: boolean; pull: boolean; issue: boolean }; steps: FlowStep[] }
export interface FlowFile { project: string; file: string; text: string; hook: string | null; trusted: boolean; next: number | null; error: string | null; flow: Flow | null }
export interface FlowRun {
  id: string;
  project: string;
  file: string;
  flow: Flow;
  /** What started it: empty for a person, a schedule, `webhook`, `pull #12` or `issue #7`. */
  cause: string;
  input: string;
  started: number;
  state: "running" | "waiting" | "interrupted" | "failed" | "done" | "stopped";
  seen?: boolean;
  /** Of the steps that are over. The step at `done.length` goes on now. */
  done: { output: string; session: string | null; from: number; to: number; failed: boolean; skipped?: boolean }[];
  session: string | null;
  since: number;
}
