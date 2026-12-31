// The menu beside the screen (spec 007, spec 153, spec 213).
//
// From 1024 px a navy rail holds the workspace's logo and the groups the server
// sent, each drawn as its first screen's icon in the group's colour; the open
// group's screens are in a panel beside it, with a search box over them and the
// switch between the short and the long menu under them. At 1280 px and wider
// the panel stays beside the rail unless the person folds it, which this
// browser remembers; narrower, or folded, the panel opens over the page and
// closes when a screen is chosen, on Escape or on a press beside it. Under
// 1024 px the menu is the drawer it always was.
//
// No group and no module is named here: the groups, their order, colours and
// icons are the server's, as the screens are.

import { createEffect, createMemo, createSignal, onCleanup, untrack } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { ProductMark } from "../frontpage";
import { language, t } from "../i18n";
import { Icon } from "../icons";
import { Badge } from "../components/badge";
import { ACCENT, accentOf } from "../look";
import { favourites, folded, panelFolded, toggleFavourite, toggleFolded, togglePanel } from "../menu";
import { headers } from "../session";
import { toServer } from "../door";
import { menuMode, rememberMode, workspace, type NavEntry, type Workspace } from "../workspace";

/** The favourites' group, which is this client's and not the server's. */
const FAVOURITES = "favourites";

/** The short list's place on the rail in the simple menu, also this client's. */
const SUGGESTED = "suggested";

/** How many of a person's own most-opened screens the short list adds. */
const MOST_OPENED = 5;

/** From this width the panel stays beside the rail. */
const DOCKED = "(min-width: 1280px)";

/** One place on the rail: a group, the favourites, or the short list. */
type Place = { key: string; label: string; icon: string; chip: string };

function bareScreen(screen: string): string {
  return screen.startsWith("screen:") ? screen.slice("screen:".length) : screen;
}

/** Whether the window is wide enough for the panel to stay beside the rail. */
function createDockable(): () => boolean {
  const query = window.matchMedia(DOCKED);
  const [wide, setWide] = createSignal(query.matches);
  const changed = () => setWide(query.matches);
  query.addEventListener("change", changed);
  onCleanup(() => query.removeEventListener("change", changed));
  return wide;
}

/**
 * The whole menu: the rail and its panel on a wide screen, and on a narrow one
 * a drawer over the page that the top bar's button opens.
 */
