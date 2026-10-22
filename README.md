# Wake PC and launch apps (Rust)

Both service components are compiled Rust. The existing wake URL and iPad Shortcut stay the same. The website is now an installable iPhone/iPad Home Screen app.

## iPhone and iPad app

Open `https://wake.ppapxd784.xyz` in Safari. Enter the existing wake-page password once to connect this device, then use Share → Add to Home Screen and keep Open as Web App enabled. The Home Screen app may require its own first-time pairing because Safari and installed apps can have separate storage.

The app shows request sent → a new Windows boot online → Mihomo starting → proxy ready → Codex connecting → remote host ready. Status refreshes every three seconds while the app is visible. An expired request or an unavailable phone is displayed explicitly. A heartbeat older than twelve seconds is not treated as a live PC. “Ready” requires a working Mihomo proxy, a connected Codex relay, and verification that the host has an existing paired client. It does not prove that the iPad has completed a remote task.

The iPad interface keeps the original dark green and lime design, putting power controls and live connection status side by side and stacking them below 750px for Split View and phones. Touch targets are at least 44px, with safe-area spacing and reduced-motion support. HTML, CSS, JavaScript, icons and the web-app manifest are embedded in the Rust phone binary. No frontend framework or native iOS build tools are needed. A service worker caches only public app files, never API responses, credentials or wake requests. It cannot wake the PC without a network connection. The device stores its wake-page authorization locally for one-tap access; Disconnect device removes it from that browser/app.

The agent keeps reporting progress while apps start and uses a short reporting timeout so a status update does not stall app startup. The standalone MihomoChatGPT service starts at every Windows boot. The wake agent starts Codex only for an authorized request, or restores it on the same previously enabled boot. An online PC offers Start remote access without rebooting. An offline PC receives a wake packet and retains the new-boot gate.

Rust unit tests and the opt-in Rust live test cover the backend. `node rust/tests/web.cjs` checks frontend state changes without a browser; Node is only a development test tool, not a service requirement. Safari appearance and Home Screen installation still need verification on a real iPhone/iPad.

This private repository is a source and deployment-template backup. Credentials, live settings, logs and compiled binaries are deliberately excluded. Paths and application IDs match the original ppap Windows PC and Termux phone; review them before deploying to another machine.

## Build and restore

On Windows, from the repository root:

```powershell
cargo test --manifest-path rust/Cargo.toml
cargo build --release --locked --bin pc-agent --manifest-path rust/Cargo.toml
Copy-Item rust/target/release/pc-agent.exe .
Copy-Item agent.example.json agent.json
```

Set `agent.json`'s key to the phone's separate agent key. Protect this file so only your Windows account and SYSTEM can read it. Install the automatic `MihomoChatGPT` Windows service and official standalone Codex CLI first. Run `install.ps1` elevated as ppap to register and start the limited-user startup task. No Windows password or automatic-login changes are required.

On the Termux phone, install Rust and Clang, clone this repository, and run:

```sh
cargo test --locked --manifest-path rust/Cargo.toml --lib
cargo build --release --locked --bin wake-server --manifest-path rust/Cargo.toml
mkdir -p ~/wakebot
cp rust/target/release/wake-server ~/wakebot/wake-server
cp phone/.env.example ~/wakebot/.env
```

Set `.env`'s `PC_MAC` to your PC's network adapter and confirm its broadcast address. The phone server expects these private files in `~/wakebot`: `.web-password`, `.api-key`, and `.agent-key`. Keep an existing installation's keys if preserving its Shortcut and PC configuration. Use a random website password of at least 20 characters; the server refuses weaker passwords. The Shortcut and agent keys must be distinct. For a new installation, generate unique random keys, for example with `umask 077; openssl rand -hex 32 > ~/wakebot/.agent-key`, and similarly create the other two files. The `.api-key` is for the Shortcut; the different `.agent-key` must match `agent.json` on the PC. Keep all credential files mode `600`.

For supervision, create `$PREFIX/var/service/wake-apps/log`; install `phone/run` as the service's `run` and `phone/log-run` as `log/run`, both executable. Create `~/wakebot/service-logs` and copy `phone/log-config` there as `config`. Termux's service supervisor must be running. The local address `192.168.1.18:8080` is currently fixed in the server source.

Restore or recreate a named Cloudflare tunnel on the phone, using `phone/tunnel.example.yml` as the configuration template. Obtain tunnel credentials through your own Cloudflare login; they are not in this repository. Point `wake.ppapxd784.xyz` to that tunnel and keep the connector running on the phone, not the PC being woken.

The Shortcut sends `POST https://wake.ppapxd784.xyz/api/wake` with `Authorization: Bearer <your .api-key>` and `User-Agent: Mozilla/5.0`. It needs no interactive login prompt.

## What happens

