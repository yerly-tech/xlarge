// The site's pages (spec 145 E): the catalog, the kinds, the trial, and
// the price list.
//
// Drawn in the front page's look. Names and sentences are the catalog's.
// A kind's apps and its button are the door's. The trial is the sign-up
// form. Prices are the published list (`GET /api/v1/prices`). Amounts are
// minor units there and exclusive of VAT (spec 145, question 6). Nothing
// on this page is a number written by hand.

import { createEffect, createSignal } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { language, t } from "./i18n";
import { Icon } from "./icons";
import { toServer } from "./door";
import { SignUp } from "./signup";
import { countryOf, figure, type PriceLine, type Prices } from "./prices";
import type { Door, FrontOffer } from "./frontpage";

/** The businesses a demo can be made for, each with its picture. */
export const SECTOR_ICONS: Record<string, string> = {
  laboratory: "microscope",
  manufacturing: "layers",
  retail: "package",
  cafe: "star",
  restaurant: "star",
  grocery: "package",
  pharmacy: "droplet",
  hairdresser: "scissors",
  wholesale: "warehouse",
  services: "briefcase",
  field_service: "wrench",
  workshop: "wrench",
  construction: "building",
  consulting: "users",
  software: "cpu",
  general: "house",
};

type Words = { tr: string; en: string; de: string };

type Screen = { label: string; icon?: string | null };

type CatalogApp = {
  key: string;
  category: string;
  icon: string;
  name: Words;
  sentence: Words;
  edition: string;
  screens?: Screen[];
};

type Catalog = {
  categories: { key: string; name: Words }[];
  apps: CatalogApp[];
};

type Refusal = { code: string; params?: Record<string, string> } | null;

export type Place = { view: "home" | "apps" | "app" | "sectors" | "pricing" | "try"; appKey: string };

/** A site page from a path such as `/apps` or `/apps/sales`. Anything else is home. */
function placeOf(path: string): Place {
  const cleaned = path.replace(/\/+$/, "") || "/";
  if (cleaned === "/apps") return { view: "apps", appKey: "" };
  if (cleaned.startsWith("/apps/")) {
    let appKey = "";
    try {
      appKey = decodeURIComponent(cleaned.slice("/apps/".length));
    } catch {
      appKey = "";
    }
    return { view: "app", appKey };
  }
  if (cleaned === "/sectors") return { view: "sectors", appKey: "" };
  if (cleaned === "/pricing") return { view: "pricing", appKey: "" };
  if (cleaned === "/try") return { view: "try", appKey: "" };
  return { view: "home", appKey: "" };
}

/**
 * Which site page this address is.
 *
 * The nav uses a hash (`/#apps`) because the server answers `/` and a path
 * such as `/apps` is not a route it serves. A direct path still opens the
 * same page where a host falls through to the client.
 */
