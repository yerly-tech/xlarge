/** What this phone keeps between two openings of the app: the server it was
 *  connected to, and in the phone's safe the sessions and the keys of writes
 *  that may have been done. */

import { Storage } from "nsh";
import { Safe } from "phone-safe";
import type { Place } from "./address";
import { createUnresolved } from "./unresolved";
import { createVault } from "./vault";

export const vault = createVault(Storage, Safe);
export const unresolved = createUnresolved(vault.writes);

/** Once, as the app opens. */
export async function settle(): Promise<void> {
  try {
    await Safe.leaveOutOfBackup();
  } catch {
    // Nothing the person can do about it, and the token is in no plain file.
  }
  await vault.settle();
  await unresolved.settle();
}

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
