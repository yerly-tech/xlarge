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