export function Sidebar(props: {
  here: Workspace;
  /** The screen on display, as a menu entry. */
  current: string | null;
  /** The last completed navigation, excluding the automatic landing screen. */
  navigation: number;
  /** Whether the drawer is open, on a screen too narrow to keep the menu beside. */
  drawer: boolean;
  closeDrawer: () => void;
  /** The top bar's button that opened the drawer, given the focus back. */
  toggle: () => HTMLButtonElement | undefined;
  onOpen: (screen: string) => void;
}): JSX.Element {
  // The drawer is one panel with an open button after it in the document. Its
  // focus is moved in when it opens, kept inside until it closes, and given
  // back to the button that opened it (the accessibility audit).
  let drawerPanel: HTMLElement | undefined;
  let drawerWasOpen = false;
  const drawerFocusable = () =>
    Array.from(
      drawerPanel?.querySelectorAll<HTMLElement>(
        "a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex='-1'])",
      ) ?? [],
    ).filter((element) => element.offsetParent !== null);
  createEffect(
    () => props.drawer,
    (open) => {
      if (open) {
        drawerWasOpen = true;
        queueMicrotask(() => drawerFocusable()[0]?.focus());
      } else if (drawerWasOpen) {
        drawerWasOpen = false;
        props.toggle()?.focus();
      }
    },
  );
  const drawerKeys = (event: KeyboardEvent) => {
    if (!props.drawer) return;
    if (event.key === "Escape") {
      event.preventDefault();
      props.closeDrawer();
      return;
    }
    if (event.key !== "Tab") return;
    const focusable = drawerFocusable();
    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    if (!first || !last) return;
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
    }
  };
  // Today's full menu, opened in place under the short list. Not a mode.
  const [showAll, setShowAll] = createSignal(false);

  /** The menu, gathered into its groups in the order the server gave them.
   *  The groups themselves come from the manifests too, so a module decides
   *  where it appears; the colour of each is the server's as well. */
  const menu = createMemo<{ group: string; accent: string; entries: NavEntry[] }[]>(() => {
    const here = workspace();
    if (!here) return [];
    const groups = new Map<string, { accent: string; entries: NavEntry[] }>();
    for (const entry of here.nav) {
      const group = groups.get(entry.group) ?? { accent: entry.accent, entries: [] };
      group.entries.push(entry);
      groups.set(entry.group, group);
    }
    return [...groups.entries()].map(([group, held]) => ({ group, ...held }));
  });

  /** The starred entries this person may still open, in the order starred. */
  const starred = createMemo<NavEntry[]>(() => {
    const here = workspace();
    if (!here) return [];
    return favourites().flatMap((screen) => here.nav.filter((entry) => entry.screen === screen));
  });

  /** The short list: the server's curated screens this person may open, then
   *  up to five they open most that are not already there or starred. */
  const suggested = createMemo<NavEntry[]>(() => {
    const here = workspace();
    if (!here) return [];
    const byName = new Map(here.nav.map((entry) => [bareScreen(entry.screen), entry]));
    const curated = (here.suggested ?? []).flatMap((screen) => {
      const entry = byName.get(screen);
      return entry ? [entry] : [];
    });
    const skip = new Set<string>([...curated.map((entry) => entry.screen), ...favourites()]);
    const extra = [...(here.opened ?? [])]
      .filter((row) => byName.has(row.screen) && !skip.has(`screen:${row.screen}`))
      .sort((a, b) => b.count - a.count || a.screen.localeCompare(b.screen))
      .slice(0, MOST_OPENED);
    const more = extra.flatMap((row) => {
      const entry = byName.get(row.screen);
      return entry ? [entry] : [];
    });
    return [...curated, ...more];
  });

  function choose(mode: "simple" | "advanced"): void {
    if (menuMode() === mode) return;
    setShowAll(false);
    rememberMode(mode);
  }

  const logo = createLogo();

  // The rail and its panel, from 1024 px (spec 213). The panel shows one place
  // of the rail: a group, the favourites, or in the simple menu the short list.
  const dockable = createDockable();
  /** The panel stays beside the rail: wide enough, and not folded away. */
  const docked = () => dockable() && !panelFolded();
  /** The place the person chose on the rail. None follows the screen. */
  const [picked, setPicked] = createSignal<string | null>(null);
  /** The panel open over the page: below 1280 px, or while it is folded. */
  const [floating, setFloating] = createSignal(false);
  /** What was typed into the panel's search box. */
  const [query, setQuery] = createSignal("");
  const panelOpen = () => docked() || floating();
  let rail: HTMLElement | undefined;
  let panel: HTMLElement | undefined;
  let search: HTMLInputElement | undefined;

  /** The group the screen on display belongs to, marked on the rail. */
  const currentGroup = createMemo(
    () => props.here.nav.find((entry) => entry.screen === props.current)?.group ?? null,
  );

  /** The places on the rail, in the server's order: no group is named here,
   *  and each is drawn with its first screen's icon in the group's colour. */
  const places = createMemo<Place[]>(() => [
    ...(menuMode() === "simple" && suggested().length > 0
      ? [{ key: SUGGESTED, label: t("shell.suggested"), icon: "list-checks", chip: "bg-xl-rail-active text-xl-rail-text" }]
      : []),
    ...(starred().length > 0
      ? [{ key: FAVOURITES, label: t("shell.favourites"), icon: "star", chip: "bg-xl-warning text-xl-on-blue" }]
      : []),
    ...menu().map((group) => ({
      key: group.group,
      label: t(`shell.group.${group.group}`),
      icon: group.entries[0]?.icon ?? "layers",
      chip: `${ACCENT[accentOf(group.accent)].dot} text-xl-on-blue`,
    })),
  ]);

  /** The screens of one place. A group's starred screens come first. */
  const entriesOf = (key: string | null): NavEntry[] => {
    if (key === SUGGESTED) return suggested();
    if (key === FAVOURITES) return starred();
    const group = menu().find((held) => held.group === key);
    if (!group) return [];
    const stars = favourites();
    return [
      ...group.entries.filter((entry) => stars.includes(entry.screen)),
      ...group.entries.filter((entry) => !stars.includes(entry.screen)),
    ];
  };

  /** The place the panel shows: the one chosen, else the short list in the
   *  simple menu, else the group of the screen on display. */
  const shown = createMemo<string | null>(() => {
    const keys = places().map((place) => place.key);
    const chosen = picked();
    if (chosen && keys.includes(chosen)) return chosen;
    if (keys.includes(SUGGESTED)) return SUGGESTED;
    const group = currentGroup();
    if (group && keys.includes(group)) return group;
    // Before the first screen lands: the group it is in, the menu's first,
    // so nothing moves from under a hand when it does.
    return menu()[0]?.group ?? keys[0] ?? null;
  });
  const shownPlace = () => places().find((place) => place.key === shown()) ?? null;

  // A screen opened from somewhere else (the palette, a link, YerlyBot) takes
  // the panel to its own group, unless the place shown already lists it.
  createEffect(
    () => props.navigation,
    () => {
      const screen = untrack(() => props.current);
      const chosen = untrack(picked);
      if (chosen && !untrack(() => entriesOf(chosen)).some((entry) => entry.screen === screen)) {
        setPicked(null);
      }
    },
  );

  // Wide enough again: the panel is beside the rail, not over the page.
  createEffect(docked, (beside) => {
    if (beside) setFloating(false);
  });

  /** Every screen whose name holds what was typed, from every group, or
   *  nothing while the box is empty. */
  const found = createMemo<NavEntry[] | null>(() => {
    const asked = query().trim().toLocaleLowerCase(language());
    if (!asked) return null;
    return props.here.nav.filter((entry) => t(entry.label).toLocaleLowerCase(language()).includes(asked));
  });

  const railButton = (key: string | null) =>
    key === null ? undefined : rail?.querySelector<HTMLButtonElement>(`button[data-place="${CSS.escape(key)}"]`) ?? undefined;
  const panelEntries = () => Array.from(panel?.querySelectorAll<HTMLButtonElement>("button[data-menu-entry]") ?? []);
  const afterDrawing = (then: () => void) => requestAnimationFrame(() => then());

  function clearSearch(): void {
    setQuery("");
    if (search) search.value = "";
  }

  /** A place pressed on the rail. Beside the rail the panel only changes;
   *  over the page it opens, and the same place pressed again closes it. */
  function choosePlace(key: string): void {
    clearSearch();
    // Read from the window, not the signal: a press right after a resize
    // goes where the page is drawn now.
    if (window.matchMedia(DOCKED).matches && !panelFolded()) {
      setPicked(key);
      return;
    }
    if (floating() && shown() === key) {
      setFloating(false);
      return;
    }
    setPicked(key);
    setFloating(true);
  }

  /** Close the panel over the page, and give the keyboard back to the rail. */
  function closeFloating(focusRail: boolean): void {
    setFloating(false);
    clearSearch();
    if (focusRail) railButton(shown())?.focus();
  }

  function openScreen(screen: string): void {
    setFloating(false);
    clearSearch();
    props.onOpen(screen);
  }

  // Over the page, the panel closes on a press beside it and on Escape.
  createEffect(floating, (open) => {
    if (!open) return;
    const away = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (target && (panel?.contains(target) || rail?.contains(target))) return;
      setFloating(false);
      clearSearch();
    };
    const escape = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      event.preventDefault();
      closeFloating(true);
    };
    document.addEventListener("pointerdown", away);
    document.addEventListener("keydown", escape);
    return () => {
      document.removeEventListener("pointerdown", away);
      document.removeEventListener("keydown", escape);
    };
  });

  /** The arrow keys along the rail; the panel follows while it is open, and
   *  the right arrow goes into it. */
  function railKeys(event: KeyboardEvent): void {
    const buttons = Array.from(rail?.querySelectorAll<HTMLButtonElement>("button[data-place]") ?? []);
    const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
    if (at < 0 || buttons.length === 0) return;
    const here = buttons[at]!.dataset.place ?? "";
    if (event.key === "ArrowRight") {
      event.preventDefault();
      if (!panelOpen() || shown() !== here) choosePlace(here);
      afterDrawing(() => (panelEntries()[0] ?? search)?.focus());
      return;
    }
    const next =
      event.key === "ArrowDown"
        ? (at + 1) % buttons.length
        : event.key === "ArrowUp"
          ? (at - 1 + buttons.length) % buttons.length
          : event.key === "Home"
            ? 0
            : event.key === "End"
              ? buttons.length - 1
              : -1;
    if (next < 0) return;
    event.preventDefault();
    const button = buttons[next]!;
    if (panelOpen()) {
      clearSearch();
      setPicked(button.dataset.place ?? null);
    }
    button.focus();
  }

  /** The arrow keys down the panel's screens, the left arrow back to the
   *  rail, and Escape: first the search, then the panel over the page. */
  function panelKeys(event: KeyboardEvent): void {
    const active = document.activeElement as HTMLElement | null;
    const inSearch = active !== null && active === search;
    if (event.key === "Escape") {
      if (query()) {
        event.preventDefault();
        event.stopPropagation();
        clearSearch();
      } else if (floating()) {
        event.preventDefault();
        event.stopPropagation();
        closeFloating(true);
      }
      return;
    }
    if (event.key === "ArrowLeft" && !inSearch) {
      event.preventDefault();
      railButton(shown())?.focus();
      return;
    }
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
    const entries = panelEntries();
    if (entries.length === 0) return;
    if (inSearch) {
      if (event.key !== "ArrowDown") return;
      event.preventDefault();
      entries[0]!.focus();
      return;
    }
    // A star is part of its screen's row: the arrows move from the row.
    const row = active?.closest("[data-menu-row]")?.querySelector<HTMLButtonElement>("button[data-menu-entry]");
    const at = row ? entries.indexOf(row) : -1;
    if (at < 0) return;
    event.preventDefault();
    const next =
      event.key === "ArrowDown"
        ? Math.min(at + 1, entries.length - 1)
        : event.key === "ArrowUp"
          ? at - 1
          : event.key === "Home"
            ? 0
            : entries.length - 1;
    if (next < 0) search?.focus();
    else entries[next]!.focus();
  }

  return (
    <>
      {/* From 1024 px: the rail, and the panel beside it or over the page. */}
      <aside class="relative z-30 hidden h-full min-h-0 shrink-0 lg:flex">
        <div ref={(element) => (rail = element)} class="flex w-(--safir-side-folded) shrink-0 flex-col items-center bg-xl-rail pt-3 pb-3">
          <span title={props.here.workspace.name} class="shrink-0">
            <Show
              when={logo()}
              fallback={
                <span class="grid size-9 place-items-center rounded-lg bg-xl-blue text-sm font-bold text-xl-on-blue">
                  {initials(props.here.workspace.name)}
                </span>
              }
            >
              {(address) => <img src={address()} alt="" class="size-9 rounded-lg bg-xl-card object-contain" />}
            </Show>
          </span>
          <div
            id="xl-menu-rail"
            role="toolbar"
            aria-orientation="vertical"
            aria-label={t("shell.menu_groups")}
            data-tour="show_all"
            class="mt-4 flex min-h-0 w-full flex-1 flex-col items-center gap-1 overflow-y-auto px-1.5 py-1"
            onKeyDown={railKeys}
          >
            <For each={places()} keyed={(place) => place.key}>
              {(place) => (
                <button
                  type="button"
                  data-place={place().key}
                  tabindex={place().key === shown() ? 0 : -1}
                  aria-label={place().label}
                  title={place().label}
                  aria-controls="xl-menu-panel"
                  aria-pressed={panelOpen() && place().key === shown() ? "true" : "false"}
                  aria-current={currentGroup() === place().key ? "true" : undefined}
                  class={`relative grid size-(--safir-touch) shrink-0 cursor-pointer place-items-center rounded-lg ${
                    panelOpen() && place().key === shown() ? "bg-xl-rail-active" : "hover:bg-xl-rail-active"
                  }`}
                  onClick={() => choosePlace(place().key)}
                >
                  <Show when={currentGroup() === place().key}>
                    <span class="absolute top-2 bottom-2 -start-1.5 w-[3px] rounded-e-full bg-xl-rail-text" aria-hidden="true" />
                  </Show>
                  <span class={`grid size-8 place-items-center rounded-md ${place().chip}`}>
                    <Icon name={place().icon} class="size-[18px]" />
                  </span>
                </button>
              )}
            </For>
          </div>
          <Show when={panelFolded()}>
            <button
              type="button"
              class="mt-2 hidden size-(--safir-touch) shrink-0 cursor-pointer place-items-center rounded-lg xl:grid text-xl-rail-muted hover:bg-xl-rail-active hover:text-xl-rail-text"
              aria-label={t("shell.menu_unfold")}
              title={t("shell.menu_unfold")}
              onClick={() => togglePanel()}
            >
              <Icon name="panels" />
            </button>
          </Show>
        </div>
        <div
          ref={(element) => (panel = element)}
          id="xl-menu-panel"
          onKeyDown={panelKeys}
          class={`w-(--safir-side) shrink-0 flex-col border-e border-xl-stroke bg-xl-card ${
            floating() ? "absolute inset-y-0 start-(--safir-side-folded) z-40 flex shadow-sm" : panelFolded() ? "hidden" : "hidden xl:flex"
          }`}
        >
          <div class="flex h-(--safir-bar) shrink-0 items-center gap-2 border-b border-xl-stroke pe-2 ps-4">
            <p class="min-w-0 flex-1 truncate text-sm font-bold text-xl-navy" title={props.here.workspace.name}>
              {props.here.workspace.name}
            </p>
            <button
              type="button"
              class="xl-icon-button hidden shrink-0 xl:inline-grid"
              aria-label={t(panelFolded() ? "shell.menu_unfold" : "shell.menu_fold")}
              title={t(panelFolded() ? "shell.menu_unfold" : "shell.menu_fold")}
              onClick={() => {
                togglePanel();
                setFloating(false);
              }}
            >
              <Icon name="panels" />
            </button>
          </div>
          <div class="shrink-0 px-3 pt-3 pb-1">
            <label class="xl-menu-search flex h-xl-control items-center gap-2 rounded-(--safir-control-radius) border border-xl-edge bg-xl-field px-2.5">
              <Icon name="search" class="size-4 shrink-0 text-xl-muted" />
              <input
                ref={(element) => (search = element)}
                type="search"
                class="h-xl-control min-w-0 flex-1 bg-transparent text-sm text-xl-navy placeholder:text-xl-muted"
                placeholder={t("shell.menu_search")}
                aria-label={t("shell.menu_search")}
                onInput={(event) => setQuery(event.currentTarget.value)}
              />
            </label>
          </div>
          <nav aria-label={t("shell.menu")} class="min-h-0 flex-1 overflow-y-auto px-3 pt-2 pb-4">
            <Show
              when={found()}
              fallback={
                <Show when={shownPlace()}>
                  {(place) => (
                    <div role={place().key === SUGGESTED ? "region" : "group"} aria-labelledby="xl-menu-panel-title">
                      <p
                        id="xl-menu-panel-title"
                        class="flex items-center gap-2 px-2.5 pt-1 pb-1.5 text-sm font-semibold text-xl-navy"
                      >
                        <span class={`size-2 shrink-0 rounded-full ${place().chip.split(" ")[0]}`} aria-hidden="true" />
                        <span class="min-w-0 truncate" title={place().label}>
                          {place().label}
                        </span>
                      </p>
                      <For each={entriesOf(place().key)}>
                        {(entry) => (
                          <MenuEntry
                            entry={entry}
                            current={props.current === entry.screen}
                            onOpen={openScreen}
                          />
                        )}
                      </For>
                    </div>
                  )}
                </Show>
              }
            >
              {(matches) => (
                <Show
                  when={matches().length > 0}
                  fallback={<p class="px-2.5 py-2 text-sm text-xl-muted">{t("shell.menu_none")}</p>}
                >
                  <For each={matches()}>
                    {(entry) => (
                      <MenuEntry entry={entry} current={props.current === entry.screen} onOpen={openScreen} />
                    )}
                  </For>
                </Show>
              )}
            </Show>
          </nav>
          <ModeSwitch onChoose={choose} />
        </div>
      </aside>
      {/* The drawer's veil: a click beside the menu closes it. */}
      <Show when={props.drawer}>
        <div class="fixed inset-0 z-30 bg-xl-veil lg:hidden" onClick={() => props.closeDrawer()} />
      </Show>
      <aside
        ref={(element) => (drawerPanel = element)}
        id="xl-menu-drawer"
        onKeyDown={drawerKeys}
        class={`w-64 shrink-0 flex-col border-e border-xl-stroke bg-xl-card ${
          props.drawer ? "xl-edge-top xl-edge-bottom fixed inset-y-0 start-0 z-40 flex" : "hidden"
        } lg:hidden`}
      >
        <div class="flex items-center gap-3 px-5 pt-5 pb-4">
          <Show
            when={logo()}
            fallback={
              <span class="grid size-9 shrink-0 place-items-center rounded-lg bg-xl-blue text-sm font-bold text-xl-on-blue">
                {initials(props.here.workspace.name)}
              </span>
            }
          >
            {(address) => (
              <img src={address()} alt="" class="size-9 shrink-0 rounded-lg object-contain" />
            )}
          </Show>
          <p class="min-w-0 truncate text-sm font-bold text-xl-navy">{props.here.workspace.name}</p>
        </div>
        <nav aria-label={t("shell.menu")} class="min-h-0 flex-1 overflow-y-auto px-3 pb-6">
          <Show when={starred().length > 0}>
            <MenuGroup
              group={FAVOURITES}
              accent="star"
              entries={starred()}
              current={props.current}
              onOpen={props.onOpen}
            />
          </Show>
          <Show
            when={menuMode() === "simple"}
            fallback={
              <For each={menu()}>
                {(group) => (
                  <MenuGroup
                    group={group.group}
                    accent={group.accent}
                    entries={group.entries}
                    current={props.current}
                    onOpen={props.onOpen}
                  />
                )}
              </For>
            }
          >
            <Show when={suggested().length > 0}>
              <Suggested
                entries={suggested()}
                current={props.current}
                onOpen={props.onOpen}
              />
            </Show>
            <button
              type="button"
              class="mt-3 flex w-full cursor-pointer items-center rounded-md px-2 py-1.5 text-start text-xl-11 font-semibold tracking-[0.06em] text-xl-muted uppercase"
              aria-expanded={showAll() ? "true" : "false"}
              data-tour="show_all"
              onClick={() => setShowAll((open) => !open)}
            >
              {t("shell.show_all")}
            </button>
            <Show when={showAll()}>
              <For each={menu()}>
                {(group) => (
                  <MenuGroup
                    group={group.group}
                    accent={group.accent}
                    entries={group.entries}
                    current={props.current}
                    onOpen={props.onOpen}
                  />
                )}
              </For>
            </Show>
          </Show>
        </nav>
        <ModeSwitch onChoose={choose} />
      </aside>
    </>
  );
}

