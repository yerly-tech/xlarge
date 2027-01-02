---
status: accepted
date: 2026-10-28
---

# 0046 — The mobile apps

**Relates to:** 0047 (the desktop apps). **Amended** 2026-12-06: every native
client is built on nsh with A2UI, no wrapped web view (see the end).

## Context

Spec 145, section G, left the phone open. ADR 0006, amended
2026-10-07, had the mobile app wrap the web client with Capacitor, and
come last. The owner then asked about Flutter. The product is
server-driven: screens are files under `surfaces/`, and the server sends
them as A2UI. A renderer can draw those screens without a second copy of
the product. G asked for a short spike, then an ADR choosing among
Flutter, Capacitor, and the web client at a phone's width until later.

The store listing stands beside that question. Spec 145, question 4, answered
2026-10-23: the App Store app stays on sale, and the new app replaces it
later. The listing is the previous system's "Yerly XL: Cepte ERP" 1.0
(`tech.yerly.YerlyXL`), READY_FOR_SALE since 2026-06-20. Its server
`demo.yerly.app` no longer answers, so a person who installs it today
cannot sign in. Nothing from the new apps goes to Apple before the company
decides when the listing is replaced.

## What was tried

Spec 155, approved on 2026-10-27, is the spike. Three
throwaway renderers, plus the web client at 390 wide as the phone-width
baseline. Each native client asks the server for a screen and draws the
A2UI messages the web client reads (`createSurface`, `updateComponents`,
`updateDataModel` from `POST /api/v1/action`, words from
`GET /api/v1/i18n/{language}` — since spec 170 the client asks
`/api/v1/i18n/{language}?screen=<name>` and gets the shell plus that
screen's module, not every module's labels). It holds no screen written for one
module. The surfaces were a list (`invoice.invoices`), a record card
(`lab_samples.sample`, the day's sample S-000001) and the booking form
on `appointment.list` (submit `appointment.create`). The invoice list is
empty, which is what that laboratory day contains. Sign-in was a dev
session on a local server seeded with that day.

The trial clients (`ios-trial`, `android-trial` and `flutter-trial`) are
not in this tree; they are kept for the native client's spec to start from.
The documents and the pictures are in this tree.

Measured on that trial, 2026-10-28, and recorded in spec 155. Flutter
3.47.8, one codebase, Cupertino widgets on iOS and Material 3 on
Android. Flutter draws its own widgets; Cupertino imitates iOS. SwiftUI
ran on the iPhone 17 Pro simulator; the trial project sets the iOS
deployment target to 26.0. Compose used Android Gradle Plugin 9.1.0,
the Compose compiler plugin 2.4.21, Compose BOM 2026.06.01, compileSdk 36
and Material 3. The four app builds are debug. Spec 155 records that a debug Flutter
app carries the debug engine, which is most of the Flutter size below.
The web figure is a browser already open on the dev server: the clock
runs from navigation until the invoice list is on screen, menu included,
and the size is the built client.

Cold start is a stopped process to the first ready paint. Scroll is the
sample card, which runs past the bottom of the screen. Each client
reported that the scroll moved.

| | Cold start | Scroll | App size | Renderer lines |
|---|---|---|---|---|
| iOS, SwiftUI | 484 ms | moved | 1.1 MB | 1,277 |
| iOS, Flutter | 718 ms | moved | 139 MB | 2,258 |
| Android, Compose | 1,099 ms | moved | 28 MB | 1,102 |
| Android, Flutter | 1,094 ms | moved | 144 MB | 2,258 |
| Web, 390 wide | 450 ms | moved | 1.8 MB | 5,545 |

The ready lines are `native-trial ready ms=484` (SwiftUI), `ms=1099`
(Compose), `ms=718` (Flutter on iOS), `ms=1094` (Flutter on Android)
and `web cold ms=450`. Renderer lines, as spec 155 names them: SwiftUI
is `NativeTrialApp.swift`, `Render.swift` and `Wire.swift`. Compose is
`MainActivity.kt`, `Render.kt` and `Wire.kt`. Flutter is `main.dart`,
`render.dart`, `wire.dart`, plus `AppDelegate.swift` and
`MainActivity.kt`, and that 2,258 is the one codebase on both Flutter
rows. The web count is `renderer.tsx`, `surface.tsx`, `protocol.ts` and
`main.tsx`.

The kinds drawn are the ones those three surfaces use: Card, Table,
Detail, Columns, Form, Field, Button, and a plain reading of a
Conversation. The rest of the catalog was left as a gap.

The pictures, each screen in light and dark, are named here by path.

SwiftUI, iPhone 17 Pro:

- `docs/measurements/native-trial/ios-invoices-light.png`
- `docs/measurements/native-trial/ios-invoices-dark.png`
- `docs/measurements/native-trial/ios-sample-light.png`
- `docs/measurements/native-trial/ios-sample-dark.png`
- `docs/measurements/native-trial/ios-book-light.png`
- `docs/measurements/native-trial/ios-book-dark.png`

Compose, the Android emulator:

- `docs/measurements/native-trial/android-invoices-light.png`
- `docs/measurements/native-trial/android-invoices-dark.png`
- `docs/measurements/native-trial/android-sample-light.png`
- `docs/measurements/native-trial/android-sample-dark.png`
- `docs/measurements/native-trial/android-book-light.png`
- `docs/measurements/native-trial/android-book-dark.png`

Flutter on the same iPhone 17 Pro simulator:

- `docs/measurements/native-trial/flutter-ios-invoices-light.png`
- `docs/measurements/native-trial/flutter-ios-invoices-dark.png`
- `docs/measurements/native-trial/flutter-ios-sample-light.png`
- `docs/measurements/native-trial/flutter-ios-sample-dark.png`
- `docs/measurements/native-trial/flutter-ios-book-light.png`
- `docs/measurements/native-trial/flutter-ios-book-dark.png`

Flutter on the same Android emulator:

- `docs/measurements/native-trial/flutter-android-invoices-light.png`
- `docs/measurements/native-trial/flutter-android-invoices-dark.png`
- `docs/measurements/native-trial/flutter-android-sample-light.png`
- `docs/measurements/native-trial/flutter-android-sample-dark.png`
- `docs/measurements/native-trial/flutter-android-book-light.png`
- `docs/measurements/native-trial/flutter-android-book-dark.png`

The web client at 390 wide:

- `docs/measurements/native-trial/web-invoices-390-light.png`
- `docs/measurements/native-trial/web-invoices-390-dark.png`
- `docs/measurements/native-trial/web-sample-390-light.png`
- `docs/measurements/native-trial/web-sample-390-dark.png`
- `docs/measurements/native-trial/web-book-390-light.png`
- `docs/measurements/native-trial/web-book-390-dark.png`

## Decision

Accepted 2026-10-28.

The mobile apps of the company's products, xlarge's among them, are native. iOS is SwiftUI.
Android is Jetpack Compose. Each app is one shared renderer: it draws
the screen definitions its server sends, which is the approach the trial
proved. A module's screen is not written a second time inside the app.

Capacitor stays the fallback. It keeps wrapping the web client until a
native renderer of that product draws the catalog.

Desktop stays Tauri, as ADR 0006 left it. The trial's code stays off
main. This decision adds no client. The apps themselves wait for their
own spec (spec 145, Not doing).

## Consequences

**What a surface promises a native renderer.** A screen is data, a file
under `surfaces/`. The server turns it into A2UI messages. The app ships
no component of its own. The promise is the one the web client already
relies on (the module contract, rule 9, and `src/catalog`):

- The protocol version is `1.0`, pinned as `PROTOCOL_VERSION` in
  `src/catalog/src/lib.rs`. Every envelope carries it. The string is `1.0`,
  not `v1.0`. The media type is `application/a2ui+json`. Opening a screen is
  `POST /api/v1/action` with an action named `screen:<id>`.
- `createSurface` names catalog id `tech.yerly.xlarge/v1`, written down as
  an A2UI 1.0 catalog definition in `src/catalog/catalog.json` (spec 208).
  `updateComponents` carries components in A2UI 1.0's own shape: `id`,
  `component`, the properties beside them, and a parent's `children` list.
  `updateDataModel` carries a JSON pointer and a value, and the value is
  required. The components and the data travel in separate messages.
- A `component` is one of the names in `component::ALL`. A surface
  that needs a new kind gets that kind added to the catalog, with a
  renderer test, for every client that ships. The catalog refuses a kind
  it does not define, so a renderer is never sent one.
- A property that is data is a pointer into the model, sent as
  `{"@path": "/…"}` where the catalog declares the property a binding. The
  words on a
  screen are dictionary keys, filled from
  `GET /api/v1/i18n/{language}?screen=<name>` (the whole dictionary when the
  screen is not named or not known). A button names an action (`module.verb`,
  or `screen:` / `export:`), and the renderer sends that action back at
  the same protocol version.
- Money and quantity in the model are decimal strings. `Columns` stacks
  on a narrow screen. A list pages through `/_more`.

The trial showed that a SwiftUI renderer and a Compose renderer can draw
a list, a record and a form from that promise. The product renderer
draws the rest of the catalog before it is the app people use. Until
that day, the fallback is the client that already draws every surface.

**What Capacitor keeps doing until then.** It stays as it was built
(ADR 0006, amended 2026-10-07, and spec 073). The web client is bundled
inside the shell, never loaded from the site, and built with its
server's address (`VITE_DOOR`). The session stays a bearer the client
keeps. Another of the company's apps uses that shell today; xlarge's own
shell wraps the same client. This decision leaves that path in place and
changes nothing in it. It is how a phone opens every screen while the
native renderers are still short of the catalog.

**Nothing to Apple before the listing is decided.** No build that comes
from this decision goes to Apple before the company decides when the listing
is replaced. The listing on sale now stays on sale until the new app
replaces it (spec 145, question 4). Replacing it is later work.

## What would reopen this

- The maintainer asks.
- A screen this product must ship cannot be sent as catalog messages, so
  the app would hold that module's own screen.
- A later measurement, written the way spec 155 wrote this one, of
  release builds that draw the whole catalog, shows the native renderers
  behind the web client at a phone's width on cold start. The Flutter
  sizes in the table are debug builds. A release build of Flutter, on
  the same three surfaces, that beats SwiftUI and Compose on cold start
  and on those pictures reopens Flutter for these apps.

## Amended 2026-12-06: every native client is built on nsh

The company's stack decision of 2026-12-06: every native client, on the phone
and on the desk, is built on nsh and draws the server's A2UI screens with
a2ui-nsh. None is a wrapped web view.

- **Superseded:** "iOS is SwiftUI. Android is Jetpack Compose." and
  "Capacitor stays the fallback". The xlarge app on the phone is the nsh client
  of spec 214 (one app on nsh that connects to any xlarge server), which is still a
  draft. Until it ships, a phone opens the web client in its browser; no
  Capacitor shell is built in its place (`door.ts` keeps its `VITE_DOOR`
  build, which this amendment does not touch).
- **Kept:** what a surface promises a native renderer (the section above): a
  screen is data from the server, the app ships no module's screen of its own,
  and a new kind enters the catalog with a renderer test. Nothing goes to
  Apple before Z12, and the listing on sale stays until the new app replaces it.
- Desktop: [ADR 0047](0047-the-desktop-apps.md) carries the same amendment.

## Amended 2026-12-24: the client's first screens

The nsh client is in `src/apps/phone`: one client, packaged as Yerly XL and as
Yerly+, which differ in one settings file each (spec 236). It connects, signs
in with the server's own screens, and draws the customers and one record. It is
not in a store, and a phone still opens the web client in its browser until it
is.

Two things of a surface are laid out by the app and not by a2ui-nsh, whose
parts keep a text on one line: a list whose rows open a record is drawn in two
wrapping lines on a window under 640 points, and a card's heading goes on a
line under its state. Both are about width alone: the values, the words and the
actions stay the server's. They go when the renderer wraps.

## Amended 2026-12-25: what holds after the security review

**The session.** A token is in the phone's own safe and nowhere else. A safe
that refuses, on a locked phone for one, is not an empty safe: nothing is
dropped, the person is told to unlock the phone and try again, and may sign in
anew instead. Keeping and forgetting take turns, in the app and in the native
part, so a token that was forgotten does not come back. On iOS an item is added,
and changed where it is when there is one. On Android each workspace has a key
of its own in the Keystore, and its file is written under another name and put
in place in one step. A key the system no longer honours is replaced, with the
one token it encrypted. A token from before, when one key encrypted them all, is
read with that key until it is kept again or removed.

**Signing out.** The phone forgets first and asks nobody for it: the pages are
cleared and the token is removed from the safe before anything is sent. Then the
server is told, with the token taken along for that one request. A phone with no
connection shows that nobody is signed in and why there is no sign-in page yet; a
server that was not told ends the session when it runs out. What was asked for
in a session that is over changes nothing in the next one, a refusal of the old
token included.

**A session the server ended.** The sign-in is put over the pages, and nobody
goes back past it. They are there again when the same person signs in, by the
e-mail the server says the session is of (`shell.describe`, and the sign-in's own
answer), with what was typed on them. For anybody else, and when the server had
not said yet whose the session was, they are dropped; in that second case the
person is told that what they typed could not be kept, and the record that was
open is not opened for whoever signs in next.

**What was typed.** It stays in its box until the server has said that the write
was done, in every kind of part. The renderer takes an action for sent as soon as
the app has it, so the app answers it itself, when the server has
(`client/sending.ts`). A refusal, a lost answer and a lost connection leave the
box as it was, and the words beside it say which it was; when the page has been
closed meanwhile they say that instead. While the write is on its way the part
that sent it takes no typing, and is one element to a screen reader that says so
(nsh 0.10.1 does not say it of a box inside a disabled view, measured): the
renderer empties the whole part when the write was done, so what was added
meanwhile would go with it. The rest of the page stays open, and the person can
leave it. An answer that comes late changes the page
it was sent from and no other. A page read again after a write takes the new
values and keeps its boxes when the server sends the same parts; a page with
other parts, or with a list that is searched, is drawn anew, and what was typed
elsewhere on it is lost.

**Numbers.** The phone uses the same `readTyped` as the web client. Each
edited number keeps the languages used to type it until the box is cleared.
The phone checks it before sending a form or a grid, moving to the next
wizard step or comparing a correction with a stored value. If an amount
could mean two things, the box keeps the text and shows both readings in
the reader's language. A whole-number box offers only the whole reading.
An untouched default or stored number keeps its original value.

**A write.** Every write that somebody signed in pressed for carries the server's
retry key, by the web client's own rule (`src/apps/web/src/write-key.ts`): the
same input sent again is the same key, and the server does it once. The server
names a retry by the person and the key together (`src/platform/src/once.rs`), so
a key that one person made is a new one when another sends it. A session that
ends, a person who changes and an owner the server never named therefore change
nothing about the keys. A session that is over is said before the server looks at
the key, so it settles nothing.
"It was not sent" is said only when no connection was made. Otherwise the app
says that it may have been done. The server takes no such key at the door,
before a sign-in, nor with what is sent without a name, and the words there do
not promise that it is done once.

**The key outlives the app** (`client/unresolved.ts`). It is stored before the
write leaves, for one server and workspace, and goes when everybody who sent it
was answered and a page has shown it, or after a day, which is how long the server
knows a key. Stored are the key, the time, a digest of the part and what it sent,
and a digest of each person who sent it with the key. All of it lies in the
phone's safe, and the app's plain storage says only that it is there: a short text
is guessed from its digest, and nsh's storage file keeps what was removed readable
for a while. What the safe has and cannot be read as this counts as nothing. A
safe that does not open is left as it is, and nothing is stored until it does.

**A key is let go only for the person whose write was answered** (2026-12-26).
That somebody was answered is written in the app's plain storage, as the digest of
the person and the key. The key is 128 random bits, so that digest tells nothing
about the text or the person, and it holds when the safe refuses the change. What
that person sends next is a new write with a new key; for another person the key
is still there, and the server tells the two apart. A person is the e-mail the
session is of. As long as the server has not named it, who sends is somebody, a
different one in each session, whose key stays for its day unless that same
session is answered. Who sends is kept with the session's token and goes with it,
the person as a digest and somebody as a random name, so it is the same after the
app was closed; what somebody sent and was answered counts for the person once the
server names them, and a person who is only remembered opens no page. When
neither the plain storage nor the safe takes it that a write was answered, the
person is told to look before entering the same again.

That the same sent again is not done twice is said only while the key is stored
and less than a day old. The person is told to look at the record first, and
nothing is sent, when the same waited for more than a day, and when the plain
storage says that keys are in the safe and the safe does not open, for then nobody
knows whether the same is among them. What they send after that is a new write.
Where the plain storage says nothing is there, a safe that refuses stops no write,
and nothing is promised. When the clock was set back, the key is still used, since
an old key is never worse than a new one, and nothing is promised of it. A clock
that was changed and is past the time of the key again is not noticed.

Twenty may wait in a workspace, and none is thrown away for another. The next new
write is not sent, and the person is told how many wait; one of the twenty sent
again still goes, and makes room when it is answered.

That a person was told to look is known for as long as the app is open. When they
then sent the same as a new write, and the app was closed before the safe opened
again, the key from before is still there the next time: the same words are then
answered as done already, the person is told so, and the time after that is new.

**Whose page it is.** The server's host is in the app's own bar on every page,
above what the server draws, on a surface nothing of the server's can cover or
copy. The key of a workspace is sent only to a server that has said it is ours.
An address is a host and a port; anything more is refused with words, and
`<key>.<host>` is tried only under a host's name.

**What a screen starts by itself.** An action that came without a press is sent
when the server describes it as a read, or when it is on the list in
`client/pressed.ts` with its reason. One is: `talk.seen`, which carries no retry
key, since doing it twice changes nothing. Anything else is not
sent, and the person is told. The renderer calls everything it sends a press,
but it takes the clock on which it waits for somebody to stop typing from the
app, so the app knows what was typed and what was pressed. An action may be both
in one part: it is decided by what happened, however deep in the part it is
named. A press still counts only from a part's own button: a form sends its write
from there and from nowhere else.

**Pictures.** The app draws the catalog's `Image` itself, and gives the renderer's
`QrCode` what it draws: the server's own drawing when it is shapes alone, with
only the attributes the server's codes have and no side over 2,000 pixels, and any
address through the app's door. No other part of the renderer takes an address to
the phone; `tests/pictures.test.tsx` lists them all and fails when one comes that
nobody has looked at. A picture is let go of at 20 MB while it is read, and four
are asked for at once. A picture is asked
for only at the server the person joined, with no redirect and no cookies, and
the session goes only to `/api/v1/files/`. PNG, JPEG, GIF and WebP are drawn;
anything else, and any other host, shows the picture's words. The catalog
promises no picture of another host.

**The list of open apps.** On iOS the app covers itself with its name while it
is not in use. On Android its window is `FLAG_SECURE`, which also refuses
screenshots, a person's own among them. nsh 0.10.1 has no setting for either;
both are the app's (`client/PhoneApp.tsx`, `safe/src/android.rs`) and go when it
has one.

**What it is built from.** `src/apps/phone/safe` has its own `Cargo.lock`.
`just licences`, `just advisories` and `just lint` ask about it as they do
about the workspace, and so does CI, where only the half the tests run on is
compiled: the Keychain's needs a Mac and the Keystore's an NDK. The lock holds
what nsh builds into the Android app. The runtime nsh brings for iOS is not in
it. The advisories that do not reach the app are in `docs/advisories.toml` under
`phone.triaged`, each with a day to look again and what would make it wrong.

## Amended 2027-01-02

**The workspace clock.** On sign-in and when opening a kept session the phone
asks `shell.describe` for the person, the reads and `workspace.timezone` together.
The first page loads alongside it and gives it up to half a second. A missing
or unknown zone leaves times as written. A late answer applies to new pages
without changing a page already shown. The zone lasts for that session alone.
A date and time typed together go without an offset. The server reads them in
the workspace's zone.

All four manifests list the 598 names and links in nsh 0.12.0's time zone
database. On the same phone sources, adding them took the release bytecode
from 581,535 to 1,574,191 bytes (129,109 more bytes with gzip).

**Missing parts.** An unknown part takes one quiet line in its place, in
the phone's language. It keeps the part's visibility rules. A child missing
from the answer gets a line only where its parent asks to show it. If the
whole screen is invalid, the app still reports the broken screen.

**Sign-in.** The phone leaves out the button for `auth.passkey_start` wherever
it occurs. Downloads still direct the person to a browser.
