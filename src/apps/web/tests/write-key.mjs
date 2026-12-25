/** One intent, one idempotency key (spec 032). A retry of the same payload
 *  keeps the key. A changed payload, or a press after the server has
 *  answered, draws a new one. The till does not grow a second key. */
import { readFileSync } from "node:fs";

const {
  attemptOf,
  intentHolder,
  intentSlot,
  isRepeated,
  ownIntents,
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
const own = ownIntents();
const lost = own.of("session 1", "ayla@example.com");
const kept = lost.key(slot, same);
lost.settle(slot, same, "uncertain");
lost.settle(slot, same, attemptOf(401, "identity.no_session"));
// Signing in is a write of nobody's, and changes nothing of whose the keys are.
const door = own.of(null, null);
if (door.key(slot, same) === kept) throw new Error("a write at the door got a person's key");
if (own.of("session 2", "ayla@example.com").key(slot, same) !== kept) {
  throw new Error("the same person signed in again and the same write drew a new key");
}
own.of(null, null);
const theirs = own.of("session 3", "kerem@example.com").key(slot, same);
if (theirs === kept) throw new Error("another person got the key of the one before");
if (own.of("session 4", null).key(slot, same) === theirs) {
  throw new Error("somebody the server did not name got the key of the one before");
}
const unknown = own.of("session 4", null).key(slot, same);
if (own.of("session 5", null).key(slot, same) === unknown) {
  throw new Error("two people the server did not name shared a key");
}

if (!isRepeated({ id: "departments:1", repeated: true })) throw new Error("a repeat was not seen");
if (isRepeated({ id: "departments:1" })) throw new Error("a first answer was taken for a repeat");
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
if (!surface.includes('withRetryKey') || !surface.includes("ownIntents")) {
  throw new Error("a write through the surface does not carry an idempotency key");
}
const offline = readFileSync(new URL("../src/pos-offline.tsx", import.meta.url), "utf8");
if (offline.includes("idempotency-key") || offline.includes("withRetryKey")) {
  throw new Error("the till's flush grew a second key beside the sale's own");
}

console.log("one intent keeps one key, and the till does not grow a second");
