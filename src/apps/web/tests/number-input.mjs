import assert from "node:assert/strict";
import { readTyped } from "../src/figures.ts";

for (const locale of ["tr", "de", "en"]) {
  const point = locale === "en" ? "." : ",";
  const group = locale === "en" ? "," : ".";
  const read = (text, input = "decimal") => readTyped(text, [locale], locale, input);
  for (const input of ["money", "decimal", "number"]) {
    for (const mark of [".", ","]) {
      const asks = input === "money" || mark === group;
      for (const prefix of ["", "+", "0", "+0", "00"]) {
        const typed = prefix + "1" + mark + "500";
        assert.deepEqual(read(typed, input), asks
          ? { decimal: "1" + point + "50", grouped: "1500" }
          : prefix.replace("+", "") + "1.500");
      }
      const choice = read(" -012" + mark + "345 ", input);
      assert.deepEqual(choice, asks ? { decimal: "-12" + point + "3450", grouped: "-12345" } : "-012.345");
      if (asks) {
        assert.equal(read(choice.decimal, input), "-12.345");
        assert.equal(read(choice.grouped, input), "-12345");
      }
      assert.deepEqual(read("123" + mark + "456", input), asks
        ? { decimal: "123" + point + "4560", grouped: "123456" }
        : "123.456");
      assert.equal(read("+0" + mark + "500", input), "0.500");
      assert.equal(read("0" + mark + "125", input), "0.125");
      assert.equal(read("1234" + mark + "567", input), "1234.567");
      assert.equal(read("1" + mark + "50", input), "1.50");
    }
  }
  const local = text => text.replace(/[.,]/g, m => m === "." ? group : point);
  assert.equal(read(local("1.234.567")), "1234567");
  assert.equal(read(local("+1.234,5")), "1234.5");
  assert.equal(read(local("12.500,00")), "12500.00");
  assert.equal(read(local("-9.007.199.254.740.993,0100")), "-9007199254740993.0100");
  for (const bad of ["1..500", "12.34,56", "0.123,4", "1,23,456", "1e3", local("1,234.5"), "+"]) {
    assert.equal(read(bad), null, bad);
  }
  assert.equal(read("1500"), "1500");
  assert.equal(read("+5"), "5");
  assert.equal(read("007"), "007");
  assert.equal(read("  "), "");
}

// Grouping follows the languages of entry. The question follows the reader.
assert.equal(readTyped("1.234,5", ["de"], "en", "decimal"), "1234.5");
assert.equal(readTyped("1,234.5", ["en"], "de", "decimal"), "1234.5");
assert.equal(readTyped("2,750", ["de", "tr"], "en", "decimal"), "2.750");
assert.equal(readTyped("2.750", ["en"], "de", "number"), "2.750");
for (const languages of [["de", "en"], ["en", "tr"]]) {
  for (const text of ["1,234", "1.234"]) {
    assert.deepEqual(readTyped(text, languages, "en", "decimal"), { decimal: "1.2340", grouped: "1234" });
    assert.deepEqual(readTyped(text, languages, "tr", "number"), { decimal: "1,2340", grouped: "1234" });
  }
}
assert.equal(readTyped("1,5", ["de", "en"], "en", "decimal"), "1.5");
assert.equal(readTyped("1234", ["de", "en"], "en", "decimal"), "1234");
assert.equal(readTyped("twelve", ["de", "en"], "en", "decimal"), null);
