/** The first screen: which server, and what is said when it is not one. */

import { describe, expect, open, test, type StubRequest } from "nsh/test";
import en from "../client/i18n/en.json";
import plus from "../plus/settings.json";
import xlSettings from "../xl/settings.json";
import { FakeServer, network } from "./fake";
import { signIn, toOwnServer, xl } from "./steps";

const ERP = "https://erp.example.com";
/** Every host of ours: what an own server's phone must never ask. */
const OURS = /(^|\.)yerly\.(app|tech|com)$/;

describe("our own server", () => {
  test("is checked, kept and signed in to, and no request goes to an address of ours", async () => {
    const server = new FakeServer(ERP, { key: "acme", customers: 250 });
    const app = await xl([server]);
    await toOwnServer(app, "erp.example.com", "acme");
    await signIn(app);
    await app.waitFor("id:partners.list:table");
    await app.press("id:more");
    await app.waitFor("text:Customer 250 of acme");
    await app.type("id:partners.list:table:search", "Customer 7 ");
    await app.submit("id:partners.list:table:search");
    await app.press("label:Customer 7 of acme");
    await app.waitFor("text:customer7@acme.example");
    await app.back();
    await app.press("id:sign-out");
    await app.waitFor("id:auth.sign-in:root:submit");

    const asked = app.requests();
    expect(asked.length).toBeGreaterThan(9);
    for (const request of asked) {
      expect(OURS.test(new URL(request.url).hostname)).toBe(false);
      expect(new URL(request.url).origin).toBe(ERP);
    }
  });

  test("a server that names its workspaces by host is found at the key's own name", async () => {
    const server = new FakeServer("https://acme-back.lab.example", {
      key: "acme_back",
      domain: "lab.example",
    });
    const app = await xl([server, new FakeServer("https://lab.example", { key: "acme_back", domain: "lab.example" })]);
    await toOwnServer(app, "lab.example", "acme_back");
    await app.waitFor("id:auth.sign-in:root:submit");
    expect(JSON.parse(app.storage()["place"] ?? "{}")).toEqual({
      origin: "https://acme-back.lab.example",
      key: "acme_back",
    });
  });

  test("a server that is not ours is never told the workspace's key", async () => {
    const seen: string[] = [];
    const page = (request: StubRequest) => {
      seen.push(request.url + (request.body ?? ""));
      return { headers: { "content-type": "text/html" }, body: "<html>Hello</html>" };
    };
    const app = await open("../xl/App.tsx", { locale: "en-US", network: { "GET *": page, "POST *": page } });
    await toOwnServer(app, "erp.example.com", "secret_merger");
    await app.waitFor("id:refused");
    expect(app.texts()).toContain(en["fault.address"]);
    expect(seen.length).toBeGreaterThan(0);
    expect(seen.join("\n")).not.toContain("secret");
  });

  test("a server at a number names no workspace by host, and none is guessed", async () => {
    const asked: string[] = [];
    const lab = new FakeServer("https://127.0.0.1", { key: "acme", domain: "lab.example" });
    const answer = (request: StubRequest) => {
      asked.push(new URL(request.url).host);
      return lab.answer(request);
    };
    const app = await open("../xl/App.tsx", { locale: "en-US", network: { "GET *": answer, "POST *": answer } });
    await toOwnServer(app, "127.0.0.1", "acme");
    await app.waitFor("id:refused");
    expect(app.texts()).toContain(en["fault.by_name"]);
    expect(new Set(asked)).toEqual(new Set(["127.0.0.1"]));
  });

  test("what is no plain address is refused with words, and nothing is asked", async () => {
    const app = await xl([new FakeServer(ERP, { key: "acme" })]);
    await toOwnServer(app, "me@erp.example.com", "acme");
    await app.waitFor("id:refused");
    expect(app.texts()).toContain(en["fault.address_shape"]);
    expect(app.requests()).toEqual([]);
  });

  test("five refusals are told apart, and nothing is kept", async () => {
    const certificate = 'io: invalid peer certificate: Other(OtherError("not trusted: -67843"))';
    const cases: readonly [string, string, string | null, string][] = [
      ["nobody.example.com", "acme", null, en["fault.address"]],
      ["erp.example.com", "other", null, en["fault.key"]],
      ["erp.example.com", "acme", certificate, en["fault.certificate"]],
      ["erp.example.com", "acme", "io: Connection refused (os error 61)", en["fault.off"]],
      ["erp.example.com", "acme", "io: Network is unreachable", en["fault.offline"]],
    ];
    const said = new Set<string>();
    for (const [address, key, down, says] of cases) {
      const server = new FakeServer(ERP, { key: "acme" });
      server.down = down;
      const app = await xl([server]);
      await toOwnServer(app, address, key);
      await app.waitFor("id:refused");
      expect(app.texts()).toContain(says);
      expect(app.storage()).toEqual({});
      said.add(says);
    }
    expect(said.size).toBe(5);
  });

  test("the phone's own missing line is said without asking anybody", async () => {
    const app = await xl([new FakeServer(ERP, { key: "acme" })]);
    await app.setNetworkState({ kind: "none" });
    await toOwnServer(app, "nobody.example.com", "acme");
    await app.waitFor("id:refused");
    expect(app.texts()).toContain(en["fault.offline"]);
  });

  test("an address without https is refused before anything is asked", async () => {
    const app = await xl([new FakeServer(ERP, { key: "acme" })]);
    await toOwnServer(app, "http://erp.example.com", "acme");
    await app.waitFor("id:refused");
    expect(app.texts()).toContain(en["fault.https"]);
    expect(app.requests()).toEqual([]);
  });

  test("another product at the address is not taken for ours", async () => {
    const page = () => ({ headers: { "content-type": "text/html" }, body: "<html>Hello</html>" });
    const app = await open("../xl/App.tsx", { locale: "en-US", network: { "GET *": page, "POST *": page } });
    await toOwnServer(app, "erp.example.com", "acme");
    await app.waitFor("id:refused");
    expect(app.texts()).toContain(en["fault.address"]);
  });

  test("our server in another version is not called a wrong address", async () => {
    for (const [version, catalogId] of [
      ["2.0", "tech.yerly.xlarge/v1"],
      ["1.0", "tech.yerly.xlarge/v2"],
    ] as const) {
      const server = new FakeServer(ERP, { key: "acme" });
      server.screens.set("screen:auth.sign-in", [
        { version, createSurface: { surfaceId: "auth.sign-in", catalogId } },
      ]);
      const app = await xl([server]);
      await toOwnServer(app, "erp.example.com", "acme");
      await app.waitFor("id:refused");
      expect(app.texts()).toContain(en["fault.version"]);
      expect(app.storage()).toEqual({});
    }
  });

  test("the question before signing in carries no name and no token", async () => {
    const app = await xl([new FakeServer(ERP, { key: "acme" })]);
    await toOwnServer(app, "erp.example.com", "nope");
    await app.waitFor("id:refused");
    for (const request of app.requests()) {
      expect(request.headers["authorization"]).toBeUndefined();
    }
  });
});

