// The bar across the top of the signed-in shell (spec 007, spec 213 1C).
//
// Quiet on purpose: where the person is, the search, the company, the bell,
// and one button for the person. That button opens a menu with their name and
// role, Settings and Sign out; the language and the theme live in Settings
// (corner.tsx). On a phone the trail is the screen's name alone. main.tsx
// still decides what each button does, so this file knows no screen.

import { createSignal } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { CompanySwitcher } from "../company";
import { SettingsPanel, closeWhenAway } from "../corner";
import { t } from "../i18n";
import { Icon } from "../icons";
import { subscribeHere } from "../push";
import type { Workspace } from "../workspace";
import { initials } from "./menu";

export type Notice = {
  id?: string;
  code: string;
  level?: string;
  params?: Record<string, string>;
  link?: string | null;
};

/** One notice once, however it arrived: the stream names a record
 *  `notification:abc`, the list names it `abc`. */
export function noticeKey(notice: Notice): string {
  return String(notice.id ?? "").replace(/^notification:/, "") || JSON.stringify(notice);
}

/** One step of where the person is; a step with a screen is a link back. */
export type Crumb = { text: string; screen?: string };

export function TopBar(props: {
  here: Workspace;
  crumbs: Crumb[];
  /** Whether the phone's drawer is open. */
  drawer: boolean;
  onDrawer: () => void;
  /** The drawer's button, which gets the focus back when the drawer closes. */
  toggleRef: (element: HTMLButtonElement) => void;
  onOpen: (screen: string) => void;
  onSearch: () => void;
  onCompanySwitched: () => void;
  notices: Notice[];
  refreshBell: () => void;
  openNotice: (notice: Notice) => void;
  allNotices: () => void;
  onLanguage: (chosen: string) => void;
  onSignOut: () => void;
}): JSX.Element {
  return (
    <header class="xl-topbar xl-edge-top sticky top-0 z-20 flex h-[calc(var(--safir-bar)_+_env(safe-area-inset-top,0px))] shrink-0 items-center gap-(--safir-space) border-b border-xl-stroke bg-xl-card px-(--safir-edge) sm:gap-2">
      <button
        ref={(element) => props.toggleRef(element)}
        type="button"
        class="xl-icon-button lg:hidden"
        aria-label={t("shell.menu")}
        aria-expanded={props.drawer ? "true" : "false"}
        aria-controls="xl-menu-drawer"
        onClick={() => props.onDrawer()}
      >
        <Icon name="menu" />
      </button>
      <Trail crumbs={props.crumbs} onOpen={props.onOpen} />
      <button
        type="button"
        class="hidden h-xl-control w-56 shrink-0 cursor-pointer items-center gap-2 rounded-(--safir-control-radius) border border-xl-stroke bg-xl-field px-3 text-sm text-xl-muted hover:border-xl-faint md:flex xl:w-72"
        data-tour="search"
        onClick={() => props.onSearch()}
      >
        <Icon name="search" class="size-4 shrink-0" />
        <span class="min-w-0 flex-1 truncate text-start">{t("shell.search")}</span>
        <kbd class="ms-auto rounded border border-xl-stroke bg-xl-card px-1.5 font-sans text-xl-11 font-medium text-xl-muted">
          ⌘K
        </kbd>
      </button>
      <button
        type="button"
        class="xl-icon-button md:hidden"
        aria-label={t("shell.search")}
        data-tour="search"
        onClick={() => props.onSearch()}
      >
        <Icon name="search" />
      </button>
      <CompanySwitcher onSwitched={() => props.onCompanySwitched()} />
      <Bell
        notices={props.notices}
        refresh={props.refreshBell}
        open={props.openNotice}
        all={props.allNotices}
      />
      <Account
        name={props.here.person.name}
        email={props.here.person.email || t("identity.portal")}
        role={t(`identity.role.${props.here.person.role}`)}
        onLanguage={props.onLanguage}
        onSignOut={props.onSignOut}
      />
    </header>
  );
}

/**
 * Where the person is: the group, the entry, and the record. A crumb too long
 * for the bar is cut, and its whole name is on hover and read out (its
 * `title`). On a phone only the last one shows, the screen's own name.
 */
