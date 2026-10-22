# Wake PC and launch apps (Rust)

Both service components are compiled Rust. The existing wake URL and iPad Shortcut stay the same. The website is now an installable iPhone/iPad Home Screen app.

## iPhone and iPad app

Open `https://wake.ppapxd784.xyz` in Safari. Enter the existing wake-page password once to connect this device, then use Share → Add to Home Screen and keep Open as Web App enabled. The Home Screen app may require its own first-time pairing because Safari and installed apps can have separate storage.

The app shows request sent → a new Windows boot online → Clash starting → proxy ready → Codex connecting → remote host ready. Status refreshes every three seconds while the app is visible. An expired request or an unavailable phone is displayed explicitly. A heartbeat older than twelve seconds is not treated as a live PC. “Ready” means the Clash proxy accepts connections and Codex reports its remote relay connected. It does not prove that an iPad has paired or completed a remote task.

HTML, CSS, JavaScript, icons and the web-app manifest are embedded in the Rust phone binary. No frontend framework or native iOS build tools are needed. A service worker caches only public app files, never API responses, credentials or wake requests. It cannot wake the PC without a network connection. The device stores its wake-page authorization locally for one-tap access; Disconnect device removes it from that browser/app.

The agent keeps reporting progress while apps start and uses a short reporting timeout so a status update does not stall app startup. A normal boot still never opens apps without a qualifying pending request. A running PC does not count as a new boot merely because you press Wake.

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

Set `agent.json`'s key to the phone's separate agent key. Protect this file so only your Windows account and SYSTEM can read it. Run `install.ps1` as ppap to register and start the interactive sign-in task. No Windows password or automatic-login changes are required.

On the Termux phone, install Rust and Clang, clone this repository, and run:

```sh
cargo test --locked --manifest-path rust/Cargo.toml --lib
cargo build --release --locked --bin wake-server --manifest-path rust/Cargo.toml
mkdir -p ~/wakebot
cp rust/target/release/wake-server ~/wakebot/wake-server
cp phone/.env.example ~/wakebot/.env
```

Set `.env`'s `PC_MAC` to your PC's network adapter and confirm its broadcast address. The phone server expects these private files in `~/wakebot`: `.web-password`, `.api-key`, and `.agent-key`. Keep an existing installation's keys if preserving its Shortcut and PC configuration. For a new installation, generate unique random keys, for example with `umask 077; openssl rand -hex 32 > ~/wakebot/.agent-key`, and similarly create the other two files. The `.api-key` is for the Shortcut; the different `.agent-key` must match `agent.json` on the PC. Keep all credential files mode `600`.

For supervision, create `$PREFIX/var/service/wake-apps/log`; install `phone/run` as the service's `run` and `phone/log-run` as `log/run`, both executable. Create `~/wakebot/service-logs` and copy `phone/log-config` there as `config`. Termux's service supervisor must be running. The local address `192.168.1.18:8080` is currently fixed in the server source.

Restore or recreate a named Cloudflare tunnel on the phone, using `phone/tunnel.example.yml` as the configuration template. Obtain tunnel credentials through your own Cloudflare login; they are not in this repository. Point `wake.ppapxd784.xyz` to that tunnel and keep the connector running on the phone, not the PC being woken.

The Shortcut sends `POST https://wake.ppapxd784.xyz/api/wake` with `Authorization: Bearer <your .api-key>` and `User-Agent: Mozilla/5.0`. It needs no interactive login prompt.

## What happens

1. The phone records a one-time request, the last reported PC boot ID, and a ten-minute expiry, then sends the wake packet.
2. Windows starts `pc-agent.exe` through the **Wake PC - launch apps** scheduled task at Windows startup as ppap using S4U, without an interactive sign-in or a stored Windows password.
3. The agent connects directly over HTTPS to the phone, bypassing the Windows proxy. It never listens on a network port.
4. The phone releases the request only for a different boot whose startup time follows the request (with five seconds of clock tolerance).
5. The agent starts the existing Clash Mihomo proxy engine directly if port 7897 is unavailable, then starts the official standalone Codex remote-control daemon and waits for its relay to connect. It records completion before confirming to the phone, so a lost confirmation cannot reopen the apps.

Normal boots without a pending request launch neither Codex nor the proxy engine through this helper. A helper restart on the same previously enabled boot restores the host; a new boot still requires a qualifying pending request. No arbitrary command or executable path is accepted from the server. The helper credential is separate from the Shortcut's wake key.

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

The headless host runs before login. Desktop clicking and graphical apps still require a signed-in Windows session. Automatic login and Windows passwords are unchanged. Clash core uses the existing local Verge configuration; the GUI is no longer launched by this helper. Codex gets an explicit local HTTP proxy and its own protected state at `C:\Users\ppap\.wake-codex` to avoid conflicting with the desktop app. The shorter path is required by Windows local-socket limits. Its initial authentication is copied locally from the existing ChatGPT login; it has separate sessions and plugin configuration. If that login expires, authenticate the headless profile again. No local TCP control port is exposed.

## Limits and verification

- A manual boot during the ten-minute request window can also qualify; the system cannot prove the wake packet physically caused startup.
- A sleep resume without a new Windows startup event does not qualify as a new boot.
- Windows' Kernel-Boot event is used instead of the uptime counter, to account for Fast Startup. Clearing the System event log or a badly incorrect clock makes the helper fail closed or requires re-establishing the baseline.
- Keep the phone and PC clocks correct.
- Rust unit tests cover normal/same boot, stale boot, expiry, missing baseline, repeated requests, persistence and completion.
- `cargo test` runs the Rust unit checks. The opt-in Rust integration check is `cargo test --test live -- --ignored --nocapture`. Set `WAKE_TEST_KEY` to the existing Shortcut key and `WAKE_TEST_BASIC_AUTH` to the existing browser Basic authorization header in your local environment. The check also uses the protected `agent.json` and sends a real wake packet. Clear its queued request afterward if you are not testing a subsequent boot. No service secrets are embedded in the Rust source.
- Backend/frontend checks pass. The elevated installer must complete its noninteractive S4U test before the startup change is considered installed; inspect `headless-install.log` for the result. The next real shutdown-to-wake cycle and iPad connection must still be verified separately; do not infer either from a running daemon.

No unrelated bot, DDNS, firewall or automatic-login settings were changed.

## Headless Codex setup

Install the official standalone Windows Codex CLI first (the desktop-bundled executable lacks daemon package metadata):

```powershell
irm https://chatgpt.com/codex/install.ps1 | iex
```

Run `install.ps1` in an elevated PowerShell as ppap after building/copying `pc-agent.exe` and restoring the protected `agent.json`. The installer creates the private headless profile if missing, reuses the existing login locally, and registers the limited-user startup task. The installer needs administrator rights to register S4U; the running agent does not. Keep the existing Clash configuration directory available.

To pair or manage the separate headless host from PowerShell:

```powershell
$env:CODEX_HOME = "$env:USERPROFILE\.wake-codex"
$env:HTTPS_PROXY = 'http://127.0.0.1:7897'
$env:HTTP_PROXY = $env:HTTPS_PROXY
$env:NO_PROXY = 'localhost,127.0.0.1,192.168.1.18'
& "$env:LOCALAPPDATA\Programs\OpenAI\Codex\bin\codex.exe" remote-control pair --json
```

Pairing codes expire; generate one when connecting the iPad. CLI remote control is experimental and mobile eligibility may differ. The headless profile can use CLI-compatible plugins, but desktop-only plugins cannot operate the login screen. Never commit `.wake-codex`, `codex-home`, login credentials, or daemon logs.
