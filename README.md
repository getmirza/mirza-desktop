# Mirza desktop dictation

Press a shortcut in any program, speak, press it again: the text is typed where the
cursor is. One app for Windows, macOS and Linux, built with Tauri 2 (a Rust core and a
small web window). It uses the same live-dictation service and the same Mirza account
as the Android keyboard, and shares no code with it.

These are steps D1, D2 and D3 of the desktop plan
(`docs/DESKTOP_IOS_DICTATION_PLAN_2026-11.md` in the Mirza hub): online dictation with
what the Android keyboard has around it (the subscription, buying, the language and
cleanup settings, recent writings, recovery from a broken connection), and offline
dictation with a speech model that runs on the machine itself (the same models and
levels as the Android keyboard).

**Status: no dictation has been spoken into it yet, and no request of D3 has been made
with a real account.** It was built and tested on a server with no screen and no
microphone. Everything that needs neither is covered by automated tests against local
servers that speak the service's protocol, and the Linux build was tried on a virtual
X11 desktop. Offline dictation was run there from end to end with the real models: a
recording played into a virtual microphone was typed into a text field (see
[Offline dictation](#offline-dictation)). The rest is the checklist in
[Test on a real machine](#test-on-a-real-machine).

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
| Offline: «آنلاین / آفلاین», the spoken language, three levels per language with size and state | The card's states and sentences are tested. Seen and clicked on a virtual X11 desktop: download, turn on, delete, delete all. Stop and continue were not seen there (the download took under a second). |
| Offline: download in 4 MiB pieces, continue after a break or a stop, 5 retries, SHA-256 check | Tested against a local server. Three models were downloaded from getmirza.ir with the same code. |
| Offline: where a phrase ends, numbers as digits, live text, the choice between the two engines | Ports of the Android keyboard's code with its test cases. Tested. |
| Offline: the speech engine (sherpa-onnx 2.0.1) linked into the app on the three systems | CI downloads two real models on each system and decodes a synthetic recording with each. Recorded human speech was decoded on Linux only. |
| Offline dictation from start to end: shortcut, microphone, model, text at the cursor | Done on a virtual X11 desktop with a virtual microphone, without a sign-in (`scripts/x11-offline-check.sh`). Not yet with a real microphone, and not on macOS or Windows. |
| Offline and online together: the engine is picked for every link of a dictation; a dictation on this machine is not cleaned up, does not read the subscription again and sends nothing to the service; its text is kept in «نوشته‌های اخیر» like any other | Tested in `crates/core/tests/dictation.rs` with local servers that would answer and the real offline session with a made-up model. In the app only the offline side was run (`scripts/x11-offline-check.sh`); a broken link going on on this machine was never seen in the app. |

Every route D3 uses was asked once on production with a token that is not one: all
answered (401 or 422), none with 404.

Not in these steps: signing, auto-update and the download page (D4), start on login.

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
scripts/x11-offline-check.sh     # offline dictation from a virtual microphone into a text field
```

The Windows app is built on Linux too, in Docker (`docker/windows-build.Dockerfile`): the same
tests and the real-model test run as Windows programs under Wine, and the installer is the
NSIS setup `.exe` (the MSI needs WiX, which runs only on Windows). The first run downloads
the Microsoft SDK and C runtime with `cargo xwin`, accepting their licence.

```sh
scripts/windows-build.sh          # tests (under Wine), lints, release .exe
scripts/windows-build.sh bundle   # the same, then the setup .exe into dist-windows/
```

The macOS app needs a Mac (Apple's SDK may only be used on Apple hardware), so it is built only in
GitHub Actions.

Every push to `main` and every pull request builds the installers for the three systems
in GitHub Actions (`.github/workflows/build.yml`); they are attached to the run as
artifacts.

### Use it

1. Open the app and choose «ورود با حساب میرزا». The browser opens the Mirza page.
2. Confirm the code shown in the app. The app signs in by itself.
3. Put the cursor in any text field, press `Ctrl+Alt+Space`, speak, press it again.

When the connection breaks while you speak, keep speaking: the app opens a new link,
and if none holds it sends the whole recording once you stop (a notice says so).

To dictate without internet: in «حالت دیکته» choose «آفلاین», choose the language you
speak, and download one of the levels. From then on the shortcut dictates on the machine
itself, also without a sign-in.

A dictation stops by itself after 10 minutes, so a forgotten microphone cannot run up
a bill. Running the app a second time with `--toggle` starts or stops a dictation in the
running app.

## Offline dictation

The same contract as the Android keyboard (`mirza-flow`, `OfflineModel.kt` and the files
beside it): the same model files from `https://getmirza.ir/app/engine/models/`, checked
against the same SHA-256, the same levels, and the same rules.

| Language | سبک (default) | متعادل | دقیق |
|---|---|---|---|
| فارسی | 43 MB, live text | 132 MB | 175 MB |
| English | 46 MB | 68 MB | 132 MB |

- **Nothing downloads by itself.** The user asks for a level; one download runs at a
  time; the other levels stay usable meanwhile. A download that breaks or is stopped
  keeps what came and continues from there, also after the app was closed.
- **Which engine a dictation uses** (`choose_engine`): offline when «آفلاین» is chosen
  and the level in use is downloaded; else online when signed in and the server answers;
  else offline when a level is downloaded. So with «آنلاین» chosen and a level on the
  machine, a dictation without network runs on the machine instead of failing. "The
  server answers" is one connection attempt of at most 1.5 s, made only in that case.
  The choice is made at the start and again when a broken link is to be replaced
  (Android: `DictationEngines.open`), so a dictation that loses the network while you
  speak goes on on the machine, with the recording from its start.
- **Until a level is downloaded, dictation stays online**, and the card says so.
- **Memory rule.** A level is offered only when its measured peak memory, times five,
  fits in the machine's memory (the Android rule, unchanged): the accurate Persian
  level needs a machine with more than 3 GB. The peaks are the Android measurements.
  On Linux x64 the same engine stayed under them for a 37 s recording (122 MB against
  154 for the light Persian level, 284 against 460 for the balanced one, 135 against
  220 for the light English one), so the rule is on the safe side here.
- **Live text.** The light Persian level decodes while you speak. The other levels
  decode each phrase at its pause (700 ms) and show a preview about once a second.
- **Numbers** said as words are written as Persian digits («صد و بیست و سه» → «۱۲۳»),
  on every level and language, as on Android.
- **Files** are in the app's data folder under `models/` (Linux
  `~/.local/share/app.getmirza.desktop/models/`, macOS
  `~/Library/Application Support/app.getmirza.desktop/models/`, Windows
  `%APPDATA%\app.getmirza.desktop\models\`). The choices are in `offline.json` beside
  `settings.json`.

Not taken over from Android: the old model «rizeh-pizeh» (kept there only for people who
already had it), and choosing the language from the system's languages (the desktop app
is Persian, so it starts with فارسی).

### The engine

[sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) through its official Rust crate
`sherpa-onnx`, pinned to `=2.0.1`, the engine version of the Android keyboard's engine
pack. It is linked statically, so the installers carry no extra library files.

Why this one (looked at on 2026-11-20):

| Option | Finding |
|---|---|
| `sherpa-onnx` (official, k2-fsa) | Has both recognizers we need (streaming transducer and NeMo CTC). Its build downloads the project's own prebuilt static libraries for Linux x64, macOS x64 and arm64 and Windows x64. Released together with the engine. **Chosen.** |
| `sherpa-rs` (community) | Last release 2025-10, an older engine, and no streaming recognizer in its safe API. |
| The C API through bindgen | Would mean building sherpa-onnx and onnxruntime from source on three systems in CI, for the same result as the first option. |

What this choice costs:

- The build needs network once: `sherpa-onnx-sys` downloads about 20 MB (Linux, macOS)
  or 120 MB (Windows) from the sherpa-onnx GitHub release into `target/sherpa-onnx-prebuilt/`.
  The crate does not check a hash of that archive. Set `SHERPA_ONNX_ARCHIVE_DIR` to build
  from archives you checked yourself.
- Windows: the prebuilt libraries use the static C runtime, so the whole app does
  (`.cargo/config.toml`).
- The Linux binary is about 42 MB, most of it the engine (the `.deb` is 17 MB).
- **The engine ends the whole process when it is given a file that is not a model**
  (seen with a damaged `tokens.txt`). The app therefore checks every file against its
  SHA-256 before each load of a model, and removes a damaged file so it is downloaded again.

### Checked with real models

On Linux (the server `uln`), 2026-11-20.

**From a file.** `fetch_model` is the app's own downloader against getmirza.ir;
`decode_wav` feeds a WAV through the app's own session code in 100 ms blocks, as a
microphone would.

```sh
cargo run --release -p mirza-desktop-engine --example fetch_model -- shenava-stream-32m ~/models
cargo run --release -p mirza-desktop-engine --example decode_wav -- shenava-stream-32m ~/models speech.wav
```

| Level | Audio | Result |
|---|---|---|
| فارسی سبک (streaming) | 4.1 s, one sentence of a public Persian speech set | The sentence, word for word; 3 live updates; decoded in 0.14 s |
| فارسی سبک (streaming) | 36.6 s, nine sentences with pauses | Readable text, 33 live updates, decoded in 1.8 s. One word («پنج») is missing in the middle of the run; the same audio alone gives it. |
| فارسی متعادل (CTC) | the same 4.1 s and 36.6 s | The sentence word for word; the long one in 1.1 s with 11 updates |
| English سبک (CTC) | 6.6 s, a LibriSpeech sentence | Right except the last word ("brothelles" for "brothels") |

**The whole app.** `scripts/x11-offline-check.sh [level] [recording] [expected words]`
starts the built app on a virtual desktop without a sign-in, plays the recording into a
virtual microphone (44.1 kHz stereo, so the app's own conversion runs), presses the
shortcut before and after, and reads what the app typed into a text field. Done with the
light Persian level (the 4.1 s sentence: typed word for word), the balanced Persian level
(the 36.6 s recording: typed, 313 characters, with «ساعت پنج» in it) and the light English
level (the LibriSpeech sentence). In each run the log said `engine: offline`, the old
clipboard came back, and the log did not hold the text.

**In CI, on the three systems.** `crates/engine/tests/real_model.rs` downloads the light
Persian and the light English model with the app's downloader and decodes a synthetic
(eSpeak) recording with each. The models hear that robot voice badly, so the test only
asks for a word they do get; it shows that the engine loads the real models and decodes
on Linux, macOS and Windows, not how good the text is.

```sh
cargo test -p mirza-desktop-engine --test real_model -- --ignored --nocapture
```

Not checked: the two accurate levels and the balanced English one (same engine path as
the levels above, other files), human speech on macOS or Windows, and speech from a real
microphone.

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
- **Offline without a sign-in.** The shortcut and the tray menu dictate; the big button,
  «آخرین متن» and «نوشته‌های اخیر» are only shown after a sign-in (the texts are kept
  meanwhile).
- **Offline, first dictation after the app starts.** The model is checked and loaded
  first (about a second, more for the big levels). What you say meanwhile is not lost.
- **Offline: no cleanup, no account.** A dictation that ran on this machine is inserted
  as the model heard it («مرتب‌سازی متن» is a request to the service), is not in the
  account's list on the server, and costs nothing.
- **The engine is not changed after the user stopped.** A link that breaks while you
  speak is replaced by the model on this machine when the server cannot be reached and
  a level is downloaded. After you stop, or after three broken links, the recording
  goes to the service as one file, as on Android, also when a level is downloaded.

## Logs

One JSON object per line in `events.jsonl` (rotated at 1 MB, one old file kept):

- Linux: `~/.local/share/app.getmirza.desktop/logs/`
- macOS: `~/Library/Logs/app.getmirza.desktop/`
- Windows: `%LOCALAPPDATA%\app.getmirza.desktop\logs\`

Every event of one dictation has the same `session_id`: `dictation_start`,
`dictation_engine` (online or offline, and the facts behind the choice; once for every
link), `dictation_socket_open` or `dictation_engine_open`, `dictation_reconnect`,
`dictation_without_link`, `dictation_whole_audio`, `dictation_stop`, `dictation_cleanup`
(mode, time, lengths; never after an offline dictation), `dictation_end` (the engine the
text came from, how it ended, audio length, number of characters, new links, whether
the one-file send was used, failure name), `dictation_inserted`. The same id is sent to
the server as `attempt_id` on every link and on the one-file send, so one dictation is
charged once and can be followed on both sides. Outside a dictation:
`subscription_failed`, `history_failed`, `purchase_page`, `purchase_failed`,
`language_changed`, `cleanup_changed`, `recent_cleared`. The log holds sizes, names and
technical error details; there is no way to write dictated text, audio, a token or a
payment link into it. «باز کردن پوشهٔ گزارش» in the settings opens this folder.

Offline has its own events: `offline_state` at start, `processing_mode_changed`,
`offline_language_picked`, `offline_model_changed`, `offline_download_start`,
`offline_download_done`, `offline_download_stopped`, `offline_download_failed` (with the
failure name and the bytes kept), `offline_model_deleted`, `offline_files_deleted`,
`offline_engine_loaded` (load time), `offline_engine_load_failed`, `offline_model_damaged`.

## Code

- `crates/core`: everything that needs no screen, microphone or keychain: the socket
  protocol, the session, the dictation around it (`dictation.rs`: the engine of each
  link, the recovery of a broken one, what an offline dictation never does), the other
  requests of the service (`api.rs`), the subscription's sentences, the recent
  writings, sign-in and token renewal, the insert steps, audio conversion, the Persian
  messages, the log, and in `offline/` the model catalog, the downloads, where a phrase
  ends, numbers as digits, the two offline sessions and the choice of engine. Almost
  all tests are here; `tests/` has the local servers.
- `crates/engine`: the speech engine (sherpa-onnx) behind the small traits of
  `core::offline::session`, and two examples that work with the real models.
- `src-tauri`: the app: tray, shortcut, microphone (`cpal`), keychain (`keyring`),
  `src/insert/` with one small file per system for the paste keys (`enigo`), and
  `src/offline.rs` (the offline choices, the download, the loaded model).
- `src`: the window (plain TypeScript, Persian, right to left). `cards.ts` draws the
  cards of D3 from the event `cards`, `offline.ts` the «حالت دیکته» card from the event
  `offline`; every sentence is made in Rust.

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
bun test
# Offline with the real models (downloads about 90 MB once):
cargo test -p mirza-desktop-engine --test real_model -- --ignored --nocapture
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
5. With no offline level downloaded: turn the network off, start a dictation, say one
   sentence and stop. Expected: a notice that the connection is gone and the recording
   is sent as one file, then «ارسال صدا نشد. اینترنت وصل نیست؛ …».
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
15. Steps 15 and 16 with no offline level downloaded. Start a dictation, speak, turn the
    network off for five seconds and on again, speak on, stop. Expected: the whole text is inserted; the log has `dictation_reconnect`.
16. Start a dictation, turn the network off for 30 seconds while speaking, turn it on,
    stop. Expected: the notice «ارتباط قطع شد؛ ضبط ادامه دارد. …», then the whole text; the
    log has `dictation_whole_audio` and `whole_audio: succeeded`.
17. Press «باز کردن پوشهٔ گزارش». Expected: the file manager shows `events.jsonl`.

Offline (each step leaves events in the log, see [Logs](#logs)):

18. In «حالت دیکته» choose «آفلاین». Expected: «زبانی که صحبت می‌کنید», three levels with
   their sizes, and the yellow note that dictation stays online until a level is downloaded.
19. Choose «دانلود» on «سبک». Expected: a percent and a bar; then «فعال» and the notice
    «کیفیت «سبک» دانلود شد و فعال است.».
20. Turn the network off and dictate two sentences with a pause between them. Expected:
    the text appears in «آخرین متن» while you speak and is typed at the cursor when you stop.
    Say a number («صد و بیست و سه»). Expected: «۱۲۳».
21. Start the download of «متعادل», choose «توقف» midway, close the app, open it, choose
    «ادامهٔ دانلود». Expected: «نیمه‌کاره» with the megabytes kept, then it continues from there.
22. Click the downloaded «متعادل» row. Expected: it becomes «فعال»; the next dictation uses it.
23. Sign out, keep «آفلاین», press the shortcut and speak. Expected: the text is typed.
24. Choose «آنلاین», sign in, turn the network off, dictate. Expected: it still works (on
    the machine); the log's `dictation_engine` says `offline` with `online:false`.
25. Choose «حذف همهٔ فایل‌های آفلاین». Expected: the mode is «آنلاین» again and the
    `models` folder holds no model.
26. With «آنلاین» chosen, a level downloaded, signed in and «مرتب‌سازی متن» on «سریع»:
    start a dictation, speak, turn the network off, speak on for ten seconds, stop.
    Expected: the whole text is typed, as the model heard it; the log has
    `dictation_reconnect`, a second `dictation_engine` with `offline`, no
    `dictation_cleanup`, and `dictation_end` with `engine: offline`.
27. Look at «نوشته‌های اخیر» after an offline dictation. Expected: its text is the first
    row under «روی این دستگاه».

## Open issues

- **`subscription_exhausted`** is not on the production server yet (ai-toolkit PR #136).
  The app handles the message shape of that PR; its Persian sentence is new, because the
  Android keyboard has none yet.
- **A refused token** makes production answer the handshake with HTTP 403, which the app
  shows as "sign out and in again", not as "signed out".
- **Two cases of the Android keyboard's fallback are not here.** It also sends the
  recording as one file when the live link is more than a second behind at the moment
  the user stops, and when the link has not opened two seconds after the user stopped.
  This app waits for the link instead (15 s to open, then the wait for the last words).
- **Two language choices in the window.** «زبان گفتار» in the settings is for online
  dictation (Persian and English together, or one of them); «زبانی که صحبت می‌کنید» in
  «حالت دیکته» picks the offline model. They are not tied to each other. Whether they
  become one choice is a product decision.
- **An offline engine that fails is not replaced.** The dictation ends with «دیکتهٔ
  آفلاین روی این دستگاه کار نکرد؛ …» and nothing is sent. The Android keyboard opens the
  engine again up to three times and then sends the recording to the service; that is
  not taken over, because an offline dictation must not reach the service.
- **"The server cannot be reached"** is one connection attempt of at most 1.5 s to the
  service; the Android keyboard asks the phone whether it has a working network. A
  server that is down therefore also moves a dictation to this machine.
- **Offline was never run from a real microphone**, and on macOS and Windows only as the
  engine test in CI, never as the app. Steps 18 to 27 above are the check.
- **The light Persian level dropped a word once** in a 36 s test (see "Checked with real
  models"). The engine's own live text already lacks the word, before the app touches
  it; whether the Android keyboard shows the same on that audio was not checked.
- **The download of the engine libraries at build time is not hash-checked** (see "The
  engine").
