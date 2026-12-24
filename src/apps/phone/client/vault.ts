import { Storage } from "nsh";
import type { Place } from "./address";

/**
 * Where a session's token is kept. One token per server and workspace.
 *
 * nsh 0.10.1 and nsh-extra 0.10.1 have no module for the iOS Keychain or the
 * Android Keystore. This interface is the one place to put one behind; until
 * then the token is in the app's private storage (`storageVault`).
 */
export interface SessionVault {
  read(place: Place): Promise<string | null>;
  keep(place: Place, token: string): Promise<void>;
  forget(place: Place): Promise<void>;
}

const slot = (place: Place): string => `session ${place.origin} ${place.key}`;

export const storageVault: SessionVault = {
  read: (place) => Storage.getItem(slot(place)),
  keep: (place, token) => Storage.setItem(slot(place), token),
  forget: (place) => Storage.removeItem(slot(place)),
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
