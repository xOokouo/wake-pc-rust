#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() { eprintln!("pc-agent runs on Windows"); }

#[cfg(windows)]
mod pc {
    use reqwest::blocking::Client;
    use serde::{Deserialize, Serialize};
    use serde_json::{json, Value};
    use std::{collections::HashSet, fs, io::Write, net::{SocketAddr, TcpStream}, os::windows::process::CommandExt,
        path::{Path,PathBuf}, process::Command, sync::{Arc, atomic::{AtomicBool, Ordering}}, thread, time::{Duration, Instant}};
    use wake_apps::{Boot, Launch, now, save_json};

    const CLASH: &str = r"C:\Program Files\Clash Verge\verge-mihomo.exe";
    const CLASH_ROOT: &str = r"C:\Users\ppap\AppData\Roaming\io.github.clash-verge-rev.clash-verge-rev";
    const CODEX: &str = r"C:\Users\ppap\AppData\Local\Programs\OpenAI\Codex\bin\codex.exe";
    type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

    #[derive(Deserialize)]
    struct Config { server: String, key: String, proxy_port: u16, proxy_wait_seconds: u64, poll_seconds: u64 }

    #[derive(Default, Serialize, Deserialize)]
    struct State { completed: Option<String>, #[serde(default)] boot_id: Option<String> }

    struct Remote { requested: Arc<AtomicBool>, connected: Arc<AtomicBool> }

    fn remote_connected(bytes: &[u8]) -> bool {
        serde_json::from_slice::<Value>(bytes).is_ok_and(|v|v["status"] == "connected")
    }

    fn remote_monitor(root: &Path, port: u16) -> Remote {
        let requested = Arc::new(AtomicBool::new(false));
        let connected = Arc::new(AtomicBool::new(false));
        let (enabled, ready, directory) = (requested.clone(), connected.clone(), root.to_owned());
        thread::spawn(move || loop {
            if enabled.load(Ordering::Relaxed) {
                let proxy = format!("http://127.0.0.1:{port}");
                let result = command(CODEX).args(["remote-control","start","--json"])
                    // Windows AF_UNIX paths must fit SUN_LEN, including Codex's socket suffix.
                    .env("CODEX_HOME",r"C:\Users\ppap\.wake-codex")
                    .env("HTTP_PROXY",&proxy).env("HTTPS_PROXY",&proxy)
                    .env("NO_PROXY","localhost,127.0.0.1,192.168.1.18")
                    .current_dir(&directory).output();
                let online = result.as_ref().is_ok_and(|o| o.status.success() && remote_connected(&o.stdout));
                if ready.swap(online,Ordering::Relaxed) != online {
                    log(&directory,if online {"Codex remote relay connected"} else {"Codex remote relay disconnected; retrying"});
                }
                if !online {
                    let message = match result {
                        Ok(o) => String::from_utf8_lossy(&o.stderr).chars().take(512).collect::<String>(),
                        Err(e) => e.to_string(),
                    };
                    log(&directory,&format!("Codex not ready: {message}"));
                }
                thread::sleep(Duration::from_secs(10));
            } else { thread::sleep(Duration::from_secs(1)); }
        });
        Remote { requested, connected }
    }

    fn command(program: &str) -> Command {
        let mut command = Command::new(program);
        command.creation_flags(0x08000000);
        if program == "powershell.exe" { command.env("PSModulePath", r"C:\Windows\System32\WindowsPowerShell\v1.0\Modules"); }
        command
    }

