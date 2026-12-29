import { t } from "./words";

// Not in the DOM types of TypeScript.
const Recognition = (globalThis as any).SpeechRecognition ?? (globalThis as any).webkitSpeechRecognition;

export const canDictate = !!Recognition;

const PROBLEMS: Record<string, string> = {
  "not-allowed": t("Браузер не дал доступ к микрофону."),
  "service-not-allowed": t("Браузер не дал распознавать речь."),
  "audio-capture": t("Микрофон не найден."),
  network: t("Нет связи со службой распознавания."),
  "language-not-supported": t("Этот язык браузер не распознаёт."),
};

export class Dictation {
  on = $state(false);
  text = $state("");
  seconds = $state(0);
  problem = $state("");
  #engine: any = null;
  #timer = 0;

  start() {
    this.text = this.problem = "";
    this.seconds = 0;
    let before = "";
    const engine = (this.#engine = new Recognition());
    engine.lang = navigator.languages.some((l) => l.startsWith("ru")) ? "ru-RU" : navigator.language;
    engine.continuous = engine.interimResults = true;
    engine.onresult = (event: { results: ArrayLike<ArrayLike<{ transcript: string }>> }) => {
      if (engine !== this.#engine) return;
      const heard = Array.from(event.results, (result) => result[0]!.transcript.trim());
      this.text = [before, ...heard].filter(Boolean).join(" ");
    };
    engine.onerror = (event: { error: string }) => {
      if (engine !== this.#engine || event.error === "no-speech") return;
      this.problem = PROBLEMS[event.error] ?? event.error;
      this.#halt();
    };
    // Browsers stop by themselves after a silence, and a new run has results of its own.
    engine.onend = () => {
      if (engine !== this.#engine) return;
      before = this.text;
      engine.start();
    };
    engine.start();
    this.on = true;
    this.#timer = window.setInterval(() => this.seconds++, 1000);
  }

  #halt() {
    const engine = this.#engine;
    this.#engine = null;
    clearInterval(this.#timer);
    engine?.abort();
  }

  stop(): string {
    this.#halt();
    this.on = false;
    return this.text;
  }
}
