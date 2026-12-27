/** On a simulator or an emulator, with the safe of the phone itself:
 *  `just phone-safe ios` and `just phone-safe android`. The server is the
 *  stand-in of the other tests; the app's plain storage is the test's own. */

import { describe, expect, open, test, type App } from "nsh/test";
import { FakeServer, network } from "../tests/fake";
import { place, signIn } from "../tests/steps";

const ONE = "https://one.example.com";
const SLOT = `session ${ONE} one`;
const HERE = { place: place(ONE, "one") };
const WAIT = { timeout: 30_000 };

const app = (server: FakeServer, storage: Record<string, string>): Promise<App> =>
  open("../xl/App.tsx", { storage, network: network(server) });

describe("the phone's own safe", () => {
  test("starts empty when the app has no session of its own", async () => {
    const server = new FakeServer(ONE, { key: "one" });
    await (await app(server, {})).waitFor("id:own", WAIT);
    // Said to be in the safe, and it is not: nothing is there to be read.
    const next = await app(server, { ...HERE, [SLOT]: "in the safe" });
    await next.waitFor("id:auth.sign-in:root:submit", WAIT);
    expect(next.storage()).toEqual(HERE);
  });

  test("keeps a session until the person signs out", async () => {
    const server = new FakeServer(ONE, { key: "one" });
    const first = await app(server, HERE);
    await signIn(first);
    await first.waitFor("id:partners.list:table", WAIT);
    const kept = first.storage();
    expect(kept).toEqual({ ...HERE, [SLOT]: "in the safe" });

    const again = await app(server, kept);
    await again.waitFor("id:partners.list:table", WAIT);
    await again.press("id:sign-out");
    await again.waitFor("id:auth.sign-in:root:submit", WAIT);
    expect(again.storage()).toEqual(HERE);

    server.sessions.add("one-token-1");
    const later = await app(server, kept);
    await later.waitFor("id:auth.sign-in:root:submit", WAIT);
  });

  test("takes a token over from the plain file", async () => {
    const server = new FakeServer(ONE, { key: "one" });
    server.sessions.add("token-of-one");
    const moved = await app(server, { ...HERE, [SLOT]: "token-of-one" });
    await moved.waitFor("id:partners.list:table", WAIT);
    expect(moved.storage()).toEqual({ ...HERE, [SLOT]: "in the safe" });
    // Read back from the safe. This one stays there, to be looked at.
    const again = await app(server, moved.storage());
    await again.waitFor("id:partners.list:table", WAIT);
  });
});
