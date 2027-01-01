import { describe, expect, test } from "nsh/test";
import { hostOf, readAddress, readKey } from "../client/address";
import de from "../client/i18n/de.json";
import en from "../client/i18n/en.json";
import tr from "../client/i18n/tr.json";
import { adapted } from "../client/adapt";
import { Door } from "../client/door";
import { faultOf } from "../client/net";
import { pulling } from "../client/paging";
import { createVault, type Files } from "../client/vault";
import { tell } from "../client/words";
import plus from "../plus/settings.json";
import xl from "../xl/settings.json";
import { FakeSafe } from "./fake";
import listScreen from "./fixtures/list.json";

describe("an address", () => {
  test("is read as https, with or without the scheme", () => {
    for (const typed of ["erp.example.com", " https://ERP.example.com/ ", "https://erp.example.com"]) {
      expect(readAddress(typed)).toEqual({ origin: "https://erp.example.com" });
    }
    expect(readAddress("erp.example.com:8443")).toEqual({ origin: "https://erp.example.com:8443" });
  });

  test("without https is refused, and so is what is no address", () => {
    expect(readAddress("http://erp.example.com")).toEqual({ refused: "https" });
    for (const typed of [
      "", "two words", "ftp://erp.example.com", "https://me:secret@erp.example.com",
      "https://erp.example.com/other", "https://erp.example.com/?a=1",
    ]) {
      expect(readAddress(typed)).toEqual({ refused: "address" });
    }
  });

  test("a key is read as a person or a host writes it", () => {
    expect(readKey(" Acme-Back ")).toBe("acme_back");
    for (const typed of ["", "a b", "acme.com", "<x>"]) expect(readKey(typed)).toBe(null);
    expect(hostOf({ origin: "https://lab.example:8443", key: "acme_back" })).toBe(
      "https://acme-back.lab.example:8443",
    );
  });
});

describe("an address that is not a plain one", () => {
  test("is refused, whatever it would be read as", () => {
    for (const typed of [
      "@erp.example.com", ":@erp.example.com", "user@erp.example.com", "https://@erp.example.com",
      "https://:@erp.example.com", "//erp.example.com", "https:erp.example.com", "https:/erp.example.com",
      "https:///erp.example.com", "http:80", "https:443", ":443", "443", "erp.example.com:", "erp.example.com:port",
      "erp.example.com?", "erp.example.com/?", "erp.example.com#", "erp.example.com/#", "erp.example.com?a=1",
      "erp.example.com.", "erp.example.com.:8443", "https://erp.example.com./", ".erp.example.com",
      "erp..example.com", "erp.example.com\\x", "erp.example.com//", "erp%2eexample.com", "[::1", "::1",
      "-erp.example.com", "erp.example.com:0", "erp.example.com:99999", "javascript:alert(1)",
    ]) {
      expect([typed, readAddress(typed)]).toEqual([typed, { refused: "address" }]);
    }
    // The browser's other ways to write a number as an address.
    for (const typed of ["0x7f.1", "2130706433", "127.1", "0177.0.0.1"]) {
      expect([typed, readAddress(typed)]).toEqual([typed, { refused: "address" }]);
    }
  });

  test("a plain one is read, an address by number too", () => {
    for (const [typed, origin] of [
      ["erp.example.com:443", "https://erp.example.com"],
      ["erp", "https://erp"],
      ["erp-2.example.com/", "https://erp-2.example.com"],
      ["192.168.1.20:8443", "https://192.168.1.20:8443"],
      ["[2001:db8::1]:8443", "https://[2001:db8::1]:8443"],
      // Letters of another script are shown as what they are.
      ["yеrly.app", "https://xn--yrly-v4d.app"],
    ] as const) {
      expect([typed, readAddress(typed)]).toEqual([typed, { origin }]);
    }
  });

  test("a key is a name under a host's own name, and under nothing else", () => {
    const at = (origin: string): string | null => hostOf({ origin, key: "acme" });
    expect(at("https://lab.example")).toBe("https://acme.lab.example");
    for (const origin of [
      "https://127.0.0.1", "https://192.168.1.20:8443", "https://[::1]", "https://[2001:db8::1]:8443",
      "https://erp", "https://localhost:8443", `https://${"a-long-name.".repeat(21)}com`,
    ]) {
      expect([origin, at(origin)]).toEqual([origin, null]);
    }
    // A name of a host is 63 characters at most.
    expect(hostOf({ origin: "https://lab.example", key: "a".repeat(63) })?.length).toBe(83);
    expect(hostOf({ origin: "https://lab.example", key: "a_" })).toBe(null);
  });
});