/** The switch between the short and the long menu (spec 153), under the menu
 *  and outside its list, so a long menu does not scroll it away. */
function ModeSwitch(props: { onChoose: (mode: "simple" | "advanced") => void }): JSX.Element {
  return (
    <div class="shrink-0 border-t border-xl-stroke px-3 py-3">
      <div class="grid grid-cols-2 gap-1 rounded-lg bg-xl-field p-1" data-tour="switch">
        <button
          type="button"
          class={`cursor-pointer rounded-md px-2 py-1.5 text-xl-13 font-semibold ${
            menuMode() === "simple" ? "bg-xl-card text-xl-navy" : "text-xl-muted"
          }`}
          aria-pressed={menuMode() === "simple" ? "true" : "false"}
          onClick={() => props.onChoose("simple")}
        >
          {t("shell.mode.simple")}
        </button>
        <button
          type="button"
          class={`cursor-pointer rounded-md px-2 py-1.5 text-xl-13 font-semibold ${
            menuMode() === "advanced" ? "bg-xl-card text-xl-navy" : "text-xl-muted"
          }`}
          aria-pressed={menuMode() === "advanced" ? "true" : "false"}
          onClick={() => props.onChoose("advanced")}
        >
          {t("shell.mode.advanced")}
        </button>
      </div>
    </div>
  );
}

