/** A chart's money caption stays the kuruş string. The float is only the bar's height. */
import { readdirSync, readFileSync } from "node:fs";

const { barFigure, fromKurus, learnPlaces, moneyChartPoints, placesOf } = await import("../src/figures.ts");

// 900719925474099301 kuruş is 9007199254740993.01, which a float cannot hold.
const huge = "900719925474099301";
const points = moneyChartPoints([{ label: "Year", value: huge }]);
const point = points[0];
if (!point || point.caption !== "9007199254740993.01") {
  throw new Error(`caption was ${point?.caption}`);
}
if (point.caption === String(point.value)) throw new Error("the caption was taken from the float");
if (String(Number(point.caption)) === point.caption) {
  throw new Error("the fixture still fits in a float");
}

const bar = barFigure(point.caption, (value) => String(value));
if (bar.label !== point.caption) throw new Error(`bar label was ${bar.label}`);
if (bar.label === String(bar.height)) throw new Error("the bar label was the float");

const negative = moneyChartPoints([{ label: "Loss", value: "-150" }]);
if (negative[0]?.caption !== "-1.50") throw new Error(`negative caption was ${negative[0]?.caption}`);

// Whole minor units are major units at the places the server gave the currency:
// 2000 is 2,000 yen, 2 dinars and 20 lira. The browser has no list of its own,
// so before the server has spoken there is no answer.
if (placesOf("JPY") !== undefined) throw new Error("the places were known before the server said them");
learnPlaces({ JPY: 0, KWD: 3 });
for (const [currency, raw, major] of [
  ["JPY", "2000", "2000"],
  ["JPY", "-5", "-5"],
  ["JPY", "not a number", "0"],
  ["KWD", "2000", "2.000"],
  ["KWD", "7", "0.007"],
  ["KWD", "-1234", "-1.234"],
  ["TRY", "2000", "20.00"],
  ["TRY", "7", "0.07"],
]) {
  const found = fromKurus(raw, placesOf(currency));
  if (found !== major) throw new Error(`${raw} minor units of ${currency} were ${found}, not ${major}`);
}
// The list is the server's: a currency it says has four is written to four.
learnPlaces({ JPY: 4 });
if (fromKurus("12345", placesOf("JPY")) !== "1.2345") throw new Error("the places came from somewhere else");

const src = new URL("../src/", import.meta.url);
const components = new URL("components/", src);
// The drawing layer: renderer.tsx and the components split out of it (spec 213, 1D).
const renderer = [
  readFileSync(new URL("renderer.tsx", src), "utf8"),
  ...readdirSync(components).map((name) => readFileSync(new URL(name, components), "utf8")),
].join("\n");
const report = readFileSync(new URL("../src/report.tsx", import.meta.url), "utf8");
if (!renderer.includes("moneyChartPoints(")) throw new Error("chart points still become a float");
if (renderer.includes("function fromKurus")) throw new Error("fromKurus stayed beside the chart");
if (!report.includes("barFigure(")) throw new Error("the bar label still formats the float");

console.log("a chart's money caption stays the kuruş string");
