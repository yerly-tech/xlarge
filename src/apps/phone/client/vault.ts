import type { Place } from "./address";

/**
 * Where a session's token is kept: the phone's own safe, the Keychain on iOS
 * and a key of the Keystore on Android (`../safe`). One token per server and
 * workspace.
 *
 * The app's plain storage has an entry of the same name that says only that
 * the token is in the safe. What the safe holds without that entry is not read
 * and is dropped: iOS keeps an app's Keychain items when the app is removed,
 * and a safe may refuse to remove one.
 *
 * A safe that refuses is not a safe without a token: a locked phone refuses
 * too. So a refusal to read drops nothing and is said to the caller, and the
 * token is there when the phone is unlocked. A token the safe does not take
 * lasts as long as the app is open and is written nowhere.
 *
 * What is asked of a vault is done one after the other, in the order it was
 * asked: a token that is forgotten while it is being kept is gone at the end.
 *
 * Who sends in a session is kept with its token, in the same item, and so goes
 * with it. A session nobody has named yet, and one an older build kept, is the
 * token alone.
 *
 * The retry keys of writes that may have been done (`unresolved.ts`) lie beside
 * the tokens, in the same way and under names of their own. No session's end
 * touches them.
 */
export interface SessionVault {
  /** The session, `null` when there is none, "refused" when the safe did not say. */
  read(place: Place): Promise<Session | null | "refused">;
  /** Whether the session will be there the next time the app opens. */
  keep(place: Place, token: string, names?: Names): Promise<boolean>;
  /** Whether these names are kept with the token that is there. Without one
   *  nothing is, and a safe that refuses still has the token as it was. */
  name(place: Place, token: string, names: Names): Promise<boolean>;
  forget(place: Place): Promise<void>;
}

/** Who sends in a session. It is for retry keys alone (`unresolved.ts`): a digest
 *  is no e-mail, and nobody's pages or typed text are opened for one. */
export interface Names {
  /** The session's own name, random, for when the server had not said a person. */
  readonly own?: string;
  /** A digest of the person the server said last. */
  readonly person?: string;
}

export interface Session extends Names {
  readonly token: string;
}

/** One text for each server and workspace, named by both. */
export interface WriteStore {
  /** Those that have one. */
  all(): Promise<string[]>;
  /** The text, and what `answer` wrote beside it. "refused" when there may be
   *  a text and the phone does not give it. */
  read(of: string): Promise<{ text: string | null; answered: string } | "refused">;
  /** Whether the text, or with `null` that there is none, is kept. What was
   *  there before stays when the safe refuses. */
  keep(of: string, text: string | null): Promise<boolean>;
  /** Whether this is written in the app's plain storage, where it needs no
   *  safe. The empty one leaves nothing there. */
  answer(of: string, answered: string): Promise<boolean>;
}

export interface Vault extends SessionVault {
  readonly writes: WriteStore;
  /** As the app opens: tokens an earlier version wrote in the clear move into
   *  the safe, and what an earlier installation left there goes. */
  settle(): Promise<void>;
}

/** The app's plain storage, as nsh's `Storage` is. */
export interface Files {
  getItem(name: string): Promise<string | null>;
  setItem(name: string, value: string): Promise<void>;
  removeItem(name: string): Promise<void>;
  keys(): Promise<string[]>;
}

/** The phone's safe, as `phone-safe` hands it on. Each call may refuse. */
export interface PhoneSafe {
  read(name: string): Promise<string | null>;
  keep(name: string, secret: string): Promise<void>;
  remove(name: string): Promise<void>;
  clear(): Promise<void>;
}

const SESSION = "session ";
const WRITES = "writes ";
const ANSWERED = "answered ";
const IN_SAFE = "in the safe";
const REWRITE = "rewrite";
const slot = (place: Place): string => `${SESSION}${place.origin} ${place.key}`;

const written = (token: string, names: Names): string =>
  names.own === undefined && names.person === undefined ? token : JSON.stringify({ token, ...names });

/** What `written` wrote. Anything else is a token. */
function sessionOf(text: string): Session {
  let all: Partial<Record<keyof Session, unknown>> | null;
  try {
    all = JSON.parse(text) as typeof all;
  } catch {
    return { token: text };
  }
  const { token, own, person } = all ?? {};
  if (typeof token !== "string") return { token: text };
  return {
    token,
    ...(typeof own === "string" && { own }),
    ...(typeof person === "string" && { person }),
  };
}

/** Does what it is given one after the other, in the order it was given. */
export function turns(): <T>(work: () => Promise<T>) => Promise<T> {
  let last: Promise<unknown> = Promise.resolve();
  return (work) => {
    const mine = last.then(work, work);
    last = mine;
    return mine;
  };
}

/** Whether the safe did it. Why it did not is not said anywhere, since what a
 *  safe says of a refusal is not ours to vouch for. */
async function done(work: () => Promise<void>): Promise<boolean> {
  try {
    await work();
    return true;
  } catch {
    return false;
  }
}

