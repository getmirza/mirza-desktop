# Mirza desktop dictation

Press a shortcut in any program, speak, press it again: the text is typed where the
cursor is. One app for Windows, macOS and Linux, built with Tauri 2 (a Rust core and a
small web window). It uses the same live-dictation service and the same Mirza account
as the Android keyboard, and shares no code with it.

This is step D1 of the desktop plan (`docs/DESKTOP_IOS_DICTATION_PLAN_2026-11.md` in the
Mirza hub): the first version, online dictation only.

**Status: no dictation has been spoken into it yet.** It was built and tested on a
server with no screen and no microphone. Everything that needs neither is covered by
automated tests, and the Linux build was tried on a virtual X11 desktop. The rest is
the checklist in [Test on a real machine](#test-on-a-real-machine).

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

Not in this step: offline dictation (D2), hours left and buying (D3), signing,
auto-update and the download page (D4), cleanup, history, start on login.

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

## Logs

One JSON object per line in `events.jsonl` (rotated at 1 MB, one old file kept):

- Linux: `~/.local/share/app.getmirza.desktop/logs/`
- macOS: `~/Library/Logs/app.getmirza.desktop/`
- Windows: `%LOCALAPPDATA%\app.getmirza.desktop\logs\`

Every event of one dictation has the same `session_id`: `dictation_start`,
`dictation_socket_open`, `dictation_stop`, `dictation_end` (how it ended, audio length,
number of characters, failure name), `dictation_inserted`. The same id is sent to the
server as `attempt_id`, so one dictation can be followed on both sides. The log holds
sizes, names and technical error details; there is no way to write dictated text or
audio into it.

## Code

- `crates/core`: everything that needs no screen, microphone or keychain: the socket
  protocol, the session, sign-in and token renewal, the insert steps, audio conversion,
  the Persian messages, the log. All tests are here.
- `src-tauri`: the app: tray, shortcut, microphone (`cpal`), keychain (`keyring`), and
  `src/insert/` with one small file per system for the paste keys (`enigo`).
- `src`: the window (plain TypeScript, Persian, right to left).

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
5. Turn the network off and dictate. Expected: «دیکته انجام نشد. اینترنت وصل نیست؛ …».
6. Close and reopen the app. Expected: still signed in.
7. Change the shortcut in the window and dictate with the new one.
8. Linux Wayland only: dictate. Expected: the notice «متن کپی شد؛ …» and Ctrl+V pastes it.

## Open issues

- **Sign-in client.** The app signs in as `mirza-meeting-extension`, the only Mirza
  client that may use the device-code grant today. Register a `mirza-desktop` client with
  that grant at the sign-in server and change `CLIENT_ID` in `crates/core/src/lib.rs`.
- **`subscription_exhausted`** is not on the production server yet (ai-toolkit PR #136).
  The app handles the message shape of that PR; its Persian sentence is new, because the
  Android keyboard has none yet.
- **A refused token** makes production answer the handshake with HTTP 403, which the app
  shows as "sign out and in again", not as "signed out".
- No fallback that sends the whole recording as a file when the live link is too slow
  (the Android keyboard has one).
