import { createEffect, createMemo, createSignal, onCleanup, untrack } from "solid-js";
import { Errored, For, Show, render, type JSX } from "@solidjs/web";
import { DOOR_SCREENS, SIGN_IN_FLOW, createSurface, type Told } from "./surface";
import { FrontPage, type Door } from "./frontpage";
import { rememberLegal } from "./notice";
import { SandboxBar, type Clock } from "./sandbox";
import { createPalette } from "./palette";
import { Helper, forgetHelper, showMessages, type OpenedScreen, type WrittenGuide } from "./helper";
import { GuideBar, Panels, ancestorDialog } from "./panels";
import { showChat } from "./chat";
import { stepAway, stopPresence, watchPresence } from "./presence";
import { Corner } from "./corner";
import { Tour } from "./tour";
import { Dialog } from "./components/dialog";
import { refusalText, loadScreenWords, loadWholeWords, language, setLanguage, t } from "./i18n";
import { describe, forget, workspace, type NavEntry } from "./workspace";
import { headers, setToken, token } from "./session";
import { Icon } from "./icons";
import { registered } from "./languages";
import { pageTitle } from "./renderer";
import { Survey, openSurvey, type OpenSurvey } from "./survey";
import { Sidebar, Wordmark } from "./shell/menu";
import { TopBar, noticeKey, type Notice } from "./shell/topbar";
import { Skeleton } from "./components/empty";
import { Toast } from "./components/feedback";

import "./index.css";
import { toServer } from "./door";
import { request, waiting } from "./request";
import { listenBell } from "./bell";
import { noteSessionGrants } from "./write-key";

// A portal link's answer is the session itself. A repeat of that write keeps
// the id and not the secret (spec 032), so it cannot be finished from the
// repeat. Named here: this file already opens those links, and the key helper
// does not name a module.
noteSessionGrants(["customer_portal.open", "subcontracting.portal_open"]);

// The shell: a menu, a bell, a palette, and whatever screen is showing.
//
// None of it knows what a partner is. The menu is what the server said this
// person may open, built from the manifests it was compiled with, so a new
// module appears here by existing rather than by anybody editing this file.
//
// How it looks is spec 007, the previous panel's shell: the workspace's logo
// over a menu in coloured groups, each entry with its icon, groups that fold
// away and a star to pin an entry on top; a bar across the top with where the
// person is, the search, the bell, light or dark, the language and who they
// are. On a narrow screen the menu is a drawer.

/// The screen this client falls back to when the menu has not arrived yet:
/// nobody is signed in, so the server is about to answer with the door anyway.
/// It is the platform's own screen and never a module's — a module name here
/// was every person in a workspace without that module landing on a padlock.
const DASHBOARD = "screen:shell.dashboard";

function bareScreen(screen: string): string {
  return screen.startsWith("screen:") ? screen.slice("screen:".length) : screen;
}

