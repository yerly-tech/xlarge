import { open, type App, type OpenOptions } from "nsh/test";
import { EMAIL, FakeSafe, FakeServer, PASSWORD, network } from "./fake";

export const place = (origin: string, key: string): string => JSON.stringify({ origin, key });

/** What the safe has of a session once the server said that it is of `EMAIL`:
 *  the token, and the SHA-256 of the e-mail. */
export const sessionOf = (token: string | undefined): string =>
  JSON.stringify({
    token,
    person: "e497a940652c7c11020761b448afc9b2fb7f1d16a38b7fe0e36312f38e942b59",
  });

/** Yerly XL, opened on servers that stand in for real ones. */
export const xl = (
  servers: readonly FakeServer[],
  options: Partial<OpenOptions> = {},
  entry = "../xl/App.tsx",
): Promise<App> =>
  open(entry, {
    locale: "en-US",
    modules: new FakeSafe().modules,
    ...options,
    network: network(...servers),
  });

/** How often the server was asked for an action. */
export const asked = (app: App, name: string): number =>
  app.requests().filter((request) => request.body?.includes(`"name":"${name}"`)).length;

export async function toOwnServer(app: App, address: string, key: string): Promise<void> {
  await app.waitFor("id:own");
  await app.press("id:own");
  await app.type("id:address", address);
  await app.type("id:key", key);
  await app.press("id:go");
}

export async function signIn(
  app: App,
  password: string = PASSWORD,
  email: string = EMAIL,
): Promise<void> {
  await app.waitFor("id:auth.sign-in:root:submit");
  await app.type("id:auth.sign-in:email", email);
  await app.type("id:auth.sign-in:password", password);
  await app.press("id:auth.sign-in:root:submit");
}
