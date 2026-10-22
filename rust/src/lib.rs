use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{fs, io, path::Path, time::{SystemTime, UNIX_EPOCH}};

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64()
}

pub fn save_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let temporary = path.with_extension("tmp");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)] {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    serde_json::to_writer(&mut file, value)?;
    file.sync_all()?;
    drop(file);
    fs::rename(temporary, path)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Boot {
    pub boot_id: String,
    pub boot_time: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Apps {
    pub clash: bool,
    pub proxy: bool,
    #[serde(default)]
    pub codex: bool,
}

impl Apps {
    pub fn ready(&self) -> bool { self.clash && self.proxy && self.codex }
}

impl Boot {
    pub fn valid(&self, now: f64) -> bool {
        !self.boot_id.is_empty() && self.boot_id.len() <= 256
            && self.boot_time.is_finite() && self.boot_time > 0.0 && self.boot_time <= now + 60.0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Launch {
    pub id: String,
    pub expires_at: f64,
}

impl Launch {
    pub fn valid(&self, now: f64) -> bool {
        self.id.len() == 32 && self.id.bytes().all(|b| b.is_ascii_hexdigit())
            && self.expires_at.is_finite() && now < self.expires_at && self.expires_at <= now + 660.0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pending {
    pub id: String,
    pub baseline: Option<String>,
    pub created_at: f64,
    pub expires_at: f64,
    pub target_boot: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Queue {
    pub boot_id: Option<String>,
    pub pending: Option<Pending>,
    pub completed: Option<String>,
    #[serde(default)]
    pub completed_at: Option<f64>,
    #[serde(default)]
    pub expired: Option<String>,
}

impl Queue {
    pub fn request(&mut self, id: String, now: f64) {
        if self.pending.as_ref().is_some_and(|p| p.expires_at > now) { return; }
        self.expired = None;
        self.pending = Some(Pending { id, baseline: self.boot_id.clone(), created_at: now,
            expires_at: now + 600.0, target_boot: None });
    }

    pub fn poll(&mut self, boot: &Boot, now: f64) -> Option<Launch> {
        self.boot_id = Some(boot.boot_id.clone());
        if self.pending.as_ref().is_some_and(|p| p.expires_at <= now) {
            self.expired = self.pending.take().map(|p|p.id);
        }
        let pending = self.pending.as_mut()?;
        let baseline = pending.baseline.as_ref()?;
        // Five seconds tolerates small phone/PC clock differences.
        if baseline == &boot.boot_id || boot.boot_time < pending.created_at - 5.0 { return None; }
        pending.target_boot = Some(boot.boot_id.clone());
        Some(Launch { id: pending.id.clone(), expires_at: pending.expires_at })
    }

    pub fn acknowledge(&mut self, id: &str, boot_id: &str, now: f64) {
        if self.pending.as_ref().is_some_and(|p| p.id == id && p.target_boot.as_deref() == Some(boot_id)) {
            self.completed = Some(id.to_owned());
            self.completed_at = Some(now);
            self.pending = None;
        }
    }

    pub fn status(&self, last_seen: Option<f64>, apps: &Apps, time: f64) -> Value {
        let online = last_seen.is_some_and(|seen|time >= seen - 5.0 && time - seen <= 12.0);
        let stage = if let Some(pending) = &self.pending {
            if pending.expires_at <= time { "expired" }
            else if !online || pending.target_boot.as_ref() != self.boot_id.as_ref() { "waiting_for_boot" }
            else if !apps.clash { "starting_clash" }
            else if !apps.proxy { "waiting_for_proxy" }
            else if !apps.codex { "starting_codex" }
            else { "confirming" }
        } else if self.expired.is_some() { "expired" }
        else if online && self.completed.is_some() && apps.ready() { "ready" }
        else if online { "online" } else { "offline" };
        json!({"ok":true,"pc_online":online,"stage":stage,"last_seen":last_seen,
            "request_id":self.pending.as_ref().map(|p|p.id.clone()).or_else(||self.expired.clone()).or_else(||self.completed.clone()),
            "expires_at":self.pending.as_ref().map(|p|p.expires_at),"apps":apps,
            "last_completed_at":self.completed_at})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn boot(id: &str, time: f64) -> Boot { Boot { boot_id: id.into(), boot_time: time } }
    #[test]
    fn queued_new_boot_only_and_one_time() {
        let mut q = Queue::default();
        assert!(q.poll(&boot("normal", 900.0), 1000.0).is_none());
        q.request("a".repeat(32), 1000.0);
        q.request("b".repeat(32), 1001.0);
        assert_eq!(q.pending.as_ref().unwrap().id, "a".repeat(32));
        assert!(q.poll(&boot("normal", 900.0), 1002.0).is_none());
        assert!(q.poll(&boot("already-started", 950.0), 1002.0).is_none());
        let launch = q.poll(&boot("new", 1001.0), 1003.0).unwrap();
        let encoded = serde_json::to_string(&q).unwrap();
        let mut q: Queue = serde_json::from_str(&encoded).unwrap();
        assert!(q.poll(&boot("new", 1001.0), 1004.0).is_some());
        q.acknowledge(&launch.id, "wrong",1004.0);
        assert!(q.pending.is_some());
        q.acknowledge(&launch.id, "new",1004.0);
        assert!(q.poll(&boot("new", 1001.0), 1005.0).is_none());
        assert!(q.poll(&boot("normal-later", 1100.0), 1101.0).is_none());
    }
    #[test]
    fn expired_and_unknown_baseline_fail_closed() {
        let mut q = Queue::default();
        q.request("a".repeat(32), 1000.0);
        assert!(q.poll(&boot("unknown", 1001.0), 1002.0).is_none());
        assert!(q.poll(&boot("expired", 1601.0), 1601.0).is_none());
        assert!(q.pending.is_none());
    }
    #[test]
    fn input_validation() {
        assert!(!boot("", 1000.0).valid(1000.0));
        assert!(!boot("future", 2000.0).valid(1000.0));
        assert!(!boot("nan", f64::NAN).valid(1000.0));
        assert!(Launch { id: "a".repeat(32), expires_at: 1100.0 }.valid(1000.0));
        assert!(!Launch { id: "command.exe".into(), expires_at: 1100.0 }.valid(1000.0));
        assert!(!Launch { id: "a".repeat(32), expires_at: 999.0 }.valid(1000.0));
    }
    #[test]
    fn state_replacement_survives_reload() {
        let directory = std::env::temp_dir().join(format!("wake-state-{}-{}",std::process::id(),SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("state.json");
        let mut q = Queue::default();
        q.poll(&boot("old",900.0),1000.0);
        save_json(&path,&q).unwrap();
        q.request("a".repeat(32),1000.0);
        save_json(&path,&q).unwrap();
        let mut loaded: Queue = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(loaded.poll(&boot("new",1001.0),1002.0).is_some());
        fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn progress_is_not_confused_with_old_completion_or_stale_heartbeat() {
        let mut q = Queue::default();
        let mut apps = Apps::default();
        assert_eq!(q.status(None,&apps,1000.0)["stage"],"offline");
        q.poll(&boot("old",900.0),1000.0);
        q.completed = Some("previous".into());
        q.request("a".repeat(32),1000.0);
        assert_eq!(q.status(Some(1000.0),&apps,1001.0)["stage"],"waiting_for_boot");
        q.poll(&boot("new",1001.0),1002.0);
        assert_eq!(q.status(Some(1002.0),&apps,1002.0)["stage"],"starting_clash");
        apps.clash = true;
        assert_eq!(q.status(Some(1002.0),&apps,1002.0)["stage"],"waiting_for_proxy");
        apps.proxy = true;
        assert_eq!(q.status(Some(1002.0),&apps,1002.0)["stage"],"starting_codex");
        apps.codex = true;
        assert_eq!(q.status(Some(1002.0),&apps,1002.0)["stage"],"confirming");
        q.acknowledge(&"a".repeat(32),"new",1003.0);
        assert_eq!(q.status(Some(1002.0),&apps,1003.0)["stage"],"ready");
        assert_eq!(q.status(Some(1002.0),&apps,1020.0)["stage"],"offline");
        q.request("b".repeat(32),1100.0);
        assert_eq!(q.status(Some(1701.0),&apps,1701.0)["stage"],"expired");
    }
}