1. The phone records a one-time request, the last reported PC boot ID, and a ten-minute expiry. It sends a wake packet immediately and retries every five seconds until a qualifying new boot checks in or the request expires. Retries run on the phone even with the iPad page closed, and resume after a phone-service restart.
2. Windows starts `pc-agent.exe` through the **Wake PC - launch apps** scheduled task at Windows startup as ppap using S4U, without an interactive sign-in or a stored Windows password.
3. The agent connects directly over HTTPS to the phone, bypassing the Windows proxy. It never listens on a network port.
4. The phone releases the request only for a different boot whose startup time follows the request (with five seconds of clock tolerance).
5. The agent waits for the automatic standalone MihomoChatGPT service on port 7897 and checks an HTTPS request to ChatGPT through it. It never launches Verge or its core. It starts the official Codex remote host using `remote-control --no-daemon --json` as a hidden supervised child, waits for the connected status, then records completion before confirming. This avoids Windows scheduled-task daemon-detachment restrictions.

Normal boots always start the independent Mihomo service. Without a pending request this helper does not start Codex. A helper restart on the same previously enabled boot restores the host; a new boot still requires a qualifying pending request. No arbitrary command or executable path is accepted from the server. The helper credential is separate from the Shortcut's wake key.

## Installed components

- Phone executable: `~/wakebot/wake-server`
- Phone supervised service: `$PREFIX/var/service/wake-apps`
- Phone state: `~/wakebot/launch-state.json`
- Phone rotating logs: `~/wakebot/service-logs/`
- PC executable, configuration and logs: this folder (`pc-agent.exe`, `agent.json`, `agent.log`)
- Rust source: `rust/`
- Windows installer: `install.ps1` (run elevated as ppap; installs an AtStartup/S4U limited-user task)

The phone service restarts an exited server while Termux's service supervisor is running. It cannot restart Android's Termux app after Android force-stops it. The Cloudflare connector remains the existing connector on the phone.

## Timing settings

In the protected `agent.json`, `poll_seconds` is 3 and `proxy_wait_seconds` is 180. Lower the poll interval to 1 for faster pickup, or raise the proxy wait if this PC needs longer to start Clash. The helper checks proxy readiness every 250 milliseconds, so it does not wait the full timeout when Clash is already ready.

The headless CLI host runs before login. No ChatGPT desktop startup task is installed. Automatic login and Windows passwords are unchanged. Mihomo uses `C:\ProgramData\MihomoChatGPT\config.yaml`; its executable and WinSW service wrapper are in `C:\Program Files\MihomoChatGPT`. Codex receives an explicit local HTTP proxy and uses the existing protected `C:\Users\ppap\.codex` profile, preserving the device pairing. The abandoned `.wake-codex` profile had no paired clients and is no longer used. No authentication files are copied and no local TCP control port is exposed.

The automatic foreground host is the single owner of remote access for this profile. The normal CLI daemon has `remoteControlEnabled: false` in its settings; normal terminal CLI sessions remain available. Enabling remote control on that daemon at the same time causes an HTTP 409 host conflict.

## Limits and verification

- A manual boot during the ten-minute request window can also qualify; the system cannot prove the wake packet physically caused startup.
- A sleep resume without a new Windows startup event does not qualify as a new boot.
- Windows' Kernel-Boot event is used instead of the uptime counter, to account for Fast Startup. Clearing the System event log or a badly incorrect clock makes the helper fail closed or requires re-establishing the baseline.
- Keep the phone and PC clocks correct.
- Rust unit tests cover normal/same boot, stale boot, expiry, missing baseline, repeated requests, persistence and completion.
- `cargo test` runs the Rust unit checks. The opt-in Rust integration check is `cargo test --test live -- --ignored --nocapture`. Supply `WAKE_TEST_BASIC_AUTH` in the local environment. It checks the deployed public API without sending a wake or shutdown request. Run `python tests/security.py` on the phone build directory for isolated HTTP tests with fake credentials and state.
- Backend/frontend checks pass. The elevated installer must complete its noninteractive S4U test before the startup change is considered installed; inspect `headless-install.log` for the result. The next real shutdown-to-wake cycle and iPad connection must still be verified separately; do not infer either from a running daemon.

No unrelated bot, DDNS, firewall or automatic-login settings were changed.

## Headless Codex setup

Install the official standalone Windows Codex CLI first (the desktop-bundled executable lacks daemon package metadata):

```powershell
irm https://chatgpt.com/codex/install.ps1 | iex
```

Run `install.ps1` in an elevated PowerShell as ppap after building/copying `pc-agent.exe` and restoring the protected `agent.json`. It requires an authenticated normal `.codex` profile and registers the limited-user startup task. The installer needs administrator rights to register S4U; the running agent does not. Keep the standalone MihomoChatGPT service installed and its ProgramData configuration available.

To run a normal terminal CLI session alongside the automatic host:

