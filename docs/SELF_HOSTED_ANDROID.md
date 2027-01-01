# Android preview and self-hosted JCode

Download `JcodeMobile-arm64-v8a.apk` and `SHA256SUMS` from the same [preview release](https://github.com/kareemlukitomo/jcode-mobile/releases). Verify both in one folder with `sha256sum -c SHA256SUMS`. Android 8 or newer and ARM64 are required. You can transfer the file privately and use the Android installer without USB debugging.

Each CI run generates a fresh development signing key. Android requires matching certificates for in-place updates. An uninstall clears local app state. Do not uninstall an existing app with data you need. The package name is `org.jcode.mobile`. These unofficial builds are for evaluation.

## Connect

1. On a compatible JCode server, check `/remote` in the TUI. Enable the gateway if needed with `/remote on` and follow the server's reload instructions. Use a dedicated test workspace. Access to the agent can allow tool execution.
2. Expose the gateway through a **private HTTPS ingress** reachable from the phone. Use a valid certificate for its hostname and a chain trusted by the client's bundled roots. Keep the underlying plaintext gateway inside your private network. Avoid logging request bodies or authorization headers.
3. Check `curl -fsS https://host.example.org/jcode/health` from an authorized network. Expect JSON with `status` equal to `ok` and `gateway` equal to `true`. Generate a short-lived pairing code with `jcode pair` on the intended server or `/remote pair` in the TUI.
4. From the signed-out screen, tap **Connect to self-hosted JCode**. If the keyboard covers the login choices, dismiss it. Enter the base URL (for example `https://host.example.org/jcode`), the pairing code and an absolute directory such as `/workspace/repo`. This path must exist in the server's execution environment.
5. Leave the session ID blank for a fresh session, or enter the exact ID of a known session. Tap **Pair and connect**. Verify the displayed host and ID before sending. The client refuses a different ID and never requests takeover of an active session.
6. Use **Send** to submit a text prompt. A dropped link can be reopened with **Reconnect** using the in-memory token. Check the returned history before resending. **Disconnect** forgets the token on this device. Server-side registration persists until revoked with `/remote revoke <device-id>` on the server.

This first version supports one direct session at a time, a bounded plain-text transcript, streamed text, and tool status. A process restart or leaving the panel requires pairing again. Cloud account login, the mobile sync relay, provider credentials, and Kubernetes credentials are not required for this gateway connection. The upstream Cloud interface is still available separately. Use the desktop to handle tool approvals or complex session controls.

## Kubernetes routing contract

| Request | Expected behavior |
| --- | --- |
| `GET <base>/health` | Return the JCode gateway status. No browser login redirect. |
| `POST <base>/pair` | Route the one-time code, device ID and name to the gateway that issued the code. Return its device token. |
| `WSS <base>/ws` | Preserve the WebSocket upgrade and bearer authorization header. Route to a backend recognizing that device. Answer ping/pong and allow long-lived connections. |

Strip the example `/jcode` prefix at the ingress before forwarding to the native gateway. Use a dedicated hostname or path per workspace, or provide a router that resolves the same authority and session state across requests. Random load balancing across isolated pods can break pairing, reconnect and history. An HTTP endpoint for the harness API or a raw `jcode api --stdio` process does not implement this protocol.

The client sends `subscribe` with the absolute `working_dir` and optional `target_session_id`, waits for acknowledgment, requests `get_history`, then accepts an explicit `message`. Pod creation, placement, isolation, persistent workspaces and session routing belong to the cluster's controller. The APK never calls the Kubernetes API.

## Build and verification

The [workflow](../.github/workflows/android-apk.yml) uses standard Ubuntu runners, a pinned sibling JCode checkout, stable Rust, Java 21, Android platform 36, build tools 35.0.0 and NDK r27d. It runs offline gateway tests, checks native entry points and alignment, signs with a temporary key, verifies the APK and publishes a prerelease for the current main commit. Run **Android APK** manually or push changes to the app or build inputs on main.

For local development, keep `jcode-mobile` and the pinned [jcode](https://github.com/1jehuang/jcode/tree/492e707e627cc83dde7ac4e52f6f53c6499b6e96) tree side by side. With the prerequisites installed, run from `jcode-mobile`:

```sh
rustup target add aarch64-linux-android
cargo test --locked -p jcode-mobile-core --lib direct_gateway::tests
ANDROID_RUST_BUILDER=cargo ANDROID_ABIS=arm64-v8a ANDROID_PROFILE=release \
  bash scripts/android-build.sh
```

The original JustRust local NDK path remains the default when `ANDROID_RUST_BUILDER` is unset. To use JustRust for the host-side tests, run `justrust test --remote --locked -p jcode-mobile-core --lib direct_gateway::tests` from a clean development tree with no private inputs.

The tests use local fixtures. A passing CI run does not verify your ingress, physical phone or Kubernetes scheduler.
