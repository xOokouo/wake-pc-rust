#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() { eprintln!("pc-agent runs on Windows"); }

#[cfg(windows)]
mod pc {
    use reqwest::blocking::Client;
    use serde::{Deserialize, Serialize};
    use serde_json::{json, Value};
    use std::{fs, io::{Write,BufRead,BufReader}, os::windows::process::CommandExt,
        path::{Path,PathBuf}, process::Command, sync::{Arc, atomic::{AtomicBool, AtomicU64, Ordering}}, thread, time::{Duration, Instant}};
    use wake_apps::{Boot, Launch, Reconnect, Shutdown, now, save_json};

    const CODEX: &str = r"C:\Users\ppap\AppData\Local\Programs\OpenAI\Codex\bin\codex.exe";
    const HOST_HOME: &str = r"C:\Users\ppap\.codex";
    type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

    #[derive(Deserialize)]
    struct Config { server: String, key: String, proxy_url: String,
        #[serde(default)] proxy_credentials_file: Option<String>, proxy_wait_seconds: u64, poll_seconds: u64 }

    fn proxy_endpoint(value: &str) -> Result<reqwest::Url> {
        let url = reqwest::Url::parse(value).map_err(|_| "Invalid HTTP proxy URL")?;
        if url.scheme() != "http" || url.host_str().is_none() || url.port_or_known_default().is_none()
            || url.path() != "/" || url.query().is_some() || url.fragment().is_some()
            || !url.username().is_empty() || url.password().is_some() {
            return Err("Proxy must be an HTTP endpoint; keep credentials in the protected credentials file".into());
        }
        Ok(url)
    }

    fn load_proxy(config: &Config, root: &Path) -> Result<String> {
        let mut url = proxy_endpoint(&config.proxy_url)?;
        if let Some(file) = &config.proxy_credentials_file {
            #[derive(Deserialize)] struct Credentials { username: String, password: String }
            let bytes = fs::read(root.join(file)).map_err(|_| "Cannot read protected proxy credentials")?;
            let credentials: Credentials = serde_json::from_slice(&bytes).map_err(|_| "Invalid proxy credentials file")?;
            if credentials.username.is_empty() || credentials.password.is_empty() { return Err("Missing proxy credentials".into()); }
            url.set_username(&credentials.username).map_err(|_| "Invalid proxy username")?;
            url.set_password(Some(&credentials.password)).map_err(|_| "Invalid proxy password")?;
        }
        Ok(url.to_string())
    }

    fn proxy_origin_reachable(status: reqwest::StatusCode) -> bool {
        // A TLS-verified origin challenge/auth gate proves CONNECT transport works.
        // Actual remote readiness still requires the connected relay and paired client.
        status.is_success() || matches!(status.as_u16(),401|403|405)
    }

    fn codex_command(proxy: &str) -> Command {
        let mut child = command(CODEX);
        child.env("CODEX_HOME", HOST_HOME);
        for name in ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy", "WS_PROXY", "WSS_PROXY"] {
            child.env(name, proxy);
        }
        child.env_remove("ALL_PROXY").env_remove("all_proxy")
            .env("NO_PROXY", "localhost,127.0.0.1,::1,192.168.1.18")
            .env("no_proxy", "localhost,127.0.0.1,::1,192.168.1.18");
        child
    }

    #[derive(Default, Serialize, Deserialize)]
    struct State { completed: Option<String>, #[serde(default)] boot_id: Option<String>, #[serde(default)] shutdown_id: Option<String>, #[serde(default)] reconnect_id: Option<String> }

    struct Remote { proxy_ready: Arc<AtomicBool>, requested: Arc<AtomicBool>, connected: Arc<AtomicBool>, paired: Arc<AtomicBool>, generation: Arc<AtomicU64> }

    impl Remote {
        fn reconnect(&self) {
            self.connected.store(false,Ordering::Relaxed);
            self.paired.store(false,Ordering::Relaxed);
            self.generation.fetch_add(1,Ordering::SeqCst);
            self.requested.store(true,Ordering::Relaxed);
        }
    }

    fn clients_paired(value: &Value) -> bool {
        value.get("data").and_then(Value::as_array).is_some_and(|clients| clients.iter().any(|client|client.get("clientId").and_then(Value::as_str).is_some_and(|id| !id.is_empty())))
    }

