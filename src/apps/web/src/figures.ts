// Money a chart prints.
//
// The caption is the kuruş string. A float is only the bar's height: past
// 2^53 the integer is no longer exact, and the caption would round.

/** How many places each currency has, as the server's list says. Only the
 *  codes that have not two are in it. */
let known: Record<string, number> | undefined;

/** Keep what the server said about currencies when it described itself. */
export function learnPlaces(places: Record<string, number> | undefined): void {
  known = places;
}

/** How many decimal places an amount in a currency is written to: none for the
 *  yen, two for the lira, three for the Kuwaiti dinar. Nothing while the server
 *  has not said. */
export function placesOf(currency: string): number | undefined {
  return known && (known[currency.toUpperCase()] ?? 2);
}

/** Whole minor units, as the major-unit string `money` already formats. Two
 *  places unless the caller names the currency's own: a chart's points, a
 *  dashboard's figures and a list's sums are hundredths whatever the currency
 *  is. */
export function fromKurus(raw: unknown, places = 2): string {
  const text = String(raw ?? "0").trim();
  const whole = /^-?\d+$/.test(text) ? text : "0";
  if (places === 0) return whole;
  const negative = whole.startsWith("-");
  const digits = negative ? whole.slice(1) : whole;
  const padded = digits.padStart(places + 1, "0");
  return `${negative ? "-" : ""}${padded.slice(0, -places)}.${padded.slice(-places)}`;
}

/** One chart point. `caption` is what a person reads. `value` is only the height. */
export type MoneyPoint = { label: string; value: number; caption: string };

export function moneyChartPoints(raw: unknown): MoneyPoint[] {
  const points = Array.isArray(raw) ? raw : [];
  return points.flatMap((point) => {
    const one = (point ?? {}) as Record<string, unknown>;
    const caption = fromKurus(one.value);
    const height = Number(caption);
    if (!Number.isFinite(height)) return [];
    return [{ label: String(one.label ?? ""), value: height, caption }];
  });
}

/** A bar's label, from the value as it arrived, and its height from a float. */
export function barFigure(raw: unknown, format: (value: unknown) => string): { height: number; label: string } {
  const height = Number(raw);
  return { height: Number.isFinite(height) ? height : 0, label: format(raw) };
}
