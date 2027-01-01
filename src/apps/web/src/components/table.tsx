// A list as a table or a board. Moved out of renderer.tsx (spec 213, 1D).

import { createEffect, createMemo, createSignal, onCleanup, untrack } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { atPath, MORE, type Component } from "../protocol";
import { refusalText } from "../i18n";
import { Icon } from "../icons";
import { tree, visible } from "../hierarchy";
import { type RenderContext, value, type Shape, cell, Cell, Render, firstAction, isFirstList } from "../renderer";
import { ListArrange } from "./list_arrange";
import { DashboardCards, DashboardBuild } from "./dashboard";
import { TYPING_PAUSE_MS } from "./field";
import { EmptyState } from "./empty";
import { Badge } from "./badge";
import { toneOf } from "../look";
import "../styles/table.css";

/** Formats that are a figure: aligned to the inline end, their digits in columns. */
const FIGURES = new Set(["money", "kurus", "number", "decimal"]);

function isFigure(column: Column): boolean {
  return FIGURES.has(column.format ?? "");
}

/** A value that is never broken in two (spec 007): one the surface marks as
 *  short, or a code. */
function isCode(column: Column): boolean {
  return column.short === true || column.format === "code" || /(^|_)code$|Code$/.test(column.field ?? "");
}

/** What a code looks like when the surface does not say: capitals and digits
 *  in parts joined by a dash, a dot or a slash, with a digit somewhere —
 *  S-000418, BAL-001, FT2026000001. A name, a date or an address is not one. */
const CODE = /^[A-Z][A-Z0-9]*(?:[-./][A-Z0-9]+)*$/;

/** A plain column whose every value on this page is a code. */
function holdsCodes(column: Column, rows: Record<string, unknown>[]): boolean {
  if (column.format != null && column.format !== "text") return false;
  if (column.enumPrefix != null || column.tones != null) return false;
  let seen = false;
  for (const row of rows) {
    const raw = row[column.field];
    if (raw == null || raw === "") continue;
    if (typeof raw !== "string" || !CODE.test(raw) || !/[0-9]/.test(raw)) return false;
    seen = true;
  }
  return seen;
}

/** Formats whose value is words of any length. */
const WORDS = new Set(["text", "link", "list"]);

/** What a column asks of a laptop's table, read by table.css: one that grows
 *  is the widest, free text wraps inside a width it keeps, and any other (a
 *  figure, a code, a date, a state) is as wide as what it holds. */
function columnKind(column: Column, code: boolean): string {
  if (column.grow) return "xl-column-grow";
  const plain = column.tones == null && column.enumPrefix == null && WORDS.has(column.format ?? "text");
  return plain && !code && !isFigure(column) ? "xl-column-text" : "";
}

/** A growing column's share of the table: twice an even one. A width the
 *  surface gives stands. */
function columnWidth(column: Column, columns: Column[]): string | undefined {
  if (column.width || !column.grow) return column.width;
  const growing = columns.filter((each) => each.grow && !each.width).length;
  return `${Math.round(200 / (columns.length + growing))}%`;
}

/** Under this width a list is drawn as cards (spec 213, 2A). */
const PHONE = "(max-width: 639.98px)";

/** Whether the window is a phone's width, kept up to date. */
function phoneWidth(): () => boolean {
  const query = window.matchMedia(PHONE);
  const [narrow, setNarrow] = createSignal(query.matches);
  const change = (event: MediaQueryListEvent) => setNarrow(event.matches);
  query.addEventListener("change", change);
  onCleanup(() => query.removeEventListener("change", change));
  return narrow;
}

/** How many rows stand in for a list still on its way, and for the page asked
 *  for after it. */
const WAITING_ROWS = 6;
const WAITING_MORE = 3;