describe("words", () => {
  test("a code no dictionary has shows as it is, whatever it is called", () => {
    for (const code of ["constructor", "toString", "__proto__", "hasOwnProperty", "valueOf"]) {
      expect(tell({}, code)).toBe(code);
      expect(tell({ "a.b": "x {n}" }, "a.b", { n: code })).toBe(`x ${code}`);
      expect(tell({ "a.b": `x {${code}}` }, "a.b")).toBe("x …");
    }
    expect(tell({ "a.b": "{n} left", "c.d": "Two" }, "a.b", { n: "c.d" })).toBe("Two left");
  });
});

describe("a request that failed", () => {
  test("is named by what the platform says of it", () => {
    const said = (message: string): string =>
      faultOf(new TypeError(`Network request failed: ${message}`), true);
    // Measured on macOS with nsh 0.10.1.
    expect(said('io: invalid peer certificate: Other(OtherError("certificate is not trusted: -67843"))')).toBe("certificate");
    expect(said("io: failed to lookup address information: nodename nor servname provided, or not known")).toBe("address");
    expect(said("io: received corrupt message of type InvalidContentType")).toBe("address");
    expect(said("io: Connection refused (os error 61)")).toBe("off");
    expect(faultOf(new DOMException("signal timed out", "TimeoutError"), true)).toBe("off");
    // The names Apple's and Android's own network layers use.
    expect(said("The certificate for this server is invalid. (NSURLErrorDomain -1202)")).toBe("certificate");
    expect(said("java.security.cert.CertPathValidatorException: Trust anchor for certification path not found.")).toBe("certificate");
    expect(said("java.net.UnknownHostException: Unable to resolve host")).toBe("address");
    expect(said("The Internet connection appears to be offline. (-1009)")).toBe("offline");
  });

  test("is no connection whenever the phone has none", () => {
    expect(faultOf(new TypeError("io: Connection refused"), false)).toBe("offline");
  });
});

