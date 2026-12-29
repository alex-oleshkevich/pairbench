export type Theme = "" | "light" | "dark";

const KEY = "pairbench.theme";

export function theme(): Theme {
  const kept = localStorage.getItem(KEY);
  return kept === "light" || kept === "dark" ? kept : "";
}

export function applyTheme(next: Theme = theme()) {
  if (next) localStorage.setItem(KEY, next);
  else localStorage.removeItem(KEY);
  document.documentElement.style.colorScheme = next;
}