type Column = Shape & {
  label: string;
  width?: string;
  grow?: boolean;
  /** A value short enough to read on one line: a code, a status chip, a
   *  number. At a laptop's width every other column wraps inside its share of
   *  the table, where a value was cut short at 1280 px with an ellipsis. */
  short?: boolean;
  /** A field shown under the value, smaller and quieter: whose sample it is
   *  under what it is, the method under what it measures. One column that
   *  says two things, where two columns made the list scroll sideways. */
  below?: string;
  /** Which currency this column's amounts are in, where it is not the
   *  workspace's own. A `Detail` row has carried one since it was written and a
   *  `Table` column did not, so a list of supplier invoices showed every amount
   *  in lira whatever the invoice said — the figures were right and what they
   *  meant was not. */
  currency?: string;
  /** A value of the row drawn as a badge after this column's text, and the
   *  dictionary prefix its word comes from: a module's beta mark beside its
   *  name. The value is the row's, so no list of names lives here. */
  mark?: string;
  markPrefix?: string;
  markTones?: Record<string, string>;
};

/** The columns of a board: the values the surface names, then any value a row
 *  holds that those do not. An archived column is left out. */
function boardColumns(
  rows: Record<string, unknown>[],
  props: Record<string, unknown>,
  ctx: RenderContext,
): { value: string; label: string; cards: Record<string, unknown>[] }[] {
  const field = String(props.group ?? "");
  const grouped = new Map<string, Record<string, unknown>[]>();
  for (const row of rows) {
    const key = row[field] == null ? "" : String(row[field]);
    const list = grouped.get(key);
    if (list) list.push(row);
    else grouped.set(key, [row]);
  }
  const take = (stored: string) => grouped.get(stored) ?? [];
  const declared = declaredColumns(props, ctx);
  if (declared.length === 0) {
    return [...grouped.keys()].map((stored) => ({
      value: stored,
      label: columnLabel(stored, props, ctx),
      cards: take(stored),
    }));
  }
  const known = new Set(declared.map((column) => column.value));
  const rest = [...grouped.keys()].filter((stored) => !known.has(stored));
  return [
    ...declared.map((column) => ({ ...column, cards: take(column.value) })),
    ...rest.map((stored) => ({
      value: stored,
      label: columnLabel(stored, props, ctx),
      cards: take(stored),
    })),
  ];
}

function declaredColumns(
  props: Record<string, unknown>,
  ctx: RenderContext,
): { value: string; label: string }[] {
  const options = props.groupOptions;
  if (Array.isArray(options)) {
    return options
      .filter((option): option is string => typeof option === "string")
      .map((option) => ({ value: option, label: columnLabel(option, props, ctx) }));
  }
  if (typeof props.groupColumns !== "string") return [];
  const found = value(props.groupColumns, ctx);
  const list = Array.isArray(found)
    ? found
    : found && typeof found === "object" && Array.isArray((found as { rows?: unknown }).rows)
      ? (found as { rows: unknown[] }).rows
      : [];
  const valueKey = typeof props.groupColumnValue === "string" ? props.groupColumnValue : "id";
  const labelKey = typeof props.groupColumnLabel === "string" ? props.groupColumnLabel : "name";
  const columns: { value: string; label: string }[] = [];
  for (const item of list) {
    if (!item || typeof item !== "object") continue;
    const column = item as Record<string, unknown>;
    if (column.archived === true) continue;
    const raw = column[valueKey];
    if (raw == null || raw === "") continue;
    const name = column[labelKey];
    const label = typeof name === "string" && name !== "" ? ctx.t(name) : String(raw);
    columns.push({ value: String(raw), label });
  }
  return columns;
}

function columnLabel(stored: string, props: Record<string, unknown>, ctx: RenderContext): string {
  if (!stored) return ctx.t("list.ungrouped");
  const prefix = typeof props.groupPrefix === "string" ? props.groupPrefix : "";
  return prefix ? ctx.t(`${prefix}${stored}`) : stored;
}

function cardTitle(row: Record<string, unknown>, props: Record<string, unknown>): string {
  const field = typeof props.card === "string" ? props.card : "";
  if (field && row[field] != null) return String(row[field]);
  if (row.name != null) return String(row.name);
  if (row.title != null) return String(row.title);
  return row.id == null ? "" : String(row.id);
}

/** Cards grouped by the field the surface names. A drag calls that record's
 *  own action with the id, the version the screen read, and the new value. */