function App() {
  const [ready, setReady] = createSignal(false);
  const [failed, setFailed] = createSignal<string | null>(null);
  const [bell, setBell] = createSignal<Notice[]>([]);
  // How the bell asks the server again. Set once listening is asked for,
  // including when the ticket never arrives. It does nothing before that.
  const [refresh, setRefresh] = createSignal<() => void>(() => () => {});
  /** Whether this is the demo's front door: a server's bare domain, where
   *  there is no workspace to open, only one to make (ADR 0026). */
  const [frontDoor, setFrontDoor] = createSignal(false);
  // What the server said at the door: the front page's settings, and on a
  // demo laboratory's own address, its clock (spec 011).
  const [door, setDoor] = createSignal<Door>({});
  const [clock, setClock] = createSignal<Clock | null>(null);
  /** The survey an applicant's link opened, or why it opened nothing. It is
   *  drawn over the door: a stranger has no session, and the questions are a
   *  public read. */
  const [survey, setSurvey] = createSignal<{ token: string; survey: OpenSurvey } | null>(null);
  const [surveyRefused, setSurveyRefused] = createSignal<string | null>(null);
  /** Whether the menu is open over the screen, on a screen too narrow to keep
   *  it beside. */
  const [drawer, setDrawer] = createSignal(false);
  // The top bar's button that opens the drawer, which gets the focus back.
  let menuToggle: HTMLButtonElement | undefined;
  /** The latest screen YerlyBot opened, and the chip that says so (spec 150).
   *  One step: the next open replaces it. Dismiss leaves the screen. Undo
   *  goes back one screen and does not call the model. The chip is drawn
   *  above a dialog so undo stays pressable while a filled form is open. */
  const [openedBy, setOpenedBy] = createSignal<OpenedScreen | null>(null);
  /** Panels one open drew, and which tab is showing below `lg`. */
  const [panels, setPanels] = createSignal<OpenedScreen[]>([]);
  const [panelTab, setPanelTab] = createSignal(0);
  /** Dismiss hides the chip and leaves the screen, the panels, or the guide. */
  const [chipOff, setChipOff] = createSignal(false);
  type GuideNow = { guide: WrittenGuide; at: number; wait: boolean; replaced: boolean };
  type Snapshot =
    | { kind: "panels"; panels: OpenedScreen[] }
    | { kind: "screen"; screen: string; about: unknown };
  /** The guide being walked, and what it replaced, so one undo returns. */
  const [guide, setGuide] = createSignal<GuideNow | null>(null);
  const [before, setBefore] = createSignal<Snapshot | null>(null);
  /** The event stream the bell listens on, while there is one. */
  let stream: EventSource | null = null;

  /** The first screen: whatever the server put first in this person's menu,
   *  which it has already filtered to what they may open. */
  const home = () => workspace()?.nav[0]?.screen ?? DASHBOARD;

  const surface = createSurface(
    home,
    {
      signedIn: () => void listen(),
      signedOut: () => leave(),
      // A notice read, or all of them, on the notifications page: the bell is
      // asked again rather than left ringing for what was just read.
      acted: (action) => {
        if (action.startsWith("notify.")) reread();
      },
    },
    () => {
      const entry = section();
      return entry
        ? {
            icon: entry.icon,
            accent: entry.accent,
            screen: entry.screen,
            stage: entry.stage,
            first: entry.first,
          }
        : null;
    },
  );
  const screen = createMemo(() => surface.view());
  // Three quiet surfaces. Called here, not in a loop, so each slot is stable.
  const panelOne = createSurface(home, {}, () => null, true);
  const panelTwo = createSurface(home, {}, () => null, true);
  const panelThree = createSurface(home, {}, () => null, true);
  const panelSlots = [panelOne, panelTwo, panelThree];
  const panelViews = [panelOne.view, panelTwo.view, panelThree.view];
  createEffect(() => panels().length, (count) => {
    for (const slot of panelSlots.slice(count)) slot.closePanel();
  });
  const palette = createPalette((name, about) => void open(name, about, true));

  /**
   * The menu entry the screen on display belongs to, for its header, its
   * breadcrumb and the entry the menu shows as open.
   *
   * The screen itself when it is in the menu. Otherwise the entry it was
   * reached from — a sample opened from the samples list belongs to the
   * samples — as long as it is a screen of the same module, which is the part
   * of a screen's name before its first dot; failing that, the first entry of
   * that module. No module is named here: only the shape of a name.
   */
  let last: NavEntry | null = null;
  const section = createMemo<NavEntry | null>(() => {
    const id = surface.surfaceId();
    const here = workspace();
    if (!id || !here) return null;
    // Signed in, with the first screen still on its way: what is drawn is the
    // door, whose name begins like My account's. It belongs to no entry.
    if (DOOR_SCREENS.has(`screen:${id}`)) return null;
    const exact = here.nav.find((entry) => entry.screen === `screen:${id}`);
    if (exact) return (last = exact);
    const module = `screen:${id.split(".")[0]}.`;
    if (last?.screen.startsWith(module) && here.nav.includes(last)) return last;
    const kin = here.nav.find((entry) => entry.screen.startsWith(module));
    if (kin) return (last = kin);
    return null;
  });

  void (async () => {
    try {
      // Read once, deliberately. Solid's strict mode flags a signal read
      // outside a tracking scope because it usually means an update that will
      // never arrive; here the language at startup is all we want, and saying
      // so is better than reading it by accident.
      await words(untrack(language));
      // A visitor sent on from the demo's front door carries a session for
      // their new laboratory after the `#`, where no server and no log sees
      // it. Kept, and taken out of the address before anything else happens.
      const handed = /^#session=([A-Za-z0-9._~-]+)$/.exec(window.location.hash)?.[1];
      if (handed) {
        window.history.replaceState(null, "", window.location.pathname + window.location.search);
        setToken(handed);
      }
      const said = await askTheDoor();
      rememberLegal(said.legal);
      setDoor(said);
      if (said.sandbox) setClock(said.sandbox);
      if (said.frontDoor === true) {
        setFrontDoor(true);
        setReady(true);
        return;
      }
      // Back from the workspace's single sign-on provider (spec 074) at
      // `/sso`, with its code and the sign-in's `state` in the address. Both
      // leave the address bar before anything else happens; the door is drawn,
      // then answers them with a session, the second step's screen, or the
      // words every refusal has — a provider that said no sends no code, and
      // is answered the same way.
      if (window.location.pathname === "/sso") {
        const back = new URLSearchParams(window.location.search);
        window.history.replaceState(null, "", "/");
        // The flow this tab kept while it was away, taken once.
        let flow = "";
        try {
          flow = window.sessionStorage.getItem(SIGN_IN_FLOW) ?? "";
          window.sessionStorage.removeItem(SIGN_IN_FLOW);
        } catch {
          // No storage: no flow, which the door refuses like any other.
        }
        await surface.start();
        await surface.dispatch("auth.single_sign_on", {
          flow,
          state: back.get("state") ?? "",
          code: back.get("code") ?? "",
        });
        setReady(true);
        return;
      }
      // A customer following the link the laboratory sent them. The secret
      // leaves the address bar before anything else happens, so it is not left
      // in the history or copied out with the address; then it is turned into
      // a portal session, which lands on the customer's own samples.
      const link = /^#portal=([0-9a-f]{64})$/.exec(window.location.hash)?.[1];
      if (link) {
        window.history.replaceState(null, "", window.location.pathname + window.location.search);
        // The refusal a dead link is shown is the portal module's words, and
        // it is drawn by an action rather than a `screen:` open. Read them
        // before asking, so "this link opens nothing" is a sentence and not
        // the code (spec 170).
        try {
          await loadWholeWords();
        } catch {
          // Still ask: a dictionary that does not answer must not hide the
          // door's own answer.
        }
        await surface.dispatch("customer_portal.open", { link });
        // Opened or refused, this is a customer and not somebody with an
        // account here: a refused link says why — gone, withdrawn, too many
        // tries — and stops, rather than giving way to the staff sign-in.
        setReady(true);
        return;
      }
      // A subcontractor following the link the workshop sent them. The same
      // shape as a customer's: the secret leaves the address bar before it is
      // used, becomes a portal session, and lands on their own orders rather
      // than on the customer's samples.
      const subcontractor = /^#subcontractor=([0-9a-f]{64})$/.exec(window.location.hash)?.[1];
      if (subcontractor) {
        window.history.replaceState(null, "", window.location.pathname + window.location.search);
        try {
          await loadWholeWords();
        } catch {
          // Still ask: a dictionary that does not answer must not hide the
          // door's own answer.
        }
        const opened = await surface.dispatch("subcontracting.portal_open", { link: subcontractor });
        if (opened) await surface.dispatch("screen:subcontracting.portal");
        setReady(true);
        return;
      }
      // An applicant following the survey link the recruitment team sent.
      // It opens no session: the questions are a public read and the answers
      // a public write, so the secret leaves the address bar and the survey
      // is drawn over the door.
      const surveyLink = /^#survey=([0-9a-f]{64})$/.exec(window.location.hash)?.[1];
      if (surveyLink) {
        window.history.replaceState(null, "", window.location.pathname + window.location.search);
        try {
          await loadWholeWords();
        } catch {
          // Still ask: a dictionary that does not answer must not hide the
          // door's own answer.
        }
        try {
          setSurvey({ token: surveyLink, survey: await openSurvey(surveyLink) });
        } catch (error) {
          setSurveyRefused(error instanceof Error ? error.message : String(error));
        }
        setReady(true);
        return;
      }
      // A password reset from the mail. The token leaves the address bar
      // before anything else happens, then the reset page is filled with it.
      const reset = /^#reset=([0-9a-f]{64})$/.exec(window.location.hash)?.[1];
      if (reset) {
        window.history.replaceState(null, "", window.location.pathname + window.location.search);
        await surface.dispatch("screen:auth.reset-password");
        surface.prefill({ token: reset });
        setReady(true);
        return;
      }
      // A program asking for this person's consent (spec 036) sends the
      // browser here with its request after the `#`. Taken out of the address
      // first, then the consent screen about it: signed in, it opens; not, the
      // sign-in comes first and the screen after it.
      const connect = /^#connect=([0-9a-z]{10,40})$/.exec(window.location.hash)?.[1];
      if (connect) {
        window.history.replaceState(null, "", window.location.pathname + window.location.search);
        await afterSignIn();
        await surface.dispatch("screen:agents.connect", { id: connect });
        setReady(true);
        return;
      }
      // The menu first, then the screen. The first screen is the one the
      // server put first in the menu, so asking for it before the menu has
      // arrived is asking this client to know one — which is how a module's
      // screen name came to be written here.
      await afterSignIn();
      // The first screen arrives through the same door as every later one, so
      // there is no separate boot path to keep in step: if there is no session,
      // the dispatcher shows the sign-in screen instead.
      await surface.start();
      setReady(true);
    } catch (error) {
      // A server that is not there is not a blank page.
      setFailed(String(error));
    }
  })();

  /** The menu, the palette and the bell, once there is a session to read them
   *  with. Called at boot and again after signing in. */
  async function afterSignIn(): Promise<void> {
    if (!(await describe())) return;
    void listen();
  }

  async function words(chosen: string, screen?: string): Promise<void> {
    await loadScreenWords(screen, chosen);
    if (chosen !== language()) return;
    // Upper case follows the page's language: a Turkish small dotted i is a
    // capital with its dot in a heading written in capitals, an English one
    // is a plain I.
    document.documentElement.lang = chosen;
    document.documentElement.dir = registered(chosen)?.direction ?? "ltr";
  }

  /** The front page in another language: it has no screen to redraw. */
  async function speak(chosen: string): Promise<void> {
    setLanguage(chosen);
    await words(chosen);
  }

  /** The company changed. The screen is about the company's own records, so
   *  it is read again; the workspace and the menu around it are not. */
  function companySwitched(): void {
    const screenId = surface.surfaceId();
    if (!screenId) return;
    const about = surface.about();
    void surface.dispatch(
      `screen:${screenId}`,
      typeof about === "object" && about !== null ? (about as Record<string, unknown>) : undefined,
    );
  }

  async function switchTo(chosen: string): Promise<void> {
    setFailed(null);
    setLanguage(chosen);
    const session = token();
    try {
      await words(chosen, surface.surfaceId() ?? undefined);
    } catch {
      if (session === token() && chosen === language()) setFailed(t("shell.failed"));
      return;
    }
    if (session !== token() || chosen !== language()) return;
    // The screen is drawn from codes, so it has to be asked for again to be
    // read in the new language — about the record it was about. Asked for
    // bare, a sample's screen refused itself (the phase-3 audit, spec 010).
    // Read again rather than opened again: what somebody was typing stays in
    // its boxes, and is still in the language it was typed in.
    if (surface.surfaceId() || surface.opening()) {
      await surface.refresh(true);
    } else {
      await surface.dispatch(home());
    }
  }

  /** Open a screen from the menu, the palette or the breadcrumb. The palette
   *  says so, because its opening words replace whatever the list's box was
   *  holding even when it is the same list about the same thing. */
  async function open(
    screen: string,
    about?: Record<string, unknown>,
    fromPalette = false,
  ): Promise<void> {
    setDrawer(false);
    await surface.dispatch(screen, about, undefined, undefined, fromPalette);
  }

  function applySlots(items: OpenedScreen[]): void {
    items.slice(0, 3).forEach((open, index) => {
      panelSlots[index]?.holdOpen(open);
      void panelSlots[index]?.dispatch(open.screen, open.context);
    });
  }

  /** The product opens the screen the server already checked. The draft is
   *  held before the screen is asked for, because the screen arrives empty
   *  and would otherwise wipe what the open filled in. A single open replaces
   *  panels. */
  function showOpened(open: OpenedScreen): void {
    setPanels([]);
    setGuide(null);
    setBefore(null);
    setChipOff(false);
    surface.clearHighlight();
    setOpenedBy(open);
    surface.holdOpen(open);
    void surface.dispatch(open.screen, open.context);
  }

  /** One open of several screens. One history step, so one undo restores the
   *  screen that was showing. Closing or moving a panel does not add a step. */
  function showPanels(items: OpenedScreen[]): void {
    const shown = items.slice(0, 3);
    setGuide(null);
    surface.clearHighlight();
    setOpenedBy(null);
    setBefore(null);
    setChipOff(false);
    setPanelTab(0);
    const id = surface.surfaceId();
    const step = {
      xlarge: 1 as const,
      screen: id ? `screen:${id}` : home(),
      about: surface.about(),
    };
    try {
      window.history.pushState(step, "");
    } catch {
      // The panels still open. Undo then has no earlier step to return to.
    }
    setPanels(shown);
    applySlots(shown);
  }

  /** Step one opens like a single screen. Panels close, and undo returns to
   *  them or to the screen that was showing. */
  function showGuide(written: WrittenGuide, open: OpenedScreen): void {
    const had = panels().length > 0;
    if (had) {
      setBefore({ kind: "panels", panels: panels() });
    } else {
      const id = surface.surfaceId();
      setBefore({
        kind: "screen",
        screen: id ? `screen:${id}` : home(),
        about: surface.about(),
      });
    }
    setPanels([]);
    setOpenedBy(null);
    setChipOff(false);
    setGuide({ guide: written, at: 0, wait: false, replaced: had });
    surface.setHighlight(written.steps[0]?.highlight ?? null);
    surface.holdOpen(open);
    void surface.dispatch(open.screen, open.context);
  }

  /** Next or Back. A step that needs the draft waits until the person's own
   *  save is already showing that screen. The same screen only moves the ring. */
  function showGuideStep(index: number): void {
    const now = guide();
    if (!now) return;
    const step = now.guide.steps[index];
    if (!step) return;
    const target = bareScreen(step.screen);
    const here = surface.surfaceId() ?? "";
    if (step.needsDraft && here !== target) {
      setGuide({ ...now, wait: true });
      return;
    }
    setGuide({ ...now, at: index, wait: false });
    surface.setHighlight(step.highlight);
    if (here !== target) {
      surface.holdOpen({ screen: step.screen, dialog: step.dialog });
      void surface.dispatch(step.screen, {});
      return;
    }
    const dialog = step.dialog ?? ancestorDialog(surface.components(), step.highlight);
    surface.showDialog(dialog);
  }

  function nextGuide(): void {
    const now = guide();
    if (!now || now.at + 1 >= now.guide.steps.length) return;
    showGuideStep(now.at + 1);
  }

  function backGuide(): void {
    const now = guide();
    if (!now || now.at === 0) return;
    showGuideStep(now.at - 1);
  }

  function closePanel(index: number): void {
    const next = panels().filter((_, at) => at !== index);
    setPanels(next);
    if (panelTab() >= next.length) setPanelTab(Math.max(0, next.length - 1));
    applySlots(next);
  }

  function movePanel(index: number, delta: number): void {
    const next = panels().slice();
    const to = index + delta;
    if (to < 0 || to >= next.length) return;
    const [item] = next.splice(index, 1);
    if (!item) return;
    next.splice(to, 0, item);
    setPanels(next);
    setPanelTab(to);
    applySlots(next);
  }

  /** One undo. A guide returns to the snapshot it replaced. Panels go back
   *  one history step. A single open does the same, and drops its draft. */
  function undoOpened(): void {
    const walking = guide();
    const snap = before();
    if (walking && snap) {
      setGuide(null);
      setBefore(null);
      setChipOff(false);
      surface.clearHighlight();
      surface.clearOpened();
      if (snap.kind === "panels") {
        setPanels(snap.panels);
        setPanelTab(0);
        applySlots(snap.panels);
      } else {
        setPanels([]);
        void surface.dispatch(snap.screen, snap.about);
      }
      return;
    }
    if (panels().length > 0) {
      window.history.back();
      return;
    }
    setOpenedBy(null);
    surface.clearOpened();
    window.history.back();
  }

  const chipText = (): string => {
    const walking = guide();
    if (walking) {
      return t("helper.opened_guide", {
        guide: walking.guide.title,
        step: `${walking.at + 1}/${walking.guide.steps.length}`,
      });
    }
    const openPanels = panels();
    if (openPanels.length > 0) {
      return t("helper.opened_panels", {
        screens: openPanels.map((panel) => t(panel.label)).join(", "),
      });
    }
    const open = openedBy();
    if (!open) return "";
    return open.name
      ? t("helper.opened_about", { screen: open.label, name: open.name })
      : t("helper.opened", { screen: open.label });
  };

  function onPop(): void {
    if (panels().length > 0) setPanels([]);
    if (guide()) {
      setGuide(null);
      surface.clearHighlight();
    }
  }
  window.addEventListener("popstate", onPop);
  onCleanup(() => window.removeEventListener("popstate", onPop));

  createEffect(
    () => [workspace() && token(), language()] as const,
    ([session, chosen]) => {
      if (session) watchPresence(chosen);
      else stopPresence();
    },
  );

  let reconnect: ReturnType<typeof setTimeout> | undefined;
  let listener = 0;
  function stopBell(): void {
    listener++;
    bellTurn++;
    clearTimeout(reconnect);
    stream?.close();
    stream = null;
  }
  onCleanup(stopBell);
  onCleanup(stopPresence);

  async function signOut(): Promise<void> {
    try {
      await stepAway();
      await surface.dispatch("auth.sign_out");
    } catch {
      // A server that cannot be reached cannot end the session, but this
      // browser can still stop holding it. Before, a failed request left the
      // token in place and the button looked like it did nothing.
    } finally {
      leave();
      window.location.reload();
    }
  }

  /** Forget everything that belonged to the person who was signed in. */
  function leave(): void {
    setToken(null);
    forget();
    forgetHelper();
    palette.hide();
    setPanels([]);
    setGuide(null);
    setBefore(null);
    setOpenedBy(null);
    surface.stopFollowing();
    stopPresence();
    stopBell();
    setBell([]);
  }

  /** The bell as the server has it now: what this person has not read, and
   *  nothing they have. `keep` only ever adds, because the stream and the
   *  list can bring the same notice twice. */
  let bellTurn = 0;
  function reread(): void {
    const session = token();
    if (!session) return;
    const turn = ++bellTurn;
    const before = new Set(bell().map(noticeKey));
    void request(toServer("/api/v1/action"), {
      method: "POST",
      headers: headers(),
      body: JSON.stringify({ surfaceId: "", action: "notify.list", context: { limit: 20 } }),
    })
      .then((response) => (response.ok ? response.json() : null))
      .then((page) => {
        if (turn !== bellTurn || session !== token() || !Array.isArray(page?.rows)) return;
        const rows = page.rows as Notice[];
        setBell((latest) => {
          const fresh = latest.filter((notice) => !before.has(noticeKey(notice)));
          const keys = new Set(fresh.map(noticeKey));
          return [...fresh, ...rows.filter((notice) => !keys.has(noticeKey(notice)))].slice(0, 20);
        });
      })
      .catch(() => {
        // The bell stays as it was.
      });
  }

  /** Add notices to the bell, newest first, each once. */
  function keep(arrived: Notice[]): void {
    const seen = new Set<string>();
    const merged = [...arrived, ...bell()].filter((notice) => {
      const key = noticeKey(notice);
      if (seen.has(key)) return false;
      seen.add(key);
      return true;
    });
    setBell(merged.slice(0, 20));
  }

  /** The bell, filling by itself. */
  async function listen(): Promise<void> {
    // An event stream cannot carry a header, so what travels in the address is
    // a ticket: a minute long, spent when it is used, and good for nothing but
    // listening. A session token in an address would end up in a log.
    // What was raised while nobody was looking is `notify.list`. The stream
    // carries only what arrives from now on. Asked when the stream opens, and
    // again whenever the bell is opened, including when the ticket never came.
    stopBell();
    const session = token();
    const mine = listener;
    const here = () => !!session && token() === session && mine === listener;
    await listenBell({
      hasToken: here,
      ticket: () =>
        request(toServer("/api/v1/action"), {
          method: "POST",
          headers: headers(),
          body: JSON.stringify({ surfaceId: "", action: "notify.ticket", context: {} }),
        })
          .then((response) => (response.ok ? response.json() : response.status >= 500 ? null : { ticket: undefined }))
          .catch(() => null),
      open: (name) => new EventSource(toServer(`/api/v1/events?ticket=${encodeURIComponent(name)}`)),
      list: () => {
        if (!here()) return;
        const turn = bellTurn;
        void request(toServer("/api/v1/action"), {
          method: "POST",
          headers: headers(),
          body: JSON.stringify({ surfaceId: "", action: "notify.list", context: { limit: 20 } }),
        })
          .then((response) => (response.ok ? response.json() : null))
          .then((page) => {
            if (here() && turn === bellTurn && Array.isArray(page?.rows)) keep(page.rows as Notice[]);
          })
          .catch(() => {
            // The bell stays as it is; the stream is still open.
          });
      },
      onNotice: (data) => {
        try {
          keep([JSON.parse(data) as Notice]);
        } catch {
          // A message this client cannot read is not a reason to stop listening.
        }
      },
      setRefresh: (refreshList) => setRefresh(() => refreshList),
      later: (waitMs, run) => {
        reconnect = setTimeout(run, waitMs);
      },
      current: () => stream,
      replace: (source) => {
        stream = source as EventSource | null;
      },
    });
  }

  /** Where the person is: the group, the entry, and the record when the
   *  screen is about one. The entry is a link back to it. */
  const crumbs = createMemo(() => {
    const entry = section();
    const root = surface.components().find((component) => component.id === "root");
    const title = root ? pageTitle(root, surface.model(), t) : "";
    const trail: { text: string; screen?: string }[] = [];
    if (entry) {
      trail.push({ text: t(`shell.group.${entry.group}`) });
      trail.push({ text: t(entry.label), screen: entry.screen });
    }
    if (title && (!entry || title !== t(entry.label))) trail.push({ text: title });
    return trail;
  });

  /** The screen the person is looking at, as a menu entry. */
  const current = () => section()?.screen ?? null;

  // The tab says where it is: the screen, then the workspace, so two
  // workspaces open in two tabs are told apart; before anybody signs in, the
  // product's own name (spec 012). On the public front page the tab says
  // that page's headline. Nothing until the words have arrived.
  createEffect(
    () => {
      const product = t("shell.product");
      if (product === "shell.product") return "";
      const here = workspace();
      if (!here) {
        if (!frontDoor()) return product;
        const headline = t("demo.page.title");
        if (headline === "demo.page.title") return product;
        return `${headline} · ${product}`;
      }
      const trail = crumbs();
      return [trail[trail.length - 1]?.text, here.workspace.name].filter(Boolean).join(" · ");
    },
    (title) => {
      if (title) document.title = title;
    },
  );

  return (
    <Show
      when={!frontDoor()}
      fallback={<FrontPage door={door()} onLanguage={(chosen) => void speak(chosen)} />}
    >
      <div>
        <Show when={survey()}>
          {(open) => <Survey token={open().token} survey={open().survey} />}
        </Show>
        <Show when={surveyRefused()}>
          {(code) => (
            <div class="fixed inset-0 z-50 overflow-y-auto bg-xl-field p-4 sm:p-8">
              <main class="mx-auto max-w-lg rounded-xl border border-xl-stroke bg-xl-card p-5 sm:p-6">
                <p role="alert" class="text-sm text-xl-danger">{t(code())}</p>
              </main>
            </div>
          )}
        </Show>
        {palette.view()}
        <Show
          when={workspace()}
          fallback={
            // Nobody is signed in: the door's card, and the two buttons in the
            // corner. Nothing else is added around the card (spec 152).
            <>
              <Corner onLanguage={(chosen) => void speak(chosen)} float />
              <main class="mx-auto flex min-h-screen max-w-md flex-col justify-center gap-6 p-6">
                <Wordmark />
                <Notices failed={failed()} refusal={surface.notice()} told={surface.told()} />
                <Busy />
                <Show when={ready()} fallback={<Waiting />}>
                  {screen()}
                </Show>
              </main>
            </>
          }
        >
          {(here) => (
            <div class="flex h-dvh">
              <Sidebar
                here={here()}
                current={current()}
                navigation={surface.navigation()}
                drawer={drawer()}
                closeDrawer={() => setDrawer(false)}
                toggle={() => menuToggle}
                onOpen={(screen) => void open(screen)}
              />

              {/* The page scrolls in `main`. The band under it is the bubble's,
                  and only while the bubble is drawn, so nothing on a screen
                  finishes underneath the button (spec 036). */}
              <div
                class={`flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden ${here().helper ? "xl-clear-bubble" : ""}`}
              >
                <TopBar
                  here={here()}
                  crumbs={crumbs()}
                  drawer={drawer()}
                  onDrawer={() => setDrawer(true)}
                  toggleRef={(element) => (menuToggle = element)}
                  onOpen={(screen) => void open(screen)}
                  onSearch={palette.show}
                  onCompanySwitched={companySwitched}
                  notices={bell()}
                  refreshBell={() => refresh()()}
                  openNotice={(notice) => {
                    // The team's answer is read in the bubble (spec 036):
                    // marked read, and the person stays where they are.
                    if (notice.code === "support.replied") {
                      void surface.dispatch("notify.read", { id: noticeKey(notice) });
                      showMessages();
                      return;
                    }
                    // A colleague wrote to this person (spec 077): the
                    // conversation opens in the bubble, which marks it read.
                    if (typeof notice.link === "string" && notice.link.startsWith("chat:")) {
                      showMessages();
                      showChat(notice.link);
                      return;
                    }
                    void surface.dispatch("notify.open", { id: noticeKey(notice) });
                  }}
                  allNotices={() => void open("screen:notify.page")}
                  onLanguage={(chosen) => void switchTo(chosen)}
                  onSignOut={() => void signOut()}
                />

                <main class="relative min-h-0 min-w-0 flex-1 overflow-y-auto px-(--safir-edge) py-4">
                  <Show when={clock()}>
                    {(ticking) => (
                      <SandboxBar
                        clock={ticking()}
                        legal={door().legal}
                        onKept={setClock}
                        role={here().person.role}
                      />
                    )}
                  </Show>
                  <Show when={!chipOff() && (guide() || panels().length > 0 || openedBy())}>
                    <div
                      class="relative z-[60] mb-3 flex flex-wrap items-center gap-2 rounded-xl border border-xl-stroke bg-xl-card px-3 py-2 text-sm text-xl-navy"
                      role="status"
                      data-open-chip="true"
                    >
                      <span class="min-w-0 flex-1">{chipText()}</span>
                      <button
                        type="button"
                        class="cursor-pointer rounded-lg px-2 py-1 font-semibold text-xl-blue hover:bg-xl-field"
                        onClick={() => undoOpened()}
                      >
                        {t("helper.undo")}
                      </button>
                      <button
                        type="button"
                        class="xl-icon-button"
                        aria-label={t("helper.dismiss_open")}
                        onClick={() => setChipOff(true)}
                      >
                        <Icon name="x" />
                      </button>
                    </div>
                  </Show>
                  <Show when={guide()}>
                    {(walking) => (
                      <GuideBar
                        step={`${walking().at + 1}/${walking().guide.steps.length}`}
                        sentence={walking().guide.steps[walking().at]?.sentence ?? ""}
                        wait={walking().wait ? t("helper.guide_save_first") : null}
                        replaced={walking().replaced ? t("helper.guide_replaced") : null}
                        canBack={walking().at > 0}
                        canNext={walking().at + 1 < walking().guide.steps.length}
                        onBack={backGuide}
                        onNext={nextGuide}
                      />
                    )}
                  </Show>
                  <Notices failed={failed()} refusal={surface.notice()} told={surface.told()}
                    openRequest={(id) => void surface.dispatch("screen:approvals.request", { id })} />
                  <Show keyed when={surface.proof()}>{step => <Proof finish={step.finish} verify={surface.verify} />}</Show>
                  <Busy />
                  <Show when={ready()} fallback={<Waiting />}>
                    {panels().length > 0 ? (
                      <Panels
                        panels={panels()}
                        views={panelViews}
                        tab={panelTab()}
                        onTab={setPanelTab}
                        onClose={closePanel}
                        onEarlier={(index) => movePanel(index, -1)}
                        onLater={(index) => movePanel(index, 1)}
                      />
                    ) : (
                      screen()
                    )}
                  </Show>
                </main>
              </div>
              <Tour />
              <Show when={here().helper}>
                {(helper) => (
                  <Helper
                    send={surface.send}
                    screen={() => surface.surfaceId()}
                    team={helper().team}
                    tell={(code) => surface.tell({ code })}
                    openNotice={(id) => void surface.dispatch("notify.open", { id })}
                    onOpened={showOpened}
                    onPanels={showPanels}
                    onGuide={showGuide}
                    panelCount={() => (guide() ? 0 : panels().length)}
                  />
                )}
              </Show>
            </div>
          )}
        </Show>
      </div>
    </Show>
  );
}

