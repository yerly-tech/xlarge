import { describe, expect, test } from "nsh/test";
import { hostOf, readAddress, readKey } from "../client/address";
import de from "../client/i18n/de.json";
import en from "../client/i18n/en.json";
import tr from "../client/i18n/tr.json";
import { adapted } from "../client/adapt";
import { faultOf } from "../client/net";
import plus from "../plus/settings.json";
import xl from "../xl/settings.json";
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
