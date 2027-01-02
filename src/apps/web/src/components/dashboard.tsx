// A dashboard's cards, and building one (spec 178). Moved out of renderer.tsx (spec 213, 1D).
// Spec 213, 3A: the cards are tiles on the summary grid (styles/dashboard.css).

import { createMemo, createSignal } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { type Component } from "../protocol";
import { basePlaces, count, minorUnits } from "../workspace";
import { moneyChartPoints } from "../figures";
import { type RenderContext, value } from "../renderer";
import { Chart } from "./chart";
import { isNought } from "./metric";

/** Chart points are whole minor currency units. The caption stays that string; the number is only the height. */
function chartPoints(card: Record<string, unknown>): unknown {
  const raw = Array.isArray(card.points) ? card.points : [];
  if (card.format !== "money") return raw;
  return moneyChartPoints(raw, basePlaces());
}

/** A card title or a dashboard name: a dictionary code is translated, a name
 *  the person typed is shown as they typed it. */
function saidName(text: unknown, t: RenderContext["t"]): string {
  const name = String(text ?? "");
  return name.includes(".") ? t(name) : name;
}

/** The cards of one dashboard (spec 178). A number, a chart, a short list,
 *  or a formula. A list is already read on the server. A formula is whole
 *  minor currency units, or unknown when the books cannot answer. */
function DashboardCards(props: { component: Component; ctx: RenderContext }): JSX.Element {
  const p = () => props.component.properties ?? {};
  const board = () => {
    const raw = value(p().board, props.ctx);
    return raw != null && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  };
  const cards = createMemo(() => {
    const raw = value(p().cards, props.ctx);
    return Array.isArray(raw)
      ? raw.filter((row): row is Record<string, unknown> => row != null && typeof row === "object")
      : [];
  });
  const figure = (card: Record<string, unknown>) =>
    card.format === "money" ? minorUnits(card.value) : count(card.value ?? 0);
  const drop = () => {
    const found = board();
    if (found.ready === true || found.id == null || found.version == null) return;
    void props.ctx.send("dashboards.drop", { id: found.id, version: found.version }, "screen:shell.boards");
  };
  // Each card is a tile on the twelve-column grid of a summary screen (spec
  // 213, 3A): a number a quarter, a chart or a list a half. A chart is drawn
  // as itself, the card it already is, never inside another one.
  const span = (card: Record<string, unknown>) =>
    card.kind === "chart" || card.kind === "list"
      ? { "--xl-span-wide": "6", "--xl-span-middle": "12" }
      : { "--xl-span-wide": "3", "--xl-span-middle": "6" };
  // A count of nought is said in words, as a Metric's is; money stays a figure.
  const nought = (card: Record<string, unknown>) => card.kind === "number" && isNought(card.value, card.format === "money" ? "money" : "number");
  return (
    <section class="xl-group" data-xl-group="">
      <div class="xl-group-head">
        <h2 class="xl-group-title">{saidName(board().name, props.ctx.t)}</h2>
        <span class="xl-group-gap" />
        <Show when={board().ready !== true && board().id != null}>
          <button type="button" class="xl-button" onClick={drop}>
            {props.ctx.t("dashboards.action.drop")}
          </button>
        </Show>
      </div>
      <Show
        when={cards().length > 0}
        fallback={<p class="px-4 py-10 text-center text-sm text-xl-muted">{props.ctx.t("dashboards.empty")}</p>}
      >
        <div class="xl-board" data-xl-board="">
          <For each={cards()}>
            {(card) => (
              <div class="xl-span flex flex-col gap-2" style={span(card)}>
                <Show
                  when={card.refused !== true && card.kind === "chart"}
                  fallback={
                    <article class="xl-card xl-tile" data-xl-tile="">
                      <h3 class="xl-tile-label font-semibold">{saidName(card.title, props.ctx.t)}</h3>
                      <Show when={card.refused === true}>
                        <p class="text-sm text-xl-muted">{props.ctx.t("dashboards.refused")}</p>
                      </Show>
                      <Show when={card.refused !== true && (card.kind === "number" || card.kind === "formula")}>
                        <Show
                          when={card.unknown === true}
                          fallback={
                            <Show
                              when={!nought(card)}
                              fallback={
                                <p class="xl-tile-none" data-xl-tile-none="">
                                  {props.ctx.t("list.empty")}
                                </p>
                              }
                            >
                              <p class="xl-tile-figure">{figure(card)}</p>
                            </Show>
                          }
                        >
                          <p class="text-sm text-xl-muted">{props.ctx.t("dashboards.unknown")}</p>
                        </Show>
                      </Show>
                      <Show when={card.refused !== true && card.kind === "list"}>
                        <table class="w-full border-collapse text-sm">
                          <thead>
                            <tr class="text-start">
                              <For each={Array.isArray(card.columns) ? (card.columns as string[]) : []}>
                                {(column) => (
                                  <th class="border-b border-xl-stroke px-2 py-1 text-xs font-semibold text-xl-muted">
                                    {column}
                                  </th>
                                )}
                              </For>
                            </tr>
                          </thead>
                          <tbody>
                            <For each={Array.isArray(card.rows) ? (card.rows as Record<string, unknown>[]) : []}>
                              {(row) => (
                                <tr class="border-b border-xl-stroke last:border-b-0">
                                  <For each={Array.isArray(card.columns) ? (card.columns as string[]) : []}>
                                    {(column) => <td class="px-2 py-1 text-xl-navy">{String(row[column] ?? "")}</td>}
                                  </For>
                                </tr>
                              )}
                            </For>
                          </tbody>
                        </table>
                      </Show>
                      <Show when={card.partial === true}>
                        <p class="text-xs text-xl-muted">{props.ctx.t("list.partial")}</p>
                      </Show>
                    </article>
                  }
                >
                  <Chart
                    component={{
                      id: "card-chart",
                      componentType: "Chart",
                      properties: {
                        data: chartPoints(card),
                        kind: "bars",
                        format: card.format === "money" ? "money" : "number",
                        label: saidName(card.title, props.ctx.t),
                      },
                    }}
                    ctx={props.ctx}
                  />
                  <Show when={card.partial === true}>
                    <p class="text-xs text-xl-muted">{props.ctx.t("list.partial")}</p>
                  </Show>
                </Show>
              </div>
            )}
          </For>
        </div>
      </Show>
    </section>
  );
}

