/** Run by run.mjs, against a real server, for a person whose sign-in asks for
 *  a code from their authenticator app. */

import { describe, expect, open, test } from "nsh/test";
import { FakeSafe } from "../tests/fake";

const origin = process.env["XL_PHONE_ORIGIN"] ?? "";
const secret = process.env["XL_PHONE_SECRET"] ?? "";

/** An authenticator app's code now (RFC 6238). */
function code(): string {
  let bits = "";
  for (const letter of secret) {
    bits += "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(letter).toString(2).padStart(5, "0");
  }
  const key = Buffer.from((bits.match(/.{8}/g) ?? []).map((byte) => parseInt(byte, 2)));
  const counter = Buffer.alloc(8);
  counter.writeUInt32BE(Math.floor(Date.now() / 30_000), 4);
  const digest = Buffer.from(crypto.createHmac("sha1", key).update(counter).digest());
  const at = (digest[19] ?? 0) & 15;
  return String((digest.readInt32BE(at) & 0x7fffffff) % 1_000_000).padStart(6, "0");
}

describe("against a real server", () => {
  test("a second step: the token that waits is not kept, the session is", async () => {
    const safe = new FakeSafe();
    const app = await open("./App.tsx", {
      modules: safe.modules,
      network: "live",
      locale: "en-US",
      host: { params: { origin, key: "dev" } },
    });
    await app.waitFor("label:E-mail", { timeout: 20_000 });
    await app.type("label:E-mail", "dev@localhost");
    await app.type("label:Password", "a-development-password-for-tests");
    await app.press("id:auth.sign-in:root:submit");
    await app.waitFor("id:auth.second-step:enter:submit", { timeout: 20_000 });
    expect(app.storage()).toEqual({});
    expect(safe.items.size).toBe(0);
    await app.type("id:auth.second-step:code", code());
    await app.press("id:auth.second-step:enter:submit");
    await app.waitFor("id:partners.list:table", { timeout: 60_000 });
    expect(Object.keys(app.storage())).toEqual([`session ${origin} dev`]);
    expect([...safe.items.keys()]).toEqual([`session ${origin} dev`]);

    await app.press("id:sign-out");
    await app.waitFor("label:E-mail", { timeout: 20_000 });
    expect(app.storage()).toEqual({});
    expect(safe.items.size).toBe(0);
  });
});
