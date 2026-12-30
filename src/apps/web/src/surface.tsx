// A surface: the messages for one screen, and the state that belongs to the
// browser rather than the server.
//
// Typing stays here. The server hears about a form only when it is submitted,
// and then only as an action name and its data. This is the difference between
// a screen that feels local and one that waits for a round trip per keystroke.
//
// The host holds whichever screen arrived last. Opening another screen is an
// action like any other, so navigation needs no router and no route table: the
// previous system required two manual edits per screen with nothing checking
// that they agreed.

import { createMemo, createSignal, onCleanup } from "solid-js";
import { Errored, Show, type JSX } from "@solidjs/web";
import { Page, type RenderContext, type Section } from "./renderer";
import { Icon } from "./icons";
import {
  atPath,
  BACK,
  CATALOG_ID,
  FOLLOW,
  MORE,
  PERIOD,
  PROTOCOL_VERSION,
  askedBody,
  errorOf,
  fromWire,
  type AppError,
  type ClientMessage,
  type Component,
  type ServerMessage,
  type WireComponent,
} from "./protocol";
import { language, loadScreenWords, refusalText, t } from "./i18n";
import { draftKey, typedInto } from "./checks";
import type { Draft } from "./components/detail";
import { asBefore, GRID, draftsOf } from "./drafts";
import { elsewhere, typingIn } from "./typing";
import { headers, setToken, token } from "./session";
import { describe, workspace } from "./workspace";
import { toServer } from "./door";
import { fileShelf } from "./files";
import { isRead, request, throughEmpty } from "./request";
import { PosOffline } from "./pos-offline";
import {
  answerKept,
  attemptOf,
  intentHolder,
  intentSlot,
  fileOf,
  isMade,
  learnt,
  outcomeOf,
  payloadOf,
  withRetryKey,
  whyNotMade,
  type Attempt,
  type Outcome,
} from "./write-key";
import { newKey } from "./pos-queue";
import { runPasskey } from "./passkey";

/** What a confirmation card asks for itself. None of these writes a record. */
const ofTheCard = (action: string) =>
  action === "agents.ask" || action === "agents.review_status" || action === "agents.review_again";

/** One in-flight stored-card charge. A second click of the same form sends
 *  the same key, so the charge is taken once. Cleared when that charge is
 *  answered, so a later charge of the same card is a new one. */
const chargeKeys = new Map<string, string>();

function chargeSlot(context: unknown): string {
  const row = (context ?? {}) as Record<string, unknown>;
  return `${String(row.card ?? "")}\0${String(row.amountKurus ?? "")}`;
}

function keyForCharge(context: unknown): string {
  const slot = chargeSlot(context);
  const have = chargeKeys.get(slot);
  if (have) return have;
  const key = newKey();
  chargeKeys.set(slot, key);
  return key;
}

/** The screen a stranger is shown. It is a surface like any other; the server
 *  builds it, and it is the only one that needs no session. */
const SIGN_IN = "screen:auth.sign-in";

/** The door's own screens: signing in, with a password or a code, and the
 *  second step. A person never goes back to one of them. */
const DOOR_SCREENS = new Set([
  SIGN_IN,
  "screen:auth.sign-in-with-code",
  "screen:auth.second-step",
  "screen:auth.second-step-setup",
]);

/** Where a stranger is met: the product's own front screen when the server
 *  names one with its "no session" (spec 029), else the door. Never the front
 *  screen again when that screen is what was refused, so nobody is sent round
 *  in a circle. */
function wayIn(body: unknown, asked: string): string {
  // The address that asks for the door opens the door: where a product's own
  // front page sends somebody who wants to sign in.
  if (window.location.hash === "#sign-in-with-code") return "screen:auth.sign-in-with-code";
  if (askedForTheDoor()) return SIGN_IN;
  const front = (body as AppError | null)?.params?.front;
  const screen = typeof front === "string" && front ? `screen:${front}` : null;
  return screen && screen !== asked ? screen : SIGN_IN;
}

/** Whether the address asks for the door itself: `/#sign-in`. */
function askedForTheDoor(): boolean {
  return ["#sign-in", "#sign-in-with-code"].includes(window.location.hash);
}

/** The product's own page a stranger is sent to (Yerly's spec 027), when the
 *  server names one and it is a path on this client's own server; never one
 *  a browser would take to another site. */
function frontPage(body: unknown): string | null {
  const page = (body as AppError | null)?.params?.frontPage;
  return typeof page === "string" && /^\/(?![\/\\])[^\s\\]*$/.test(page) ? page : null;
}

/** What marks a button's action as a file to take away (the catalog's
 *  `EXPORT`): `export:repair.label?shape=label`. */
const EXPORT = "export:";

/** Where a tab keeps a single sign-on's sealed flow while it is at the
 *  provider (spec 074); `main.tsx` reads it back at `/sso`. */
export const SIGN_IN_FLOW = "xlarge.sign-in-flow";

/** A picker's page: the largest the server hands out (`page::MAX_LIMIT`), which
 *  is what the screen's own picker was filled with. */
const PICKER_PAGE = 200;

/** What the shell wants to hear about. The surface knows when somebody has
 *  just signed in; the shell knows what has to start when they do. */
export type SurfaceEvents = {
  signedIn?: () => void;
  /** The server stopped honouring the session: revoked, run out, or ended
   *  somewhere else. Everything drawn for that person goes with it. */
  signedOut?: () => void;
  /** An action went through: the bell listens for its own (`notify.*`), so a
   *  notice marked read on a page does not go on ringing in the bar. */
  acted?: (action: string) => void;
};

/** What an action says it did, in the reader's words (spec 008). */
/** `waits`: it is asked for, and not made yet. */
export type Told = { code: string; params?: Record<string, string>; waits?: boolean; request?: string };

/**
 * @param home Where this client opens, asked for rather than held: the menu
 *   arrives from the server and the first screen is whatever it put first, so
 *   this is read at the moment it is needed rather than at module load. It used
 *   to be a string, and the string was one module's screen name.
 * @param section The menu entry the screen on display belongs to, for its
 *   header's icon and colour; the shell works it out from the menu.
 */
/** How long a follow stream that ended waits before it is opened again. */
const FOLLOW_AGAIN_AFTER_MS = 5000;