function Trail(props: { crumbs: Crumb[]; onOpen: (screen: string) => void }): JSX.Element {
  const last = () => props.crumbs.length - 1;
  return (
    <nav aria-label={t("shell.breadcrumb")} class="min-w-0 flex-1">
      <ol class="flex min-w-0 items-center gap-1.5 text-sm text-xl-muted">
        <For each={props.crumbs} keyed={(crumb) => crumb.screen ?? crumb.text}>
          {(crumb, index) => (
            <li
              class={`min-w-0 items-center gap-1.5 ${index() === last() ? "flex" : "hidden sm:flex"} ${
                index() === last() ? "" : "max-w-[40%] shrink"
              }`}
            >
              <Show when={index() > 0}>
                <Icon
                  name="chevron-right"
                  class={`size-3.5 shrink-0 text-xl-faint rtl:-scale-x-100 ${index() === last() ? "hidden sm:block" : ""}`}
                />
              </Show>
              <Show
                when={crumb().screen && index() < last()}
                fallback={
                  <span
                    title={crumb().text}
                    class={`truncate ${index() === last() ? "font-semibold text-xl-navy" : ""}`}
                    aria-current={index() === last() ? "page" : undefined}
                  >
                    {crumb().text}
                  </span>
                }
              >
                <a
                  href="#"
                  title={crumb().text}
                  class="truncate rounded-sm hover:text-xl-navy hover:underline"
                  onClick={(event) => {
                    event.preventDefault();
                    const screen = crumb().screen;
                    if (screen) props.onOpen(screen);
                  }}
                >
                  {crumb().text}
                </a>
              </Show>
            </li>
          )}
        </For>
      </ol>
    </nav>
  );
}

/**
 * The person's one button. It opens a menu: who they are (their address and
 * role), Settings, and Sign out. The menu is moved through with the arrow
 * keys; Escape closes whatever opened last and hands the focus back here.
 */
function Account(props: {
  name?: string | null;
  email: string;
  role: string;
  onLanguage: (chosen: string) => void;
  onSignOut: () => void;
}): JSX.Element {
  const [menu, setMenu] = createSignal(false);
  const [settings, setSettings] = createSignal(false);
  let root: HTMLDivElement | undefined;
  let button: HTMLButtonElement | undefined;
  let list: HTMLDivElement | undefined;
  const back = (byKey: boolean) => {
    if (byKey) button?.focus();
  };
  closeWhenAway(menu, (byKey) => (setMenu(false), back(byKey)), () => root);
  closeWhenAway(settings, (byKey) => (setSettings(false), back(byKey)), () => root);

  const items = () => Array.from(list?.querySelectorAll<HTMLElement>('[role="menuitem"]') ?? []);
  function openMenu(focus: "first" | "last"): void {
    setSettings(false);
    setMenu(true);
    setTimeout(() => {
      const all = items();
      (focus === "first" ? all[0] : all[all.length - 1])?.focus();
    });
  }
  function move(event: KeyboardEvent): void {
    const all = items();
    const at = all.indexOf(document.activeElement as HTMLElement);
    let next = -1;
    if (event.key === "ArrowDown") next = (at + 1) % all.length;
    else if (event.key === "ArrowUp") next = (at - 1 + all.length) % all.length;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = all.length - 1;
    else if (event.key === "Tab") setMenu(false);
    if (next >= 0) {
      event.preventDefault();
      all[next]?.focus();
    }
  }

  const item =
    "flex w-full cursor-pointer items-center gap-2.5 rounded-lg px-3 py-2 text-start text-sm text-xl-navy hover:bg-xl-hover focus-visible:bg-xl-hover";

  return (
    <div ref={root} class="relative shrink-0">
      <button
        ref={button}
        id="xl-account"
        type="button"
        class="flex min-h-xl-control cursor-pointer items-center justify-center gap-2 rounded-(--safir-control-radius) px-1 hover:bg-xl-hover sm:pe-2"
        title={props.email}
        aria-haspopup="menu"
        aria-expanded={menu() ? "true" : "false"}
        onClick={() => (menu() ? setMenu(false) : openMenu("first"))}
        onKeyDown={(event) => {
          if (event.key === "ArrowDown") {
            event.preventDefault();
            openMenu("first");
          } else if (event.key === "ArrowUp") {
            event.preventDefault();
            openMenu("last");
          }
        }}
      >
        {/* Its name is the words below; what it shows is in its title and
            again in the menu it opens, so it is read out once. */}
        <span class="sr-only">{t("shell.account")}</span>
        <span
          aria-hidden="true"
          class="grid size-8 shrink-0 place-items-center rounded-full bg-xl-blue-tint text-xs font-bold text-xl-blue"
        >
          {initials(props.name || props.email.split("@")[0] || "")}
        </span>
        <span aria-hidden="true" class="hidden max-w-40 min-w-0 flex-col text-start leading-tight xl:flex">
          <span class="truncate text-xl-13 font-semibold text-xl-navy">{props.name || props.email}</span>
          <span class="truncate text-xs text-xl-muted">{props.role}</span>
        </span>
        <Icon name="chevron-down" class="hidden size-4 shrink-0 text-xl-muted sm:block" />
      </button>
      <Show when={menu()}>
        <div class="absolute top-full end-0 z-40 mt-2 w-64 rounded-xl border border-xl-stroke bg-xl-card p-1 shadow-lg">
          <div class="border-b border-xl-stroke px-3 pt-2 pb-2.5">
            <Show when={props.name && props.name !== props.email}>
              <p class="text-sm font-semibold break-words text-xl-navy">{props.name}</p>
            </Show>
            <p class="text-sm break-words text-xl-navy">{props.email}</p>
            <p class="text-xs text-xl-muted">{props.role}</p>
          </div>
          <div ref={list} role="menu" aria-label={t("shell.account")} class="pt-1" onKeyDown={move}>
            <button
              type="button"
              role="menuitem"
              tabindex="-1"
              class={item}
              onClick={() => {
                setMenu(false);
                setSettings(true);
              }}
            >
              <Icon name="settings" class="size-4 shrink-0 text-xl-muted" />
              {t("shell.settings")}
            </button>
            <button
              type="button"
              role="menuitem"
              tabindex="-1"
              class={item}
              onClick={() => {
                setMenu(false);
                props.onSignOut();
              }}
            >
              <Icon name="log-out" class="size-4 shrink-0 text-xl-muted rtl:-scale-x-100" />
              {t("shell.sign_out")}
            </button>
          </div>
        </div>
      </Show>
      <Show when={settings()}>
        <SettingsPanel
          onLanguage={props.onLanguage}
          onClose={() => {
            setSettings(false);
            button?.focus();
          }}
          class="absolute top-full end-0 mt-2"
          autofocus
        />
      </Show>
    </div>
  );
}