function Board(props: {
  component: Component;
  ctx: RenderContext;
  rows: Record<string, unknown>[];
}): JSX.Element {
  const p = () => props.component.properties ?? {};
  const columns = createMemo(() => boardColumns(props.rows, p(), props.ctx));
  const [over, setOver] = createSignal<string | null>(null);
  let held: { id: string; version: unknown; from: string } | undefined;
  let dragged = false;

  const open = (row: Record<string, unknown>) => {
    if (dragged) return;
    const action = p().rowAction ?? p().rowOpens;
    if (action) props.ctx.dispatch(String(action), { id: row.id });
  };

  const dropOn = (column: string) => {
    const card = held;
    held = undefined;
    setOver(null);
    if (!card || card.from === column || column === "") return;
    if (card.version === undefined || card.version === null) return;
    const move = p().move;
    if (typeof move !== "string" || move === "") return;
    const field = String(p().moveField || p().group);
    const body: Record<string, unknown> = {
      id: card.id,
      version: card.version,
      [field]: column,
    };
    const surface = props.ctx.surface();
    // The action the surface named, not a generic update: the record's rules
    // still apply, and the version the screen read goes with the change.
    void props.ctx.send(String(p().move), body, surface ? `screen:${surface}` : undefined);
  };

  return (
    <div class="flex items-start gap-3 overflow-x-auto p-3">
      <For each={columns()}>
        {(column) => (
          <section
            class={`flex w-64 shrink-0 flex-col gap-2 rounded-xl border bg-xl-field p-2 ${
              over() === column.value ? "border-xl-blue" : "border-xl-stroke"
            }`}
            aria-label={props.ctx.t("list.column_count", { count: String(column.cards.length) })}
            onDragOver={(event) => {
              if (!held || column.value === "" || typeof p().move !== "string") return;
              event.preventDefault();
              setOver(column.value);
            }}
            onDragLeave={() => {
              if (over() === column.value) setOver(null);
            }}
            onDrop={(event) => {
              event.preventDefault();
              dropOn(column.value);
            }}
          >
            <header class="flex items-center justify-between gap-2 px-1 py-1">
              <h3 class="text-xs font-semibold text-xl-muted uppercase">{column.label}</h3>
              <span class="text-xs font-semibold text-xl-navy">{column.cards.length}</span>
            </header>
            <For each={column.cards}>
              {(row) => {
                const canDrag = () =>
                  typeof p().move === "string" && row.id != null && row.version != null;
                return (
                  <article
                    class="cursor-pointer rounded-lg border border-xl-stroke bg-xl-card px-3 py-2 text-sm text-xl-navy"
                    draggable={canDrag() ? "true" : "false"}
                    data-opens={String((p().rowAction ?? p().rowOpens) || "")}
                    data-move={String(p().move || "")}
                    onDragStart={(event) => {
                      if (!canDrag()) {
                        event.preventDefault();
                        return;
                      }
                      dragged = true;
                      held = { id: String(row.id), version: row.version, from: column.value };
                      event.dataTransfer?.setData("text/plain", String(row.id));
                      if (event.dataTransfer) event.dataTransfer.effectAllowed = "move";
                    }}
                    onDragEnd={() => {
                      held = undefined;
                      setOver(null);
                      window.setTimeout(() => {
                        dragged = false;
                      }, 0);
                    }}
                    onClick={() => open(row)}
                  >
                    <p class="font-semibold">{cardTitle(row, p())}</p>
                  </article>
                );
              }}
            </For>
          </section>
        )}
      </For>
    </div>
  );
}