export function createSurface(
  home: () => string,
  events: SurfaceEvents = {},
  section: () => Section | null = () => null,
  /** A panel beside the main screen. It does not write history and does not
   *  listen for back, so three of them do not fight the main screen's step. */
  quiet = false,
) {
  const [surfaceId, setSurfaceId] = createSignal<string | null>(null);
  const [components, setComponents] = createSignal<Component[]>([]);
  const [model, setModel] = createSignal<unknown>({});
  const [draft, setDraftState] = createSignal<Record<string, unknown>>({});
  const drafts = draftsOf();
  /** The dialog a filled open asked to show, once its screen is the one on
   *  display. Empty while the person opened a dialog themselves. */
  const [openedDialog, setOpenedDialog] = createSignal<string | null>(null);
  /** The component a guide is ringing. The ring focuses it and does not press it. */
  const [highlight, setHighlight] = createSignal<string | null>(null);
  /** Display names for draft record fields the picker has not loaded. */
  const [draftNames, setDraftNames] = createSignal<Record<string, string>>({});
  const [errors, setErrors] = createSignal<Record<string, AppError>>({});
  // A refusal the server did not pin to a field belongs to the whole screen.
  // Without this it lands nowhere and the person is left looking at a form that
  // simply did not do anything, which is the worst kind of failure there is.
  const [proof, setProof] = createSignal<{ finish: (ok: boolean) => void } | null>(null);
  function prove(): Promise<boolean> {
    proof()?.finish(false);
    return new Promise(resolve => {
      const question = { finish(ok: boolean) {
        if (proof() !== question) return;
        setProof(null);
        resolve(ok);
      }};
      setProof(question);
    });
  }
  // Never put credentials in the screen draft, history or retry queue.
  async function verify(password: string, appCode: string): Promise<AppError | null> {
    const message: ClientMessage = {
      version: PROTOCOL_VERSION,
      action: {
        name: "auth.step_up",
        surfaceId: surfaceId() ?? "",
        sourceComponentId: "",
        timestamp: new Date().toISOString(),
        context: { password, appCode },
      },
    };
    const response = await fetch(toServer("/api/v1/action"), {
      method: "POST",
      headers: headers(),
      body: JSON.stringify(message),
    });
    return response.ok ? null : errorOf(await response.json());
  }
  const [notice, setNotice] = createSignal<AppError | null>(null);
  /** A list search that failed, by the rows' key. The first page stays; this
   *  is why, so the empty state is not read as "nothing matched". */
  const [faults, setFaults] = createSignal<Record<string, AppError>>({});
  /** What was typed into each list's search box, by the rows' key. It lives
   *  here rather than in the table because the screen is drawn again when its
   *  answer arrives: a table drawn again with its own empty signal emptied the
   *  box, and the words a person typed while the answer was on its way were
   *  gone. A search still inside the typing pause is asked on the way out; the
   *  words stay here so the box shows them when it is drawn again. */
  const [searched, setSearched] = createSignal<Record<string, string>>({});
  const [told, setTold] = createSignal<Told | null>(null);
  /** The last record an action answered with, for a form that shows part of
   *  its answer once (`answer = "<field>"`): a portal link, which is never
   *  shown again. Forgotten when another screen is opened. */
  const [answer, setAnswer] = createSignal<Record<string, unknown> | null>(null);
  // Something this screen is waiting for: the signature from this computer.
  const [busy, setBusy] = createSignal(false);
  // And the files of its draft, on their way up. Cleared with the draft,
  // because a half-finished upload belongs to the screen that asked for it and
  // to no other.
  const shelf = fileShelf(upload, {
    draft,
    setDraft: (field, value) => setDraftState((current) => typedInto(current, field, value)),
    mark: (field, refusal) => {
      setErrors((current) => {
        const { [field]: _, ...others } = current;
        return refusal ? { ...others, [field]: { ...refusal, late: true } } : others;
      });
      if (refusal) goToRefused(field);
    },
  });

  /** The values being corrected in place (`components/detail.tsx`). */
  const corrections = new Map<string, Draft>();
  /** Another screen, or this one opened anew: what waits for its file or its
   *  answer goes on, and nothing else was asked to be saved. */
  function leaveCorrections(): void {
    for (const [at, each] of corrections) {
      if (each.sent || each.files.waiting()) continue;
      each.over = true;
      corrections.delete(at);
    }
  }
  /** What was left to be saved and could not be, said until the person goes on. */
  let lost: string[] = [];
  async function notSaved(label: string, refusal: AppError): Promise<void> {
    const session = token();
    // The words of its module, which may not be this screen's.
    await loadScreenWords(`module:${refusal.code.split(".")[0]}`).catch(() => {});
    if (session !== token()) return;
    lost.push(`${t(label)}: ${refusalText(refusal.code, refusal.params)}`);
    setNotice({ code: "detail.not_saved", params: { what: lost.join(" ") } });
  }

  // The id of the surface being drawn, kept outside the signal as well.
  // A2UI sends three messages for one screen, and the ones after the first ask
  // "is this the screen on display?" — a question this code used to put to the
  // signal it had just written. Solid 2 batches, so the answer was the previous
  // screen and every component was dropped on the floor.
  // Same for the components and the model: `updateComponents` merges into what
  // is already there, and reading that back from a signal written a moment ago
  // gave the previous screen's components — so a form kept the field before it.
  // What the screen now on the display was opened about: the context the
  // `screen:` dispatch carried. A table row leads to a screen by sending its
  // own id, and a button on that screen has to act on the same thing without
  // asking the person to name it a second time.
  let about: unknown = {};
  /** What the drawing on screen was opened about, as it was then, so a read
   *  of the same screen keeps what was typed into its lists and another record
   *  starts clean. */
  let drawnAbout = "";
  /** Whether the screen being drawn now was chosen from the palette. Its
   *  words are the search a person chose, so they replace a list's older
   *  typing even when the screen and the about are the same; a plain reread
   *  is not a palette open and keeps the words. */
  let openedFromPalette = false;
  let drawing: string | null = null;
  let drawn: Component[] = [];
  /** The surface's components as they arrived, merged by id: `drawn` is made
   *  from all of them at once, since a child's parent is named on the parent
   *  (A2UI 1.0, spec 208) and may have arrived in an earlier message. */
  let arrived: WireComponent[] = [];
  /** A filled open, held until its screen arrives. The screen's own message
   *  clears the draft, so the values are put back when that screen is the
   *  one being drawn. A later, different screen drops them. */
  type HeldOpen = {
    screen: string;
    dialog?: string;
    draft?: Record<string, string>;
    names?: Record<string, string>;
  };
  let heldOpen: HeldOpen | null = null;
  let heldApplied = false;

  function bare(id: string): string {
    return id.startsWith("screen:") ? id.slice("screen:".length) : id;
  }

  function dropHeld(): void {
    heldOpen = null;
    heldApplied = false;
    setOpenedDialog(null);
    setDraftNames({});
    setDraftState({});
    shelf.clear();
  }

  // Onto what the draft holds by then: two boxes written in one moment both stay.
  function keepDraft(field: string, value: unknown): void {
    drafts.began();
    setDraftState((current) => typedInto(current, field, value));
  }

  /** A refusal that lands on a box takes the person there and says why: to
   *  the first one refused, or, for a file refused on its way, to the box of
   *  `field` when they have not gone elsewhere. The box is marked by the
   *  drawing, so this asks for it after the mark is there (the accessibility
   *  audit). */
  function goToRefused(field?: string): void {
    queueMicrotask(() => {
      // Not from under somebody typing.
      if (typingIn()) return;
      const marked = Array.from(document.querySelectorAll<HTMLElement>('[aria-invalid="true"]'));
      const seen = marked.filter((element) => element.offsetParent !== null);
      if (field === undefined) return void (seen[0] ?? marked[0])?.focus();
      const box = seen.find((element) => element.getAttribute("name") === field);
      if (box && !elsewhere(box)) box.focus();
    });
  }

  function holdOpen(open: {
    screen: string;
    dialog?: string;
    draft?: Record<string, string>;
    draftNames?: Record<string, string>;
  }): void {
    heldApplied = false;
    heldOpen = {
      screen: open.screen,
      dialog: open.dialog,
      draft: open.draft,
      names: open.draftNames,
    };
  }

  function placeHeld(shown: string): void {
    const held = heldOpen;
    if (!held) {
      setOpenedDialog(null);
      return;
    }
    if (bare(shown) !== bare(held.screen)) {
      setOpenedDialog(null);
      if (heldApplied) dropHeld();
      return;
    }
    setDraftState({ ...(held.draft ?? {}) });
    setDraftNames({ ...(held.names ?? {}) });
    setOpenedDialog(held.dialog ?? null);
    heldApplied = true;
  }

  // The browser's history: one entry for every screen a person opens (spec
  // 078), so the phone's back button and the browser's go back a screen
  // instead of leaving the app. The entry is the history's own state — the
  // screen and what it is about — and the address stays as it is. Going back
  // reads the screen again from the server, as opening it does.
  type Step = { xlarge: 1; screen: string; about: unknown };
  /** The next screen takes the place of the entry rather than adding one: the
   *  first after the page opens or a person signs in, so back from it leaves
   *  the app, which is what an app's shell expects of its first screen. */
  let replaceNext = true;
  /** A screen opened because the history moved, which is written nowhere. */
  let fromHistory = false;
  /** Screens the person opened, refreshes aside. An action still being saved
   *  does not follow its next screen once this has moved: they have gone
   *  somewhere, and that next screen would be drawn over the one they went to. */
  let opened = 0;
  function remember(screen: string, context: unknown): void {
    // The door is not a step: nobody goes back to a sign-in form. Its screens
    // alone, by name: every `auth.` screen was left out until spec 080, so
    // back from a session went past My account and out of the app.
    // A panel is not a step either: one undo belongs to the shell.
    if (quiet || fromHistory || DOOR_SCREENS.has(screen)) return;
    const step: Step = { xlarge: 1, screen, about: context ?? {} };
    const now = window.history.state as Partial<Step> | null;
    try {
      if (replaceNext || now?.xlarge !== 1) {
        window.history.replaceState(step, "");
      } else if (now.screen !== screen || JSON.stringify(now.about ?? {}) !== JSON.stringify(step.about)) {
        window.history.pushState(step, "");
      }
    } catch {
      // A state the browser will not keep is no step; the screen is open.
    }
    replaceNext = false;
  }
  /** Tell the server this screen opened, once it is already drawn. No token
   *  means there is nobody to count. The response is ignored, including a
   *  failure: the screen stays as it is and no notice is set (spec 153). */
  function noteOpen(screen: string): void {
    if (!token()) return;
    const payload: ClientMessage = {
      version: PROTOCOL_VERSION,
      action: {
        name: "shell.opened",
        surfaceId: surfaceId() ?? "",
        sourceComponentId: "",
        timestamp: new Date().toISOString(),
        context: { screen },
      },
    };
    void request(toServer("/api/v1/action"), {
      method: "POST",
      headers: headers(),
      body: JSON.stringify(payload),
    }).catch(() => null);
  }
  if (!quiet) {
    window.addEventListener("popstate", (event) => {
      const step = event.state as Partial<Step> | null;
      if (step?.xlarge !== 1 || typeof step.screen !== "string") return;
      fromHistory = true;
      void dispatch(step.screen, step.about).finally(() => {
        fromHistory = false;
      });
    });
  }

  /** Show a dialog on the screen already open. A guide step that only moves
   *  the ring uses this, so the draft the person typed is not replaced. */
  function showDialog(dialog: string | null): void {
    setOpenedDialog(dialog);
  }
  let bound: unknown = {};

  /** Apply one server message. A2UI names each one by its key. */
  function apply(message: ServerMessage): void {
    if ("createSurface" in message) {
      // The surface arrives empty; what is on it follows in its own message.
      // Read again because its record changed (spec 032), the same screen
      // keeps what the person was typing into it and what it said to them.
      const wasDrawn = surfaceId();
      const aboutNow = JSON.stringify(about ?? {});
      // A list's search box belongs to the list it was typed into. Another
      // screen, or the same one about another record, starts with an empty
      // box; reading this screen again keeps the words, which is what a person
      // typing while the answer is on its way has just written. A palette open
      // starts clean too, even on the same screen and about: the words it was
      // opened with are the ones it must show.
      const sameRecord = message.createSurface.surfaceId === wasDrawn && aboutNow === drawnAbout;
      if (openedFromPalette || !sameRecord) setSearched({});
      drawnAbout = aboutNow;
      const same = applyingRefresh && sameRecord;
      drawing = message.createSurface.surfaceId;
      drawn = [];
      arrived = [];
      bound = {};
      // An invitation belongs only to this visit, even on another person's
      // page with the same surface id.
      if (message.createSurface.surfaceId !== surfaceId() || (!same && answer()?.oneTimeCode)) setAnswer(null);
      setSurfaceId(message.createSurface.surfaceId);
      if (same) return;
      resetLists();
      setComponents([]);
      setModel({});
      // A form can lead back to this very record. Its conversation was
      // never part of the form, so keep the draft, including its identity.
      setDraftState(sameRecord
        ? Object.fromEntries(Object.entries(draft()).filter(([key]) => key.endsWith(".compose")))
        : {});
      setErrors({});
      setFaults({});
      setBusy(false);
      shelf.clear();
      leaveCorrections();
      placeHeld(message.createSurface.surfaceId);
      return;
    }
    if ("updateComponents" in message) {
      const update = message.updateComponents;
      if (update.surfaceId !== (drawing ?? surfaceId())) return;
      const byId = new Map(arrived.map((c) => [c.id, c]));
      for (const next of update.components) byId.set(next.id, next);
      arrived = [...byId.values()];
      drawn = fromWire(arrived);
      // Each component is drawn by object identity. A reread must update the
      // record without unmounting live editors: what is the same stays.
      if (applyingRefresh) drawn = asBefore(components(), drawn, (component) => component.id);
      const shown = components();
      if (drawn.length !== shown.length || drawn.some((component, at) => component !== shown[at])) setComponents(drawn);
      return;
    }
    if ("updateDataModel" in message) {
      const update = message.updateDataModel;
      if (update.surfaceId !== (drawing ?? surfaceId())) return;
      // A path of "/" is the whole model, which is how a screen arrives.
      bound =
        update.path === "/" || update.path === ""
          ? (update.value ?? {})
          : writeAt(bound, update.path, update.value);
      setModel(bound as Record<string, unknown>);
      return;
    }
    if ("deleteSurface" in message) {
      if (message.deleteSurface.surfaceId !== (drawing ?? surfaceId())) return;
      resetLists();
      setSearched({});
      stopFollowing();
      drawing = null;
      drawn = [];
      arrived = [];
      bound = {};
      setSurfaceId(null);
      setComponents([]);
      setModel({});
      setFaults({});
    }
  }

  /** Where to go once there is a session again, when it is somewhere the
   *  person had asked for, and what about. Nothing means home, read after the
   *  menu has arrived rather than before. A program asking for a person's
   *  consent (spec 036) is about one request, and lands on it after sign-in. */
  let pending: { screen: string; about?: unknown } | null = null;

  /** Keys for writes this surface has not seen answered yet (spec 032). They
   *  outlive a session that ended: a key is the door's for one person, and a
   *  new one when anybody else sends it. */
  const intents = intentHolder();

  /** Writes that went through and whose page has not been read again yet,
   *  with the newest screen asked for when each was answered. Until a later
   *  screen is drawn the person still looks at the page as it was before the
   *  write, so the same press again is the same write and sends the same key:
   *  a payment saved behind a page that was never read again was entered
   *  twice (issue 349). */
  let unshown: { turn: number; settle: () => void }[] = [];

  /** The screen numbered `turn` is on display: what was written before it was
   *  asked for is on it, so the next press is a new write. */
  function shownBy(turn: number): void {
    for (const write of unshown) if (write.turn < turn) write.settle();
    unshown = unshown.filter((write) => write.turn >= turn);
  }

  /** The headers for one send. A read carries none: the door ignores a key
   *  on a read, and a write draws one only for its own intent. */
  function retryHeaders(
    action: string,
    from: string | undefined,
    context: unknown,
    lang?: string,
  ): { headers: Record<string, string>; atTheDoor: boolean; finish: (attempt: Attempt) => void } {
    const base = headers(lang);
    // Only an authentication attempt needs to know whether it began before sign-in.
    const atTheDoor = action.startsWith("auth.") && workspace() === null;
    if (isRead(action)) return { headers: base, atTheDoor, finish: () => {} };
    const slot = intentSlot(action, from);
    const payload = payloadOf(context ?? {});
    const key = intents.key(slot, payload);
    return {
      headers: withRetryKey(base, key),
      atTheDoor,
      finish: (attempt) => intents.settle(slot, payload, attempt),
    };
  }

  /** Send what carries a retry key, or none, and say what became of it. A key
   *  whose answer does not say is asked about once more. Without a key there is
   *  nothing to ask by, and only what the door said counts against it. Nor is
   *  a sign-in asked about: its code is good once, and it writes no record. */
  async function askTheDoor(init: RequestInit, atTheDoor = false): Promise<{ response: Response; body: unknown; outcome: Outcome; unmade: boolean }> {
    const send = () => request(toServer("/api/v1/action"), init);
    const read = await askedBody(send);
    if ("failed" in read) throw new Error(read.failed);
    const { response, body } = read;
    const keyed = !atTheDoor && new Headers(init.headers).has("idempotency-key");
    const outcome = response.ok && keyed ? await learnt(response, send) : outcomeOf(response);
    const unmade = response.ok && (keyed || outcome.became !== "unknown") && !isMade(outcome);
    return { response, body, outcome, unmade };
  }

  /** What a write's key is worth after its answer. */
  function attemptAfter(response: Response, body: unknown, outcome: Outcome, unmade: boolean, atTheDoor?: boolean): Attempt {
    if (!response.ok) return attemptOf(response.status, errorOf(body).code, atTheDoor);
    return unmade && outcome.became === "unknown" ? "uncertain" : "landed";
  }

  /** Send an action, then follow wherever the screen said to go next.
   *  Answers whether it went through: false when it was refused, whether on a
   *  field, on the screen or at the door. */
  async function dispatch(
    action: string,
    context?: unknown,
    after?: string,
    from?: string,
    fromPalette = false,
    refused?: (error: AppError) => void,
    review?: import("./assistant-step").ReviewRequest,
    proved = false,
  ): Promise<boolean> {
    // Every screen asked for is numbered, and a refresh is known by its own
    // number rather than by a flag: a person who pressed back while their
    // screen was being read again is going somewhere, not refreshing.
    const turn = action.startsWith("screen:") ? ++screenTurn : 0;
    const asRefresh = turn !== 0 && turn === refreshTurn;
    if (turn !== 0 && !asRefresh) {
      navigating = turn;
      proof()?.finish(false);
      opened += 1;
    }
    // Where the person was when this action started. A screen opened while it
    // was being saved — back, a row, the menu — moves `opened`.
    const generation = opened;
    // Whose the answer is (`drafts.ts`), and what the boxes held.
    const mine = drafts.sent(from);
    const typed = draft();
    /** Where the answer leads, on this screen still. What was begun meanwhile
     *  stays: the screen is read again under it, and only what was sent goes. */
    const goOnwards = async (onwards: () => Promise<unknown>): Promise<void> => {
      if (opened !== generation) return;
      if (mine.alone()) return void (await onwards());
      if (!mine.again()) emptyWhatWasSent(from, typed, context);
      await refresh();
    };
    if (!asRefresh) {
      setErrors({});
      lost = [];
      setNotice(null);
      setTold(null);
    }
    if (action === SIGN_IN) events.signedOut?.();
    const session = token();
    const current = () => token() === session && generation === opened;
    if (action === "auth.passkey_register" || action === "auth.passkey_start") {
      return runPasskey(action, context, after, from, {
        ask: async (name, input) => {
          const answer = await ask(name, input);
          return current() ? answer : {};
        },
        send: (...args) => current() ? dispatch(...args) : Promise.resolve(false),
        tell: (error) => { if (current()) setNotice(error); },
      });
    }
    // A file to take away is not a message to send: the browser asks the
    // export route for it and saves what comes back.
    if (action.startsWith(EXPORT)) {
      return download(action, context).catch(() => {
        if (current()) setNotice({ code: "shell.failed" });
        return false;
      });
    }
    // The words of the screen about to be drawn, never of one that is not
    // opened (spec 170). A dictionary that does not answer leaves what is
    // already here rather than keeping the screen shut.
    if (action.startsWith("screen:")) {
      try {
        await loadScreenWords(action);
      } catch {
        // The screen is still asked for; a label it has no word for shows its
        // code, which is what the client does with any word it was not given.
      }
    }
    if (turn && (turn !== screenTurn || session !== token())) {
      if (navigating === turn) navigating = 0;
      return false;
    }
    // What A2UI describes: a version and an action, with the component that was
    // pressed and the moment it happened.
    // A form marked `once` is one write. The same key goes with every click
    // until the server accepts it. The action's name stays on the server;
    // this only reads the flag the surface drew.
    const once = !refused && drawn.some((component) => {
      const props = component.properties;
      return (
        component.componentType === "Form" &&
        props?.submit === action &&
        props?.once === true
      );
    });
    let sent: unknown = context ?? {};
    if (once) {
      const key = keyForCharge(context);
      sent = {
        ...((context ?? {}) as Record<string, unknown>),
        idempotencyKey: key,
      };
    }
    const payload: ClientMessage = {
      version: PROTOCOL_VERSION,
      action: {
        name: action,
        surfaceId: surfaceId() ?? "",
        sourceComponentId: from ?? "",
        timestamp: new Date().toISOString(),
        context: sent,
      },
    };
    const retry = review && (review.key || ofTheCard(action))
      ? { headers: review.key ? withRetryKey(headers(), review.key) : headers(), atTheDoor: false, finish: (_attempt: Attempt) => {} }
      : retryHeaders(action, from, context ?? {});
    const read = await askTheDoor({ method: "POST", headers: retry.headers, body: JSON.stringify(payload) }, retry.atTheDoor)
      .catch(() => null);
    if (turn && navigating === turn) {
      navigating = 0;
      if (refreshOnArrival) {
        refreshOnArrival = false;
        queueMicrotask(() => {
          if (current()) void refresh();
        });
      }
    }
    // Only screen reads expire when the person opens another screen.
    if (session !== token() || (turn && turn !== screenTurn)) {
      retry.finish("uncertain");
      return false;
    }
    if (!read) {
      // The answer never arrived. The same press sends the same key.
      retry.finish("uncertain");
      if (turn !== 0) lostTurn = turn;
      (refused ?? setNotice)({ code: "shell.failed" });
      return false;
    }
    const { response, body, outcome, unmade } = read;
    if (response.ok && (!unmade || outcome.became === "waiting") && !refused && opened === generation && (after || screenNext(body))) {
      // The page is read again after this, and the write is over once it is.
      unshown.push({ turn: screenTurn, settle: () => retry.finish("landed") });
    } else {
      retry.finish(attemptAfter(response, body, outcome, unmade, retry.atTheDoor));
    }

    // No session, or one the server no longer honours. Whatever was being
    // asked for is remembered, so that signing in lands where the person was
    // going rather than on a home page they did not ask for.
    //
    // A refusal at the door is not that. Answering a wrong password by showing
    // the sign-in screen again would wipe the very message that says what went
    // wrong, which is how a person ends up clicking a button that appears to do
    // nothing at all.
    const atTheDoor = action === SIGN_IN || action.startsWith("auth.") || action === wayIn(body, "");
    if (response.status === 401 && !atTheDoor) {
      // The token alone was dropped before, and the sign-in form was drawn
      // inside the previous person's menu, e-mail address and bell, for
      // whoever sat down next.
      setToken(null);
      events.signedOut?.();
      // Home is not somewhere they asked for: they were sent there. Remembering
      // it would pin the destination to the screen this client guessed at
      // before the server had said which one is first.
      if (action.startsWith("screen:") && action !== home()) pending = { screen: action, about: context };
      // A product with a page of its own meets a stranger there, unless the
      // address asks for the door; the page leads back with `/#sign-in`.
      const page = frontPage(body);
      if (page && !askedForTheDoor()) {
        window.location.replace(page);
        return false;
      }
      await dispatch(wayIn(body, action));
      return false;
    }

    // A confirmation owns its result. Keep the assistant's answer on
    // screen and put a refusal beside the fields the person reviewed.
    if (refused) {
      if (!response.ok) {
        refused(errorOf(body));
        return false;
      }
      review?.receive((body ?? {}) as Record<string, unknown>, outcome);
      if (!ofTheCard(action)) events.acted?.(action);
      return true;
    }

    if (!response.ok) {
      const error = errorOf(body);
      if (!proved && error.code === "identity.step_up_needed" && opened === generation && action !== "auth.step_up") {
        if (!await prove() || !current()) return false;
        return dispatch(action, context, after, from, fromPalette, refused, review, true);
      }
      // Being told "you may not" is not an error to apologise for in small red
      // text: it is a screen, with what to do about it.
      if (response.status === 403 && action.startsWith("screen:")) {
        for (const message of refusal(error)) apply(message);
        stopFollowing();
        return false;
      }
      if (turn !== 0) lostTurn = turn;
      // A refusal lands on the field that caused it when that field has a box
      // on this screen, and on the screen itself when it has not.
      //
      // Only a `Field` of that name reads `errors()`, and the server names
      // fields no screen has a box for: `unit` and `qty` from inside an
      // approval, `version` on anything stale, `plan`, `reason`, `user`. Those
      // refusals used to be written into a signal nobody read — no mark, no
      // sentence, no notice — and the person was left pressing a button that
      // did nothing at all.
      //
      // Nor is a box of another form's, or of a draft that was not sent.
      const box = !current() || mine.left() ? undefined : boxFor(error.field, from);
      if (box !== undefined) setErrors({ [box]: error });
      else setNotice(error);
      return false;
    }

    // Answered, and not made: what the answer holds is no record. One that
    // waits is asked for, so the screen goes on; one that was refused, or that
    // nobody can say of, leaves what was typed where it is.
    if (unmade && outcome.became !== "waiting") {
      setNotice({ code: whyNotMade(outcome) });
      return false;
    }

    if (once) chargeKeys.delete(chargeSlot(context));

    if (unmade) {
      events.acted?.(action);
      await goOnwards(() => goOn(after));
      setTold({ code: whyNotMade(outcome), waits: true, request: outcome.request });
      return true;
    }

    // A write can return rows too (the movements of a stock receipt).
    // Only a screen's array contains messages. A write still follows after.
    if (action.startsWith("screen:") && Array.isArray(body)) {
      // A screen asked for before another one was is not drawn over it: a
      // refresh of the sample still on its way when the person pressed back
      // drew the sample again on top of the list they went back to.
      shownBy(turn);
      // And this is what that screen is about, until another one is opened.
      // Set here rather than before the request, so a refused screen does not
      // leave the last one's subject behind for the next button to act on.
      about = context ?? {};
      applyingRefresh = asRefresh;
      openedFromPalette = fromPalette;
      try {
        const previous = bound;
        for (const message of body as ServerMessage[]) apply(message);
        // A screen brings first pages. Keep the pages the person chose,
        // including their cursors. Comments always show the latest messages.
        if (asRefresh) {
          for (const key of changedLists) {
            const path = `/${key}`;
            if (drawn.some((c) => c.componentType === "Conversation" && c.properties?.rows === path)) continue;
            const rows = atPath(previous, path);
            if (!Array.isArray(rows) || !Array.isArray(atPath(bound, path))) continue;
            const next = atPath(previous, `/${MORE}${path}`) as Stopped | undefined;
            settle(key, rows, next ?? null);
          }
        }
      } finally {
        applyingRefresh = false;
        openedFromPalette = false;
      }
      followIfAsked();
      // A screen opened is a step back to; one read again because its record
      // changed is the same step (spec 078).
      if (!asRefresh) {
        if (turn !== landingTurn) setNavigation(turn);
        remember(action, context);
        // The count is written after the screen is open. A failed write is
        // dropped: it does not set a notice and it does not stop the screen
        // (spec 153).
        noteOpen(action);
      }
      return true;
    }

    // A write sent again after it had already landed (spec 032). The door
    // kept the id, not the first answer. A session's secret was that answer,
    // so it cannot be finished from here; the next press is a new intent.
    if (outcome.repeat) {
      const record = typeof body === "object" && body !== null ? (body as Record<string, unknown>) : {};
      if (current()) setAnswer(record);
      events.acted?.(action);
      if (!answerKept(action)) {
        setNotice({ code: "shell.failed" });
        return false;
      }
      await goOnwards(() => goOn(after));
      return true;
    }
    // A sign-in that waits for its second step (spec 031) answers with a
    // token that can take that step and nothing else, and the screen to take
    // it on: the app's code, or setting the app up. Nothing of the shell is
    // asked for with it.
    // An action that did its work and has nothing to say answers `null`
    // (taking a delegation back). Reading `.token` on that threw, and the
    // screen named in `after` never opened.
    const answered = typeof body === "object" && body !== null ? (body as { token?: unknown; next?: unknown }) : {};
    const granted = answered.token;
    const waiting = answered.next;
    if (typeof granted === "string" && typeof waiting === "string") {
      setToken(granted);
      await dispatch(`screen:${waiting}`);
      return true;
    }
    // A session answers with a token. The client keeps it and goes on to
    // whatever it was trying to reach.
    if (typeof granted === "string") {
      setToken(granted);
      const signedInAt = opened;
      // The shell is drawn from what the server says this person may see, so it
      // is asked for before the screen they were going to.
      try {
        await describe();
      } catch {
        if (token() === granted) setNotice({ code: "shell.failed" });
        return false;
      }
      if (token() !== granted) return false;
      // The bell and anything else that needs a session start now, not at the
      // next reload. Before this, a person who signed in heard nothing until
      // they refreshed the page.
      events.signedIn?.();
      const going = pending;
      pending = null;
      if (opened !== signedInAt) return true;
      replaceNext = true;
      await (going ? dispatch(going.screen, going.about) : start());
      return true;
    }

    // A record, kept for a form that shows part of its answer once.
    const record = typeof body === "object" && body !== null ? (body as Record<string, unknown>) : {};
    if (opened === generation) setAnswer(record);
    events.acted?.(action);
    // What the action says it did, shown once the next screen is up.
    const said = record.said as Told | undefined;
    // A program's own address, with its answer in it (spec 036): the person
    // agreed or refused, and the browser goes back to the program that asked.
    // Only `https`, or a program on this machine; the address is not kept.
    if (current() && record.away === true && typeof record.secretLink === "string") {
      if (/^(https:\/\/|http:\/\/(localhost|127\.0\.0\.1|\[::1\])[:/])/.test(record.secretLink)) {
        // A single sign-on (spec 074): this tab keeps the sign-in's sealed
        // flow until the provider sends it back, and only this tab can
        // finish it. Without the storage there is no way back, so no going.
        if (typeof record.signInFlow === "string") {
          try {
            window.sessionStorage.setItem(SIGN_IN_FLOW, record.signInFlow);
          } catch {
            setNotice({ code: "auth.single_sign_on_refused" });
            return false;
          }
        }
        window.location.assign(record.secretLink);
      }
      return true;
    }
    // Where the action itself says to go next (spec 008): a notice opened
    // goes to what it points at, which no screen can know in advance, so it
    // wins over the screen's own `after`. Not when the person has already
    // opened another screen: back from a kind of business, pressed while
    // applying it was still being saved, was painted over by the kind again.
    noteWritten(context, record);
    const next = screenNext(record);
    // Nowhere to go is nothing drawn, unless what was sent has to be emptied.
    if (next || after || mine.left()) await goOnwards(async () => {
      if (next) {
        tellIfNotShown(await dispatch(next.screen, next.about));
      } else if (after === BACK) {
        // Back to the screen this one was opened from (spec 080), which the
        // history opens again, read afresh (spec 078).
        window.history.back();
      } else if (after) {
        // Where the screen says to go afterwards — and, when that is a screen,
        // about the same thing this one was about. Booking a sample in for a
        // test lands back on that sample's tests; without this the `after`
        // arrived with no subject at all and a screen that is about one record
        // refused itself the moment somebody saved on it.
        const onwards =
          after.startsWith("screen:") && typeof about === "object" && about !== null
            ? (about as Record<string, unknown>)
            : undefined;
        tellIfNotShown(await dispatch(after, onwards));
      }
    });
    if (session === token() && said && typeof said.code === "string") setTold(said);
    return true;
  }

  /** Under which name a refusal is said at a box: the field's own, when the
   *  form that was sent has a box for it, or the grid's for one of its cells. A
   *  form beside it, closed or not, may have a box of the same name. */
  function boxFor(field: string | undefined, from: string | undefined): string | undefined {
    if (field === undefined) return undefined;
    const sender = drawn.find((component) => component.id === from);
    const form = sender?.componentType === "Form" || sender?.componentType === "Wizard";
    const named = (form ? drawnUnder(sender.id) : drawn).some(
      (component) => component.componentType === "Field" && component.properties?.field === field,
    );
    if (named || readBoxNames(sender).includes(field)) return field;
    const cell = typeof sender?.properties?.matrix === "string" && /^(qty|cells)\b/.test(field);
    return cell ? GRID : undefined;
  }

  /** Everything drawn inside this component, however deep. */
  function drawnUnder(id: string): Component[] {
    return drawn
      .filter((component) => component.properties?.parent === id)
      .flatMap((component) => [component, ...drawnUnder(component.id)]);
  }

  /** The boxes a form takes from what its screen read: the form draws them
   *  itself, so they are not among what arrived. */
  function readBoxNames(form: Component | undefined): string[] {
    const path = form?.properties?.boxes;
    const rows = typeof path === "string" ? atPath(model(), path) : undefined;
    if (!Array.isArray(rows)) return [];
    return rows.map((row: { name?: unknown } | null) => row?.name).filter((name) => typeof name === "string");
  }

  /** What was sent is saved: its boxes start again, except one typed in since. */
  function emptyWhatWasSent(from: string | undefined, typed: Record<string, unknown>, context: unknown): void {
    if (from === undefined) return;
    const names = new Set<string>([
      ...Object.keys((context ?? {}) as Record<string, unknown>),
      ...drawnUnder(from).filter((component) => component.componentType === "Field").map(draftKey),
      ...readBoxNames(drawn.find((component) => component.id === from)),
    ]);
    const now = draft();
    const next = { ...now };
    for (const name of names) if (name in now && now[name] === typed[name]) delete next[name];
    setDraftState(next);
  }

  /** A write of this person's own moved the record's version. */
  function noteWritten(context: unknown, answered: unknown): void {
    const was = (context ?? {}) as { id?: unknown; version?: unknown };
    const now = (answered ?? {}) as { id?: unknown; version?: unknown };
    // An answer may be about another record, made from this one.
    if (now.id === was.id) drafts.wrote(was.id, was.version, now.version);
  }

  /** After a write whose answer is not to be shown: where the screen says to
   *  go, or the same screen read again. */
  async function goOn(after: string | undefined): Promise<void> {
    if (after === BACK) {
      window.history.back();
    } else if (after) {
      const onwards =
        after.startsWith("screen:") && typeof about === "object" && about !== null
          ? (about as Record<string, unknown>)
          : undefined;
      await dispatch(after, onwards);
    } else {
      await again();
    }
  }

  /**
   * A screen taken away as a file: `export:<screen>?shape=<shape>`.
   *
   * The same route a person could type, with the session's own token, in the
   * language they are reading, about the record this screen is about. Saved
   * under the name the server gave it. A refusal lands where any other one
   * does, as a notice on the screen: a download that silently did nothing is a
   * button that looks broken.
   */
  async function download(action: string, context: unknown): Promise<boolean> {
    const [screen, query = ""] = action.slice(EXPORT.length).split("?");
    const asked = new URLSearchParams(query);
    asked.set("language", language());
    const subject = (context as { id?: unknown } | null | undefined)?.id;
    if (typeof subject === "string") asked.set("about", subject);
    // A screen read for a period is taken away for the period on display
    // (spec 038): the one it was opened for, or the one it opens on.
    const held = atPath(bound, `/${PERIOD}`) as { preset?: unknown; from?: unknown; to?: unknown } | undefined;
    if (held && typeof held.preset === "string") {
      asked.set("period", held.preset);
      if (held.preset === "between" && typeof held.from === "string" && typeof held.to === "string") {
        asked.set("from", held.from);
        asked.set("to", held.to);
      }
    }
    const generation = opened;
    const session = token();
    const current = () => session === token() && generation === opened;
    const requestFile = () => fetch(toServer(`/api/v1/export/${screen}?${asked}`), { headers: headers() });
    let response = await requestFile();
    if (response.status === 403 && opened === generation &&
        errorOf(await response.clone().json()).code === "identity.step_up_needed") {
      if (!current()) return false;
      if (!await prove() || !current()) return false;
      response = await requestFile();
    }
    if (!response.ok) {
      const error = errorOf(await response.json());
      if (current()) setNotice(error);
      return false;
    }
    const named = /filename="([^"]+)"/.exec(response.headers.get("content-disposition") ?? "");
    const blob = await response.blob();
    if (session !== token()) return false;
    const link = document.createElement("a");
    link.href = URL.createObjectURL(blob);
    link.download = named?.[1] ?? `${screen}.pdf`;
    document.body.append(link);
    link.click();
    link.remove();
    URL.revokeObjectURL(link.href);
    return true;
  }

  /**
   * A file from the person's machine, put where the product keeps files.
   *
   * The bytes go through `POST /api/v1/files`, which is the same door
   * `files.attach` guards, and what comes back — and what the form then sends —
   * is the attachment's id. A video goes to `POST /api/v1/media`, whose limit
   * is its own, so a PDF stays on the ordinary one (spec 168). A screen never
   * carries bytes: a save refused for some other reason costs nothing to
   * repeat, and the file is already in the store rather than in a form
   * somebody has to fill in again.
   */
  async function upload(file: File, retention: string): Promise<string> {
    const type = file.type.toLowerCase();
    const name = file.name.toLowerCase();
    const video =
      type === "video/mp4" ||
      type === "video/webm" ||
      name.endsWith(".mp4") ||
      name.endsWith(".webm");
    return fileOf(await fetch(video ? toServer("/api/v1/media") : toServer("/api/v1/files"), {
      method: "POST",
      headers: {
        ...headers(),
        // The file's own type, not the JSON `headers()` carries by default.
        "content-type": file.type || "application/octet-stream",
        // A header cannot carry a Turkish letter, so the name travels
        // percent-encoded, which is what the server decodes.
        "x-file-name": encodeURIComponent(file.name),
        "x-file-retention": retention,
      },
      body: file,
    }));
  }

  /** Where a list stopped: the action that fills it, what that action was
   *  asked, and the server's cursor. */
  type Stopped = { action: string; input?: Record<string, unknown>; cursor: string };
  type Page = { rows?: unknown[]; nextCursor?: string | null };

  /** The lists whose next page is on its way, so a second click waits. */
  const fetching = new Set<Stopped>();
  const changedLists = new Set<string>();
  function resetLists(): void {
    changedLists.clear();
    searching.clear();
    narrowing.clear();
    fetching.clear();
    setLooking({});
  }

  const [looking, setLooking] = createSignal<Record<string, symbol>>({});
  async function findPage(action: string, key: string, input: Record<string, unknown>,
    current: () => boolean, cursor?: string) {
    const turn = Symbol();
    setLooking((before) => ({ ...before, [key]: turn }));
    try {
      return await throughEmpty<Page>(
        (after) => askForPage(action, key, after ? { ...input, cursor: after } : input),
        current, cursor,
      );
    } finally {
      setLooking((before) => {
        if (before[key] !== turn) return before;
        const after = { ...before };
        delete after[key];
        return after;
      });
    }
  }

  /** The newest search asked of each picker. */
  const searching = new Map<string, symbol>();

  /**
   * One page of a list, asked of its own action through the same door and the
   * same permission check as everything else. `null` is a session that has
   * ended, which has then been said. A failure is returned, not drawn: the
   * caller keeps it only when this question is still the newest one.
   */
  async function askForPage(
    action: string,
    key: string,
    context: Record<string, unknown>,
  ): Promise<{ page: Page } | { error: AppError } | null> {
    const session = token();
    setNotice(null);
    const payload: ClientMessage = {
      version: PROTOCOL_VERSION,
      action: {
        name: action,
        surfaceId: surfaceId() ?? "",
        sourceComponentId: key,
        timestamp: new Date().toISOString(),
        context,
      },
    };
    try {
      const response = await request(toServer("/api/v1/action"), {
        method: "POST",
        headers: headers(),
        body: JSON.stringify(payload),
      });
      const body = await response.json();
      if (session !== token()) return null;
      if (response.status === 401) {
        setToken(null);
        events.signedOut?.();
        await dispatch(wayIn(body, ""));
        return null;
      }
      if (!response.ok) return { error: errorOf(body) };
      return { page: body as Page };
    } catch {
      if (session !== token()) return null;
      return { error: { code: "list.could_not_ask" } };
    }
  }

  /** The rows under `key`, and where their list now stops — or that it does
   *  not, which is what takes the "more" button away. */
  function settle(key: string, rows: unknown[], stopped: Stopped | null): void {
    changedLists.add(key);
    let model = writeAt(bound, `/${key}`, rows);
    const remaining = { ...((atPath(model, `/${MORE}`) as Record<string, unknown>) ?? {}) };
    if (stopped) remaining[key] = stopped;
    else delete remaining[key];
    model = writeAt(model, `/${MORE}`, remaining);
    bound = model;
    setModel(bound as Record<string, unknown>);
  }

  /**
   * The next page of the list whose rows sit under `key`, appended.
   *
   * The screen said which action filled the list, what it was asked with and
   * where it stopped; this asks the same action for what comes after. Nothing
   * here is a query: the cursor is the server's, handed back as it was given.
   *
   * A page arriving after the person has moved to another screen is dropped —
   * appending it would put one list's rows into another. So is one arriving
   * after a search replaced the rows it would follow. And a second click
   * while a page is on its way does nothing, because two requests with the
   * same cursor answer with the same rows, and appending both is a list that
   * shows the same fifty rows twice.
   */
  async function more(key: string): Promise<void> {
    const next = atPath(bound, `/${MORE}/${key}`) as Stopped | undefined;
    if (!next || fetching.has(next)) return;
    fetching.add(next);
    const asked = drawing;
    try {
      const answer = await findPage(next.action, key, next.input ?? {},
        () => drawing === asked && atPath(bound, `/${MORE}/${key}`) === next, next.cursor);
      if (drawing !== asked || atPath(bound, `/${MORE}/${key}`) !== next) return;
      if (!answer) return;
      if ("error" in answer) {
        setNotice(answer.error);
        return;
      }
      const page = answer.page;
      const have = (atPath(bound, `/${key}`) as unknown[] | undefined) ?? [];
      settle(
        key,
        [...have, ...(page.rows ?? [])],
        page.nextCursor ? { ...next, cursor: page.nextCursor } : null,
      );
    } finally {
      fetching.delete(next);
    }
  }

  /**
   * The picker filled from `action`, holding what somebody typed into it.
   *
   * A picker is one page of its list, so looking only through the rows already
   * here would still leave the two-hundred-and-first product out of reach. The
   * list's own action is asked with `query` instead — every list a picker reads
   * answers it, and the server's tests say so — and the answer replaces the
   * rows and says where *it* stopped, so "more" carries on inside the search.
   * An empty box asks again with nothing typed: the list the screen came with.
   *
   * Answers can overtake one another, and typing `acm` asks three times. Only
   * the newest question's answer is drawn.
   */
  async function search(action: string, typed: string, about?: Record<string, unknown>): Promise<void> {
    const turn = Symbol();
    searching.set(action, turn);
    const asked = drawing;
    const text = typed.trim();
    // What the screen's read of these rows was asked with, when a read filled
    // them — the record they are about — and the largest page there is, as
    // the screen's own picker was filled; the server clamps to it whatever is
    // asked.
    const input: Record<string, unknown> = { ...(about ?? {}), limit: PICKER_PAGE };
    delete input.query;
    if (text) input.query = text;
    const answer = await findPage(action, action, input, () => drawing === asked && searching.get(action) === turn);
    if (drawing !== asked || searching.get(action) !== turn) return;
    if (!answer) return;
    if ("error" in answer) {
      setNotice(answer.error);
      return;
    }
    const page = answer.page;
    settle(
      action,
      page.rows ?? [],
      page.nextCursor ? { action, input, cursor: page.nextCursor } : null,
    );
  }

  /**
   * A value corrected where it is shown (spec 009): the one field, with the
   * record's id and the version the screen read, sent to the action the detail
   * names.
   *
   * When it goes through, the screen is read again rather than patched, so
   * everything that shows the value — the heading, the history, a name read
   * through a link — says the new one, and the next correction carries the
   * new version. A refusal is handed back to the box instead of being put on
   * the screen: it belongs beside the value that was refused, and the box
   * stays open with what the person typed. The version the save made goes
   * back too, so what is typed next is typed over that one.
   *
   * One at a time for one record: two sent together are sent at one version,
   * and the second was refused as somebody else's change.
   */
  async function correct(
    action: string,
    id: unknown,
    made: () => Record<string, unknown>,
  ): Promise<{ error?: AppError; version?: unknown }> {
    const session = token();
    const generation = opened;
    const before = correcting.get(id);
    let answered!: () => void;
    const turn = new Promise<void>((resolve) => (answered = resolve));
    correcting.set(id, turn);
    try {
      if (before) await before;
      if (token() !== session) return { error: { code: "shell.failed" } };
      return await corrected(action, made(), answered, generation);
    } finally {
      answered();
      if (correcting.get(id) === turn) correcting.delete(id);
    }
  }
  const correcting = new Map<unknown, Promise<void>>();

  async function corrected(
    action: string,
    context: Record<string, unknown>,
    answered: () => void,
    generation: number,
  ): Promise<{ error?: AppError; version?: unknown }> {
    if (lost.length === 0) setNotice(null);
    setTold(null);
    const session = token();
    const retry = retryHeaders(action, "correct", context);
    const payload: ClientMessage = {
      version: PROTOCOL_VERSION,
      action: {
        name: action,
        surfaceId: surfaceId() ?? "",
        sourceComponentId: "",
        timestamp: new Date().toISOString(),
        context,
      },
    };
    let settled = false;
    try {
      const { response, body, outcome, unmade } = await askTheDoor({
        method: "POST",
        headers: retry.headers,
        body: JSON.stringify(payload),
      });
      retry.finish(attemptAfter(response, body, outcome, unmade));
      settled = true;
      if (session !== token()) return { error: { code: "shell.failed" } };
      if (response.status === 401) {
        setToken(null);
        events.signedOut?.();
        await dispatch(SIGN_IN);
        return {};
      }
      if (!response.ok) return { error: body as AppError };
      const waits = unmade && outcome.became === "waiting";
      if (unmade && !waits) return { error: { code: whyNotMade(outcome) } };
      const made = { version: waits ? undefined : (body as { version?: unknown } | null)?.version };
      drafts.wrote(context.id, context.version, made.version);
      answered();
      events.acted?.(action);
      if (generation === opened) await refresh();
      if (waits && session === token()) setTold({ code: whyNotMade(outcome), waits, request: outcome.request });
      return made;
    } finally {
      if (!settled) retry.finish("uncertain");
    }
  }

  /** An answer for a box rather than for the screen (spec 095): nothing
   *  shown is read again. */
  async function ask(
    action: string,
    context: Record<string, unknown>,
    surface?: string | null,
    lang?: string,
  ): Promise<{ answer?: Record<string, unknown>; refused?: AppError }> {
    const payload: ClientMessage = {
      version: PROTOCOL_VERSION,
      action: {
        name: action,
        surfaceId: surface === undefined ? (surfaceId() ?? "") : (surface ?? ""),
        sourceComponentId: "",
        timestamp: new Date().toISOString(),
        context,
      },
    };
    const session = token();
    const retry = retryHeaders(action, "ask", context, lang);
    try {
      const { response, body: read, outcome, unmade } = await askTheDoor({
        method: "POST",
        headers: retry.headers,
        body: JSON.stringify(payload),
      });
      const body = read as Record<string, unknown>;
      retry.finish(attemptAfter(response, body, outcome, unmade));
      if (session !== token()) return {};
      if (response.status === 401) {
        setToken(null);
        events.signedOut?.();
        await dispatch(SIGN_IN);
        return { refused: body as AppError };
      }
      if (unmade) return { refused: { code: whyNotMade(outcome) } as AppError };
      return response.ok ? { answer: body } : { refused: body as AppError };
    } catch {
      retry.finish("uncertain");
      return { refused: { code: "shell.failed" } as AppError };
    }
  }

  /** The screen on display, read again about the same thing. */
  async function again(): Promise<void> {
    const shown = surfaceId();
    if (shown) await dispatch(`screen:${shown}`, about);
  }

  // Following the record a screen is about (spec 032). One stream at a time,
  // for the screen on display: another screen closes it.
  let following: EventSource | null = null;
  let followed: string | null = null;
  /** What the screen last drawn saw of what it follows (spec 140). */
  let followSeen: string | null = null;
  /** A refresh is under way; another change asked for one more after it. */
  let refreshing: number | undefined;
  let refreshOnArrival = false;
  let refreshAgain = false;
  /** The number of the newest screen asked for, and of the refresh's own. */
  let screenTurn = 0;
  let navigating = 0;
  let refreshTurn = 0;
  // The automatic landing request predates any choice in the new menu.
  // Opening the same screen later is a new navigation, even with the same id.
  let landingTurn = 0;
  const [navigation, setNavigation] = createSignal(0);
  /** The number of the last screen that was asked for and did not come. */
  let lostTurn = 0;

  /** The write went through and the page after it did not come: said as that,
   *  since "something went wrong" alone reads as a write that failed. */
  function tellIfNotShown(shown: boolean): void {
    if (!shown && lostTurn !== 0 && lostTurn === screenTurn) setNotice({ code: "shell.saved_not_shown" });
  }
  /** A refresh's answer is being drawn: the screen keeps what was typed. */
  let applyingRefresh = false;

  let reconnect: ReturnType<typeof setTimeout> | undefined;
  let followTurn = 0;
  function stopFollowing(): void {
    followTurn++;
    clearTimeout(reconnect);
    following?.close();
    following = null;
    followed = null;
  }
  onCleanup(stopFollowing);

  /** Close an unused panel, including a screen that is still on its way. */
  function closePanel(): void {
    screenTurn++;
    opened++;
    navigating = 0;
    refreshOnArrival = false;
    if (drawing) apply({ deleteSurface: { surfaceId: drawing } });
    dropHeld();
  }

  /** Open, keep or close the follow stream for what the screen now says. */
  function followIfAsked(): void {
    const asked = atPath(bound, `/${FOLLOW}`) as
      | { record?: unknown; read?: unknown; seen?: unknown }
      | undefined;
    const record = typeof asked?.record === "string" ? asked.record : null;
    const read = typeof asked?.read === "string" ? asked.read : null;
    const key = record && read ? `${read} ${record}` : null;
    // Kept from every drawing, so a stream opened again compares with the
    // screen as it now is.
    followSeen = typeof asked?.seen === "string" ? asked.seen : null;
    if (key === followed) return;
    stopFollowing();
    followed = key;
    if (record && read && key) void listenTo(record, read, key);
  }

  /** The stream itself, opened with a one-minute ticket as the bell is: a
   *  session token never travels in an address. One that ends — a proxy that
   *  dropped it, a laptop that slept, a ticket already spent — is opened again
   *  with a new ticket a little later, while the screen still follows it. */
  async function listenTo(record: string, read: string, key: string): Promise<void> {
    const turn = followTurn;
    const again = () => {
      reconnect = setTimeout(() => {
        if (followed === key && !following) void listenTo(record, read, key);
      }, FOLLOW_AGAIN_AFTER_MS);
    };
    const ticket = await request(toServer("/api/v1/action"), {
      method: "POST",
      headers: headers(),
      body: JSON.stringify({ surfaceId: "", action: "notify.ticket", context: {} }),
    })
      .then((response) => (response.ok ? response.json() : response.status >= 500 ? null : { ticket: undefined }))
      .catch(() => null);
    if (turn !== followTurn || followed !== key || following) return;
    if (ticket === null) return again();
    if (typeof ticket?.ticket !== "string") return;
    // What the screen saw goes with it: a change made before the stream was
    // listening is told as its first event (spec 140).
    const seen = followSeen ? `&seen=${encodeURIComponent(followSeen)}` : "";
    const opened = new EventSource(
      toServer(`/api/v1/follow?record=${encodeURIComponent(record)}&read=${encodeURIComponent(read)}`) +
        `&ticket=${encodeURIComponent(ticket.ticket)}${seen}`,
    );
    following = opened;
    opened.addEventListener("changed", () => {
      if (following === opened) void refresh();
    });
    opened.addEventListener("error", () => {
      if (following !== opened) return;
      opened.close();
      following = null;
      again();
    });
  }

  /** The screen read again because its record changed: once at a time, and
   *  once more if it changed again meanwhile, keeping what was being typed. */
  async function refresh(afterNavigation = false): Promise<void> {
    // Only a language change follows a navigation to its destination.
    if (navigating) {
      if (afterNavigation) refreshOnArrival = true;
      return;
    }
    const generation = opened;
    if (refreshing === generation) {
      refreshAgain = true;
      return;
    }
    const shown = drawing;
    if (!shown) return;
    refreshing = generation;
    try {
      do {
        refreshAgain = false;
        // The next number `dispatch` gives is this refresh's.
        refreshTurn = screenTurn + 1;
        await dispatch(`screen:${shown}`, about);
      } while (refreshAgain && generation === opened && surfaceId() === shown);
    } finally {
      if (refreshing === generation) refreshing = undefined;
    }
  }

  /** The newest narrowing asked of each list on this screen. */
  const narrowing = new Map<string, symbol>();

  function clearFault(key: string): void {
    setFaults((current) => {
      if (!(key in current)) return current;
      const next = { ...current };
      delete next[key];
      return next;
    });
  }

  /**
   * The list whose rows sit under `key`, asked again the way the screen first
   * asked it and narrowed by what was typed or filled in (spec 008).
   *
   * The same door as every other read, so a person is shown only what the
   * list would show them. The answer replaces the rows and says where it
   * stopped, so "more" goes on inside the narrowing. An answer overtaken by a
   * newer question, or arriving after the person moved on, is dropped — a
   * failure as much as a page, so an older timeout cannot cover a newer list.
   * The next keystroke asks again and clears the failure as it goes.
   */
  async function narrow(key: string, action: string, input: Record<string, unknown>): Promise<void> {
    const turn = Symbol();
    narrowing.set(key, turn);
    clearFault(key);
    const asked = drawing;
    const answer = await findPage(action, key, input, () => drawing === asked && narrowing.get(key) === turn);
    if (drawing !== asked || narrowing.get(key) !== turn) return;
    if (!answer) return;
    if ("error" in answer) {
      setFaults((current) => ({ ...current, [key]: answer.error }));
      return;
    }
    const page = answer.page;
    settle(key, page.rows ?? [], page.nextCursor ? { action, input, cursor: page.nextCursor } : null);
  }

  const ctx: RenderContext = {
    model,
    dispatch: (action, context, after) => void dispatch(action, context, after),
    send: (action, context, after, from, refused, review) => dispatch(action, context, after, from, false, refused, review),
    section,
    about: () => about,
    files: {
      ...shelf,
      take: (...chosen) => {
        drafts.began();
        return shelf.take(...chosen);
      },
    },
    busy: () => busy() || shelf.waiting(),
    setBusy,
    more: (key) => void more(key),
    search: (action, typed, asked) => void search(action, typed, asked),
    narrow: (key, action, input) => void narrow(key, action, input),
    looking: (key) => !!looking()[key],
    listFault: (key) => faults()[key] ?? null,
    surface: () => surfaceId(),
    searchBoxes: new Map(),
    filterLists: new Set(),
    searchText: (key, pendingOnly) => pendingOnly && narrowing.has(key) ? undefined : searched()[key],
    setSearchText: (key, text) => {
      narrowing.delete(key);
      setSearched((current) => ({ ...current, [key]: text }));
    },
    correct,
    corrections,
    notSaved: (label, refusal) => void notSaved(label, refusal),
    ask,
    tell: (error) => setNotice(error),
    again: () => void again(),
    refresh: () => void refresh(),
    began: drafts.began,
    left: drafts.left,
    since: drafts.since,
    find: (id) => components().find((component) => component.id === id),
    draft,
    setDraft: keepDraft,
    openedDialog,
    closeOpenedDialog: dropHeld,
    highlight,
    draftNames,
    errors,
    refuse: (refused) => {
      setErrors(refused);
      goToRefused();
    },
    answer,
    t,
    childrenOf: (id) =>
      components().filter((c) => (c.properties?.parent as string | undefined) === id && offered(c)),
  };

  /** Whether what the screen read offers this component now (spec 009):
   *  `when` shows it while the value at that path is set, `unless` while it
   *  is not — leaving is offered to somebody who is here, coming back to
   *  somebody who has left. */
  function offered(component: Component): boolean {
    const p = component.properties ?? {};
    // A choice can select a branch of a server-supplied permissions map.
    const resolve = (path: string) => path.replace(/\{(\w+)\}/g, (_, name: string) => {
      const field = components().find(c => c.componentType === "Field" && c.properties?.field === name);
      return String(draft()[name] ?? field?.properties?.default ?? "").replaceAll("~", "~0").replaceAll("/", "~1");
    });
    if (typeof p.when === "string" && !isSet(atPath(model(), resolve(p.when)))) return false;
    if (typeof p.unless === "string" && isSet(atPath(model(), resolve(p.unless)))) return false;
    return true;
  }

  const root = createMemo(() => components().find((c) => c.id === "root"));

  // `keyed` is what makes a new screen a new tree. Without it Solid keeps the
  // component it already has and only updates its props, so a list that becomes
  // a form would go on rendering a list: the branch on component type inside
  // Render runs once, as every Solid component body does.
  //
  // Each screen inside a boundary of its own, and inside the keyed branch so
  // the next screen starts with a new one. A screen that fails while it is
  // drawn used to take the whole client down with it — menu, bell and all —
  // and leave a white page that only a reload got out of.
  const view = () => (
    <>
      <PosOffline screen={surfaceId} model={model} components={components} />
      <Show when={root()} keyed>
        {(component) => (
          <Errored fallback={(err, reset) => <ScreenFailed error={err()} retry={reset} />}>
            <Page root={component} ctx={ctx} />
          </Errored>
        )}
      </Show>
    </>
  );

  /** Open the screen this client calls home, or the door if it is locked. */
  async function start(): Promise<void> {
    landingTurn = screenTurn + 1;
    await dispatch(home());
  }

  return {
    apply,
    closePanel,
    stopFollowing,
    dispatch,
    send: ctx.send,
    /** The screen on display read again, with what was typed into it kept. */
    refresh,
    start,
    navigation,
    opening: () => navigating !== 0,
    view,
    notice,
    tell: ctx.tell,
    proof,
    verify,
    told,
    model,
    components,
    surfaceId,
    // What the screen on display is about, for drawing it again: the
    // company switch asks for the same screen about the same record.
    about: () => about,
    /** Remember a filled open before its screen is asked for. */
    holdOpen,
    /** Undo, or the dialog closing: the draft is not shown again. */
    clearOpened: dropHeld,
    /** The component a guide rings. Focusing it does not press it. */
    setHighlight,
    clearHighlight: () => setHighlight(null),
    /** Open or close a dialog on the screen that is already showing. */
    showDialog,
    /** Fill fields after the screen has been drawn. A reset token arrives in
     *  the address and is kept here, rather than being sent to be drawn. */
    prefill(fields: Record<string, unknown>) {
      setDraftState({ ...draft(), ...fields });
    },
  };
}