describe("the vault", () => {
  const at = { origin: "https://erp.example.com", key: "acme" };
  const name = `session ${at.origin} ${at.key}`;

  /** A plain storage and a safe that both take a moment. */
  function slow() {
    const items = new Map<string, string>();
    const safe = new FakeSafe();
    const module = safe.modules["phone-safe"];
    const later = async <T,>(work: () => T | Promise<T>): Promise<T> => {
      await new Promise<void>((done) => setTimeout(done, 1));
      return work();
    };
    const files: Files = {
      getItem: (key) => later(() => items.get(key) ?? null),
      setItem: (key, value) => later(() => void items.set(key, value)),
      removeItem: (key) => later(() => void items.delete(key)),
      keys: () => later(() => [...items.keys()]),
    };
    const vault = createVault(files, {
      read: (key) => later(() => module["Safe.read"](key)),
      keep: (key, secret) => later(() => module["Safe.keep"](key, secret)),
      remove: (key) => later(() => module["Safe.remove"](key)),
      clear: () => later(() => module["Safe.clear"]()),
    });
    return { items, safe, vault };
  }

  test("does what it is asked in the order it was asked", async () => {
    const { items, safe, vault } = slow();
    await Promise.all([vault.keep(at, "first"), vault.forget(at)]);
    expect([items.size, safe.items.size]).toEqual([0, 0]);
    await Promise.all([vault.forget(at), vault.keep(at, "second"), vault.keep(at, "third")]);
    expect(safe.items.get(name)).toBe("third");
    expect(await vault.read(at)).toEqual({ token: "third" });
  });

  test("keeps who sends with the token, and brings none back with it", async () => {
    const { items, safe, vault } = slow();
    await vault.keep(at, "token");
    expect(await vault.name(at, "token", { own: "a", person: "b" })).toBe(true);
    expect(await vault.read(at)).toEqual({ token: "token", own: "a", person: "b" });
    safe.refuses = "to keep";
    expect(await vault.name(at, "token", { person: "c" })).toBe(false);
    safe.refuses = "nothing";
    expect(await vault.read(at)).toEqual({ token: "token", own: "a", person: "b" });
    await Promise.all([vault.forget(at), vault.name(at, "token", { person: "c" })]);
    expect([items.size, safe.items.size]).toEqual([0, 0]);
    // Late, when another session has the place: that one stays as it is.
    await vault.keep(at, "next");
    expect(await vault.name(at, "token", { person: "b" })).toBe(false);
    expect(await vault.read(at)).toEqual({ token: "next" });
    safe.refuses = "to read";
    expect(await vault.name(at, "next", { person: "c" })).toBe(false);
  });

  test("tells a safe that refuses from one that has nothing", async () => {
    const { items, safe, vault } = slow();
    expect(await vault.read(at)).toBe(null);
    await vault.keep(at, "token");
    safe.refuses = "to read";
    expect(await vault.read(at)).toBe("refused");
    expect([items.size, safe.items.size]).toEqual([1, 1]);
    safe.refuses = "nothing";
    expect(await vault.read(at)).toEqual({ token: "token" });
    // A mark with nothing behind it is no session, and goes.
    safe.items.clear();
    expect(await vault.read(at)).toBe(null);
    expect(items.size).toBe(0);
  });

  test("on a phone with no room left, keeps no token by half and still forgets one", async () => {
    const { items, safe, vault } = slow();
    const change = { isRefused: false };
    const full = <T,>(work: () => Promise<T>): Promise<T> =>
      change.isRefused ? Promise.reject(new Error("no space left")) : work();
    const files: Files = {
      getItem: (key) => Promise.resolve(items.get(key) ?? null),
      setItem: (key, value) => full(async () => void items.set(key, value)),
      removeItem: (key) => full(async () => void items.delete(key)),
      keys: () => Promise.resolve([...items.keys()]),
    };
    const module = safe.modules["phone-safe"];
    const narrow = createVault(files, {
      read: async (key) => module["Safe.read"](key),
      keep: async (key, secret) => void module["Safe.keep"](key, secret),
      remove: async (key) => void module["Safe.remove"](key),
      clear: async () => void module["Safe.clear"](),
    });
    // A session that cannot be kept lasts as long as the app is open.
    change.isRefused = true;
    expect(await narrow.keep(at, "token")).toBe(false);
    expect(safe.items.size).toBe(0);
    // Signing out takes the token away, whatever the plain files say.
    change.isRefused = false;
    expect(await narrow.keep(at, "token")).toBe(true);
    change.isRefused = true;
    await narrow.forget(at);
    expect(safe.items.size).toBe(0);
    expect(await narrow.read(at)).toBe(null);
    expect(await vault.read(at)).toBe(null);
  });

  test("says of a write's key that it is not kept when the app's own files refuse", async () => {
    const full = (): Promise<never> => Promise.reject(new Error("no space left"));
    const files = { getItem: full, setItem: full, removeItem: full, keys: full } as Files;
    const module = new FakeSafe().modules["phone-safe"];
    const { writes } = createVault(files, {
      read: async (key) => module["Safe.read"](key),
      keep: async (key, secret) => void module["Safe.keep"](key, secret),
      remove: async (key) => void module["Safe.remove"](key),
      clear: async () => void module["Safe.clear"](),
    });
    expect(await writes.all()).toEqual([]);
    expect(await writes.read("one")).toBe("refused");
    expect(await writes.keep("one", "[]")).toBe(false);
  });
});

