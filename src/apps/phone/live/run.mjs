// Walks the phone app against a real server started here: this repository's
// xlarge-server on an in-memory database, as the browser walks start theirs.
// Nothing leaves this machine and nothing is kept.
//
//   node src/apps/phone/live/run.mjs <server> [--customers 450] [--capture]
//
// --capture also writes the answers the other tests' stand-in server gives
// (tests/fixtures), so that they are the real server's and not our idea of them.
import { spawn, spawnSync } from "node:child_process";
import { createHmac, randomBytes } from "node:crypto";
import { closeSync, mkdirSync, openSync, readFileSync, writeFileSync } from "node:fs";
import https from "node:https";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../../..", import.meta.url));
const work = `${root}/target/phone-live`;
const fixtures = new URL("../tests/fixtures/", import.meta.url);
const [server, ...flags] = process.argv.slice(2);
const customers = Number(flags[flags.indexOf("--customers") + 1] || 450) || 450;
const PORT = 18236;
const TLS_PORT = 18237;
const origin = `http://127.0.0.1:${PORT}`;
const EMAIL = "dev@localhost";
const PASSWORD = "a-development-password-for-tests";
const wait = (ms) => new Promise((done) => setTimeout(done, ms));

mkdirSync(work, { recursive: true });
writeFileSync(`${work}/sealing.key`, randomBytes(32).toString("hex"));

let token = null;
async function act(name, context = {}, language = "en") {
  const response = await fetch(`${origin}/api/v1/action`, {
    method: "POST",
    headers: {
      "content-type": "application/a2ui+json",
      "x-xl-language": language,
      ...(token ? { authorization: `Bearer ${token}` } : {}),
    },
    body: JSON.stringify({ version: "1.0", action: { name, surfaceId: "", context } }),
  });
  const body = await response.json();
  if (!response.ok) throw new Error(`${name} answered ${response.status} ${JSON.stringify(body)}`);
  return body;
}

/** An authenticator app's code for `secret` at a thirty-second step (RFC 6238). */
function codeAt(secret, step) {
  let bits = "";
  for (const c of secret) bits += "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(c).toString(2).padStart(5, "0");
  const key = Buffer.from(bits.match(/.{8}/g).map((byte) => parseInt(byte, 2)));
  const counter = Buffer.alloc(8);
  counter.writeBigUInt64BE(BigInt(step));
  const digest = createHmac("sha1", key).update(counter).digest();
  const at = digest[19] & 15;
  return String((digest.readUInt32BE(at) & 0x7fffffff) % 1_000_000).padStart(6, "0");
}

async function secondStepOn() {
  const screen = await act("screen:auth.own-second-step");
  const link = screen.find((m) => m.updateDataModel)?.updateDataModel.value.setup.link;
  const secret = new URL(link).searchParams.get("secret");
  await act("auth.second_step_on", { appCode: codeAt(secret, Math.floor(Date.now() / 30_000)) });
  return secret;
}

/** Not waited for with spawnSync: the server with the bad certificate is this
 *  process, and has to answer meanwhile. */
function nshTest(file, env) {
  const ran = spawn("nsh", ["test", `src/apps/phone/live/${file}`], {
    cwd: root,
    stdio: "inherit",
    env: {
      ...process.env,
      XL_PHONE_ORIGIN: origin,
      XL_PHONE_TLS: `https://127.0.0.1:${TLS_PORT}`,
      XL_PHONE_CUSTOMERS: String(customers),
      ...env,
    },
  });
  return new Promise((done) => ran.on("exit", (code) => done(code ?? 1)));
}

/** Every dotted code in a screen: what its words are asked for. */
function codesIn(value, found) {
  if (typeof value === "string" && /^[a-z_]+(\.[a-z0-9_]+)+$/.test(value)) found.add(value);
  else if (Array.isArray(value)) value.forEach((each) => codesIn(each, found));
  else if (value && typeof value === "object") Object.values(value).forEach((each) => codesIn(each, found));
}

