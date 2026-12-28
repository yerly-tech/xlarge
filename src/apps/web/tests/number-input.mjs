import assert from "node:assert/strict";
import { readFigure } from "../src/figures.ts";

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
