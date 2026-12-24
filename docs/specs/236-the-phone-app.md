---
status: approved
date: 2026-12-24
---

# 236 — The phone app: connect, sign in, one list, one record

**Why.** People who use Yerly XL away from a desk open it in the phone's
browser. A company that runs its own server should have the same app as a
company on the hosted service, and its address, key and records should reach
nobody but its own server.

**What it is.** One client in `src/apps/phone`, written in TSX on nsh 0.10.1,
packaged twice: **Yerly XL** (`tech.yerly.YerlyXL`, 2.0.0) and **Yerly+**
(`tech.yerly.YerlyPlus`, 3.0.0), both from build 300. A build differs from the
other in one settings file: name, id, version, icon, palette and door. The
screens of the product are the server's A2UI messages, drawn by a2ui-nsh. The
app holds no screen of a module.

## What it does

1. **Connect.** Yerly+ opens its own door. Yerly XL asks: *I have a Yerly XL
   account* (the workspace's key) or *We have our own server* (an address and
   the workspace's key). The app accepts https only and follows no redirect.
2. **Check before keeping.** Two anonymous questions the door already answers:
   - `authenticate` on `/xmlrpc/2/common` with the key and no login. `false`
     says the key is the workspace at this address. `xmlrpc.wrong_database`
     says it is not. `workspace.unknown` says the server names workspaces by
     host, so the app asks once more at `<key>.<address>`, with `_` as `-`.
   - `screen:auth.sign-in`: the answer must open a surface of the catalog
     `tech.yerly.xlarge/v1` at protocol 1.0. Anything else is not our server.

   Refusals are told apart: wrong address, wrong key, a certificate that is not
   valid, a server that is off, no connection.
3. **Sign in** on the server's own screens, the second step included.
4. **Customers.** The server's `partners.list`, its search, and
   `partners.partner` for one record. Rows arrive a page at a time, from where
   `/_more` says the list stopped; the next page is asked for near the end.
5. **No connection.** The app says so and offers to try again. What was drawn
   stays. A read is asked again; a write is not repeated by itself.
6. **Look.** The theme is made from `design/safir/tokens.json`. System text
   size, dark mode, Turkish, English and German, labels for screen readers, and
   a screen 320 points wide.

## Sessions

A session is kept under the address and key of the server that gave it, and
only a request to that address carries it. Leaving a server forgets its session.
A token is never logged.

nsh 0.10.1 and nsh-extra 0.10.1 have no module for the phone's secure store
(nsh-extra has camera, location, photos, push, share and speech). The token
therefore lives in nsh's `Storage`, a file in the app's private folder, behind
one interface, `SessionVault`. **Missing before a store build:** a small Rust
nshm over the iOS Keychain and the Android Keystore, put behind that interface.

## Known limits

- Why a request failed is read from nsh's message, since it gives no code. The
  sentences were measured on macOS; those of iOS and Android were not, and a
  sentence the app does not know is told as a server that does not answer.
- Every row read stays drawn. After 10,000 a new page takes seconds on a busy
  Mac; a list that draws only what is in view waits for the renderer.
- Passkeys, single sign-on and file downloads need a browser or a file, and say
  that they are not here yet.

## What it does not do

No web view, no updater, no analytics, no offline work, no notifications, no
camera (so no QR code for the address yet), no payment.

## Done when

- [x] Both builds come from the same source and differ only in their settings.
      2026-12-24: `pure.test.ts`, "differ in their settings and nowhere else".
- [x] The five refusals are told apart, each with a test.
      2026-12-24: `connect.test.tsx`; wrong key, bad certificate and server off also
      against a real server, `live/list.test.tsx`.
- [x] Two servers' sessions do not mix; a token goes only to its own server.
      2026-12-24: `sessions.test.tsx`.
- [x] On the own-server path no request goes to an address of ours.
      2026-12-24: `connect.test.tsx`.
- [x] Sign-in with a second step, the list, its search and a record work against
      a real local server.
      2026-12-24: `just phone-walk`, against `xlarge-server` on an in-memory database.
- [x] 10,000 customers load by pages.
      2026-12-24: `just phone-walk 10000`, 10,001 rows in 51 pages in 22 s on a Mac,
      headless; `list.test.tsx` holds it without a server.
- [x] A lost connection keeps what was drawn and offers to try again.
      2026-12-24: `list.test.tsx`, "a line that is lost".
- [x] 320 points wide, large text, dark mode and three languages have a test.
      2026-12-24: `look.test.tsx`, at text sizes 1 and 2.
- [ ] Measured on real phones: not in this job.