    fn log(root: &Path, message: &str) {
        let path = root.join("agent.log");
        if fs::metadata(&path).is_ok_and(|m|m.len() > 262144) {
            let old = root.join("agent.log.1");
            let _ = fs::remove_file(&old);
            let _ = fs::rename(&path, old);
        }
        if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file,"{:.0} {}",now(),message);
        }
    }

    fn boot_identity() -> Result<Boot> {
        let script = "$e=Get-WinEvent -FilterHashtable @{LogName='System';ProviderName='Microsoft-Windows-Kernel-Boot';Id=27} -MaxEvents 1 -ErrorAction Stop; @{boot_id=('{0}|{1}' -f $e.RecordId,$e.TimeCreated.ToUniversalTime().Ticks);boot_time=([DateTimeOffset]$e.TimeCreated).ToUnixTimeMilliseconds()/1000.0}|ConvertTo-Json -Compress";
        let output = command("powershell.exe").args(["-NoProfile","-Command",script]).output()?;
        if !output.status.success() { return Err("Cannot read Windows boot event".into()); }
        let boot: Boot = serde_json::from_slice(&output.stdout)?;
        if !boot.valid(now()) { return Err("Invalid Windows boot identity".into()); }
        Ok(boot)
    }

    fn running() -> Result<HashSet<String>> {
        let output = command("tasklist.exe").args(["/FO","CSV","/NH"]).output()?;
        if !output.status.success() { return Err("Cannot inspect app processes".into()); }
        Ok(String::from_utf8(output.stdout)?.lines().filter_map(|l|l.strip_prefix('"'))
            .filter_map(|l|l.split('"').next()).map(|l|l.to_ascii_lowercase()).collect())
    }

    fn launch_apps(config: &Config, root: &Path, remote: &Remote, heartbeat: &mut dyn FnMut()) -> Result<()> {
        let address = SocketAddr::from(([127,0,0,1],config.proxy_port));
        if TcpStream::connect_timeout(&address,Duration::from_millis(500)).is_err() {
            let file = fs::OpenOptions::new().create(true).append(true).open(root.join("clash-core.log"))?;
            command(CLASH).args(["-d",CLASH_ROOT,"-f"])
                .arg(Path::new(CLASH_ROOT).join("clash-verge.yaml"))
                .stdin(std::process::Stdio::null()).stdout(file.try_clone()?).stderr(file).spawn()?;
            log(root,"Started Clash proxy engine without desktop");
        }
        heartbeat();
        let mut last_report = Instant::now();
        let deadline = Instant::now() + Duration::from_secs(config.proxy_wait_seconds);
        loop {
            if TcpStream::connect_timeout(&address,Duration::from_millis(500)).is_ok() { break; }
            if Instant::now() >= deadline { return Err("Clash proxy did not become ready".into()); }
            if last_report.elapsed() >= Duration::from_secs(3) { heartbeat(); last_report = Instant::now(); }
            thread::sleep(Duration::from_millis(250));
        }
        heartbeat();
        remote.requested.store(true,Ordering::Relaxed);
        let deadline = Instant::now() + Duration::from_secs(config.proxy_wait_seconds);
        while !remote.connected.load(Ordering::Relaxed) {
            if Instant::now() >= deadline { return Err("Codex remote relay did not connect".into()); }
            if last_report.elapsed() >= Duration::from_secs(3) { heartbeat(); last_report = Instant::now(); }
            thread::sleep(Duration::from_millis(250));
        }
        heartbeat();
        log(root,&format!("Codex remote relay connected; Clash proxy {} ready",config.proxy_port));
        Ok(())
    }

    fn report(config: &Config, boot: &Boot, remote: &Remote) -> Result<Value> {
        let apps = running()?;
        let proxy = TcpStream::connect_timeout(&SocketAddr::from(([127,0,0,1],config.proxy_port)),Duration::from_millis(250)).is_ok();
        Ok(json!({"boot_id":boot.boot_id,"boot_time":boot.boot_time,
            "apps":{"clash":apps.contains("verge-mihomo.exe") || apps.contains("verge-mihomo-alpha.exe"),"proxy":proxy,"codex":remote.connected.load(Ordering::Relaxed)}}))
    }

    fn post(client: &Client, config: &Config, path: &str, data: &impl Serialize, timeout: u64) -> Result<Value> {
        let response = client.post(format!("{}{}",config.server,path)).bearer_auth(&config.key)
            .header("User-Agent","Mozilla/5.0").timeout(Duration::from_secs(timeout)).json(data).send()?.error_for_status()?;
        use std::io::Read;
        let mut bytes = Vec::new();
        response.take(4097).read_to_end(&mut bytes)?;
        if bytes.len() > 4096 { return Err("Oversized server response".into()); }
        let value: Value = serde_json::from_slice(&bytes)?;
        if value.get("ok") != Some(&Value::Bool(true)) { return Err("Invalid server response".into()); }
        Ok(value)
    }

    fn process_launch(client: &Client, config: &Config, root: &Path, boot: &Boot, remote: &Remote, launch: Launch) -> Result<()> {
        if !launch.valid(now()) { return Err("Invalid or expired launch request".into()); }
        let path = root.join("agent-state.json");
        let state: State = if path.exists() { serde_json::from_slice(&fs::read(&path)?)? } else { State::default() };
        if state.completed.as_deref() != Some(&launch.id) {
            launch_apps(config,root,remote,&mut || {
                if let Ok(data) = report(config,boot,remote) { let _ = post(client,config,"/api/agent/poll",&data,1); }
            })?;
            // Save before acknowledging, so a lost acknowledgement never relaunches apps.
            save_json(&path,&State { completed: Some(launch.id.clone()), boot_id: Some(boot.boot_id.clone()) })?;
            log(root,&format!("Completed launch {}",launch.id));
        }
        post(client,config,"/api/agent/ack",&json!({"id":launch.id,"boot_id":boot.boot_id}),10)?;
        Ok(())
    }

    pub fn run() -> Result<()> {
        let root: PathBuf = std::env::current_exe()?.parent().ok_or("No executable directory")?.into();
        let config: Config = serde_json::from_slice(&fs::read(root.join("agent.json"))?)?;
        if config.server != "https://wake.ppapxd784.xyz" || config.key.len() < 32 || config.proxy_port == 0
            || !(1..=30).contains(&config.poll_seconds) || !(5..=600).contains(&config.proxy_wait_seconds) {
            return Err("Invalid agent configuration".into());
        }
        let remote = remote_monitor(&root,config.proxy_port);
        // This direct connection must work before Clash starts or fixes the system proxy.
        let client = Client::builder().no_proxy().timeout(Duration::from_secs(10)).build()?;
        let boot = loop {
            match boot_identity() {
                Ok(boot) => break boot,
                Err(e) => { log(&root,&format!("Boot identity unavailable; no launch: {e}")); thread::sleep(Duration::from_secs(3)); }
            }
        };
        if std::env::args().any(|a|a == "--check-apps") {
            launch_apps(&config,&root,&remote,&mut || {})?;
            save_json(&root.join("agent-state.json"),&State { completed: None, boot_id: Some(boot.boot_id) })?;
            return Ok(());
        }
        log(&root,&format!("Rust agent ready; boot {}; no automatic app launch",boot.boot_id));
        let state_path = root.join("agent-state.json");
        if let Ok(bytes) = fs::read(&state_path) {
            let state: State = serde_json::from_slice(&bytes)?;
            if state.boot_id.as_deref() == Some(&boot.boot_id) {
                launch_apps(&config,&root,&remote,&mut || {})?;
            }
        }
        let mut failed = false;
        loop {
            let result: Result<()> = (|| {
                let value = post(&client,&config,"/api/agent/poll",&report(&config,&boot,&remote)?,10)?;
                let launch: Option<Launch> = serde_json::from_value(value.get("launch").ok_or("Missing launch field")?.clone())?;
                if let Some(launch) = launch { process_launch(&client,&config,&root,&boot,&remote,launch)?; }
                Ok(())
            })();
            match &result {
                Ok(()) => { if failed { log(&root,"Phone connection restored"); } failed = false; }
                Err(e) => { if !failed { log(&root,&format!("Phone/app unavailable; retrying: {e}")); } failed = true; }
            }
            if std::env::args().any(|a|a == "--once") { return result; }
            thread::sleep(Duration::from_secs(config.poll_seconds));
        }
    }

    #[cfg(test)]
    mod tests {
        use super::remote_connected;
        #[test]
        fn daemon_running_is_not_remote_connected() {
            assert!(!remote_connected(br#"{"status":"running"}"#));
            assert!(!remote_connected(br#"{"status":"connecting","timedOut":true}"#));
            assert!(!remote_connected(br#"{"status":"errored"}"#));
            assert!(!remote_connected(b"not json"));
            assert!(remote_connected(br#"{"status":"connected","daemon":{"status":"running"}}"#));
        }
    }
}

#[cfg(windows)]
fn main() {
    if let Err(error) = pc::run() {
        if let Ok(path) = std::env::current_exe() {
            use std::io::Write;
            if let Some(root) = path.parent() {
                if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(root.join("agent.log")) {
                    let _ = writeln!(file,"Rust agent stopped: {error}");
                }
            }
        }
        std::process::exit(1);
    }
}