/** What stands in for a screen while it is on its way. */
function Waiting(): JSX.Element {
  return (
    <div class="flex flex-col gap-4" aria-busy="true">
      <Skeleton rows={1} height="2.75rem" width="16rem" />
      <Skeleton rows={4} />
    </div>
  );
}

/** What the server says at the door: whether this address is the demo's
 *  front page, and on a demo laboratory's address its clock. Anything else it
 *  says — no such route on an older server, no answer at all — is nothing,
 *  and the product opens as it always has. */
async function askTheDoor(): Promise<Door> {
  try {
    const response = await fetch(toServer("/api/v1/demo"));
    if (!response.ok) return {};
    return (await response.json()) as Door;
  } catch {
    return {};
  }
}


function Busy() {
  return (
    <Show when={waiting()}>
      {(seconds) => (
        <div class="mb-4">
          <Toast tone="warning">{t("shell.server_busy", { seconds: String(seconds()) })}</Toast>
        </div>
      )}
    </Show>
  );
}

function Proof(props: { finish: (ok: boolean) => void; verify: ReturnType<typeof createSurface>["verify"] }) {
  const [fault, setFault] = createSignal("");
  const [sending, setSending] = createSignal(false);
  return (
    <Dialog label={t("identity.step_up_needed")} closeLabel={t("action.close")} onClose={() => props.finish(false)}>
      <form class="flex flex-col gap-4" onSubmit={async event => {
        event.preventDefault();
        if (sending()) return;
        setSending(true);
        const form = event.currentTarget;
        const data = new FormData(form);
        form.reset();
        try {
          const error = await props.verify(String(data.get("password") ?? ""), String(data.get("appCode") ?? ""));
          if (error) setFault(error.code);
          else props.finish(true);
        } catch {
          setFault("shell.failed");
        } finally {
          setSending(false);
        }
      }}>
        <label>{t("auth.field.password")}<input class="xl-input" name="password" type="password" autocomplete="current-password" /></label>
        <label>{t("auth.field.second_step_code")}<input class="xl-input" name="appCode" inputmode="numeric" autocomplete="one-time-code" /></label>
        <Show when={fault()}>{(code) => <p role="alert">{refusalText(code())}</p>}</Show>
        <button type="submit" class="xl-button" disabled={sending()}>{t("action.yes_go_ahead")}</button>
      </form>
    </Dialog>
  );
}

