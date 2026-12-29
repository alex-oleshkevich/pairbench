import { askHost } from "./api";
import type { Artifact } from "./wire";

/** Of the session on screen. */
class Artifacts {
  #list = $state.raw<Artifact[] | null>(null);
  #session = $state("");
  #asked = 0;

  /** `null` as long as nothing is known. */
  of(session: string): Artifact[] | null {
    return session === this.#session ? this.#list : null;
  }

  async load(session: string) {
    const mine = ++this.#asked;
    if (session !== this.#session) [this.#session, this.#list] = [session, null];
    try {
      const list = await askHost("artifacts", session);
      if (mine === this.#asked) this.#list = list;
    } catch (e) {
      // An older host has none.
      console.warn(e);
    }
  }
}

export const artifacts = new Artifacts();
