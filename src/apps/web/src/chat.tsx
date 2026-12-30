// Writing to a person (spec 077): the part of the bubble's Messages tab where
// two people of a workspace talk.
//
// The list of one's conversations, the newest first; a colleague chosen to
// write to; one conversation, its messages arriving as they are written. The
// first time, the rule is read and accepted: one-to-one messages are for work
// alone (A33; a rule of use, never called a consent). Everything is asked of
// this server as the person, as the rest of the bubble is.

import { createEffect, createSignal, onCleanup, untrack } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { language, t } from "./i18n";
import { headers, token } from "./session";
import { Icon } from "./icons";
import { toServer } from "./door";
import { request } from "./request";
import { presenceOf } from "./presence";
import { moment } from "./workspace";

type Person = { id: string; name?: string | null };
type ChannelRow = { id: string; name: string };
type ChannelMember = { id: string; name?: string | null; presence?: string };
type Reaction = { emoji: string; count: number };
type ChannelMessage = {
  id: string;
  by?: Person | null;
  text?: string | null;
  takenBack: boolean;
  at: string;
  mine?: boolean;
  reactions: Reaction[];
  /** The emojis this person put. The server names the field `myReaction`. */
  myReactions: string[];
};
/** One channel as it is open: its messages oldest first, so the newest sits
 *  at the bottom, and the cursor of the page before this one. */
type OpenChannel = {
  id: string;
  name: string;
  members: ChannelMember[];
  rows: ChannelMessage[];
  nextCursor: string | null;
  joined: boolean;
};

/** What a person can put on a message. Each once: the same one again clears it. */
const CHANNEL_EMOJI = ["👍", "✅", "👀"];

function mineOf(raw: unknown): string[] {
  return Array.isArray(raw) ? raw.filter((emoji): emoji is string => typeof emoji === "string") : [];
}

/** A person's mark: their initial, and whether they are here. */
function face(name: string | null | undefined, id: string): JSX.Element {
  const shown = (name ?? "").trim();
  const letter = shown.charAt(0).toLocaleUpperCase() || "?";
  const state = presenceOf(id);
  const dot = state === "online" ? "bg-xl-success" : state === "away" ? "bg-xl-warning" : "bg-xl-faint";
  const label = state === "online" ? t("presence.online") : state === "away" ? t("presence.away") : t("presence.offline");
  return (
    <span class="relative inline-flex size-8 shrink-0 items-center justify-center rounded-full bg-xl-blue-tint text-xs font-semibold text-xl-blue">
      <span aria-hidden="true">{letter}</span>
      <span class={`absolute end-0 bottom-0 size-2.5 rounded-full border-2 border-xl-card ${dot}`} aria-label={label} />
    </span>
  );
}
type Mine = { id: string; other: Person; open: boolean; last?: string | null; lastAt: string; unread: boolean };
type Rule = { version: number; accepted: boolean };
type Said = { id: string; by?: Person | null; text?: string | null; takenBack: boolean; at: string; mine?: boolean };
/** One conversation as it is open: who it is with, and its messages, oldest
 *  first; no id before its first message. */
type Open = { talk: string | null; other: Person; open: boolean; rows: Said[] };

/** How long a follow stream that ended waits before it is opened again. */
const FOLLOW_AGAIN_AFTER_MS = 5000;

// The conversation the bell asked for (`showChat`), for the bubble to open.
const [asked, setAsked] = createSignal<string | null>(null);
// One's conversations, and what is open: the module's, so the rest of the
// Messages tab steps aside while a conversation is open (`chatting`).
const [mine, setMine] = createSignal<Mine[] | null>(null);
const [view, setView] = createSignal<"list" | "rule" | "people">("list");
const [current, setCurrent] = createSignal<Open | null>(null);

// Closing the bubble unmounts the tab. A send and its answer belong to
// the recipient until sign-out, even across another opening of the tab.
type Box = { draft?: { text: string }; error?: string; reaction?: string };
const [boxes, setBoxes] = createSignal<Record<string, Box>>({});
const [sending, setSending] = createSignal(false);
type Change = { person?: string; talk?: string; channel?: string };
const [changes, setChanges] = createSignal<Change[]>([]);

