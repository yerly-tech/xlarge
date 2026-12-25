// The corner and Settings (spec 152, spec 213 1C).
//
// On the sign-in door: one language button and the theme button, in the top
// right, and Settings beside them. The language button shows the code a tap
// will switch to, and one tap swaps the pair this browser remembers. It does
// not open a list, so the corner does not grow when more languages exist.
//
// Signed in, the bar has neither button: Settings is opened from the person's
// menu (shell/topbar.tsx), and holds the language, the appearance and the
// density. Choosing a language there makes it the one being read, and the
// door's button keeps the one before.

import { createEffect, createMemo, createSignal } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { density, setDensity, type Density } from "./density";
import { language, other, t } from "./i18n";
import { languages } from "./languages";
import { Icon } from "./icons";
import { nextTheme, setTheme, theme, type Theme } from "./theme";

const THEMES: Theme[] = ["system", "light", "dark"];
const DENSITIES: Density[] = ["comfortable", "compact"];

/** From this many languages on, the list has a search box (spec 210 brings
 *  sixty). Three need none. */
const SEARCH_FROM = 8;

/**
 * Close on Escape and on a press outside `root`, while `open` says so;
 * `close` is told which, so Escape can hand the focus back.
 * Solid 2: what is read, then what is done with it. The function this returns
 * runs when the thing closes or leaves, which is how the listeners go.
 */
export function closeWhenAway(
  open: () => boolean,
  close: (byKey: boolean) => void,
  root: () => HTMLElement | undefined,
): void {
  createEffect(
    () => open(),
    (isOpen) => {
      if (!isOpen) return;
      const onKey = (event: KeyboardEvent) => {
        if (event.key === "Escape") close(true);
      };
      const away = (event: PointerEvent) => {
        const target = event.target;
        if (target instanceof Node && root()?.contains(target)) return;
        close(false);
      };
      document.addEventListener("keydown", onKey);
      document.addEventListener("pointerdown", away);
      return () => {
        document.removeEventListener("keydown", onKey);
        document.removeEventListener("pointerdown", away);
      };
    },
  );
}

/** A small drawing of a page in one theme, so the choice is seen before it
 *  is made; following the computer is half of each. */
function ThemePicture(props: { name: Theme }): JSX.Element {
  // The light page drawn in light tokens in a light theme, and in the light
  // ones the dark theme has (its text colours) in a dark one; the dark page
  // the other way round. Decoration only: the button says the name.
  const light = () => (
    <span class="flex h-full w-full gap-1 bg-xl-bg p-1 dark:bg-xl-muted">
      <span class="w-2 rounded-sm bg-xl-rail" />
      <span class="flex flex-1 flex-col gap-1 rounded-sm bg-xl-card p-1 dark:bg-xl-navy">
        <span class="h-1 w-3/4 rounded-full bg-xl-navy dark:bg-xl-on-blue" />
        <span class="h-1 w-1/2 rounded-full bg-xl-muted dark:bg-xl-faint" />
        <span class="mt-auto h-1.5 w-1/3 rounded-sm bg-xl-blue" />
      </span>
    </span>
  );
  const dark = () => (
    <span class="flex h-full w-full gap-1 bg-xl-navy p-1 dark:bg-xl-bg">
      <span class="w-2 rounded-sm bg-xl-rail-active dark:bg-xl-rail" />
      <span class="flex flex-1 flex-col gap-1 rounded-sm bg-xl-rail-active p-1 dark:bg-xl-card">
        <span class="h-1 w-3/4 rounded-full bg-xl-rail-text dark:bg-xl-navy" />
        <span class="h-1 w-1/2 rounded-full bg-xl-rail-muted dark:bg-xl-muted" />
        <span class="mt-auto h-1.5 w-1/3 rounded-sm bg-xl-blue" />
      </span>
    </span>
  );
  return (
    <span aria-hidden="true" class="relative block h-12 w-full overflow-hidden rounded-md border border-xl-stroke">
      <Show when={props.name === "system"} fallback={props.name === "dark" ? dark() : light()}>
        <span class="absolute inset-0 [clip-path:polygon(0_0,100%_0,0_100%)]">{light()}</span>
        <span class="absolute inset-0 [clip-path:polygon(100%_0,100%_100%,0_100%)]">{dark()}</span>
      </Show>
    </span>
  );
}

