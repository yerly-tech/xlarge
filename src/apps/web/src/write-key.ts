// One key for one intent (spec 032, ADR 0032).
//
// The door already remembers a key per caller, so the key does not name who:
// one that a person made is a new key when another sends it. Whoever holds the
// keys has no need to know whose they are, or when a session ends.
// It is 128 random bits, never a digest of what was typed: a digest of a
// short request is a guess. The same key goes out only when the same intent
// is sent again — the same control, the same payload — and the last attempt
// may still have landed. A changed payload is a new intent. So is a press
// after the server has answered and the page has been read again, so a second
// create is a second record. Until that page is drawn the person still sees
// what was there before the write, and the same press is the same intent.
// The till's sales carry their own keys and do not come through here.

/** How long the door remembers a key: the day in src/platform/src/once.rs, to
 *  which tests/write-key.mjs holds it. */
export const SERVER_KEEPS_MS = 24 * 60 * 60 * 1000;

/** What the last attempt means for the key that was sent. */
export type Attempt = "landed" | "refused" | "uncertain";

/** A 2xx landed. A busy answer, a limit, or a 5xx may have landed on the
 *  way. An in-flight conflict also leaves the original write unresolved. So
 *  does a session that is over: the door says so before it looks at the key,
 *  and an attempt before this one may have landed. `atTheDoor` is a write of
 *  somebody not signed in yet, where a 401 is the answer: a wrong password. */
export function attemptOf(status: number, code?: string, atTheDoor = false): Attempt {
  if (status >= 200 && status < 300) return "landed";
  if (status === 401 && !atTheDoor) return "uncertain";
  if (status === 409 && code === "once.in_flight") return "uncertain";
  if (status === 408 || status === 429 || status === 503 || status >= 500) return "uncertain";
  return "refused";
}

/** A stable picture of a payload. Two objects with the same fields in a
 *  different order are the same intent. */
export function payloadOf(context: unknown): string {
  return canonicalize(context);
}

function canonicalize(value: unknown): string {
  if (value === undefined) return "null";
  if (value === null || typeof value !== "object") return JSON.stringify(value) ?? "null";
  if (Array.isArray(value)) return `[${value.map((item) => canonicalize(item)).join(",")}]`;
  const record = value as Record<string, unknown>;
  const keys = Object.keys(record).sort();
  return `{${keys.map((key) => `${JSON.stringify(key)}:${canonicalize(record[key])}`).join(",")}}`;
}

/** The control a write belongs to. The action is what; the component keeps
 *  two controls that share an action from sharing a key. */
export function intentSlot(action: string, from?: string): string {
  return from && from.length > 0 ? `${action}\0${from}` : action;
}

/** Sixteen random bytes, as hex. The same width as the till's. */
export function newKey(): string {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

export type Intents = {
  key(slot: string, payload: string): string;
  settle(slot: string, payload: string, attempt: Attempt): void;
};

/** The keys this surface is still waiting on. One per intent. */
export function intentHolder(): Intents {
  const held = new Map<string, string>();
  const id = (slot: string, payload: string) => `${slot}\0${payload}`;
  return {
    key(slot, payload) {
      const at = id(slot, payload);
      const existing = held.get(at);
      if (existing) return existing;
      const minted = newKey();
      held.set(at, minted);
      return minted;
    },
    settle(slot, payload, attempt) {
      if (attempt === "uncertain") return;
      held.delete(id(slot, payload));
    },
  };
}

/** The header a write carries. A read does not call this. */
export function withRetryKey(base: Record<string, string>, key: string): Record<string, string> {
  return { ...base, "idempotency-key": key };
}

/** A repeat: the first call landed, and the door kept only its id (spec 032). */
export function isRepeated(body: unknown): boolean {
  return body !== null && typeof body === "object" && (body as { repeated?: unknown }).repeated === true;
}

/** Actions whose answer is a secret the door does not send again. The caller
 *  names them. This file does not: a module's name belongs to the server. */
const grants = new Set<string>();

export function noteSessionGrants(actions: readonly string[]): void {
  for (const action of actions) grants.add(action);
}

export function answerKept(action: string): boolean {
  if (action.startsWith("auth.")) return false;
  return !grants.has(action);
}
