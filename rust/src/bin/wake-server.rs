#[cfg(windows)]
fn main() { eprintln!("wake-server runs on the Termux phone"); }

#[cfg(not(windows))]
#[path = "../push.rs"]
mod push;

#[cfg(not(windows))]
mod phone {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use rand::{RngCore, rngs::OsRng};
    use serde::Deserialize;
    use serde_json::{json, Value};
    use std::{collections::HashMap, fs, io::{self, Read}, net::{Ipv4Addr, UdpSocket}, path::PathBuf, time::Duration};
    use subtle::ConstantTimeEq;
    use tiny_http::{Header, Method, Request, Response, Server, StatusCode};
    use wake_apps::{Apps, Boot, Queue, Reconnect, Shutdown, browser_action_allowed, now, save_json};
    use super::push::PushService;

    pub fn token() -> String {
        let mut bytes = [0; 16];
        OsRng.fill_bytes(&mut bytes);
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    struct App {
        root: PathBuf,
        basic: String,
        api: String,
        agent: String,
        csrf: String,
        packet: [u8; 102],
        address: Ipv4Addr,
        port: u16,
        queue: Queue,
        last_seen: Option<f64>,
        apps: Apps,
        failures: HashMap<String,(u32,f64)>,
        last_action: f64,
        shutdown_capable: bool,
        reconnect_capable: bool,
        push: PushService,
    }

    impl App {
        fn load(root: PathBuf) -> Result<Self, Box<dyn std::error::Error>> {
            let env = fs::read_to_string(root.join(".env"))?;
            let settings: HashMap<_, _> = env.lines().filter(|l| !l.trim_start().starts_with('#'))
                .filter_map(|l| l.split_once('=')).map(|(k,v)| (k.trim(),v.trim())).collect();
            let mac: Vec<u8> = settings.get("PC_MAC").ok_or("Missing PC_MAC")?
                .split([':', '-']).map(|s| if s.len() == 2 { u8::from_str_radix(s,16).ok() } else { None })
                .collect::<Option<Vec<_>>>().ok_or("Invalid PC_MAC")?;
            if mac.len() != 6 { return Err("Invalid PC_MAC".into()); }
            let mut packet = [0xff; 102];
            for chunk in packet[6..].chunks_mut(6) { chunk.copy_from_slice(&mac); }
            let read = |name: &str| -> io::Result<String> { Ok(fs::read_to_string(root.join(name))?.trim().to_owned()) };
            let password = read(".web-password")?;
            let api = read(".api-key")?;
            let agent = read(".agent-key")?;
            if password.len() < 20 || api.len() < 32 || agent.len() < 32 || api == agent { return Err("Credentials must be strong and the two API keys must be different".into()); }
            let state = root.join("launch-state.json");
            let queue = if state.exists() { serde_json::from_slice(&fs::read(state)?)? } else { Queue::default() };
            let address = settings.get("BROADCAST_IP").unwrap_or(&"255.255.255.255").parse()?;
            let port: u16 = settings.get("WOL_PORT").unwrap_or(&"9").parse()?;
            if port == 0 { return Err("Invalid wake port".into()); }
            let push=PushService::load(&root).map_err(|error|io::Error::other(error.to_string()))?;
            Ok(Self { root, basic: format!("Basic {}", STANDARD.encode(format!("wake:{password}"))),
                api: format!("Bearer {api}"), agent: format!("Bearer {agent}"), csrf: token(), packet, address, port, queue,
                last_seen: None, apps: Apps::default(), failures: HashMap::new(), last_action: 0.0, shutdown_capable: false, reconnect_capable: false, push })
        }

        fn save(&self) -> io::Result<()> { save_json(&self.root.join("launch-state.json"), &self.queue) }

        fn wake(&mut self) -> io::Result<()> {
            let previous = self.queue.clone();
            // A fresh heartbeat can still belong to the PC that is powering off.
            // Preserve its shutdown and queue a different boot in that case.
            self.queue.request_access(token(), now(), self.online());
            self.queue.reconnect = None;
            self.queue.add_event("wake_requested", now(), self.queue.boot_id.clone());
            if let Err(error) = self.save() { self.queue = previous; return Err(error); }
            Ok(())
        }

        fn retry_wake(&mut self) -> io::Result<()> {
            let time = now();
            if !self.queue.wake_retry_due(time) { return Ok(()); }
            let previous = self.queue.clone();
            self.queue.mark_wake_attempt(time);
            if let Err(error) = self.save() { self.queue = previous; return Err(error); }
            let socket = UdpSocket::bind("0.0.0.0:0")?;
            socket.set_broadcast(true)?;
            socket.send_to(&self.packet, (self.address, self.port))?;
            eprintln!("Wake packet sent; attempt {}", self.queue.pending.as_ref().unwrap().wake_attempts);
            Ok(())
        }

        fn online(&self) -> bool { self.last_seen.is_some_and(|seen| now() >= seen - 5.0 && now() - seen <= 12.0) }

        fn notify_ready(&self) {
            if let Some(event)=self.queue.history.iter().rev().find(|event|event.event_type=="codex_ready") {
                if now()-event.at >= 0.0 && now()-event.at < 300.0 {
                    if self.push.notify(&event.id).is_err(){eprintln!("Could not queue ready notification");}
                }
            }
        }

        fn handle(&mut self, mut request: Request) {
            let path = request.url().to_owned();
            let host = request.headers().iter().find(|h|h.field.equiv("Host")).map(|h|h.value.as_str()).unwrap_or("");
            if !matches!(host,"wake.ppapxd784.xyz"|"192.168.1.18:8080"|"127.0.0.1:8080"|"localhost:8080") {
                self.reply(request,403,"Invalid host.",None);return;
            }
            if request.method() == &Method::Get {
                let asset: Option<(&[u8],&str)> = match path.as_str() {
                    "/" => Some((include_bytes!("../../web/index.html"),"text/html; charset=utf-8")),
                    "/app.css" => Some((include_bytes!("../../web/app.css"),"text/css; charset=utf-8")),
                    "/app.js" => Some((include_bytes!("../../web/app.js"),"text/javascript; charset=utf-8")),
                    "/manifest.webmanifest" => Some((include_bytes!("../../web/manifest.webmanifest"),"application/manifest+json")),
                    "/sw.js" => Some((include_bytes!("../../web/sw.js"),"text/javascript; charset=utf-8")),
                    "/icon-180.png" | "/apple-touch-icon.png" => Some((include_bytes!("../../web/icon-180.png"),"image/png")),
                    "/icon-192.png" | "/favicon.ico" => Some((include_bytes!("../../web/icon-192.png"),"image/png")),
                    "/icon-512.png" => Some((include_bytes!("../../web/icon-512.png"),"image/png")),
                    _ => None,
                };
                if let Some((bytes,mime)) = asset { public_asset(request,bytes,mime); return; }
            }
            let api = path.starts_with("/api/");
            let agent = path.starts_with("/api/agent/");
            let browser = path.starts_with("/api/browser/");
            let expected = if agent { &self.agent } else if browser { &self.basic } else if api { &self.api } else { &self.basic };
            let header = |name: &'static str| request.headers().iter().find(|h|h.field.equiv(name)).map(|h|h.value.as_str());
            let peer = request.remote_addr().map(|a|a.ip());
            let trusted_connector = peer.is_some_and(|ip| ip.is_loopback() || ip.to_string() == "192.168.1.18");
            let source = if trusted_connector { header("CF-Connecting-IP").and_then(|v|v.parse::<std::net::IpAddr>().ok()).map(|v|v.to_string()) } else { None }
                .unwrap_or_else(|| peer.map(|v|v.to_string()).unwrap_or_else(||"unknown".into()));
            self.failures.retain(|_,(_,until)| *until > now());
            let bucket = format!("{}:{source}",if agent {"agent"} else {"user"});
            if self.failures.get(&bucket).is_some_and(|(count,_)|*count >= 10) {
                self.reply(request,429,"Too many failed attempts. Wait one minute.",None); return;
            }
            let supplied = request.headers().iter().find(|h| h.field.equiv("Authorization"))
                .map(|h| h.value.as_str()).unwrap_or("");
            if !bool::from(supplied.as_bytes().ct_eq(expected.as_bytes())) {
                if self.failures.len() < 1024 || self.failures.contains_key(&bucket) {
                    let item = self.failures.entry(bucket).or_insert((0,now()+60.0)); item.0 += 1;
                }
                self.reply(request, 401, "Authentication required.", None); return;
            }
            self.failures.remove(&bucket);
            if request.method()==&Method::Get && path=="/api/browser/shortcut-setup" {
                self.reply(request,200,"",Some(json!({"ok":true,
                    "wake_url":"https://wake.ppapxd784.xyz/api/wake",
                    "status_url":"https://wake.ppapxd784.xyz/api/status",
                    "authorization":self.api})));return;
            }
            if request.method()==&Method::Get && path=="/api/browser/push-config" {
                self.reply(request,200,"",Some(json!({"ok":true,"supported":true,"public_key":self.push.public_key()})));return;
            }
            if request.method() == &Method::Get && matches!(path.as_str(),"/api/status" | "/api/browser/status") {
                let mut status = self.queue.status(self.last_seen,&self.apps,now());
                status["spoken_status"]=json!(spoken_status(&status));
                if browser { status["action_token"] = json!(self.csrf); status["shutdown_supported"] = json!(self.shutdown_capable); status["reconnect_supported"] = json!(self.reconnect_capable); }
                self.reply(request,200,"",Some(status)); return;
            }
            if request.method() != &Method::Post {
                self.reply(request, 404, "Not found.", None); return;
            }
            if browser && !browser_action_allowed(header("Origin"),header("Sec-Fetch-Site"),header("X-Wake-Request"),header("X-Wake-Token"),&self.csrf) {
                self.reply(request,403,"Invalid action origin or token. Refresh and try again.",None); return;
            }
            if path=="/api/browser/push-subscribe" {
                let value=read_body(&mut request,4096).ok().and_then(|body|serde_json::from_slice::<Value>(&body).ok());
                let Some(value)=value else {self.reply(request,400,"Invalid notification subscription.",None);return;};
                match self.push.subscribe(value) {
                    Ok(())=>self.reply(request,200,"",Some(json!({"ok":true}))),
                    Err(_)=>self.reply(request,400,"Could not save this subscription. Use Wake from your iPad Home Screen.",None)
                }
                return;
            }
            if matches!(path.as_str(), "/api/agent/poll" | "/api/agent/ack" | "/api/agent/shutdown-ack" | "/api/agent/reconnect-ack") {
                let body = match read_body(&mut request, 1024) {
                    Ok(b) => b, Err(_) => { self.reply(request, 400, "Invalid request.", None); return; }
                };
                if path.ends_with("/poll") {
                    #[derive(Deserialize)] struct Report { #[serde(flatten)] boot: Boot, #[serde(default)] apps: Apps, #[serde(default)] shutdown_supported: bool, #[serde(default)] reconnect_supported: bool }
                    let report: Report = match serde_json::from_slice(&body) {
                        Ok(b) => b, Err(_) => { self.reply(request, 400, "Invalid boot identity.", None); return; }
                    };
                    let boot = report.boot;
                    if !boot.valid(now()) { self.reply(request, 400, "Invalid boot identity.", None); return; }
                    let previous = self.queue.clone();
                    let before = serde_json::to_vec(&previous).unwrap();
                    self.queue.reconcile_heartbeat(&boot, &report.apps, now());
                    let launch = self.queue.poll(&boot, now());
                    if report.apps.ready() && self.queue.codex_ready_boot.as_deref() != Some(boot.boot_id.as_str()) {
                        self.queue.add_event("codex_ready", now(), Some(boot.boot_id.clone()));
                    }
                    self.queue.codex_ready_boot = report.apps.ready().then(|| boot.boot_id.clone());
                    if before != serde_json::to_vec(&self.queue).unwrap() && self.save().is_err() {
                        self.queue = previous;
                        self.reply(request, 503, "Cannot save launch state.", None); return;
                    }
                    self.last_seen = Some(now());
                    self.apps = report.apps;
                    self.shutdown_capable = report.shutdown_supported;
                    self.reconnect_capable = report.reconnect_supported;
                    let shutdown = self.queue.shutdown.as_ref().filter(|s|s.valid(&boot.boot_id,now()));
                    let reconnect = self.queue.reconnect.as_ref().filter(|r| !r.acknowledged && r.valid(&boot.boot_id,now()));
                    self.reply(request, 200, "", Some(json!({"ok":true,"launch":launch,"shutdown":shutdown,"reconnect":reconnect})));
                } else if path.ends_with("shutdown-ack") {
                    let ack: Shutdown = match serde_json::from_slice(&body) { Ok(a)=>a,Err(_)=>{self.reply(request,400,"Invalid acknowledgement.",None);return;} };
                    let valid = self.queue.shutdown.as_ref().is_some_and(|s|s.id == ack.id && s.boot_id == ack.boot_id && s.valid(&ack.boot_id,now()));
                    if !valid { self.reply(request,409,"Shutdown request expired or already handled.",None); return; }
                    // Keep a short tombstone for UI status, but do not redeliver after acknowledgement.
                    let previous = self.queue.clone();
                    self.queue.shutdown.as_mut().unwrap().expires_at = now()+30.0;
                    self.queue.shutdown.as_mut().unwrap().acknowledged = true;
                    self.queue.add_event("shutdown_acknowledged", now(), Some(ack.boot_id.clone()));
                    // A wake queued during shutdown must survive this acknowledgement.
                    if self.queue.pending.as_ref().is_some_and(|p| p.allow_current_boot) { self.queue.pending = None; }
                    self.queue.completed = None;
                    if self.save().is_err() { self.queue=previous;self.reply(request,503,"Cannot save shutdown state.",None);return; }
                    self.reply(request,200,"",Some(json!({"ok":true})));
                } else if path.ends_with("reconnect-ack") {
                    let ack: Reconnect = match serde_json::from_slice(&body) { Ok(a)=>a,Err(_)=>{self.reply(request,400,"Invalid acknowledgement.",None);return;} };
                    let current = self.queue.reconnect.as_ref();
                    // The server's stored deadline is authoritative. JSON float
                    // round-trips must not invalidate an otherwise matching ack.
                    let same = current.is_some_and(|r| r.id == ack.id && r.boot_id == ack.boot_id);
                    if same && current.is_some_and(|r| r.acknowledged) {
                        self.reply(request,200,"",Some(json!({"ok":true,"already_acknowledged":true}))); return;
                    }
                    if !same || ack.acknowledged || !current.is_some_and(|r|r.valid(self.queue.boot_id.as_deref().unwrap_or(""),now())) {
                        self.reply(request,409,"Reconnect request expired or belongs to another boot.",None);return;
                    }
                    let previous = self.queue.clone();
                    self.queue.reconnect.as_mut().unwrap().acknowledged = true;
                    self.queue.add_event("codex_reconnected",now(),Some(ack.boot_id));
                    if self.save().is_err() { self.queue=previous;self.reply(request,503,"Cannot save reconnect state.",None);return; }
                    self.reply(request,200,"",Some(json!({"ok":true}))); return;
                } else {
                    #[derive(Deserialize)] struct Ack { id: String, boot_id: String }
                    let ack: Ack = match serde_json::from_slice(&body) {
                        Ok(a) => a, Err(_) => { self.reply(request, 400, "Invalid acknowledgement.", None); return; }
                    };
                    if ack.id.len() != 32 || !ack.id.bytes().all(|b| b.is_ascii_hexdigit()) || ack.boot_id.len() > 256 {
                        self.reply(request, 400, "Invalid acknowledgement.", None); return;
                    }
                    let previous = self.queue.clone();
                    self.queue.acknowledge(&ack.id, &ack.boot_id, now());
                    if self.save().is_err() { self.queue = previous; self.reply(request, 503, "Cannot save launch state.", None); return; }
                    self.reply(request, 200, "", Some(json!({"ok":true})));
                }
                return;
            }
            if path == "/api/browser/shutdown" {
                if !self.online() || !self.shutdown_capable { self.reply(request,409,"PC is offline or its agent needs updating.",None);return; }
                if header("X-Wake-Confirm") != Some("shutdown") { self.reply(request,403,"Shutdown confirmation required.",None);return; }
                if now()-self.last_action < 3.0 { self.reply(request,429,"Wait a few seconds before another action.",None);return; }
                let previous = self.queue.clone();
                self.queue.shutdown = Some(Shutdown {id:token(),boot_id:self.queue.boot_id.clone().unwrap(),expires_at:now()+60.0,acknowledged:false});
                self.queue.pending = None;
                self.queue.reconnect = None;
                if self.save().is_err() {self.queue=previous;self.reply(request,503,"Cannot save request.",None);return;}
                self.last_action=now();
                self.reply(request,200,"",Some(json!({"ok":true,"message":"Shutdown requested."})));return;
            }
            if path == "/api/browser/reconnect" {
                if !self.online() || !self.reconnect_capable { self.reply(request,409,"PC is offline or its agent needs updating.",None);return; }
                let time = now();
                let boot_id = self.queue.boot_id.as_deref().unwrap_or("");
                let shutting_down = self.queue.shutdown.as_ref().is_some_and(|s| s.boot_id == boot_id && time < s.expires_at);
                let wake_pending = self.queue.pending.as_ref().is_some_and(|p| time < p.expires_at);
                if shutting_down || wake_pending { self.reply(request,409,"Reconnect is unavailable while shutdown or wake is in progress.",None);return; }
                if self.queue.reconnect.as_ref().is_some_and(|r| !r.acknowledged && r.valid(self.queue.boot_id.as_deref().unwrap_or(""),now())) {
                    self.reply(request,200,"",Some(json!({"ok":true,"message":"Reconnect requested."})));return;
                }
                if now()-self.last_action < 3.0 { self.reply(request,429,"Wait a few seconds before another action.",None);return; }
                let previous = self.queue.clone();
                self.queue.reconnect = Some(Reconnect {id:token(),boot_id:self.queue.boot_id.clone().unwrap(),expires_at:now()+60.0,acknowledged:false});
                if self.save().is_err() {self.queue=previous;self.reply(request,503,"Cannot save request.",None);return;}
                self.last_action=now();
                self.reply(request,200,"",Some(json!({"ok":true,"message":"Reconnect requested."})));return;
            }
            if !matches!(path.as_str(), "/wake" | "/api/wake" | "/api/browser/wake") {
                self.reply(request, 404, "Not found.", None); return;
            }
            if now()-self.last_action < 3.0 && !self.queue.awaiting_boot(now()) && !self.queue.shutting_down_current_boot() {
                self.reply(request,429,"Wait a few seconds before another action.",None);return;
            }
            if path == "/wake" {
                let body = read_body(&mut request, 256).ok().and_then(|b| String::from_utf8(b).ok());
                let valid = body.as_deref().and_then(|b| b.split('&').find_map(|p| p.strip_prefix("csrf=")))
                    .is_some_and(|s| bool::from(s.as_bytes().ct_eq(self.csrf.as_bytes())));
                if !valid { self.reply(request, 403, "Reload the page and try again.", None); return; }
            }
            match self.wake() {
                Ok(()) => { self.last_action=now(); self.reply(request, 200, "Request accepted.", Some(json!({"ok":true,"message":"Request accepted.","spoken_status":if self.queue.awaiting_boot(now()) {"Your PC wake is queued. I will keep trying until it starts."}else{"Remote access is starting on your PC."}}))); },
                Err(e) => { eprintln!("Wake failed: {e}"); self.reply(request, 503, "Could not send wake packet.", None); }
            }
        }

        fn reply(&self, request: Request, code: u16, message: &str, data: Option<Value>) {
            let api = request.url().starts_with("/api/");
            let path = request.url().to_owned();
            let body = if api { data.unwrap_or_else(|| json!({"ok":code == 200,"message":message})).to_string() }
                else { format!("<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'><title>Wake PC</title><style>body{{font:18px system-ui;margin:15vh auto;padding:24px;max-width:360px;text-align:center}}button{{font:inherit;padding:18px 40px}}</style><h1>Wake PC</h1><form method=post action=/wake><input type=hidden name=csrf value='{}'><button>Wake PC</button></form><p role=status>{}</p></html>",self.csrf,message) };
            let mut response = Response::from_string(body).with_status_code(StatusCode(code));
            for (name,value) in [("Content-Type",if api {"application/json"} else {"text/html; charset=utf-8"}),
                ("Cache-Control","no-store"), ("X-Content-Type-Options","nosniff"), ("Referrer-Policy","no-referrer"), ("Content-Security-Policy","default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'")] {
                response.add_header(Header::from_bytes(name,value).unwrap());
            }
            if code == 401 && !path.starts_with("/api/browser/") { response.add_header(Header::from_bytes("WWW-Authenticate",if api {"Bearer"} else {"Basic realm=\"Wake PC\""}).unwrap()); }
            if !((path.starts_with("/api/agent/") || path.ends_with("/status")) && code == 200) { eprintln!("{:.0} {} {}",now(),path,code); }
            let _ = request.respond(response);
        }
    }

    fn spoken_status(status: &Value) -> String {
        let summary=match status["stage"].as_str().unwrap_or("offline") {
            "ready"=>"Your PC is online and Codex is ready.",
            "offline"=>"Your PC is offline.",
            "waiting_for_shutdown"=>"Your PC is shutting down and a wake is queued.",
            "waiting_for_boot"=>"Your PC wake is queued. Retrying automatically.",
            "shutting_down"=>"Your PC is shutting down.",
            "reconnecting_codex"=>"Your PC is online. Codex is reconnecting.",
            "pairing_required"=>"Your PC is online. Codex needs device pairing.",
            "expired"=>"The wake request expired.",
            _=>"Your PC is online. Remote access is getting ready."
        };
        if let Some(seconds)=status["pc_uptime_seconds"].as_f64() {
            format!("{summary} It has been on for {} hours and {} minutes.",(seconds/3600.0) as u64,((seconds%3600.0)/60.0) as u64)
        }else{summary.to_owned()}
    }

    fn public_asset(request: Request, bytes: &[u8], mime: &str) {
        let mut response = Response::from_data(bytes.to_vec());
        for (name,value) in [("Content-Type",mime),("Cache-Control","no-cache"),("X-Content-Type-Options","nosniff"),
            ("Referrer-Policy","no-referrer"),("Content-Security-Policy","default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; manifest-src 'self'; worker-src 'self'; form-action 'self'; frame-ancestors 'none'")] {
            response.add_header(Header::from_bytes(name,value).unwrap());
        }
        let _ = request.respond(response);
    }

    fn read_body(request: &mut Request, maximum: usize) -> io::Result<Vec<u8>> {
        let length = request.body_length().filter(|n| *n > 0 && *n <= maximum)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput,"Invalid body length"))?;
        let mut body = Vec::with_capacity(length);
        request.as_reader().take((maximum + 1) as u64).read_to_end(&mut body)?;
        if body.len() != length { return Err(io::ErrorKind::InvalidInput.into()); }
        Ok(body)
    }

    pub fn run() -> Result<(), Box<dyn std::error::Error>> {
        let root = std::env::args().nth(1).map(PathBuf::from).unwrap_or(std::env::current_dir()?);
        let mut app = App::load(root)?;
        let listen = std::env::var("WAKE_LISTEN").unwrap_or_else(|_|"192.168.1.18:8080".into());
        let server = Server::http(&listen).map_err(|e| e.to_string())?;
        eprintln!("Rust wake server ready: http://{listen}");
        loop {
            app.notify_ready();
            if let Err(error) = app.retry_wake() { eprintln!("Wake retry failed: {error}"); }
            if let Some(request) = server.recv_timeout(Duration::from_millis(500))? { app.handle(request); }
        }
    }
}

#[cfg(not(windows))]
fn main() -> Result<(), Box<dyn std::error::Error>> { phone::run() }