/**
 * Where a screen that failed while it was drawn would have been.
 *
 * The person is told in their own language and can try again; the menu around
 * it goes on working, so any other screen is one click away. What failed is
 * written to the console for whoever is looking there, because a person cannot
 * act on a stack trace and a developer cannot act on "something went wrong".
 */
function ScreenFailed(props: { error: unknown; retry: () => void }): JSX.Element {
  console.error("a screen failed while it was being drawn", props.error);
  return (
    <div role="alert" class="xl-card flex items-start gap-3 p-5 text-sm">
      <span class="grid size-9 shrink-0 place-items-center rounded-full bg-xl-danger-tint text-xl-danger">
        <Icon name="x" class="size-4" />
      </span>
      <div>
        <p class="text-xl-navy">{t("shell.screen_failed")}</p>
        <button type="button" class="xl-button mt-3" onClick={() => props.retry()}>
          {t("shell.try_again")}
        </button>
      </div>
    </div>
  );
}

/**
 * The screen a person sees when they may not see the one they asked for.
 *
 * Built here rather than fetched, because the server has already said no and
 * asking it again for a picture of the no would be a second refusal.
 */
function refusal(error: AppError): ServerMessage[] {
  return [
    {
      version: PROTOCOL_VERSION,
      createSurface: { surfaceId: "shell.refused", catalogId: CATALOG_ID },
    },
    {
      version: PROTOCOL_VERSION,
      updateComponents: {
        surfaceId: "shell.refused",
        components: [
          { id: "root", component: "Refusal", code: error.code, hint: "shell.refused_hint" },
        ],
      },
    },
  ];
}