async function capture(id) {
  const list = await act("screen:partners.list");
  const data = list.find((message) => message.updateDataModel).updateDataModel.value;
  data.partners = data.partners.slice(0, 1);
  const record = await act("screen:partners.partner", { id });
  const kept = token;
  token = null;
  const signIn = await act("screen:auth.sign-in");
  await secondStepScreen();
  token = kept;
  const codes = new Set([
    "list.search", "list.empty", "list.more", "action.cancel", "action.confirm", "action.back",
    "action.bad_input", "action.save", "identity.bad_credentials", "identity.no_session",
    "identity.wrong_second_step_code", "identity.second_step_too_many_wrong",
    "partners.kind.customer", "partners.kind.supplier", "partners.kind.both",
    "partners.archived.true", "partners.archived.false", "list.board", "talk.none", "talk.send",
    "invoice.e_profile.temel",
    "field.ambiguous_number", "field.ambiguous_integer", "field.invalid_number", "field.invalid_integer",
  ]);
  const screens = { "sign-in": signIn, "second-step": secondStep, list, record };
  Object.values(screens).forEach((screen) => codesIn(screen, codes));
  for (const [name, screen] of Object.entries(screens)) put(name, screen);
  const words = {};
  for (const language of ["tr", "en", "de"]) {
    const all = await (await fetch(`${origin}/api/v1/i18n/${language}`)).json();
    words[language] = Object.fromEntries([...codes].sort().filter((c) => c in all).map((c) => [c, all[c]]));
  }
  put("i18n/words", words);
}

let secondStep = null;
/** The second step's screen is drawn only for a sign-in that waits for it. */
async function secondStepScreen() {
  const held = token;
  token = null;
  const grant = await act("auth.sign_in", { email: EMAIL, password: PASSWORD });
  if (grant.next) {
    token = grant.token;
    secondStep = await act(`screen:${grant.next}`);
  }
  token = held;
}

function put(name, value) {
  writeFileSync(new URL(`${name}.json`, fixtures), `${JSON.stringify(value, null, 1)}\n`);
}

const log = openSync(`${work}/server.log`, "w");
const child = spawn(server, ["--db", "mem://", "serve", "--port", String(PORT)], {
  cwd: root,
  stdio: ["ignore", log, log],
  env: {
    ...process.env,
    NO_COLOR: "1",
    // A debug build's actions need more stack than a thread's default.
    RUST_MIN_STACK: "16777216",
    XLARGE_DEV_PASSWORD: PASSWORD,
    XLARGE_RATE_PER_MINUTE: "1000000",
    XLARGE_GUARD: "testing",
    XLARGE_SEALING_KEY_FILE: `${work}/sealing.key`,
  },
});
let failed = 1;
let secure = null;
try {
  let up = false;
  // A debug build sows every module first, which a busy machine takes minutes over.
  for (let i = 0; i < 1200 && !up; i += 1) {
    if (child.exitCode !== null) throw new Error("the server stopped; see target/phone-live/server.log");
    up = await fetch(`${origin}/health`).then((r) => r.ok, () => false);
    if (!up) await wait(500);
  }
  if (!up) throw new Error("the server did not answer in ten minutes");

  // The same server behind a certificate nobody signed.
  const made = spawnSync("openssl", [
    "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=127.0.0.1",
    "-addext", "subjectAltName=IP:127.0.0.1", "-keyout", `${work}/tls.key`, "-out", `${work}/tls.crt`,
  ]);
  if (made.status !== 0) throw new Error(String(made.stderr));
  secure = https
    .createServer(
      { key: readFileSync(`${work}/tls.key`), cert: readFileSync(`${work}/tls.crt`) },
      (_request, response) => response.end("ok"),
    )
    .listen(TLS_PORT, "127.0.0.1");

  token = (await act("auth.sign_in", { email: EMAIL, password: PASSWORD })).token;
  const first = await act("partners.create", {
    code: "C-1", name: "Cobalt Harbor Supply", kind: "customer", email: "finance@cobaltharbor.example",
  });
  const began = Date.now();
  let next = 2;
  const one = async () => {
    while (next <= customers) {
      const n = next++;
      await act("partners.create", { code: `C-${n}`, name: `Customer ${String(n).padStart(5, "0")}`, kind: "customer" });
    }
  };
  await Promise.all(Array.from({ length: 12 }, one));
  console.log(`${customers} customers made in ${Math.round((Date.now() - began) / 1000)} s`);

  failed = await nshTest("list.test.tsx", {});
  if (failed === 0) {
    const secret = await secondStepOn();
    if (flags.includes("--capture")) await capture(first.id);
    // A code is good once, so the walk's own is the next one.
    await wait(30_000 - (Date.now() % 30_000) + 1_000);
    failed = await nshTest("second_step.test.tsx", { XL_PHONE_SECRET: secret });
  }
} catch (error) {
  console.error(error);
  failed = 1;
} finally {
  secure?.close();
  child.kill();
  closeSync(log);
}
process.exit(failed);
