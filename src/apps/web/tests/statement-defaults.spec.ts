import { expect, test } from "@playwright/test";
import { createServer } from "vite";
import type { Component } from "../src/protocol";

test("only a typed start is sent, and an untouched one shows the day the server used", async () => {
  const vite = await createServer({ configFile: false, server: { middlewareMode: true, hmr: false } });
  const { defaultOf, withDefaults } = await vite.ssrLoadModule("/src/checks.ts").finally(() => vite.close());
  const properties = { field: "from", default: { yearStartOf: "to", path: "/income/from" } };
  const fields = [{ id: "from", componentType: "Field", properties } as Component];
  for (const [from, to] of [["2027-01-01", "2026-12-31"], ["2026-01-01", "2027-01-31"], ["2025-07-01", ""]]) {
    const model = { income: { from } };
    expect(defaultOf(properties, model, { to })).toBe(from);
    expect(withDefaults(fields, { to }, model)).toEqual({});
    expect(withDefaults(fields, { to, from: "" }, model)).toEqual({});
    expect(withDefaults(fields, { to, from }, model)).toEqual({ from });
  }
});

test("a saved filter sends only an edit and binds it to the sheet company", async () => {
  const vite = await createServer({ configFile: false, server: { middlewareMode: true, hmr: false } });
  const { withDefaults } = await vite.ssrLoadModule("/src/checks.ts").finally(() => vite.close());
  const properties = { field: "firstMonth", default: { saved: "/sheet/firstMonth", company: "/sheet/company" } };
  const fields = [{ id: "first_month", componentType: "Field", properties } as Component];
  const model = { sheet: { firstMonth: "07", company: "south" } };
  expect(withDefaults(fields, {}, model)).toEqual({ company: "south" });
  expect(withDefaults(fields, { firstMonth: "07" }, model)).toEqual({ company: "south" });
  expect(withDefaults(fields, { firstMonth: "01" }, model)).toEqual({ company: "south", firstMonth: "01" });
});

test("Show replaces the named answer fields alone, and more appends only rows", async () => {
  const { listAnswer } = await import("../src/list-answer");
  const first = { rows: [1], differences: ["old"], company: "south" };
  const next = { rows: [2], company: "south", secret: 3, nextCursor: "later" };
  expect(listAnswer(first, next)).toEqual({ rows: [2], differences: null, company: "south" });
  expect(listAnswer(first, next, true)).toEqual({ ...first, rows: [1, 2] });
  expect(listAnswer([1], next, true)).toEqual([1, 2]);
  expect(listAnswer([1], next)).toEqual([2]);
});

test("the phone tells a typed start from the one its box was given", async () => {
  const { typedStart } = await import("../src/list-answer");
  // Untouched: the box shows the day the server used, whichever way it moved.
  expect(typedStart("2027-01-01", "2027-01-01")).toBeUndefined();
  expect(typedStart("2026-01-01", "2026-01-01")).toBeUndefined();
  // Typed: sent, and still sent once the server has used it.
  expect(typedStart("2026-02-01", "2026-07-01")).toBe("2026-02-01");
  expect(typedStart("2026-02-01", "2026-02-01", "2026-02-01")).toBe("2026-02-01");
  // Emptied, and then whatever the server chose next.
  expect(typedStart("", "2026-02-01", "2026-02-01")).toBeUndefined();
  expect(typedStart("2026-07-01", "2026-07-01")).toBeUndefined();
  expect(typedStart(undefined, "2026-07-01")).toBeUndefined();
});
