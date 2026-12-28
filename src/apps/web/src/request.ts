// One way to ask the server, and what to do when it says it is busy.
//
// A busy server answers 503 (a crowded row, spec 141) or 429 (the general
// limit, spec 023) with `Retry-After`: seconds, or an HTTP date. The client
// waits that long, shows it is waiting, and asks again — but only when the
// request may safely be sent twice. A read is safe, and a write that carries
// an `Idempotency-Key` is safe (spec 032, `once::call`). A write without one is
// not sent again; it is handed back, and the screen says the server is busy.

import { createSignal } from "solid-js";
import { retryAfterMs, LONGEST_WAIT_MS, MOST_TRIES } from "./retry";

/** Read actions known before `shell.describe` has answered. The rest arrive
 *  with its `reads`, so this client never guesses from an action's name. */
const BOOT_READS = ["shell.describe", "shell.metrics", "shell.overview", "shell.search", "shell.ask"];

let reads = new Set<string>(BOOT_READS);

/** Take the read actions the server named in `shell.describe`. */
export function learnReads(names: readonly string[]): void {
  reads = new Set([...BOOT_READS, ...names]);
}

/** Whether sending this action again may read the same thing twice without
 *  changing anything. */
export function isRead(name: string): boolean {
  return name.startsWith("screen:") || reads.has(name);
}

const [waiting, setWaiting] = createSignal<number | null>(null);
/** How many seconds the screen should say the server is busy for, if it is. */
export { waiting };

let waits: number[] = [];

function begin(seconds: number): void {
  waits.push(seconds);
  setWaiting(Math.max(...waits));
}

function end(seconds: number): void {
  const at = waits.indexOf(seconds);
  if (at >= 0) waits.splice(at, 1);
  setWaiting(waits.length > 0 ? Math.max(...waits) : null);
}

type Asked = { name: string | null; key: string | null };

/** What an action request names, and whether it carries a retry key. */
function asked(init: RequestInit): Asked {
  let name: string | null = null;
  if (typeof init.body === "string") {
    try {
      const body = JSON.parse(init.body) as {
        action?: string | { name?: unknown };
        name?: unknown;
      };
      if (typeof body.action === "string") name = body.action;
      else if (typeof body.action?.name === "string") name = body.action.name;
      else if (typeof body.name === "string") name = body.name;
    } catch {
      // A body this client cannot read is not an action it can name.
    }
  }
  const key = new Headers(init.headers).get("idempotency-key");
  return { name, key: key && key.length > 0 ? key : null };
}

function wait(seconds: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, seconds * 1000));
}

/** The caller's signal, if they passed one, and a deadline of `waitMs`. */
function bounded(init: RequestInit, waitMs: number): RequestInit {
  const timed = AbortSignal.timeout(waitMs);
  const signal = init.signal ? AbortSignal.any([init.signal, timed]) : timed;
  return { ...init, signal };
}

/**
 * Ask the server at `path`; on a busy answer with `Retry-After`, wait and try
 * again when the request may be repeated. Any other answer is returned as it
 * arrived. A fetch that never returns is aborted after `waitMs`, which is
 * `LONGEST_WAIT_MS` unless a caller names a shorter wait.
 */
export async function request(
  path: string,
  init: RequestInit = {},
  waitMs = LONGEST_WAIT_MS,
): Promise<Response> {
  const action = asked(init);
  for (let attempt = 1; ; attempt += 1) {
    const response = await fetch(path, bounded(init, waitMs));
    const retry = response.headers.get("retry-after");
    if ((response.status !== 429 && response.status !== 503) || retry === null) return response;
    const ms = retryAfterMs(retry);
    if (action.key?.startsWith("review.")) return response;
    const repeatable = action.key !== null || (action.name !== null && isRead(action.name));
    if (ms === null || !repeatable || attempt >= MOST_TRIES) return response;
    const seconds = Math.ceil(ms / 1000);
    begin(seconds);
    try {
      await wait(ms / 1000);
    } finally {
      end(seconds);
    }
  }
}

/** A cursor can describe work still to search even when this page is empty.
 * Stop at a result or after ten pages, leaving the cursor for Show more. */
export async function throughEmpty<T extends { rows?: unknown[]; nextCursor?: string | null }>(
  read: (cursor?: string) => Promise<{ page: T } | { error: import("./protocol").AppError } | null>,
  current: () => boolean,
  cursor?: string,
) {
  for (let n = 1; ; n++) {
    const answer = await read(cursor);
    if (!current()) return null;
    if (!answer || "error" in answer || answer.page.rows?.length || !answer.page.nextCursor || n === 10)
      return answer;
    cursor = answer.page.nextCursor;
  }
}
