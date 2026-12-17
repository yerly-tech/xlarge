/** A fetch that never returns is aborted after the named wait. */
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";

// Node's loader does not add `.ts` the way the client's bundler does.
registerHooks({
  resolve(specifier, context, nextResolve) {
    if (
      (specifier.startsWith("./") || specifier.startsWith("../")) &&
      !/\.(ts|tsx|js|mjs|json)$/.test(specifier)
    ) {
      return nextResolve(`${specifier}.ts`, context);
    }
    return nextResolve(specifier, context);
  },
});

const { request } = await import("../src/request.ts");
const { LONGEST_WAIT_MS } = await import("../src/retry.ts");

const original = globalThis.fetch;
// Rust supplies the test budget in milliseconds. Keep the default for standalone runs.
const budgetMs = Number(process.argv[2] ?? 400);
let timer;

function hangingFetch() {
  globalThis.fetch = (_path, init) =>
    new Promise((_resolve, reject) => {
      const signal = init?.signal;
      if (!signal) {
        reject(new Error("fetch was not given a signal"));
        return;
      }
      if (signal.aborted) {
        reject(signal.reason ?? new Error("aborted"));
        return;
      }
      signal.addEventListener("abort", () => reject(signal.reason ?? new Error("aborted")), { once: true });
    });
}

try {
  const text = readFileSync(new URL("../src/request.ts", import.meta.url), "utf8");
  if (!text.includes("LONGEST_WAIT_MS")) throw new Error("request does not name the wait");

  hangingFetch();
  const hung = await Promise.race([
    request("/nowhere", { method: "GET" }, 40).then(
      () => "returned",
      (error) => error,
    ),
    new Promise((resolve) => {
      timer = setTimeout(() => resolve("hung"), budgetMs);
    }),
  ]);
  if (hung === "hung") throw new Error("a fetch that never returns was not aborted");
  if (hung instanceof Error && hung.message.includes("not given")) throw hung;

  globalThis.fetch = async () => new Response("ok", { status: 200 });
  const quick = await request("/nowhere", { method: "GET" }, 1000);
  if (!quick.ok) throw new Error("a fast answer was dropped");

  const caller = new AbortController();
  hangingFetch();
  const stopped = request("/nowhere", { method: "GET", signal: caller.signal }, LONGEST_WAIT_MS);
  caller.abort();
  let callerAborted = false;
  try {
    await stopped;
  } catch {
    callerAborted = true;
  }
  if (!callerAborted) throw new Error("the caller's signal did not abort the fetch");
} finally {
  clearTimeout(timer);
  globalThis.fetch = original;
}

console.log("a fetch that never returns is aborted after the named wait");