export function forgetChats(): void {
  setBoxes({});
  setChanges([]);
  setSending(false);
  setAsked(null);
  setMine(null);
  setView("list");
  setCurrent(null);
}

/** Whether a conversation, the rule or the people to choose from is open. */
export function chatting(): boolean {
  return current() !== null || view() !== "list";
}

/** Whether this person has any conversation with another. */
export function hasChats(): boolean {
  return (mine() ?? []).length > 0;
}

/** Open one conversation: what the bell does with "wrote to you". */
export function showChat(talk: string): void {
  setAsked(talk.replace(/^chat:/, ""));
}

/** Send an action as the person: what came back, whether it went, and whether
 *  the same may go a little later: nobody answered, or the server could not. */
async function send(
  action: string,
  context: Record<string, unknown>,
  lang?: string,
): Promise<{ ok: boolean; later: boolean; body: Record<string, unknown> }> {
  try {
    const response = await request(toServer("/api/v1/action"), {
      method: "POST",
      headers: headers(lang),
      body: JSON.stringify({ surfaceId: "", action, context }),
    });
    const body = (await response.json()) as Record<string, unknown>;
    return { ok: response.ok, later: response.status >= 500, body };
  } catch {
    return { ok: false, later: true, body: { code: "shell.failed" } };
  }
}

