// Who is in the workspace (spec 178). A beat while the person is using the
// page, and nothing once they have been quiet for five minutes, so the server
// can call them away. Leaving drops them. Nothing is kept in this browser.

import { createSignal } from "solid-js";
import { toServer } from "./door";
import { request } from "./request";
import { headers, token } from "./session";

const IDLE_MS = 5 * 60 * 1000;
const BEAT_MS = 60 * 1000;

const [states, setStates] = createSignal<Record<string, string>>({});

let lastInput = Date.now();
let timer: ReturnType<typeof setInterval> | null = null;
let listening = false;
let turn = 0;
let listedFor: string | null = null;
let currentLanguage: string | undefined;

function noteInput(): void {
  lastInput = Date.now();
}

async function ask(action: string): Promise<Record<string, unknown> | null> {
  if (!token()) return null;
  try {
    const response = await request(toServer("/api/v1/action"), {
      method: "POST",
      headers: headers(currentLanguage),
      body: JSON.stringify({ surfaceId: "", action, context: {} }),
    });
    if (!response.ok) return null;
    return (await response.json()) as Record<string, unknown>;
  } catch {
    return null;
  }
}

async function refresh(mine: number, session: string): Promise<void> {
  const body = await ask("presence.who");
  if (!body || turn !== mine || token() !== session) return;
  const rows = (body.rows as { id?: string; state?: string }[]) ?? [];
  const next: Record<string, string> = {};
  for (const row of rows) {
    if (row.id && row.state) next[row.id] = row.state;
  }
  listedFor = session;
  setStates(next);
}

async function beat(): Promise<void> {
  const session = token();
  if (!session) return;
  const mine = ++turn;
  if (Date.now() - lastInput < IDLE_MS) await ask("presence.beat");
  if (mine === turn && token() === session) await refresh(mine, session);
}

/** Online, away or offline for a person, from the last list. */
export function presenceOf(id: string): string {
  const found = states()[id];
  return listedFor === token() && found ? found : "offline";
}

/** Start saying this person is here, while the page is open and they are not idle. */
export function watchPresence(chosen?: string): void {
  currentLanguage = chosen;
  if (listening) return;
  listening = true;
  lastInput = Date.now();
  window.addEventListener("pointerdown", noteInput);
  window.addEventListener("keydown", noteInput);
  void beat();
  timer = setInterval(() => void beat(), BEAT_MS);
}

/** Stop the beats. Signing out also calls [`stepAway`]. */
export function stopPresence(): void {
  if (!listening) return;
  listening = false;
  turn++;
  listedFor = null;
  window.removeEventListener("pointerdown", noteInput);
  window.removeEventListener("keydown", noteInput);
  if (timer !== null) clearInterval(timer);
  timer = null;
}

/** Drop this person. The session is ending. */
export async function stepAway(): Promise<void> {
  await ask("presence.leave");
  setStates({});
}
