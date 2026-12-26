/**
 * The retry keys of writes that may have been done and were not answered. The
 * server names a retry by the person and the key together
 * (src/platform/src/once.rs), so one that a person made is a new one when
 * another sends it, and nothing here asks who is signed in: the keys are held
 * for a server and a workspace, past the session and past the app.
 *
 * They lie in the phone's safe, each with a digest of the part and what it
 * sent, and the time. A digest of a short text is guessed by whoever can read
 * it, so it is not left in the app's plain files, where what was removed can be
 * read for a while besides.
 */

import type { Place } from "./address";
import type { WriteStore } from "./vault";
import { SERVER_KEEPS_MS, newKey, type Attempt } from "../../web/src/write-key";

/** How many are held for a workspace; the oldest goes first. */
const MOST = 20;

interface Kept {
  readonly id: string;
  readonly key: string;
  /** When it was made, before the first request with it left. */
  at: number;
  /** The clock was set back since, so how old it is nobody knows. */
  unsure?: true;
}

/** The key of one write. */
export interface Taken {
  readonly key: string;
  /** Whether no attempt before this one had it. */
  readonly fresh: boolean;
  /** When the server may have forgotten it. */
  readonly until: number;
  /** Whether sending the same again is sure not to do it twice, now and after
   *  the app was closed. */
  once(): boolean;
  settle(attempt: Attempt): void;
}

export interface Unresolved {
  /** As the app opens: what the server has forgotten goes. */
  settle(): Promise<void>;
  /** The key to send this with, stored if the safe takes it. `null` when the
   *  same was sent more than a day ago and never answered: the person is told
   *  first, and what they send after that is a new write. */
  take(place: Place, slot: string, payload: string): Promise<Taken | null>;
}

const isKept = (each: unknown): each is Kept => {
  const { id, key, at } = (each ?? {}) as Partial<Record<keyof Kept, unknown>>;
  return (
    /^[0-9a-f]{64}$/.test(String(id)) && /^[0-9a-f]{32}$/.test(String(key)) && Number.isFinite(at)
  );
};

/** What the safe had. Anything else than what is written here is nothing. */
function read(text: string | null): Kept[] {
  try {
    const all: unknown = JSON.parse(text ?? "[]");
    return Array.isArray(all) ? all.filter(isKept) : [];
  } catch {
    return [];
  }
}

async function digest(text: string): Promise<string> {
  const bytes = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return Array.from(new Uint8Array(bytes), (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** One workspace's. */
class Held {
  readonly #store: WriteStore;
  readonly #of: string;
  /** Those the safe has too. */
  readonly #stored = new WeakSet<Kept>();
  #all: Kept[] = [];
  #isRead = false;
  #timer: ReturnType<typeof setTimeout> | undefined;

  constructor(store: WriteStore, of: string) {
    this.#store = store;
    this.#of = of;
  }

  /** Once; a safe that refused is asked again the next time. */
  async load(): Promise<void> {
    if (this.#isRead) return;
    const text = await this.#store.read(this.#of);
    if (this.#isRead || text === "refused") return;
    this.#isRead = true;
    const found = read(text).filter(({ id }) => !this.#all.some((each) => each.id === id));
    for (const each of found) this.#stored.add(each);
    this.#all = [...found, ...this.#all];
    this.#all = this.#all.filter((each) => this.#isLive(each)).slice(-MOST);
    if (text !== null) await this.#keep();
  }

  #isLive(each: Kept): boolean {
    const now = Date.now();
    if (each.at > now) {
      each.at = now;
      each.unsure = true;
    }
    return now - each.at < SERVER_KEEPS_MS;
  }

  /** Stores what the server still knows, and again when the next one is old. */
  async #keep(): Promise<void> {
    // What a safe that did not open has in it is not written over.
    if (!this.#isRead) return;
    const live = this.#all.filter((each) => this.#isLive(each));
    clearTimeout(this.#timer);
    if (live.length > 0) {
      const next = Math.min(...live.map((each) => each.at)) + SERVER_KEEPS_MS - Date.now();
      this.#timer = setTimeout(() => void this.#keep(), next);
    }
    if (await this.#store.keep(this.#of, live.length > 0 ? JSON.stringify(live) : null)) {
      for (const each of live) this.#stored.add(each);
    }
  }

  #drop(kept: Kept): void {
    if (!this.#all.includes(kept)) return;
    this.#all = this.#all.filter((each) => each !== kept);
    void this.#keep();
  }

  async take(id: string): Promise<Taken | null> {
    await this.load();
    let kept = this.#all.find((each) => each.id === id);
    if (kept !== undefined && !this.#isLive(kept)) {
      this.#drop(kept);
      return null;
    }
    const fresh = kept === undefined;
    kept ??= { id, key: newKey(), at: Date.now() };
    if (fresh) this.#all = [...this.#all, kept].slice(-MOST);
    if (!this.#stored.has(kept)) await this.#keep();
    const mine = kept;
    return {
      key: mine.key,
      fresh,
      until: mine.at + SERVER_KEEPS_MS,
      once: () =>
        this.#isLive(mine) &&
        mine.unsure !== true &&
        this.#stored.has(mine) &&
        this.#all.includes(mine),
      settle: (attempt) => {
        if (attempt !== "uncertain") this.#drop(mine);
      },
    };
  }
}

export function createUnresolved(store: WriteStore): Unresolved {
  const places = new Map<string, Held>();
  const heldOf = (of: string): Held => {
    const held = places.get(of) ?? new Held(store, of);
    places.set(of, held);
    return held;
  };
  return {
    async settle() {
      for (const of of await store.all()) await heldOf(of).load();
    },
    take: async (place, slot, payload) =>
      heldOf(`${place.origin} ${place.key}`).take(await digest(`${slot}\0${payload}`)),
  };
}