export function createVault(files: Files, safe: PhoneSafe): Vault {
  const inTurn = turns();

  /**
   * Makes nsh write its storage file anew. nsh 0.10.1 appends each change to
   * `storage.log` and starts that file over only when it would pass 64 KiB and
   * the size of `storage.json`; until then a value that was removed can still
   * be read in it. Twice, since `storage.json` may hold the first one.
   */
  async function rewriteFile(): Promise<void> {
    for (let n = 0; n < 2; n += 1) await files.setItem(REWRITE, " ".repeat(64 * 1024));
    await files.removeItem(REWRITE);
  }

  /** Whether it is gone: from the safe, or at least unread from now on. A phone
   *  with no room left refuses a change of its plain files (nsh 0.12.0 says so),
   *  and that is no reason to leave a token in the safe. */
  async function drop(name: string): Promise<boolean> {
    const unmarked = await done(async () => {
      const value = await files.getItem(name);
      const plain = value !== null && value !== IN_SAFE;
      if (plain) await files.setItem(REWRITE, "");
      // First, so that what the safe would not remove is not read again.
      await files.removeItem(name);
      if (plain) await rewriteFile();
    });
    const removed = await done(() => safe.remove(name));
    return unmarked || removed;
  }

  let settled = false;

  async function settle(): Promise<void> {
    if (settled) return;
    const all = await files.keys();
    const names = all.filter((name) => name.startsWith(SESSION));
    if (names.length === 0 && !all.some((name) => name.startsWith(WRITES))) {
      await done(() => safe.clear());
    }
    // An app closed in the middle of a rewrite starts it again.
    let plain = (await files.getItem(REWRITE)) !== null;
    let waiting = false;
    for (const name of names) {
      const value = await files.getItem(name);
      if (value === null || value === IN_SAFE) continue;
      if (!(await done(() => safe.keep(name, value)))) {
        // It stays where it is: the next one who asks tries again.
        waiting = true;
        continue;
      }
      plain = true;
      await files.setItem(REWRITE, "");
      await files.setItem(name, IN_SAFE);
    }
    if (plain) await rewriteFile();
    settled = !waiting;
  }

  /** What the safe has under a name that the app's storage says is there. */
  async function given(name: string): Promise<{ readonly token: string } | null | "refused"> {
    let token: string | null = null;
    if ((await files.getItem(name)) === IN_SAFE) {
      const answered = await done(async () => {
        token = await safe.read(name);
      });
      if (!answered) return "refused";
    }
    if (token !== null) return { token };
    await drop(name);
    return null;
  }

  async function put(name: string, secret: string): Promise<boolean> {
    if (!(await done(() => safe.keep(name, secret)))) return false;
    return done(() => files.setItem(name, IN_SAFE));
  }

  // The app's own files may refuse too, and then nothing is known or kept.
  const writes: WriteStore = {
    all: () =>
      inTurn(async () =>
        (await files.keys())
          .filter((name) => name.startsWith(WRITES))
          .map((name) => name.slice(WRITES.length)),
      ).catch(() => []),
    read: (of) =>
      inTurn(async () => {
        await settle();
        const answered = (await files.getItem(ANSWERED + of)) ?? "";
        const found = await given(WRITES + of);
        return found === "refused" ? found : { text: found?.token ?? null, answered };
      }).catch(() => "refused"),
    keep: (of, text) =>
      inTurn(async () => {
        await settle();
        if (text !== null) return put(WRITES + of, text);
        return drop(WRITES + of);
      }).catch(() => false),
    answer: (of, answered) =>
      inTurn(async () => {
        if (answered === "") await files.removeItem(ANSWERED + of);
        else await files.setItem(ANSWERED + of, answered);
        return true;
      }).catch(() => false),
  };

  return {
    writes,
    settle: () => inTurn(async () => void (await done(settle))),
    read: (place) =>
      inTurn(async () => {
        await done(settle);
        const name = slot(place);
        const mark = await files.getItem(name);
        // One in the clear that the safe has not taken.
        if (mark !== null && mark !== IN_SAFE) return "refused";
        const found = await given(name);
        return found === null || found === "refused" ? found : sessionOf(found.token);
      }),
    keep: (place, token, names = {}) =>
      inTurn(async () => {
        await done(settle);
        const name = slot(place);
        if (await put(name, written(token, names))) return true;
        // What is there under this name is a session from before this one.
        await drop(name);
        return false;
      }),
    name: (place, token, names) =>
      inTurn(async () => {
        const name = slot(place);
        // Forgotten since, never taken, or another session's place by now: a
        // name brings no token back.
        if ((await files.getItem(name)) !== IN_SAFE) return false;
        const found = await given(name);
        if (found === null || found === "refused") return false;
        if (sessionOf(found.token).token !== token) return false;
        return done(() => safe.keep(name, written(token, names)));
      }).catch(() => false),
    forget: (place) =>
      inTurn(async () => {
        await done(settle);
        await drop(slot(place));
      }),
  };
}