/** Build a dashboard from cards, then save it as this person's own (spec 178). */
function DashboardBuild(props: { ctx: RenderContext }): JSX.Element {
  const [name, setName] = createSignal("");
  const [title, setTitle] = createSignal("");
  const [kind, setKind] = createSignal("number");
  const [action, setAction] = createSignal("");
  const [measure, setMeasure] = createSignal("count");
  const [by, setBy] = createSignal("");
  const [columns, setColumns] = createSignal("");
  const [formula, setFormula] = createSignal("");
  const [cards, setCards] = createSignal<Record<string, unknown>[]>([]);
  const add = () => {
    const formulaCard = kind() === "formula";
    const card: Record<string, unknown> = {
      kind: kind(),
      title: title().trim(),
      action: formulaCard ? "" : action().trim(),
      measure: formulaCard ? "count" : measure().trim() || "count",
    };
    if (formulaCard) card.formula = formula().trim();
    if (by().trim()) card.by = by().trim();
    const named = columns()
      .split(",")
      .map((column) => column.trim())
      .filter((column) => column !== "");
    if (named.length > 0) card.columns = named;
    setCards([...cards(), card]);
    setTitle("");
    setFormula("");
  };
  const save = async () => {
    const went = await props.ctx.send("dashboards.save", { name: name().trim(), cards: cards() }, "screen:shell.boards");
    if (went) setCards([]);
  };
  return (
    <div class="flex flex-col gap-2 border-b border-xl-stroke px-3.5 py-3">
      <div class="grid gap-2 sm:grid-cols-2">
        <input
          class="xl-input"
          aria-label={props.ctx.t("dashboards.field.name")}
          placeholder={props.ctx.t("dashboards.field.name")}
          value={name()}
          onInput={(event) => setName(event.currentTarget.value)}
        />
        <input
          class="xl-input"
          aria-label={props.ctx.t("dashboards.field.title")}
          placeholder={props.ctx.t("dashboards.field.title")}
          value={title()}
          onInput={(event) => setTitle(event.currentTarget.value)}
        />
        <select
          class="xl-input"
          aria-label={props.ctx.t("dashboards.field.kind")}
          value={kind()}
          onChange={(event) => setKind(event.currentTarget.value)}
        >
          <option value="number">{props.ctx.t("dashboards.kind.number")}</option>
          <option value="chart">{props.ctx.t("dashboards.kind.chart")}</option>
          <option value="list">{props.ctx.t("dashboards.kind.list")}</option>
          <option value="formula">{props.ctx.t("dashboards.kind.formula")}</option>
        </select>
        <input
          class="xl-input"
          aria-label={props.ctx.t("dashboards.field.formula")}
          placeholder={props.ctx.t("dashboards.field.formula")}
          value={formula()}
          onInput={(event) => setFormula(event.currentTarget.value)}
        />
        <input
          class="xl-input"
          aria-label={props.ctx.t("dashboards.field.action")}
          placeholder={props.ctx.t("dashboards.field.action")}
          value={action()}
          onInput={(event) => setAction(event.currentTarget.value)}
        />
        <input
          class="xl-input"
          aria-label={props.ctx.t("dashboards.field.measure")}
          placeholder={props.ctx.t("dashboards.field.measure")}
          value={measure()}
          onInput={(event) => setMeasure(event.currentTarget.value)}
        />
        <input
          class="xl-input"
          aria-label={props.ctx.t("dashboards.field.by")}
          placeholder={props.ctx.t("dashboards.field.by")}
          value={by()}
          onInput={(event) => setBy(event.currentTarget.value)}
        />
        <input
          class="xl-input"
          aria-label={props.ctx.t("dashboards.field.columns")}
          placeholder={props.ctx.t("dashboards.field.columns")}
          value={columns()}
          onInput={(event) => setColumns(event.currentTarget.value)}
        />
      </div>
      <Show when={kind() === "formula"}>
        <p class="text-sm">{props.ctx.t("dashboards.help.formula")}</p>
      </Show>
      <div class="flex flex-wrap gap-2">
        <button type="button" class="xl-button" onClick={add}>
          {props.ctx.t("dashboards.action.add")}
        </button>
        <button type="button" class="xl-button" onClick={() => void save()}>
          {props.ctx.t("dashboards.action.save")}
        </button>
      </div>
      <Show when={cards().length > 0}>
        <ul class="text-sm text-xl-muted">
          <For each={cards()}>{(card) => <li>{saidName(card.title, props.ctx.t)}</li>}</For>
        </ul>
      </Show>
    </div>
  );
}

export { DashboardCards, DashboardBuild };