export function readPlace(): Place {
  const hash = window.location.hash.replace(/^#/, "");
  if (hash) {
    const fromHash = placeOf(hash.startsWith("/") ? hash : `/${hash}`);
    if (fromHash.view !== "home") return fromHash;
  }
  return placeOf(window.location.pathname);
}

function words(text: Words): string {
  const chosen = language();
  if (chosen === "en") return text.en;
  if (chosen === "de") return text.de;
  return text.tr;
}

function sectorsOf(door: Door): string[] {
  if (door.sectors?.length) return door.sectors;
  if (door.offers?.length) return door.offers.map((offer) => offer.key);
  return ["laboratory"];
}

function offerOf(door: Door, key: string): FrontOffer | undefined {
  return door.offers?.find((offer) => offer.key === key);
}

/** The first kind the door lists that has this app, so try-it opens a demo
 *  that actually carries it. */
function kindFor(door: Door, appKey: string): string | undefined {
  return sectorsOf(door).find((key) => offerOf(door, key)?.apps.some((app) => app.key === appKey));
}

function useCatalog(): { catalog: () => Catalog | null; failed: () => boolean } {
  const [catalog, setCatalog] = createSignal<Catalog | null>(null);
  const [failed, setFailed] = createSignal(false);
  void fetch(toServer("/api/v1/apps"))
    .then(async (response) => {
      if (!response.ok) {
        setFailed(true);
        return;
      }
      setCatalog((await response.json()) as Catalog);
    })
    .catch(() => setFailed(true));
  return { catalog, failed };
}

export function SitePages(props: {
  door: Door;
  place: Place;
  busy: boolean;
  refusal: Refusal;
  onOpen: (kind: string) => void;
}): JSX.Element {
  return (
    <>
      <Show when={props.place.view === "apps"}>
        <Apps />
      </Show>
      <Show when={props.place.view === "app"}>
        <AppPage door={props.door} appKey={props.place.appKey} busy={props.busy} refusal={props.refusal} onOpen={props.onOpen} />
      </Show>
      <Show when={props.place.view === "sectors"}>
        <Sectors door={props.door} busy={props.busy} refusal={props.refusal} onOpen={props.onOpen} />
      </Show>
      <Show when={props.place.view === "pricing"}>
        <Pricing />
      </Show>
      <Show when={props.place.view === "try"}>
        <Try legal={props.door.legal} />
      </Show>
    </>
  );
}

function Apps(): JSX.Element {
  const { catalog, failed } = useCatalog();
  return (
    <section class="mx-auto max-w-6xl px-4 py-8" aria-labelledby="apps-title">
      <h1 id="apps-title" class="text-2xl font-bold tracking-tight">
        {t("site.nav.apps")}
      </h1>
      <Show when={failed()}>
        <p role="alert" class="mt-4 text-sm text-xl-danger">
          {t("db.unreachable")}
        </p>
      </Show>
      <For each={catalog()?.categories ?? []}>
        {(category) => (
          <div class="mt-8">
            <h2 class="mb-3 text-sm font-semibold">{words(category.name)}</h2>
            <ul class="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
              <For each={catalog()?.apps.filter((app) => app.category === category.key) ?? []}>
                {(app) => (
                  <li>
                    <a href={`/#apps/${app.key}`} class="xl-card flex h-full flex-col gap-2 p-4 text-start">
                      <span class="flex items-center gap-2">
                        <Icon name={app.icon} class="size-4 shrink-0 text-xl-blue" />
                        <span class="min-w-0 flex-1 text-sm font-semibold">{words(app.name)}</span>
                        <Show when={app.edition === "enterprise"}>
                          <span class="xl-badge xl-tone-info shrink-0">{t("plan.name.kurumsal")}</span>
                        </Show>
                      </span>
                      <span class="text-sm text-xl-muted">{words(app.sentence)}</span>
                    </a>
                  </li>
                )}
              </For>
            </ul>
          </div>
        )}
      </For>
    </section>
  );
}

function AppPage(props: {
  door: Door;
  appKey: string;
  busy: boolean;
  refusal: Refusal;
  onOpen: (kind: string) => void;
}): JSX.Element {
  const { catalog, failed } = useCatalog();
  const app = () => catalog()?.apps.find((one) => one.key === props.appKey);
  const kind = () => kindFor(props.door, props.appKey);
  const offer = () => {
    const key = kind();
    return key ? offerOf(props.door, key) : undefined;
  };
  return (
    <article class="mx-auto max-w-6xl px-4 py-8">
      <a href="/#apps" class="text-sm text-xl-muted hover:text-xl-navy">
        {t("site.nav.apps")}
      </a>
      <Show when={failed()}>
        <p role="alert" class="mt-4 text-sm text-xl-danger">
          {t("db.unreachable")}
        </p>
      </Show>
      <Show when={catalog() && !app()}>
        <h1 class="mt-3 text-2xl font-bold tracking-tight">{t("sign_up.no_such_app")}</h1>
      </Show>
      <Show when={app()}>
        {(found) => (
          <>
            <h1 class="mt-3 flex flex-wrap items-center gap-2 text-2xl font-bold tracking-tight">
              <Icon name={found().icon} class="size-6 text-xl-blue" />
              <span>{words(found().name)}</span>
            </h1>
            <Show when={found().edition === "enterprise"}>
              <p class="mt-2">
                <span class="xl-badge xl-tone-info">{t("plan.name.kurumsal")}</span>
              </p>
            </Show>
            <p class="mt-3 max-w-2xl text-sm text-xl-muted">{words(found().sentence)}</p>
            <Show when={(found().screens ?? []).length > 0}>
              <h2 id="screens-title" class="mt-8 text-sm font-semibold">
                {t("site.page.screens")}
              </h2>
              <ul aria-labelledby="screens-title" class="mt-3 grid gap-2 sm:grid-cols-2">
                <For each={found().screens ?? []}>
                  {(screen) => (
                    <li class="flex items-center gap-2.5 rounded-lg bg-xl-field px-3 py-2 text-sm">
                      <Icon name={screen.icon} class="size-4 shrink-0 text-xl-blue" />
                      <span>{t(screen.label)}</span>
                    </li>
                  )}
                </For>
              </ul>
            </Show>
            <Show when={offer()}>
              {(opening) => (
                <div class="mt-8">
                  <button
                    type="button"
                    class="xl-button xl-button-primary w-full justify-center py-3 text-base sm:w-auto sm:px-10"
                    disabled={props.busy}
                    onClick={() => props.onOpen(opening().key)}
                  >
                    {props.busy ? t("demo.page.opening") : t(opening().button)}
                  </button>
                  <Show when={props.refusal}>
                    {(said) => (
                      <p role="alert" class="mt-3 text-sm text-xl-danger">
                        {t(said().code, said().params)}
                      </p>
                    )}
                  </Show>
                </div>
              )}
            </Show>
          </>
        )}
      </Show>
    </article>
  );
}

function Sectors(props: {
  door: Door;
  busy: boolean;
  refusal: Refusal;
  onOpen: (kind: string) => void;
}): JSX.Element {
  return (
    <section class="mx-auto max-w-6xl px-4 py-8" aria-labelledby="sectors-title">
      <h1 id="sectors-title" class="text-2xl font-bold tracking-tight">
        {t("site.nav.sectors")}
      </h1>
      <ul class="mt-6 grid gap-4 lg:grid-cols-2">
        <For each={sectorsOf(props.door)}>
          {(key) => {
            const offer = () => offerOf(props.door, key);
            return (
              <li class="xl-card xl-sector flex flex-col">
                <details class="flex flex-1 flex-col">
                  <summary class="flex cursor-pointer items-center gap-3 px-4 py-3 lg:pointer-events-none">
                    <Icon name={SECTOR_ICONS[key] ?? "circle"} class="size-5 shrink-0 text-xl-blue" />
                    <div class="min-w-0 flex-1">
                      <h2 class="text-sm font-semibold">{t(`demo.sector.${key}`)}</h2>
                      <p class="text-xs text-xl-muted">{t(`demo.sector.${key}.sub`)}</p>
                    </div>
                    <Icon name="chevron-down" class="xl-sector-chevron size-4 shrink-0 text-xl-muted" />
                  </summary>
                  <ul class="grid flex-1 content-start gap-2 border-t border-xl-stroke p-4 sm:grid-cols-2">
                    <For each={offer()?.apps ?? []}>
                      {(app) => (
                        <li class="flex items-center gap-2.5 rounded-lg bg-xl-field px-3 py-2 text-sm">
                          <Icon name={app.icon} class="size-4 shrink-0 text-xl-blue" />
                          <span>{t(app.name)}</span>
                        </li>
                      )}
                    </For>
                  </ul>
                </details>
                <Show when={offer()}>
                  {(opening) => (
                    <div class="border-t border-xl-stroke p-4">
                      <button
                        type="button"
                        class="xl-button xl-button-primary w-full justify-center"
                        disabled={props.busy}
                        onClick={() => props.onOpen(opening().key)}
                      >
                        {props.busy ? t("demo.page.opening") : t(opening().button)}
                      </button>
                    </div>
                  )}
                </Show>
              </li>
            );
          }}
        </For>
      </ul>
      <Show when={props.refusal}>
        {(said) => (
          <p role="alert" class="mt-4 text-sm text-xl-danger">
            {t(said().code, said().params)}
          </p>
        )}
      </Show>
    </section>
  );
}

function usePrices(): { prices: () => Prices | null; failed: () => boolean } {
  const [prices, setPrices] = createSignal<Prices | null>(null);
  const [failed, setFailed] = createSignal(false);
  // Solid 2's effect: what is read, then what is done with it. A language
  // change asks again, and a late answer from the previous one is dropped.
  createEffect(
    () => countryOf(language()),
    (country) => {
      let live = true;
      void fetch(toServer(`/api/v1/prices?country=${encodeURIComponent(country)}`))
        .then(async (response) => {
          if (!live) return;
          if (!response.ok) {
            setFailed(true);
            setPrices(null);
            return;
          }
          setFailed(false);
          setPrices((await response.json()) as Prices);
        })
        .catch(() => {
          if (!live) return;
          setFailed(true);
          setPrices(null);
        });
      return () => {
        live = false;
      };
    },
  );
  return { prices, failed };
}

function lineOf(
  catalog: Catalog | null,
  line: PriceLine,
): { name: string; icon: string; enterprise: boolean } {
  if (line.bundle) {
    return { name: t(`workspace.bundle.${line.bundle}`), icon: "microscope", enterprise: true };
  }
  const app = line.app ? catalog?.apps.find((one) => one.key === line.app) : undefined;
  if (!app) return { name: "", icon: "circle", enterprise: false };
  return { name: words(app.name), icon: app.icon, enterprise: app.edition === "enterprise" };
}

function Pricing(): JSX.Element {
  const { catalog, failed: catalogFailed } = useCatalog();
  const { prices, failed } = usePrices();
  const currency = () => prices()?.currency ?? "";
  return (
    <section class="mx-auto max-w-6xl px-4 py-8" aria-labelledby="pricing-title">
      <h1 id="pricing-title" class="text-2xl font-bold tracking-tight">
        {t("site.nav.pricing")}
      </h1>
      <p class="mt-3 max-w-2xl text-sm text-xl-muted">{t("site.price.lead")}</p>
      <Show when={failed() || catalogFailed()}>
        <p role="alert" class="mt-4 text-sm text-xl-danger">
          {t("db.unreachable")}
        </p>
      </Show>
      <Show when={prices()?.list}>
        {(list) => (
          <>
            <ul class="mt-8 grid gap-3 sm:grid-cols-3">
              <li class="xl-card p-4">
                <p class="text-sm font-semibold tabular-nums">
                  {figure(list().cap, currency())}{" "}
                  <span class="font-normal text-xl-muted">{t("site.price.vat")}</span>
                </p>
                <p class="mt-1 text-xs text-xl-muted">{t("site.price.cap")}</p>
              </li>
              <li class="xl-card p-4">
                <p class="text-sm font-semibold tabular-nums">
                  {figure(list().quarter, currency())}{" "}
                  <span class="font-normal text-xl-muted">{t("site.price.vat")}</span>
                </p>
                <p class="mt-1 text-xs text-xl-muted">{t("site.price.quarter")}</p>
              </li>
              <li class="xl-card p-4">
                <p class="text-sm font-semibold tabular-nums">
                  {figure(list().year, currency())}{" "}
                  <span class="font-normal text-xl-muted">{t("site.price.vat")}</span>
                </p>
                <p class="mt-1 text-xs text-xl-muted">{t("site.price.year")}</p>
              </li>
            </ul>
            <ul class="mt-6 grid gap-2" aria-label={t("site.nav.pricing")}>
              <For each={list().lines}>
                {(line) => {
                  const named = () => lineOf(catalog(), line);
                  return (
                    <li class="xl-card flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1 px-4 py-3">
                      <span class="flex min-w-0 flex-1 items-center gap-2">
                        <Icon name={named().icon} class="size-4 shrink-0 text-xl-blue" />
                        <span class="min-w-0">
                          <span class="text-sm font-semibold">{named().name}</span>
                          <Show when={named().enterprise}>
                            <span class="xl-badge xl-tone-info ms-2 shrink-0">{t("plan.name.kurumsal")}</span>
                          </Show>
                          <Show when={line.outsideCap}>
                            <span class="mt-0.5 block text-xs text-xl-muted">{t("site.price.outside")}</span>
                          </Show>
                        </span>
                      </span>
                      <span class="shrink-0 whitespace-nowrap text-sm font-semibold tabular-nums">
                        {figure(line.amount, currency())}{" "}
                        <span class="font-normal text-xl-muted">{t("site.price.vat")}</span>
                        <span class="ms-2 text-xs font-normal text-xl-muted">{t("site.price.a_month")}</span>
                      </span>
                    </li>
                  );
                }}
              </For>
            </ul>
          </>
        )}
      </Show>
      <h2 class="mt-10 text-sm font-semibold">{t("site.price.faq")}</h2>
      <div class="mt-3 grid gap-3 sm:grid-cols-3">
        <div class="xl-card p-4">
          <h3 class="text-sm font-semibold">{t("site.price.free.title")}</h3>
          <p class="mt-1 text-xs text-xl-muted">{t("site.price.free.body")}</p>
        </div>
        <div class="xl-card p-4">
          <h3 class="text-sm font-semibold">{t("site.price.day.title")}</h3>
          <p class="mt-1 text-xs text-xl-muted">{t("site.price.day.body")}</p>
        </div>
        <div class="xl-card p-4">
          <h3 class="text-sm font-semibold">{t("site.price.host.title")}</h3>
          <p class="mt-1 text-xs text-xl-muted">{t("site.price.host.body")}</p>
        </div>
      </div>
      <p class="mt-8 text-center">
        <a href="/#try" class="xl-button xl-button-primary px-10 py-3 text-base">
          {t("site.nav.try")}
        </a>
      </p>
    </section>
  );
}

function Try(props: { legal?: string | null }): JSX.Element {
  return (
    <section class="mx-auto max-w-6xl px-4 pt-8" aria-labelledby="try-title">
      <h1 id="try-title" class="text-center text-2xl font-bold tracking-tight">
        {t("site.nav.try")}
      </h1>
      <div class="mt-6">
        <SignUp whenClosed legal={props.legal} />
      </div>
    </section>
  );
}
