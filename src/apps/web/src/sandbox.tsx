// A demo laboratory's clock (spec 011): how long is left, the address that
// keeps it for its hour, and the way back once it is gone; and, since spec
// 132, the person of another role to look as, and ending the demo at once.
//
// The server decides everything here — when the laboratory ends, when to ask,
// whether a code is right — and says it through `/api/v1/demo`. This only
// counts down what it was told and sends what the visitor typed.

import { createSignal, onCleanup } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { refusalText, t } from "./i18n";
import { Icon } from "./icons";
import { headers, setToken } from "./session";
import type { Door } from "./frontpage";
import { toServer } from "./door";

export type Clock = NonNullable<Door["sandbox"]>;

type Said = { code: string; params?: Record<string, string> };

/** The front page this laboratory was made at: its own address less its first
 *  name, `demo-3.xl.example` → `xl.example`. */
function frontPage(): string {
  const [, ...rest] = window.location.hostname.split(".");
  const port = window.location.port ? `:${window.location.port}` : "";
  return `${window.location.protocol}//${rest.join(".")}${port}/`;
}

/** The people of a sandbox, one a role, whom the visitor looks as (spec
 *  132): the server's `demo::ROLE_PEOPLE`, the owner the visitor. */
const ROLES = ["owner", "manager", "operator", "staff"] as const;

