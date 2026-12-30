// YerlyBot: the bubble in the corner of every screen (spec 036).
//
// Three tabs: Home (a greeting, the search, the articles about the screen on
// display), Messages (what other people sent this person, such as a test
// given to them, spec 075; and writing to the team, where the server says
// this one may) and Help (every article by topic, the search, one article to
// read).
//
// Nothing here is anybody else's: no script, no stylesheet and no font from
// another address, and no cookie. What it shows it asks this server for, as
// the person, like everything else in this client; the server says whether
// there is a bubble at all (`shell.describe`), and a server that does not
// shows none.
//
// An article arrives as blocks — headings, paragraphs, steps, points — and is
// drawn from them. No markup crosses, so nothing an article says can become
// part of the page.

import { createEffect, createSignal, onCleanup, untrack } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { REFERENCE, wordLabel, type ReferenceLabel } from "./helper_words";
import { language, t } from "./i18n";
import { headers, token } from "./session";
import { Icon } from "./icons";
import { reviewBatch, type Resume, type ReviewStep, type SendStep } from "./assistant-step";
import type { Became } from "./write-key";
import { StepReview, TYPING_PAUSE_MS } from "./renderer";
import { toServer } from "./door";
import { request } from "./request";
import { moment } from "./workspace";
import { Chats, chatting, forgetChats, hasChats } from "./chat";
import { ReportCard, type Report } from "./report";
import { articleAsk, clearArticle } from "./article";
import { showTour } from "./tour";

type Summary = { id: string; title: string; module: string };
type Span = { text: string; strong?: boolean };
type Block =
  | { kind: "heading"; text: string }
  | { kind: "paragraph"; spans: Span[] }
  | { kind: "steps" | "points"; items: Span[][] };
type Article = Summary & { blocks: Block[] };
type Topic = { group: string; articles: Summary[] };
type Tab = "home" | "messages" | "help";
/** A conversation with the team, as the list shows it. */
type Conversation = {
  id: string;
  screen?: string | null;
  state: "open" | "answered";
  updated_at: string;
  last?: string | null;
  last_side?: string | null;
};
type Said = { side: "person" | "team"; text: string; at: string };
/** What YerlyBot answered from the articles: words and the articles it used,
 *  or that the articles do not answer. An answer from the records carries the
 *  steps it took, and a choice card when a name had several matches. */
type Candidate = { name: string; kind: string; id: string };

/** The choose card's kind. A table with no `helper.kind.<table>` word shows
 *  the generic record, never the raw key. */
function kindWord(kind: string): string {
  const code = `helper.kind.${kind}`;
  const word = t(code);
  if (word !== code) return word;
  const generic = t("helper.kind.record");
  return generic === "helper.kind.record" ? "" : generic;
}
/** A screen the server opened for this person (spec 150). The context is the
 *  open token, or the record id a screen about one thing already reads. */
export type OpenedScreen = {
  screen: string;
  context: Record<string, unknown>;
  label: string;
  name?: string;
  /** The dialog form to show, when the open arrived with a draft (spec 150). */
  dialog?: string;
  /** Field id to the value the form shows. Nothing is saved by having it. */
  draft?: Record<string, string>;
  /** Display names for the draft's record fields, so a picker can show a row
   *  it has not loaded. */
  draftNames?: Record<string, string>;
};
/** One step of a written guide (spec 150, part D). The sentence is a
 *  dictionary code. Next and Back are the product's, not the model's. */
export type GuideStep = {
  screen: string;
  label: string;
  dialog?: string;
  highlight: string;
  sentence: string;
  needsDraft?: boolean;
};
/** A guide the server started. The model was told the id and the step count. */
export type WrittenGuide = {
  id: string;
  title: string;
  steps: GuideStep[];
};
type Step = ReviewStep & {
  outcome: "done" | "refused" | "waiting" | "choosing";
  code?: string;
  candidates?: Candidate[];
  /** A report's surface, when the tool that answered was `report.run`. */
  answer?: Report;
  pressed?: boolean;
  /** How a pressed step's write ended, as the door said it. */
  became?: Became;
  /** Present when this step opened a screen. The shell draws it. */
  open?: OpenedScreen;
  /** Two or three screens one open drew. The shell holds them side by side. */
  panels?: OpenedScreen[];
  /** A written guide. Step one is `open`. */
  guide?: WrittenGuide;
};
type Answer = {
  covered: boolean;
  text?: string | null;
  used: { id: string; title: string }[];
  steps?: Step[];
  resume?: Resume;
  /** What the model was sent for this ask (spec 148, part F). */
  sentRecord?: SentRecord | null;
  /** Each reference in the model's words, resolved for the person. */
  labels?: Record<string, ReferenceLabel> | null;
  /** Why the run stopped, when it did (`agent.too_many_steps`). */
  stopped?: string | null;
};
/** A tool call the model made, and the line it was told for it. */
type SentCall = { tool: string; input: unknown; told: unknown };
/** Exactly what one ask sent the model: the person's words after part C, the
 *  tools by name, and every call with what it was told (spec 148, part F). */
type SentRecord = { words: string[]; tools: string[]; calls: SentCall[] };
/** A reference's words: a result set's title and count, a record's display
 *  name, the value a pattern stood for, or an answer's count. */
function referenceText(label: ReferenceLabel): string {
  switch (label.kind) {
    case "resultSet":
      return t("helper.reference.result", {
        title: label.title,
        count: String(label.count),
      });
    case "record":
      return label.name;
    case "value":
      return label.value;
    case "answer":
      return t("helper.reference.records", { count: String(label.count) });
  }
}

/** The model's words, with each raw reference drawn as a small label in its
 *  place. A word that is not a known reference stays exactly as it came. */
