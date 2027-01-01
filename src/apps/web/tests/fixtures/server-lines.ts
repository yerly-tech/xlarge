import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import type { Reporter, TestCase, TestResult } from "@playwright/test/reporter";

// What the server said while a walk that failed was running, in a file beside
// what its page showed: `test-results/<walk>/server.log`. The server's log is
// one file for the whole run, and its last lines are another walk's.
//
// A `--reporter` on the command line replaces the one in the config, so CI
// names this file there too.

const LOG = "../../../target/tmp/passkey-server.log";

/** The server answers or cuts off a request within thirty seconds
 *  (`xlarge_door::Limits::timeout`), and says that one was slow only then:
 *  the request a walk gave up on is in the lines after its end. */
const AFTER_MS = 30_000;

/** The lines of a server's log from `start` to `end`, and from the half minute
 *  after it. A line with no time of its own belongs to the one above it. */
export function serverLines(log: string, start: number, end: number): string {
  const during: string[] = [];
  const after: string[] = [];
  let at = Number.NaN;
  for (const line of log.trimEnd().split("\n")) {
    // eslint-disable-next-line no-control-regex
    const time = /^(?:\x1b\[[\d;]*m)*(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3})\d*Z/.exec(line)?.[1];
    if (time) at = Date.parse(`${time}Z`);
    if (at >= start && at <= end) during.push(line);
    else if (at > end && at <= end + AFTER_MS) after.push(line);
  }
  return [...during, `--- the walk ended at ${new Date(end).toISOString()} ---`, ...after].join("\n");
}

export default class ServerLines implements Reporter {
  private failed: { test: TestCase; result: TestResult }[] = [];

  onTestEnd(test: TestCase, result: TestResult): void {
    if (result.status !== "skipped" && result.status !== test.expectedStatus) this.failed.push({ test, result });
  }

  // At the end of the run, when the lines after each walk have been written.
  onEnd(): void {
    if (this.failed.length === 0 || !existsSync(LOG)) return;
    const log = readFileSync(LOG, "utf8");
    for (const { test, result } of this.failed) {
      const shown = result.attachments.find((one) => one.name === "error-context")?.path;
      const folder = shown
        ? dirname(shown)
        : join(test.parent.project()?.outputDir ?? "test-results", `${test.id}-${result.retry}`);
      const start = result.startTime.getTime();
      mkdirSync(folder, { recursive: true });
      writeFileSync(join(folder, "server.log"), serverLines(log, start, start + result.duration));
    }
  }

  printsToStdio(): boolean {
    return false;
  }
}
