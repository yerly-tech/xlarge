import assert from "node:assert/strict";
import { readFigure, readTyped } from "../src/figures.ts";

for (const locale of ["tr", "de"]) {
  assert.equal(readFigure("0.500", locale), "0.500");
  assert.equal(readFigure("-0.125", locale), "-0.125");
  assert.equal(readFigure("0,125", locale), "0.125");
  assert.equal(readFigure("1.234.567", locale), "1234567");
  assert.deepEqual(readFigure("1.200", locale), { decimal: "1,200", grouped: "1200" });
  assert.equal(readFigure("1.200,00", locale), "1200.00");
  assert.equal(readFigure("1200,00", locale), "1200.00");
  assert.equal(readFigure("-9.007.199.254.740.993,0100", locale), "-9007199254740993.0100");
  assert.equal(readFigure("12.34,00", locale), "12.34,00");
  assert.equal(readFigure("12.34", locale), "12.34");
}
assert.equal(readFigure("1,200.00", "en"), "1200.00");
assert.equal(readFigure("1,200", "en"), "1200");
assert.equal(readFigure("1.200", "en"), "1.200");

// A plus sign and zeros in front do not settle which of two numbers it is.
for (const locale of ["tr", "de"]) {
  for (const typed of ["+1.234", "01.234", "+01.234", "001.234"]) {
    assert.deepEqual(readFigure(typed, locale), { decimal: "1,234", grouped: "1234" }, typed);
  }
  assert.deepEqual(readFigure("-01.234", locale), { decimal: "-1,234", grouped: "-1234" });
  assert.equal(readFigure("+0.500", locale), "0.500");
  assert.equal(readFigure("+5", locale), "5");
  assert.equal(readFigure("+1.234,50", locale), "1234.50");
  assert.equal(readFigure("007", locale), "007");
  assert.equal(readFigure("+", locale), "+");
}
assert.equal(readFigure("+1,234", "en"), "1234");

// Read in the language it was typed in, whatever the reader reads now.
assert.equal(readTyped("1,234", ["de"], "en"), "1.234");
assert.equal(readTyped("1,234", ["en"], "de"), "1234");
// Typed in across a change: asked where the two disagree, and only there.
assert.deepEqual(readTyped("1,234", ["de", "en"], "en"), { decimal: "1.234", grouped: "1234" });
assert.deepEqual(readTyped("1,234", ["en", "tr"], "tr"), { decimal: "1,234", grouped: "1234" });
assert.equal(readTyped("1,5", ["de", "en"], "en"), "1.5");
assert.equal(readTyped("1234", ["de", "en"], "en"), "1234");
assert.equal(readTyped("twelve", ["de", "en"], "en"), "twelve");
