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

/** The door's header on the answer of a write: what became of it, and
 *  `; repeat` after it when the write was sent again and ran nothing
 *  (`dispatch.rs`). It stands beside the answer. An action may call its own
 *  fields by the same words, so no field of an answer is ever read for this
 *  (tests/outcome.mjs). */
export const OUTCOME = "x-xl-outcome";
/** The door's header that names the approval request behind a write. */
export const APPROVAL = "x-xl-approval";

/** What became of a write. `unknown` is an answer that did not say, and is
 *  never taken for done. With a `request` it is what the door does say of an
 *  approved write that nobody saw end. */
export type Became = "done" | "waiting" | "approved" | "refused" | "unknown";

export type Outcome = {
  readonly became: Became;
  /** The write had been sent before with this key, and this time ran nothing. */
  readonly repeat: boolean;
  readonly request?: string;
};

export const UNKNOWN: Outcome = { became: "unknown", repeat: false };

const SAID: readonly string[] = ["done", "waiting", "approved", "refused"] satisfies Became[];

type Answered = { readonly ok: boolean; readonly headers: { get(name: string): string | null } };

/** What the door said of a write it answered. */
export function outcomeOf(answer: Answered): Outcome {
  const [became = "", ...more] = (answer.headers.get(OUTCOME) ?? "").split(";").map((part) => part.trim());
  const request = answer.headers.get(APPROVAL);
  if (answer.ok && became === "unknown" && request) return { became, repeat: more.includes("repeat"), request };
  if (!answer.ok || !SAID.includes(became)) return UNKNOWN;
  return { became: became as Became, repeat: more.includes("repeat"), ...(request ? { request } : {}) };
}

/** What became of a write sent with a key. When its answer does not say, the
 *  door is asked once more with `again`, the same write under the same key,
 *  which writes nothing twice. That answer is about this very press, so it is
 *  no repeat to the person. Still unsaid, it is unknown. */
export async function learnt(answer: Answered, again: () => Promise<Answered>): Promise<Outcome> {
  const said = outcomeOf(answer);
  if (said.became !== "unknown" || said.request) return said;
  try {
    return { ...outcomeOf(await again()), repeat: false };
  } catch {
    return UNKNOWN;
  }
}

/** Whether a write is made: by itself, or once somebody approved it. */
export function isMade({ became }: Outcome): boolean {
  return became === "done" || became === "approved";
}

/** What a person is told of a write that was answered and is not made. */
export function whyNotMade({ became }: Outcome): string {
  if (became === "waiting") return "shell.write_waiting";
  return became === "refused" ? "shell.write_refused" : "shell.write_unknown";
}

/** The id of a file that was sent, or the error a person is told. A file is
 *  one the door says it kept, with a text for an id: an upload that waits for
 *  an approval answers with its request, and is no file yet. An upload has no
 *  key to ask again with, so an answer that does not say is refused as unknown,
 *  an older server's too: that one answers a waiting upload with 200. */
export async function fileOf(response: Response): Promise<string> {
  const body = (await response.json().catch(() => null)) as { id?: unknown; code?: unknown } | null;
  if (!response.ok) throw typeof body?.code === "string" ? body : { code: "shell.failed" };
  const outcome = outcomeOf(response);
  if (!isMade(outcome)) throw { code: whyNotMade(outcome) };
  if (typeof body?.id !== "string" || body.id.trim() === "") throw { code: whyNotMade(UNKNOWN) };
  return body.id;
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
