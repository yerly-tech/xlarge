// Money a chart prints.
//
// The caption is the kuruş string. A float is only the bar's height: past
// 2^53 the integer is no longer exact, and the caption would round.

/** How many decimal places a currency is written to: none for the yen, two for
 *  the lira, three for the Kuwaiti dinar. Two for a code the runtime does not
 *  know, as the server answers. */
export function placesOf(currency: string): number {
  try {
    return new Intl.NumberFormat("en", { style: "currency", currency }).resolvedOptions().maximumFractionDigits ?? 2;
  } catch {
    return 2;
  }
}

/** Whole minor units, as the major-unit string `money` already formats. Two
 *  places unless the caller names the currency's own: a chart's points and a
 *  list's sums reach this client in hundredths whatever the currency. */
export function fromKurus(raw: unknown, places = 2): string {
  const text = String(raw ?? "0").trim();
  if (!/^-?\d+$/.test(text)) return places === 0 ? "0" : `0.${"0".repeat(places)}`;
  if (places === 0) return text;
  const negative = text.startsWith("-");
  const digits = negative ? text.slice(1) : text;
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
