// The report surface YerlyBot draws in the bubble (spec 148, part D).
//
// A report leaves the server as a shape — columns, rows, a view, and the
// conditions as chips — never as HTML or a query. The chips are the point:
// the person reads what was asked and changes it here, and the next run is the
// same report with their change, through `report.run` as them. No model is
// called, and the model was never shown a row.

import { For, Show, type JSX } from "@solidjs/web";
import { createEffect, createSignal } from "solid-js";
import { t } from "./i18n";
import { headers } from "./session";
import { toServer } from "./door";
import { request } from "./request";
import { barFigure } from "./figures";
import { count, decimal, money, moment } from "./workspace";

export type ReportColumn = {
  field: string;
  label: string;
  numeric?: boolean;
  kind?: string;
  of?: string | null;
};

export type ReportChip = {
  kind: "filter" | "period" | "group" | "measure" | "sort" | string;
  field?: string | null;
  label: string;
  op?: string | null;
  value?: unknown;
  from?: string | null;
  to?: string | null;
  fn?: string | null;
  desc?: boolean | null;
};

export type Report = {
  surface: "report";
  source: string;
  title: string;
  view: "table" | "bar" | "line" | "number";
  columns: ReportColumn[];
  rows: Record<string, unknown>[];
  count: number;
  value?: unknown;
  chips: ReportChip[];
  input: Record<string, unknown>;
};

type Answer = { ok: boolean; body: Record<string, unknown> };

/** Run the report as the person, with the change a chip made. */
async function run(input: Record<string, unknown>): Promise<Answer> {
  try {
    const response = await request(toServer("/api/v1/action"), {
      method: "POST",
      headers: headers(),
      body: JSON.stringify({ surfaceId: "", action: "report.run", context: input }),
    });
    return { ok: response.ok, body: (await response.json()) as Record<string, unknown> };
  } catch {
    return { ok: false, body: { code: "report.failed" } };
  }
}

function text(value: unknown): string {
  if (value === null || value === undefined) return "";
  if (typeof value === "object") return JSON.stringify(value);
  return String(value);
}

/** A report's cell in the form its kind asks for: money keeps the currency's
 *  places, a number is grouped, and a day is the workspace's. A model's report
 *  and a screen's table therefore show one figure the same way. Money names
 *  the row's own currency where the report carries one; a sum that does not
 *  cannot wear a single symbol, so it keeps the figure and no code. */
function formatted(value: unknown, kind?: string, currency?: string): string {
  if (value === null || value === undefined) return "";
  switch (kind) {
    case "money":
      return currency ? money(value, currency) : decimal(value);
    case "number":
      return count(value);
    case "decimal":
      return decimal(value);
    case "date":
      return moment(value, false);
    case "datetime":
      return moment(value, true);
    default:
      return text(value);
  }
}

/** The currency a report row carries, when it carries one. */
function currencyOf(row: Record<string, unknown> | undefined): string | undefined {
  const code = row?.currency;
  return typeof code === "string" && code !== "" ? code : undefined;
}

function label(column: ReportColumn): string {
  return column.of ? `${t(column.label)} · ${t(column.of)}` : t(column.label);
}

function chipText(chip: ReportChip): string {
  switch (chip.kind) {
    case "filter":
      return `${t(chip.label)} ${t(`report.op.${chip.op ?? "eq"}`)} ${text(chip.value)}`;
    case "period":
      return `${t("report.period")}: ${chip.from ?? ""} – ${chip.to ?? ""}`;
    case "measure":
      return `${t(`report.measure.${chip.fn ?? "count"}`)} ${chip.field ? t(chip.label) : ""}`;
    case "sort":
      return `${t(chip.label)} ${chip.desc ? "↓" : "↑"}`;
    default:
      return t(chip.label);
  }
}

/** The four shapes. Numbers right, words left, and nothing drawn from a value
 *  as markup: React/Solid escapes every cell. */
