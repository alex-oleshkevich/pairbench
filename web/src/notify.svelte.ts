import { askWorker } from "./api";
import { openRun } from "./Flows.svelte";
import { link } from "./link.svelte";
import { flowNews, newsRun, ready } from "./rules";
import { view } from "./view.svelte";
import type { Row } from "./wire";
import { t } from "./words";

const KEY = "pairbench.notify";

class Notify {
  can = "Notification" in window;
  permission = $state(this.can ? Notification.permission : "denied");
  wanted = $state(localStorage.getItem(KEY) === "1");

  get on() {
    return this.wanted && this.permission === "granted";
  }

  async set(wanted: boolean) {
    if (wanted && this.can) this.permission = await Notification.requestPermission();
    this.wanted = wanted && this.permission === "granted";
    localStorage.setItem(KEY, this.wanted ? "1" : "0");
  }
}

export const notify = new Notify();

function news(row: Row, old: Row): string | null {
  if (ready(row) ? ready(old) : row.state === old.state) return null;
  if (row.state === "waiting") return t("Ждёт вас");
  if (row.state === "failed") return t("Ошибка");
  // The host counts a session in a hidden tab as looked at, so it never becomes unread.
  if (ready(row) && (row.unread || (row.id === link.current && document.hidden))) return t("Готово");
  return null;
}

link.heard = (row, old) => {
  if (!notify.on || !old) return;
  if (!document.hidden && (row.id === link.current || row.id === link.beside)) return;
  const body = news(row, old);
  if (body) show(row.title || t("Новая сессия"), body, row.id, () => link.go(row.id));
};

link.heardWorker = async (worker, old) => {
  const what = flowNews(old, worker);
  if (!notify.on || !what || (!document.hidden && view.screen === "flows")) return;
  const title = what === "waiting" ? t("Воркфлоу ждёт ответа") : t("Воркфлоу не выполнен");
  const run = await askWorker(worker.name, "flows", null).then(({ runs }) => newsRun(runs, what) ?? null, () => undefined);
  // Somebody has dealt with it on another device.
  if (run === null) return;
  show(title, run?.flow.name || run?.file || worker.name, `flows ${worker.name}`, () => {
    openRun(worker.name, run?.id);
    view.settings = null;
    view.screen = "flows";
  });
};

function show(title: string, body: string, tag: string, open: () => void) {
  try {
    const shown = new Notification(title, { body, tag });
    shown.onclick = () => {
      window.focus();
      open();
      shown.close();
    };
  } catch {
    // Chrome on Android shows them only through a service worker.
  }
}

$effect.root(() => {
  $effect(() => {
    const count = [...link.rows.values()].filter((r) => !r.beside && (r.state === "waiting" || (!r.archived && r.unread))).length;
    document.title = count ? `(${count}) Pairbench` : "Pairbench";
  });
});