/**
 * One group of the menu: its name in its colour, which folds it away, and its
 * entries, each with its icon and a star that pins it among the favourites.
 */
function MenuGroup(props: {
  group: string;
  accent: string;
  entries: NavEntry[];
  current: string | null;
  onOpen: (screen: string) => void;
}): JSX.Element {
  const isFavourites = () => props.group === FAVOURITES;
  const accent = () => ACCENT[accentOf(props.accent)];
  const open = () => !folded().includes(props.group);
  return (
    <div class="mt-3">
      <button
        type="button"
        class={`flex w-full cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-xl-11 font-semibold tracking-[0.06em] uppercase ${
          isFavourites() ? "text-xl-warning" : accent().text
        }`}
        aria-expanded={open() ? "true" : "false"}
        onClick={() => toggleFolded(props.group)}
      >
        <Show when={isFavourites()} fallback={<span class={`size-1.5 rounded-full ${accent().dot}`} />}>
          <Icon name="star" class="size-3.5" />
        </Show>
        <span>{t(isFavourites() ? "shell.favourites" : `shell.group.${props.group}`)}</span>
        <Icon name={open() ? "chevron-down" : "chevron-right"} class="ms-auto size-3.5 text-xl-faint rtl:-scale-x-100" />
      </button>
      <Show when={open()}>
        <For each={props.entries}>
          {(entry) => (
            <MenuEntry
              entry={entry}
              current={props.current === entry.screen && !isFavourites()}
              onOpen={props.onOpen}
            />
          )}
        </For>
      </Show>
    </div>
  );
}

