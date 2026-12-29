import { link } from "./link.svelte";
import type { Row } from "./wire";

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
  if (row.state === old.state) return null;
  if (row.state === "waiting") return "Ждёт вас";
  if (row.state === "failed") return "Ошибка";
  // The host counts a session in a hidden tab as looked at, so it never becomes unread.
  if (row.state === "ready" && (row.unread || (row.id === link.current && document.hidden))) return "Готово";
  return null;
}

link.heard = (row, old) => {
  if (!notify.on || !old) return;
  if (!document.hidden && (row.id === link.current || row.id === link.beside)) return;
  const body = news(row, old);
  if (!body) return;
  try {
    const shown = new Notification(row.title || "Новая сессия", { body, tag: row.id });
    shown.onclick = () => {
      window.focus();
      link.go(row.id);
      shown.close();
    };
  } catch {
    // Chrome on Android shows them only through a service worker.
  }
};

$effect.root(() => {
  $effect(() => {
    const count = [...link.rows.values()].filter((r) => !r.beside && !r.archived && (r.state === "waiting" || r.unread)).length;
    document.title = count ? `(${count}) Pairbench` : "Pairbench";
  });
});