/** A value that says yes: anything but nothing, no, empty or none. */
function isSet(value: unknown): boolean {
  if (Array.isArray(value)) return value.length > 0;
  return value !== undefined && value !== null && value !== false && value !== "" && value !== 0;
}

/** The screen an action's answer itself says to go to (spec 008), if any. */
function screenNext(body: unknown): { screen: string; about?: unknown } | null {
  // A write returning several rows gives its destination on the first.
  const first = Array.isArray(body) ? body[0] : body;
  const next = (first as { next?: { screen?: unknown; about?: unknown } } | null)?.next;
  if (typeof next?.screen !== "string" || !next.screen.startsWith("screen:")) return null;
  return { screen: next.screen, about: next.about ?? undefined };
}

/** Write a value at a JSON Pointer, returning a new object. */
function writeAt(model: unknown, path: string, value: unknown): unknown {
  if (!path || path === "/") return value;
  const segments = path.replace(/^\//, "").split("/");
  const last = segments.pop();
  if (last === undefined) return value;
  const copy = structuredClone(model) as Record<string, unknown>;
  let cursor: Record<string, unknown> = copy;
  for (const segment of segments) {
    const next = cursor[segment];
    if (next === null || typeof next !== "object") cursor[segment] = {};
    cursor = cursor[segment] as Record<string, unknown>;
  }
  cursor[last] = value;
  return copy;
}

export { atPath };
