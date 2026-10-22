#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() { eprintln!("pc-agent runs on Windows"); }

#[cfg(windows)]
mod pc {
    use reqwest::blocking::Client;
    use serde::{Deserialize, Serialize};
    use serde_json::{json, Value};
    use std::{collections::HashSet, fs, io::Write, net::{SocketAddr, TcpStream}, os::windows::process::CommandExt,
        path::{Path,PathBuf}, process::Command, thread, time::{Duration, Instant}};
    use wake_apps::{Boot, Launch, now, save_json};

    const CLASH: &str = r"C:\Program Files\Clash Verge\clash-verge.exe";
    const CHATGPT: &str = r"shell:AppsFolder\OpenAI.Codex_2p2nqsd0c76g0!App";
    type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

    #[derive(Deserialize)]
    struct Config { server: String, key: String, proxy_port: u16, proxy_wait_seconds: u64, poll_seconds: u64 }

    #[derive(Default, Serialize, Deserialize)]
    struct State { completed: Option<String> }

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

    fn launch_apps(config: &Config, root: &Path, heartbeat: &mut dyn FnMut()) -> Result<()> {
        if !running()?.contains("clash-verge.exe") {
            command(CLASH).spawn()?;
            log(root,"Started Clash Verge");
        }
        heartbeat();
        let mut last_report = Instant::now();
        let deadline = Instant::now() + Duration::from_secs(config.proxy_wait_seconds);
        let address = SocketAddr::from(([127,0,0,1],config.proxy_port));
        loop {
            if TcpStream::connect_timeout(&address,Duration::from_millis(500)).is_ok() { break; }
            if Instant::now() >= deadline { return Err("Clash proxy did not become ready".into()); }
            if last_report.elapsed() >= Duration::from_secs(3) { heartbeat(); last_report = Instant::now(); }
            thread::sleep(Duration::from_millis(250));
        }
        heartbeat();
        if !running()?.contains("chatgpt.exe") {
            command("explorer.exe").arg(CHATGPT).spawn()?;
            log(root,"Started ChatGPT");
        }
        let deadline = Instant::now() + Duration::from_secs(45);
        while !running()?.contains("chatgpt.exe") {
            if Instant::now() >= deadline { return Err("ChatGPT did not start".into()); }
            if last_report.elapsed() >= Duration::from_secs(3) { heartbeat(); last_report = Instant::now(); }
            thread::sleep(Duration::from_millis(250));
        }
        heartbeat();
        log(root,&format!("Clash and ChatGPT running; proxy {} ready",config.proxy_port));
        Ok(())
    }

    fn report(config: &Config, boot: &Boot) -> Result<Value> {
        let apps = running()?;
        let proxy = TcpStream::connect_timeout(&SocketAddr::from(([127,0,0,1],config.proxy_port)),Duration::from_millis(250)).is_ok();
        Ok(json!({"boot_id":boot.boot_id,"boot_time":boot.boot_time,
            "apps":{"clash":apps.contains("clash-verge.exe"),"proxy":proxy,"chatgpt":apps.contains("chatgpt.exe")}}))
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

    fn process_launch(client: &Client, config: &Config, root: &Path, boot: &Boot, launch: Launch) -> Result<()> {
        if !launch.valid(now()) { return Err("Invalid or expired launch request".into()); }
        let path = root.join("agent-state.json");
        let state: State = if path.exists() { serde_json::from_slice(&fs::read(&path)?)? } else { State::default() };
        if state.completed.as_deref() != Some(&launch.id) {
            launch_apps(config,root,&mut || {
                if let Ok(data) = report(config,boot) { let _ = post(client,config,"/api/agent/poll",&data,1); }
            })?;
            // Save before acknowledging, so a lost acknowledgement never relaunches apps.
            save_json(&path,&State { completed: Some(launch.id.clone()) })?;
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
        if std::env::args().any(|a|a == "--check-apps") { return launch_apps(&config,&root,&mut || {}); }
        // This direct connection must work before Clash starts or fixes the system proxy.
        let client = Client::builder().no_proxy().timeout(Duration::from_secs(10)).build()?;
        let boot = loop {
            match boot_identity() {
                Ok(boot) => break boot,
                Err(e) => { log(&root,&format!("Boot identity unavailable; no launch: {e}")); thread::sleep(Duration::from_secs(3)); }
            }
        };
        log(&root,&format!("Rust agent ready; boot {}; no automatic app launch",boot.boot_id));
        let mut failed = false;
        loop {
            let result: Result<()> = (|| {
                let value = post(&client,&config,"/api/agent/poll",&report(&config,&boot)?,10)?;
                let launch: Option<Launch> = serde_json::from_value(value.get("launch").ok_or("Missing launch field")?.clone())?;
                if let Some(launch) = launch { process_launch(&client,&config,&root,&boot,launch)?; }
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