export function ReportCard(props: { report: Report }) {
  const [shown, setShown] = createSignal<Report>(props.report);
  const [busy, setBusy] = createSignal(false);
  const [failed, setFailed] = createSignal<string | null>(null);
  createEffect(
    () => props.report,
    (report) => {
      setShown(report);
    },
  );

  function copy(): Record<string, unknown> {
    return structuredClone(shown().input) as Record<string, unknown>;
  }

  async function again(input: Record<string, unknown>): Promise<void> {
    if (busy()) return;
    setBusy(true);
    setFailed(null);
    const answer = await run(input);
    setBusy(false);
    if (!answer.ok) {
      setFailed(typeof answer.body.code === "string" ? answer.body.code : "report.failed");
      return;
    }
    setShown(answer.body as unknown as Report);
  }

  function without(chip: ReportChip, at: number): Record<string, unknown> {
    const input = copy();
    if (chip.kind === "filter") {
      const filters = Array.isArray(input.filters) ? [...(input.filters as unknown[])] : [];
      filters.splice(at, 1);
      input.filters = filters;
    } else if (chip.kind === "period") {
      delete input.period;
    } else if (chip.kind === "group") {
      const names = (Array.isArray(input.group_by)
        ? (input.group_by as string[])
        : input.group_by
          ? [input.group_by as string]
          : []
      ).filter((field) => field !== chip.field);
      if (names.length) input.group_by = names;
      else delete input.group_by;
    } else if (chip.kind === "measure") {
      const measures = Array.isArray(input.measures) ? [...(input.measures as unknown[])] : [];
      const measureAt = shown()
        .chips.slice(0, at)
        .filter((each) => each.kind === "measure").length;
      measures.splice(measureAt, 1);
      input.measures = measures;
    } else if (chip.kind === "sort") {
      delete input.sort;
    }
    return input;
  }

  function changeFilter(chip: ReportChip, at: number, raw: string): void {
    const input = copy();
    const filters = Array.isArray(input.filters) ? [...(input.filters as Record<string, unknown>[])] : [];
    const filter = { ...(filters[at] ?? {}) };
    const wasNumber = typeof chip.value === "number";
    filter.value = wasNumber && raw.trim() !== "" && Number.isFinite(Number(raw)) ? Number(raw) : raw;
    delete filter.ref;
    filters[at] = filter;
    input.filters = filters;
    void again(input);
  }

  function changePeriod(value: string): void {
    const input = copy();
    if (value === "") delete input.period;
    else input.period = value;
    void again(input);
  }

  const values = (): { x: string; y: number; label: string }[] => {
    const report = shown();
    const column = report.columns.find((entry) => entry.numeric) ?? report.columns[0];
    const field = column?.field ?? "";
    return report.rows.map((row) => {
      const figured = barFigure(row[field], (value) => formatted(value, column?.kind, currencyOf(row)));
      return {
        x: text(row[report.columns[0]?.field ?? ""]),
        y: figured.height,
        label: figured.label,
      };
    });
  };

  const largest = (): number => Math.max(1, ...values().map((point) => Math.abs(point.y)));

  const linePoints = (): string => {
    const points = values();
    if (points.length < 2) return "";
    const top = largest();
    return points
      .map((point, at) => {
        const x = (at / Math.max(1, points.length - 1)) * 100;
        const y = 38 - (Math.max(0, point.y) / top) * 34;
        return `${x.toFixed(2)},${y.toFixed(2)}`;
      })
      .join(" ");
  };

  const shape = (): JSX.Element => {
    const report = shown();
    if (report.view === "number") {
      const value = report.value ?? (report.columns[0] ? report.rows[0]?.[report.columns[0].field] : null);
      return (
        <p class="py-3 text-3xl font-bold text-xl-navy" aria-label={t("report.view.number")}>
          {formatted(value, report.columns[0]?.kind, currencyOf(report.rows[0]))}
        </p>
      );
    }
    if (report.view === "bar") {
      const top = largest();
      const points = values();
      return (
        <div class="flex min-w-0 flex-col gap-1.5 py-2" role="img" aria-label={t("report.view.bar")}>
          <For each={points}>
            {(point) => (
              <div class="flex min-w-0 items-center gap-2 text-xs">
                <span class="w-24 min-w-0 shrink truncate text-xl-muted" title={point.x}>{point.x}</span>
                <span class="flex h-3 min-w-0 flex-1">
                  <span
                    class="block h-3 max-w-full rounded bg-xl-blue"
                    style={{ width: `${Math.max(2, (Math.abs(point.y) / top) * 100)}%` }}
                  />
                </span>
                <span class="shrink-0 text-xl-navy">{point.label}</span>
              </div>
            )}
          </For>
        </div>
      );
    }
    if (report.view === "line") {
      const x = report.columns[0];
      const y = report.columns.find((column) => column.numeric) ?? report.columns[0];
      const points = report.rows.map((row) => ({
        x: text(x ? row[x.field] : ""),
        y: y ? formatted(row[y.field], y.kind, currencyOf(row)) : "",
      }));
      return (
        <>
          <svg class="my-2 w-full" viewBox="0 0 100 40" role="img" aria-label={t("report.view.line")}>
            <polyline fill="none" stroke="currentColor" stroke-width="1.5" points={linePoints()} class="text-xl-blue" />
          </svg>
          <div class="sr-only">
            <table>
              <caption>{t("report.view.line")}</caption>
              <thead>
                <tr>
                  <th>{x ? label(x) : ""}</th>
                  <th>{y ? label(y) : ""}</th>
                </tr>
              </thead>
              <tbody>
                <For each={points}>
                  {(point) => (
                    <tr>
                      <td>{point.x}</td>
                      <td>{point.y}</td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </div>
        </>
      );
    }
    return (
      <div class="overflow-x-auto py-2">
        <table class="w-full border-collapse text-start text-xs">
          <thead>
            <tr>
              <For each={report.columns}>
                {(column) => (
                  <th class={`border-b border-xl-stroke px-2 py-1.5 font-semibold text-xl-muted ${column.numeric ? "text-end" : ""}`}>
                    {label(column)}
                  </th>
                )}
              </For>
            </tr>
          </thead>
          <tbody>
            <For each={report.rows}>
              {(row) => (
                <tr>
                  <For each={report.columns}>
                    {(column) => (
                      <td class={`border-b border-xl-stroke px-2 py-1.5 text-xl-navy ${column.numeric ? "text-end" : ""}`}>
                        {formatted(row[column.field], column.kind, currencyOf(row))}
                      </td>
                    )}
                  </For>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </div>
    );
  };

  return (
    <section class="xl-card flex min-w-0 flex-col gap-2 p-3" aria-label={t(shown().title)}>
      <div class="flex items-baseline justify-between gap-2">
        <h3 class="text-sm font-semibold text-xl-navy">{t(shown().title)}</h3>
        <span class="shrink-0 text-xs text-xl-muted">
          {t(`report.view.${shown().view}`)} · {shown().count}
        </span>
      </div>
      <div class="flex flex-wrap gap-1.5" role="group" aria-label={t("report.period")}>
        {/* A report can filter one field twice. Keep the controls of unchanged conditions. */}
        <For each={shown().chips} keyed={(chip) => JSON.stringify(chip)}>
          {(chip, at) => (
            <span class="inline-flex items-center gap-1 rounded-full border border-xl-stroke bg-xl-field px-2 py-1 text-xs text-xl-navy">
              <Show
                when={chip().kind === "filter" && chip().op !== "is_empty" && chip().value !== null && typeof chip().value !== "object"}
                fallback={<span>{chipText(chip())}</span>}
              >
                <span>{t(chip().label)} {t(`report.op.${chip().op ?? "eq"}`)}</span>
                <input
                  class="w-20 rounded bg-transparent px-1 text-xs text-xl-navy outline-none focus:bg-xl-card"
                  value={text(chip().value)}
                  aria-label={t(chip().label)}
                  onChange={(event) => changeFilter(chip(), at(), event.currentTarget.value)}
                />
              </Show>
              <Show when={chip().kind === "period"}>
                <select
                  class="bg-transparent text-xs text-xl-navy outline-none"
                  value=""
                  aria-label={t("report.period")}
                  onChange={(event) => changePeriod(event.currentTarget.value)}
                >
                  <option value="">{chip().from} – {chip().to}</option>
                  <For each={["today", "tomorrow", "yesterday", "this_week", "last_week", "this_month", "last_month", "this_year", "last_year"]}>
                    {(period) => <option value={period}>{t(`report.period.${period}`)}</option>}
                  </For>
                </select>
              </Show>
              <button
                type="button"
                class="cursor-pointer px-0.5 text-xl-faint hover:text-xl-navy"
                aria-label={t("report.chip.remove")}
                title={t("report.chip.remove")}
                onClick={() => void again(without(chip(), at()))}
              >
                ×
              </button>
            </span>
          )}
        </For>
      </div>
      <Show when={failed()}>
        {(code) => <p class="text-xs text-xl-navy" role="status">{t(code())}</p>}
      </Show>
      <Show when={busy()}>
        <p class="text-xs text-xl-muted" aria-busy="true">{t("helper.asking")}</p>
      </Show>
      {shape()}
    </section>
  );
}