/** The short list in the simple menu: a heading, then the screens. */
function Suggested(props: {
  entries: NavEntry[];
  current: string | null;
  onOpen: (screen: string) => void;
}): JSX.Element {
  return (
    <div class="mt-3" role="region" aria-label={t("shell.suggested")}>
      <p class="px-2 py-1.5 text-xl-11 font-semibold tracking-[0.06em] text-xl-muted uppercase">
        {t("shell.suggested")}
      </p>
      <For each={props.entries}>
        {(entry) => (
          <MenuEntry entry={entry} current={props.current === entry.screen} onOpen={props.onOpen} />
        )}
      </For>
    </div>
  );
}

/** One screen in the menu, with the star that pins it. The star is shown when
 *  the row is pointed at or has the keyboard's focus. A name too long for the
 *  menu is cut, and shown whole on hover; a screen reader reads it whole. */
function MenuEntry(props: {
  entry: NavEntry;
  current: boolean;
  onOpen: (screen: string) => void;
}): JSX.Element {
  const entryAccent = () => ACCENT[accentOf(props.entry.accent)];
  const starred = () => favourites().includes(props.entry.screen);
  return (
    <div class="group/entry relative mt-0.5 flex items-center" data-menu-row="">
      <Show when={props.current}>
        <span class={`absolute top-1.5 bottom-1.5 start-0 w-[3px] rounded-e-full ${entryAccent().dot}`} aria-hidden="true" />
      </Show>
      <button
        type="button"
        class={`flex w-full min-w-0 cursor-pointer items-center gap-2.5 rounded-(--safir-control-radius) py-2 pe-8 ps-2.5 text-start text-xl-14 ${
          props.current
            ? `${entryAccent().tint} ${entryAccent().text} font-semibold`
            : "text-xl-text hover:bg-xl-hover"
        }`}
        aria-current={props.current ? "page" : undefined}
        data-tour={bareScreen(props.entry.screen)}
        data-menu-entry=""
        title={
          props.entry.stage
            ? t(props.entry.label) + " · " + t("module.stage." + props.entry.stage)
            : t(props.entry.label)
        }
        onClick={() => props.onOpen(props.entry.screen)}
      >
        <Icon name={props.entry.icon} class={`size-[18px] shrink-0 ${props.current ? "" : "text-xl-muted"}`} />
        <span class="min-w-0 flex-1 truncate">{t(props.entry.label)}</span>
        <Show when={props.entry.stage}>
          {(stage) => (
            <span class="shrink-0" aria-hidden="true">
              <Badge tone="info">{t("module.stage." + stage())}</Badge>
            </span>
          )}
        </Show>
        <Show when={(props.entry.badge ?? 0) > 0}>
          <span class="grid h-4 min-w-4 shrink-0 place-items-center rounded-full bg-xl-danger px-1 text-xl-10 font-bold text-xl-on-blue">
            {props.entry.badge}
          </span>
        </Show>
      </button>
      <button
        type="button"
        class={`absolute end-1 size-7 cursor-pointer place-items-center rounded-md hover:bg-xl-field ${
          starred() ? "text-xl-warning" : "text-xl-faint"
        } hidden group-focus-within/entry:grid group-hover/entry:grid`}
        aria-label={t(starred() ? "shell.favourite.remove" : "shell.favourite.add")}
        aria-pressed={starred() ? "true" : "false"}
        onClick={() => toggleFavourite(props.entry.screen)}
      >
        <Icon name="star" class={`size-3.5 ${starred() ? "fill-current" : ""}`} />
      </button>
    </div>
  );
}

