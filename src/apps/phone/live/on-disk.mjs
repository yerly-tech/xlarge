// What the packaged Yerly XL leaves on a phone, looked at from outside, on a
// booted iOS simulator:
//
//   node src/apps/phone/live/on-disk.mjs <Yerly XL.app> <simulator's UDID>
//
// The app finds a token in its plain file, as a version before the safe left it,
// and a server that does not answer. The token has to end in the Keychain, on
// this device only, and in no file and no log; a second installation has to
// drop it. The app is removed at the end.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, relative } from "node:path";

const [bundle, device] = process.argv.slice(2);
const { id } = JSON.parse(readFileSync(new URL("../xl/settings.json", import.meta.url), "utf8"));
const TOKEN = `token-for-the-disk-${Date.now()}`;
const ORIGIN = "https://127.0.0.1:9";
const SLOT = `session ${ORIGIN} one`;
const keychain = join(
  homedir(), "Library/Developer/CoreSimulator/Devices", device, "data/Library/Keychains/keychain-2-debug.db",
);

const run = (program, ...args) => execFileSync(program, args, { encoding: "utf8", maxBuffer: 1 << 28 });
const simctl = (...args) => run("xcrun", "simctl", ...args).trim();
const wait = (ms) => new Promise((done) => setTimeout(done, ms));
/** How the app's Keychain items may be read, and whether they synchronise. */
const items = () =>
  run("sqlite3", "-readonly", keychain, `select pdmn, sync from genp where agrp like '%${id}'`).trim();
const folder = () => simctl("get_app_container", device, id, "data");

function files(at) {
  return readdirSync(at).flatMap((name) => {
    const path = join(at, name);
    return statSync(path, { throwIfNoEntry: false })?.isDirectory() ? files(path) : [path];
  });
}
const holding = (text) => files(folder()).filter((path) => readFileSync(path).includes(text));

let wrong = 0;
function is(what, found, expected) {
  const good = JSON.stringify(found) === JSON.stringify(expected);
  if (!good) wrong += 1;
  console.log(`${good ? "ok   " : "WRONG"} ${what}: ${JSON.stringify(found)}`);
}
async function until(work) {
  for (let n = 0; n < 60 && !work(); n += 1) await wait(500);
  await wait(1500);
}
async function open() {
  simctl("launch", device, id);
  await wait(4000);
}
const close = () => simctl("terminate", device, id);

const began = new Date(Date.now() - 1000);
simctl("install", device, bundle);
await open();
close();
const data = join(folder(), "Library/Application Support/nsh", id);
is("the app's folder is there", existsSync(data), true);
for (const path of [data, join(folder(), "Library/HTTPStorages"), join(folder(), "Library/SplashBoard")]) {
  const marked = run("xattr", path).includes("com_apple_backup_excludeItem");
  is(`left out of backups, ${relative(folder(), path)}`, marked, true);
}

mkdirSync(data, { recursive: true });
writeFileSync(join(data, "storage.json"), JSON.stringify({ place: JSON.stringify({ origin: ORIGIN, key: "one" }) }));
writeFileSync(join(data, "storage.log"), `${JSON.stringify(["set", SLOT, TOKEN])}\n`);
await open();
await until(() => holding(TOKEN).length === 0);
is("files that hold the token", holding(TOKEN).map((path) => relative(folder(), path)), []);
is("the plain file names the session", holding(SLOT).length > 0, true);
// cku: after the first unlock, this device only.
is("the Keychain's item", items(), "cku|0");
close();
await open();
is("the item after another start", items(), "cku|0");
close();
console.log("files the app has:");
for (const path of files(folder())) console.log(`      ${relative(folder(), path)} (${statSync(path).size})`);

simctl("uninstall", device, id);
is("the item of the removed app", items(), "cku|0");
simctl("install", device, bundle);
await open();
await until(() => items() === "");
is("the item after installing again", items(), "");
close();
const at = (date) => new Date(date.getTime() - date.getTimezoneOffset() * 60000).toISOString().slice(0, 19).replace("T", " ");
const log = simctl("spawn", device, "log", "show", "--info", "--debug", "--start", at(began));
is("the phone's log says the token", log.includes(TOKEN), false);
is("the phone's log names the app", log.includes(id), true);
simctl("uninstall", device, id);
process.exit(wrong === 0 ? 0 : 1);
