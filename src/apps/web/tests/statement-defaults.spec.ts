import { expect, test } from "@playwright/test";
import { createServer } from "vite";
import type { Component } from "../src/protocol";

test("an untouched start follows an earlier end, an explicit start stays put", async () => {
  const vite = await createServer({ configFile: false, server: { middlewareMode: true, hmr: false } });
  const { defaultOf, withDefaults } = await vite.ssrLoadModule("/src/checks.ts").finally(() => vite.close());
  const properties = { field: "from", default: { yearStartOf: "to", path: "/income/from" } };
  const fields = [{ id: "from", componentType: "Field", properties } as Component];
  const model = { income: { from: "2027-01-01" } };
  const draft = { to: "2026-12-31" };
  expect(defaultOf(properties, model, draft)).toBe("2026-01-01");
  expect(withDefaults(fields, draft, model).from).toBe("2026-01-01");
  expect(withDefaults(fields, { ...draft, from: "2027-01-01" }, model).from).toBe("2027-01-01");
  expect(defaultOf(properties, { income: { from: "2026-07-01" } }, { to: "2026-03-31" })).toBe("2025-07-01");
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
