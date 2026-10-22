#[cfg(windows)]
fn main() { eprintln!("wake-server runs on the Termux phone"); }

#[cfg(not(windows))]
mod phone {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use rand::{RngCore, rngs::OsRng};
    use serde::Deserialize;
    use serde_json::{json, Value};
    use std::{collections::HashMap, fs, io::{self, Read}, net::{Ipv4Addr, UdpSocket}, path::PathBuf};
    use subtle::ConstantTimeEq;
    use tiny_http::{Header, Method, Request, Response, Server, StatusCode};
    use wake_apps::{Apps, Boot, Queue, now, save_json};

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
            if password.is_empty() || api.len() < 32 || agent.len() < 32 { return Err("Invalid credentials".into()); }
            let state = root.join("launch-state.json");
            let queue = if state.exists() { serde_json::from_slice(&fs::read(state)?)? } else { Queue::default() };
            let address = settings.get("BROADCAST_IP").unwrap_or(&"255.255.255.255").parse()?;
            let port: u16 = settings.get("WOL_PORT").unwrap_or(&"9").parse()?;
            if port == 0 { return Err("Invalid wake port".into()); }
            Ok(Self { root, basic: format!("Basic {}", STANDARD.encode(format!("wake:{password}"))),
                api: format!("Bearer {api}"), agent: format!("Bearer {agent}"), csrf: token(), packet, address, port, queue,
                last_seen: None, apps: Apps::default() })
        }

        fn save(&self) -> io::Result<()> { save_json(&self.root.join("launch-state.json"), &self.queue) }

        fn wake(&mut self) -> io::Result<()> {
            let previous = self.queue.clone();
            self.queue.request(token(), now());
            if let Err(error) = self.save() { self.queue = previous; return Err(error); }
            let result = (|| {
                let socket = UdpSocket::bind("0.0.0.0:0")?;
                socket.set_broadcast(true)?;
                socket.send_to(&self.packet, (self.address, self.port))?;
                Ok(())
            })();
            if result.is_err() { self.queue = previous; self.save()?; }
            result
        }

        fn handle(&mut self, mut request: Request) {
            let path = request.url().to_owned();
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
            let supplied = request.headers().iter().find(|h| h.field.equiv("Authorization"))
                .map(|h| h.value.as_str()).unwrap_or("");
            if !bool::from(supplied.as_bytes().ct_eq(expected.as_bytes())) {
                self.reply(request, 401, "Authentication required.", None); return;
            }
            if request.method() == &Method::Get && matches!(path.as_str(),"/api/status" | "/api/browser/status") {
                self.reply(request,200,"",Some(self.queue.status(self.last_seen,&self.apps,now()))); return;
            }
            if request.method() != &Method::Post {
                self.reply(request, 404, "Not found.", None); return;
            }
            if matches!(path.as_str(), "/api/agent/poll" | "/api/agent/ack") {
                let body = match read_body(&mut request, 1024) {
                    Ok(b) => b, Err(_) => { self.reply(request, 400, "Invalid request.", None); return; }
                };
                if path.ends_with("/poll") {
                    #[derive(Deserialize)] struct Report { #[serde(flatten)] boot: Boot, #[serde(default)] apps: Apps }
                    let report: Report = match serde_json::from_slice(&body) {
                        Ok(b) => b, Err(_) => { self.reply(request, 400, "Invalid boot identity.", None); return; }
                    };
                    let boot = report.boot;
                    if !boot.valid(now()) { self.reply(request, 400, "Invalid boot identity.", None); return; }
                    let previous = self.queue.clone();
                    let before = serde_json::to_vec(&previous).unwrap();
                    let launch = self.queue.poll(&boot, now());
                    if before != serde_json::to_vec(&self.queue).unwrap() && self.save().is_err() {
                        self.queue = previous;
                        self.reply(request, 503, "Cannot save launch state.", None); return;
                    }
                    self.last_seen = Some(now());
                    self.apps = report.apps;
                    self.reply(request, 200, "", Some(json!({"ok":true,"launch":launch})));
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
            if !matches!(path.as_str(), "/wake" | "/api/wake" | "/api/browser/wake") {
                self.reply(request, 404, "Not found.", None); return;
            }
            if browser && !request.headers().iter().any(|h|h.field.equiv("X-Wake-Request") && h.value.as_str() == "1") {
                self.reply(request,403,"Invalid wake request.",None); return;
            }
            if path == "/wake" {
                let body = read_body(&mut request, 256).ok().and_then(|b| String::from_utf8(b).ok());
                let valid = body.as_deref().and_then(|b| b.split('&').find_map(|p| p.strip_prefix("csrf=")))
                    .is_some_and(|s| bool::from(s.as_bytes().ct_eq(self.csrf.as_bytes())));
                if !valid { self.reply(request, 403, "Reload the page and try again.", None); return; }
            }
            match self.wake() {
                Ok(()) => self.reply(request, 200, "Wake packet sent.", None),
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
                ("Cache-Control","no-store"), ("Content-Security-Policy","default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'")] {
                response.add_header(Header::from_bytes(name,value).unwrap());
            }
            if code == 401 && !path.starts_with("/api/browser/") { response.add_header(Header::from_bytes("WWW-Authenticate",if api {"Bearer"} else {"Basic realm=\"Wake PC\""}).unwrap()); }
            if !((path.starts_with("/api/agent/") || path.ends_with("/status")) && code == 200) { eprintln!("{:.0} {} {}",now(),path,code); }
            let _ = request.respond(response);
        }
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
        let server = Server::http("192.168.1.18:8080").map_err(|e| e.to_string())?;
        eprintln!("Rust wake server ready: http://192.168.1.18:8080");
        for request in server.incoming_requests() { app.handle(request); }
        Ok(())
    }
}

#[cfg(not(windows))]
fn main() -> Result<(), Box<dyn std::error::Error>> { phone::run() }
