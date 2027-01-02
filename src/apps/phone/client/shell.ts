/**
 * What happens between a server's screens: opening one, sending what it asks,
 * signing in, reading the next page of a list, and saying what went wrong while
 * what was drawn stays. It draws nothing.
 */

import { Keyboard, computed, effect, network, signal, untracked, windowSize, type Accessor } from "nsh";
import { createNavStack, type NavStackState } from "nsh/base";
import {
  A2uiStore,
  Catalog,
  ComponentRegistry,
  registerXlargeCatalogComponents,
  type SurfaceSignalStore,
} from "a2ui-nsh";
import catalog from "../../../catalog/catalog.json";
import type { Answer, Door } from "./door";
import { adapted, reachable } from "./adapt";
import { NetFault } from "./net";
import { pulling, type Pulled } from "./paging";
import { BY_ITSELF, byItsButton, rowButtonActions } from "./pressed";
import { MORE, isObject, type Json, type Refusal } from "./protocol";
import { answeredBy, typingClock, type Began, type Sending } from "./sending";
import type { Taken, Unresolved } from "./unresolved";
import { language, say, sayOf, tell, type Dictionary, type Word } from "./words";
import { listAnswer, listKey, typedStart } from "../../web/src/list-answer";
import { readTyped } from "../../web/src/figures";
// The web client's own rule of when a write is the same one sent again.
import { attemptOf, intentSlot, isMade, payloadOf, type Outcome } from "../../web/src/write-key";

const HOME = "screen:partners.list";
const SIGN_IN = "screen:auth.sign-in";

/** The door's own screens. Nobody goes back to one of them. */
const AT_THE_DOOR = new Set([
  SIGN_IN,
  "screen:auth.sign-in-with-code",
  "screen:auth.reset-password",
  "screen:auth.second-step",
  "screen:auth.second-step-setup",
]);

/** What the server takes without a name leaves nothing that says who sent it,
 *  and so no retry key either (src/platform/src/registry/unchanged.rs). */
const UNNAMED = "_unnamed";

/** What needs a browser or a file, and has no way on this app yet. */
const NOT_HERE = new Set(["auth.passkey_start", "auth.single_sign_on_start"]);

/** One screen of the server, drawn and kept while it is in the stack. */
export interface Page {
  readonly name: string;
  readonly context: Json;
  readonly surface: SurfaceSignalStore;
  readonly registry: ComponentRegistry;
  /** Whether it is one of the door's own, which nobody goes back from. */
  readonly atTheDoor: boolean;
  /** The parts it is made of, as they were drawn, to tell the same page again. */
  readonly parts: string;
  readonly answer: (record: Json) => void;
  /** Closes the part that sends something, until what it gives back is called. */
  readonly close: (componentId: string) => () => void;
  /** Whether a list on it says it has more rows. */
  readonly hasMore: Accessor<boolean>;
  /** The starts somebody typed on it, by the part that holds each. */
  readonly typedStarts: Map<string, string>;
  searchTurn: number;
  paging: boolean;
  readonly looking: ReturnType<typeof signal<{ key: string } | null>>;
  /** Whether a pull has come near enough to its end to ask for them. */
  readonly near: (event: Pulled) => boolean;
  dispose(): void;
}

export interface Notice {
  readonly text: string;
  /** Set when asking again is safe. */
  readonly retry?: () => void;
  /** Whether it came of a lost connection, so a line that returns asks again. */
  readonly offline: boolean;
}

export interface Shell {
  readonly nav: NavStackState<Page>;
  readonly notice: Accessor<Notice | null>;
  readonly busy: Accessor<boolean>;
  readonly signedIn: Accessor<boolean>;
  /** Whether a session may be there that the phone's safe did not give. */
  readonly locked: Accessor<boolean>;
  start(): Promise<void>;
  /** The person signs in rather than wait for the safe. */
  anew(): Promise<void>;
  dismiss(): void;
  /** Called when the stack has changed, a swipe back included. */
  swept(): void;
  more(): Promise<void>;
  signOut(): Promise<void>;
  dispose(): void;
}

/** A page's place in the stack. The page there may be read again and be another
 *  object, so what is about "the page this came from" is about its place. */
interface Seat {
  page: Page;
  /** How often it was asked for again: only the newest answer is put there. */
  asked: number;
}

type Place = "push" | "root" | Seat;

/** What was open when a session ended, for the person whose session it was. */
interface Left {
  readonly whose: string;
  readonly pages: readonly Page[];
}

/** A write that was sent. */
interface Wrote {
  readonly name: string;
  readonly seat: Seat;
  /** Its retry key, for a write that takes one. */
  readonly kept: Taken | undefined;
}

