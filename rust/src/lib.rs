use serde::{Deserialize, Serialize};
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
}

impl Queue {
    pub fn request(&mut self, id: String, now: f64) {
        if self.pending.as_ref().is_some_and(|p| p.expires_at > now) { return; }
        self.pending = Some(Pending { id, baseline: self.boot_id.clone(), created_at: now,
            expires_at: now + 600.0, target_boot: None });
    }

    pub fn poll(&mut self, boot: &Boot, now: f64) -> Option<Launch> {
        self.boot_id = Some(boot.boot_id.clone());
        if self.pending.as_ref().is_some_and(|p| p.expires_at <= now) { self.pending = None; }
        let pending = self.pending.as_mut()?;
        let baseline = pending.baseline.as_ref()?;
        // Five seconds tolerates small phone/PC clock differences.
        if baseline == &boot.boot_id || boot.boot_time < pending.created_at - 5.0 { return None; }
        pending.target_boot = Some(boot.boot_id.clone());
        Some(Launch { id: pending.id.clone(), expires_at: pending.expires_at })
    }

    pub fn acknowledge(&mut self, id: &str, boot_id: &str) {
        if self.pending.as_ref().is_some_and(|p| p.id == id && p.target_boot.as_deref() == Some(boot_id)) {
            self.completed = Some(id.to_owned());
            self.pending = None;
        }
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
        q.acknowledge(&launch.id, "wrong");
        assert!(q.pending.is_some());
        q.acknowledge(&launch.id, "new");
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
}