function Notices(props: { failed: string | null; refusal: Notice | null; told: Told | null; openRequest?: (id: string) => void }) {
  return (
    <>
      {/* One toast for each (spec 213, 2C): a save that went through, a
          failure, and a refusal, which is read out at once. */}
      <Show when={props.told}>
        {(told) => (
          <div class="mb-4">
            <Toast tone={told().waits ? "warning" : "success"}>{t(told().code, told().params)}
              <Show when={props.openRequest && told().request}>
                {(requests) => (
                  <For each={requests().split(" ")}>
                    {(id, index) => (
                      <button class="xl-button" type="button" onClick={() => props.openRequest?.(id)}>
                        {t("approvals.field.step")}{requests().includes(" ") ? ` ${index() + 1}` : ""}
                      </button>
                    )}
                  </For>
                )}
              </Show>
            </Toast>
          </div>
        )}
      </Show>
      <Show when={props.failed}>
        {(message) => (
          <div class="mb-4">
            <Toast tone="danger">{message()}</Toast>
          </div>
        )}
      </Show>
      <Show keyed when={props.refusal}>
        {(refusal) => (
          <div class="mb-4" ref={(box: HTMLDivElement) => {
            requestAnimationFrame(() => box.scrollIntoView({ block: "center" }));
          }}>
            <Toast tone="danger" alert>
              {refusalText(refusal.code, refusal.params)}
            </Toast>
          </div>
        )}
      </Show>
    </>
  );
}


/**
 * What is left when the client itself fails, outside any one screen: a
 * sentence and a way back. Each screen has a boundary of its own
 * (`surface.tsx`), so this is for the shell around them — and without it the
 * person was left looking at a white page.
 */
function ClientFailed(props: { error: unknown }) {
  console.error("the client failed", props.error);
  return (
    <main role="alert" class="mx-auto max-w-md p-8 text-sm">
      <div class="xl-card p-6">
        <p class="text-xl-navy">{t("shell.failed")}</p>
        <button type="button" class="xl-button mt-4" onClick={() => window.location.reload()}>
          {t("shell.reload")}
        </button>
      </div>
    </main>
  );
}

const root = document.getElementById("root");
if (root)
  render(
    () => (
      <Errored fallback={(err) => <ClientFailed error={err()} />}>
        <App />
      </Errored>
    ),
    root,
  );