function Bell(props: {
  notices: Notice[];
  refresh: () => void;
  /** Open one: it is marked read and the screen it points at is opened. */
  open: (notice: Notice) => void;
  /** The notifications page: everything, read or not (spec 008). */
  all: () => void;
}) {
  const [open, setOpen] = createSignal(false);
  const [pushNote, setPushNote] = createSignal<string | null>(null);
  let subscribing = false;
  return (
    <div class="relative">
      <button
        type="button"
        aria-label={t("shell.notifications")}
        aria-description={props.notices.length > 0 ? String(props.notices.length) : undefined}
        class="xl-icon-button"
        onClick={() => {
          if (!open()) props.refresh();
          setOpen(!open());
        }}
      >
        <Icon name="bell" />
        <Show when={props.notices.length > 0}>
          <span aria-hidden="true" class="absolute top-1 end-1 grid h-4 min-w-4 place-items-center rounded-full border-2 border-xl-card bg-xl-danger px-1 text-xl-10 font-bold text-xl-on-blue">
            {props.notices.length}
          </span>
        </Show>
      </button>
      <Show when={open()}>
        {/* The header is sticky, so a long list has to scroll inside the menu.
            Otherwise the last action sits below the viewport, where a click
            cannot reach it. */}
        <div class="xl-card absolute end-0 z-40 mt-2 flex max-h-[min(24rem,calc(100dvh-5rem))] w-80 max-w-[calc(100vw-6rem)] flex-col overflow-hidden p-1 text-sm">
          <ul class="min-h-0 flex-1 overflow-y-auto">
            <For each={props.notices}>
              {(notice) => (
                <li>
                  <button
                    type="button"
                    class="flex w-full items-start gap-2.5 rounded-lg px-3 py-2.5 text-start text-xl-navy hover:bg-xl-field"
                    onClick={() => {
                      setOpen(false);
                      props.open(notice);
                    }}
                  >
                    <span
                      class={`mt-1.5 size-2 shrink-0 rounded-full ${
                        // The server's three levels. "critical" was written
                        // here once, a level nobody raises, so an urgent notice
                        // was drawn in the colour of a routine one.
                        notice.level === "danger" ? "bg-xl-danger" : notice.level === "warning" ? "bg-xl-warning" : "bg-xl-info"
                      }`}
                    />
                    <span>{t(notice.code, notice.params)}</span>
                  </button>
                </li>
              )}
            </For>
            <Show when={props.notices.length === 0}>
              <li class="px-3 py-6 text-center text-xs text-xl-muted">{t("shell.nothing_to_read")}</li>
            </Show>
          </ul>
          <button
            type="button"
            class="w-full shrink-0 rounded-lg border-t border-xl-stroke px-3 py-2 text-start text-xs font-semibold text-xl-blue hover:bg-xl-field"
            onClick={() => {
              if (subscribing) return;
              subscribing = true;
              setPushNote(t("shell.push.working"));
              void subscribeHere().then((result) => {
                subscribing = false;
                if (result === "done") setPushNote(t("shell.push.done"));
                else if (result === "refused") setPushNote(t("shell.push.refused"));
                else if (result === "unsupported") setPushNote(t("shell.push.unsupported"));
                else setPushNote(t("shell.push.failed"));
              });
            }}
          >
            {t("shell.push.on")}
          </button>
          <Show when={pushNote()}>
            {(note) => <p class="px-3 pb-2 text-xs text-xl-muted">{note()}</p>}
          </Show>
          <button
            type="button"
            class="w-full shrink-0 rounded-lg border-t border-xl-stroke px-3 py-2 text-start text-xs font-semibold text-xl-blue hover:bg-xl-field"
            onClick={() => {
              setOpen(false);
              props.all();
            }}
          >
            {t("shell.all_notifications")}
          </button>
        </div>
      </Show>
    </div>
  );
}
