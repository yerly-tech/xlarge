import { expect, test } from "@playwright/test";
import { serverLines } from "./fixtures/server-lines";

// What is kept of the server's log when a walk fails.

const at = (time: string) => Date.parse(`2027-01-01T${time}Z`);

test("a failed walk keeps the server's lines of its own time", () => {
  const log = [
    "compiling",
    "2027-01-01T10:00:00.000001Z  INFO before",
    "2027-01-01T10:00:05.100001Z  INFO during",
    "  the rest of what was said",
    "2027-01-01T10:00:10.000001Z  INFO still during",
    "2027-01-01T10:00:20.500001Z  WARN slow, and answered late",
    "2027-01-01T10:05:00.000001Z  INFO another walk",
  ].join("\n");
  expect(serverLines(log, at("10:00:05.000"), at("10:00:15.000")).split("\n")).toEqual([
    "2027-01-01T10:00:05.100001Z  INFO during",
    "  the rest of what was said",
    "2027-01-01T10:00:10.000001Z  INFO still during",
    "--- the walk ended at 2027-01-01T10:00:15.000Z ---",
    "2027-01-01T10:00:20.500001Z  WARN slow, and answered late",
  ]);
});
