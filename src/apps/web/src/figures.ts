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

export type FigureInput = "money" | "decimal" | "number";

/** Either keypad mark can be decimal. Before exactly three digits, money
 *  asks about either mark if it could separate thousands. Other boxes accept
 *  the decimal mark when all languages typed in agree on it. Several marks
 *  must follow one language of entry. Keep the digits as text throughout. */
export function readTyped(
  text: string,
  languages: readonly string[],
  reader: string,
  input: FigureInput,
): string | TwoFigures | null {
  if (!languages.length) return null;
  const typed = text.trim().replace(/^\+(?=\d)/, "");
  if (typed === "" || /^-?\d+$/.test(typed)) return typed;
  const single = /^(-?)(\d*)([.,])(\d+)$/.exec(typed);
  if (single) {
    const [, sign = "", whole = "", mark, fraction = ""] = single;
    // A sign and leading zeros do not settle the question. Zero itself
    // and four significant whole digits cannot start a thousands group.
    const first = whole.replace(/^0+/, "");
    if (first && first.length <= 3) {
      if (fraction.length === 3 && (input === "money" || languages.some(locale => marks(locale).decimal !== mark))) {
        // Both suggestions must work when typed back, even for three
        // significant decimal places in a currency that allows just three.
        const places = fraction.endsWith("0") ? fraction.slice(0, 2) : fraction + "0";
        return { decimal: sign + first + marks(reader).decimal + places, grouped: sign + first + fraction };
      }
      if (/^\d{3}0$/.test(fraction)) return sign + whole + "." + fraction.slice(0, 3);
    }
    return sign + (whole || "0") + "." + fraction;
  }
  for (const locale of languages) {
    const { group, decimal } = marks(locale);
    const [whole = "", fraction, extra] = typed.split(decimal);
    if (!group || extra !== undefined || (fraction !== undefined && !/^\d+$/.test(fraction))) continue;
    const pieces = whole.split(group);
    if (pieces.length < 2 || !/^-?0*[1-9]\d{0,2}$/.test(pieces[0]!) || !pieces.slice(1).every(piece => /^\d{3}$/.test(piece))) continue;
    return pieces.join("") + (fraction === undefined ? "" : "." + fraction);
  }
  return null;
}
