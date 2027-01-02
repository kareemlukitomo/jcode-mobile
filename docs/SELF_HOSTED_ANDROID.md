# Android preview and self-hosted JCode

Download `JcodeMobile-arm64-v8a.apk` and `SHA256SUMS` from the same [preview release](https://github.com/kareemlukitomo/jcode-mobile/releases). Verify both in one folder with `sha256sum -c SHA256SUMS`. Android 8 or newer and ARM64 are required. You can transfer the file privately and use the Android installer without USB debugging.

Every CI build is signed with the same release key, so a new preview installs over the previous one and keeps local data. Earlier previews used a throwaway key, so the first stable build needs one uninstall. The package name is `org.jcode.mobile`. These unofficial builds are for evaluation.

## Pair a self-hosted server

1. Run a JCode server that serves the gateway: `GET /health`, `POST /pair` and `WSS /api`. The gateway is the same harness API as `jcode api --stdio`.
2. Check `curl -fsS https://host.example.org/health` from an authorized network. Expect JSON with `status` equal to `ok` and a `working_dir` that is an absolute folder on the server.
3. Generate a short-lived pairing code on the server, with `jcode pair` or `/remote pair` in the TUI.
4. Optionally print the pairing QR code in the pod with `jcode-pair`, or save it as a picture with `jcode-pair --png FILE`. The code holds the link `jcode://pair?host=<host>&port=<port>&code=<code>`.
5. On the signed-out screen tap **Connect to self-hosted JCode**. Enter the HTTPS server address (for example `https://host.example.org`) and the pairing code. Tap **Pair and connect**. The card accepts a trailing path prefix, so `https://host.example.org/jcode` uses `/jcode/health`, `/jcode/pair` and `wss://host.example.org/jcode/api`.
6. Or tap **Load QR image** to choose a screenshot of the QR code from the gallery, or **Scan QR code** to take a photo of it with the camera app. The phone decodes the QR code itself, with no network request and no Google Play services. The app fills the address and the code fields, shows the server host and waits. Check the host, then tap **Pair and connect** to send the pairing request.
7. A `jcode://pair` link from another app opens the same screen with the same fields and the same confirmation. Nothing is sent until **Pair and connect** is tapped.
8. The pairing code works once and lasts five minutes. When the server refuses the code, the banner reads "The pairing code is wrong, used or expired. Run jcode-pair on the server for a new code." A picture without a QR code, or a QR code for something else, is reported in the banner and no request is sent.
9. The app stores the device token encrypted with an Android Keystore key and opens the normal chat screen. The server default `working_dir` becomes the folder of a new session. Choose another absolute folder with the composer location label.

The token is never logged and never placed in a URL. It travels only in the `Authorization: Bearer` header of the WebSocket upgrade. Certificate validation uses only bundled roots. Access to the agent can allow tool execution; use a dedicated workspace.

## Server contract

| Request | Expected behavior |
| --- | --- |
| `GET /health` | Report JCode gateway status as JSON, with `status: ok` and `working_dir`. |
| `POST /pair` | Accept `{device_id, device_name, code}` and return JSON with `token` and `working_dir`. Refuse a wrong or used code with a JSON `error` or `message`. |
| `GET /dirs?path=<absolute>` | Optional folder check with the same bearer token. Return `path`, `exists`, `is_dir`, `parent`, `entries` (subfolder names) and `truncated`. A missing or non-folder path is 200 with `exists` or `is_dir` false. 400 for a relative path, 401 for a revoked token, 404 when the gateway has no such check. |
| `WSS /api` | Require `Authorization: Bearer <token>`. Answer 401 for an unknown or revoked token before the upgrade, and 404 when the server has no `/api`. Carry one harness API JSON frame per WebSocket text message in both directions, without a newline. The first client frame is `hello`. Send pings every 20 seconds. Disconnect a revoked device. |

The client sends `hello`, then the standard harness requests: session list, create or attach, history, message, cancel, model and effort, todos, attachments. The composer folder picker asks `/dirs` first and rejects a missing, non-folder or unreadable path with the server's own text. The sheet also browses the server: it shows the folder in view, its parent from `parent` and the subfolders from `entries`, and each tap asks `/dirs` again. When `/dirs` answers 404 the app skips the check and the folder is validated by the session create reply, whose error text appears in the banner.

## What self-hosted mode hides

These features need Jcode servers and are hidden in self-hosted mode. The app sends no request for them:

- account, billing and account deletion, provider logins, GitHub settings
- cloud machines and cloud workspaces
- the mobile sync relay, session transfer and session map history
- push notifications and Live Activities
- voice transcription, which streams through a Jcode Cloud relay

Local features remain: the session drawer, tabs, transcript, tool cards, todos, model and effort pickers, slash commands, stop, queued messages, photo and video attachments, the folder picker and the gesture guide.

## Build and verification

The [workflow](../.github/workflows/android-apk.yml) uses standard Ubuntu runners, a pinned sibling JCode checkout, stable Rust, Java 21, Android platform 36, build tools 35.0.0 and NDK r27d. It runs the self-hosted transport and mode tests without a cluster, checks native entry points and alignment, signs with the release key from repository secrets, verifies the certificate and the rising `versionCode`, and publishes a prerelease for the current main commit.

The release key is stored in `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_PASSWORD` and `ANDROID_KEY_ALIAS` secrets. `ANDROID_CERT_SHA256` is a repository variable that the build checks against the signed APK.

For local development, keep `jcode-mobile` and the pinned [jcode](https://github.com/1jehuang/jcode/tree/492e707e627cc83dde7ac4e52f6f53c6499b6e96) tree side by side. With the prerequisites installed, run from `jcode-mobile`:

```sh
rustup target add aarch64-linux-android
cargo test --locked -p jcode-mobile-core --lib self_hosted::tests
ANDROID_RUST_BUILDER=cargo ANDROID_ABIS=arm64-v8a ANDROID_PROFILE=release \
  bash scripts/android-build.sh
```

The tests use local fixtures, including QR codes that `qrencode` printed. The QR decoder in `crates/jcode-mobile-core/src/qr_decode.rs` runs on the phone: the local threshold, the finder and alignment patterns, the perspective sampling, the format and version information, the Reed-Solomon correction and the data segments. A passing CI run does not verify your ingress, physical phone or server.

## When the link dies

The app keeps its own heartbeat on the `/api` socket. It sends a ping every 20 seconds and expects a frame within 10 seconds of that ping. If the last received frame is older than 10 seconds, the app pings before it writes the next request. The app also pings when it returns to the foreground. A ping without an answer ends the socket, and the SDK opens a new one.

A sheet drag starts only on the sheet handle and title. The model chips below them are tap targets.

The Android back key closes the most local surface first: the keyboard and command list, the sheet, a menu, the folder sheet, the Git changes sheet, the session map, the drawer, the pairing form, then the settings screen. A back press closes the settings screen at once and does not wait on a slide. A focused field without a keyboard does not swallow the press. Android 13 and later send back through an OnBackInvokedCallback, so the app receives the gesture before the system closes it.

A self-hosted link retries without a limit while the app is in the foreground. The waits are 1, 2, 4 and 8 seconds, then 10 seconds for every later attempt. A lost node can stay down for minutes, so the link waits for it. A foreground wake, a returning network path or a tap on the banner starts the next attempt at once. Only a rejected pairing stops the link. The banner stays one line and shows no error box while the link retries.

A prompt stays visible until the server shows it. The pending row has three states:

1. `Sending` from the tap until the server accepts the prompt. An acceptance reply (`message_accepted`), a text delta or a reasoning delta counts as acceptance.
2. `Not sent` with a `Retry` control when the link died and the server did not accept the prompt. The text stays in the tab for a later retry.
3. `Delivery unconfirmed` when the socket closed after the server may have taken the prompt. The next history reply replaces the row with the server copy.

When the server reloads the session during a turn, it sends `session_recovery`. The app shows the reconnect notice and sends the `continuation_message` as a hidden system reminder after the tab connects. The agent continues the interrupted turn without a new user row.

## Slash commands

Type `/` in the composer to see the command list. A tap runs the command and clears the composer.

1. `compact`, `clear` and `usage` run on the server for the current session. The `usage` reply opens in the transcript with one line per account in used shares, such as `5h 13% used`, already expanded.
2. `model` and `effort` open the model sheet. `model <text>` fills its filter, and `effort <value>` sets the effort at once.
3. `context`, `skills` and `memory` ask the server. `context` answers at once with the used share this device measured, such as `Context 42k of 1M used (4%)`, and adds the server counts, such as `25 tools · 5 messages`, when they arrive. The others show the server answer as a notice in the transcript.
4. `help` leaves `/` in the composer so the list stays open.

Any other text that starts with a slash is sent to the agent as a normal prompt.

## Model sheet

The sheet lists the current route first, then up to four recently used routes from this device, then one section per provider. Each row shows the model name, with the login type under it. When one model has several routes, the session login type and a usable route decide which row counts as current. Recent routes the server cannot serve stay out. Sections read Claude, OpenCode Go, DeepSeek, then the rest, and each section lists the newest model first. A section with no usable route stays hidden. The filter field narrows the list by model, provider or method. Routes the server cannot serve wait behind a "Show N unavailable" row. The effort chips sit under the title, and Claude has no Minimal chip because the server rejects that value. Only the handle and the title drag the sheet.

## Bottom bar

A self-hosted chat shows two compact rows under the composer, above the keyboard. They replace the old usage line, and the composer drops the pills the bar already names.

Row 1 reads the server version, the model, the effort and the account limits as used shares, such as `5h 13%`. Row 2 reads the session title, the folder, the Git state and the context use, such as `Ctx 4%`. A value the server does not supply stays out. An empty new tab shows the bar too, as soon as the server answers.

The version comes from `GET /health` and the app reads it on each connect and on each return to the foreground. The same reply carries the `git` flag, and the app shows the Git cell only when that flag is true. An older gateway reports no flag, so the cell stays out. A 404 answer to `GET /git` names a missing folder, not an old gateway. The Git cell comes from `GET /git` in the terminal footer form, such as `master +1 ~1 ?1 ↑2 ↓1`. A zero count stays out. The app reads Git on attach, when a turn ends, on return to the foreground and when the sheet opens. No timer polls it.

The bar sits inside the composer insets, so its rows line up with the editor and never run past the right margin. Each row is one text line in a 22 point band. Both rows together take 44 points, and the cells reach 6 points beyond their band as a touch area with no layout height: row 1 up toward the composer edge and row 2 down toward the screen edge.

A tap on the model or the effort opens the model sheet, a tap on a limit sends `/usage`, a tap on the folder opens the folder sheet, a tap on the session copies the full session name and a tap on the Git state opens the changes sheet.

A limit reads in the plain text colour under 75% used, in amber from 75% and in red from 90%. The context cell follows the same thresholds. The model keeps the pink of the old composer line. On a light theme the amber and the red are the darker shades, because the theme warning colour reads grey on paper. The app also tells Android to draw dark status bar icons on a light theme.

A tap on the context asks `Compact this session?` with **Compact** and **Cancel**. The question covers the two bar rows instead of pushing the chat up. Nothing compacts before **Compact** is tapped. During a turn the question reads `A turn is running. Compact when it ends?` and **Compact** stays disabled. A back press closes the question first.

Row 1 keeps the limits whole and drops the shortest cell first: the version, then the model, then the effort. Row 2 keeps the Git state and the context whole, then the folder, and the session title takes what is left with an ellipsis. A title under six characters hides instead.

The context use comes from the history reply. The last assistant row with `response_stats.prompt_tokens` names the prompt tokens of the last measured turn. The budget is not in that reply, so the app keeps the last effective budget per model on the phone, such as 1M for Opus 5.6, and shows a share only for a known budget. With no budget it shows `ctx 13k`. A compaction marker after the last measurement hides the value until the next turn measures again. An older server that sends no statistics falls back to the value this device measured last, matched by the newest prompt.

Git is read on attach, when a turn ends, on return to the foreground, when the sheet opens and whenever the shown session changes. The last answer stays per session, so a switch shows it at once and the fresh read replaces it. No timer polls it.

A route that needs a browser, such as a `chatgpt-web` route, cannot serve a session. The model sheet never offers it and never lists it under Recent. It reads only behind the "Show N unavailable" row and cannot be picked there.

## Emoji

The text font carries no emoji glyphs. The app bundles Noto Emoji (SIL Open Font License, same as the text font) and names it as the fallback family of the root style, so an emoji such as ⏳ or 😀 draws as a glyph instead of an empty box. The fallback is monochrome, so it takes the text color. GPUI drops every font without the letter `m`, so the bundled copy maps `m` to its blank glyph. Add the same entry when you update the font.

## Known reporting

The app's own log is not readable on the test phone. `scripts/check_log_secrets.py` fails the build when any log call in `src/`, `crates/` or `android/` formats a URL, token, code or another secret. A link it rejects is logged as its scheme and host only.

## Checks on the phone

Run these checks on the signed preview build with a live gateway. Report the build tag with the result.

1. Run `jcode-pair --png /tmp/pair.png` in the pod and copy the picture to the phone. On the signed-out screen tap **Connect to self-hosted JCode**, then **Load QR image** and choose the picture. Make sure that the address and the code fields fill in, that the banner shows the server host and asks for confirmation, and that no chat opens before **Pair and connect** is tapped.
2. Tap **Scan QR code** and photograph the QR code from `jcode-pair`. Make sure that the camera opens only after this tap and that the fields fill in from the photo.
3. Load a picture without a QR code, and a QR code for a web address. Make sure that each shows its own message and that no pairing request is sent.
4. Use the same QR code twice. Make sure that the second try shows "The pairing code is wrong, used or expired. Run jcode-pair on the server for a new code."
5. Open a `jcode://pair` link with the fields already filled in. Make sure that nothing is sent until **Pair and connect** is tapped.
6. Enter the address and code by hand and tap **Pair and connect**. Make sure that manual pairing still works.
7. Open a new empty tab and tap the folder label in the composer. Make sure that the sheet shows the server folder, its parent and its subfolders.
8. Tap a subfolder and then Use this folder. Make sure that the tab starts there and that the composer label changes.
9. Type a missing path and tap Go. Make sure that the banner and the toast show "The server has no folder <path>." and that no session starts.
10. Revoke the device on the server during a chat. Make sure that the banner shows "Server disconnected" and that the pairing text names the host and asks for a new one-time code.
11. Turn airplane mode on and then off. Make sure that the banner shows "Reconnecting to server" and that the chat resumes with the draft intact.
12. Stop the gateway during a reconnect. Make sure that the banner names the unreachable host and does not mention Cloud.
13. Send a prompt to a working gateway. Make sure that the pending row reads "Sending" and then shows the answer.
14. Turn airplane mode on, send a prompt, and turn airplane mode off. Make sure that the row reads "Not sent" and that Retry sends it.
15. Restart the gateway during a turn. Make sure that the notice appears and that the turn continues without a new user row.
16. Leave a chat quiet for 30 seconds, then send a prompt. Make sure that the prompt arrives on the first try.
17. Restart the gateway and wait until it answers again. Make sure that the banner reads "Reconnecting to server" the whole time, that no error box appears and that the chat returns by itself.
18. Tap the "Reconnecting to server" banner while the server is down. Make sure that the banner shows a new attempt at once.
19. Open Settings and press back once. Make sure that Settings closes and that the app does not leave. Do the same from the pairing form, the folder sheet, the Git changes sheet and the session map.
20. Open the model sheet on a model that has two routes for one provider. Make sure that the marked row is the usable route with the session login type and that no recent row names a route the server cannot serve.
21. Restart the app on a session with one more prompt than the last measurement. Make sure that no context share shows until the next turn measures again.
22. Run `/context` and `/usage`. Make sure that both state used shares, that the context answer appears at once and gains the tool and message counts, and that the numbers match the bottom bar.
23. Open a chat on the self-hosted server. Make sure that the composer shows no old usage line, that the model pill and the folder chip are gone, and that the bar names the version the server reports.
24. Tap a limit in row 1. Make sure that the usage report appears in the transcript with one line per account.
25. Tap the model and then the effort. Make sure that the model sheet opens from both taps.
26. Tap the folder in row 2. Make sure that the folder sheet opens for the same session.
27. Tap the session name in row 2. Make sure that the toast reads "Full session name copied" and that the pasted text is the full session name, such as `session_owl_1798877996916_75f573cb3dc76dda`, while the bar keeps the short label.
28. Change one file, add one staged file and add one untracked file, then end a turn. Make sure that the Git cell reads branch, `+1`, `~1` and `?1` and that it stays until the next answer without a timer.
29. Tap the Git cell. Make sure that the changes sheet opens for the same session.
30. Make sure that a limit below 75% is plain, a limit from 75% is amber and a limit from 90% is red. Do the same for the context cell.
31. Tap the context cell. Make sure that the question asks before any compaction, that **Cancel** closes it and that a back press closes it too.
32. Tap the context cell during a turn. Make sure that the question names the running turn and that **Compact** does not act.
33. Open a new empty tab. Make sure that the bar shows the version and the model.
34. Send enough prompts to fill the context. Make sure that the context share stays after a reattach and that a compaction drops it.
35. Open the model sheet. Make sure that no Recent row and no section lists a model that needs a browser.
36. Turn the text size up to the largest value. Make sure that the two bar rows fit, that 5h, 7d and the context stay whole, and that each tap still works.
37. Measure the two bar rows. Make sure that they take about 44 points in total, that the top row sits next to the composer and that a tap just above the top row and just below the bottom row still acts on the bar.
38. Open a chat with a long title and one changed file. Make sure that the Git state and the context stay whole and that the title ends in an ellipsis while 6 characters still show.
39. End a turn in that chat. Make sure that the title is still there with a shorter ellipsis and that no cell drops.
40. Switch between two tabs and open a chat from the drawer. Make sure that the Git cell shows the last value of that session at once and then the fresh value, with no need to leave the app.
41. Close the app and open the same chat again. Make sure that the context cell shows a share or a count from the history reply.
42. Compact the chat. Make sure that the context cell hides until the next turn measures again.
43. Switch to the light theme. Make sure that the amber and the red read clearly on the light background and that the status bar icons are dark.
44. Tap a subfolder in the folder sheet and then Use this folder. Make sure that the chat uses that folder and that the sheet closes.
45. Send a message with ⏳ and 😀 in it. Make sure that both draw as glyphs and not as empty boxes, in the transcript, in the composer and in the drawer title.
46. Look at the right edge of row 2 with a long title. Make sure that the context cell sits inside the composer margin and that the title ends in an ellipsis.