function Words(props: {
  text: string;
  labels?: Record<string, ReferenceLabel> | null;
}): JSX.Element {
  return (
    <For each={props.text.split(REFERENCE)}>
      {(part) => {
        const label = wordLabel(part, () => props.labels);
        return (
          <Show when={label()} fallback={part}>
            {(found) => (
              <span class="rounded bg-xl-field px-1 text-xs text-xl-muted">{referenceText(found())}</span>
            )}
          </Show>
        );
      }}
    </For>
  );
}
/** A ready question an empty bubble offers, by screen and demo kind. */
type Draft = { id: string; text: string; rights?: string };
/** Which lending a question uses, as the server named it for this bubble. */
type AskRoute = { reading?: string; quote?: string; words: string[] };

type Thread = Conversation & { messages: Said[] };
/** A notice somebody's act raised for this person alone (spec 075): the same
 *  row the bell shows, with who sent it. */
type Sent = {
  id: string;
  code: string;
  params?: Record<string, string> | null;
  sender: { id: string; name?: string | null };
  createdAt: string;
  readAt?: string | null;
};

// Whether the bubble is open, and on which tab: the module's, so the bell can
// open it on the messages when the team has answered (`showMessages`).
const [open, setOpen] = createSignal(false);
const [tab, setTab] = createSignal<Tab>("home");
const [thread, setThread] = createSignal<Thread | null>(null);
const [composing, setComposing] = createSignal(false);

export function forgetHelper(): void {
  setOpen(false);
  setTab("home");
  setThread(null);
  setComposing(false);
  forgetChats();
  clearArticle();
}

/** Open the bubble on the list of conversations, read again: what the bell
 *  does with the team's answer. */
export function showMessages(): void {
  setThread(null);
  setComposing(false);
  setTab("messages");
  setOpen(true);
}

/** Send an action as the person, and say what came back, refused or not. */
async function send(
  action: string,
  context: Record<string, unknown>,
): Promise<{ ok: boolean; body: Record<string, unknown> }> {
  try {
    const response = await request(toServer("/api/v1/action"), {
      method: "POST",
      headers: headers(),
      body: JSON.stringify({ surfaceId: "", action, context }),
    });
    return { ok: response.ok, body: (await response.json()) as Record<string, unknown> };
  } catch {
    return { ok: false, body: { code: "shell.failed" } };
  }
}

/** Ask this server, as the person, in their language. Nothing on failure:
 *  the bubble shows what it has, and a refusal is not a crash. */
async function ask<T>(action: string, context: Record<string, unknown>, lang?: string): Promise<T | null> {
  try {
    const response = await request(toServer("/api/v1/action"), {
      method: "POST",
      headers: headers(lang),
      body: JSON.stringify({ surfaceId: "", action, context: { ...context, lang: lang ?? language() } }),
    });
    return response.ok ? ((await response.json()) as T) : null;
  } catch {
    return null;
  }
}

