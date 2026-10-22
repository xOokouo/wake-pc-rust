#![cfg(windows)]
use reqwest::{blocking::Client,Method};
use serde_json::Value;
use std::{error::Error,time::Duration};

#[test]
#[ignore = "Read-only live authorization checks; owner credentials required"]
fn public_authorization_without_power_actions() -> Result<(),Box<dyn Error>> {
    let client=Client::builder().no_proxy().timeout(Duration::from_secs(15)).build()?;
    let base="https://wake.ppapxd784.xyz";
    let auth=std::env::var("WAKE_TEST_BASIC_AUTH")?;
    for path in ["/api/wake","/api/browser/shutdown"] {
        assert_eq!(client.post(format!("{base}{path}")).header("User-Agent","Mozilla/5.0").send()?.status().as_u16(),401);
    }
    let status:Value=client.get(format!("{base}/api/browser/status")).header("User-Agent","Mozilla/5.0").header("Authorization",&auth).send()?.error_for_status()?.json()?;
    assert!(status["pc_online"].is_boolean());
    let token=status["action_token"].as_str().ok_or("Missing action token")?;
    for path in ["/api/browser/wake","/api/browser/shutdown"] {
        let response=client.request(Method::POST,format!("{base}{path}")).header("User-Agent","Mozilla/5.0")
            .header("Authorization",&auth).header("Origin","https://evil.example")
            .header("X-Wake-Request","1").header("X-Wake-Token",token).send()?;
        assert_eq!(response.status().as_u16(),403);
    }
    println!("PASS: deployed HTTPS authentication and cross-origin rejection; no power commands sent");
    Ok(())
}
