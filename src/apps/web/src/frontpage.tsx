// The demo's front page (spec 011): what the product is, and one press to a
// business of one's own.
//
// Drawn from the previous panel's front page — its header, its title between
// the highlights, its sectors and what is in it today, its one button — in
// this product's look. The product line and the headline stay neutral. The
// sentence under them, the highlights, the apps in "what is in it today" and
// the button follow the kind the visitor picks, and every one of those comes
// from the door (`offers`). The kind's own app is the first on that list.
// Only what this build carries is listed, never something marked coming (the
// company's decision). The server says how long a sandbox lives and where the
// operator's legal pages are; nothing about the operator is written here.

import { createSignal, onCleanup } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { Corner } from "./corner";
import { language, t } from "./i18n";
import { Icon } from "./icons";
import { toServer } from "./door";
import { SignUp } from "./signup";
import { SECTOR_ICONS, SitePages, readPlace, selfHostedPath } from "./site";

/** What the server says at the front door (`demo.rs`). */
export type Door = {
  frontDoor?: boolean;
  /** Minutes a laboratory lives: without an address, and with one. */
  minutes?: [number, number];
  /** Where the privacy and terms pages hang, when the operator said. */
  legal?: string | null;
  sandbox?: {
    expiresAt: string;
    askAt?: string | null;
    extended: boolean;
  } | null;
  /** The kinds of business a sandbox can be made as (spec 132), the
   *  laboratory first. */
  sectors?: string[];
  /** Each kind's sentence, highlights, apps and button. The page draws
   *  these and keeps no list of its own. */
  offers?: FrontOffer[];
};

/** One app the door says a kind has today: a dictionary code and an icon. */
export type FrontApp = { key: string; name: string; icon: string };

/** One highlight card: an icon, and two dictionary codes. */
export type FrontHighlight = { icon: string; title: string; sub: string };

/** What picking a kind changes, as the door sends it. */
export type FrontOffer = {
  key: string;
  button: string;
  lead: string;
  highlights: FrontHighlight[];
  apps: FrontApp[];
};

/** The languages the product speaks; the server's `i18n::LANGUAGES`. */
const LANGUAGES = ["tr", "en", "de"] as const;

/** What an account of one's own adds to the demo's hour (the company's decision):
 *  only what an account gives today, and nothing "coming". */
const MEMBER: { icon: string; key: string }[] = [
  { icon: "house", key: "stays" },
  { icon: "users", key: "team" },
  { icon: "shield-check", key: "backup" },
];

