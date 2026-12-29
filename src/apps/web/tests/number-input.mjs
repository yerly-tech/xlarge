import assert from "node:assert/strict";
import { readFigure, readTyped } from "../src/figures.ts";

for (const locale of ["tr", "de", "en"]) {
  const point = locale === "en" ? "." : ",";
  const group = locale === "en" ? "," : ".";
  for (const mark of [".", ","]) {
    for (const prefix of ["", "+", "0", "+0", "00"]) {
      assert.deepEqual(readFigure(prefix + "1" + mark + "500", locale), { decimal: "1" + point + "50", grouped: "1500" });
    }
    const choice = readFigure(" -012" + mark + "345 ", locale);
    assert.deepEqual(choice, { decimal: "-12" + point + "3450", grouped: "-12345" });
    assert.equal(readFigure(choice.decimal, locale), "-12.345");
    assert.equal(readFigure(choice.grouped, locale), "-12345");
    assert.equal(readFigure("+0" + mark + "500", locale), "0.500");
    assert.equal(readFigure("0" + mark + "125", locale), "0.125");
    assert.equal(readFigure("1234" + mark + "567", locale), "1234.567");
    assert.equal(readFigure("1" + mark + "50", locale), "1.50");
  }
  const local = text => text.replace(/[.,]/g, m => m === "." ? group : point);
  assert.equal(readFigure(local("1.234.567"), locale), "1234567");
  assert.equal(readFigure(local("+1.234,5"), locale), "1234.5");
  assert.equal(readFigure(local("12.500,00"), locale), "12500.00");
  assert.equal(readFigure(local("-9.007.199.254.740.993,0100"), locale), "-9007199254740993.0100");
  for (const bad of ["1..500", "12.34,56", "0.123,4", "1,23,456", "1e3", local("1,234.5"), "+"]) {
    assert.equal(readFigure(bad, locale), null, bad);
  }
  assert.equal(readFigure("1500", locale), "1500");
  assert.equal(readFigure("+5", locale), "5");
  assert.equal(readFigure("007", locale), "007");
  assert.equal(readFigure("  ", locale), "");
}

// Grouping follows the language of entry. The question follows the reader.
assert.equal(readTyped("1.234,5", ["de"], "en"), "1234.5");
assert.equal(readTyped("1,234.5", ["en"], "de"), "1234.5");
assert.deepEqual(readTyped("1,234", ["de", "en"], "en"), { decimal: "1.2340", grouped: "1234" });
assert.deepEqual(readTyped("1,234", ["en", "tr"], "tr"), { decimal: "1,2340", grouped: "1234" });
assert.equal(readTyped("1,5", ["de", "en"], "en"), "1.5");
assert.equal(readTyped("1234", ["de", "en"], "en"), "1234");
assert.equal(readTyped("twelve", ["de", "en"], "en"), null);
