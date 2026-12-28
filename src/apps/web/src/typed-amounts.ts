// Only the input event knows whether the person typed. A detail editor
// already holds the stored value in its draft before the first keystroke.
type Amount = { typed: string } | { supplied: unknown };
type Reading = { value: unknown; error?: never } | { error: string; value?: never };

const words = {
  en: {
    invalid: "Enter a number without thousands separators, for example 1234.50.",
    choose: (whole: string, decimal: string) =>
      `Did you mean ${whole} or ${decimal}? Enter the number as shown here.`,
  },
  de: {
    invalid: "Geben Sie eine Zahl ohne Tausendertrennzeichen ein, zum Beispiel 1234,50.",
    choose: (whole: string, decimal: string) =>
      `Meinen Sie ${whole} oder ${decimal}? Geben Sie die Zahl wie hier gezeigt ein.`,
  },
  // turkish-on-purpose: the Turkish instructions for the two possible amounts.
  tr: {
    invalid: "Sayıyı binlik ayırıcı olmadan yazın. Örneğin 1234,50.",
    choose: (whole: string, decimal: string) =>
      `Bu sayı iki şekilde okunabilir. ${whole} veya ${decimal} yazın.`,
  },
};

/** Keep the digits as text, including when the amount exceeds JS integer precision. */
export function readAmount(input: Amount, language: string): Reading {
  if ("supplied" in input) return { value: input.supplied };
  const text = input.typed.trim();
  if (!text) return { value: null };
  const locale = language === "tr" || language === "de" ? language : "en";
  const point = locale === "en" ? "." : ",";
  const group = locale === "en" ? "," : ".";

  // Either mark can be a decimal point on a keypad. As in a sheet,
  // zero and a whole part longer than three digits cannot start a group.
  const single = /^([+-]?)(\d+)(?:[.,](\d+))?$/.exec(text);
  if (single) {
    const [, sign, whole = "", fraction] = single;
    if (!fraction) return { value: text };
    if (fraction.length === 3 && /^[1-9]\d{0,2}$/.test(whole)) {
      // For a real third decimal, offer a trailing zero. Remove just that
      // extra place on submission so even a scale check sees three places.
      const places = fraction.endsWith("0") ? fraction.slice(0, 2) : fraction + "0";
      return { error: words[locale].choose(`${sign}${whole}${fraction}`, `${sign}${whole}${point}${places}`) };
    }
    return { value: `${sign}${whole}.${fraction.replace(/^(\d{3})0$/, "$1")}` };
  }

  const grouped = locale === "en"
    ? /^[+-]?[1-9]\d{0,2}(?:,\d{3})+(?:\.\d+)?$/
    : /^[+-]?[1-9]\d{0,2}(?:\.\d{3})+(?:,\d+)?$/;
  if (!grouped.test(text)) return { error: words[locale].invalid };
  return { value: text.replaceAll(group, "").replace(point, ".") };
}