/**
 * The workspace's logo, the one its reports carry, as an address the page can
 * show. A file is read with the session's token, which an <img> cannot send,
 * so it is fetched and held as a local address, and let go when it changes.
 */
function createLogo(): () => string | null {
  const [address, setAddress] = createSignal<string | null>(null);
  createEffect(
    () => [workspace()?.workspace.logo ?? null, language()] as const,
    ([attachment, chosen]) => {
      if (!attachment) {
        setAddress(null);
        return;
      }
      let current: string | null = null;
      let gone = false;
      void fetch(toServer(`/api/v1/files/${encodeURIComponent(attachment)}`), { headers: headers(chosen) })
        .then((response) => (response.ok ? response.blob() : null))
        .then((blob) => {
          if (!blob || gone) return;
          current = URL.createObjectURL(blob);
          setAddress(current);
        })
        .catch(() => { if (!gone) setAddress(null); });
      return () => {
        gone = true;
        if (current) URL.revokeObjectURL(current);
      };
    },
  );
  return address;
}

/** Up to two letters for something that has no picture: a workspace, a person. */
export function initials(name: string): string {
  const words = name.trim().split(/\s+/).filter(Boolean);
  const first = words[0] ?? "";
  const letters = words.length > 1 ? `${first[0] ?? ""}${words[1]![0] ?? ""}` : first.slice(0, 2);
  return letters.toLocaleUpperCase(language());
}

/** The product's name over the door: a word of the product's own dictionary,
 *  so a second product served by the same client says its own (spec 012). */
export function Wordmark(): JSX.Element {
  return (
    <div class="flex items-center justify-center gap-2.5">
      <ProductMark large={true} />
      <span class="text-xl font-bold tracking-tight text-xl-navy">{t("shell.product")}</span>
    </div>
  );
}
