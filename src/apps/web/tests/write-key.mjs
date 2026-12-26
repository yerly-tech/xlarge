/** One intent, one idempotency key (spec 032). A retry of the same payload
 *  keeps the key. A changed payload, or a press after the server has
 *  answered, draws a new one. The till does not grow a second key. */
import { readFileSync } from "node:fs";

const {
  attemptOf,
  intentHolder,
  intentSlot,
  APPROVAL,
  OUTCOME,
  outcomeOf,
  SERVER_KEEPS_MS,
  payloadOf,
  answerKept,
  noteSessionGrants,
} = await import("../src/write-key.ts");

const intents = intentHolder();
const slot = intentSlot("departments.create", "form");
const same = payloadOf({ code: "A", name: "Alpha" });
const changed = payloadOf({ name: "Alpha", code: "A" });
if (same !== changed) throw new Error("the same fields in another order were a new intent");

const first = intents.key(slot, same);
const retry = intents.key(slot, same);
if (first !== retry) throw new Error("a retry of the same intent drew a new key");
if (!/^[0-9a-f]{32}$/.test(first)) throw new Error(`a key is not 128 bits of hex (${first})`);

intents.settle(slot, same, "uncertain");
if (intents.key(slot, same) !== first) throw new Error("an uncertain attempt forgot its key");

intents.settle(slot, same, attemptOf(409, "once.in_flight"));
if (intents.key(slot, same) !== first) throw new Error("an in-flight retry forgot the first write's key");
intents.settle(slot, same, attemptOf(409, "once.other_action"));
if (intents.key(slot, same) === first) throw new Error("an ordinary conflict kept the key");

const other = payloadOf({ code: "B", name: "Beta" });
const second = intents.key(slot, other);
if (second === first) throw new Error("a different payload reused the key");

intents.settle(slot, other, "landed");
const again = intents.key(slot, other);
if (again === second) throw new Error("a press after the write landed reused the key");

intents.settle(slot, other, "refused");
if (intents.key(slot, other) === again) throw new Error("a refusal did not free the intent");

const elsewhere = intents.key(intentSlot("departments.create", "other"), other);
if (elsewhere === intents.key(slot, other)) {
  throw new Error("two controls of one action shared a key");
}

if (attemptOf(200) !== "landed") throw new Error("a 200 is not landed");
if (attemptOf(422) !== "refused") throw new Error("a refusal is not refused");
if (attemptOf(503) !== "uncertain") throw new Error("a busy answer is not uncertain");
if (attemptOf(429) !== "uncertain") throw new Error("a limited answer is not uncertain");
if (attemptOf(500) !== "uncertain") throw new Error("a 500 is not uncertain");

// A lost answer, then a session that is over: the 401 was said before the door
// looked at the key, so the first attempt may still have landed.
if (attemptOf(401, "identity.no_session") !== "uncertain") {
  throw new Error("a session that is over was taken for an answer about the write");
}
if (attemptOf(401, "identity.bad_credentials", true) !== "refused") {
  throw new Error("a wrong password at the door is not refused");
}
// The keys are nobody's: the door names a retry by the person and the key, so a
// session that ends, and whoever signs in next, change nothing about them.
const lost = intentHolder();
const kept = lost.key(slot, same);
lost.settle(slot, same, "uncertain");
lost.settle(slot, same, attemptOf(401, "identity.no_session"));
// A wrong password at the sign-in is an answer about the sign-in alone.
const signIn = intentSlot("auth.sign_in", "form");
const tried = lost.key(signIn, same);
lost.settle(signIn, same, attemptOf(401, "identity.bad_credentials", true));
if (lost.key(signIn, same) === tried) throw new Error("a wrong password kept the sign-in's key");
if (lost.key(slot, same) !== kept) {
  throw new Error("a write that may have been done drew a new key after a sign-in");
}
const once = readFileSync(new URL("../../../platform/src/once.rs", import.meta.url), "utf8");
// A card's key carries when it was drawn, which is no part of its name.
if (!once.includes('digest_of(&format!("{}\\0{card}", ctx.actor()))') || !once.includes("card_of(key)")) {
  throw new Error("the door does not name a retry by its person any more: a kept key may be another's");
}
const days = [...once.matchAll(/time::now\(\) - (\d+)d\b/g)].map(([, count]) => Number(count));
if (!days.length || days.some((count) => SERVER_KEEPS_MS !== count * 86_400_000)) {
  throw new Error(`the door keeps a key for ${days} days, and the client for ${SERVER_KEEPS_MS} ms`);
}

const saying = (said, request) => outcomeOf({
  ok: true,
  headers: new Headers({ ...(said && { [OUTCOME]: said }), ...(request && { [APPROVAL]: request }) }),
});
if (!saying("done; repeat").repeat) throw new Error("a repeat was not seen");
if (saying("done").repeat) throw new Error("a first answer was taken for a repeat");
// What an answer calls itself is neither a repeat nor a first answer.
for (const body of [{ id: "departments:1", repeated: true }, { id: "departments:1" }]) {
  const { became, repeat } = outcomeOf(new Response(JSON.stringify(body)));
  if (became !== "unknown" || repeat) throw new Error(`a field of the answer was read: ${JSON.stringify(body)}`);
}
if (saying("waiting", "one").request !== "one") throw new Error("the request a write waits for was lost");
if (answerKept("auth.sign_in")) throw new Error("a sign-in can be finished from a repeat");
if (!answerKept("customer_portal.open")) {
  throw new Error("a grant is special only once the caller has named it");
}
noteSessionGrants(["customer_portal.open"]);
if (answerKept("customer_portal.open")) throw new Error("a portal grant can be finished from a repeat");
if (!answerKept("departments.create")) throw new Error("a create cannot be finished from its id");

const keySource = readFileSync(new URL("../src/write-key.ts", import.meta.url), "utf8");
if (keySource.includes("customer_portal") || keySource.includes("subcontracting")) {
  throw new Error("the key helper names a module; that belongs with the caller");
}
const main = readFileSync(new URL("../src/main.tsx", import.meta.url), "utf8");
if (!main.includes("noteSessionGrants")) {
  throw new Error("the door does not name the grants whose answer is the secret");
}

const surface = readFileSync(new URL("../src/surface.tsx", import.meta.url), "utf8");
if (!surface.includes('withRetryKey') || !surface.includes("intentHolder")) {
  throw new Error("a write through the surface does not carry an idempotency key");
}
const offline = readFileSync(new URL("../src/pos-offline.tsx", import.meta.url), "utf8");
if (offline.includes("idempotency-key") || offline.includes("withRetryKey")) {
  throw new Error("the till's flush grew a second key beside the sale's own");
}

console.log("one intent keeps one key, and the till does not grow a second");