describe("the two builds", () => {
  test("differ in their settings and nowhere else", () => {
    expect([xl.id, xl.version, xl.build]).toEqual(["tech.yerly.YerlyXL", "2.0.0", 300]);
    expect([plus.id, plus.version, plus.build]).toEqual(["tech.yerly.YerlyPlus", "3.0.0", 300]);
    expect(Object.keys(plus).sort()).toEqual(Object.keys(xl).sort());
  });

  test("the app's own words are in three languages", () => {
    expect(Object.keys(tr)).toEqual(Object.keys(en));
    expect(Object.keys(de)).toEqual(Object.keys(en));
  });
});

describe("a list that is pulled", () => {
  test("asks once for each length it has, whatever comes before its new rows are drawn", () => {
    const near = pulling();
    const at = (y: number, height: number): boolean =>
      near({ offset: { y }, size: { height: 764 }, contentSize: { height } });
    expect([at(0, 764), at(200, 2_559)]).toEqual([false, false]);
    expect(at(280, 2_559)).toBe(true);
    // The rows have come, and these were measured before they were drawn.
    expect([at(301, 2_559), at(310, 2_559)]).toEqual([false, false]);
    expect([at(320, 4_900), at(2_600, 4_900)]).toEqual([false, false]);
    expect([at(2_700, 4_900), at(2_710, 4_900)]).toEqual([true, false]);
  });
});

describe("pictures by the door", () => {
  const MB = 1024 * 1024;
  const png = { headers: { "content-type": "image/png" } };
  const door = (ask: () => Promise<Response>): Door =>
    new Door(
      { origin: "https://erp.example.com", key: "acme" },
      ask,
      createVault({ getItem: () => Promise.resolve(null) } as unknown as Files, new FakeSafe() as never),
      () => "en",
    );

  test("one with no end is let go of at the limit, and not kept in memory", async () => {
    let sent = 0;
    let stopped = false;
    const endless = new ReadableStream<Uint8Array>({
      pull(controller) {
        sent += 1;
        // A reader that has no limit would never come back.
        if (sent > 60) controller.close();
        else controller.enqueue(new Uint8Array(MB));
      },
      cancel() {
        stopped = true;
      },
    });
    const picture = await door(() => Promise.resolve(new Response(endless, png))).picture("logo");
    expect(picture).toBe(null);
    expect(stopped).toBe(true);
    expect(sent).toBeLessThan(25);
  });

  test("a page of many asks for a few at a time, and gets them all", async () => {
    let now = 0;
    let most = 0;
    const one = door(async () => {
      now += 1;
      most = Math.max(most, now);
      await new Promise<void>((done) => void setTimeout(done, 5));
      now -= 1;
      return new Response(new Uint8Array([1, 2, 3]), png);
    });
    const drawn = await Promise.all(Array.from({ length: 30 }, (_, n) => one.picture(`p${n}`)));
    expect(new Set(drawn)).toEqual(new Set(["data:image/png;base64,AQID"]));
    expect(most).toBeLessThan(5);
  });
});

describe("a table on a phone", () => {
  const tableOf = (width: number): Record<string, unknown> => {
    for (const message of adapted(listScreen, width) as {
      updateComponents?: { components: Record<string, unknown>[] };
    }[]) {
      const table = message.updateComponents?.components.find((each) => each["component"] === "Table");
      if (table !== undefined) return table;
    }
    throw new Error("no table");
  };

  test("a row that opens is its main column with one value under it", () => {
    expect(tableOf(390)["columns"]).toEqual([
      { field: "name", grow: true, label: "partners.field.name", below: "code" },
    ]);
  });

  test("a wide window keeps every column", () => {
    expect((tableOf(800)["columns"] as unknown[]).length).toBe(4);
  });
});