/** The rows key of a list on the surface that has another page. */
function listWithMore(surface: SurfaceSignalStore, more: unknown): string | undefined {
  if (!isObject(more)) return undefined;
  let found: string | undefined;
  for (const component of surface.surface.components.values()) {
    if (component.type !== "Table") continue;
    const rows = component.properties["rows"];
    const path = isObject(rows) ? rows["@path"] : undefined;
    const key = typeof path === "string" ? listKey(path) : "";
    if (isObject(more[key])) found = key;
  }
  return found;
}

export function createShell(door: Door, unresolved: Unresolved): Shell {
  const nav = createNavStack<Page>([]);
  const notice = signal<Notice | null>(null);
  const running = signal(0);
  const signedIn = signal(false);
  const locked = signal(false);
  let dictionary: Dictionary = {};
  let learnedIn = language();
  /** The screens whose words are here already; `*` is all of them. */
  const spoken = new Set<string>();
  /** The newest screen asked for: an older one's answer is not drawn over it. */
  let turn = 0;
  const drawn = new Set<Page>();
  const seats = new WeakMap<Page, Seat>();
  /** The pages a write is on its way from, one at a time from each, and what
   *  opens the part again that sent it. */
  const writing = new Map<Seat, () => void>();
  let gone = false;
  /** Which session this is, counted. What was asked in one that is over changes
   *  nothing after it, a refusal of its token included. */
  let era = 0;
  let timeZone: string | undefined;
  let clockReady: Promise<void> | undefined;
  /** The e-mail of whoever is signed in, once the server has said it since the
   *  app was opened. Pages and typed text are kept for this person alone. Whom
   *  the phone only remembers is never here: that is `door.sender()`, which names
   *  the sender of a write for its retry key and nothing else. */
  let who: string | null = null;
  let left: Left | null = null;
  /** The part whose write was just done, until the renderer has drawn that, and
   *  what to say of it when the renderer is to open what comes after. */
  let done: {
    readonly page: Page;
    readonly source: string;
    readonly told?: Notice | null;
  } | null = null;
  /** What was asked for when the session was found to have ended. */
  let pending: { readonly name: string; readonly context: Json } | null = null;

  const words = (code: string, params?: Readonly<Record<string, string>>): string =>
    tell(dictionary, code, params);

  const seatOf = (page: Page): Seat => {
    const seat = seats.get(page) ?? { page, asked: 0 };
    seats.set(page, seat);
    return seat;
  };
  const isOpen = (seat: Seat): boolean => untracked(nav.routes).includes(seat.page);
  const isOnTop = (seat: Seat): boolean => untracked(nav.routes).at(-1) === seat.page;

  /** Whatever is on its way belongs to a session that is over. */
  function newEra(): void {
    era += 1;
    timeZone = undefined;
    clockReady = undefined;
    reads = null;
    turn += 1;
    running.set(0);
    for (const reopen of writing.values()) reopen();
    writing.clear();
  }

  /** Says of a write that nobody answered what is known of it, after `why`. That
   *  the same sent again is not done twice is said for as long as it is true. */
  function unanswered(why: string, { name, seat, kept }: Wrote, offline = false): void {
    const open = isOpen(seat);
    const once = kept?.once() === true;
    // The door takes no retry key from who is not signed in yet, nor with what
    // is sent without a name.
    const word = !open
      ? "fault.maybe_sent_gone"
      : name.startsWith("auth.") || kept === undefined
        ? "fault.maybe_sent_door"
        : once
          ? "fault.maybe_sent"
          : "fault.maybe_sent_look";
    const told: Notice = { text: `${why} ${say(word)}`, offline };
    notice.set(told);
    if (word !== "fault.maybe_sent" || kept === undefined) return;
    setTimeout(() => {
      if (!gone && notice() === told) unanswered(why, { name, seat, kept }, offline);
    }, kept.until - Date.now());
  }

  /** Runs one question; a failure becomes a notice and nothing drawn is lost.
   *  `wrote` names a write, which is not offered to be asked again. */
  async function asking<T>(
    work: () => Promise<T>,
    how: { readonly retry: () => void } | { readonly wrote: Wrote },
  ): Promise<T | undefined> {
    const mine = era;
    running.set(running() + 1);
    try {
      const got = await work();
      return gone || mine !== era ? undefined : got;
    } catch (error) {
      // An attempt that never left the phone leaves nothing to be settled.
      if ("wrote" in how && error instanceof NetFault && error.unsent && how.wrote.kept?.fresh) {
        void how.wrote.kept.settle("refused");
      }
      if (gone || mine !== era) return undefined;
      if (!(error instanceof NetFault)) throw error;
      const why = say(`fault.${error.fault}`);
      const offline = error.fault === "offline";
      if ("wrote" in how) {
        if (error.unsent) {
          const word = isOpen(how.wrote.seat) ? "fault.not_sent" : "fault.not_sent_gone";
          notice.set({ text: `${why} ${say(word)}`, offline });
        } else unanswered(why, how.wrote, offline);
      } else {
        const kept = nav.routes().length > 0 ? ` ${say("fault.kept")}` : "";
        notice.set({ text: why + kept, offline, retry: how.retry });
      }
      return undefined;
    } finally {
      if (mine === era) running.set(running() - 1);
    }
  }

  const refuse = (refusal: Refusal): void =>
    notice.set({ text: words(refusal.code, refusal.params), offline: false });

  function draw(name: string, context: Json, messages: readonly unknown[]): Page | null {
    const answer = signal<Json | null>(null);
    const closed = signal<string | null>(null);
    const translate = (code: string): string => words(code);
    const clock = typingClock();
    const drawing = registerXlargeCatalogComponents(new ComponentRegistry(), {
      translate,
      timeZone,
      numberEdit(input) {
        let text = "";
        const languages = new Set<string>();
        return {
          change(next) {
            if (text === "" || next === "") languages.clear();
            languages.add(language());
            text = next;
          },
          read() {
            const figure = readTyped(text, [...languages], language(), input);
            if (typeof figure === "string") return { value: figure === "" ? null : figure };
            if (figure === null) {
              return { error: words(input === "number" ? "field.invalid_integer" : "field.invalid_number") };
            }
            return {
              error: input === "number"
                ? words("field.ambiguous_integer", { grouped: figure.grouped })
                : words("field.ambiguous_number", figure),
            };
          },
        };
      },
      requiredMessage: words("action.bad_input"),
      // The table wrapper distinguishes a finished search from an empty
      // page with a cursor. The renderer sees only the rows.
      emptyMessage: "",
      searchPlaceholder: words("list.search"),
      moreLabel: words("list.more"),
      cancelLabel: words("action.cancel"),
      backLabel: words("action.back"),
      dismissLabel: say("action.dismiss"),
      confirmQuestion: words("action.confirm"),
      serverOrigin: door.place.origin,
      answer: () => answer(),
      timers: clock.timers,
    });
    const registry = reachable(drawing, {
      translate,
      searchLabel: words("list.search"),
      emptyLabel: words("list.empty"),
      pending: (id: string) => {
        const rows = surface.surface.components.get(id)?.properties["rows"];
        const path = isObject(rows) ? rows["@path"] : undefined;
        if (typeof path !== "string") return false;
        const key = listKey(path);
        const more = rest();
        return looking()?.key === key || (isObject(more) && isObject(more[key]));
      },
      isClosed: (componentId) => closed() === componentId,
      sendingLabel: say("part.sending"),
      picture: (source) => door.picture(source),
      noPicture: say("picture.none"),
    });
    const store = new A2uiStore({
      catalogs: [Catalog.fromJson(catalog)],
      // A server newer than this app may send what its catalog has not; the
      // rest of the screen is still worth drawing.
      strictMode: false,
    });
    const laidOut = adapted(messages, untracked(windowSize).width, registry);
    try {
      store.processMessages(laidOut as never);
    } catch {
      store.dispose();
      return null;
    }
    const surface = untracked(store.surfaces)[0];
    if (surface === undefined || untracked(surface.rootNode) === undefined) {
      store.dispose();
      return null;
    }
    const looking = signal<{ key: string } | null>(null);
    const rest = surface.dataSignal(`/${MORE}`);
    const page: Page = {
      name,
      context,
      atTheDoor: AT_THE_DOOR.has(name),
      parts: JSON.stringify(laidOut.filter((each) => !isObject(each) || !("updateDataModel" in each))),
      surface,
      registry,
      answer: (record) => answer.set(record),
      close: (componentId) => {
        closed.set(componentId);
        // Whatever has the keyboard lets go of it, on every platform alike.
        Keyboard.dismiss();
        return () => closed.set(null);
      },
      typedStarts: new Map(),
      searchTurn: 0,
      paging: false,
      looking,
      hasMore: () => listWithMore(surface, rest()) !== undefined,
      near: pulling(),
      dispose: () => store.dispose(),
    };
    answeredBy(surface, clock, (action, began) => act(page, action, began));
    return page;
  }

  /** Writes that were done, on a page that does not show it yet: until one is
   *  drawn after them, the same press is the same write. */
  const unshown: (() => void)[] = [];

  function put(page: Page, place: Place): void {
    // The door's own screens show nothing of what was done.
    if (!page.atTheDoor) for (const settle of unshown.splice(0)) settle();
    const before = untracked(nav.routes);
    let after: Page[];
    if (place === "push") after = [...before, page];
    // The door stands over what is kept for the person who was signed in.
    else if (place === "root") after = page.atTheDoor && left !== null ? [...left.pages, page] : [page];
    else {
      after = before.map((each) => (each === place.page ? page : each));
      place.page = page;
      seats.set(page, place);
    }
    drawn.add(page);
    nav.setRoutes(after);
  }

  /** Pages no longer in the stack, whoever took them out of it: let go. */
  function swept(): void {
    const kept = untracked(nav.routes);
    for (const page of drawn) {
      if (kept.includes(page)) continue;
      drawn.delete(page);
      page.dispose();
    }
  }

  async function learn(screen: string): Promise<void> {
    const reader = language();
    if (reader === learnedIn && (spoken.has("*") || spoken.has(screen))) return;
    const { words: next, covers } = await door.words(screen);
    if (reader !== language()) return;
    if (reader !== learnedIn) spoken.clear();
    learnedIn = reader;
    dictionary = { ...dictionary, ...next };
    for (const name of [screen, ...covers]) spoken.add(name);
  }

  // A language change leaves the draft open. Ask only for its words.
  effect(() => {
    const page = nav.routes().at(-1);
    if (!page || !network().online) return;
    void learn(page.name.slice("screen:".length)).catch((error) => {
      if (!(error instanceof NetFault)) throw error;
    });
  });

  /** A screen, asked for and drawn, or `null` when there is none to put. */
  async function fetched(
    name: string,
    context: Json,
    retry: () => void,
    isWanted: () => boolean,
  ): Promise<Page | null> {
    const got = await asking(
      () =>
        Promise.all([
          door.send({ name, context, surfaceId: nav.routes().at(-1)?.surface.surfaceId ?? "" }),
          learn(name.slice("screen:".length)),
          clockReady,
        ]),
      { retry },
    );
    if (got === undefined || !isWanted()) return null;
    const [answer] = got;
    if (answer.kind === "refused") {
      if (answer.status === 401 && !AT_THE_DOOR.has(name)) await sessionEnded({ name, context });
      else refuse(answer.refusal);
      return null;
    }
    const page = answer.kind === "screen" ? draw(name, context, answer.messages) : null;
    if (page === null) notice.set({ text: say("screen.broken"), offline: false });
    return page;
  }

  /** Opens a screen; `over` is the page it was asked for on, and once that is
   *  no longer on top, nothing is put over the one that is. */
  async function open(name: string, context: Json, place: Place, over?: Seat): Promise<boolean> {
    const mine = ++turn;
    // Starting again lets go of a sign-in that waits for its second step.
    if (name === SIGN_IN && !signedIn()) door.letGo();
    const page = await fetched(
      name,
      context,
      () => void open(name, context, place, over),
      () => mine === turn && (over === undefined || isOnTop(over)),
    );
    if (page === null) return false;
    if (!page.atTheDoor) notice.set(null);
    put(page, page.atTheDoor ? "root" : place);
    return true;
  }

  /** The screen in this place read again about the same thing, wherever it lies
   *  in the stack; nothing when it was gone back from. */
  async function again(seat: Seat): Promise<void> {
    if (!isOpen(seat)) return;
    const mine = ++seat.asked;
    const { name, context } = seat.page;
    const page = await fetched(
      name,
      context,
      () => void again(seat),
      () => mine === seat.asked && isOpen(seat),
    );
    if (page === null) return;
    if (isOnTop(seat)) notice.set(null);
    // The same parts only take what is new: whatever else is typed in one of
    // them, the next message for one, stays. A list with a search is drawn
    // again, for its box would say what its rows no longer are.
    if (page.parts === seat.page.parts && !page.parts.includes('"searchAction"')) {
      for (const settle of unshown.splice(0)) settle();
      seat.page.surface.setData("/", page.surface.surface.dataModel.get("/"));
      page.dispose();
      return;
    }
    put(page, seat);
  }

  /** The server does not know the session any more. `asked` is what it was
   *  asked for, to open after the next sign-in, or the page it was asked on:
   *  the pages stay as they are, under the sign-in, for the person whose session
   *  it was. When the server never said who that is, nothing is kept and nothing
   *  opened later. `typed` says that something was, and could not be sent. */
  async function sessionEnded(
    asked: { name: string; context: Json } | Seat,
    typed = false,
  ): Promise<void> {
    const had = signedIn();
    const onPage = "page" in asked;
    newEra();
    if (had) {
      left = who === null ? null : { whose: who, pages: [...nav.routes()] };
      const { name, context } = onPage ? asked.page : asked;
      pending = name === HOME || onPage || left === null ? null : { name, context };
      signedIn.set(false);
      who = null;
      await door.forget();
    }
    const shown = await open(SIGN_IN, {}, "root");
    if (had && shown) {
      const whatOfIt = left === null ? "screen.signed_out_lost" : "screen.signed_out_typed";
      const word = typed ? whatOfIt : "screen.signed_out";
      notice.set({ text: say(word), offline: false });
    }
  }

  const emailOf = (person: unknown): string | null =>
    isObject(person) && typeof person["email"] === "string" ? person["email"] : null;

  async function granted(token: string, next: unknown, user: unknown): Promise<void> {
    notice.set(null);
    if (typeof next === "string") {
      door.hold(token);
      await open(`screen:${next}`, {}, "root");
      return;
    }
    const kept = await door.keep(token);
    if (gone) return;
    who = emailOf(user);
    if (who !== null) await sendsAs(who);
    if (gone) return;
    signedIn.set(true);
    startClock();
    const before = left;
    let going = pending;
    left = pending = null;
    if (before !== null && before.whose === who) {
      turn += 1;
      nav.setRoutes([...before.pages]);
    } else {
      if (before !== null) {
        // Somebody else: nothing of the person before is there for them.
        going = null;
        nav.setRoutes(nav.routes().slice(-1));
      }
      await open(HOME, {}, "root");
    }
    if (going !== null && signedIn()) await open(going.name, going.context, "push");
    if (!kept && signedIn() && notice() === null) notKept();
  }

  /** The session lasts as long as the app is open, and the person is told. */
  const notKept = (): void =>
    notice.set({
      text: say("safe.not_kept"),
      offline: false,
      retry: () => {
        notice.set(null);
        void door.keepAgain().then((kept) => {
          if (!kept && !gone && signedIn()) notKept();
        });
      },
    });

  async function start(): Promise<void> {
    const session = await door.resume();
    if (gone) return;
    notice.set(null);
    locked.set(session === "refused");
    if (session === "refused") {
      notice.set({ text: say("safe.locked"), offline: false, retry: () => void start() });
      return;
    }
    signedIn.set(session === "in");
    if (signedIn()) startClock();
    // The app may have been closed before this was written down.
    void counted();
    await open(signedIn() ? HOME : SIGN_IN, {}, "root");
  }

  /** What a session that is named by now sent under its own name is the person's. */
  async function counted(): Promise<void> {
    const { own, person } = door.names;
    if (own !== undefined && person !== undefined) await unresolved.named(door.place, own, person);
  }

  /** The server has said who sends in this session. */
  async function sendsAs(email: string): Promise<void> {
    await door.named(email);
    await counted();
  }

  /** What the shell says of the person and of the actions that only read. */
  function met(described: Json): void {
    const person = emailOf(described["person"]);
    if (person !== null && person !== who) {
      who = person;
      void sendsAs(person);
    }
    const names = described["reads"];
    if (Array.isArray(names)) reads = new Set(names);
  }

  const DESCRIBE = { name: "shell.describe", context: { reads: true } };

  /** Ask alongside the first page. A late answer can still name the sender
   *  and set the clock for later pages without redrawing what is on screen. */
  async function meet(): Promise<void> {
    const mine = era;
    try {
      const answer = await door.send(DESCRIBE);
      if (gone || mine !== era || answer.kind !== "record") return;
      met(answer.record);
      const workspace = answer.record["workspace"];
      const zone = isObject(workspace) ? workspace["timezone"] : undefined;
      if (typeof zone === "string") timeZone = zone;
    } catch (error) {
      if (!(error instanceof NetFault)) throw error;
    }
  }

  /** Never hold the first page for the full network timeout. */
  function startClock(): void {
    let timer: ReturnType<typeof setTimeout>;
    const limit = new Promise<void>((resolve) => {
      timer = setTimeout(resolve, 500);
    });
    clockReady = Promise.race([meet(), limit]).finally(() => clearTimeout(timer));
  }

  /** Rows a list was asked for, and where they stop, put where it reads them. */
  function settle(page: Page, key: string, record: Json, rest: Json | null, append = false): void {
    const model = page.surface.surface.dataModel;
    const left = { ...((model.get(`/${MORE}`) as Json | undefined) ?? {}) } as Record<string, unknown>;
    if (rest === null) delete left[key];
    else left[key] = rest;
    page.surface.setData(`/${key}`, listAnswer(model.get(`/${key}`), record, append));
    page.surface.setData(`/${MORE}`, left);
  }

  const restOf = (action: string, input: Json, record: Json): Json | null =>
    typeof record["nextCursor"] === "string" && record["nextCursor"] !== ""
      ? { action, input, cursor: record["nextCursor"] }
      : null;

  const rowsOf = (record: Json): readonly unknown[] =>
    Array.isArray(record["rows"]) ? record["rows"] : [];

  /** Whether an answer to a list can be used; what to do when it cannot. */
  async function read(page: Page, answer: Answer | undefined): Promise<Json | null> {
    if (answer === undefined || gone) return null;
    if (answer.kind === "refused") {
      if (answer.status === 401) await sessionEnded(seatOf(page));
      else refuse(answer.refusal);
      return null;
    }
    return answer.kind === "record" ? answer.record : null;
  }

  /** The actions that only read, as the server names them; asked for once. */
  let reads: ReadonlySet<string> | null = null;

  async function onlyReads(page: Page, name: string): Promise<boolean> {
    if (!page.atTheDoor && reads === null) {
      const mine = era;
      const answer = await door.send(DESCRIBE);
      if (mine !== era) return false;
      const described = await read(page, answer);
      if (described === null) return false;
      met(described);
      // Kept, it would stop every search and every next page without a word.
      if (reads === null) throw new NetFault("answer");
    }
    if (!page.atTheDoor && reads?.has(name) === true) return true;
    notice.set({ text: say("screen.unasked"), offline: false });
    return false;
  }

  /** A read that nobody pressed for, or whose name is the server's to choose:
   *  `undefined` when it failed, was not sent, or is no read. */
  const reading = (
    page: Page,
    name: string,
    context: Json,
    retry: () => void,
  ): Promise<Answer | undefined> =>
    asking(
      async () =>
        (await onlyReads(page, name))
          ? door.send({ name, context, surfaceId: page.surface.surfaceId })
          : undefined,
      { retry },
    );

  /** What a part of a screen started without a press. */
  async function byItself(page: Page, name: string, context: Json, source: string): Promise<boolean> {
    if (!Object.hasOwn(BY_ITSELF, name)) {
      const retry = (): void => void byItself(page, name, context, source);
      const record = await read(page, await reading(page, name, context, retry));
      if (record !== null) page.answer(record);
      return record !== null;
    }
    try {
      // With no retry key: what is on that list may be done twice.
      await door.send({ name, context, surfaceId: page.surface.surfaceId, source });
      return true;
    } catch (error) {
      // Nobody asked for it, so nobody is told.
      if (!(error instanceof NetFault)) throw error;
      return false;
    }
  }

  /** Empty pages with a cursor are still searching. Give the person a
   * choice after ten pages, including when continuing with Show more. */
  async function findRows(
    page: Page, key: string, name: string, input: Json, retry: () => void,
    current: () => boolean,
  ): Promise<Json | null> {
    // Another search on this page can take over the indicator. Only the
    // operation that put it there clears it, even if it was superseded.
    const progress = { key };
    try {
      let context = input;
      for (let count = 1; ; count++) {
        const answer = await reading(page, name, context, retry);
        if (!current()) return null;
        const record = await read(page, answer);
        if (!record || rowsOf(record).length || !restOf(name, input, record) || count === 10) return record;
        page.looking.set(progress);
        context = { ...input, cursor: record["nextCursor"] };
      }
    } finally {
      if (page.looking() === progress) page.looking.set(null);
    }
  }

  async function search(page: Page, key: string, name: string, input: Json): Promise<void> {
    const mine = ++page.searchTurn;
    const retry = (): void => void search(page, key, name, input);
    const record = await findRows(page, key, name, input, retry, () => mine === page.searchTurn);
    if (record === null || mine !== page.searchTurn) return;
    notice.set(null);
    settle(page, key, record, restOf(name, input, record));
  }

  async function more(): Promise<void> {
    const page = nav.routes().at(-1);
    if (page === undefined || page.paging || page.looking() !== null) return;
    const model = page.surface.surface.dataModel;
    const left = model.get(`/${MORE}`);
    const key = listWithMore(page.surface, left);
    if (key === undefined) return;
    const next = (left as Json)[key] as Json;
    const name = next["action"];
    if (typeof name !== "string") return;
    const input = isObject(next["input"]) ? next["input"] : {};
    const mine = era;
    page.paging = true;
    try {
      const turn = page.searchTurn;
      const record = await findRows(
        page, key, name, { ...input, cursor: next["cursor"] },
        () => void more(), () => turn === page.searchTurn && mine === era,
      );
      // A search that replaced the rows meanwhile has its own next page.
      if (record === null || (model.get(`/${MORE}`) as Json | undefined)?.[key] !== next) return;
      notice.set(null);
      settle(
        page,
        key,
        record,
        restOf(name, input, record),
        true,
      );
    } finally {
      page.paging = false;
    }
  }

  /** A write, sent once; answers whether it was done, and until then what was
   *  typed stays where it is. It is never repeated without the person, and when
   *  they send the same again before a page showed it done, it carries the same
   *  retry key, so the server does it once: in another session and after the app
   *  was closed too, for the key is stored before the write leaves. */
  async function write(
    page: Page,
    name: string,
    context: Json,
    source: string,
    from: { readonly type: string; readonly properties: Json } | undefined,
  ): Promise<boolean> {
    const seat = seatOf(page);
    const now = era;
    const reopen = page.close(source);
    writing.set(seat, reopen);
    let answer: Answer | undefined;
    let kept: Taken | undefined;
    try {
      if (!page.atTheDoor && !name.endsWith(UNNAMED)) {
        const slot = intentSlot(name, source);
        const sender = await door.sender();
        if (gone || now !== era) return false;
        const taken = await unresolved.take(door.place, slot, payloadOf(context), sender);
        // Pressed in a session that is over: whoever is here now did not send it.
        if (gone || now !== era) return false;
        if (taken === "look" || typeof taken === "number") {
          const text =
            taken === "look" ? say("fault.maybe_sent_look") : sayOf("fault.too_many_waiting", taken);
          notice.set({ text, offline: false });
          return false;
        }
        kept = taken;
      }
      answer = await asking(
        () =>
          door.send({
            name,
            context,
            surfaceId: page.surface.surfaceId,
            source,
            ...(kept !== undefined && { key: kept.key }),
          }),
        { wrote: { name, seat, kept } },
      );
    } finally {
      if (writing.get(seat) === reopen) {
        writing.delete(seat);
        // Once the renderer has heard how it went, and emptied what was sent.
        setTimeout(reopen, 0);
      }
    }
    if (answer === undefined) return false;
    if (answer.kind === "refused") {
      const { code, params } = answer.refusal;
      // A refused write is not remembered by the server: its key does no harm.
      void kept?.settle(attemptOf(answer.status, code));
      if (code === "once.in_flight" && isOpen(seat)) {
        const word = kept?.once() === true ? "fault.in_flight" : "fault.maybe_sent_look";
        notice.set({ text: say(word), offline: false });
        return false;
      }
      // 503 is the door's own "not now", said before anything is done.
      if (answer.status >= 500 && answer.status !== 503) {
        unanswered(words(code, params), { name, seat, kept });
        return false;
      }
      if (code === "identity.second_step_too_many_wrong") {
        await open(SIGN_IN, {}, "root");
        refuse(answer.refusal);
      } else if (answer.status === 401 && !page.atTheDoor) {
        await sessionEnded(seat, true);
      } else refuse(answer.refusal);
      return false;
    }
    const settle = (): void =>
      void kept?.settle("landed").then((noted) => {
        if (!noted && !gone) notice.set({ text: say("write.not_noted"), offline: false });
      });
    if (answer.kind !== "record") {
      settle();
      return true;
    }
    const { record, outcome } = answer;
    // Without a key nobody could be asked again, so only what was said counts.
    const unmade = !isMade(outcome) && (kept !== undefined || outcome.became !== "unknown");
    const waits = unmade && outcome.became === "waiting";
    if (unmade && !waits) {
      // What was typed stays. An answer that did not say keeps its key too.
      if (outcome.became === "unknown") void kept?.settle("uncertain");
      else settle();
      const word = outcome.became === "refused" ? "write.refused" : "write.unknown";
      notice.set({ text: say(word), offline: false });
      return false;
    }
    if (typeof record["token"] === "string") {
      settle();
      await granted(record["token"], record["next"], record["user"]);
      return true;
    }
    // What a write that waits answered with is its request, and no record.
    if (!waits) page.answer(record);
    const told = saidOf(record, outcome);
    if (isOnTop(seat)) notice.set(null);
    // A form that shows part of its answer stays, and a field's or a table's
    // own question changed nothing.
    if (
      from === undefined ||
      from.properties["answer"] !== undefined ||
      from.type === "Field" ||
      (from.type === "Table" && !rowButtonActions(from.properties).includes(name))
    ) {
      settle();
      if (waits || outcome.repeat) {
        notice.set(told);
        done = { page, source, told };
        setTimeout(() => (done = null), 0);
      }
      return true;
    }
    unshown.push(settle);
    // The renderer hears first that it was done, and empties what was typed. It
    // would then open by itself what comes after, and the app does that.
    done = { page, source };
    setTimeout(() => {
      done = null;
      if (!gone && now === era) void afterIt(seat, from.properties["after"], told);
    }, 0);
    return true;
  }

  /** What follows a write that was done. An answer may come late: it changes
   *  the page it was sent from, and no other that was opened meanwhile. */
  async function afterIt(seat: Seat, after: unknown, told: Notice | null): Promise<void> {
    if (after === "back") {
      const top = isOnTop(seat);
      if (top) nav.pop();
      else if (isOpen(seat)) nav.remove(seat.page);
      const under = nav.routes().at(-1);
      if (top && under !== undefined) await again(seatOf(under));
    } else if (
      typeof after === "string" &&
      after.startsWith("screen:") &&
      after !== seat.page.name
    ) {
      if (isOnTop(seat)) await open(after, seat.page.context, "push", seat);
    } else {
      await again(seat);
    }
    // What the page now drawn could not be read for matters more.
    if (told !== null && notice() === null) notice.set(told);
  }

  /** What a write that was done, or asked for, says of it, if anything. */
  function saidOf(record: Json, outcome: Outcome): Notice | null {
    if (outcome.became === "waiting") return { text: say("write.waiting"), offline: false };
    if (outcome.repeat) return { text: say("write.repeated"), offline: false };
    const said = record["said"];
    if (!isObject(said) || typeof said["code"] !== "string") return null;
    const params = said["params"] as Readonly<Record<string, string>> | undefined;
    return { text: words(said["code"], params), offline: false };
  }

  /** What a part of a screen sent, and how it began. Answers whether it was
   *  done: the renderer keeps what was typed until then. */
  async function act(page: Page, action: Sending, began: Began): Promise<boolean> {
    const { name, context, sourceComponentId } = action;
    const before = done?.page === page && done.source === sourceComponentId ? done : null;
    if (before !== null && before.told === undefined) return true;
    if (!signedIn() && !page.atTheDoor) {
      // It lies under the sign-in, or the sign-in could not be drawn yet.
      if (began === "pressed") await sessionEnded(seatOf(page));
      return false;
    }
    if (NOT_HERE.has(name) || name.startsWith("export:")) {
      notice.set({ text: say("screen.not_here"), offline: false });
      return false;
    }
    const from = page.surface.surface.components.get(sourceComponentId);
    // A form, and a button that names nothing itself, act on what the screen
    // was opened about.
    const about =
      from?.type === "Form" ||
      ((from?.type === "Button" || from?.type === "Confirm") &&
        from.properties["context"] === undefined)
        ? { ...page.context, ...context }
        : context;
    if (name.startsWith("screen:")) {
      const seat = seatOf(page);
      // The answers to what was asked of it before are older than this one.
      if (name === page.name) seat.asked += 1;
      const opened = await open(name, about, name === page.name ? seat : "push", seat);
      if (opened && before?.told) notice.set(before.told);
      return opened;
    }
    // A table's own search, or a form that narrows one.
    const table =
      from?.type === "Table"
        ? from
        : page.surface.surface.components.get(String(from?.properties["filters"] ?? ""));
    if (table?.type === "Table" && table.properties["searchAction"] === name) {
      const rows = table.properties["rows"];
      const path = isObject(rows) ? rows["@path"] : undefined;
      if (typeof path === "string") {
        const input = { ...context };
        const model = page.surface.surface.dataModel;
        for (const [id, part] of page.surface.surface.components) {
          const { savedCompany, serverStart, field, default: fallback } = part.properties;
          if (typeof field !== "string" || !isObject(fallback)) continue;
          const saved = fallback["@path"];
          if (typeof saved !== "string" || !saved.startsWith(`/${listKey(path)}/`)) continue;
          if (serverStart === true) {
            const typed = typedStart(input[field], model.get(saved), page.typedStarts.get(id));
            if (typed === undefined) {
              page.typedStarts.delete(id);
              delete input[field];
            } else page.typedStarts.set(id, typed);
            continue;
          }
          if (typeof savedCompany !== "string") continue;
          input["company"] = model.get(savedCompany);
          if (input[field] === model.get(saved)) delete input[field];
        }
        await search(page, listKey(path), name, input);
        // What narrows a list stays beside it.
        return false;
      }
    }
    if (began !== "pressed" || !byItsButton(from, name)) {
      return byItself(page, name, context, sourceComponentId);
    }
    if (writing.has(seatOf(page))) {
      notice.set({ text: say("fault.in_flight"), offline: false });
      return false;
    }
    return write(page, name, about, sourceComponentId, from);
  }

  // A line that comes back asks again for what it lost.
  effect(() => {
    if (!network().online) return;
    // Untracked: what asking again changes would start this once more, for ever.
    untracked(() => {
      const waiting = notice();
      if (waiting?.offline === true) waiting.retry?.();
    });
  });

  return {
    nav,
    notice,
    busy: computed(() => running() > 0),
    signedIn,
    locked,
    more,
    swept,
    start,
    async anew() {
      notice.set(null);
      locked.set(false);
      await open(SIGN_IN, {}, "root");
    },
    dismiss: () => notice.set(null),
    async signOut() {
      // This phone first, and nobody is asked for it: whoever holds it next
      // sees nothing of a customer's, connection or none.
      newEra();
      nav.setRoutes([]);
      swept();
      notice.set(null);
      signedIn.set(false);
      locked.set(false);
      left = pending = null;
      who = null;
      const token = await door.leave();
      // Then the server, with the token taken along for this one request.
      if (token !== null) void door.over(token);
    },
    dispose() {
      gone = true;
      for (const page of drawn) page.dispose();
    },
  };
}