export function Helper(props: {
  send: SendStep;
  /** The screen on display (`partners.list`), for the articles about it. */
  screen: () => string | null;
  /** Whether a person may write to the team on this server. */
  team: boolean;
  tell: (code: string) => void;
  /** Open a notice as the bell does: read, and taken where it points. */
  openNotice: (id: string) => void;
  /** The lent rights an ask in words runs under, when this build offers one
   *  (spec 148). Without it the bubble answers from the help articles only. */
  askRights?: () => string | null;
  /** A screen the server opened. The shell shows it and the chip. */
  onOpened?: (open: OpenedScreen) => void;
  /** Two or three screens one open drew. */
  onPanels?: (panels: OpenedScreen[]) => void;
  /** A written guide. The shell walks it. Next does not ask the model. */
  onGuide?: (guide: WrittenGuide, open: OpenedScreen) => void;
  /** How many panels are on the screen. Sent with the ask, so a fourth is
   *  refused while three are open. A guide sends none: it closed the panels. */
  panelCount?: () => number;
}): JSX.Element {
  const [forScreen, setForScreen] = createSignal<Summary[]>([]);
  // Whether the workspace has a model YerlyBot can answer with.
  const [canAsk, setCanAsk] = createSignal(false);
  // The level the person runs at, and whether the company's model answers
  // (spec 148, part B). The switch shows this; it sends no level back.
  const [level, setLevel] = createSignal("blind");
  const [company, setCompany] = createSignal(false);
  const [drafts, setDrafts] = createSignal<Draft[]>([]);
  // The lendings the server named for a quote and for everything else.
  const [route, setRoute] = createSignal<AskRoute>({ words: [] });
  const [question, setQuestion] = createSignal("");
  const [answer, setAnswer] = createSignal<Answer | null>(null);
  const [failed, setFailed] = createSignal<string | null>(null);
  const [asking, setAsking] = createSignal(false);
  // The records this person chose on a card (spec 148, part C), sent with the
  // next ask so the model gets a reference, never a name.
  const [chosen, setChosen] = createSignal<string[]>([]);
  // Closing the bubble or changing tabs must not re-arm a write.
  let batch: ReturnType<typeof reviewBatch> | undefined;
  let generation = 0;
  function leave() {
    generation++;
    batch?.stop();
  }
  createEffect(() => open() && tab() === "home", (here) => {
    if (!here) leave();
  });
  window.addEventListener("pagehide", leave);
  onCleanup(() => {
    window.removeEventListener("pagehide", leave);
    leave();
  });
  const [topics, setTopics] = createSignal<Topic[]>([]);
  const [query, setQuery] = createSignal("");
  const [found, setFound] = createSignal<Summary[] | null>(null);
  const [reading, setReading] = createSignal<Article | null>(null);
  let pause: ReturnType<typeof setTimeout> | undefined;
  // The newest search asked, so an answer overtaken by a later one is dropped.
  let asked = 0;
  let articleTurn = 0;
  let field: HTMLInputElement | undefined;
  // The bubble is a dialog: it takes the focus when it opens and gives it back
  // to its button when it closes (the accessibility audit).
  let panel: HTMLDivElement | undefined;
  let bubble: HTMLButtonElement | undefined;
  let wasOpen = false;
  const focusable = () =>
    Array.from(
      panel?.querySelectorAll<HTMLElement>(
        "a[href], button:not([disabled]), input:not([disabled]):not([type=hidden]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex='-1'])",
      ) ?? [],
    ).filter((element) => element.offsetParent !== null);
  createEffect(
    () => open(),
    (isOpen) => {
      if (isOpen) {
        wasOpen = true;
        queueMicrotask(() => {
          const first = focusable()[0];
          if (first) first.focus();
          else panel?.focus();
        });
      } else if (wasOpen) {
        wasOpen = false;
        bubble?.focus();
      }
      if (!isOpen) articleTurn++;
    },
  );
  onCleanup(() => {
    clearTimeout(pause);
    asked++;
    articleTurn++;
  });

  // Writing to the team.
  const [threads, setThreads] = createSignal<Conversation[] | null>(null);
  // A reply and a new message can both be waiting for the team.
  const [outgoing, setOutgoing] = createSignal<Record<string, { text: string; error?: string }>>({});
  const destination = () => thread()?.id ?? "";
  const draft = () => outgoing()[destination()]?.text ?? "";
  const refused = () => outgoing()[destination()]?.error ?? null;
  const setDraftFor = (id: string, text: string) => setOutgoing((all) => ({ ...all, [id]: { text } }));
  const setDraft = (text: string) => setDraftFor(destination(), text);
  const [sending, setSending] = createSignal(false);

  // What other people sent this person.
  const [sent, setSent] = createSignal<Sent[] | null>(null);

  let requested = 0;
  let sentTurn = 0;
  let threadsTurn = 0;
  let threadTurn = 0;
  const leaveMessages = () => {
    threadTurn++;
  };
  onCleanup(leaveMessages);
  async function listSent(lang?: string): Promise<void> {
    const turn = ++requested;
    const answer = await ask<{ rows: Sent[] }>("notify.messages", { limit: 20 }, lang);
    if (!answer || turn < sentTurn) return;
    sentTurn = turn;
    setSent(answer.rows);
  }

  async function listThreads(lang?: string): Promise<void> {
    const turn = ++requested;
    const answer = await ask<{ rows: Conversation[] }>("support.threads", {}, lang);
    if (!answer || turn < threadsTurn) return;
    threadsTurn = turn;
    setThreads(answer.rows);
  }

  let displayed = 0;
  async function openThread(id: string, first = false, lang?: string): Promise<void> {
    const session = token();
    const refresh = untrack(thread)?.id === id;
    const turn = refresh ? threadTurn : ++threadTurn;
    const update = ++requested;
    const read = await ask<Thread>("support.thread", { id }, lang);
    if (!read || session !== token()) return;
    if (refresh && (thread()?.id !== id || update < displayed)) return;
    if (first ? !composing() || draft() !== "" : turn !== threadTurn) return;
    displayed = update;
    setComposing(false);
    setThread(read);
  }

  /** A new conversation, or more in the one open, with the screen on display. */
  async function post(): Promise<void> {
    const id = destination();
    const message = outgoing()[id];
    if (sending() || !message?.text.trim()) return;
    const session = token();
    setSending(true);
    const turn = threadTurn;
    const going = thread();
    const { ok, body } = await send("support.write", {
      text: message.text,
      screen: props.screen() ?? undefined,
      thread: going?.id,
    });
    setSending(false);
    if (session !== token()) return;
    if (!ok) {
      const error = typeof body.code === "string" ? body.code : "shell.failed";
      setOutgoing((all) => ({ ...all, [id]: { ...all[id]!, error } }));
      if (turn !== threadTurn || (!thread() && !composing())) props.tell(error);
      return;
    }
    const unchanged = outgoing()[id] === message;
    if (unchanged) setDraftFor(id, "");
    void listThreads();
    if (going && thread()?.id === id && open() && tab() === "messages") {
      await openThread(id);
    } else if (!going && unchanged && composing()) {
      await openThread(String(body.id), true);
    }
  }

  function startWriting(): void {
    threadTurn++;
    setThread(null);
    setComposing(true);
    setTab("messages");
  }

  // The list, asked again whenever the messages are opened.
  createEffect(
    () => [open(), tab(), props.team, language()] as const,
    ([isOpen, shown, team, lang]) => {
      if (!isOpen || shown !== "messages") {
        leaveMessages();
        return;
      }
      void listSent(lang);
      if (team) {
        void listThreads(lang);
        const id = untrack(thread)?.id;
        if (id) void openThread(id, false, lang);
      }
    },
  );

  // What there is to read, asked again when the bubble opens, when the person
  // moves to another screen while it is open, and in another language.
  createEffect(
    () => [open(), props.screen(), language()] as const,
    ([isOpen, screen, lang]) => {
      if (!isOpen) return;
      let gone = false;
      void ask<{
        forScreen: Summary[];
        topics: Topic[];
        ask?: boolean;
        level?: string;
        company?: boolean;
        drafts?: Draft[];
        readingRights?: string;
        quoteRights?: string | null;
        quoteWords?: string[];
      }>("help.home", { screen }, lang).then((home) => {
        if (gone || !home) return;
        setForScreen(home.forScreen ?? []);
        setTopics(home.topics ?? []);
        setCanAsk(home.ask === true);
        setLevel(typeof home.level === "string" ? home.level : "blind");
        setCompany(home.company === true);
        setDrafts(Array.isArray(home.drafts) ? home.drafts : []);
        setRoute({
          reading: typeof home.readingRights === "string" ? home.readingRights : undefined,
          quote: typeof home.quoteRights === "string" ? home.quoteRights : undefined,
          words: Array.isArray(home.quoteWords)
            ? home.quoteWords.filter((word): word is string => typeof word === "string")
            : [],
        });
      });
      return () => { gone = true; };
    },
  );

  function search(text: string): void {
    articleTurn++;
    const mine = ++asked;
    setQuery(text);
    clearTimeout(pause);
    if (text.trim().length < 2) {
      setFound(null);
      return;
    }
    pause = setTimeout(() => {
      void ask<{ rows: Summary[] }>("help.search", { query: text }).then((answer) => {
        if (mine === asked) setFound(answer?.rows ?? []);
      });
    }, TYPING_PAUSE_MS);
  }

  function fromAsk(body: Record<string, unknown>): Answer {
    return {
      covered: true,
      resume: body.resume as Resume | undefined,
      text: typeof body.words === "string" ? body.words : null,
      used: [],
      steps: Array.isArray(body.steps) ? (body.steps as Step[]) : [],
      sentRecord: (body.sentRecord as SentRecord | null | undefined) ?? null,
      labels: (body.labels as Record<string, ReferenceLabel> | null | undefined) ?? null,
      stopped: typeof body.stopped === "string" ? body.stopped : null,
    };
  }

  /** The screen this answer opened, if it opened one. One ask opens one. */
  function openedScreen(said: Answer): OpenedScreen | null {
    for (const step of said.steps ?? []) {
      const open = step.open;
      if (open && typeof open.screen === "string" && open.screen.startsWith("screen:")) return open;
    }
    return null;
  }

  function show(said: Answer): void {
    const session = token();
    batch = reviewBatch(said, props.send,
      () => open() && answer() === said && token() === session,
      (body) => show(fromAsk(body)));
    setAnswer(said);
    const steps = said.steps ?? [];
    // A later refusal must not hide the panels or the guide the first open drew.
    const guided = steps.find((step) => step.guide && step.open);
    if (guided?.guide && guided.open) {
      props.onGuide?.(guided.guide, guided.open);
      return;
    }
    const panels = steps.flatMap((step) => step.panels ?? []);
    if (panels.length > 1) {
      props.onPanels?.(panels.slice(0, 3));
      return;
    }
    const screen = openedScreen(said);
    if (screen) props.onOpened?.(screen);
  }

  /** The lending this question runs under. Read on the ask itself: the list
   *  can arrive after the drafts, and a tap must not fall through to the
   *  articles because of that. A fixed `askRights` wins. A quote uses the
   *  set the server named for one, when it is lent; everything else uses
   *  reading. A typed question uses a lending only while the company's model
   *  is the one answering. */
  async function rightsFor(words: string, rights?: string): Promise<string | null> {
    const fixed = props.askRights?.() ?? null;
    if (fixed) return fixed;
    // A typed question stays with the articles while a workspace model of
    // its own is answering. The company's model, and a draft that names its
    // set, ask under a lending.
    if (rights === undefined && !company()) return null;
    const lent = await ask<{ rights?: string }[] | { rows?: { rights?: string }[] }>(
      "agents.lent",
      {},
    );
    const rows = Array.isArray(lent) ? lent : (lent?.rows ?? []);
    const held = new Set(rows.flatMap((row) => (typeof row.rights === "string" ? [row.rights] : [])));
    const known = route();
    const lower = words.toLowerCase();
    const quoted =
      (rights !== undefined && known.quote !== undefined && rights === known.quote) ||
      known.words.some((word) => word !== "" && lower.includes(word.toLowerCase()));
    if (quoted && known.quote && held.has(known.quote)) return known.quote;
    if (known.reading && held.has(known.reading)) return known.reading;
    if (known.quote && held.has(known.quote)) return known.quote;
    return null;
  }

  /** A question in words: the records' assistant when this build has one,
   *  otherwise the help articles. */
  async function askYerlyBot(typed?: string, rightsHint?: string): Promise<void> {
    const words = (typed ?? question()).trim();
    if (!words || asking()) return;
    leave();
    const mine = generation;
    setAsking(true);
    setAnswer(null);
    setFailed(null);
    setChosen([]);
    const rights = await rightsFor(words, rightsHint);
    if (mine !== generation) {
      setAsking(false);
      return;
    }
    const { ok, body } = rights
      ? await send("agents.ask", {
          words,
          rights,
          lang: language(),
          panels: props.panelCount?.() ?? 0,
        })
      : await send("help.ask", { query: words, lang: language() });
    setAsking(false);
    if (mine !== generation) return;
    if (!ok) {
      // The provider is down, a limit is spent, or the answer made no sense:
      // a plain message, and the two ways forward (spec 148).
      const code = typeof body.code === "string" ? body.code : "agents.company_unavailable";
      setFailed(code);
      return;
    }
    if (rights) {
      show(fromAsk(body));
      return;
    }
    show(body as unknown as Answer);
  }

  /** A record chosen on the card: the same words run again, and the model is
   *  given that record's reference in place of the name. */
  async function choose(candidate: Candidate): Promise<void> {
    if (asking()) return;
    const mine = generation;
    const words = question().trim();
    const rights = await rightsFor(words);
    if (!rights || asking() || mine !== generation || words !== question().trim()) return;
    const picked = [...chosen(), candidate.id];
    setChosen(picked);
    setAsking(true);
    setFailed(null);
    const { ok, body } = await send("agents.ask", {
      words,
      rights,
      choices: picked,
      lang: language(),
      panels: props.panelCount?.() ?? 0,
    });
    setAsking(false);
    if (mine !== generation) return;
    if (!ok) {
      const code = typeof body.code === "string" ? body.code : "agents.company_unavailable";
      setFailed(code);
      return;
    }
    show(fromAsk(body));
  }

  async function read(id: string, lang?: string): Promise<void> {
    const turn = ++articleTurn;
    const article = await ask<Article>("help.article", { id }, lang);
    if (article && turn === articleTurn && open()) {
      setReading(article);
      setTab("help");
    }
  }

  // A field's mark asked to open this article in the bubble (spec 153).
  createEffect(
    () => ({ ...articleAsk(), lang: language() }),
    ({ id, lang }) => {
      if (!id) return;
      setOpen(true);
      clearArticle();
      void read(id, lang);
    },
  );

  function toggle(): void {
    setOpen(!open());
  }

  /** The level the server gave: Gizli mod is blind. The switch only shows it;
   *  it never asks the server for another level (spec 148, part B). */
  const blindMode = (): boolean => level() === "blind";

  // Escape closes it, as it closes the palette.
  function keys(event: KeyboardEvent): void {
    if (event.key === "Escape" && open()) {
      event.preventDefault();
      setOpen(false);
    }
  }
  window.addEventListener("keydown", keys);
  onCleanup(() => window.removeEventListener("keydown", keys));

  const list = (articles: Summary[]): JSX.Element => (
    <ul class="flex flex-col">
      <For each={articles}>
        {(article) => (
          <li>
            <button
              type="button"
              class="flex w-full cursor-pointer items-center gap-3 rounded-lg px-3 py-2.5 text-start text-sm text-xl-navy hover:bg-xl-field"
              onClick={() => void read(article.id)}
            >
              <Icon name="file-text" class="size-4 shrink-0 text-xl-muted" />
              <span class="min-w-0 flex-1">{article.title}</span>
              <Icon name="chevron-right" class="rtl:-scale-x-100 size-4 shrink-0 text-xl-faint" />
            </button>
          </li>
        )}
      </For>
    </ul>
  );

  const searchBox = (): JSX.Element => (
    <label class="flex items-center gap-2 rounded-xl border border-xl-stroke bg-xl-field px-3">
      <Icon name="search" class="size-4 shrink-0 text-xl-faint" />
      <input
        ref={(element) => (field = element)}
        type="search"
        class="w-full bg-transparent py-2.5 text-sm text-xl-navy outline-none placeholder:text-xl-faint"
        placeholder={t("helper.search")}
        aria-label={t("helper.search")}
        value={query()}
        onInput={(event) => {
          setReading(null);
          if (tab() !== "help") {
            setTab("help");
            queueMicrotask(() => field?.focus());
          }
          search(event.currentTarget.value);
        }}
      />
    </label>
  );

  const home = (): JSX.Element => (
    <div class="flex flex-col gap-4 p-4">
      <p class="text-lg font-bold text-xl-navy">{t("helper.greeting")}</p>
      {searchBox()}
      <Show when={canAsk()}>
        <form
          class="xl-card flex flex-col gap-2 p-3"
          data-company={company() ? "true" : "false"}
          onSubmit={(event) => {
            event.preventDefault();
            void askYerlyBot();
          }}
        >
          <div class="flex flex-wrap items-center justify-between gap-2">
            <div class="flex flex-wrap items-center gap-2">
              <span id="yerlybot-mode" class="text-xs font-semibold text-xl-navy">
                {t("helper.mode.blind")}
              </span>
              <button
                type="button"
                role="switch"
                disabled
                aria-checked={blindMode() ? "true" : "false"}
                aria-labelledby="yerlybot-mode"
                class={`relative inline-flex h-5 w-9 shrink-0 cursor-not-allowed items-center rounded-full transition-colors ${
                  blindMode() ? "bg-xl-blue" : "bg-xl-faint"
                }`}
              >
                <span
                  class={`inline-block size-4 rounded-full bg-xl-card shadow transition-transform ${
                    blindMode() ? "translate-x-4" : "translate-x-1"
                  }`}
                />
              </button>
              <button
                type="button"
                class="cursor-pointer text-xs font-semibold text-xl-blue underline"
                onClick={() => void read("agents.blind")}
              >
                {t("helper.mode.what")}
              </button>
            </div>
            <button
              type="button"
              disabled
              aria-label={`${t("helper.mode.full")} ${t("helper.mode.soon")}`}
              class="flex cursor-not-allowed items-center gap-1 text-xs text-xl-faint"
            >
              <span>{t("helper.mode.full")}</span>
              <span class="rounded-full border border-xl-stroke px-1.5 py-0.5">
                {t("helper.mode.soon")}
              </span>
            </button>
          </div>
          <label class="text-xs font-semibold tracking-wide text-xl-faint uppercase" for="yerlybot-question">
            {t("helper.ask")}
          </label>
          <div class="flex gap-2">
            <input
              id="yerlybot-question"
              class="min-w-0 flex-1 rounded-lg border border-xl-stroke bg-xl-field px-3 py-2 text-sm text-xl-navy outline-none focus:border-xl-blue"
              placeholder={t("helper.ask_hint")}
              maxlength={500}
              value={question()}
              onInput={(event) => setQuestion(event.currentTarget.value)}
            />
            <button type="submit" class="xl-button" disabled={asking() || question().trim() === ""}>
              {t("agents.action.ask")}
            </button>
          </div>
          <Show
            when={
              canAsk() &&
              question().trim() === "" &&
              !answer() &&
              !asking() &&
              drafts().length > 0
            }
          >
            <div class="flex flex-col gap-1.5" role="group" aria-label={t("helper.drafts")}>
              <p class="text-xs font-semibold text-xl-muted">{t("helper.drafts")}</p>
              <ul class="flex flex-wrap gap-1.5">
                <For each={drafts()}>
                  {(draft) => (
                    <li>
                      <button
                        type="button"
                        class="cursor-pointer rounded-full border border-xl-stroke bg-xl-field px-2.5 py-1 text-start text-xs text-xl-navy hover:border-xl-blue"
                        onClick={() => {
                          setQuestion(draft.text);
                          void askYerlyBot(draft.text, draft.rights);
                        }}
                      >
                        {draft.text}
                      </button>
                    </li>
                  )}
                </For>
              </ul>
            </div>
          </Show>
          <Show when={asking()}>
            <p class="text-xs text-xl-muted" aria-busy="true">{t("helper.asking")}</p>
          </Show>
          <Show when={failed()}>
            {(code) => (
              <div class="flex flex-col gap-2" role="status">
                <p class="text-sm text-xl-navy">{t(code())}</p>
                <div class="flex flex-wrap gap-2">
                  <button
                    type="button"
                    class="xl-button"
                    onClick={() => {
                      setReading(null);
                      setTab("help");
                    }}
                  >
                    {t("helper.tab.help")}
                  </button>
                  <Show when={props.team}>
                    <button type="button" class="xl-button" onClick={startWriting}>
                      {t("helper.write_to_team")}
                    </button>
                  </Show>
                </div>
              </div>
            )}
          </Show>
          <Show when={answer()}>
            {(said) => (
              <div class="flex flex-col gap-2" role="status">
                <Show
                  when={said().covered}
                  fallback={
                    <>
                      <p class="text-sm text-xl-navy">{t("helper.not_covered")}</p>
                      <Show when={props.team}>
                        <button type="button" class="xl-button w-fit" onClick={startWriting}>
                          {t("helper.write_to_team")}
                        </button>
                      </Show>
                    </>
                  }
                >
                  <Show when={said().stopped}>
                    {(code) => <p class="text-sm text-xl-navy">{t(code())}</p>}
                  </Show>
                  <Show when={said().text}>
                    <p class="text-sm leading-relaxed whitespace-pre-wrap text-xl-navy">
                      <Words text={said().text ?? ""} labels={said().labels} />
                    </p>
                  </Show>
                  <Show when={said().steps?.some((step) => step.outcome === "choosing")}>
                    <div
                      class="flex flex-col gap-2 rounded-xl border border-xl-stroke bg-xl-field p-3"
                      role="group"
                      aria-label={t("helper.choose")}
                    >
                      <p class="text-sm font-semibold text-xl-navy">{t("helper.choose")}</p>
                      <p class="text-xs text-xl-muted">{t("helper.choose_hint")}</p>
                      <ul class="flex flex-col gap-1">
                        <For
                          each={
                            said().steps
                              ?.flatMap((step) => step.candidates ?? [])
                              .filter((candidate) => candidate.name && candidate.id) ?? []
                          }
                        >
                          {(candidate) => (
                            <li>
                              <button
                                type="button"
                                class="flex w-full cursor-pointer items-center justify-between gap-2 rounded-lg bg-xl-card px-3 py-2 text-start text-sm text-xl-navy hover:border-xl-blue"
                                onClick={() => void choose(candidate)}
                              >
                                <span class="min-w-0 flex-1">{candidate.name}</span>
                                <span class="shrink-0 text-xs text-xl-muted">
                                  {kindWord(candidate.kind)}
                                </span>
                              </button>
                            </li>
                          )}
                        </For>
                      </ul>
                    </div>
                  </Show>
                  <Show
                    when={said().steps?.filter(
                      (step) => step.outcome === "done" && step.answer?.surface === "report",
                    )}
                  >
                    {(steps) => (
                      <For each={steps()}>
                        {(step) => <ReportCard report={step.answer as Report} />}
                      </For>
                    )}
                  </Show>
                  <For each={said().steps?.filter((step) => step.outcome === "waiting" || step.pressed)}>
                    {(step) => (
                      <Show when={!step.pressed} fallback={<p>{t(step.code ?? (step.became === "approved" ? "agents.approval_done" : "agents.outcome.taken"))} — {t(`audit.action.${step.action}`)}</p>}>
                      <StepReview
                        step={step}
                        card={batch!.card(step)}
                        focusOnMount={step === said().steps?.find((candidate) => candidate.outcome === "waiting")}
                      />
                      </Show>
                    )}
                  </For>
                  <Show when={said().sentRecord}>
                    {(record) => (
                      <details class="rounded-xl border border-xl-stroke bg-xl-field p-2 text-xs text-xl-navy">
                        <summary class="cursor-pointer font-semibold text-xl-blue">
                          {t("helper.sent")}
                        </summary>
                        <div class="mt-2 flex flex-col gap-2">
                          <div>
                            <p class="font-semibold text-xl-muted">{t("helper.sent.words")}</p>
                            <For each={record().words}>
                              {(words) => (
                                <p class="whitespace-pre-wrap">{words}</p>
                              )}
                            </For>
                          </div>
                          <div>
                            <p class="font-semibold text-xl-muted">{t("helper.sent.tools")}</p>
                            <p>{record().tools.join(", ")}</p>
                          </div>
                          <Show when={record().calls.length > 0}>
                            <div>
                              <p class="font-semibold text-xl-muted">{t("helper.sent.calls")}</p>
                              <For each={record().calls}>
                                {(call) => (
                                  <div class="mt-1 rounded-lg bg-xl-card p-2">
                                    <p class="font-semibold">{call.tool}</p>
                                    <p class="mt-1 text-xl-muted">{t("helper.sent.input")}</p>
                                    <pre class="overflow-x-auto whitespace-pre-wrap">
                                      {JSON.stringify(call.input, null, 2)}
                                    </pre>
                                    <p class="mt-1 text-xl-muted">{t("helper.sent.told")}</p>
                                    <pre class="overflow-x-auto whitespace-pre-wrap">
                                      {JSON.stringify(call.told, null, 2)}
                                    </pre>
                                  </div>
                                )}
                              </For>
                            </div>
                          </Show>
                        </div>
                      </details>
                    )}
                  </Show>
                  <Show when={said().used.length > 0}>
                    <p class="text-xs font-semibold text-xl-faint">
                      {t(said().text ? "helper.used" : "helper.see_articles")}
                    </p>
                    {list(said().used.map((used) => ({ ...used, module: "" })))}
                  </Show>
                </Show>
              </div>
            )}
          </Show>
        </form>
      </Show>
      <Show when={forScreen().length > 0}>
        <section class="xl-card p-1">
          <h3 class="px-3 pt-2.5 pb-1 text-xs font-semibold tracking-wide text-xl-faint uppercase">
            {t("helper.for_this_screen")}
          </h3>
          {list(forScreen())}
        </section>
      </Show>
      <Show when={props.team}>
        <button
          type="button"
          class="flex cursor-pointer items-center gap-3 rounded-xl bg-xl-blue px-4 py-3 text-start text-sm font-semibold text-xl-on-blue hover:brightness-110"
          onClick={startWriting}
        >
          <Icon name="message-circle" class="size-4" />
          <span class="flex-1">{t("helper.write_to_team")}</span>
          <Icon name="chevron-right" class="rtl:-scale-x-100 size-4" />
        </button>
      </Show>
      <button
        type="button"
        class="flex cursor-pointer items-center gap-3 rounded-xl border border-xl-stroke px-4 py-3 text-start text-sm font-semibold text-xl-navy hover:bg-xl-field"
        onClick={() => setTab("help")}
      >
        <Icon name="book-open" class="size-4 text-xl-blue" />
        <span class="flex-1">{t("helper.all_articles")}</span>
        <Icon name="chevron-right" class="rtl:-scale-x-100 size-4 text-xl-faint" />
      </button>
    </div>
  );

  const article = (shown: () => Article): JSX.Element => (
    <article class="flex flex-col gap-3 p-4 text-sm leading-relaxed text-xl-navy">
      <button
        type="button"
        class="flex w-fit cursor-pointer items-center gap-1 text-xs font-semibold text-xl-blue"
        onClick={() => setReading(null)}
      >
        <Icon name="chevron-right" class="rtl:-scale-x-100 size-3.5 rotate-180" />
        {t("helper.back")}
      </button>
      <h2 class="text-base font-bold">{shown().title}</h2>
      <For each={shown().blocks}>
        {(block) => {
          if (block.kind === "heading") return <h3 class="mt-2 font-semibold">{block.text}</h3>;
          if (block.kind === "paragraph") return <p>{spans(block.spans)}</p>;
          const items = (
            <For each={block.items}>{(item) => <li class="ps-1">{spans(item)}</li>}</For>
          );
          return block.kind === "steps" ? (
            <ol class="flex list-decimal flex-col gap-1.5 ps-5">{items}</ol>
          ) : (
            <ul class="flex list-disc flex-col gap-1.5 ps-5">{items}</ul>
          );
        }}
      </For>
    </article>
  );

  const help = (): JSX.Element => (
    <Show when={reading()} fallback={
      <div class="flex flex-col gap-4 p-4">
        {searchBox()}
        <button
          type="button"
          class="flex cursor-pointer items-center gap-3 rounded-xl border border-xl-stroke px-4 py-3 text-start text-sm font-semibold text-xl-navy hover:bg-xl-field"
          onClick={() => {
            setOpen(false);
            showTour();
          }}
        >
          <Icon name="book-open" class="size-4 text-xl-blue" />
          <span class="flex-1">{t("shell.tour.again")}</span>
        </button>
        <Show
          when={found()}
          fallback={
            <For each={topics()}>
              {(topic) => (
                <section>
                  <h3 class="px-3 pb-1 text-xs font-semibold tracking-wide text-xl-faint uppercase">
                    {t(`shell.group.${topic.group}`)}
                  </h3>
                  {list(topic.articles)}
                </section>
              )}
            </For>
          }
        >
          {(rows) => (
            <Show
              when={rows().length > 0}
              fallback={<p class="px-3 py-6 text-center text-sm text-xl-muted">{t("helper.nothing_found")}</p>}
            >
              {list(rows())}
            </Show>
          )}
        </Show>
      </div>
    }>
      {(shown) => article(shown)}
    </Show>
  );

  const writing = (): JSX.Element => (
    <form
      class="flex flex-col gap-2"
      onSubmit={(event) => {
        event.preventDefault();
        void post();
      }}
    >
      <textarea
        class="min-h-24 w-full resize-y rounded-xl border border-xl-stroke bg-xl-field p-3 text-sm text-xl-navy outline-none focus:border-xl-blue"
        aria-label={t(thread() ? "helper.reply" : "helper.message")}
        placeholder={t(thread() ? "helper.reply" : "helper.write_hint")}
        maxlength={4000}
        value={draft()}
        onInput={(event) => setDraft(event.currentTarget.value)}
      />
      <Show when={refused()}>
        {(code) => <p class="text-xs text-xl-danger" role="alert">{t(code())}</p>}
      </Show>
      <button
        type="submit"
        class="xl-button self-end"
        disabled={sending() || draft().trim() === ""}
      >
        {t("helper.send")}
      </button>
    </form>
  );

  const stateWord = (state: string): string =>
    t(state === "answered" ? "helper.answered" : "helper.waiting");

  const messages = (): JSX.Element => (
    <div class="flex flex-col gap-3 p-4">
      <Show
        when={thread()}
        fallback={
          <Show
            when={!composing()}
            fallback={
              <>
                <button
                  type="button"
                  class="flex w-fit cursor-pointer items-center gap-1 text-xs font-semibold text-xl-blue"
                  onClick={() => { threadTurn++; setComposing(false); }}
                >
                  <Icon name="chevron-right" class="rtl:-scale-x-100 size-3.5 rotate-180" />
                  {t("helper.back")}
                </button>
                <p class="text-sm font-semibold text-xl-navy">{t("helper.write_to_team")}</p>
                {writing()}
              </>
            }
          >
            <Chats shown={() => open() && tab() === "messages"} tell={props.tell} />
            <Show when={!chatting()}>
            <Show when={(sent() ?? []).length > 0}>
              <p class="text-xs font-semibold text-xl-muted">{t("helper.from_people")}</p>
              <ul class="flex flex-col gap-1">
                <For each={sent() ?? []}>
                  {(notice) => (
                    <li>
                      <button
                        type="button"
                        class="flex w-full cursor-pointer items-start gap-2 rounded-lg px-3 py-2.5 text-start hover:bg-xl-field"
                        onClick={() => {
                          setOpen(false);
                          props.openNotice(notice.id);
                        }}
                      >
                        <span
                          class={`mt-1.5 size-2 shrink-0 rounded-full ${notice.readAt ? "bg-transparent" : "bg-xl-blue"}`}
                          aria-hidden="true"
                        />
                        <span class="flex min-w-0 flex-1 flex-col gap-0.5">
                          <span class="flex items-baseline justify-between gap-2">
                            <span class={`truncate text-xs text-xl-navy ${notice.readAt ? "" : "font-bold"}`}>
                              {notice.sender.name ?? ""}
                            </span>
                            <span class="shrink-0 text-xl-11 text-xl-faint">{moment(notice.createdAt)}</span>
                          </span>
                          <span class="line-clamp-2 text-sm text-xl-navy">
                            {t(notice.code, notice.params ?? undefined)}
                          </span>
                        </span>
                      </button>
                    </li>
                  )}
                </For>
              </ul>
            </Show>
            <Show when={props.team}>
              <button type="button" class="xl-button w-fit" onClick={startWriting}>
                <Icon name="plus" class="size-4" />
                {t("helper.new_message")}
              </button>
              <Show when={(threads() ?? []).length > 0}>
                <ul class="flex flex-col gap-1">
                  <For each={threads() ?? []} keyed={(thread) => thread.id}>
                    {(conversation) => (
                      <li>
                        <button
                          type="button"
                          class="flex w-full cursor-pointer flex-col gap-0.5 rounded-lg px-3 py-2.5 text-start hover:bg-xl-field"
                          onClick={() => void openThread(conversation().id)}
                        >
                          <span class="line-clamp-2 text-sm text-xl-navy">{conversation().last ?? ""}</span>
                          <span
                            class={`text-xs font-semibold ${
                              conversation().state === "answered" ? "text-xl-success" : "text-xl-muted"
                            }`}
                          >
                            {stateWord(conversation().state)}
                          </span>
                        </button>
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
            </Show>
            <Show
              when={
                sent() !== null && (sent() ?? []).length === 0 && (threads() ?? []).length === 0 && !hasChats()
              }
            >
              <p class="py-6 text-center text-sm text-xl-muted">{t("helper.no_messages")}</p>
            </Show>
            </Show>
          </Show>
        }
      >
        {(shown) => (
          <>
            <button
              type="button"
              class="flex w-fit cursor-pointer items-center gap-1 text-xs font-semibold text-xl-blue"
              onClick={() => {
                threadTurn++;
                setThread(null);
                void listThreads();
              }}
            >
              <Icon name="chevron-right" class="rtl:-scale-x-100 size-3.5 rotate-180" />
              {t("helper.back")}
            </button>
            <p class="text-xs font-semibold text-xl-muted">{stateWord(shown().state)}</p>
            <ol class="flex flex-col gap-2">
              <For each={shown().messages}>
                {(said) => (
                  <li class={`flex flex-col ${said.side === "person" ? "items-end" : "items-start"}`}>
                    <span class="px-1 text-xl-11 text-xl-faint">
                      {t(said.side === "person" ? "helper.you" : "helper.team")}
                    </span>
                    <p
                      class={`max-w-[85%] rounded-2xl px-3 py-2 text-sm whitespace-pre-wrap break-words ${
                        said.side === "person" ? "bg-xl-blue text-xl-on-blue" : "bg-xl-field text-xl-navy"
                      }`}
                    >
                      {said.text}
                    </p>
                  </li>
                )}
              </For>
            </ol>
            {writing()}
          </>
        )}
      </Show>
    </div>
  );

  const tabs = (): Tab[] => ["home", "messages", "help"];
  const tabIcon: Record<Tab, string> = { home: "house", messages: "message-circle", help: "book-open" };

  return (
    <>
      <Show when={open()}>
        <div
          ref={(element) => (panel = element)}
          role="dialog"
          aria-label={t("helper.title")}
          tabindex="-1"
          class="xl-helper-panel xl-edge-top xl-edge-bottom fixed inset-0 z-40 flex flex-col overflow-hidden bg-xl-card sm:inset-auto sm:end-4 sm:bottom-24 sm:h-[min(40rem,calc(100vh-8rem))] sm:w-96 sm:rounded-2xl sm:border sm:border-xl-stroke sm:shadow-2xl"
        >
          <header class="flex items-center gap-3 bg-xl-blue px-4 py-3.5 text-xl-on-blue">
            <span class="grid size-9 shrink-0 place-items-center rounded-full bg-xl-on-blue/15">
              <Icon name="message-circle" class="size-5" />
            </span>
            <div class="min-w-0 flex-1 leading-tight">
              <p class="font-bold">{t("helper.title")}</p>
              <p class="text-xs opacity-80">{t("helper.subtitle")}</p>
            </div>
            <button
              type="button"
              class="grid size-9 cursor-pointer place-items-center rounded-lg hover:bg-xl-on-blue/15"
              aria-label={t("helper.close")}
              onClick={() => setOpen(false)}
            >
              <Icon name="x" />
            </button>
          </header>
          <div class="min-h-0 flex-1 overflow-y-auto">
            <Show when={tab() === "home"}>{home()}</Show>
            <Show when={tab() === "messages"}>{messages()}</Show>
            <Show when={tab() === "help"}>{help()}</Show>
          </div>
          <nav class="flex border-t border-xl-stroke" aria-label={t("helper.title")}>
            <For each={tabs()}>
              {(name) => (
                <button
                  type="button"
                  class={`flex flex-1 cursor-pointer flex-col items-center gap-0.5 py-2.5 text-xs font-semibold ${
                    tab() === name ? "text-xl-blue" : "text-xl-muted hover:text-xl-navy"
                  }`}
                  aria-current={tab() === name ? "page" : undefined}
                  onClick={() => {
                    articleTurn++;
                    setTab(name);
                    if (name === "help") setReading(null);
                  }}
                >
                  <Icon name={tabIcon[name]} class="size-5" />
                  {t(`helper.tab.${name}`)}
                </button>
              )}
            </For>
          </nav>
        </div>
      </Show>
      <button
        ref={(element) => (bubble = element)}
        type="button"
        class={`fixed end-[calc(1rem_+_env(safe-area-inset-right,0px))] bottom-[calc(1rem_+_env(safe-area-inset-bottom,0px))] z-40 size-14 cursor-pointer place-items-center rounded-full bg-xl-blue text-xl-on-blue shadow-lg hover:brightness-110 ${
          open() ? "hidden sm:grid" : "grid"
        }`}
        aria-label={t(open() ? "helper.close" : "helper.open")}
        aria-expanded={open() ? "true" : "false"}
        data-tour="bubble"
        onClick={toggle}
      >
        <Icon name={open() ? "x" : "message-circle"} class="size-6" />
      </button>
    </>
  );
}

/** Words, some of them bold. */
function spans(list: Span[]): JSX.Element {
  return (
    <For each={list}>{(span) => (span.strong ? <strong>{span.text}</strong> : span.text)}</For>
  );
}
