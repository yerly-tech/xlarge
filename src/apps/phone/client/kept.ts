/** What this phone keeps between two openings of the app: the server it was
 *  connected to, and the sessions, in the phone's safe. */

import { Storage } from "nsh";
import { Safe } from "phone-safe";
import type { Place } from "./address";
import { createVault } from "./vault";

export const vault = createVault(Storage, Safe);

/** Once, as the app opens. */
export async function settle(): Promise<void> {
  try {
    await Safe.leaveOutOfBackup();
  } catch {
    // Nothing the person can do about it, and the token is in no plain file.
  }
  await vault.settle();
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
