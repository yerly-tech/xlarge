/**
 * What happens between a server's screens: opening one, sending what it asks,
 * signing in, reading the next page of a list, and saying what went wrong while
 * what was drawn stays. It draws nothing.
 */

import { computed, effect, network, signal, untracked, windowSize, type Accessor } from "nsh";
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
import { NetFault, type Fault } from "./net";
import { MORE, isObject, type Json, type Refusal } from "./protocol";
import { say, tell, type Dictionary } from "./words";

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

/** What needs a browser or a file, and has no way on this app yet. */
const NOT_HERE = new Set(["auth.passkey_start", "auth.single_sign_on_start"]);

/** One screen of the server, drawn and kept while it is in the stack. */
export interface Page {
  readonly name: string;
  readonly context: Json;
  readonly surface: SurfaceSignalStore;
  readonly registry: ComponentRegistry;
  readonly answer: (record: Json) => void;
  /** Whether a list on it says it has more rows. */
  readonly hasMore: Accessor<boolean>;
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

/** Thrown through the renderer so that a form keeps what was typed until the
 *  server has answered; the renderer reads a dispatch that threw as not sent. */
class Waiting extends Error {}

type Place = "push" | "replace" | "root";

/** The rows key of a list on the surface that has another page. */
function listWithMore(surface: SurfaceSignalStore, more: unknown): string | undefined {
  if (!isObject(more)) return undefined;
  let found: string | undefined;
  for (const component of surface.surface.components.values()) {
    if (component.type !== "Table") continue;
    const rows = component.properties["rows"];
    const path = isObject(rows) ? rows["@path"] : undefined;
    const key = typeof path === "string" ? path.replace(/^\//, "") : "";
    if (isObject(more[key])) found = key;
  }
  return found;
}

export function createShell(door: Door): Shell {
  const nav = createNavStack<Page>([]);
  const notice = signal<Notice | null>(null);
  const running = signal(0);
  const signedIn = signal(false);
  const locked = signal(false);
  let dictionary: Dictionary = {};
  /** The screens whose words are here already; `*` is all of them. */
  const spoken = new Set<string>();
  /** The newest screen asked for: an older one's answer is not drawn over it. */
  let turn = 0;
  const drawn = new Set<Page>();
  let writing = false;
  let paging = false;
  let gone = false;
  /** What was asked for when the session was found to have ended. */
  let pending: { readonly name: string; readonly context: Json } | null = null;

  const words = (code: string, params?: Readonly<Record<string, string>>): string =>
    tell(dictionary, code, params);

  const faultText = (fault: Fault, wrote: boolean): string => {
    const why = say(`fault.${fault}`);
    if (wrote) return `${why} ${say("fault.not_sent")}`;
    return nav.routes().length > 0 ? `${why} ${say("fault.kept")}` : why;
  };

  /** Runs one question; a failure becomes a notice and nothing drawn is lost. */
  async function asking<T>(work: () => Promise<T>, retry?: () => void): Promise<T | undefined> {
    running.set(running() + 1);
    try {
      return await work();
    } catch (error) {
      if (gone) return undefined;
      if (!(error instanceof NetFault)) throw error;
      notice.set({
        text: faultText(error.fault, retry === undefined),
        offline: error.fault === "offline",
        ...(retry === undefined ? {} : { retry }),
      });
      return undefined;
    } finally {
      running.set(running() - 1);
    }
  }

  const refuse = (refusal: Refusal): void =>
    notice.set({ text: words(refusal.code, refusal.params), offline: false });

  function draw(name: string, context: Json, messages: readonly unknown[]): Page | null {
    const answer = signal<Json | null>(null);
    const translate = (code: string): string => words(code);
    const drawing = registerXlargeCatalogComponents(new ComponentRegistry(), {
      translate,
      requiredMessage: words("action.bad_input"),
      emptyMessage: words("list.empty"),
      searchPlaceholder: words("list.search"),
      moreLabel: words("list.more"),
      cancelLabel: words("action.cancel"),
      backLabel: words("action.back"),
      dismissLabel: say("action.dismiss"),
      confirmQuestion: words("action.confirm"),
      serverOrigin: door.place.origin,
      answer: () => answer(),
    });
    const registry = reachable(drawing, {
      translate,
      searchLabel: words("list.search"),
      emptyLabel: words("list.empty"),
    });
    let page: Page | null = null;
    const store = new A2uiStore({
      catalogs: [Catalog.fromJson(catalog)],
      // A server newer than this app may send what its catalog has not; the
      // rest of the screen is still worth drawing.
      strictMode: false,
      onError: () => undefined,
      onAction: (envelope) => {
        if (page !== null && act(page, envelope.action)) throw new Waiting();
      },
    });
    try {
      store.processMessages(adapted(messages, untracked(windowSize).width) as never);
    } catch {
      store.dispose();
      return null;
    }
    const surface = untracked(store.surfaces)[0];
    if (surface === undefined || untracked(surface.rootNode) === undefined) {
      store.dispose();
      return null;
    }
    const left = surface.dataSignal(`/${MORE}`);
    page = {
      name,
      context,
      surface,
      registry,
      answer: (record) => answer.set(record),
      hasMore: () => listWithMore(surface, left()) !== undefined,
      dispose: () => store.dispose(),
    };
    return page;
  }

  function put(page: Page, place: Place): void {
    const before = untracked(nav.routes);
    const after =
      place === "root"
        ? [page]
        : place === "replace"
          ? [...before.slice(0, -1), page]
          : [...before, page];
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
    if (spoken.has("*") || spoken.has(screen)) return;
    const { words: next, covers } = await door.words(screen);
    dictionary = { ...dictionary, ...next };
    for (const name of [screen, ...covers]) spoken.add(name);
  }

  async function open(name: string, context: Json, place: Place): Promise<void> {
    const mine = ++turn;
    const atTheDoor = AT_THE_DOOR.has(name);
    // Starting again lets go of a sign-in that waits for its second step.
    if (name === SIGN_IN && !signedIn()) door.letGo();
    const got = await asking(
      () =>
        Promise.all([
          door.send({ name, context, surfaceId: nav.routes().at(-1)?.surface.surfaceId ?? "" }),
          learn(name.slice("screen:".length)),
        ]),
      () => void open(name, context, place),
    );
    if (got === undefined || gone || mine !== turn) return;
    const [answer] = got;
    if (answer.kind === "refused") {
      if (answer.status === 401 && !atTheDoor) await sessionEnded({ name, context });
      else refuse(answer.refusal);
      return;
    }
    const page = answer.kind === "screen" ? draw(name, context, answer.messages) : null;
    if (page === null) {
      notice.set({ text: say("screen.broken"), offline: false });
      return;
    }
    if (!atTheDoor) notice.set(null);
    put(page, atTheDoor ? "root" : place);
  }

  async function sessionEnded(asked: { name: string; context: Json } | null): Promise<void> {
    const had = signedIn();
    await door.forget();
    signedIn.set(false);
    pending = asked?.name === HOME ? null : asked;
    await open(SIGN_IN, {}, "root");
    if (had) notice.set({ text: say("screen.signed_out"), offline: false });
  }

  /** The screen on top, read again about the same thing. */
  async function again(): Promise<void> {
    const top = nav.routes().at(-1);
    if (top !== undefined) await open(top.name, top.context, "replace");
  }

  async function granted(token: string, next: unknown): Promise<void> {
    notice.set(null);
    if (typeof next === "string") {
      door.hold(token);
      await open(`screen:${next}`, {}, "root");
      return;
    }
    const kept = await door.keep(token);
    if (gone) return;
    signedIn.set(true);
    const going = pending;
    pending = null;
    await open(HOME, {}, "root");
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
    await open(signedIn() ? HOME : SIGN_IN, {}, "root");
  }

  /** Rows a list was asked for, and where they stop, put where it reads them. */
  function settle(page: Page, key: string, rows: readonly unknown[], rest: Json | null): void {
    const model = page.surface.surface.dataModel;
    const left = { ...((model.get(`/${MORE}`) as Json | undefined) ?? {}) } as Record<string, unknown>;
    if (rest === null) delete left[key];
    else left[key] = rest;
    page.surface.setData(`/${key}`, rows);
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
      if (answer.status === 401) await sessionEnded({ name: page.name, context: page.context });
      else refuse(answer.refusal);
      return null;
    }
    return answer.kind === "record" ? answer.record : null;
  }

  let searches = 0;
  async function search(page: Page, key: string, name: string, input: Json): Promise<void> {
    const mine = ++searches;
    const answer = await asking(
      () => door.send({ name, context: input, surfaceId: page.surface.surfaceId }),
      () => void search(page, key, name, input),
    );
    if (mine !== searches) return;
    const record = await read(page, answer);
    if (record === null) return;
    notice.set(null);
    settle(page, key, rowsOf(record), restOf(name, input, record));
  }

  async function more(): Promise<void> {
    const page = nav.routes().at(-1);
    if (page === undefined || paging) return;
    const model = page.surface.surface.dataModel;
    const left = model.get(`/${MORE}`);
    const key = listWithMore(page.surface, left);
    if (key === undefined) return;
    const next = (left as Json)[key] as Json;
    const name = next["action"];
    if (typeof name !== "string") return;
    const input = isObject(next["input"]) ? next["input"] : {};
    paging = true;
    try {
      const answer = await asking(
        () =>
          door.send({
            name,
            context: { ...input, cursor: next["cursor"] },
            surfaceId: page.surface.surfaceId,
          }),
        () => void more(),
      );
      const record = await read(page, answer);
      // A search that replaced the rows meanwhile has its own next page.
      if (record === null || (model.get(`/${MORE}`) as Json | undefined)?.[key] !== next) return;
      const have = model.get(`/${key}`);
      notice.set(null);
      settle(
        page,
        key,
        [...(Array.isArray(have) ? have : []), ...rowsOf(record)],
        restOf(name, input, record),
      );
    } finally {
      paging = false;
    }
  }

  /** A write, sent once. It is never repeated without the person. */
  async function write(
    page: Page,
    name: string,
    context: Json,
    source: string,
    from: { readonly type: string; readonly properties: Json } | undefined,
  ): Promise<void> {
    writing = true;
    let answer: Answer | undefined;
    try {
      answer = await asking(() =>
        door.send({ name, context, surfaceId: page.surface.surfaceId, source }),
      );
    } finally {
      writing = false;
    }
    if (answer === undefined || gone) return;
    if (answer.kind === "refused") {
      if (answer.refusal.code === "identity.second_step_too_many_wrong") {
        await open(SIGN_IN, {}, "root");
        refuse(answer.refusal);
      } else if (answer.status === 401 && !AT_THE_DOOR.has(page.name)) {
        await sessionEnded({ name: page.name, context: page.context });
      } else refuse(answer.refusal);
      return;
    }
    if (answer.kind !== "record") return;
    const record = answer.record;
    if (typeof record["token"] === "string") {
      await granted(record["token"], record["next"]);
      return;
    }
    page.answer(record);
    notice.set(null);
    // A form that shows part of its answer stays, and a field's or a table's
    // own question changed nothing.
    if (from === undefined || from.properties["answer"] !== undefined) return;
    if (from.type === "Field" || from.type === "Table") return;
    const after = from.properties["after"];
    if (after === "back") {
      nav.pop();
      await again();
    } else if (typeof after === "string" && after.startsWith("screen:")) {
      await open(after, page.context, after === page.name ? "replace" : "push");
    } else {
      await again();
    }
    const said = record["said"];
    if (isObject(said) && typeof said["code"] === "string") {
      notice.set({
        text: words(said["code"], said["params"] as Readonly<Record<string, string>> | undefined),
        offline: false,
      });
    }
  }

  /** What the person pressed. Answers whether the renderer must keep the form. */
  function act(
    page: Page,
    action: { readonly name: string; readonly sourceComponentId: string; readonly context: Json },
  ): boolean {
    const { name, context, sourceComponentId } = action;
    if (NOT_HERE.has(name) || name.startsWith("export:")) {
      notice.set({ text: say("screen.not_here"), offline: false });
      return true;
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
      void open(name, about, name === page.name ? "replace" : "push");
      return false;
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
        void search(page, path.replace(/^\//, ""), name, context);
        return true;
      }
    }
    if (writing) return true;
    void write(page, name, about, sourceComponentId, from);
    return from?.type === "Form" || from?.properties["after"] !== undefined;
  }

  // A line that comes back asks again for what it lost.
  effect(() => {
    if (!network().online) return;
    const waiting = untracked(notice);
    if (waiting?.offline === true) waiting.retry?.();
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
      // The server is told when it can be; this phone forgets either way.
      if (!door.signedIn) await door.resume();
      if (door.signedIn) {
        try {
          await door.send({ name: "auth.sign_out", context: {} });
        } catch {
          // Nobody answered: the session ends here and runs out there.
        }
      }
      await door.forget();
      signedIn.set(false);
      locked.set(false);
      pending = null;
    },
    dispose() {
      gone = true;
      for (const page of drawn) page.dispose();
    },
  };
}
