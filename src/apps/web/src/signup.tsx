// Starting free with an email address (spec 084): the front page's form for
// the hosted service. Asked first whether the server takes sign-ups at all
// (`GET /api/v1/sign-up`, `sign_up.rs`). One that does not answers 200 with
// `closed: true` and the page shows how to reach the company instead of the
// form. Sign-up stays closed until the operator sets the terms. An email
// address, the company, the workspace's address and, if the person likes, its
// kind of business; the terms and the privacy notice accepted by their
// version; a code to the address; and, when it comes back, the new workspace
// opens at its own address already signed in, the session after `#` as the
// demo's laboratory opens.

import { createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { refusalText, language, t } from "./i18n";
import { toServer } from "./door";
import { countryOf, figure, pickedLine, type Prices } from "./prices";

/** What the server says the form needs. */
type About = {
  terms: string;
  legal: string;
  domain: string;
  kinds: string[];
  full: boolean;
  minutes: number;
  plans?: boolean;
  appLimit?: number;
  kindApps?: Record<string, string[]>;
  apps?: { key: string; edition: string; name?: Words }[];
};

/** The catalog's name in the language the page is showing. */
type Words = { tr: string; en: string; de: string };

function words(text: Words | undefined): string {
  if (!text) return "";
  const chosen = language();
  if (chosen === "en") return text.en;
  if (chosen === "de") return text.de;
  return text.tr;
}

type Said = { code: string; params?: Record<string, string> };

/** A workspace's address from a company's name: what the person may change. */
export function addressFrom(company: string): string {
  return company
    .toLocaleLowerCase("tr")
    .normalize("NFD")
    .replace(/[̀-ͯ]/g, "")
    // turkish-on-purpose: the dotless i, which has no letter to fall back to.
    .replace(/ı/g, "i")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .replace(/^[0-9-]+/, "")
    .slice(0, 30)
    .replace(/-+$/, "");
}

/** What `GET /api/v1/sign-up` says when the operator has not opened sign-up. */
type Shut = { closed: true };

function isOpen(body: About | Shut): body is About {
  return !("closed" in body && body.closed === true);
}

async function readAbout(): Promise<About | Shut | null> {
  try {
    const response = await fetch(toServer("/api/v1/sign-up"));
    if (!response.ok) return null;
    const body = (await response.json()) as About | Shut;
    if (body && typeof body === "object" && "closed" in body && body.closed === true) return { closed: true };
    return body;
  } catch {
    return null;
  }
}

/**
 * The company's contact page, on the same site as the legal pages the
 * operator named. That site keeps how to reach the company at `/iletisim/`.
 */
export function companyContact(legal: string | null | undefined): string | null {
  if (!legal) return null;
  try {
    return new URL("/iletisim/", new URL(legal).origin).href;
  } catch {
    return null;
  }
}

export function SignUp(props: { whenClosed?: boolean; legal?: string | null }): JSX.Element {
  // Undefined until the server has answered, so a closed door is not drawn
  // for the moment before the answer arrives.
  const [about, setAbout] = createSignal<About | Shut | null | undefined>(undefined);
  void readAbout().then((found) => setAbout(found));
  const open = (): About | undefined => {
    const body = about();
    return body && isOpen(body) ? body : undefined;
  };
  const shut = () => {
    const body = about();
    if (body === undefined) return false;
    if (body === null) return props.whenClosed === true;
    return !isOpen(body);
  };
  return (
    <Show when={about() !== undefined}>
      <Show when={open()} fallback={<Show when={shut()}><Closed contact={companyContact(props.legal)} /></Show>}>
        {(found) => <Form about={found()} />}
      </Show>
    </Show>
  );
}

function Closed(props: { contact: string | null }): JSX.Element {
  return (
    <section class="mx-auto max-w-6xl px-4 pb-12" aria-labelledby="sign-up-title">
      <div class="xl-card mx-auto flex max-w-2xl flex-col gap-4 p-5 sm:p-6">
        <div>
          <h2 id="sign-up-title" class="text-base font-semibold">
            {t("sign_up.page.title")}
          </h2>
          <p class="mt-1 text-sm text-xl-muted">{t("sign_up.page.lead")}</p>
        </div>
        <p role="status" class="text-sm text-xl-muted">
          {t("sign_up.not_here")}
        </p>
        <Show when={props.contact}>
          {(href) => (
            <p>
              <a class="text-sm font-medium text-xl-blue underline" href={href()}>
                {t("sign_up.contact")}
              </a>
            </p>
          )}
        </Show>
      </div>
    </section>
  );
}

function Form(props: { about: About }): JSX.Element {
  const [email, setEmail] = createSignal("");
  const [name, setName] = createSignal("");
  const [company, setCompany] = createSignal("");
  const [workspace, setWorkspace] = createSignal("");
  // Until the person writes an address of their own, it follows the company.
  const [ownAddress, setOwnAddress] = createSignal(false);
  const [kind, setKind] = createSignal("");
  const [taxNumber, setTaxNumber] = createSignal("");
  const [country, setCountry] = createSignal("tr");
  const [apps, setApps] = createSignal<string[]>([]);
  const [accepted, setAccepted] = createSignal(false);
  const [code, setCode] = createSignal("");
  const [sent, setSent] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [said, setSaid] = createSignal<Said | null>(null);
  const [noTrial, setNoTrial] = createSignal(false);
  let left = false;
  onCleanup(() => { left = true; });
  // The published list, in the language's currency. A late answer from the
  // previous ticks is dropped. The code request sends the keys, never a price.
  type Selection = { country: string; apps: string };
  const selection = createMemo<Selection | null>(() =>
    props.about.plans ? { country: countryOf(language()), apps: apps().join(",") } : null,
  );
  const [prices, setPrices] = createSignal<{ for: Selection; body: Prices } | null>(null);
  createEffect(selection, (chosen) => {
    if (!chosen) return;
    const controller = new AbortController();
    const { signal } = controller;
    void fetch(toServer(`/api/v1/prices?${new URLSearchParams(chosen)}`), { signal })
      .then(async (response) => {
        const body: Prices | null = response.ok ? await response.json() : null;
        if (!signal.aborted) setPrices(body ? { for: chosen, body } : null);
      })
      .catch(() => {
        if (!signal.aborted) setPrices(null);
      });
    return () => controller.abort();
  });
  const published = createMemo(() => {
    const result = prices();
    const chosen = selection();
    if (!result?.body.list || result.for.country !== chosen?.country) return;
    // The trial currency still applies while a different set of apps is priced.
    return result.for === chosen ? result.body : { ...result.body, picked: undefined };
  });

  async function send(url: string, body: unknown): Promise<Record<string, unknown> | null> {
    setBusy(true);
    setSaid(null);
    try {
      const response = await fetch(url, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(body),
      });
      const answer = (await response.json()) as Record<string, unknown>;
      if (!response.ok) {
        if (answer.code === "sign_up.no_trial") setNoTrial(true);
        else setSaid(answer as unknown as Said);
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
    const address = email();
    const answer = await send(toServer("/api/v1/sign-up/code"), {
      email: address,
      name: name(),
      company: company(),
      workspace: workspace(),
      kind: kind() || null,
      country: country(),
      taxNumber: taxNumber().trim(),
      acceptNoTrial: noTrial(),
      terms: accepted() ? props.about.terms : "",
      // The keys only. A month, a currency or a list version is the published
      // list's, and a price on this request is ignored.
      ...(props.about.plans ? { apps: apps(), language: language() } : {}),
    });
    if (answer) {
      if (!left && address === email()) setSent(true);
      setSaid({ code: "sign_up.page.sent", params: { email: address, minutes: String(answer.minutes ?? "") } });
    }
  }

  async function open(): Promise<void> {
    const answer = await send(toServer("/api/v1/sign-up"), { email: email(), code: code() });
    if (!left && answer && typeof answer.host === "string" && typeof answer.session === "string") {
      setSaid({ code: "sign_up.page.opening" });
      const port = window.location.port ? `:${window.location.port}` : "";
      window.location.assign(`${window.location.protocol}//${answer.host}${port}/#session=${answer.session}`);
    }
  }

  return (
    <section class="mx-auto max-w-6xl px-4 pb-12" aria-labelledby="sign-up-title">
      <div class="xl-card mx-auto flex max-w-2xl flex-col gap-4 p-5 sm:p-6">
        <div>
          <h2 id="sign-up-title" class="text-base font-semibold">
            {t("sign_up.page.title")}
          </h2>
          <p class="mt-1 text-sm text-xl-muted">{t("sign_up.page.lead")}</p>
        </div>
        <Show
          when={!props.about.full}
          fallback={
            <p role="status" class="text-sm text-xl-muted">
              {t("sign_up.day_full")}
            </p>
          }
        >
          <Show
            when={sent()}
            fallback={
              <form
                class="grid min-w-0 gap-3 sm:grid-cols-2"
                onInput={() => setNoTrial(false)}
                novalidate
                onSubmit={(event) => {
                  event.preventDefault();
                  void askForCode();
                }}
              >
                <label class="flex flex-col gap-1 text-sm sm:col-span-2">
                  <span class="text-xl-muted">{t("sign_up.field.email")}</span>
                  <input
                    type="email"
                    name="email"
                    autocomplete="email"
                    class="xl-input"
                    value={email()}
                    onInput={(event) => setEmail(event.currentTarget.value)}
                  />
                </label>
                <label class="flex flex-col gap-1 text-sm">
                  <span class="text-xl-muted">{t("sign_up.field.name")}</span>
                  <input
                    type="text"
                    name="name"
                    autocomplete="name"
                    class="xl-input"
                    value={name()}
                    onInput={(event) => setName(event.currentTarget.value)}
                  />
                </label>
                <label class="flex flex-col gap-1 text-sm">
                  <span class="text-xl-muted">{t("sign_up.field.company")}</span>
                  <input
                    type="text"
                    name="organization"
                    autocomplete="organization"
                    class="xl-input"
                    value={company()}
                    onInput={(event) => {
                      setCompany(event.currentTarget.value);
                      if (!ownAddress()) setWorkspace(addressFrom(event.currentTarget.value));
                    }}
                  />
                </label>
                <label class="flex flex-col gap-1 text-sm sm:col-span-2">
                  <span class="text-xl-muted">{t("sign_up.field.workspace")}</span>
                  <div class="flex min-w-0 items-center gap-1.5">
                    <input
                      type="text"
                      name="workspace"
                      autocomplete="off"
                      autocapitalize="off"
                      spellcheck={false}
                      class="xl-input min-w-0 flex-1"
                      value={workspace()}
                      onInput={(event) => {
                        setOwnAddress(true);
                        setWorkspace(event.currentTarget.value.toLowerCase());
                      }}
                    />
                    <span class="shrink-0 text-sm text-xl-muted">.{props.about.domain}</span>
                  </div>
                </label>
                <label class="flex min-w-0 flex-col gap-1 text-sm">
                  <span class="text-xl-muted">{t("sign_up.field.country")}</span>
                  <select
                    class="xl-input"
                    name="country"
                    value={country()}
                    onChange={(event) => setCountry(event.currentTarget.value)}
                  >
                    <option value="tr">{t("sign_up.country.tr")}</option>
                    <option value="other">{t("sign_up.country.other")}</option>
                  </select>
                </label>
                <label class="flex min-w-0 flex-col gap-1 text-sm">
                  <span class="text-xl-muted">{country() === "tr" ? t("sign_up.field.tax") : t("sign_up.field.vat")}</span>
                  <input
                    class="xl-input min-w-0"
                    name="taxNumber"
                    required
                    autocomplete="off"
                    inputmode={country() === "tr" ? "numeric" : "text"}
                    value={taxNumber()}
                    onInput={(event) => setTaxNumber(event.currentTarget.value)}
                  />
                </label>
                <label class="flex flex-col gap-1 text-sm sm:col-span-2">
                  <span class="text-xl-muted">{t("sign_up.field.kind")}</span>
                  <select
                    class="xl-input"
                    value={kind()}
                    onChange={(event) => {
                      const value = event.currentTarget.value;
                      setKind(value);
                      if (props.about.plans) setApps(props.about.kindApps?.[value] ?? []);
                    }}
                  >
                    <option value="">{t("sign_up.kind.none")}</option>
                    <For each={props.about.kinds}>
                      {(key) => <option value={key}>{t(`workspace.kind.${key}`)}</option>}
                    </For>
                  </select>
                </label>
                <Show when={props.about.plans}>
                  <fieldset class="grid gap-2 text-sm sm:col-span-2">
                    <legend class="text-xl-muted">{t("sign_up.text.apps")}</legend>
                    <For each={props.about.apps ?? []}>
                      {(app) => (
                        <div class="flex min-w-0 flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
                          <label class="flex min-w-0 items-center gap-2">
                            <input
                              type="checkbox"
                              name="apps"
                              value={app.key}
                              checked={apps().includes(app.key)}
                              onChange={(event) => {
                                const current = apps();
                                if (current.includes(app.key)) {
                                  setApps(current.filter((key) => key !== app.key));
                                  return;
                                }
                                const limit = props.about.appLimit ?? 10;
                                if (current.length >= limit) {
                                  // The box paints itself ticked before this runs, and
                                  // nothing else changes, so it would stay ticked.
                                  event.currentTarget.checked = false;
                                  setSaid({ code: "sign_up.too_many_apps" });
                                  return;
                                }
                                setApps([...current, app.key]);
                              }}
                            />
                            <span>{words(app.name)}</span>
                          </label>
                          <Show when={apps().includes(app.key) ? pickedLine(published() ?? null, app.key) : undefined}>
                            {(line) => (
                              <span class="shrink-0 whitespace-nowrap text-sm font-semibold tabular-nums">
                                {figure(line().amount, published()?.currency ?? "")}{" "}
                                <span class="font-normal text-xl-muted">{t("site.price.vat")}</span>
                                <span class="ms-2 text-xs font-normal text-xl-muted">{t("site.price.a_month")}</span>
                              </span>
                            )}
                          </Show>
                        </div>
                      )}
                    </For>
                    <Show when={apps().length > 0 ? published()?.picked : undefined}>
                      {(picked) => (
                        <p class="text-sm font-semibold tabular-nums">
                          {figure(picked().month, published()?.currency ?? "")}{" "}
                          <span class="font-normal text-xl-muted">{t("site.price.vat")}</span>
                          <span class="ms-2 text-xs font-normal text-xl-muted">{t("sign_up.price.set")}</span>
                        </p>
                      )}
                    </Show>
                    <Show when={published()}>
                      {(body) => (
                        <p class="text-sm text-xl-muted">
                          <span class="font-semibold tabular-nums">{figure(0, body().currency)}</span>{" "}
                          {t("sign_up.price.trial")}
                        </p>
                      )}
                    </Show>
                  </fieldset>
                </Show>
                <label class="flex items-start gap-2 text-sm text-xl-muted sm:col-span-2">
                  <input
                    type="checkbox"
                    name="terms"
                    class="mt-0.5"
                    checked={accepted()}
                    onChange={(event) => setAccepted(event.currentTarget.checked)}
                  />
                  <span>
                    {t("sign_up.field.terms")}{" "}
                    <a class="underline" href={`${props.about.legal}/terms/`} target="_blank" rel="noopener">
                      {t("demo.legal.terms")}
                    </a>
                    {" · "}
                    <a class="underline" href={`${props.about.legal}/privacy/`} target="_blank" rel="noopener">
                      {t("demo.legal.privacy")}
                    </a>
                  </span>
                </label>
                <Show when={noTrial()}>
                  <div role="alert" class="text-sm sm:col-span-2">
                    <p>{t("sign_up.no_trial")}</p>
                    <a class="text-xl-blue underline" href={companyContact(props.about.legal) ?? props.about.legal}>
                      {t("sign_up.contact")}
                    </a>
                  </div>
                </Show>
                <div class="flex flex-wrap items-center gap-3 sm:col-span-2">
                  <button
                    type="submit"
                    class="xl-button xl-button-primary max-w-full whitespace-normal justify-center sm:justify-self-start"
                    disabled={busy()}
                  >
                    {noTrial() ? t("sign_up.action.continue") : t("sign_up.action.code")}
                  </button>
                  <Show when={props.about.legal}>
                    <a
                      class="basis-full text-sm text-xl-muted underline"
                      href={`${props.about.legal}/privacy/`}
                      target="_blank"
                      rel="noopener"
                      aria-label={`${t("sign_up.action.code")} — ${t("demo.legal.privacy")}`}
                    >
                      {t("demo.legal.privacy")}
                    </a>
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
                void open();
              }}
            >
              <label class="flex flex-col gap-1 text-sm">
                <span class="text-xl-muted">{t("sign_up.field.code")}</span>
                <input
                  type="text"
                  name="code"
                  inputmode="numeric"
                  autocomplete="one-time-code"
                  class="xl-input"
                  value={code()}
                  onInput={(event) => setCode(event.currentTarget.value)}
                />
              </label>
              <div class="flex flex-wrap gap-2">
                <button type="submit" class="xl-button xl-button-primary" disabled={busy()}>
                  {t("sign_up.action.open")}
                </button>
                <button
                  type="button"
                  class="xl-button"
                  disabled={busy()}
                  onClick={() => {
                    setSent(false);
                  setNoTrial(false);
                    setCode("");
                    setSaid(null);
                  }}
                >
                  {t("sign_up.action.back")}
                </button>
              </div>
            </form>
          </Show>
          <Show when={said()}>
            {(message) => (
              <p
                role={message().code.startsWith("sign_up.page.") ? "status" : "alert"}
                class={`text-sm ${message().code.startsWith("sign_up.page.") ? "text-xl-muted" : "text-xl-danger"}`}
              >
                {refusalText(message().code, message().params)}
              </p>
            )}
          </Show>
        </Show>
      </div>
    </section>
  );
}
