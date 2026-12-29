import { language, t } from "./words";

class Clock {
  now = $state(Date.now());
  constructor() {
    setInterval(() => (this.now = Date.now()), 30_000);
  }
}
export const clock = new Clock();

const DAY = new Intl.DateTimeFormat(language, { weekday: "short" });
const DATE = new Intl.DateTimeFormat(language, { day: "numeric", month: "short" });

/** How long ago a second of Unix time was. */
export function ago(time: number): string {
  const seconds = Math.max(0, clock.now / 1000 - time);
  if (seconds < 60) return t("сейчас");
  if (seconds < 3600) return t("{0} мин", Math.floor(seconds / 60));
  if (seconds < 86400) return t("{0} ч", Math.floor(seconds / 3600));
  if (seconds < 172800) return t("вчера");
  return (seconds < 604800 ? DAY : DATE).format(time * 1000);
}

export function folderName(path: string): string {
  return path.replace(/(?!^)\/+$/, "").split("/").pop() || path;
}

export function bytes(count: number): string {
  const units = [t("Б"), t("КБ"), t("МБ"), t("ГБ")];
  let at = 0;
  while (count >= 1000 && at < units.length - 1) {
    count /= 1000;
    at++;
  }
  return `${count >= 10 || !at ? Math.round(count) : count.toFixed(1)} ${units[at]}`;
}

export { many } from "./words";