    fn inspect_pairing(environment: &str, proxy: &str) -> Result<bool> {
        let mut child=codex_command(proxy).args(["--no-daemon","app-server","--stdio"])
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn()?;
        let mut input=child.stdin.take().unwrap();
        let output=child.stdout.take().unwrap();
        let (sender,receiver)=std::sync::mpsc::channel();
        let reader=thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(std::result::Result::ok) {
                if let Ok(value)=serde_json::from_str::<Value>(&line) {if sender.send(value).is_err(){break;}}
            }
        });
        let result=(|| -> Result<bool> {
            writeln!(input,"{}",json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"wake_pairing_check","version":"1.0"},"capabilities":{"experimentalApi":true}}}))?;
            let deadline=Instant::now()+Duration::from_secs(12);
            loop {
                let value=receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
                if value.get("id")==Some(&json!(1)) {
                    if value.get("error").is_some(){return Err("Pairing check initialization failed".into());}
                    writeln!(input,"{}",json!({"method":"initialized"}))?;
                    writeln!(input,"{}",json!({"id":2,"method":"remoteControl/client/list","params":{"environmentId":environment,"limit":1}}))?;
                } else if value.get("id")==Some(&json!(2)) {
                    if value.get("error").is_some(){return Err("Cannot verify paired devices".into());}
                    return Ok(clients_paired(&value["result"]));
                }
            }
        })();
        let _=child.kill();let _=child.wait();let _=reader.join();
        result
    }

    fn remote_connected(bytes: &[u8]) -> bool {
        serde_json::from_slice::<Value>(bytes).is_ok_and(|v|v["status"] == "connected")
    }

    fn remote_monitor(root: &Path, proxy: String) -> Remote {
        let proxy_ready = Arc::new(AtomicBool::new(false));
        let health = proxy_ready.clone();
        let probe_proxy = proxy.clone();
        thread::spawn(move || {
            let probe = reqwest::Proxy::all(&probe_proxy).ok().and_then(|proxy|
                Client::builder().no_proxy().proxy(proxy).user_agent("Mozilla/5.0")
                    .timeout(Duration::from_secs(8)).build().ok());
            loop {
                let ready = probe.as_ref().is_some_and(|client|
                    client.head("https://chatgpt.com/").send().is_ok_and(|r| proxy_origin_reachable(r.status())));
                health.store(ready, Ordering::Relaxed);
                thread::sleep(Duration::from_secs(15));
            }
        });
        let requested = Arc::new(AtomicBool::new(false));
        let connected = Arc::new(AtomicBool::new(false));
        let paired = Arc::new(AtomicBool::new(false));
        let pair_state=paired.clone();
        let generation=Arc::new(AtomicU64::new(0));
        let host_generation=generation.clone();
        let (enabled, ready, directory) = (requested.clone(), connected.clone(), root.to_owned());
        thread::spawn(move || loop {
            if enabled.load(Ordering::Relaxed) {
                let active_generation=host_generation.load(Ordering::SeqCst);
                let stderr = fs::OpenOptions::new().create(true).append(true).open(directory.join("codex-host-error.log"));
                let stderr = match stderr {Ok(file)=>file,Err(_)=>{log(&directory,"Cannot open remote host error log");thread::sleep(Duration::from_secs(5));continue;}};
                let result = codex_command(&proxy).args(["remote-control","--no-daemon","--json"])
                    .current_dir(&directory).stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::piped()).stderr(stderr).spawn();
                match result {
                    Ok(mut child) => {
                        let output=child.stdout.take().unwrap();
                        let connected=ready.clone();
                        let paired=pair_state.clone();
                        let alive=Arc::new(AtomicBool::new(true));
                        let reader_alive=alive.clone();
                        let log_root=directory.clone();
                        let pair_proxy=proxy.clone();
                        let reader=thread::spawn(move || {
                            let mut checking=false;
                            for line in BufReader::new(output).lines().map_while(std::result::Result::ok) {
                                if serde_json::from_str::<Value>(&line).is_ok_and(|v|v.get("status").is_some()) {
                                    let online=remote_connected(line.as_bytes());
                                    if connected.swap(online,Ordering::Relaxed) != online {
                                        log(&log_root,if online {"Codex foreground remote relay connected"} else {"Codex remote relay disconnected"});
                                    }
                                    if !online {paired.store(false,Ordering::Relaxed);}
                                    if online && !checking {
                                        if let Some(environment)=serde_json::from_str::<Value>(&line).ok().and_then(|v|v["environmentId"].as_str().map(str::to_owned)) {
                                            checking=true;
                                            let (pair_flag,host_alive,relay,root)=(paired.clone(),reader_alive.clone(),connected.clone(),log_root.clone());
                                            let proxy=pair_proxy.clone();
                                            thread::spawn(move || {
                                                while host_alive.load(Ordering::Relaxed) {
                                                    let verified=relay.load(Ordering::Relaxed) && inspect_pairing(&environment,&proxy).unwrap_or(false);
                                                    if !host_alive.load(Ordering::Relaxed){break;}
                                                    if pair_flag.swap(verified,Ordering::Relaxed)!=verified {
                                                        log(&root,if verified {"Existing paired device verified for automatic host"}else{"Automatic host has no verified paired device"});
                                                    }
                                                    for _ in 0..30 {if !host_alive.load(Ordering::Relaxed){break;} thread::sleep(Duration::from_secs(1));}
                                                }
                                            });
                                        }
                                    }
                                }
                            }
                            reader_alive.store(false,Ordering::Relaxed);
                            paired.store(false,Ordering::Relaxed);
                            connected.store(false,Ordering::Relaxed);
                        });
                        let mut restarting=false;
                        loop {
                            if active_generation != host_generation.load(Ordering::SeqCst) {
                                restarting=true;
                                // The Child handle belongs only to this supervised host.
                                let _=child.kill(); let _=child.wait(); break;
                            }
                            match child.try_wait() {
                                Ok(Some(_))=>break,
                                Ok(None)=>thread::sleep(Duration::from_millis(250)),
                                Err(_)=>{let _=child.kill();let _=child.wait();break;}
                            }
                        }
                        alive.store(false,Ordering::Relaxed);
                        let _=reader.join();
                        ready.store(false,Ordering::Relaxed);
                        log(&directory,if restarting {"Restarting supervised CLI host after authenticated reconnect request"}else{"Codex remote host exited; restarting"});
                        if restarting {continue;}
                    },
                    Err(error)=>log(&directory,&format!("Cannot start Codex remote host: {error}")),
                }
                thread::sleep(Duration::from_secs(5));
            } else { thread::sleep(Duration::from_secs(1)); }
        });
        Remote { proxy_ready, requested, connected, paired, generation }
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

    fn shutdown_supported() -> bool {
        static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *SUPPORTED.get_or_init(|| command("C:\\Windows\\System32\\whoami.exe").arg("/priv").output()
            .is_ok_and(|o|o.status.success() && String::from_utf8_lossy(&o.stdout).contains("SeShutdownPrivilege")))
    }

    fn launch_apps(config: &Config, root: &Path, remote: &Remote, heartbeat: &mut dyn FnMut()) -> Result<()> {
        heartbeat();
        let mut last_report = Instant::now();
        let deadline = Instant::now() + Duration::from_secs(config.proxy_wait_seconds);
        while !remote.proxy_ready.load(Ordering::Relaxed) {
            if Instant::now() >= deadline { return Err("Configured HTTP proxy cannot reach ChatGPT".into()); }
            if last_report.elapsed() >= Duration::from_secs(3) { heartbeat(); last_report = Instant::now(); }
            thread::sleep(Duration::from_millis(250));
        }
        remote.requested.store(true,Ordering::Relaxed);
        let deadline = Instant::now() + Duration::from_secs(config.proxy_wait_seconds);
        while !remote.connected.load(Ordering::Relaxed) {
            if Instant::now() >= deadline { return Err("Codex remote relay did not connect".into()); }
            if last_report.elapsed() >= Duration::from_secs(3) { heartbeat(); last_report = Instant::now(); }
            thread::sleep(Duration::from_millis(250));
        }
        heartbeat();
        log(root,"Codex remote relay connected through configured HTTP proxy");
        Ok(())
    }

    fn report(_config: &Config, boot: &Boot, remote: &Remote) -> Result<Value> {
        let proxy = remote.proxy_ready.load(Ordering::Relaxed);
        Ok(json!({"boot_id":boot.boot_id,"boot_time":boot.boot_time,
            "shutdown_supported":shutdown_supported(),"reconnect_supported":true,
            "apps":{"clash":true,"proxy":proxy,"codex":remote.connected.load(Ordering::Relaxed),"paired":remote.paired.load(Ordering::Relaxed)}}))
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
            save_json(&path,&State { completed: Some(launch.id.clone()), boot_id: Some(boot.boot_id.clone()), shutdown_id: state.shutdown_id, reconnect_id: state.reconnect_id })?;
            log(root,&format!("Completed launch {}",launch.id));
        }
        post(client,config,"/api/agent/ack",&json!({"id":launch.id,"boot_id":boot.boot_id}),10)?;
        Ok(())
    }

    fn process_reconnect(client: &Client, config: &Config, root: &Path, boot: &Boot, remote: &Remote, reconnect: Reconnect) -> Result<()> {
        if !reconnect.valid(&boot.boot_id,now()) {return Err("Invalid or expired reconnect request".into());}
        let path=root.join("agent-state.json");
        let mut state: State=if path.exists(){serde_json::from_slice(&fs::read(&path)?)?}else{State::default()};
        if state.reconnect_id.as_deref()!=Some(&reconnect.id) {
            // Durable deduplication precedes the restart. A helper crash starts a fresh
            // host on the same boot, so a repeated command only waits for that host.
            state.reconnect_id=Some(reconnect.id.clone());
            state.boot_id=Some(boot.boot_id.clone());
            save_json(&path,&state)?;
            remote.reconnect();
            log(root,"Accepted authenticated, boot-bound CLI reconnect request");
        }
        launch_apps(config,root,remote,&mut || {
            if let Ok(data)=report(config,boot,remote){let _=post(client,config,"/api/agent/poll",&data,1);}
        })?;
        post(client,config,"/api/agent/reconnect-ack",&reconnect,10)?;
        Ok(())
    }

    pub fn run() -> Result<()> {
        let root: PathBuf = std::env::current_exe()?.parent().ok_or("No executable directory")?.into();
        let config: Config = serde_json::from_slice(&fs::read(root.join("agent.json"))?)?;
        if config.server != "https://wake.ppapxd784.xyz" || config.key.len() < 32
            || !(1..=30).contains(&config.poll_seconds) || !(5..=600).contains(&config.proxy_wait_seconds) {
            return Err("Invalid agent configuration".into());
        }
        let proxy = load_proxy(&config,&root)?;
        if std::env::args().any(|a| a == "--check-proxy") {
            let proxy = reqwest::Proxy::all(&proxy).map_err(|_| "Invalid proxy")?;
            let client = Client::builder().no_proxy().proxy(proxy).user_agent("Mozilla/5.0")
                .timeout(Duration::from_secs(15)).build()?;
            match client.head("https://chatgpt.com/").send() {
                Ok(response) => { println!("Proxy probe HTTP {}",response.status());
                    if !proxy_origin_reachable(response.status()) { return Err("Proxy probe could not reach the origin".into()); }
                }
                Err(error) => { eprintln!("Proxy probe failed: {}",error.without_url()); return Err("Proxy probe failed".into()); }
            }
            return Ok(());
        }
        let remote = remote_monitor(&root,proxy);
        // Control-plane traffic always bypasses all proxy environment settings.
        let client = Client::builder().no_proxy().timeout(Duration::from_secs(10)).build()?;
        let boot = loop {
            match boot_identity() {
                Ok(boot) => break boot,
                Err(e) => { log(&root,&format!("Boot identity unavailable; no launch: {e}")); thread::sleep(Duration::from_secs(3)); }
            }
        };
        if std::env::args().any(|a|a == "--check-apps") {
            launch_apps(&config,&root,&remote,&mut || {})?;
            save_json(&root.join("agent-state.json"),&State { completed: None, boot_id: Some(boot.boot_id), shutdown_id: None, reconnect_id: None })?;
            return Ok(());
        }
        log(&root,&format!("Rust agent ready; boot {}; no automatic app launch",boot.boot_id));
        let state_path = root.join("agent-state.json");
        if let Ok(bytes) = fs::read(&state_path) {
            let state: State = serde_json::from_slice(&bytes)?;
            if state.boot_id.as_deref() == Some(&boot.boot_id) {
                remote.requested.store(true,Ordering::Relaxed);
                if launch_apps(&config,&root,&remote,&mut || {}).is_err() {
                    log(&root,"Proxy or remote relay not ready; supervisor will keep retrying while heartbeats continue");
                }
            }
        }
        let mut failed = false;
        loop {
            let result: Result<()> = (|| {
                let value = post(&client,&config,"/api/agent/poll",&report(&config,&boot,&remote)?,10)?;
                let launch: Option<Launch> = serde_json::from_value(value.get("launch").ok_or("Missing launch field")?.clone())?;
                if let Some(shutdown) = value.get("shutdown").filter(|v| !v.is_null()) {
                    let shutdown: Shutdown = serde_json::from_value(shutdown.clone())?;
                    if !shutdown_supported() || !shutdown.valid(&boot.boot_id,now()) { return Err("Invalid or unsupported shutdown request".into()); }
                    let mut state: State = if state_path.exists() { serde_json::from_slice(&fs::read(&state_path)?)? } else { State::default() };
                    if state.shutdown_id.as_deref() != Some(&shutdown.id) {
                        post(&client,&config,"/api/agent/shutdown-ack",&shutdown,5)?;
                        state.shutdown_id = Some(shutdown.id);
                        state.boot_id = None;
                        save_json(&state_path,&state)?;
                        log(&root,"Executing authenticated, boot-bound shutdown request");
                        if !command("C:\\Windows\\System32\\shutdown.exe").args(["/s","/t","0"]).status()?.success() {
                            return Err("Windows refused shutdown; request will not be replayed".into());
                        }
                    }
                    return Ok(());
                }
                if let Some(reconnect)=value.get("reconnect").filter(|v|!v.is_null()) {
                    process_reconnect(&client,&config,&root,&boot,&remote,serde_json::from_value(reconnect.clone())?)?;
                } else if let Some(launch) = launch { process_launch(&client,&config,&root,&boot,&remote,launch)?; }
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
        use super::{remote_connected,clients_paired,proxy_endpoint,codex_command,proxy_origin_reachable};
        #[test]
        fn origin_challenge_is_not_proxy_authentication_failure() {
            for code in [200,401,403,405] { assert!(proxy_origin_reachable(reqwest::StatusCode::from_u16(code).unwrap())); }
            for code in [407,429,500,502,503] { assert!(!proxy_origin_reachable(reqwest::StatusCode::from_u16(code).unwrap())); }
        }
        #[test]
        fn proxy_endpoint_rejects_credentials_and_unexpected_protocols() {
            assert!(proxy_endpoint("http://192.0.2.1:8080").is_ok());
            for value in ["socks5://192.0.2.1:1080","http://user:secret@192.0.2.1:8080","http://192.0.2.1/path","http://192.0.2.1/?secret=1"] {
                assert!(proxy_endpoint(value).is_err());
            }
        }
        #[test]
        fn proxy_is_scoped_to_codex_child_and_local_traffic_bypasses_it() {
            let child=codex_command("http://example.invalid:8080");
            let env:std::collections::HashMap<_,_>=child.get_envs().collect();
            assert_eq!(env.get(std::ffi::OsStr::new("HTTPS_PROXY")).unwrap().unwrap(),"http://example.invalid:8080");
            assert!(env.get(std::ffi::OsStr::new("ALL_PROXY")).unwrap().is_none());
            assert!(env.get(std::ffi::OsStr::new("NO_PROXY")).unwrap().unwrap().to_string_lossy().contains("192.168.1.18"));
        }
        #[test]
        fn daemon_running_is_not_remote_connected() {
            assert!(!remote_connected(br#"{"status":"running"}"#));
            assert!(!remote_connected(br#"{"status":"connecting","timedOut":true}"#));
            assert!(!remote_connected(br#"{"status":"errored"}"#));
            assert!(!remote_connected(b"not json"));
            assert!(remote_connected(br#"{"status":"connected","daemon":{"status":"running"}}"#));
        }
        #[test]
        fn readiness_needs_a_verified_paired_client() {
            assert!(!clients_paired(&serde_json::json!({"data":[]})));
            assert!(!clients_paired(&serde_json::json!({"status":"connected"})));
            assert!(!clients_paired(&serde_json::json!({"data":[{}]})));
            assert!(clients_paired(&serde_json::json!({"data":[{"clientId":"known-device"}]})));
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
