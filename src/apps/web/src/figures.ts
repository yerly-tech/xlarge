// Money a chart prints.
//
// The caption is the minor-unit string. A float is only the bar's height: past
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

/** The same, and the browser's own answer until the server has said. A browser
 *  knows ISO 4217 too, so 2,000 yen is not drawn as 20 on a first screen. */
export function placesAt(currency: string): number {
  const said = placesOf(currency);
  if (said !== undefined) return said;
  try {
    return new Intl.NumberFormat("en", { style: "currency", currency }).resolvedOptions().maximumFractionDigits ?? 2;
  } catch {
    // Not a currency code.
    return 2;
  }
}

/** Whole minor units at `places`, as the major-unit string `money` already
 *  formats. */
export function fromKurus(raw: unknown, places: number): string {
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

export function moneyChartPoints(raw: unknown, places: number): MoneyPoint[] {
  const points = Array.isArray(raw) ? raw : [];
  return points.flatMap((point) => {
    const one = (point ?? {}) as Record<string, unknown>;
    const caption = fromKurus(one.value, places);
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

/** One number that could be two, each as the reader would write it. */
export type TwoFigures = { decimal: string; grouped: string };

function marks(locale: string): { group?: string; decimal: string } {
  const parts = new Intl.NumberFormat(locale).formatToParts(12345.6);
  return {
    group: parts.find(p => p.type === "group")?.value,
    decimal: parts.find(p => p.type === "decimal")?.value ?? ".",
  };
}

/** The inverse of count(), retaining every digit, including trailing zeros.
 * A dot may also be the wire decimal mark. Never choose between two values.
 * A plus sign and zeros in front change neither the value nor the question:
 * "+1.234" and "01.234" are asked about as "1.234" is. */
export function readFigure(text: string, locale: string): string | TwoFigures {
  const typed = text.trim().replace(/^\+(?=\d)/, "");
  const { group, decimal } = marks(locale);
  const [whole = "", fraction, extra] = typed.split(decimal);
  if (extra !== undefined || (fraction !== undefined && !/^\d+$/.test(fraction))) return typed;
  const pieces = group ? whole.split(group) : [whole];
  if (pieces.length > 1) {
    if (!/^-?0*[1-9]\d{0,2}$/.test(pieces[0]!) || !pieces.slice(1).every(piece => /^\d{3}$/.test(piece))) return typed;
    pieces[0] = pieces[0]!.replace(/^(-?)0+/, "$1");
    if (group === "." && pieces.length === 2 && fraction === undefined) {
      return { decimal: pieces.join(decimal), grouped: pieces.join("") };
    }
  } else if (!/^-?\d+$/.test(whole)) {
    return typed;
  }
  return pieces.join("") + (fraction === undefined ? "" : "." + fraction);
}

/** What a box holds, read in the language it was typed in. A box typed in
 *  across a change of language is read in each; where they disagree the person
 *  is asked, in the language they read now. */
export function readTyped(text: string, languages: readonly string[], reader: string): string | TwoFigures {
  const read = languages.map((locale) => readFigure(text, locale));
  if (read.length === 1) return read[0]!;
  const unsure = read.find((figure) => typeof figure !== "string");
  if (unsure) return unsure;
  const figures = [...new Set(read as string[])].filter((figure) => /^-?\d+(\.\d+)?$/.test(figure));
  if (figures.length < 2) return figures[0] ?? text.trim();
  const { decimal } = marks(reader);
  const [small, large] = figures.sort((one, other) => Math.abs(Number(one)) - Math.abs(Number(other)));
  return { decimal: small!.replace(".", decimal), grouped: large!.replace(".", decimal) };
}
