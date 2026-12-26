/**
 * The retry keys of writes that may have been done and were not answered, held
 * for a server and a workspace, past the session and past the app.
 *
 * One rule: a key is let go only for the person whose write was answered. The
 * server names a retry by the person and the key together
 * (src/platform/src/once.rs), so two persons who send the same share a key and
 * each waits for an answer of their own.
 *
 * The keys lie in the phone's safe, each with a digest of the part and what it
 * sent, those who sent it, and the time. A digest of a short text is guessed by
 * whoever can read it, so it is not left in the app's plain files, where what
 * was removed can be read for a while besides. A person is only ever written as
 * a digest with the random key, which tells nothing: so who was answered is
 * written in the plain files, and holds when the safe takes no change.
 */

import type { Place } from "./address";
import { turns, type WriteStore } from "./vault";
import { SERVER_KEEPS_MS, newKey, type Attempt } from "../../web/src/write-key";

/** How many may wait in a workspace. None is thrown away for another. */
const MOST = 20;

interface Kept {
  /** The digest of what was sent, and after it `markOf` each who sent it. */
  id: string;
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
  /** Whether the phone will know of it after the app was closed. */
  settle(attempt: Attempt): Promise<boolean>;
}

export interface Unresolved {
  /** As the app opens: what the server has forgotten goes. */
  settle(): Promise<void>;
  /** The key for `who` to send this with, stored if the safe takes it. "look"
   *  when nobody can say whether the same is waiting, or it waited for more than
   *  a day: the person is told first, and what they send after that is a new
   *  write. A number when that many wait and there is no room for another. */
  take(place: Place, slot: string, payload: string, who: string): Promise<Taken | "look" | number>;
  /** The session that sent as `own` is this person's: what it sent, and what of
   *  it was answered, is theirs from now on. */
  named(place: Place, own: string, person: string): Promise<void>;
}

