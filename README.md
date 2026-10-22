# Wake PC and launch apps (Rust)

Both service components are compiled Rust. The existing wake URL and iPad Shortcut stay the same. The website is now an installable iPhone/iPad Home Screen app.

## iPhone and iPad app

Open `https://wake.ppapxd784.xyz` in Safari. Enter the existing wake-page password once to connect this device, then use Share → Add to Home Screen and keep Open as Web App enabled. The Home Screen app may require its own first-time pairing because Safari and installed apps can have separate storage.

The app shows request sent → a new Windows boot online → Clash starting → proxy ready → ChatGPT starting → apps ready. Status refreshes every three seconds while the app is visible. An expired request or an unavailable phone is displayed explicitly. A heartbeat older than twelve seconds is not treated as a live PC. “Apps ready” means the two app processes and the local Clash proxy are running; it does not prove the remote proxy or ChatGPT account is connected.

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
2. Windows starts `pc-agent.exe` through the **Wake PC - launch apps** scheduled task at ppap's interactive sign-in, with no startup delay.
3. The agent connects directly over HTTPS to the phone, bypassing the Windows proxy. It never listens on a network port.
4. The phone releases the request only for a different boot whose startup time follows the request (with five seconds of clock tolerance).
5. The agent starts Clash Verge if needed, waits for proxy port 7897, then starts ChatGPT if needed. It records completion before confirming to the phone, so a lost confirmation cannot reopen the apps.

Normal boots without a pending request launch neither app through this helper. No arbitrary command or executable path is accepted from the server. The helper credential is separate from the Shortcut's wake key.

## Installed components

- Phone executable: `~/wakebot/wake-server`
- Phone supervised service: `$PREFIX/var/service/wake-apps`
- Phone state: `~/wakebot/launch-state.json`
- Phone rotating logs: `~/wakebot/service-logs/`
- PC executable, configuration and logs: this folder (`pc-agent.exe`, `agent.json`, `agent.log`)
- Rust source: `rust/`
- Windows installer: `install.ps1` (run as ppap)

The phone service restarts an exited server while Termux's service supervisor is running. It cannot restart Android's Termux app after Android force-stops it. The Cloudflare connector remains the existing connector on the phone.

## Timing settings

In the protected `agent.json`, `poll_seconds` is 3 and `proxy_wait_seconds` is 180. Lower the poll interval to 1 for faster pickup, or raise the proxy wait if this PC needs longer to start Clash. The helper checks proxy readiness every 250 milliseconds, so it does not wait the full timeout when Clash is already ready.

Both graphical apps require an interactive Windows sign-in. This installation does not enable automatic login, change passwords, or bypass the lock screen. Proxy readiness means the local Clash listener accepts connections; it does not prove its remote proxy is online or that ChatGPT is signed in.

## Limits and verification

- A manual boot during the ten-minute request window can also qualify; the system cannot prove the wake packet physically caused startup.
- A sleep resume without a new Windows startup event does not qualify as a new boot.
- Windows' Kernel-Boot event is used instead of the uptime counter, to account for Fast Startup. Clearing the System event log or a badly incorrect clock makes the helper fail closed or requires re-establishing the baseline.
- Keep the phone and PC clocks correct.
- Rust unit tests cover normal/same boot, stale boot, expiry, missing baseline, repeated requests, persistence and completion.
- `cargo test` runs the Rust unit checks. The opt-in Rust integration check is `cargo test --test live -- --ignored --nocapture`. Set `WAKE_TEST_KEY` to the existing Shortcut key and `WAKE_TEST_BASIC_AUTH` to the existing browser Basic authorization header in your local environment. The check also uses the protected `agent.json` and sends a real wake packet. Clear its queued request afterward if you are not testing a subsequent boot. No service secrets are embedded in the Rust source.
- Live checks verify the public wake endpoint, agent handshake, wake packet reception, both existing app windows and Clash's listener. A fresh shutdown-to-boot app launch is not verified until that real cycle is performed.

No unrelated bot, DDNS, firewall or Windows login settings were changed.
