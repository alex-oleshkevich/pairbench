class Clock {
  now = $state(Date.now());
  constructor() {
    setInterval(() => (this.now = Date.now()), 30_000);
  }
}
export const clock = new Clock();

const DAY = new Intl.DateTimeFormat("ru", { weekday: "short" });
const DATE = new Intl.DateTimeFormat("ru", { day: "numeric", month: "short" });

/** How long ago a second of Unix time was. */
export function ago(time: number): string {
  const seconds = Math.max(0, clock.now / 1000 - time);
  if (seconds < 60) return "сейчас";
  if (seconds < 3600) return `${Math.floor(seconds / 60)} мин`;
  if (seconds < 86400) return `${Math.floor(seconds / 3600)} ч`;
  if (seconds < 172800) return "вчера";
  return (seconds < 604800 ? DAY : DATE).format(time * 1000);
}

export function folderName(path: string): string {
  return path.split("/").pop() || path;
}

export function bytes(count: number): string {
  const units = ["Б", "КБ", "МБ", "ГБ"];
  let at = 0;
  while (count >= 1000 && at < units.length - 1) {
    count /= 1000;
    at++;
  }
  return `${count >= 10 || !at ? Math.round(count) : count.toFixed(1)} ${units[at]}`;
}

/** 1 файл, 2 файла, 5 файлов. */
export function many(count: number, one: string, few: string, more: string): string {
  const [ten, hundred] = [count % 10, count % 100];
  const word = ten === 1 && hundred !== 11 ? one : ten >= 2 && ten <= 4 && (hundred < 12 || hundred > 14) ? few : more;
  return `${count} ${word}`;
}
