import { Storage } from "nsh";
import { Safe } from "phone-safe";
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
 * None of these fails. A token the safe does not take lasts as long as the app
 * is open and is written nowhere; the person signs in again next time.
 */
export interface SessionVault {
  read(place: Place): Promise<string | null>;
  keep(place: Place, token: string): Promise<void>;
  forget(place: Place): Promise<void>;
}

const SESSION = "session ";
const IN_SAFE = "in the safe";
const slot = (place: Place): string => `${SESSION}${place.origin} ${place.key}`;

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

async function put(name: string, token: string): Promise<void> {
  const kept = await done(async () => {
    await Safe.keep(name, token);
    await Storage.setItem(name, IN_SAFE);
  });
  if (!kept) await drop(name);
}

async function drop(name: string): Promise<void> {
  // First, so that what the safe would not remove is not read again.
  await Storage.removeItem(name);
  await done(() => Safe.remove(name));
}

const REWRITE = "rewrite";

/**
 * Makes nsh write its storage file anew. nsh 0.10.1 appends each change to
 * `storage.log` and starts that file over only when it would pass 64 KiB and
 * the size of `storage.json`; until then a value that was removed can still be
 * read in it. Twice, since `storage.json` may hold the first one.
 */
async function rewriteFile(): Promise<void> {
  for (let n = 0; n < 2; n += 1) await Storage.setItem(REWRITE, " ".repeat(64 * 1024));
  await Storage.removeItem(REWRITE);
}

async function settling(): Promise<void> {
  await done(async () => Safe.leaveOutOfBackup());
  const names = (await Storage.keys()).filter((name) => name.startsWith(SESSION));
  if (names.length === 0) await done(() => Safe.clear());
  // An app closed in the middle of a rewrite starts it again.
  let plain = (await Storage.getItem(REWRITE)) !== null;
  for (const name of names) {
    const value = await Storage.getItem(name);
    if (value === null || value === IN_SAFE) continue;
    plain = true;
    await Storage.setItem(REWRITE, "");
    await put(name, value);
  }
  if (plain) await rewriteFile();
}

let settled: Promise<void> | null = null;

/** Once, as the app opens: tokens an earlier version wrote in the clear move
 *  into the safe, and what an earlier installation left there goes. */
export const settle = (): Promise<void> => (settled ??= settling());

export const vault: SessionVault = {
  async read(place) {
    await settle();
    const name = slot(place);
    let token: string | null = null;
    if ((await Storage.getItem(name)) === IN_SAFE) {
      await done(async () => {
        token = await Safe.read(name);
      });
    }
    if (token === null) await drop(name);
    return token;
  },
  async keep(place, token) {
    await settle();
    await put(slot(place), token);
  },
  async forget(place) {
    await settle();
    await drop(slot(place));
  },
};

const PLACE = "place";

/** The server this phone was last connected to. Not a secret. */
export async function lastPlace(): Promise<Place | null> {
  const text = await Storage.getItem(PLACE);
  if (text === null) return null;
  try {
    const { origin, key } = JSON.parse(text) as Partial<Place>;
    return typeof origin === "string" && typeof key === "string" ? { origin, key } : null;
  } catch {
    return null;
  }
}

export const keepPlace = (place: Place): Promise<void> =>
  Storage.setItem(PLACE, JSON.stringify({ origin: place.origin, key: place.key }));

export const forgetPlace = (): Promise<void> => Storage.removeItem(PLACE);