/** A heading inside Settings. */
function Heading(props: { id: string; children: JSX.Element }): JSX.Element {
  return (
    <h2 id={props.id} class="px-1 pb-1.5 text-xs font-semibold tracking-wide text-xl-muted uppercase">
      {props.children}
    </h2>
  );
}

/**
 * Settings: Language, Appearance and Density, each under its heading.
 * `onLanguage` is called with a language other than the one being read;
 * choosing one closes the panel, because the whole page is about to be read
 * again. Appearance and density change at once and leave it open.
 */
export function SettingsPanel(props: {
  onLanguage: (chosen: string) => void;
  onClose: () => void;
  /** Where the panel hangs: under the corner, or under the person's menu. */
  class?: string;
  /** Take the focus once drawn, at the language being read: opened from a
   *  menu, whose item is gone, the focus has nowhere else to be. */
  autofocus?: boolean;
}): JSX.Element {
  const [query, setQuery] = createSignal("");
  const focusIn = (panel: HTMLDivElement) => {
    if (!props.autofocus) return;
    requestAnimationFrame(() =>
      (panel.querySelector<HTMLElement>('[aria-current="true"]') ?? panel.querySelector<HTMLElement>("button"))?.focus(),
    );
  };
  const listed = createMemo(() => {
    const wanted = query().trim().toLocaleLowerCase(language());
    if (!wanted) return [...languages];
    return languages.filter(
      ({ tag, endonym }) => tag.toLowerCase().includes(wanted) || endonym.toLocaleLowerCase(language()).includes(wanted),
    );
  });

  function choose(chosen: string): void {
    props.onClose();
    if (chosen !== language()) props.onLanguage(chosen);
  }

  const option = (current: boolean) =>
    `w-full cursor-pointer rounded-lg border text-start text-sm text-xl-navy hover:bg-xl-field ${
      current ? "border-xl-blue bg-xl-blue-tint font-semibold" : "border-transparent"
    }`;

  return (
    <div
      ref={focusIn}
      role="dialog"
      aria-label={t("shell.settings")}
      class={`z-50 flex max-h-[min(36rem,calc(100dvh-5rem))] w-[min(22rem,calc(100vw-1.5rem))] flex-col gap-4 overflow-y-auto rounded-xl border border-xl-stroke bg-xl-card p-3 text-start shadow-lg ${props.class ?? ""}`}
    >
      <section aria-labelledby="xl-settings-language">
        <Heading id="xl-settings-language">{t("shell.language")}</Heading>
        <Show when={languages.length >= SEARCH_FROM}>
          <input
            type="search"
            class="xl-input mb-1.5"
            aria-label={t("shell.language.search")}
            placeholder={t("shell.language.search")}
            value={query()}
            onInput={(event) => setQuery(event.currentTarget.value)}
          />
        </Show>
        <ul aria-label={t("shell.language")} class="flex max-h-48 flex-col gap-0.5 overflow-y-auto">
          <For each={listed()}>
            {({ tag: code, endonym }) => (
              <li>
                <button
                  type="button"
                  lang={code}
                  data-language={code}
                  class={`${option(language() === code)} flex items-center gap-2 px-2.5 py-1.5`}
                  aria-current={language() === code ? "true" : undefined}
                  onClick={() => choose(code)}
                >
                  <span class="min-w-0 flex-1 break-words">{endonym}</span>
                  <span class="shrink-0 text-xs font-semibold text-xl-muted uppercase">{code}</span>
                  <Show when={language() === code}>
                    <Icon name="check" class="size-4 shrink-0 text-xl-blue" />
                  </Show>
                </button>
              </li>
            )}
          </For>
        </ul>
      </section>

      <section aria-labelledby="xl-settings-theme">
        <Heading id="xl-settings-theme">{t("shell.theme")}</Heading>
        <ul aria-label={t("shell.theme")} class="grid grid-cols-3 gap-2">
          <For each={THEMES}>
            {(name) => (
              <li>
                <button
                  type="button"
                  class={`${option(theme() === name)} flex h-full flex-col gap-1.5 p-1.5 text-xs`}
                  aria-current={theme() === name ? "true" : undefined}
                  onClick={() => setTheme(name)}
                >
                  <ThemePicture name={name} />
                  <span class="break-words hyphens-auto">{t(`shell.theme.${name}`)}</span>
                </button>
              </li>
            )}
          </For>
        </ul>
      </section>

      <section aria-labelledby="xl-settings-density">
        <Heading id="xl-settings-density">{t("shell.density")}</Heading>
        <ul aria-label={t("shell.density")} class="grid grid-cols-2 gap-2">
          <For each={DENSITIES}>
            {(name) => (
              <li>
                <button
                  type="button"
                  class={`${option(density() === name)} flex h-full flex-col gap-1.5 p-2 text-xs`}
                  aria-current={density() === name ? "true" : undefined}
                  onClick={() => setDensity(name)}
                >
                  <span aria-hidden="true" class={`flex flex-col ${name === "compact" ? "gap-0.5" : "gap-1.5"}`}>
                    <span class="h-1 rounded-full bg-xl-muted" />
                    <span class="h-1 rounded-full bg-xl-muted" />
                    <span class="h-1 rounded-full bg-xl-muted" />
                  </span>
                  <span class="break-words">{t(`shell.density.${name}`)}</span>
                </button>
              </li>
            )}
          </For>
        </ul>
        <p class="mt-1.5 px-1 text-xs text-xl-muted">{t("shell.density.phone")}</p>
      </section>
    </div>
  );
}

