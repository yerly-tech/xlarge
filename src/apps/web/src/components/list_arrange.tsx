// A list's tools: grouping, pivot, measures and saved filters. Moved out of renderer.tsx (spec 213, 1D).
// Since 2A they sit in the list's one bar, each behind a button that opens what
// it held, and what is in force shows as a chip that one press takes away.

import { createSignal, onCleanup, untrack } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { refusalText } from "../i18n";
import { Icon } from "../icons";
import { token } from "../session";
import { minorUnits, workspace } from "../workspace";
import { type RenderContext } from "../renderer";
import { type Column } from "./table";

type GroupRow = { values?: unknown[]; count?: number; sums?: Record<string, string> };

type KeptFilter = {
  id: string;
  name: string;
  shared: boolean;
  mine?: boolean;
  version: number;
  spec?: {
    query?: string;
    by?: string[];
    pivot?: { row?: string; column?: string; measure?: string };
  };
};

function downloadCsv(text: string) {
  const blob = new Blob([text], { type: "text/csv;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = "pivot.csv";
  link.click();
  URL.revokeObjectURL(url);
}

let opened = 0;

/**
 * A button in a list's bar and what it opens (spec 213, 2A). The panel is a
 * popover, so it sits in the top layer: the card's clipped corners do not cut
 * it, a press outside or Escape closes it, and the button stays the one that
 * opens and closes it. It is placed under its button, inside the window.
 */
function Tool(props: {
  label: string;
  active: boolean;
  body: (close: () => void) => JSX.Element;
}): JSX.Element {
  opened += 1;
  const id = `xl-list-tool-${opened}`;
  const [open, setOpen] = createSignal(false);
  let button: HTMLButtonElement | undefined;
  let panel: HTMLDivElement | undefined;
  const place = () => {
    if (!button || !panel) return;
    const at = button.getBoundingClientRect();
    const margin = 8;
    const left = Math.max(margin, Math.min(at.left, window.innerWidth - panel.offsetWidth - margin));
    let top = at.bottom + 4;
    if (top + panel.offsetHeight > window.innerHeight - margin) {
      top = Math.max(margin, at.top - panel.offsetHeight - 4);
    }
    panel.style.left = `${left}px`;
    panel.style.top = `${top}px`;
  };
  const follow = () => {
    if (open()) place();
  };
  window.addEventListener("resize", follow);
  document.addEventListener("scroll", follow, true);
  onCleanup(() => {
    window.removeEventListener("resize", follow);
    document.removeEventListener("scroll", follow, true);
  });
  const close = () => {
    if (panel?.matches(":popover-open")) panel.hidePopover();
  };
  return (
    <>
      <button
        ref={(element) => (button = element)}
        type="button"
        class="xl-list-tool"
        popovertarget={id}
        aria-controls={id}
        aria-expanded={open() ? "true" : "false"}
        data-active={props.active ? "true" : undefined}
      >
        {props.label}
        <Icon name="chevron-down" class="size-4 shrink-0" />
      </button>
      <div
        ref={(element) => (panel = element)}
        id={id}
        popover="auto"
        role="dialog"
        aria-label={props.label}
        class="xl-list-popover"
        onToggle={(event) => {
          const shown = event.newState === "open";
          setOpen(shown);
          if (!shown) return;
          place();
          panel?.querySelector<HTMLElement>("select, input, button")?.focus();
        }}
      >
        {props.body(close)}
      </div>
    </>
  );
}

function asFilters(value: unknown): KeptFilter[] {
  if (!Array.isArray(value)) return [];
  return value.filter(
    (row): row is KeptFilter =>
      row != null &&
      typeof row === "object" &&
      typeof (row as KeptFilter).id === "string" &&
      typeof (row as KeptFilter).name === "string",
  );
}

/**
 * Group a list by one or two of its columns, and keep that as a filter
 * (spec 178). The rows come from the list the screen already read.
 */
function ListArrange(props: {
  ctx: RenderContext;
  columns: () => Column[];
  typed: () => string;
  listKey: () => string;
  searchable: () => boolean;
  listAction: () => string;
  listInput: () => Record<string, unknown>;
  onArranged: (shown: boolean) => void;
  /** What the bar holds before the tools: the list's search box. */
  lead: () => JSX.Element;
  /** What it holds after them: board or rows, tree or rows. */
  trail: () => JSX.Element;
}): JSX.Element {
  const [first, setFirst] = createSignal("");
  const [second, setSecond] = createSignal("");
  const [rowField, setRowField] = createSignal("");
  const [columnField, setColumnField] = createSignal("");
  const [measure, setMeasure] = createSignal("count");
  const [groups, setGroups] = createSignal<GroupRow[] | null>(null);
  const [pivotRows, setPivotRows] = createSignal<string[] | null>(null);
  const [pivotColumns, setPivotColumns] = createSignal<string[]>([]);
  const [pivotCells, setPivotCells] = createSignal<string[][]>([]);
  const [pivotMeasure, setPivotMeasure] = createSignal("count");
  const [pivotCsv, setPivotCsv] = createSignal("");
  const [partial, setPartial] = createSignal(false);
  const [kept, setKept] = createSignal<KeptFilter[]>([]);
  const [chosen, setChosen] = createSignal("");
  const [filterName, setFilterName] = createSignal("");
  const [fault, setFault] = createSignal("");
  // What is in force, as it was asked: the selects may have moved since.
  const [groupedBy, setGroupedBy] = createSignal<string[]>([]);
  const [pivotBy, setPivotBy] = createSignal<{ row: string; column: string } | null>(null);
  const fields = () => props.columns().filter((column) => column.field);
  const moneyFields = () =>
    props.columns().filter((column) => column.format === "money").map((column) => column.field);
  const canShare = () => {
    const role = workspace()?.person.role;
    return role === "owner" || role === "manager";
  };
  let arranging = 0;
  let reading = 0;
  const session = token();
  const context = untrack(() => props.ctx);
  const surface = untrack(context.surface);
  onCleanup(() => {
    context.filterLists.delete(load);
    arranging++;
    reading++;
  });
  const load = async () => {
    const turn = ++reading;
    if (!surface) return;
    const { answer } = await props.ctx.ask("filters.read", { surface });
    if (turn === reading) setKept(asFilters(answer?.filters));
  };
  context.filterLists.add(load);
  untrack(() => {
    void load();
  });
  // A write can finish after the list has been drawn again.
  const saved = (refused?: { code: string }) => {
    if (session !== token()) return false;
    const here = context.filterLists.has(load);
    if (refused) {
      if (here) setFault(refused.code);
      else context.tell(refused);
      return false;
    }
    if (here) setFault("");
    if (surface === context.surface()) {
      for (const read of context.filterLists) void read();
    }
    return true;
  };
  const show = (rows: GroupRow[] | null, part: boolean) => {
    setGroups(rows);
    if (rows != null) {
      setPivotRows(null);
      setPivotCsv("");
      setPivotBy(null);
    } else {
      setGroupedBy([]);
    }
    setPartial(part);
    props.onArranged(rows != null);
  };
  const listInput = () => {
    const input: Record<string, unknown> = { ...props.listInput() };
    const text = props.typed().trim();
    if (text) input.query = text;
    return input;
  };
  const runPivot = async (row: string, column: string, askedMeasure: string, input = listInput()) => {
    const turn = ++arranging;
    if (!row || !column) {
      setFault("");
      setPivotRows(null);
      setPivotCsv("");
      setPivotBy(null);
      props.onArranged(groups() != null);
      return;
    }
    const { answer, refused } = await props.ctx.ask("views.pivot", {
      action: props.listAction(),
      input,
      row,
      column,
      measure: askedMeasure,
    });
    if (turn !== arranging) return;
    if (refused) {
      setFault(refused.code);
      setPivotRows(null);
      setPivotCsv("");
      setPivotBy(null);
      props.onArranged(false);
      return;
    }
    setFault("");
    setGroups(null);
    const rows = Array.isArray(answer?.rows) ? (answer.rows as string[]) : [];
    const columns = Array.isArray(answer?.columns) ? (answer.columns as string[]) : [];
    const cells = Array.isArray(answer?.cells) ? (answer.cells as string[][]) : [];
    setPivotRows(rows);
    setPivotColumns(columns);
    setPivotCells(cells);
    setPivotMeasure(typeof answer?.measure === "string" ? answer.measure : askedMeasure);
    setPivotCsv(typeof answer?.csv === "string" ? answer.csv : "");
    setPartial(answer?.partial === true);
    setGroupedBy([]);
    setPivotBy({ row, column });
    props.onArranged(true);
  };
  const apply = async (by: string[], input = listInput()) => {
    const turn = ++arranging;
    if (by.length === 0) {
      setFault("");
      show(null, false);
      return;
    }
    const { answer, refused } = await props.ctx.ask("views.group", {
      action: props.listAction(),
      input,
      by,
      money: moneyFields(),
    });
    if (turn !== arranging) return;
    if (refused) {
      setFault(refused.code);
      show(null, false);
      return;
    }
    setFault("");
    const rows = Array.isArray(answer?.groups) ? (answer.groups as GroupRow[]) : [];
    show(rows, answer?.partial === true);
    setGroupedBy(by);
  };
  const useFilter = (id: string) => {
    setChosen(id);
    const found = kept().find((row) => row.id === id);
    if (!found) {
      void apply([]);
      return;
    }
    const query = found.spec?.query ?? "";
    props.ctx.setSearchText(props.listKey(), query);
    // The new search signal lands on the next turn. Group these same rows.
    const asked = { ...props.listInput() };
    if (query.trim()) asked.query = query.trim();
    if (props.searchable()) {
      props.ctx.narrow(props.listKey(), props.listAction(), asked);
    }
    const by = (found.spec?.by ?? []).filter((field) => field);
    setFirst(by[0] ?? "");
    setSecond(by[1] ?? "");
    const pivot = found.spec?.pivot;
    if (pivot?.row && pivot.column) {
      setRowField(pivot.row);
      setColumnField(pivot.column);
      setMeasure(pivot.measure || "count");
      void runPivot(pivot.row, pivot.column, pivot.measure || "count", asked);
      return;
    }
    void apply(by, asked);
  };
  const save = async () => {
    const name = filterName().trim();
    if (!surface || !name) return;
    const spec: Record<string, unknown> = {};
    const query = props.typed().trim();
    if (query) spec.query = query;
    const by = [first(), second()].filter((field) => field);
    if (by.length) spec.by = by;
    if (rowField() && columnField()) {
      spec.pivot = { row: rowField(), column: columnField(), measure: measure() };
    }
    const { refused } = await props.ctx.ask("filters.save", { surface, name, spec });
    if (saved(refused) && filterName().trim() === name) setFilterName("");
  };
  const chosenRow = () => kept().find((row) => row.id === chosen());
  const publish = async () => {
    const found = chosenRow();
    if (!found) return;
    const { refused } = await props.ctx.ask("filters.publish", { id: found.id, version: found.version });
    saved(refused);
  };
  const drop = async () => {
    const found = chosenRow();
    if (!found) return;
    const { refused } = await props.ctx.ask("filters.drop", { id: found.id, version: found.version });
    if (saved(refused) && chosen() === found.id) setChosen("");
  };
  const labelOf = (field: string) => {
    const column = props.columns().find((each) => each.field === field);
    return column ? props.ctx.t(column.label) : field;
  };
  const clearGroup = () => {
    setFirst("");
    setSecond("");
    void apply([]);
  };
  const clearPivot = () => {
    setRowField("");
    setColumnField("");
    setMeasure("count");
    void runPivot("", "", "count");
  };
  // A saved filter taken away takes away what it put in force: its words in
  // the search box, its grouping and its pivot.
  const clearSaved = () => {
    arranging++;
    const found = chosenRow();
    setChosen("");
    if (found?.spec?.query) {
      props.ctx.setSearchText(props.listKey(), "");
      if (props.searchable()) props.ctx.narrow(props.listKey(), props.listAction(), { ...props.listInput() });
    }
    setFirst("");
    setSecond("");
    setRowField("");
    setColumnField("");
    setMeasure("count");
    setFault("");
    setPivotRows(null);
    setPivotCsv("");
    setPivotBy(null);
    show(null, false);
  };
  const select = (
    label: string,
    current: () => string,
    choose: (field: string) => void,
    empty: string,
  ) => (
    <label>
      <span>{label}</span>
      <select
        class="xl-input"
        aria-label={label}
        value={current()}
        onChange={(event) => choose(event.currentTarget.value)}
      >
        <option value="">{empty}</option>
        <For each={fields()}>
          {(column) => <option value={column.field}>{props.ctx.t(column.label)}</option>}
        </For>
      </select>
    </label>
  );
  return (
    <>
      <div class="xl-list-bar">
        {props.lead()}
        <Tool
          label={props.ctx.t("list.group")}
          active={groups() != null}
          body={(close) => (
            <>
              {select(props.ctx.t("list.group_by"), first, setFirst, props.ctx.t("list.rows"))}
              {select(props.ctx.t("list.then_by"), second, setSecond, "—")}
              <div class="xl-list-popover-actions">
                <button
                  type="button"
                  class="xl-button"
                  onClick={() => {
                    void apply([first(), second()].filter((field) => field));
                    close();
                  }}
                >
                  {props.ctx.t("list.group")}
                </button>
              </div>
            </>
          )}
        />
        <Tool
          label={props.ctx.t("list.pivot")}
          active={pivotRows() != null}
          body={(close) => (
            <>
              {select(props.ctx.t("list.pivot_rows"), rowField, setRowField, "—")}
              {select(props.ctx.t("list.pivot_columns"), columnField, setColumnField, "—")}
              <label>
                <span>{props.ctx.t("list.measure")}</span>
                <select
                  class="xl-input"
                  aria-label={props.ctx.t("list.measure")}
                  value={measure()}
                  onChange={(event) => setMeasure(event.currentTarget.value)}
                >
                  <option value="count">{props.ctx.t("list.count")}</option>
                  <For each={moneyFields()}>
                    {(field) => (
                      <option value={`sum:${field}`}>
                        {props.ctx.t("list.sum")} · {labelOf(field)}
                      </option>
                    )}
                  </For>
                </select>
              </label>
              <div class="xl-list-popover-actions">
                <button
                  type="button"
                  class="xl-button"
                  onClick={() => {
                    void runPivot(rowField(), columnField(), measure());
                    close();
                  }}
                >
                  {props.ctx.t("list.pivot")}
                </button>
                <Show when={pivotCsv()}>
                  <button type="button" class="xl-button" onClick={() => downloadCsv(pivotCsv())}>
                    {props.ctx.t("list.export")}
                  </button>
                </Show>
              </div>
            </>
          )}
        />
        <Tool
          label={props.ctx.t("list.filters")}
          active={chosen() !== ""}
          body={(close) => (
            <>
              <label>
                <span>{props.ctx.t("list.filters")}</span>
                <select
                  class="xl-input"
                  aria-label={props.ctx.t("list.filters")}
                  value={chosen()}
                  onChange={(event) => {
                    useFilter(event.currentTarget.value);
                    close();
                  }}
                >
                  <option value="">—</option>
                  <For each={kept()}>
                    {(filter) => (
                      <option value={filter.id}>
                        {filter.name} ({filter.shared ? props.ctx.t("list.shared") : props.ctx.t("list.mine")})
                      </option>
                    )}
                  </For>
                </select>
              </label>
              <label>
                <span>{props.ctx.t("list.filter_name")}</span>
                <input
                  class="xl-input"
                  aria-label={props.ctx.t("list.filter_name")}
                  placeholder={props.ctx.t("list.filter_name")}
                  value={filterName()}
                  onInput={(event) => setFilterName(event.currentTarget.value)}
                />
              </label>
              <div class="xl-list-popover-actions">
                <button type="button" class="xl-button" onClick={() => void save()}>
                  {props.ctx.t("list.save_filter")}
                </button>
                <Show when={chosenRow()?.mine === true}>
                  <button type="button" class="xl-list-tool" onClick={() => void drop()}>
                    {props.ctx.t("list.drop")}
                  </button>
                </Show>
                <Show when={canShare() && chosenRow()?.mine === true && chosenRow()?.shared === false}>
                  <button type="button" class="xl-list-tool" onClick={() => void publish()}>
                    {props.ctx.t("list.publish")}
                  </button>
                </Show>
              </div>
            </>
          )}
        />
        {props.trail()}
      </div>
      <Show when={chosenRow() || groupedBy().length > 0 || pivotBy()}>
        <div class="xl-list-chips">
          <Show when={chosenRow()}>
            {(found) => (
              <button type="button" class="xl-list-chip" title={props.ctx.t("list.drop")} onClick={clearSaved}>
                {props.ctx.t("list.filters")}: {found().name}
                <Icon name="x" class="size-3.5 shrink-0" />
              </button>
            )}
          </Show>
          <Show when={!chosenRow() && groupedBy().length > 0}>
            <button type="button" class="xl-list-chip" title={props.ctx.t("list.drop")} onClick={clearGroup}>
              {props.ctx.t("list.group_by")}: {groupedBy().map(labelOf).join(" · ")}
              <Icon name="x" class="size-3.5 shrink-0" />
            </button>
          </Show>
          <Show when={!chosenRow() && pivotBy()}>
            {(by) => (
              <button type="button" class="xl-list-chip" title={props.ctx.t("list.drop")} onClick={clearPivot}>
                {props.ctx.t("list.pivot")}: {labelOf(by().row)} × {labelOf(by().column)}
                <Icon name="x" class="size-3.5 shrink-0" />
              </button>
            )}
          </Show>
        </div>
      </Show>
      <Show when={fault()}>
        <p role="alert" class="border-b border-xl-danger/20 bg-xl-danger-tint px-3.5 py-2.5 text-sm text-xl-danger">
          {refusalText(fault())}
        </p>
      </Show>
      <Show when={groups()}>
        {(rows) => (
          <>
            <Show when={partial()}>
              <p class="px-3.5 py-2 text-sm text-xl-muted">{props.ctx.t("list.partial")}</p>
            </Show>
            <table class="xl-list-table w-full border-collapse text-sm">
              <tbody>
                <Show when={rows().length === 0}>
                  <tr>
                    <td class="text-center text-xl-muted">{props.ctx.t("list.empty")}</td>
                  </tr>
                </Show>
                <For each={rows()}>
                  {(group) => (
                    <tr>
                      <td class="text-xl-navy">
                        {(group.values ?? [])
                          .map((value) => (value == null || value === "" ? props.ctx.t("list.ungrouped") : String(value)))
                          .join(" · ")}
                      </td>
                      <td class="xl-list-figure text-xl-muted">
                        {props.ctx.t("list.column_count", { count: String(group.count ?? 0) })}
                      </td>
                      <For each={moneyFields()}>
                        {(field) => (
                          <td class="xl-list-figure text-xl-navy">{minorUnits(group.sums?.[field])}</td>
                        )}
                      </For>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </>
        )}
      </Show>
      <Show when={pivotRows()}>
        {(rows) => (
          <>
            <Show when={partial()}>
              <p class="px-3.5 py-2 text-sm text-xl-muted">{props.ctx.t("list.partial")}</p>
            </Show>
            <table class="xl-list-table w-full border-collapse text-sm">
              <thead>
                <tr>
                  <th class="px-3.5 py-2 text-start font-medium text-xl-muted" />
                  <For each={pivotColumns()}>
                    {(column) => (
                      <th class="xl-list-figure px-3.5 py-2 font-medium">
                        {column === "" ? props.ctx.t("list.ungrouped") : column}
                      </th>
                    )}
                  </For>
                </tr>
              </thead>
              <tbody>
                <For each={rows()}>
                  {(row, index) => (
                    <tr>
                      <td class="text-xl-navy">{row === "" ? props.ctx.t("list.ungrouped") : row}</td>
                      <For each={pivotCells()[index()] ?? []}>
                        {(cell) => (
                          <td class="xl-list-figure text-xl-navy">
                            {pivotMeasure().startsWith("sum:") ? minorUnits(cell) : cell}
                          </td>
                        )}
                      </For>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </>
        )}
      </Show>
    </>
  );
}

export { ListArrange };