const isKept = (each: unknown): each is Kept => {
  const { id, key, at } = (each ?? {}) as Partial<Record<keyof Kept, unknown>>;
  return (
    /^[0-9a-f]{64}( [0-9a-f]{64})*$/.test(String(id)) &&
    /^[0-9a-f]{32}$/.test(String(key)) &&
    Number.isFinite(at)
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

export async function digest(text: string): Promise<string> {
  const bytes = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return Array.from(new Uint8Array(bytes), (byte) => byte.toString(16).padStart(2, "0")).join("");
}

const markOf = (who: string, { key }: { readonly key: string }): Promise<string> =>
  digest(`${who}\0${key}`);

/** One workspace's. */
class Held {
  readonly #store: WriteStore;
  readonly #of: string;
  /** The `id` the safe has of each. */
  readonly #stored = new WeakMap<Kept, string>();
  /** The marks of those who were answered, and as the plain storage has them. */
  #answered = new Set<string>();
  #noted = "";
  /** Who was told to look, and of what, with what they sent of it since: all
   *  from before is over for them, and what they send next is a new write. */
  readonly #told = new Map<string, Set<Kept>>();
  /** The person of each session that was named late, and the mark of the person
   *  for the session's own on each key. */
  readonly #persons = new Map<string, string>();
  readonly #marks = new Map<string, string>();
  /** What waits for the safe is not overtaken by what changes who sent it. */
  readonly #inTurn = turns();
  #all: Kept[] = [];
  #isRead = false;
  #timer: ReturnType<typeof setTimeout> | undefined;

  constructor(store: WriteStore, of: string) {
    this.#store = store;
    this.#of = of;
  }

  load(): Promise<void> {
    return this.#inTurn(() => this.#load());
  }

  named(own: string, person: string): Promise<void> {
    return this.#inTurn(async () => {
      this.#persons.set(own, person);
      for (const [ask, since] of [...this.#told]) {
        if (!ask.endsWith(` ${own}`)) continue;
        const theirs = `${ask.slice(0, -own.length)}${person}`;
        this.#told.delete(ask);
        this.#told.set(theirs, new Set([...(this.#told.get(theirs) ?? []), ...since]));
      }
      await this.#load();
      if (await this.#rename()) await this.#keep();
    });
  }

  /** Puts the person where a session wrote its own name. Whether any was there. */
  async #rename(): Promise<boolean> {
    let found = false;
    for (const [own, person] of this.#persons) {
      for (const each of this.#all) {
        const mark = await markOf(own, each);
        const theirs = await markOf(person, each);
        if (!each.id.includes(mark)) continue;
        found = true;
        this.#marks.set(mark, theirs);
        const parts = each.id.split(" ").map((part) => (part === mark ? theirs : part));
        each.id = [...new Set(parts)].join(" ");
        if (this.#answered.has(mark)) this.#answered.add(theirs);
      }
    }
    if (found) this.#all = this.#all.filter((each) => !this.#isOver(each));
    return found;
  }

  /** Once; a safe that refused is asked again the next time. */
  async #load(): Promise<void> {
    if (this.#isRead) return;
    const got = await this.#store.read(this.#of);
    if (this.#isRead || got === "refused") return;
    this.#isRead = true;
    this.#noted = got.answered;
    for (const mark of got.answered.split(" ")) if (mark !== "") this.#answered.add(mark);
    const found = read(got.text);
    for (const each of found) this.#stored.set(each, each.id);
    this.#all = [...found.filter((each) => this.#isLive(each) && !this.#isOver(each)), ...this.#all];
    await this.#rename();
    if (got.text !== null || got.answered !== "") await this.#keep();
  }

  #isLive(each: Kept): boolean {
    const now = Date.now();
    if (each.at > now) {
      each.at = now;
      each.unsure = true;
    }
    return now - each.at < SERVER_KEEPS_MS;
  }

  /** Whether everybody who sent it was answered. */
  #isOver({ id }: Kept): boolean {
    const [, ...senders] = id.split(" ");
    return senders.length > 0 && senders.every((mark) => this.#answered.has(mark));
  }

  /** Stores what the server still knows, and again when the next one is old.
   *  Whether the phone has now written down who was answered. */
  async #keep(): Promise<boolean> {
    // What a safe that did not open has in it is not written over, and nothing
    // of this session is in it.
    if (!this.#isRead) return true;
    // First, and by itself: it holds when the safe refuses.
    const noted = await this.#note();
    const live = this.#all.filter((each) => this.#isLive(each));
    clearTimeout(this.#timer);
    if (live.length > 0) {
      const next = Math.min(...live.map((each) => each.at)) + SERVER_KEEPS_MS - Date.now();
      this.#timer = setTimeout(() => void this.#keep(), next);
    }
    const ids = live.map((each) => each.id);
    const text = live.length > 0 ? JSON.stringify(live) : null;
    if (!(await this.#store.keep(this.#of, text))) return noted;
    live.forEach((each, n) => this.#stored.set(each, ids[n]!));
    // A mark goes once no key it is about is left.
    const left = [...ids, ...this.#all.map((each) => each.id)].join(" ");
    this.#answered = new Set([...this.#answered].filter((mark) => left.includes(mark)));
    return this.#note();
  }

  async #note(): Promise<boolean> {
    const marks = [...this.#answered].join(" ");
    if (marks === this.#noted) return true;
    const done = await this.#store.answer(this.#of, marks);
    if (done) this.#noted = marks;
    return done;
  }

  take(sent: string, who: string): Promise<Taken | "look" | number> {
    return this.#inTurn(() => this.#take(sent, this.#persons.get(who) ?? who));
  }

  async #take(sent: string, who: string): Promise<Taken | "look" | number> {
    await this.#load();
    const ask = `${sent} ${who}`;
    const told = this.#told.get(ask);
    const waiting: [Kept, string][] = [];
    for (const each of this.#all) {
      if (!each.id.startsWith(sent) || told?.has(each) === false) continue;
      const mark = await markOf(who, each);
      if (!this.#answered.has(mark)) waiting.push([each, mark]);
    }
    const own = waiting.filter(([each, mark]) => each.id.includes(mark));
    const same = own.length > 0 ? own : waiting;
    const fresh = same.length === 0;
    // Nobody can say what is in a safe that does not open, which of two it was,
    // or whether the server still knows an old one.
    if (
      (fresh && !this.#isRead && told === undefined) ||
      same.length > 1 ||
      same.some(([each]) => !this.#isLive(each))
    ) {
      this.#told.set(ask, new Set());
      return "look";
    }
    const live = this.#all.filter((each) => this.#isLive(each)).length;
    if (fresh && live >= MOST) return live;
    const made: Kept = { id: sent, key: newKey(), at: Date.now() };
    const [mine, mark] = same[0] ?? [made, await markOf(who, made)];
    if (!mine.id.includes(mark)) mine.id += ` ${mark}`;
    if (fresh) this.#all = [...this.#all, mine];
    told?.add(mine);
    if (this.#stored.get(mine) !== mine.id) await this.#keep();
    // The server may name the session while this is on its way.
    const marks = (): string[] => [mark, this.#marks.get(mark) ?? mark];
    return {
      key: mine.key,
      fresh,
      until: mine.at + SERVER_KEEPS_MS,
      once: () =>
        this.#isLive(mine) &&
        mine.unsure !== true &&
        marks().some((each) => this.#stored.get(mine)?.includes(each) === true) &&
        this.#all.includes(mine),
      settle: async (attempt) => {
        if (attempt === "uncertain") return true;
        for (const each of marks()) this.#answered.add(each);
        this.#all = this.#all.filter((each) => !this.#isOver(each));
        return this.#keep();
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
    take: async (place, slot, payload, who) =>
      heldOf(`${place.origin} ${place.key}`).take(await digest(`${slot}\0${payload}`), who),
    named: (place, own, person) => heldOf(`${place.origin} ${place.key}`).named(own, person),
  };
}