/** The corner of the sign-in door and the front page: the theme, the other
 *  language and Settings. */
export function Corner(props: {
  onLanguage: (chosen: string) => void;
  /** Over the page, for the sign-in door, which keeps its card and has no bar. */
  float?: boolean;
}): JSX.Element {
  const [open, setOpen] = createSignal(false);
  let root: HTMLDivElement | undefined;
  closeWhenAway(open, () => setOpen(false), () => root);

  return (
    <div
      ref={root}
      class={
        props.float
          ? "fixed top-[calc(0.75rem_+_env(safe-area-inset-top,0px))] end-[calc(0.75rem_+_env(safe-area-inset-right,0px))] z-40 flex items-center gap-1"
          : "relative flex shrink-0 items-center gap-1"
      }
    >
      <button
        type="button"
        class="xl-icon-button"
        aria-label={`${t("shell.theme")}: ${t(`shell.theme.${theme()}`)}`}
        title={`${t("shell.theme")}: ${t(`shell.theme.${theme()}`)}`}
        onClick={nextTheme}
      >
        <Icon name={theme() === "dark" ? "moon" : theme() === "light" ? "sun" : "monitor"} />
      </button>
      <button
        type="button"
        class="h-9 min-w-9 cursor-pointer rounded-lg border border-xl-stroke bg-xl-card px-2 text-xs font-semibold text-xl-muted uppercase"
        aria-label={t("shell.language.other", { code: other().toLocaleUpperCase(language()) })}
        onClick={() => {
          setOpen(false);
          if (other() !== language()) props.onLanguage(other());
        }}
      >
        {other()}
      </button>
      <button
        type="button"
        class="xl-icon-button"
        aria-expanded={open() ? "true" : "false"}
        aria-haspopup="dialog"
        aria-label={t("shell.settings")}
        title={t("shell.settings")}
        onClick={() => setOpen(!open())}
      >
        <Icon name="settings" />
      </button>
      <Show when={open()}>
        <SettingsPanel
          onLanguage={props.onLanguage}
          onClose={() => setOpen(false)}
          class="absolute top-full end-0 mt-1"
        />
      </Show>
    </div>
  );
}