```powershell
$env:CODEX_HOME = "$env:USERPROFILE\.codex"
$env:HTTPS_PROXY = 'http://127.0.0.1:7897'
$env:HTTP_PROXY = $env:HTTPS_PROXY
$env:NO_PROXY = 'localhost,127.0.0.1,192.168.1.18'
& "$env:LOCALAPPDATA\Programs\OpenAI\Codex\bin\codex.exe"
```

The iPad should use its existing paired PC connection. The foreground host does not expose the managed daemon's pairing control socket, so `remote-control pair` cannot manage this host directly. A new pairing requires a separate setup step while the automatic host is stopped; do not start a second remote host on the same identity. Never commit `.codex`, `.wake-codex`, `codex-home`, login credentials, or daemon logs.

## Power controls and security

The iPad page shows PC uptime only while the Windows heartbeat is fresh. Last successful wake is recorded when a queued wake reaches a qualifying new Windows boot; an ordinary online start does not change it. The server persists the latest 20 wake, shutdown and Codex events and displays the newest five. This history begins with the feature's installation; older events cannot be reliably reconstructed.

**Reconnect Codex** restarts only the foreground CLI child owned by the Windows helper. The request requires browser authentication and the private action token, expires after 60 seconds, and belongs to one boot. Repeated requests reuse the active command. The helper records its command ID before restarting and acknowledges only after the relay connects. Wake and shutdown take priority. This action does not launch the desktop app.

For iPad notifications, add Wake to the Home Screen and open it from that icon, then tap **Notify when ready** and allow notifications. iPadOS 16.4 or later is required. The phone sends encrypted Web Push messages directly to Apple's push service when Codex becomes ready. VAPID private material and subscriptions stay in protected `.push-vapid.pem` and `.push-state.json` files (mode 600). The background sender has bounded retries and a 10-second request timeout; it cannot block PC polling. Subscriptions accept only HTTPS endpoints on `web.push.apple.com`, with redirects disabled. Notification delivery must still be checked on the physical iPad after permission is granted.

For Siri, expand **Set up a Siri Shortcut** and tap **Show shortcut setup** to obtain the existing Shortcut authorization and exact actions for **Wake my PC** and **PC status**. Create those two shortcuts in the iPad Shortcuts app; Siri can run them by name. Both use Get Contents of URL with the Authorization header and `User-Agent: Mozilla/5.0`. Wake uses POST `/api/wake`; status uses GET `/api/status`, reads the `spoken_status` dictionary value, and speaks it. The key is revealed only on the explicit setup action, is never put in a URL, and cannot shut down or reconnect the PC. Windows cannot install these shortcuts directly onto the iPad.

The website shows **Start remote access** while the PC is online and **Wake PC** while offline. A fresh heartbeat is valid for 12 seconds. An explicit online-start request is tied to the current boot and is discarded if Windows reboots before it is handled. The original offline wake request still expires after ten minutes and requires a different qualifying boot.

After a website shutdown, the main button offers **Wake after shutdown**. This queues a new boot even if the last heartbeat still says online. The shutdown is kept intact, including when its acknowledgement arrives after the wake tap. Wake packets repeat every five seconds so the motherboard can receive a later packet after it finishes powering off. Old-boot heartbeats do not stop retries. Repeated taps preserve the same request and expiry; they do not flood packets or extend authorization. The interface shows **Wake queued** and explains the automatic retry. No force reset or hard power cycle is issued.

**Hold to shut down** appears for an online PC with Windows shutdown privilege. Hold the button for 1.5 seconds; its fill shows progress. Releasing early, dragging out, switching tabs, losing focus, or losing live status cancels it immediately while the fill eases back to zero over 550ms. Keyboard users can hold Space or Enter. There is no confirmation popup. Only browser authentication can request shutdown; the Shortcut key cannot. After the hold, the client refreshes status and submits the authenticated action header. The request expires after 60 seconds, targets one exact boot, and is acknowledged and persisted before Windows is asked to shut down. Duplicate/expired requests are rejected. The fixed command is shutdown.exe /s /t 0; no arbitrary commands or executable paths come from the server. Windows may block shutdown for unsaved work.

Browser power actions require authentication, a private token fetched from authenticated status, a custom request header, and an allowed origin/fetch-site. Wrong Host headers are rejected. Authentication failures are limited per source and role, and power actions have a cooldown. Cloudflare client-IP headers are trusted only from the phone's own connector address or loopback. There are no permissive CORS headers. API responses are never cached. Strong passwords and constant-time credential checks complement these controls; this is not a guarantee against all attacks, credential theft, or a compromised phone/PC.

The phone listener defaults to 192.168.1.18:8080 to preserve the existing tunnel; WAKE_LISTEN can override it. Isolated tests use loopback port 18081, temporary fake secrets, and a fake PC. Do not expose the HTTP origin directly to the Internet. The public hostname uses HTTPS through the existing Cloudflare tunnel.

Changing the website password invalidates previously saved browser/iPad authorizations. Existing Shortcut and agent keys are kept separate and need not change with the website password. The service worker caches only public assets.
