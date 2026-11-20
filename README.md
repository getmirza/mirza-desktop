# Mirza desktop dictation

Press a shortcut in any program, speak, press it again: the text is typed where the
cursor is. One app for Windows, macOS and Linux, built with Tauri 2 (a Rust core and a
small web window). It uses the same live-dictation service and the same Mirza account
as the Android keyboard, and shares no code with it.

This is steps D1 and D3 of the desktop plan (`docs/DESKTOP_IOS_DICTATION_PLAN_2026-11.md`
in the Mirza hub): online dictation with what the Android keyboard has around it (the
subscription, buying, the language and cleanup settings, recent writings, recovery from
a broken connection).

**Status: no dictation has been spoken into it yet, and no request of D3 has been made
with a real account.** It was built and tested on a server with no screen and no
microphone. Everything that needs neither is covered by automated tests against local
servers that speak the service's protocol, and the Linux build was tried on a virtual
X11 desktop. The rest is the checklist in [Test on a real machine](#test-on-a-real-machine).

## What works

| Part | State |
|---|---|
| Sign-in with the Mirza account (device code: the app shows a code, the browser confirms it) | Built; the flow logic is tested with a fake server. Not yet done with a real account. |
| Token kept in the OS keychain (Keychain, Credential Manager, Secret Service) | Built; storage logic tested with a fake keychain. |
| Global shortcut, default `Ctrl+Alt+Space`, changeable in the window, press to start and press to stop | Checked on a virtual X11 desktop (`scripts/x11-check.sh`). Not yet on macOS or Windows. |
| Microphone capture, converted to 16 kHz mono PCM s16le | Conversion tested. Capture needs a real microphone. |
| Live socket: the Android keyboard's config plus `"purpose":"dictation"`, audio, `end`, text | Tested end to end against a local server that speaks the protocol. TLS and the refusal of a bad token were checked once against production. |
| Insert into the focused app: save clipboard, set text, paste, restore clipboard | Order of steps tested with a fake clipboard. Real paste and restore checked on a virtual X11 desktop, also under a Persian layout. Not yet on macOS or Windows. |
| Persian messages for no network, no credit, subscription used up, sign-in expired | Tested. |
| Local event log, one session id per dictation, never the text or the audio | Tested. |
| Tray icon with a menu; closing the window keeps the app in the tray | Built. Needs a real desktop. |
| Subscription card: hours and minutes left and the Jalali end date, read again when the window comes to the front and after each dictation | Request and sentences tested with a local server. Not yet read from a real account. |
| Notice of where a dictation is paid from (subscription or coins), with the Android keyboard's rules and sentences; a system notification when the window is not in front | Rules tested. The notification needs a real desktop. |
| Buying a package on the site: three buttons, the shop's payment page opens in the browser (only an `https` link) | Request tested with a local server. No real purchase was made. |
| Spoken language: Persian and English, only Persian, only English (`language_hints`) | Tested. |
| Text cleanup after a dictation: off, fast, precise; the raw text is inserted when it fails or takes more than 8 s | Tested with a local server. Not yet with the real service. |
| «نوشته‌های اخیر»: the last 10 dictations kept on this machine with «پاک کردن», the account's last 30 from the server, a copy button on every row | Storage and request tested. The copy button needs a real desktop. |
| Recovery of a broken connection: up to 3 new links that get the whole recording again, else the recording as one WAV file after the user stops | Tested end to end against local servers whose links break. Not yet on a real bad connection. |
| «باز کردن پوشهٔ گزارش» in the settings | Built. Needs a real desktop. |

Every route D3 uses was asked once on production with a token that is not one: all
answered (401 or 422), none with 404.

Not in these steps: offline dictation (D2), signing, auto-update and the download page
(D4), start on login.

## Run it

Needs Rust (stable), [Bun](https://bun.sh), and on Linux the libraries listed in
`docker/linux-build.Dockerfile`.

```sh
bun install
bun tauri dev        # run from source
bun tauri build      # installers under target/release/bundle/
```

On a Linux machine without those libraries, build in Docker:

```sh
scripts/linux-build.sh           # tests, lints, release binary
scripts/linux-build.sh bundle    # the same, then deb, rpm and AppImage into dist-linux/
scripts/x11-check.sh             # start, shortcut and paste on a virtual X11 desktop
```

Every push to `main` and every pull request builds the installers for the three systems
in GitHub Actions (`.github/workflows/build.yml`); they are attached to the run as
artifacts.

### Use it

1. Open the app and choose «ورود با حساب میرزا». The browser opens the Mirza page.
2. Confirm the code shown in the app. The app signs in by itself.
3. Put the cursor in any text field, press `Ctrl+Alt+Space`, speak, press it again.

When the connection breaks while you speak, keep speaking: the app opens a new link,
and if none holds it sends the whole recording once you stop (a notice says so).

A dictation stops by itself after 10 minutes, so a forgotten microphone cannot run up
a bill. Running the app a second time with `--toggle` starts or stops a dictation in the
running app.

## Known limits

- **macOS: permissions.** The first dictation asks for the Microphone. Typing into
  other apps needs the Accessibility permission (System Settings › Privacy & Security ›
  Accessibility); until it is given, the text is only copied and a notice says so.
  The build has an ad-hoc signature, so macOS forgets the Accessibility permission with
  every new build, and a downloaded build must be opened with right-click › Open (or
  "Open Anyway" in Privacy & Security). Real signing and notarization are D4.
- **Windows: SmartScreen.** The installer is not signed, so Windows shows "Windows
  protected your PC"; choose More info › Run anyway. Pasting into a window that runs as
  administrator does not work unless the app does too.
- **Linux Wayland.** An app may not press keys in other apps, so the text is copied and
  a notice says "press Ctrl+V". The app also cannot own a global shortcut there: bind
  `mirza-desktop --toggle` to a key in the desktop's keyboard settings. X11 works fully.
- **Linux tray.** GNOME shows tray icons only with the AppIndicator extension. Without
  it, start the app again to bring the window back.
- **Clipboard.** Only text is put back after the paste. A copied image or file is lost.
- **Linux keychain.** Without a Secret Service (GNOME Keyring, KWallet) the sign-in lasts
  until the app closes; the app says so.
- **A recording is kept in memory only.** When the connection is gone and the one-file
  send fails too, the dictation is lost; the Android keyboard keeps such a recording on
  the phone and tries again later, this app does not.
- **Recent writings are plain text on the disk** (`recent.json` in the app's data folder,
  readable by the user only on Linux and macOS) until «پاک کردن» is pressed. The
  account's list on the server is not cleared by it.
- **The window was drawn in Chromium only** (the built files with made-up data). The
  real window uses the system's web view (WebKitGTK, WKWebView, WebView2).

## Logs

One JSON object per line in `events.jsonl` (rotated at 1 MB, one old file kept):

- Linux: `~/.local/share/app.getmirza.desktop/logs/`
- macOS: `~/Library/Logs/app.getmirza.desktop/`
- Windows: `%LOCALAPPDATA%\app.getmirza.desktop\logs\`

Every event of one dictation has the same `session_id`: `dictation_start`,
`dictation_socket_open`, `dictation_reconnect`, `dictation_without_link`,
`dictation_whole_audio`, `dictation_stop`, `dictation_cleanup` (mode, time, lengths),
`dictation_end` (how it ended, audio length, number of characters, new links, whether
the one-file send was used, failure name), `dictation_inserted`. The same id is sent to
the server as `attempt_id` on every link and on the one-file send, so one dictation is
charged once and can be followed on both sides. Outside a dictation:
`subscription_failed`, `history_failed`, `purchase_page`, `purchase_failed`,
`language_changed`, `cleanup_changed`, `recent_cleared`. The log holds sizes, names and
technical error details; there is no way to write dictated text, audio, a token or a
payment link into it. «باز کردن پوشهٔ گزارش» in the settings opens this folder.

## Code

- `crates/core`: everything that needs no screen, microphone or keychain: the socket
  protocol, the session, the recovery around it (`dictation.rs`), the other requests of
  the service (`api.rs`), the subscription's sentences, the recent writings, sign-in and
  token renewal, the insert steps, audio conversion, the Persian messages, the log. All
  tests are here; `tests/` has the local servers.
- `src-tauri`: the app: tray, shortcut, microphone (`cpal`), keychain (`keyring`), and
  `src/insert/` with one small file per system for the paste keys (`enigo`).
- `src`: the window (plain TypeScript, Persian, right to left). `cards.ts` draws the
  cards of D3 from the event `cards`; every sentence is made in Rust.

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
bun test
# Real TLS and the production server, no account needed:
cargo test -p mirza-desktop-core --test session -- --ignored
# The real clipboard and paste keys on this desktop (focus a text field within 3 s):
cargo run -p mirza-desktop --example paste_check -- "سلام دنیا"
```

## Test on a real machine

Do these on Linux X11, macOS and Windows. Each run leaves a `session_id` in the log.

1. Install the build and open it. Expected: the window shows «ورود با حساب میرزا» and a
   Mirza icon is in the tray.
2. Sign in. Expected: the browser opens, the code matches, the window shows the mic button.
3. Open a text editor, press `Ctrl+Alt+Space`, say one sentence, press it again.
   Expected: the tray icon gets a red dot while listening; the sentence appears in the
   editor; what was on the clipboard before is still there.
4. Repeat step 3 with the Persian keyboard layout active. Expected: the same.
5. Turn the network off, start a dictation, say one sentence and stop. Expected: a
   notice that the connection is gone and the recording is sent as one file, then
   «ارسال صدا نشد. اینترنت وصل نیست؛ …».
6. Close and reopen the app. Expected: still signed in.
7. Change the shortcut in the window and dictate with the new one.
8. Linux Wayland only: dictate. Expected: the notice «متن کپی شد؛ …» and Ctrl+V pastes it.
9. Look at «اشتراک دیکتهٔ آنلاین». Expected: the time left and the end date as the Android
   keyboard shows them for the same account, or «اشتراک فعالی ندارید. …».
10. First dictation after opening the app. Expected: one notice of where it is paid from
    («این دیکته از بستهٔ دیکتهٔ شما کم می‌شود؛ … مانده.» or «بستهٔ دیکتهٔ فعالی ندارید؛ …»),
    and none at the second dictation. With the window hidden it is a system notification.
11. Press a «خرید …» button. Expected: the payment page opens in the browser. After a
    payment, click the app's window. Expected: the time left grows.
12. Choose «فقط انگلیسی», dictate an English sentence; choose «فقط فارسی», dictate a
    Persian one. Expected: each is written in its language.
13. Dictate with «مرتب‌سازی متن» on «خاموش», then on «سریع». Expected: the second text has
    its punctuation and spelling put right. The log has `dictation_cleanup` with `ok`.
14. Look at «نوشته‌های اخیر». Expected: the dictations of this test under «روی این دستگاه»;
    «کپی» puts one on the clipboard; «پاک کردن» empties that list; dictations made on
    another device are under «در حساب میرزا».
15. Start a dictation, speak, turn the network off for five seconds and on again, speak
    on, stop. Expected: the whole text is inserted; the log has `dictation_reconnect`.
16. Start a dictation, turn the network off for 30 seconds while speaking, turn it on,
    stop. Expected: the notice «ارتباط قطع شد؛ ضبط ادامه دارد. …», then the whole text; the
    log has `dictation_whole_audio` and `whole_audio: succeeded`.
17. Press «باز کردن پوشهٔ گزارش». Expected: the file manager shows `events.jsonl`.

## Open issues

- **Sign-in client.** The app signs in as `mirza-meeting-extension`, the only Mirza
  client that may use the device-code grant today. Register a `mirza-desktop` client with
  that grant at the sign-in server and change `CLIENT_ID` in `crates/core/src/lib.rs`.
- **`subscription_exhausted`** is not on the production server yet (ai-toolkit PR #136).
  The app handles the message shape of that PR; its Persian sentence is new, because the
  Android keyboard has none yet.
- **A refused token** makes production answer the handshake with HTTP 403, which the app
  shows as "sign out and in again", not as "signed out".
- **Two cases of the Android keyboard's fallback are not here.** It also sends the
  recording as one file when the live link is more than a second behind at the moment
  the user stops, and when the link has not opened two seconds after the user stopped.
  This app waits for the link instead (15 s to open, then the wait for the last words).
- **After D2 (offline) is merged** two things need a decision: the window then has two
  language choices (this one for online, D2's for offline), and a text dictated offline
  by a signed-in user also goes through the cleanup.