function Table(props: { component: Component; ctx: RenderContext }): JSX.Element {
  const p = () => props.component.properties ?? {};
  const rows = createMemo(() => (value(p().rows, props.ctx) as Record<string, unknown>[]) ?? []);
  // The screen's first action is drawn here when this is the screen's first
  // list and it has no rows (spec 213, 2A); the page header stands aside for
  // it, so the action is drawn once.
  const emptyAction = () => {
    if (!isFirstList(props.component, props.ctx)) return undefined;
    return firstAction(props.component, props.ctx);
  };
  const emptyStateAction = () => {
    const first = emptyAction();
    return first ? <Render component={first} ctx={props.ctx} /> : undefined;
  };
  // A list the screen reads by its own key and that has not arrived yet is on
  // its way: the server leaves out a table whose read was refused, so a key
  // with nothing under it is one still coming. A nested list (a record's
  // lines) may simply be absent, and draws as empty, as before.
  const waiting = createMemo(() => {
    const path = typeof p().rows === "string" ? String(p().rows) : "";
    return /^\/[^/]+$/.test(path) && value(path, props.ctx) === undefined;
  });
  // A column that is not one is left out. The partners list was handed a
  // column that was null — the server never sends one, a walk did, to stand
  // in for a hole — and reading `grow` on it threw, so the whole screen
  // failed while it was drawn. The columns that are columns still draw.
  const columns = createMemo(() => {
    const given = p().columns;
    if (!Array.isArray(given)) return [];
    return given.filter(
      (column): column is Column => column != null && typeof column === "object",
    );
  });
  // Where these rows sit in the model, which is also the name the screen gave
  // their next page. A button rather than rows that arrive as somebody
  // scrolls: a person can see there is more, choose to ask, and reach the
  // bottom of what they have — and a test can press it and count.
  const key = () => String(p().rows ?? "").replace(/^\//, "");
  const fault = () => props.ctx.listFault(key());
  const hasMore = createMemo(() => atPath(props.ctx.model(), `/${MORE}/${key()}`) != null);
  // The next page asked for: rows stand in for it until the list changes.
  const [moreAsked, setMoreAsked] = createSignal(false);
  createEffect(
    () => [rows(), hasMore(), fault()] as const,
    () => {
      setMoreAsked(false);
    },
  );
  const phone = phoneWidth();
  const codes = createMemo(
    () => new Set(columns().filter((column) => isCode(column) || holdsCodes(column, rows())).map((column) => column.field)),
  );
  // A row opens a screen (`row_action`), or asks an action where it points
  // and goes there (`row_opens`, spec 008): a notice leads to its own record.
  const clickable = () => Boolean(p().rowAction ?? p().rowOpens);
  // A list that can be searched has a box above it, and typing asks the list
  // again on the server (spec 008): a page of fifty is not all there is, and
  // the row somebody wants is as likely to be on the page after.
  const searchable = () => p().search === true && typeof p().searchAction === "string";
  // A list whose surface names a group field can be drawn as a board. The
  // board opens first only when the surface authored its group — a pipeline
  // somebody designed (crm leads, project tasks). A board inferred from a
  // state opens as rows, its board one press away (spec 178).
  const grouped = () => typeof p().group === "string" && p().group !== "";
  const [boardOn, setBoardOn] = createSignal(() => p().boardFirst === true);
  const showBoard = () => grouped() && boardOn();
  // A list whose rows name a parent is the same list, drawn as a tree. Nothing
  // is fetched: a parent this page does not hold is a root, so the permission
  // that built the list is the permission of the tree.
  const hierarchical = createMemo(() =>
    rows().some((row) => Object.prototype.hasOwnProperty.call(row, "parent")),
  );
  const [treeOn, setTreeOn] = createSignal(true);
  const [collapsed, setCollapsed] = createSignal<ReadonlySet<string>>(new Set());
  const showTree = () => hierarchical() && treeOn() && !showBoard();
  const drawn = createMemo(() => {
    if (!showTree()) {
      return rows().map((row, index) => ({
        row,
        depth: 0,
        id: typeof row.id === "string" ? row.id : String(index),
        children: 0,
      }));
    }
    return visible(tree(rows()), collapsed()).map((placed) => ({
      row: placed.node.row,
      depth: placed.depth,
      id: placed.node.id,
      children: placed.node.children.length,
    }));
  });
  const fold = (id: string) => {
    const next = new Set(collapsed());
    if (next.has(id)) next.delete(id);
    else next.add(id);
    setCollapsed(next);
  };
  // A grouping replaces the rows until it is cleared (spec 178).
  const [arranged, setArranged] = createSignal(false);
  const listAction = () => (typeof p().listAction === "string" ? String(p().listAction) : "");
  const listInput = () =>
    p().listInput != null && typeof p().listInput === "object"
      ? (p().listInput as Record<string, unknown>)
      : {};
  // A list wider than the screen scrolls sideways, and a keyboard has to be
  // able to scroll it too (Yerly's axe-core scan): while it does, its box is
  // a region named for its card that takes the focus, and the arrow keys move
  // it. A list that fits is not one more stop for the Tab key.
  const [wide, setWide] = createSignal(false);
  let watch: ResizeObserver | undefined;
  onCleanup(() => watch?.disconnect());
  const scroller = (box: HTMLDivElement) => {
    watch?.disconnect();
    setWide(false);
    // In the next frame: a box that starts to scroll changes its own height,
    // which an observer may not do to what it watches.
    watch = new ResizeObserver(() =>
      requestAnimationFrame(() => {
        if (box.isConnected) setWide(box.scrollWidth > box.clientWidth + 1);
      }),
    );
    watch.observe(box);
    queueMicrotask(() => box.querySelectorAll("table").forEach((table) => watch?.observe(table)));
  };
  const name = () => {
    const title = props.ctx.find(String(p().parent ?? ""))?.properties?.title;
    return props.ctx.t(typeof title === "string" ? title : "list.name");
  };
  // What the box holds. It is kept on the surface, by the list's key, rather
  // than in this drawing: the screen is drawn again when its answer arrives,
  // and a box that started empty then threw away what a person had typed while
  // the answer was on its way. Opened from the palette with what was typed,
  // the list arrives narrowed and its box says to what (spec 008): the words
  // the server sent are what it shows until the person types, which the
  // surface then keeps across a reread. Writing the sent words into the
  // surface while drawing was a write inside an owned scope, and it stopped
  // the screen from being drawn at all.
  const drawnOn = untrack(() => props.ctx.surface());
  const context = untrack(() => props.ctx);
  const typed = () =>
    props.ctx.searchText(key()) ??
    (typeof p().searchText === "string" ? String(p().searchText) : "");
  const list = untrack(key);
  const stillHere = (text: string) =>
    context.searchBoxes.get(list) === box && context.surface() === drawnOn && context.searchText(list) === text;
  let pause: ReturnType<typeof setTimeout> | undefined;
  // What was typed and not yet asked for. Cleared once the ask has gone out.
  let pending: string | undefined;
  const action = untrack(() => String(p().searchAction));
  const input = untrack(() => p().searchInput as Record<string, unknown> | undefined);
  const ask = (text: string) => {
    if (!stillHere(text)) return;
    const asked = { ...input };
    if (text.trim()) asked.query = text.trim();
    else delete asked.query;
    context.narrow(list, action, asked);
  };
  const lookFor = (text: string) => {
    props.ctx.setSearchText(key(), text);
    clearTimeout(pause);
    pending = text;
    pause = setTimeout(() => {
      pending = undefined;
      // A box the person has just left belongs to the screen it was drawn on.
      // Its words are asked only while that screen is still the one showing.
      ask(text);
    }, TYPING_PAUSE_MS);
  };
  // The same screen read again brings the whole list, while the box keeps the
  // words already asked for: ask for them again once the answer is in place, or
  // the box would say one thing and the rows another.
  const box = () => {
    const kept = untrack(() => (searchable() ? context.searchText(list) : undefined));
    // An explicit clear also replaces a query supplied by the palette.
    if (kept === undefined) return;
    clearTimeout(pause);
    pending = undefined;
    const supplied = untrack(() => p().searchText);
    if (!kept.trim() && !(typeof supplied === "string" && supplied.trim())) return;
    pending = kept;
    pause = setTimeout(() => {
      pending = undefined;
      ask(kept);
    }, 0);
  };
  context.searchBoxes.set(list, box);
  box();
  onCleanup(() => {
    clearTimeout(pause);
    // The list is drawn again when its answer arrives, and this box goes with
    // the drawing. A search still inside the pause was thrown away, so the
    // first page stayed and the box was empty: a person past that page could
    // not be opened. Ask on the way out, but only when this is still the
    // screen the words were typed on — leaving a list is not a search of the
    // next one. The words stay on the surface, so the box drawn again shows
    // them.
    const text = pending;
    pending = undefined;
    // Start outside disposal, after the surface has committed its new record.
    queueMicrotask(() => {
      if (text !== undefined) ask(text);
      if (context.searchBoxes.get(list) === box) context.searchBoxes.delete(list);
    });
  });

  const opens = () => String((p().rowAction ?? p().rowOpens) || "");
  const openRow = (row: Record<string, unknown>) => {
    const action = p().rowAction ?? p().rowOpens;
    if (action) props.ctx.dispatch(String(action), { id: row.id });
  };
  const askMore = () => {
    setMoreAsked(true);
    props.ctx.more(key());
  };
  // The bar: the search box, then the list's tools, then the ways it can be
  // drawn. One bar where there were up to four, each tool behind a button.
  const searchBox = () => (
    <Show when={searchable()}>
      <label class="xl-list-search">
        <Icon name="search" class="size-4 shrink-0" />
        <input
          type="search"
          placeholder={props.ctx.t("list.search")}
          aria-label={props.ctx.t("list.search")}
          value={typed()}
          onInput={(event) => lookFor(event.currentTarget.value)}
        />
      </label>
    </Show>
  );
  const switches = () => (
    <Show when={grouped() || hierarchical()}>
      <div class="xl-list-switches">
        <Show when={grouped()}>
          <div class="xl-list-switch">
            <button type="button" aria-pressed={boardOn() ? "true" : "false"} onClick={() => setBoardOn(true)}>
              {props.ctx.t("list.board")}
            </button>
            <button type="button" aria-pressed={boardOn() ? "false" : "true"} onClick={() => setBoardOn(false)}>
              {props.ctx.t("list.rows")}
            </button>
          </div>
        </Show>
        <Show when={hierarchical()}>
          <div class="xl-list-switch">
            <button type="button" aria-pressed={treeOn() ? "true" : "false"} onClick={() => setTreeOn(true)}>
              {props.ctx.t("list.tree")}
            </button>
            <button type="button" aria-pressed={treeOn() ? "false" : "true"} onClick={() => setTreeOn(false)}>
              {props.ctx.t("list.rows")}
            </button>
          </div>
        </Show>
      </div>
    </Show>
  );
  const below = (column: Column, row: Record<string, unknown>) => (
    <Show when={column.below ? row[column.below] : undefined}>
      {(under) => <span class="mt-0.5 block text-xs font-normal text-xl-muted lg:whitespace-normal">{String(under())}</span>}
    </Show>
  );
  const markOf = (column: Column, row: Record<string, unknown>) => (
    <Show when={column.mark ? row[column.mark] : undefined}>
      {(value) => (
        <span class="ms-2 inline-flex align-middle" aria-hidden="true">
          <Badge tone={toneOf(column.markTones, value()) ?? "info"}>
            {props.ctx.t((column.markPrefix ?? "") + String(value()))}
          </Badge>
        </span>
      )}
    </Show>
  );
  const foldButton = (item: { id: string; children: number }) => (
    <Show when={item.children > 0}>
      <button
        type="button"
        class="me-2 min-h-6 text-xs font-normal text-xl-muted"
        aria-expanded={collapsed().has(item.id) ? "false" : "true"}
        onClick={(event) => {
          event.stopPropagation();
          fold(item.id);
        }}
      >
        {collapsed().has(item.id) ? props.ctx.t("list.expand") : props.ctx.t("list.collapse")}
      </button>
    </Show>
  );
  // Under 640 px each row is drawn as a card (spec 213, 2A), by table.css,
  // from the same table: the first column is its title, the first column
  // after it that draws a state is its badge, the next two sit under it, and
  // what else the row holds follows, smaller, so a phone loses nothing the
  // table said. One drawing for every width, so a row is still a row to a
  // screen reader, to the keyboard and to a walk.
  const parts = createMemo(() => {
    const [, ...rest] = columns();
    const badge = rest.find((column) => column.tones != null);
    const others = rest.filter((column) => column !== badge);
    const place = new Map<Column, string>();
    if (badge) place.set(badge, "xl-cell-badge");
    others.forEach((column, index) => place.set(column, index < 2 ? "xl-cell-line" : "xl-cell-more"));
    return place;
  });
  const placeOf = (column: Column, index: number) => (index === 0 ? "xl-cell-title" : (parts().get(column) ?? ""));
  const table = () => (
    <div
      ref={scroller}
      class="xl-list-box overflow-x-auto"
      data-wide={wide() ? "" : undefined}
      tabindex={wide() ? 0 : undefined}
      role={wide() ? "region" : undefined}
      aria-label={wide() ? name() : undefined}
    >
      <Show when={fault()}>
        {(failure) => (
          <p
            role="alert"
            class="border-b border-xl-danger/20 bg-xl-danger-tint px-3.5 py-2.5 text-sm text-xl-danger"
          >
            {failure().code === "list.could_not_ask"
              ? props.ctx.t("list.could_not_ask")
              : refusalText(failure().code, failure().params)}
          </p>
        )}
      </Show>
      <Show when={p().build === "dashboards.save"}>
        <DashboardBuild ctx={props.ctx} />
      </Show>
      <Show when={!arranged() && typeof p().cards === "string"}>
        <DashboardCards component={props.component} ctx={props.ctx} />
      </Show>
      <Show when={!arranged() && typeof p().cards !== "string"}>
        <Show when={showBoard()} fallback={rowsTable()}>
          <Board component={props.component} ctx={props.ctx} rows={rows()} />
        </Show>
        <Show when={props.ctx.looking(key())}>
          <p role="status" class="p-3 text-sm text-xl-muted">{props.ctx.t("list.looking")}</p>
        </Show>
        <Show when={rows().length === 0 && !hasMore() && !props.ctx.looking(key()) && !waiting() && !fault() && !showBoard()}>
          <EmptyState words={props.ctx.t("list.empty")} action={emptyStateAction()} />
        </Show>
        <Show when={hasMore() && !props.ctx.looking(key())}>
          <div class="border-t border-xl-stroke p-3">
            <button type="button" class="xl-button" onClick={askMore}>
              {props.ctx.t("list.more")}
            </button>
          </div>
        </Show>
      </Show>
    </div>
  );
  // At a laptop's width the table takes the card and a long value wraps
  // inside its column rather than being cut short with an ellipsis. No column
  // is narrower than its heading's longest word or its widest badge: a list
  // that fits its card is not one more Tab stop and its header stays in view
  // as the page scrolls, and one with more columns than fit scrolls inside
  // the card (`data-wide`, table.css). Below `lg` it keeps its own width and
  // the box scrolls from the keyboard. A header breaks between words. The
  // roles are written out because a phone draws the rows as cards, and a
  // browser that is told a row is a grid can forget it is a row.
  // A surface may offer a write on individual rows. Only a row with
  // an id in the named field gets the button.
  type RowButton = { action: string; field: string; label: string; input?: Record<string, unknown> };
  const buttons = createMemo(() => {
    const list = [...((p().buttons as RowButton[] | undefined) ?? [])];
    if (p().buttonAction) {
      list.push({ action: String(p().buttonAction), field: String(p().buttonId), label: String(p().buttonLabel) });
    }
    return list.filter((button) => rows().some((row) => row[button.field]));
  });
  const hasButtons = () => buttons().length > 0;
  const rowsTable = () => (
    <table role="table" class="xl-list-table w-full border-collapse text-sm">
      <thead role="rowgroup">
        <tr role="row" class="text-start">
          <For each={columns()}>
            {(column) => (
              <th
                role="columnheader"
                class={`overflow-hidden px-3.5 py-2.5 text-xs font-semibold tracking-wide text-ellipsis whitespace-nowrap text-xl-muted uppercase lg:overflow-visible lg:text-clip lg:tracking-normal lg:whitespace-normal ${
                  isFigure(column) ? "xl-list-figure" : ""
                } ${columnKind(column, codes().has(column.field))}`}
                style={{ width: columnWidth(column, columns()) }}
              >
                {props.ctx.t(column.label)}
              </th>
            )}
          </For>
          <Show when={hasButtons()}>
            <th role="columnheader" class="sr-only">{buttons().map((button) => props.ctx.t(button.label)).join(" · ")}</th>
          </Show>
        </tr>
      </thead>
      <tbody role="rowgroup">
        <For each={drawn()} keyed={(item) => item.id}>
          {(item) => {
            const row = () => item().row;
            return (
              <tr
                role="row"
                class={clickable() ? "cursor-pointer" : ""}
                // What the row does, so a walk can open a screen and leave a
                // row whose action would change a record (spec 145).
                data-opens={opens()}
                onClick={() => openRow(row())}
              >
                <For each={columns()}>
                  {(column, index) => {
                    const shown = () => cell(column, row(), props.ctx);
                    return (
                      // A column that grows takes what is left and wraps; at a
                      // laptop's width every other column wraps too. A figure
                      // and a code stay on one line, so a sample's number is
                      // never broken in two. The first column of a list whose
                      // rows open something is the link.
                      <td
                        role="cell"
                        class={`overflow-hidden text-ellipsis ${placeOf(column, index())} ${columnKind(column, codes().has(column.field))} ${
                          isFigure(column)
                            ? "xl-list-figure"
                            : codes().has(column.field)
                              ? "xl-list-code"
                              : column.grow
                                ? "min-w-32 whitespace-normal lg:min-w-0"
                                : "whitespace-nowrap lg:whitespace-normal"
                        } ${index() === 0 && clickable() ? "font-semibold text-xl-blue" : "text-xl-navy"}`}
                        data-empty={index() > 0 && shown().text === "" ? "" : undefined}
                        style={
                          index() === 0 && item().depth > 0
                            ? { "padding-inline-start": `calc((3 + ${item().depth} * 4) * var(--safir-space))` }
                            : undefined
                        }
                      >
                        <Show when={index() === 0}>{foldButton(item())}</Show>
                        {/* On a phone a card names what each value under its
                            title is. Hidden from a screen reader, which hears
                            the column's header. */}
                        <Show when={phone() && index() > 0 && placeOf(column, index()) !== "xl-cell-badge"}>
                          <span class="xl-cell-label" aria-hidden="true">
                            {props.ctx.t(column.label)}
                          </span>
                        </Show>
                        {/* A row a person can open is opened by the thing in its
                            first cell, which is a button: Tab reaches it and
                            Enter or Space opens the record. The row's own click
                            stays for the mouse, on any other cell. */}
                        <Show
                          when={index() === 0 && clickable()}
                          fallback={
                            <>
                              <Cell shown={shown()} />
                              {markOf(column, row())}
                              {below(column, row())}
                            </>
                          }
                        >
                          <button
                            type="button"
                            class="min-h-6 w-full cursor-pointer text-start"
                            onClick={(event) => {
                              event.stopPropagation();
                              openRow(row());
                            }}
                          >
                            <Cell shown={shown()} />
                            {markOf(column, row())}
                            {below(column, row())}
                          </button>
                        </Show>
                      </td>
                    );
                  }}
                </For>
                <Show when={hasButtons()}>
                  <td role="cell" class="xl-cell-line">
                    <For each={buttons().filter((button) => row()[button.field])}>
                      {(button) => (
                      <button
                        type="button"
                        class="xl-button"
                        onClick={(event) => {
                          event.stopPropagation();
                          const surface = props.ctx.surface();
                          void props.ctx.send(button.action, { ...button.input, id: row()[button.field] }, surface ? `screen:${surface}` : undefined);
                        }}
                      >
                        {props.ctx.t(button.label)}
                      </button>
                      )}
                    </For>
                  </td>
                </Show>
              </tr>
            );
          }}
        </For>
        <Show when={waiting() || moreAsked()}>
          <For each={Array.from({ length: waiting() ? WAITING_ROWS : WAITING_MORE }, (_, index) => index)}>
            {() => (
              <tr class="xl-list-waiting" aria-hidden="true">
                <For each={columns()}>
                  {(_, index) => (
                    <td class={index() === 0 ? "xl-cell-title" : index() < 3 ? "xl-cell-line" : "xl-cell-more"}>
                      <div class="xl-skeleton" />
                    </td>
                  )}
                </For>
              </tr>
            )}
          </For>
        </Show>
      </tbody>
    </table>
  );

  return (
    <div>
      <Show
        when={listAction() !== ""}
        fallback={
          <Show when={searchable() || grouped() || hierarchical()}>
            <div class="xl-list-bar">
              {searchBox()}
              {switches()}
            </div>
          </Show>
        }
      >
        <ListArrange
          ctx={props.ctx}
          columns={columns}
          typed={typed}
          listKey={key}
          searchable={searchable}
          listAction={listAction}
          listInput={listInput}
          onArranged={setArranged}
          lead={searchBox}
          trail={switches}
        />
      </Show>
      {table()}
    </div>
  );
}

export { Table };
export type { Column };