describe("the service", () => {
  test("a Yerly XL account is a workspace of the service", async () => {
    const host = xlSettings.door.ask;
    const server = new FakeServer(`https://acme.${host}`, { key: "acme", domain: host });
    const app = await xl([server]);
    await app.waitFor("id:account");
    await app.press("id:account");
    await app.type("id:key", "nobody");
    await app.press("id:go");
    await app.waitFor("id:refused");
    expect(app.texts()).toContain(en["fault.key"]);
    await app.clear("id:key");
    await app.type("id:key", "Acme");
    await app.press("id:go");
    await app.waitFor("id:auth.sign-in:root:submit");
  });

  test("Yerly+ opens its own door and asks no question", async () => {
    const server = new FakeServer(`https://${plus.door.own}`, { key: "" });
    const app = await open("../plus/App.tsx", { locale: "en-US", network: network(server) });
    await app.waitFor("id:auth.sign-in:root:submit");
    expect(app.shows("id:own")).toBe(false);
    expect(app.shows("id:change")).toBe(false);
    await signIn(app);
    await app.waitFor("id:partners.list:table");
  });

  test("Yerly+ may reach no other host", async () => {
    const manifest = await import("../plus/nsh.json");
    expect(manifest.default.capabilities).toEqual({
      network: { http: [{ host: plus.door.own, schemes: ["https"] }] },
    });
  });
});
