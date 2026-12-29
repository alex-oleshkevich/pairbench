import { handed } from "./handed";
import type { Head, Item, Place, Step } from "./wire";

/** One item, so that a word more in an answer only redraws that answer. */
export class Entry {
  item: Item = $state.raw()!;
  /** Stays the same while an answer grows, so that nobody walks the conversation for it. */
  handed = $derived(handed(this.item));

  constructor(item: Item) {
    this.item = item;
  }
}

/** A session as the host has it, as far as this client has heard. */
export class Copy {
  head: Head | null = $state.raw(null);
  entries: Entry[] = $state.raw([]);
  place: Place = { epoch: "", number: 0 };

  /** Returns false if something before this step is missing. */
  apply({ epoch, from, to, update }: Step): boolean {
    const known = epoch === this.place.epoch;
    if (known && to <= this.place.number) return true;
    if (!update.all && !(known && from <= this.place.number)) return false;
    if (update.head) this.head = update.head;
    let entries = update.all ? [] : this.entries;
    for (const [index, change] of update.items) {
      const entry = entries[index];
      if ("whole" in change) {
        if (entry) entry.item = change.whole;
        else {
          if (entries === this.entries) entries = [...entries];
          entries.push(new Entry(change.whole));
        }
      } else if (entry) {
        entry.item = grown(entry.item, change.more.text, change.more.updated);
      }
    }
    this.entries = entries;
    this.place = { epoch, number: to };
    return true;
  }
}

function grown(item: Item, text: string, updated: number): Item {
  if (item.kind === "tool") return { ...item, updated, output: (item.output ?? "") + text };
  return { ...item, updated, text: item.text + text };
}
