import type { Row } from "./wire";
import { t } from "./words";

export function doneLabel(row: Row): string {
  if (row.archived) return t("Вернуть в работу");
  return row.state === "running" || row.state === "waiting" || row.commands ? t("Остановить и завершить") : t("Убрать в завершённые");
}