export function FrontPage(props: { door: Door; onLanguage: (chosen: string) => void }): JSX.Element {
  const [place, setPlace] = createSignal(readPlace());
  // A hash link stays on `/`, which is the page the server serves. The address
  // changes without a load, so the view follows the hash.
  const follow = () => setPlace(readPlace());
  window.addEventListener("hashchange", follow);
  onCleanup(() => window.removeEventListener("hashchange", follow));
  const [busy, setBusy] = createSignal(false);
  const [refusal, setRefusal] = createSignal<{ code: string; params?: Record<string, string> } | null>(null);
  const minutes = () => props.door.minutes ?? [10, 60];
  const sectors = () => {
    if (props.door.sectors?.length) return props.door.sectors;
    if (props.door.offers?.length) return props.door.offers.map((offer) => offer.key);
    return ["laboratory"];
  };
  // The server says which kind is first (the laboratory). Read where the page
  // draws, so the choice follows the door. A press remembers one kind.
  const [chosen, setChosen] = createSignal<string | undefined>();
  const sector = () => chosen() ?? sectors()[0] ?? "laboratory";
  const offer = (): FrontOffer =>
    props.door.offers?.find((one) => one.key === sector()) ?? {
      key: sector(),
      button: "demo.action.start",
      lead: "demo.page.lead.laboratory",
      highlights: [],
      apps: [],
    };

  function move(event: KeyboardEvent, index: number): void {
    const last = sectors().length - 1;
    const at =
      event.key === "ArrowDown" || event.key === "ArrowRight"
        ? index + 1
        : event.key === "ArrowUp" || event.key === "ArrowLeft"
          ? index - 1
          : event.key === "Home"
            ? 0
            : event.key === "End"
              ? last
              : null;
    if (at === null || last < 0) return;
    event.preventDefault();
    const next = (at + sectors().length) % sectors().length;
    const key = sectors()[next];
    if (!key) return;
    setChosen(key);
    const group = (event.currentTarget as HTMLElement).closest("[role=radiogroup]");
    group?.querySelectorAll<HTMLButtonElement>("button")[next]?.focus();
  }

  async function open(kind: string): Promise<void> {
    setBusy(true);
    setRefusal(null);
    try {
      const response = await fetch(toServer("/api/v1/demo"), {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ kind, language: language() }),
      });
      const body = await response.json();
      if (!response.ok) {
        setRefusal(body);
        return;
      }
      const made = body as { host: string; session: string };
      const port = window.location.port ? `:${window.location.port}` : "";
      window.location.assign(`${window.location.protocol}//${made.host}${port}/#session=${made.session}`);
    } catch {
      setRefusal({ code: "db.unreachable" });
    } finally {
      setBusy(false);
    }
  }

  return (
    <div class="min-h-screen bg-xl-bg text-xl-navy">
      <header class="sticky top-0 z-30 flex items-center justify-between gap-3 border-b border-xl-stroke bg-xl-card px-4 py-2.5 md:px-8">
        <div class="flex items-center gap-2.5">
          <ProductMark large={false} />
          <div class="leading-tight">
            <span class="text-base font-semibold">{t("shell.product")}</span>
            <div class="text-[11px] text-xl-muted">{t("demo.page.tagline")}</div>
          </div>
        </div>
        <span class="hidden items-center gap-1.5 rounded-full border border-xl-blue/20 bg-xl-blue-tint px-3 py-1 text-xs font-medium text-xl-blue lg:inline-flex">
          <Icon name="star" class="size-3.5" /> {t("demo.page.badge")}
        </span>
        <Corner languages={LANGUAGES} onLanguage={props.onLanguage} />
      </header>
      <nav aria-label={t("site.nav.label")} class="border-b border-xl-stroke bg-xl-card px-4 py-2 md:px-8">
        <ul class="flex flex-wrap gap-x-4 gap-y-1 text-sm">
          <For each={[{ href: () => "/#apps", label: "site.nav.apps", on: place().view === "apps" || place().view === "app" }, { href: () => "/#sectors", label: "site.nav.sectors", on: place().view === "sectors" }, { href: () => "/#pricing", label: "site.nav.pricing", on: place().view === "pricing" }, { href: () => "/#try", label: "site.nav.try", on: place().view === "try" }, { href: () => selfHostedPath(), label: "site.nav.self_hosted", on: place().view === "self_hosted" }]}>
            {(item) => (
              <li>
                <a
                  href={item.href()}
                  aria-current={item.on ? "page" : undefined}
                  class={item.on ? "font-semibold text-xl-navy" : "text-xl-muted hover:text-xl-navy"}
                >
                  {t(item.label)}
                </a>
              </li>
            )}
          </For>
        </ul>
      </nav>

      <Show when={place().view === "home"}>
      <section class="mx-auto max-w-6xl px-4 pt-10 pb-6 text-center">
        <h1 class="text-2xl font-bold tracking-tight sm:text-3xl xl:text-[2.4rem] xl:leading-tight">
          {t("demo.page.title")}
        </h1>
        <p
          aria-live="polite"
          class="mx-auto mt-3 min-h-[6.5rem] max-w-2xl text-sm text-xl-muted sm:min-h-[4.5rem] sm:text-base"
        >
          {t(offer().lead)}
        </p>
        {/* On a phone the button below is three screens away; the same one
            here, where a thumb is. Hidden where the one below is in sight. */}
        <button
          type="button"
          class="xl-button xl-button-primary mt-5 w-full justify-center py-3 text-base sm:w-auto sm:px-10 lg:hidden"
          disabled={busy()}
          onClick={() => void open(sector())}
        >
          {busy() ? t("demo.page.opening") : t(offer().button)}
        </button>
        <div class="mx-auto mt-7 grid max-w-5xl gap-3 sm:grid-cols-2 lg:grid-cols-4">
          <For each={offer().highlights}>
            {(highlight) => (
              <div class="xl-card flex min-h-[4.75rem] items-center gap-3 px-4 py-3 text-start">
                <span class="grid size-9 shrink-0 place-items-center rounded-lg bg-xl-blue-tint text-xl-blue">
                  <Icon name={highlight.icon} class="size-4" />
                </span>
                <div class="min-w-0">
                  <div class="text-sm font-semibold">{t(highlight.title)}</div>
                  <div class="text-xs text-xl-muted">{t(highlight.sub)}</div>
                </div>
              </div>
            )}
          </For>
        </div>
      </section>

      <section class="mx-auto max-w-6xl px-4 pb-12">
        {/* The today card is as tall as its rows. Stretching it to the sector
            column, or a fixed list height, left three apps over a tall empty
            area on a phone (spec 145). */}
        <div class="grid items-start gap-4 lg:grid-cols-[minmax(0,5fr)_minmax(0,7fr)]">
          <div class="xl-card">
            <div class="flex items-center gap-2 border-b border-xl-stroke px-5 py-3">
              <span class="grid size-6 place-items-center rounded-full bg-xl-blue text-xs font-bold text-xl-on-blue">1</span>
              <h2 id="sector-title" class="text-sm font-semibold">{t("demo.page.sector")}</h2>
            </div>
            <ul
              role="radiogroup"
              aria-labelledby="sector-title"
              class="flex max-h-[28rem] flex-col gap-2 overflow-y-auto p-4"
            >
              <For each={sectors()}>
                {(key, index) => (
                  <li role="none">
                    <button
                      type="button"
                      role="radio"
                      aria-checked={sector() === key ? "true" : "false"}
                      tabindex={sector() === key ? 0 : -1}
                      class={`flex w-full items-center gap-3 rounded-xl border px-3.5 py-3 text-start focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-xl-blue ${
                        sector() === key ? "border-xl-blue bg-xl-blue-tint" : "border-xl-stroke bg-xl-card"
                      }`}
                      onClick={() => setChosen(key)}
                      onKeyDown={(event) => move(event, index())}
                    >
                      <Icon name={SECTOR_ICONS[key] ?? "circle"} class="size-5 text-xl-blue" />
                      <div class="min-w-0 flex-1">
                        <div class="text-sm font-semibold">{t(`demo.sector.${key}`)}</div>
                        <div class="text-xs text-xl-muted">{t(`demo.sector.${key}.sub`)}</div>
                      </div>
                      <Show when={sector() === key}>
                        <span class="xl-badge xl-tone-success">{t("demo.page.ready")}</span>
                      </Show>
                    </button>
                  </li>
                )}
              </For>
            </ul>
          </div>

          <div class="xl-card flex flex-col">
            <div class="flex items-center gap-2 border-b border-xl-stroke px-5 py-3">
              <span class="grid size-6 place-items-center rounded-full bg-xl-blue text-xs font-bold text-xl-on-blue">2</span>
              <h2 id="modules-title" class="text-sm font-semibold">{t("demo.page.modules")}</h2>
            </div>
            <ul
              aria-labelledby="modules-title"
              aria-live="polite"
              class="grid content-start gap-2 p-4 sm:grid-cols-2"
            >
              <For each={offer().apps}>
                {(app) => (
                  <li class="flex items-center gap-2.5 rounded-lg bg-xl-field px-3 py-2 text-sm">
                    <Icon name={app.icon} class="size-4 shrink-0 text-xl-blue" />
                    <span>{t(app.name)}</span>
                  </li>
                )}
              </For>
            </ul>
            <div class="mt-auto border-t border-xl-stroke p-5 text-center">
              <button
                type="button"
                class="xl-button xl-button-primary w-full justify-center py-3 text-base sm:w-auto sm:px-10"
                disabled={busy()}
                onClick={() => void open(sector())}
              >
                {busy() ? t("demo.page.opening") : t(offer().button)}
              </button>
              <p class="mt-3 text-xs text-xl-muted">
                {t("demo.page.note", { first: String(minutes()[0]), extended: String(minutes()[1]) })}
              </p>
              <Show when={refusal()}>
                {(said) => (
                  <p role="alert" class="mt-3 text-sm text-xl-danger">
                    {t(said().code, said().params)}
                  </p>
                )}
              </Show>
            </div>
          </div>
        </div>
      </section>

      <section class="mx-auto max-w-6xl px-4 pb-12" aria-labelledby="member-title">
        <h2 id="member-title" class="mb-3 text-center text-sm font-semibold">
          {t("demo.page.member")}
        </h2>
        <div class="grid gap-3 sm:grid-cols-3">
          <For each={MEMBER}>
            {(item) => (
              <div class="xl-card flex items-center gap-3 px-4 py-3 text-start">
                <span class="grid size-9 shrink-0 place-items-center rounded-lg bg-xl-blue-tint text-xl-blue">
                  <Icon name={item.icon} class="size-4" />
                </span>
                <div class="min-w-0">
                  <div class="text-sm font-semibold">{t(`demo.page.member.${item.key}`)}</div>
                  <div class="text-xs text-xl-muted">{t(`demo.page.member.${item.key}.sub`)}</div>
                </div>
              </div>
            )}
          </For>
        </div>
      </section>

      {/* An account of one's own (spec 084). While sign-up is closed the
          server says so, and this shows how to reach the company. */}
      <SignUp legal={props.door.legal} />
      </Show>
      <Show when={place().view !== "home"}>
        <SitePages
          door={props.door}
          place={place()}
          busy={busy()}
          refusal={refusal()}
          onOpen={(kind) => void open(kind)}
        />
      </Show>

      <footer class="border-t border-xl-stroke px-4 py-6 text-center text-xs text-xl-muted">
        <Show when={props.door.legal}>
          {(legal) => (
            <nav class="mb-2 flex flex-wrap justify-center gap-4">
              <a class="hover:text-xl-navy" href={`${legal()}/privacy/`}>{t("demo.legal.privacy")}</a>
              <a class="hover:text-xl-navy" href={`${legal()}/terms/`}>{t("demo.legal.terms")}</a>
              <a class="hover:text-xl-navy" href={`${legal()}/dpa/`}>{t("demo.legal.dpa")}</a>
            </nav>
          )}
        </Show>
        <span>{t("shell.product")}</span>
      </footer>
    </div>
  );
}

/**
 * The product's logo, the one its tab shows: `/favicon.svg`, which holds the
 * light logo and the dark one (docs/brand), and an image follows the page's
 * own `color-scheme`, so the dark theme shows the dark logo. A product served
 * by this client puts its own under the same name; one that serves none is
 * drawn as its mark's letters on its blue, as every product was before.
 */
export function ProductMark(props: { large: boolean }): JSX.Element {
  const [missing, setMissing] = createSignal(false);
  return (
    <Show
      when={!missing()}
      fallback={
        <span
          class={`grid shrink-0 place-items-center bg-xl-blue font-bold text-xl-on-blue ${
            props.large ? "size-10 rounded-xl text-base" : "size-9 rounded-lg text-sm"
          }`}
        >
          {t("shell.product_mark")}
        </span>
      }
    >
      <img
        src="/favicon.svg"
        alt=""
        class={`shrink-0 ${props.large ? "size-10" : "size-9"}`}
        onError={() => setMissing(true)}
      />
    </Show>
  );
}