export function SandboxBar(props: {
  clock: Clock;
  legal?: string | null;
  onKept: (clock: Clock) => void;
  /** The role the visitor is looking as now. */
  role?: string;
}): JSX.Element {
  const [now, setNow] = createSignal(Date.now());
  const beat = setInterval(() => setNow(Date.now()), 1000);
  onCleanup(() => clearInterval(beat));

  const [asked, setAsked] = createSignal(false);
  const [sent, setSent] = createSignal(false);
  const [email, setEmail] = createSignal("");
  const [news, setNews] = createSignal(false);
  const [code, setCode] = createSignal("");
  const [said, setSaid] = createSignal<Said | null>(null);
  const [busy, setBusy] = createSignal(false);

  const left = () => new Date(props.clock.expiresAt).getTime() - now();
  const minutesLeft = () => Math.max(0, Math.ceil(left() / 60_000));
  const over = () => left() <= 0;
  const asking = () =>
    !props.clock.extended &&
    !over() &&
    (asked() || (props.clock.askAt != null && now() >= new Date(props.clock.askAt).getTime()));

  async function send(path: string, body: Record<string, unknown>): Promise<Record<string, unknown> | null> {
    setBusy(true);
    setSaid(null);
    try {
      const response = await fetch(path, {
        method: "POST",
        headers: { ...headers(), "content-type": "application/json" },
        body: JSON.stringify(body),
      });
      const answer = (await response.json()) as Record<string, unknown>;
      if (!response.ok) {
        setSaid(answer as unknown as Said);
        return null;
      }
      return answer;
    } catch {
      setSaid({ code: "db.unreachable" });
      return null;
    } finally {
      setBusy(false);
    }
  }

  async function askForCode(): Promise<void> {
    const answer = await send(toServer("/api/v1/demo/code"), { email: email(), news: news() });
    if (answer) {
      setSent(true);
      setSaid({ code: "demo.code.sent", params: { minutes: String(answer.minutes ?? "") } });
    }
  }

  /** Look as the sandbox's person of another role: a new session, the old
   *  one ended by the server, and every screen read again as them. */
  async function lookAs(role: string): Promise<void> {
    const answer = await send(toServer("/api/v1/demo/switch"), { role });
    if (answer && typeof answer.session === "string") {
      setToken(answer.session);
      window.location.reload();
    }
  }

  /** End the demo now: the sandbox and everything in it gone, and back to
   *  the front page. */
  async function endIt(): Promise<void> {
    const answer = await send(toServer("/api/v1/demo/end"), {});
    if (answer) {
      setToken(null);
      window.location.assign(frontPage());
    }
  }

  async function keep(): Promise<void> {
    const answer = await send(toServer("/api/v1/demo/extend"), { code: code() });
    if (answer && typeof answer.expiresAt === "string") {
      props.onKept({ expiresAt: answer.expiresAt, askAt: null, extended: true });
      setSaid({ code: "demo.kept" });
    }
  }

  return (
    <div class="mb-4">
      <Show
        when={!over()}
        fallback={
          <div role="alert" class="xl-card flex flex-col items-start gap-3 p-5">
            <p class="text-sm font-semibold text-xl-navy">{t("demo.over.title")}</p>
            <p class="text-sm text-xl-muted">{t("demo.over.lead")}</p>
            <a class="xl-button xl-button-primary" href={frontPage()}>
              {t("demo.action.again")}
            </a>
          </div>
        }
      >
        <div class="flex flex-wrap items-center gap-3 rounded-lg border border-xl-blue/20 bg-xl-blue-tint px-4 py-2.5 text-sm text-xl-blue">
          <Icon name="alarm-clock" class="size-4" />
          <span role="timer">{t("demo.bar.left", { minutes: String(minutesLeft()) })}</span>
          <Show when={!props.clock.extended && !asking()}>
            <button type="button" class="ms-auto font-semibold underline" onClick={() => setAsked(true)}>
              {t("demo.bar.extend")}
            </button>
          </Show>
        </div>
        <div class="mt-2 flex flex-wrap items-center gap-3 text-sm text-xl-navy">
          <label class="flex items-center gap-2">
            <span>{t("demo.bar.look_as")}</span>
            <select
              class="xl-input w-auto py-1"
              value={props.role ?? "owner"}
              disabled={busy()}
              onChange={(event) => void lookAs(event.currentTarget.value)}
            >
              <For each={ROLES}>{(role) => <option value={role}>{t(`identity.role.${role}`)}</option>}</For>
            </select>
          </label>
          <button type="button" class="xl-button ms-auto" disabled={busy()} onClick={() => void endIt()}>
            <Icon name="log-out" class="size-4 rtl:-scale-x-100" />
            {t("demo.action.end")}
          </button>
        </div>
        <Show when={asking()}>
          <section class="xl-card mt-3 flex flex-col gap-3 p-5" aria-label={t("demo.ask.title")}>
            <h2 class="text-sm font-semibold text-xl-navy">{t("demo.ask.title")}</h2>
            <p class="text-sm text-xl-muted">{t("demo.ask.lead")}</p>
            <Show
              when={sent()}
              fallback={
                <form
                  class="flex flex-col gap-3"
                  novalidate
                  onSubmit={(event) => {
                    event.preventDefault();
                    void askForCode();
                  }}
                >
                  <input
                    type="email"
                    class="xl-input"
                    aria-label={t("demo.field.email")}
                    placeholder={t("demo.field.email")}
                    value={email()}
                    onInput={(event) => setEmail(event.currentTarget.value)}
                  />
                  <label class="flex items-start gap-2 text-sm text-xl-muted">
                    <input
                      type="checkbox"
                      class="mt-0.5"
                      checked={news()}
                      onChange={(event) => setNews(event.currentTarget.checked)}
                    />
                    <span>{t("demo.field.news")}</span>
                  </label>
                  <p class="text-xs text-xl-muted">{t("demo.privacy")}</p>
                  <div class="flex flex-wrap items-center gap-3">
                    <button type="submit" class="xl-button xl-button-primary shrink-0 self-start" disabled={busy()}>
                      {t("demo.action.send_code")}
                    </button>
                    <Show when={props.legal}>
                      {(legal) => (
                        <a
                          class="basis-full text-sm text-xl-muted underline"
                          href={`${legal()}/privacy/`}
                          target="_blank"
                          rel="noopener"
                        >
                          {t("demo.legal.privacy")}
                        </a>
                      )}
                    </Show>
                  </div>
                </form>
              }
            >
              <form
                class="flex flex-col gap-3"
                novalidate
                onSubmit={(event) => {
                  event.preventDefault();
                  void keep();
                }}
              >
                <input
                  type="text"
                  inputmode="numeric"
                  autocomplete="one-time-code"
                  class="xl-input"
                  aria-label={t("demo.field.code")}
                  placeholder={t("demo.field.code")}
                  value={code()}
                  onInput={(event) => setCode(event.currentTarget.value)}
                />
                <button type="submit" class="xl-button xl-button-primary self-start" disabled={busy()}>
                  {t("demo.action.keep")}
                </button>
              </form>
            </Show>
          </section>
        </Show>
        <Show when={said()}>
          {(message) => (
            <p
              role={message().code.startsWith("demo.code.sent") || message().code === "demo.kept" ? "status" : "alert"}
              class="mt-2 text-sm text-xl-muted"
            >
              {refusalText(message().code, message().params)}
            </p>
          )}
        </Show>
      </Show>
    </div>
  );
}
