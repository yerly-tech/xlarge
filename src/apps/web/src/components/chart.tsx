// A chart drawn by hand in SVG (spec 038). Moved out of renderer.tsx (spec 213, 1D).
// Spec 213, 3B: drawn in the seven series tokens, each mark (a point, a bar, a
// slice) reached from the keyboard in order with the focus ring, and named for
// a screen reader by its label and its value. Styled in styles/chart.css.

import { createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { toneOf, type Tone } from "../look";
import { type Props, value, shown } from "../renderer";
import { EmptyState } from "./empty";
import "../styles/chart.css";

/** A point a chart draws: a label, a height, and the caption when money brought one (spec 038). */
type Point = { label: string; value: number; caption?: string };

/** The points the data model holds, the ones with a number.
 *  A money caption stays the string. The number is only how tall the bar is. */
function pointsOf(raw: unknown): Point[] {
  if (!Array.isArray(raw)) return [];
  return raw.flatMap((entry) => {
    const point = (entry ?? {}) as Record<string, unknown>;
    const caption = typeof point.caption === "string" ? point.caption : undefined;
    const number = Number(caption ?? point.value);
    if (!Number.isFinite(number)) return [];
    return [{ label: String(point.label ?? ""), value: number, ...(caption ? { caption } : {}) }];
  });
}

/** The seven series tokens of spec 213 (1A), in their order, for a chart whose
 *  screen names no tones; written out whole for Tailwind to find (see `look.ts`).
 *  A share takes the colour of its place, so a share keeps its colour while
 *  the others around it change. */
const SERIES = [
  "text-xl-series-1",
  "text-xl-series-2",
  "text-xl-series-3",
  "text-xl-series-4",
  "text-xl-series-5",
  "text-xl-series-6",
  "text-xl-series-7",
] as const;
const TONE_TEXT: Record<Tone, string> = {
  neutral: "text-xl-muted",
  info: "text-xl-info",
  success: "text-xl-success",
  warning: "text-xl-warning",
  danger: "text-xl-danger",
};

/** A label's type size in CSS pixels: a line or bars is drawn one unit to a
 *  pixel, so its words are this size at every width (the type scale's 12). */
const LABEL_SIZE = 12;
/** A letter's width, in ems, for reading a label's width from its length:
 *  Inter's figures are 0.6 em or a little more, its small letters less, so
 *  this errs on the side of the room a label needs. */
const EM_PER_LETTER = 0.62;
/** How tall a line or standing bars are drawn: `h-48`. */
const PLOT_HEIGHT = 192;
/** A lying bar's row: its label, then its bar. */
const ROW = 36;
/** Room left between two labels under neighbouring bars. */
const LABEL_GAP = 2;

/** About how wide a label is drawn, in pixels. */
function labelWidth(label: string): number {
  return [...label].length * LABEL_SIZE * EM_PER_LETTER;
}

/** Bars stand up while the longest label fits under its bar, and lie down when
 *  it would not (spec 213, 3B): chosen from the length of the labels and the
 *  room each bar has, never from which screen or module drew them. */
function barsLie(labels: string[], slot: number): boolean {
  return labels.some((label) => labelWidth(label) > slot - LABEL_GAP);
}

/** A label cut to the room it has, with an ellipsis; the whole of it is in the
 *  mark's name, in the readout and in the table. */
function fitted(label: string, room: number): string {
  const letters = [...label];
  const most = Math.floor(room / (LABEL_SIZE * EM_PER_LETTER));
  return letters.length <= most ? label : `${letters.slice(0, Math.max(1, most - 1)).join("")}…`;
}

/** The sum of money captions, exactly: a caption is a decimal string (spec 038)
 *  and a float would lose its last cent. Undefined when one is not a decimal. */
function captionSum(captions: string[]): string | undefined {
  const parsed = captions.map((caption) => /^(-?)(\d+)(?:\.(\d+))?$/.exec(caption.trim()));
  if (parsed.some((match) => !match)) return undefined;
  const places = Math.max(0, ...parsed.map((match) => match?.[3]?.length ?? 0));
  let sum = 0n;
  for (const match of parsed) {
    if (!match) return undefined;
    const digits = BigInt(`${match[2]}${(match[3] ?? "").padEnd(places, "0")}`);
    sum += match[1] === "-" ? -digits : digits;
  }
  const negative = sum < 0n;
  const whole = (negative ? -sum : sum).toString().padStart(places + 1, "0");
  const cut = whole.length - places;
  return `${negative ? "-" : ""}${whole.slice(0, cut)}${places > 0 ? `.${whole.slice(cut)}` : ""}`;
}

/**
 * Numbers drawn (spec 038): a trend line, bars, a donut or a sparkline, as SVG
 * with no library. Every mark is a stop for the keyboard, named with its label
 * and its value; hovering or focusing one shows its value above the drawing;
 * and the numbers are in a table one press away, so nothing a chart says is
 * said only in colour or shape. Each chart is one series (the data model holds
 * one list of points), so a mark's name is its label and its value.
 */
function Chart(props: Props): JSX.Element {
  const p = () => props.component.properties ?? {};
  const points = createMemo(() => pointsOf(value(p().data, props.ctx)));
  const kind = () => String(p().kind);
  const named = (label: string) =>
    typeof p().labelPrefix === "string"
      ? props.ctx.t(`${String(p().labelPrefix)}${label}`)
      : typeof p().labelFormat === "string"
        ? shown(label, String(p().labelFormat))
        : label;
  // The caption when this point is money; otherwise the number. A float is not
  // what a person reads.
  const figure = (number: number, caption?: string) =>
    shown(caption ?? String(number), String(p().format ?? "number"));
  // A share in the tone its screen gives its label, or the colour of its place.
  // A tone the server gives always wins over a series colour.
  const colour = (point: Point, at: number) => {
    const tone = toneOf(p().tones, point.label);
    return tone ? TONE_TEXT[tone] : SERIES[at % SERIES.length]!;
  };
  // Bars and a line are one series: one colour, unless the screen gives tones.
  const single = (point: Point) => {
    const tone = toneOf(p().tones, point.label);
    return tone ? TONE_TEXT[tone] : SERIES[0];
  };
  const total = () => points().reduce((sum, point) => sum + point.value, 0);
  /** What the whole comes to, as a person reads it: the exact sum of the
   *  captions when the points are money. */
  const totalShown = () => {
    const captions = points().flatMap((point) => (point.caption === undefined ? [] : [point.caption]));
    const exact = captions.length === points().length && captions.length > 0 ? captionSum(captions) : undefined;
    return figure(total(), exact);
  };
  const highest = () => Math.max(1, ...points().map((point) => point.value));
  const highestCaption = () =>
    points().reduce<Point | undefined>(
      (best, point) => (!best || point.value > best.value ? point : best),
      undefined,
    )?.caption;
  // A donut's arcs: each share's length of the circle and where it starts.
  const round = 2 * Math.PI * 40;
  const arcs = createMemo(() => {
    let before = 0;
    return points().map((point, at) => {
      const share = total() > 0 ? (point.value / total()) * round : 0;
      const arc = { point, at, share, offset: before };
      before += share;
      return arc;
    });
  });
  /** A mark's name, read by a screen reader when it is focused. */
  const markName = (point: Point) => `${named(point.label)}: ${figure(point.value, point.caption)}`;
  const said = () => points().map(markName).join(", ");
  const title = () => (p().label ? props.ctx.t(String(p().label)) : "");

  // A line and bars are drawn one unit to a CSS pixel, at the width their box
  // has, so a label is 12 px on a phone as on a desk, and whether bars stand or
  // lie is read against the room they really have. 600 until the box is measured.
  const [wide, setWide] = createSignal(600);
  let watch: ResizeObserver | undefined;
  let frame = 0;
  const stop = () => {
    watch?.disconnect();
    cancelAnimationFrame(frame);
  };
  onCleanup(stop);
  createEffect(() => points().length, (count) => {
    if (!count) stop();
  });
  const measured = (box: HTMLDivElement) => {
    stop();
    // The width is taken on the next frame: bars that lie down make the box
    // taller, and a change inside the observer's own call is a loop to it.
    watch = new ResizeObserver(() => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        const width = Math.round(box.clientWidth);
        if (width > 0 && width !== wide()) setWide(width);
      });
    });
    watch.observe(box);
  };

  // The mark the keyboard is on, and the one under the pointer. The readout
  // shows the keyboard's first: a page that scrolls to a focused mark moves
  // another one under a pointer left where it was. A press of the pointer does
  // not focus a mark, so a pointer's hover is never held behind a focus.
  const [focused, setFocused] = createSignal<number | undefined>(undefined);
  const [hovered, setHovered] = createSignal<number | undefined>(undefined);
  const active = () => focused() ?? hovered();
  const readout = () => {
    const at = active();
    const point = at === undefined ? undefined : points()[at];
    return point ? markName(point) : "";
  };
  /** What makes a drawn shape a mark: a stop for the keyboard, in order, with
   *  its name, and the readout on hover and on focus. */
  const mark = (point: Point, at: () => number) => ({
    class: "xl-chart-mark",
    tabindex: "0",
    role: "img" as const,
    // A getter, so the name follows the language and the numbers.
    get "aria-label"() {
      return markName(point);
    },
    onPointerEnter: () => setHovered(at()),
    onPointerLeave: () => setHovered(undefined),
    onMouseDown: (event: MouseEvent) => event.preventDefault(),
    onFocus: () => setFocused(at()),
    onBlur: () => setFocused(undefined),
  });

  // Where a point sits in a box `width` by `height`.
  const placed = (at: number, point: Point, width: number, height: number, pad: number) => ({
    x: pad + (points().length < 2 ? 0 : (at * (width - 2 * pad)) / (points().length - 1)),
    y: height - pad - (point.value / highest()) * (height - 2 * pad),
  });
  // A line through the points, in a box `width` by `height`.
  const line = (width: number, height: number, pad: number) =>
    points()
      .map((point, at) => {
        const { x, y } = placed(at, point, width, height, pad);
        return `${x.toFixed(1)},${y.toFixed(1)}`;
      })
      .join(" ");

  const drawing = (): JSX.Element => {
    switch (kind()) {
      case "sparkline":
        // A tile's small line: one picture, its numbers in its name. Its tile
        // is the stop for the keyboard; the numbers are not a second set of stops.
        return (
          <svg viewBox="0 0 120 32" class="h-8 w-28 text-xl-series-1" role="img" aria-label={said()}>
            <polyline points={line(120, 32, 2)} fill="none" stroke="currentColor" stroke-width="2" />
          </svg>
        );
      case "line":
        return (
          <svg
            viewBox={`0 0 ${wide()} ${PLOT_HEIGHT}`}
            class="h-48 w-full"
            role="group"
            aria-label={title()}
            data-xl-chart="line"
          >
            <line x1="24" y1="24" x2={wide() - 24} y2="24" class="stroke-xl-stroke" stroke-dasharray="2 4" />
            <line x1="24" y1={PLOT_HEIGHT / 2} x2={wide() - 24} y2={PLOT_HEIGHT / 2} class="stroke-xl-stroke" stroke-dasharray="2 4" />
            <line x1="24" y1={PLOT_HEIGHT - 24} x2={wide() - 24} y2={PLOT_HEIGHT - 24} class="stroke-xl-faint" />
            <polyline
              points={line(wide(), PLOT_HEIGHT, 24)}
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linejoin="round"
              class={SERIES[0]}
            />
            <For each={points()}>
              {(point, at) => {
                const where = () => placed(at(), point, wide(), PLOT_HEIGHT, 24);
                return (
                  <g {...mark(point, at)}>
                    <circle cx={where().x} cy={where().y} r="14" class="xl-chart-hit" />
                    <circle cx={where().x} cy={where().y} r="8" class="xl-chart-ring xl-chart-ring-thin" />
                    <circle
                      cx={where().x}
                      cy={where().y}
                      r="4"
                      fill="currentColor"
                      class={`xl-chart-dot ${single(point)}`}
                    />
                  </g>
                );
              }}
            </For>
            <text x="24" y={PLOT_HEIGHT - 6} class="fill-xl-muted text-xl-12" aria-hidden="true">
              {named(points()[0]?.label ?? "")}
            </text>
            <text x={wide() - 24} y={PLOT_HEIGHT - 6} text-anchor="end" class="fill-xl-muted text-xl-12" aria-hidden="true">
              {named(points()[points().length - 1]?.label ?? "")}
            </text>
            <text x="24" y="14" class="fill-xl-muted text-xl-12" aria-hidden="true">
              {figure(highest(), highestCaption())}
            </text>
          </svg>
        );
      case "bars": {
        const slot = () => (wide() - 16) / Math.max(1, points().length);
        const lying = () => barsLie(points().map((point) => named(point.label)), slot());
        return (
          <Show
            when={lying()}
            fallback={
              <svg
                viewBox={`0 0 ${wide()} ${PLOT_HEIGHT}`}
                class="h-48 w-full"
                role="group"
                aria-label={title()}
                data-xl-chart="bars"
                data-xl-bars="standing"
              >
                <line x1="8" y1="160" x2={wide() - 8} y2="160" class="stroke-xl-faint" />
                <For each={points()}>
                  {(point, at) => {
                    const tall = () => (point.value / highest()) * 140;
                    const left = () => 8 + at() * slot();
                    return (
                      <g {...mark(point, at)}>
                        <rect x={left()} y="12" width={slot()} height="152" class="xl-chart-hit" />
                        <rect
                          x={left() + slot() * 0.15 - 3}
                          y={157 - tall()}
                          width={slot() * 0.7 + 6}
                          height={tall() + 6}
                          rx="5"
                          class="xl-chart-ring xl-chart-ring-thin"
                        />
                        <rect
                          x={left() + slot() * 0.15}
                          y={160 - tall()}
                          width={slot() * 0.7}
                          height={tall()}
                          rx="3"
                          fill="currentColor"
                          class={single(point)}
                        />
                        <text
                          x={left() + slot() / 2}
                          y="180"
                          text-anchor="middle"
                          class="fill-xl-muted text-xl-12"
                          aria-hidden="true"
                        >
                          {named(point.label)}
                        </text>
                      </g>
                    );
                  }}
                </For>
              </svg>
            }
          >
            {/* Lying down: each bar its own row, its label over it on the whole
                width, so a long label is read rather than run into the next. */}
            <svg
              viewBox={`0 0 ${wide()} ${8 + points().length * ROW}`}
              class="h-auto w-full"
              role="group"
              aria-label={title()}
              data-xl-chart="bars"
              data-xl-bars="lying"
            >
              <line x1="8" y1="4" x2="8" y2={4 + points().length * ROW} class="stroke-xl-faint" />
              <For each={points()}>
                {(point, at) => {
                  const top = () => 4 + at() * ROW;
                  const long = () => (point.value / highest()) * (wide() - 16);
                  return (
                    <g {...mark(point, at)}>
                      <rect x="8" y={top()} width={wide() - 16} height={ROW} class="xl-chart-hit" />
                      <rect
                        x="5"
                        y={top() + 17}
                        width={long() + 6}
                        height="18"
                        rx="5"
                        class="xl-chart-ring xl-chart-ring-thin"
                      />
                      <rect x="8" y={top() + 20} width={long()} height="12" rx="3" fill="currentColor" class={single(point)} />
                      <text x="12" y={top() + 14} class="fill-xl-muted text-xl-12" aria-hidden="true">
                        {fitted(named(point.label), wide() - 24)}
                      </text>
                    </g>
                  );
                }}
              </For>
            </svg>
          </Show>
        );
      }
      default: {
        // A donut: each share an arc of one circle, drawn by its dash, from
        // twelve o'clock; its total in the middle.
        return (
          <div class="flex flex-wrap items-center gap-5">
            <svg viewBox="0 0 120 120" class="size-32 shrink-0" role="group" aria-label={title()} data-xl-chart="donut">
              <g transform="rotate(-90 60 60)">
                <circle cx="60" cy="60" r="40" fill="none" stroke-width="16" class="text-xl-field" stroke="currentColor" />
                <For each={arcs()}>
                  {(arc) => (
                    <g {...mark(arc.point, () => arc.at)}>
                      <circle
                        cx="60"
                        cy="60"
                        r="40"
                        stroke-width="21"
                        class="xl-chart-ring"
                        stroke-dasharray={`${arc.share} ${round - arc.share}`}
                        stroke-dashoffset={-arc.offset}
                      />
                      <circle
                        cx="60"
                        cy="60"
                        r="40"
                        fill="none"
                        stroke-width="16"
                        stroke="currentColor"
                        class={colour(arc.point, arc.at)}
                        stroke-dasharray={`${arc.share} ${round - arc.share}`}
                        stroke-dashoffset={-arc.offset}
                      />
                    </g>
                  )}
                </For>
              </g>
              <text
                x="60"
                y="60"
                text-anchor="middle"
                dominant-baseline="central"
                class="fill-xl-navy font-bold tabular-nums"
                font-size={String(Math.min(22, 52 / Math.max(1, [...totalShown()].length * 0.6)))}
                data-xl-chart-total=""
              >
                {totalShown()}
              </text>
            </svg>
            <ul class="flex min-w-0 flex-col gap-1.5 text-sm">
              <For each={points()}>
                {(point, at) => (
                  <li class="xl-chart-key flex items-center gap-2" data-active={active() === at() ? "" : undefined}>
                    <span class={`size-2.5 shrink-0 rounded-full bg-current ${colour(point, at())}`} />
                    <span class="text-xl-muted">{named(point.label)}</span>
                    <span class="ms-auto ps-3 font-semibold tabular-nums text-xl-navy">{figure(point.value, point.caption)}</span>
                  </li>
                )}
              </For>
            </ul>
          </div>
        );
      }
    }
  };

  return (
    <figure class={kind() === "sparkline" ? "xl-card xl-chart flex items-end justify-between gap-4 p-5" : "xl-card xl-chart p-5"}>
      <Show
        when={kind() === "sparkline"}
        fallback={
          <figcaption class="text-sm font-semibold text-xl-navy">{title()}</figcaption>
        }
      >
        <div class="min-w-0">
          <p class="text-3xl font-bold tracking-tight tabular-nums text-xl-navy">
            {figure(
              p().sum === true ? total() : (points()[points().length - 1]?.value ?? 0),
              p().sum === true ? undefined : points()[points().length - 1]?.caption,
            )}
          </p>
          <figcaption class="mt-1 text-sm text-xl-muted">{title()}</figcaption>
        </div>
      </Show>
      <Show when={kind() !== "sparkline" && points().length > 0}>
        {/* The value of the mark under the pointer or the keyboard. A screen
            reader hears it from the mark's own name, so it is hidden from one. */}
        <p class="xl-chart-readout" aria-hidden="true" data-xl-chart-readout="">
          {readout()}
        </p>
      </Show>
      <Show
        when={points().length > 0}
        fallback={
          kind() === "sparkline" ? (
            <p class="text-sm text-xl-faint">{props.ctx.t("chart.nothing")}</p>
          ) : (
            <EmptyState words={props.ctx.t("chart.nothing")} />
          )
        }
      >
        <div class="xl-chart-plot" ref={measured}>
          {drawing()}
        </div>
      </Show>
      <Show when={kind() !== "sparkline" && points().length > 0}>
        <details class="mt-3 text-xs text-xl-muted">
          <summary class="cursor-pointer">{props.ctx.t("chart.numbers")}</summary>
          <table class="mt-2 w-full">
            <tbody>
              <For each={points()}>
                {(point) => (
                  <tr>
                    <td class="py-0.5">{named(point.label)}</td>
                    <td class="py-0.5 text-end tabular-nums">{figure(point.value, point.caption)}</td>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
        </details>
      </Show>
    </figure>
  );
}

export { Chart };
