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

export function bytes(count: number): string {
  const units = [t("Б"), t("КБ"), t("МБ"), t("ГБ")];
  let at = 0;
  while (count >= 1000 && at < units.length - 1) {
    count /= 1000;
    at++;
  }
  return `${(count >= 10 || !at ? Math.round(count) : count).toLocaleString(language, { maximumFractionDigits: 1 })} ${units[at]}`;
}

/** Dollars. Less than a cent is never shown as nothing. */
export function money(value: number): string {
  const sum = t("{0} $", Math.max(value, 0.01).toLocaleString(language, { minimumFractionDigits: 2, maximumFractionDigits: 2 }));
  return value < 0.01 ? `< ${sum}` : sum;
}

export { many } from "./words";
export { folderName } from "./rules";

export function since(time: number): string {
  const seconds = clock.now / 1000 - time;
  return seconds >= 60 && seconds < 86400 ? t("{0} назад", ago(time)) : ago(time);
}
