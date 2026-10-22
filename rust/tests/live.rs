#![cfg(windows)]
use reqwest::{blocking::Client, Method};
use serde_json::{json, Value};
use std::{error::Error, fs, net::UdpSocket, os::windows::process::CommandExt, path::Path, process::Command, time::Duration};

type Result<T> = std::result::Result<T,Box<dyn Error>>;

fn call(client: &Client, base: &str, method: Method, path: &str, auth: &str, body: &str, expected: u16) -> Result<String> {
    let response = client.request(method,format!("{base}{path}")).header("Authorization",auth)
        .header("User-Agent","Mozilla/5.0").header("Content-Type","application/json").body(body.to_owned()).send()?;
    assert_eq!(response.status().as_u16(),expected,"{path}");
    Ok(response.text()?)
}

#[test]
#[ignore = "Live check sends one wake packet; run only against the owner's installed services"]
fn public_api_and_same_boot_gate() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let config: Value = serde_json::from_slice(&fs::read(root.join("agent.json"))?)?;
    let client = Client::builder().no_proxy().timeout(Duration::from_secs(10)).build()?;
    let base = config["server"].as_str().ok_or("Missing server")?;
    let agent = format!("Bearer {}",config["key"].as_str().ok_or("Missing key")?);
    let wake_header = format!("Bearer {}",std::env::var("WAKE_TEST_KEY")?);
    let basic_header = std::env::var("WAKE_TEST_BASIC_AUTH")?;
    let wake = wake_header.as_str();
    let basic = basic_header.as_str();
    call(&client,base,Method::POST,"/api/wake","","{}",401)?;
    call(&client,base,Method::POST,"/api/wake",&agent,"{}",401)?;
    call(&client,base,Method::POST,"/api/agent/poll",wake,"{}",401)?;
    call(&client,base,Method::POST,"/api/agent/poll",&agent,"[]",400)?;
    call(&client,base,Method::POST,"/api/agent/poll",&agent,r#"{"boot_id":"x","boot_time":NaN}"#,400)?;
    call(&client,base,Method::POST,"/api/agent/ack",&agent,r#"{"boot_id":"x","id":"command"}"#,400)?;
    call(&client,base,Method::GET,"/api/wake",wake,"",404)?;
    for path in ["/.env","/.agent-key","/wake-tunnel.json"] { call(&client,base,Method::GET,path,basic,"",404)?; }
    let shell = call(&client,base,Method::GET,"/","","",200)?;
    assert!(shell.contains("id=\"wake-button\"") && shell.contains("/manifest.webmanifest"));
    let manifest: Value = serde_json::from_str(&call(&client,base,Method::GET,"/manifest.webmanifest","","",200)?)?;
    assert_eq!(manifest["display"],"standalone");
    call(&client,base,Method::GET,"/api/browser/status","","",401)?;
    let status: Value = serde_json::from_str(&call(&client,base,Method::GET,"/api/browser/status",basic,"",200)?)?;
    assert_eq!(status["ok"],true);
    assert!(status["pc_online"].is_boolean() && status["stage"].is_string());
    call(&client,base,Method::POST,"/api/browser/wake",basic,"{}",403)?;
    call(&client,base,Method::POST,"/wake",basic,"csrf=wrong",403)?;
    let script = "$e=Get-WinEvent -FilterHashtable @{LogName='System';ProviderName='Microsoft-Windows-Kernel-Boot';Id=27} -MaxEvents 1 -ErrorAction Stop; @{boot_id=('{0}|{1}' -f $e.RecordId,$e.TimeCreated.ToUniversalTime().Ticks);boot_time=([DateTimeOffset]$e.TimeCreated).ToUnixTimeMilliseconds()/1000.0}|ConvertTo-Json -Compress";
    let output = Command::new("powershell.exe").args(["-NoProfile","-Command",script])
        .env("PSModulePath",r"C:\Windows\System32\WindowsPowerShell\v1.0\Modules").creation_flags(0x08000000).output()?;
    assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
    let boot: Value = serde_json::from_slice(&output.stdout)?;
    let before: Value = serde_json::from_str(&call(&client,base,Method::POST,"/api/agent/poll",&agent,&boot.to_string(),200)?)?;
    assert!(before["launch"].is_null());
    let listener = UdpSocket::bind("0.0.0.0:9")?;
    listener.set_read_timeout(Some(Duration::from_secs(10)))?;
    let wake_result: Value = serde_json::from_str(&call(&client,base,Method::POST,"/api/wake",wake,"{}",200)?)?;
    assert_eq!(wake_result,json!({"ok":true,"message":"Wake packet sent."}));
    let mut packet = [0;512];
    let (length,sender) = listener.recv_from(&mut packet)?;
    assert_eq!(sender.ip().to_string(),"192.168.1.18");
    assert_eq!(length,102);
    assert_eq!(&packet[..6],&[255;6]);
    assert!(packet[6..102].chunks(6).all(|chunk|chunk == &packet[6..12]));
    let browser_result: Value = client.post(format!("{base}/api/browser/wake"))
        .header("Authorization",basic).header("User-Agent","Mozilla/5.0").header("X-Wake-Request","1")
        .send()?.error_for_status()?.json()?;
    assert_eq!(browser_result["ok"],true);
    let (length,sender) = listener.recv_from(&mut packet)?;
    assert_eq!(sender.ip().to_string(),"192.168.1.18");
    assert_eq!(length,102);
    assert_eq!(&packet[..6],&[255;6]);
    let after: Value = serde_json::from_str(&call(&client,base,Method::POST,"/api/agent/poll",&agent,&boot.to_string(),200)?)?;
    assert!(after["launch"].is_null());
    println!("PASS: Rust public API, UI, credential separation, malformed inputs, protected files, real wake packet and same-boot launch blocking");
    Ok(())
}