export function Chats(props: { shown: () => boolean; tell: (code: string) => void }): JSX.Element {
  const [rule, setRule] = createSignal<Rule | null>(null);
  const [people, setPeople] = createSignal<Person[] | null>(null);
  const [channels, setChannels] = createSignal<ChannelRow[] | null>(null);
  const [openChannel, setOpenChannel] = createSignal<OpenChannel | null>(null);
  const [earlier, setEarlier] = createSignal(false);
  function recipient(): string {
    const person = current()?.other.id;
    const channel = openChannel()?.id;
    return person ? "person:" + person : channel ? "channel:" + channel : "rule";
  }
  const draft = () => boxes()[recipient()]?.draft?.text ?? "";
  const refused = () => boxes()[recipient()]?.reaction ?? boxes()[recipient()]?.error ?? null;
  function setDraft(text: string): void {
    const key = recipient();
    setBoxes((all) => ({ ...all, [key]: { draft: { text } } }));
  }
  function refuse(key: string, body: Record<string, unknown>, field: "error" | "reaction" = "error"): void {
    const error = typeof body.code === "string" ? body.code : "shell.failed";
    setBoxes((all) => ({ ...all, [key]: { ...all[key], [field]: error } }));
    if (left || key !== recipient() || !props.shown() || (key === "rule" && view() !== "rule")) props.tell(error);
  }
  function clearSent(key: string, sent: Box["draft"]): void {
    setBoxes((all) => all[key]?.draft === sent ? { ...all, [key]: {} } : all);
  }
  const [askingBack, setAskingBack] = createSignal<string | null>(null);

  const session = token();
  let left = false;
  let visit = 0;
  let reading = 0;
  // The last choice wins. For refreshes, keep the newest successful answer.
  let requested = 0;
  let listed = 0;
  let channelsListed = 0;
  let updated = 0;
  const here = () => !left && session === token();
  // A replacement tab may have read the lists before the write landed.
  function refreshMessages(change: Change): void {
    setChanges((pending) => [...pending, change]);
  }
  const reactions = new Map<string, symbol>();
  function changeConversation(): void {
    visit++;
    reading++;
    reactions.clear();
    stop();
    setEarlier(false);
    setAskingBack(null);
  }
  async function list(lang?: string): Promise<void> {
    const turn = ++requested;
    const { ok, body } = await send("talk.mine", {}, lang);
    if (!ok || !here() || turn < listed) return;
    listed = turn;
    setMine((body.rows as Mine[]) ?? []);
    if (body.rule) setRule(body.rule as Rule);
  }

  /** A conversation read again: its messages, and read up to now. Not drawn
   *  when it is no longer `wanted` by the time it comes. */
  async function load(talk: string, lang?: string, wanted?: () => boolean): Promise<void> {
    // An event on the open stream cannot cancel a choice made in the bell.
    const turn = wanted ? visit : ++reading;
    const update = ++requested;
    const { ok, body } = await send("talk.one", { id: talk, limit: 50 }, lang);
    if (!ok || !here() || (wanted ? turn !== visit || !wanted() : turn !== reading)) return;
    if (update < updated && current()?.talk === talk) return;
    updated = update;
    if (!wanted && current()?.talk !== talk) {
      changeConversation();
      setOpenChannel(null);
      setView("list");
    }
    const rows = ((body.rows as Said[]) ?? []).slice().reverse();
    setCurrent({
      talk,
      other: (body.other as Person) ?? (current()?.talk === talk ? current()?.other : null) ?? { id: "" },
      open: body.open === true,
      rows,
    });
    if (body.unread === true) {
      await send("talk.seen", { id: talk });
      if (here()) void list();
      else if (session === token()) refreshMessages({});
    }
  }

  // The list, asked again whenever the messages are shown.
  createEffect(
    () => [props.shown(), language()] as const,
    ([shown, lang]) => {
      if (shown) {
        void list(lang);
        void channelsOf(lang);
      }
    },
  );

  createEffect(changes, (pending) => {
    if (!pending.length) return;
    setChanges([]);
    if (pending.some((change) => change.channel)) void channelsOf();
    if (pending.some((change) => !change.channel)) void list();
    const channel = untrack(openChannel);
    if (channel && pending.some((change) => change.channel === channel.id)) void openOne(channel.id, channel.name);
    const person = untrack(current)?.other.id;
    const talk = person && pending.find((change) => change.person === person && change.talk)?.talk;
    if (talk) void load(talk, undefined, () => current()?.other.id === person);
  });

  // The bell asked for one conversation.
  createEffect(
    () => [asked(), language()] as const,
    ([talk, lang]) => {
      if (!talk) return;
      setAsked(null);
      void load(talk, lang);
    },
  );

  // The open conversation, followed (spec 032): a message the other person
  // writes appears without asking.
  let following: EventSource | null = null;
  let followed: string | null = null;
  let againAt: ReturnType<typeof setTimeout> | undefined;
  function stop(): void {
    clearTimeout(againAt);
    following?.close();
    following = null;
    followed = null;
  }
  onCleanup(() => {
    left = true;
    stop();
  });
  async function follow(talk: string, lang?: string): Promise<void> {
    const again = () => {
      againAt = setTimeout(() => {
        if (followed === talk && !following) void follow(talk);
      }, FOLLOW_AGAIN_AFTER_MS);
    };
    const at = visit;
    const ticket = await send("notify.ticket", {}, lang);
    if (!here() || at !== visit || followed !== talk || following) return;
    if (ticket.later) return again();
    if (!ticket.ok || typeof ticket.body.ticket !== "string") return;
    const opened = new EventSource(
      toServer(`/api/v1/follow?record=${encodeURIComponent(`chat:${talk}`)}&read=talk.one`) +
        `&ticket=${encodeURIComponent(ticket.body.ticket)}`,
    );
    following = opened;
    const read = () => {
      if (following === opened) void load(talk, undefined, () => followed === talk);
    };
    // What was written while nothing was followed is asked for, as the bell does.
    opened.addEventListener("open", read);
    opened.addEventListener("changed", read);
    opened.addEventListener("error", () => {
      if (following !== opened) return;
      opened.close();
      following = null;
      again();
    });
  }
  createEffect(
    () => [current()?.talk ?? null, props.shown(), language()] as const,
    ([talk, shown, lang]) => {
      if (!talk || !shown) {
        stop();
        return;
      }
      if (followed === talk) return;
      stop();
      followed = talk;
      void follow(talk, lang);
    },
  );

  async function channelsOf(lang?: string): Promise<void> {
    const turn = ++requested;
    const { ok, body } = await send("talk.channels", {}, lang);
    if (!ok || !here() || turn < channelsListed) return;
    channelsListed = turn;
    setChannels((body.rows as ChannelRow[]) ?? []);
  }

  function asMessages(body: Record<string, unknown>): ChannelMessage[] {
    const rows = Array.isArray(body.rows) ? (body.rows as Array<Record<string, unknown>>) : [];
    // The page arrives newest first. Drawn oldest first, the newest is at the bottom.
    return rows
      .slice()
      .reverse()
      .map((row) => ({
        id: String(row.id ?? ""),
        by: (row.by ?? null) as Person | null,
        text: typeof row.text === "string" ? row.text : null,
        takenBack: row.takenBack === true,
        at: typeof row.at === "string" ? row.at : "",
        mine: row.mine === true,
        reactions: Array.isArray(row.reactions) ? (row.reactions as Reaction[]) : [],
        myReactions: mineOf(row.myReaction),
      }));
  }

  /** One channel: its messages, paged by the cursor the previous page named. */
  async function openOne(id: string, name: string, cursor?: string): Promise<void> {
    if (cursor && earlier()) return;
    const refresh = untrack(openChannel)?.id === id;
    const turn = refresh ? visit : ++reading;
    const update = ++requested;
    if (cursor) setEarlier(true);
    const context: Record<string, unknown> = { id, limit: 50 };
    if (cursor) context.cursor = cursor;
    const { ok, body } = await send("talk.channel", context);
    if (!here() || turn !== (refresh ? visit : reading)) return;
    if (cursor) setEarlier(false);
    if (!ok || (refresh && update < updated)) return;
    updated = update;
    const held = openChannel();
    const incoming = asMessages(body);
    const kept = cursor && held && held.id === id ? held.rows : null;
    const seen = new Set((kept ?? []).map((row) => row.id));
    const channel = body.channel as { name?: string } | undefined;
    setOpenChannel({
      id,
      name: typeof channel?.name === "string" ? channel.name : name,
      members: (body.members as ChannelMember[]) ?? [],
      rows: kept ? [...incoming.filter((row) => !seen.has(row.id)), ...kept] : incoming,
      nextCursor: typeof body.nextCursor === "string" ? body.nextCursor : null,
      joined: body.joined === true,
    });
    if (!cursor) void send("talk.channel_seen", { id });
  }

  async function postChannel(): Promise<void> {
    const open = openChannel();
    if (!open || !open.joined || sending() || draft().trim() === "") return;
    setSending(true);
    const key = recipient();
    const sent = boxes()[key]?.draft;
    const { ok, body } = await send("talk.channel_write", { id: open.id, text: draft() });
    if (session !== token()) return;
    setSending(false);
    if (!ok) return refuse(key, body);
    clearSent(key, sent);
    if (left) return refreshMessages({ channel: open.id });
    void channelsOf();
    if (openChannel()?.id === open.id) await openOne(open.id, open.name);
  }

  async function reactTo(message: string, emoji: string): Promise<void> {
    const open = openChannel();
    if (!open || !open.joined) return;
    const turn = Symbol();
    const key = "channel:" + open.id;
    const before = boxes()[key];
    reactions.set(message, turn);
    const { ok, body } = await send("talk.react", { id: open.id, message, emoji });
    if (session !== token()) return;
    if (!ok) refuse(key, body, "reaction");
    else if (reactions.get(message) === turn || boxes()[key] === before) {
      setBoxes((all) => ({ ...all, [key]: { ...all[key], reaction: undefined } }));
    }
    if (left) return refreshMessages({ channel: open.id });
    if (reactions.get(message) !== turn) {
      if (ok && openChannel()?.id === open.id) await openOne(open.id, open.name);
      else if (ok) void channelsOf();
      return;
    }
    reactions.delete(message);
    if (!ok) return;
    const counts = Array.isArray(body.counts) ? (body.counts as Reaction[]) : [];
    const mine = mineOf(body.mine);
    const now = openChannel();
    if (!now || now.id !== open.id) return;
    setOpenChannel({
      ...now,
      rows: now.rows.map((row) =>
        row.id === message ? { ...row, reactions: counts, myReactions: mine } : row,
      ),
    });
  }

  async function joinChannel(): Promise<void> {
    const open = openChannel();
    if (!open || open.joined) return;
    const { ok, body } = await send("talk.join_channel", { id: open.id });
    if (session !== token()) return;
    if (!ok) {
      props.tell(typeof body.code === "string" ? body.code : "shell.failed");
      return;
    }
    if (left) return refreshMessages({ channel: open.id });
    void channelsOf();
    if (openChannel()?.id === open.id) await openOne(open.id, open.name);
  }

  async function startWriting(): Promise<void> {
    changeConversation();
    setOpenChannel(null);
    if (!rule()?.accepted) {
      setView("rule");
      return;
    }
    await choosing();
  }

  /** The colleagues to choose from. */
  async function choosing(): Promise<void> {
    const turn = ++reading;
    const { ok, body } = await send("talk.people", {});
    if (!here() || turn !== reading) return;
    setPeople(ok ? ((body.people as Person[]) ?? []) : []);
    setView("people");
  }

  async function accept(): Promise<void> {
    const at = reading;
    const { ok, body } = await send("talk.accept_rule", { version: rule()?.version ?? 1 });
    if (session !== token()) return;
    if (!ok) return refuse("rule", body);
    if (left) return refreshMessages({});
    listed = ++requested;
    // What was set is read on the next turn, not this one (Solid 2): the
    // answer itself says the rule is accepted.
    setRule((body.rule as Rule) ?? null);
    if (at === reading) await choosing();
    else void list();
  }

  /** A colleague chosen: the conversation with them, or a new one. */
  function choose(person: Person): void {
    setView("list");
    const known = (mine() ?? []).find((row) => row.other.id === person.id);
    if (known) {
      void load(known.id);
      return;
    }
    setCurrent({ talk: null, other: person, open: true, rows: [] });
  }

  async function post(): Promise<void> {
    const open = current();
    if (!open || sending() || draft().trim() === "") return;
    if (!rule()?.accepted) {
      setView("rule");
      return;
    }
    setSending(true);
    const key = recipient();
    const sent = boxes()[key]?.draft;
    const { ok, body } = await send("talk.write_to", { to: open.other.id, text: draft() });
    if (session !== token()) return;
    setSending(false);
    if (!ok) return refuse(key, body);
    clearSent(key, sent);
    if (left) return refreshMessages({ person: open.other.id, talk: String(body.talk) });
    void list();
    if (recipient() === key) await load(String(body.talk), undefined, () => recipient() === key);
  }

  async function takeBack(id: string): Promise<void> {
    setAskingBack(null);
    const key = recipient();
    const talk = current()?.talk;
    const person = current()?.other.id;
    const { ok, body } = await send("talk.take_back", { id });
    if (session !== token()) return;
    if (!ok) return refuse(key, body);
    if (left) return refreshMessages({ person, talk: talk ?? undefined });
    void list();
    if (talk && current()?.talk === talk) await load(talk, undefined, () => current()?.talk === talk);
  }

  const back = (): JSX.Element => (
    <button
      type="button"
      class="flex w-fit cursor-pointer items-center gap-1 text-xs font-semibold text-xl-blue"
      onClick={() => {
        changeConversation();
        setCurrent(null);
        setView("list");
        void list();
      }}
    >
      <Icon name="chevron-right" class="size-3.5 rotate-180 rtl:-scale-x-100" />
      {t("helper.back")}
    </button>
  );

  const conversation = (open: () => Open): JSX.Element => (
    <>
      {back()}
      <p class="flex items-center gap-2 text-sm font-semibold text-xl-navy">
        {face(open().other.name, open().other.id)}
        <span>{open().other.name ?? t("talk.former")}</span>
      </p>
      <ol class="flex flex-col gap-2" aria-live="polite">
        <For each={open().rows}>
          {(said) => (
            <li class={`flex flex-col gap-0.5 ${said.mine ? "items-end" : "items-start"}`}>
              <span class="px-1 text-xl-11 text-xl-faint">
                {said.mine ? t("talk.you") : (said.by?.name ?? t("talk.former"))} · {moment(said.at)}
              </span>
              <Show
                when={!said.takenBack}
                fallback={
                  <p class="max-w-[85%] rounded-2xl border border-dashed border-xl-stroke px-3 py-2 text-sm italic text-xl-muted">
                    {t("talk.taken_back_line")}
                  </p>
                }
              >
                <p
                  class={`max-w-[85%] rounded-2xl px-3 py-2 text-sm whitespace-pre-wrap break-words ${
                    said.mine ? "bg-xl-blue text-xl-on-blue" : "bg-xl-field text-xl-navy"
                  }`}
                >
                  {said.text ?? ""}
                </p>
              </Show>
              <Show when={said.mine && !said.takenBack}>
                <Show
                  when={askingBack() === said.id}
                  fallback={
                    <button
                      type="button"
                      class="cursor-pointer px-1 text-xl-11 text-xl-muted hover:text-xl-danger"
                      onClick={() => setAskingBack(said.id)}
                    >
                      {t("talk.take_back")}
                    </button>
                  }
                >
                  <span class="flex items-center gap-2 px-1 text-xl-11">
                    <button
                      type="button"
                      class="cursor-pointer font-semibold text-xl-danger"
                      onClick={() => void takeBack(said.id)}
                    >
                      {t("talk.take_back")}
                    </button>
                    <button type="button" class="cursor-pointer text-xl-muted" onClick={() => setAskingBack(null)}>
                      {t("action.cancel")}
                    </button>
                  </span>
                </Show>
              </Show>
            </li>
          )}
        </For>
      </ol>
      <Show
        when={open().open}
        fallback={<p class="text-xs text-xl-muted">{t("talk.closed_account")}</p>}
      >
        <form
          class="flex flex-col gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            void post();
          }}
        >
          <textarea
            class="min-h-20 w-full resize-y rounded-xl border border-xl-stroke bg-xl-field p-3 text-sm text-xl-navy outline-none focus:border-xl-blue"
            aria-label={t("talk.write_here")}
            placeholder={t("talk.write_here")}
            maxlength={2000}
            value={draft()}
            onInput={(event) => setDraft(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
                event.preventDefault();
                void post();
              }
            }}
          />
          <Show when={refused()}>
            {(code) => (
              <p class="text-xs text-xl-danger" role="alert">
                {t(code())}
              </p>
            )}
          </Show>
          <button type="submit" class="xl-button self-end" disabled={sending() || draft().trim() === ""}>
            {t("talk.send")}
          </button>
        </form>
      </Show>
    </>
  );

  return (
    <Show when={current()} fallback={
      <Show when={view() === "list"} fallback={
        <Show when={view() === "rule"} fallback={
          <>
            {back()}
            <p class="text-sm font-semibold text-xl-navy">{t("talk.choose_person")}</p>
            <Show
              when={(people() ?? []).length > 0}
              fallback={<p class="text-sm text-xl-muted">{t("talk.people_none")}</p>}
            >
              <ul class="flex flex-col gap-1">
                <For each={people() ?? []}>
                  {(person) => (
                    <li>
                      <button
                        type="button"
                        class="flex w-full cursor-pointer items-center gap-2 rounded-lg px-3 py-2 text-start text-sm text-xl-navy hover:bg-xl-field"
                        onClick={() => choose(person)}
                      >
                        {face(person.name, person.id)}
                        <span>{person.name ?? ""}</span>
                      </button>
                    </li>
                  )}
                </For>
              </ul>
            </Show>
          </>
        }>
          <>
            {back()}
            <div class="flex flex-col gap-3 rounded-xl border border-xl-stroke bg-xl-field p-4" role="dialog" aria-labelledby="talk-rule-title">
              <p id="talk-rule-title" class="text-sm font-semibold text-xl-navy">{t("talk.rule.title")}</p>
              <p class="text-sm text-xl-navy">{t("talk.rule.text")}</p>
              <Show when={refused()}>
                {(code) => (
                  <p class="text-xs text-xl-danger" role="alert">
                    {t(code())}
                  </p>
                )}
              </Show>
              <button type="button" class="xl-button xl-button-primary w-fit" onClick={() => void accept()}>
                {t("talk.rule.accept")}
              </button>
            </div>
          </>
        </Show>
      }>
        <div class="flex items-center justify-between gap-2">
          <p class="text-xs font-semibold text-xl-muted">{t("talk.from_colleagues")}</p>
          <button type="button" class="xl-button" onClick={() => void startWriting()}>
            <Icon name="plus" class="size-4" />
            {t("talk.write_to_person")}
          </button>
        </div>
        <Show when={(mine() ?? []).length > 0}>
          <ul class="flex flex-col gap-1">
            <For each={mine() ?? []}>
              {(row) => (
                <li>
                  <button
                    type="button"
                    class="flex w-full cursor-pointer items-start gap-2 rounded-lg px-3 py-2.5 text-start hover:bg-xl-field"
                    onClick={() => void load(row.id)}
                  >
                    {face(row.other.name, row.other.id)}
                    <span
                      class={`mt-3 size-2 shrink-0 rounded-full ${row.unread ? "bg-xl-blue" : "bg-transparent"}`}
                      aria-hidden="true"
                    />
                    <span class="flex min-w-0 flex-1 flex-col gap-0.5">
                      <span class="flex items-baseline justify-between gap-2">
                        <span class={`truncate text-xs text-xl-navy ${row.unread ? "font-bold" : ""}`}>
                          {row.other.name ?? t("talk.former")}
                        </span>
                        <span class="shrink-0 text-xl-11 text-xl-faint">{moment(row.lastAt)}</span>
                      </span>
                      <span class="line-clamp-2 text-sm text-xl-navy">
                        {row.last ?? t("talk.taken_back_line")}
                      </span>
                    </span>
                  </button>
                </li>
              )}
            </For>
          </ul>
        </Show>
        <Show
          when={openChannel()}
          fallback={
            <div class="flex flex-col gap-1">
              <p class="text-xs font-semibold text-xl-muted">{t("talk.channels")}</p>
              <Show
                when={(channels() ?? []).length > 0}
                fallback={<p class="text-sm text-xl-muted">{t("talk.channels.none")}</p>}
              >
                <ul class="flex flex-col gap-1">
                  <For each={channels() ?? []}>
                    {(channel) => (
                      <li>
                        <button
                          type="button"
                          class="w-full cursor-pointer rounded-lg px-3 py-2 text-start text-sm text-xl-navy hover:bg-xl-field"
                          onClick={() => {
                            changeConversation();
                            void openOne(channel.id, channel.name);
                          }}
                        >
                          {channel.name}
                        </button>
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
            </div>
          }
        >
          {(opened) => (
            <div class="flex flex-col gap-2">
              <button
                type="button"
                class="flex w-fit cursor-pointer items-center gap-1 text-xs font-semibold text-xl-blue"
                onClick={() => {
                  changeConversation();
                  setOpenChannel(null);
                }}
              >
                <Icon name="chevron-right" class="size-3.5 rotate-180 rtl:-scale-x-100" />
                {t("helper.back")}
              </button>
              <p class="text-sm font-semibold text-xl-navy">{opened().name}</p>
              <Show when={opened().nextCursor}>
                {(cursor) => (
                  <button
                    type="button"
                    class="xl-button w-fit"
                    disabled={earlier()}
                    onClick={() => void openOne(opened().id, opened().name, cursor())}
                  >
                    {t("list.more")}
                  </button>
                )}
              </Show>
              <ol class="flex flex-col gap-2" aria-live="polite">
                <For each={opened().rows}>
                  {(said) => {
                    const offered = () => {
                      const extra = said.reactions
                        .map((row) => row.emoji)
                        .filter((emoji) => !CHANNEL_EMOJI.includes(emoji));
                      return [...CHANNEL_EMOJI, ...extra];
                    };
                    const countOf = (emoji: string) =>
                      said.reactions.find((row) => row.emoji === emoji)?.count ?? 0;
                    return (
                      <li class={`flex flex-col gap-0.5 ${said.mine ? "items-end" : "items-start"}`}>
                        <span class="px-1 text-xl-11 text-xl-faint">
                          {said.mine ? t("talk.you") : (said.by?.name ?? t("talk.former"))} · {moment(said.at)}
                        </span>
                        <Show
                          when={!said.takenBack}
                          fallback={
                            <p class="max-w-[85%] rounded-2xl border border-dashed border-xl-stroke px-3 py-2 text-sm italic text-xl-muted">
                              {t("talk.taken_back_line")}
                            </p>
                          }
                        >
                          <p
                            class={`max-w-[85%] rounded-2xl px-3 py-2 text-sm whitespace-pre-wrap break-words ${
                              said.mine ? "bg-xl-blue text-xl-on-blue" : "bg-xl-field text-xl-navy"
                            }`}
                          >
                            {said.text ?? ""}
                          </p>
                        </Show>
                        <div class="flex flex-wrap gap-1 px-1">
                          <For each={offered()}>
                            {(emoji) => {
                              const count = countOf(emoji);
                              const mine = said.myReactions.includes(emoji);
                              return (
                                <button
                                  type="button"
                                  class={`cursor-pointer rounded-full border px-2 py-0.5 text-xs disabled:cursor-not-allowed disabled:opacity-50 ${
                                    mine
                                      ? "border-xl-blue bg-xl-blue-tint text-xl-blue"
                                      : "border-xl-stroke text-xl-navy"
                                  }`}
                                  aria-pressed={mine ? "true" : "false"}
                                  aria-label={t("talk.react", { emoji, count: String(count) })}
                                  disabled={!opened().joined}
                                  onClick={() => void reactTo(said.id, emoji)}
                                >
                                  <span aria-hidden="true">
                                    {emoji}
                                    {count > 0 ? ` ${count}` : ""}
                                  </span>
                                </button>
                              );
                            }}
                          </For>
                        </div>
                      </li>
                    );
                  }}
                </For>
              </ol>
              <Show
                when={opened().joined}
                fallback={
                  <button type="button" class="xl-button w-fit" onClick={() => void joinChannel()}>
                    {t("talk.channel.join")}
                  </button>
                }
              >
                <form
                  class="flex flex-col gap-2"
                  onSubmit={(event) => {
                    event.preventDefault();
                    void postChannel();
                  }}
                >
                  <textarea
                    class="min-h-20 w-full resize-y rounded-xl border border-xl-stroke bg-xl-field p-3 text-sm text-xl-navy outline-none focus:border-xl-blue"
                    aria-label={t("talk.write_here")}
                    placeholder={t("talk.write_here")}
                    maxlength={2000}
                    value={draft()}
                    onInput={(event) => setDraft(event.currentTarget.value)}
                    onKeyDown={(event) => {
                      if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
                        event.preventDefault();
                        void postChannel();
                      }
                    }}
                  />
                  <Show when={refused()}>
                    {(code) => (
                      <p class="text-xs text-xl-danger" role="alert">
                        {t(code())}
                      </p>
                    )}
                  </Show>
                  <button type="submit" class="xl-button self-end" disabled={sending() || draft().trim() === ""}>
                    {t("talk.send")}
                  </button>
                </form>
              </Show>
              <p class="text-xs font-semibold text-xl-muted">{t("talk.channel.members")}</p>
              <ul class="flex flex-col gap-1">
                <For each={opened().members}>
                  {(member) => (
                    <li class="flex items-center gap-2 px-3 py-1.5">
                      {face(member.name, member.id)}
                      <span class="text-sm text-xl-navy">{member.name ?? t("talk.former")}</span>
                    </li>
                  )}
                </For>
              </ul>
            </div>
          )}
        </Show>
      </Show>
    }>
      {(open) => conversation(open)}
    </Show>
  );
}
