use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{fs, io, path::Path, time::{SystemTime, UNIX_EPOCH}};

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64()
}

pub fn browser_action_allowed(origin: Option<&str>, site: Option<&str>, header: Option<&str>, token: Option<&str>, expected: &str) -> bool {
    header == Some("1") && token == Some(expected)
        && origin.is_none_or(|v| v == "https://wake.ppapxd784.xyz")
        && site.is_none_or(|v| matches!(v,"same-origin"|"none"))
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
    #[serde(default)]
    pub paired: bool,
}

impl Apps {
    pub fn ready(&self) -> bool { self.clash && self.proxy && self.codex && self.paired }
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
    #[serde(default)]
    pub allow_current_boot: bool,
    #[serde(default)]
    pub allow_resume: bool,
    #[serde(default)]
    pub wake_attempts: u32,
    #[serde(default)]
    pub last_wake_attempt: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shutdown {
    pub id: String,
    pub boot_id: String,
    pub expires_at: f64,
    #[serde(default)]
    pub acknowledged: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reconnect {
    pub id: String,
    pub boot_id: String,
    pub expires_at: f64,
    #[serde(default)]
    pub acknowledged: bool,
}

impl Reconnect {
    pub fn valid(&self, boot: &str, time: f64) -> bool {
        !self.acknowledged && self.boot_id == boot && self.id.len() == 32 && self.id.bytes().all(|b| b.is_ascii_hexdigit())
            && self.expires_at.is_finite() && time < self.expires_at && self.expires_at <= time + 660.0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEvent {
    pub id: String,
    #[serde(rename = "type")]
    pub event_type: String,
    pub at: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub boot_id: Option<String>,
}

impl Shutdown {
    pub fn valid(&self, boot: &str, time: f64) -> bool {
        !self.acknowledged && self.boot_id == boot && self.id.len() == 32 && self.id.bytes().all(|b| b.is_ascii_hexdigit())
            && self.expires_at.is_finite() && time < self.expires_at && self.expires_at <= time + 120.0
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Queue {
    pub boot_id: Option<String>,
    #[serde(default)]
    pub boot_time: Option<f64>,
    pub pending: Option<Pending>,
    pub completed: Option<String>,
    #[serde(default)]
    pub completed_at: Option<f64>,
    #[serde(default)]
    pub expired: Option<String>,
    #[serde(default)]
    pub shutdown: Option<Shutdown>,
    #[serde(default)]
    pub reconnect: Option<Reconnect>,
    #[serde(default)]
    pub history: Vec<HistoryEvent>,
    #[serde(default)]
    pub last_successful_wake_at: Option<f64>,
    #[serde(default)]
    pub codex_ready_boot: Option<String>,
}

impl Queue {
    pub fn add_event(&mut self, kind: &str, time: f64, boot_id: Option<String>) {
        let sequence = self.history.last().and_then(|event| event.id.rsplit_once('-')
            .and_then(|(_, n)| n.parse::<u64>().ok())).unwrap_or(0) + 1;
        self.history.push(HistoryEvent { id: format!("{:.3}-{sequence}", time), event_type: kind.to_owned(), at: time, boot_id });
        if self.history.len() > 20 { self.history.drain(..self.history.len() - 20); }
    }

    pub fn request(&mut self, id: String, now: f64) {
        if self.pending.as_ref().is_some_and(|p| p.expires_at > now) { return; }
        self.expired = None;
        self.pending = Some(Pending { id, baseline: self.boot_id.clone(), created_at: now,
            expires_at: now + 600.0, target_boot: None, allow_current_boot: false, allow_resume: false, wake_attempts: 0, last_wake_attempt: None });
    }

    pub fn shutting_down_current_boot(&self) -> bool {
        self.shutdown.as_ref().is_some_and(|s| self.boot_id.as_deref() == Some(s.boot_id.as_str()))
    }

    pub fn request_access(&mut self, id: String, time: f64, online: bool) {
        // Repeated taps preserve the original expiry, boot gate and retry schedule.
        if self.pending.as_ref().is_some_and(|p| p.expires_at > time) { return; }
        if online && !self.shutting_down_current_boot() { self.start_online(id, time); }
        else {
            let allow_resume = !self.shutting_down_current_boot();
            self.request(id, time);
            self.pending.as_mut().unwrap().allow_resume = allow_resume;
        }
    }

    pub fn awaiting_boot(&self, time: f64) -> bool {
        self.pending.as_ref().is_some_and(|p| !p.allow_current_boot && p.target_boot.is_none() && time < p.expires_at)
    }

    pub fn wake_retry_due(&self, time: f64) -> bool {
        self.awaiting_boot(time) && self.pending.as_ref().is_some_and(|p|
            time >= p.created_at && p.last_wake_attempt.is_none_or(|last| time - last >= 5.0))
    }

    pub fn mark_wake_attempt(&mut self, time: f64) {
        if self.wake_retry_due(time) {
            let pending = self.pending.as_mut().unwrap();
            pending.wake_attempts += 1;
            pending.last_wake_attempt = Some(time);
        }
    }

    pub fn start_online(&mut self, id: String, time: f64) -> bool {
        if self.boot_id.is_none() { return false; }
        self.pending = None;
        self.request(id,time);
        let pending = self.pending.as_mut().unwrap();
        pending.allow_current_boot = true;
        pending.target_boot = self.boot_id.clone();
        self.shutdown = None;
        true
    }

    pub fn reconcile_heartbeat(&mut self, boot: &Boot, apps: &Apps, time: f64) {
        // Discard commands that cannot execute on this boot. An acknowledged
        // shutdown remains a tombstone until the next boot, preserving queued wake.
        if self.shutdown.as_ref().is_some_and(|s|
            s.boot_id != boot.boot_id || (!s.acknowledged && time >= s.expires_at)) {
            self.shutdown = None;
        }
        if self.reconnect.as_ref().is_some_and(|r|
            r.boot_id != boot.boot_id || time >= r.expires_at) {
            self.reconnect = None;
        }
        let shutting_down = self.shutdown.as_ref().is_some_and(|s| s.boot_id == boot.boot_id);
        let reconnecting = self.reconnect.as_ref().is_some_and(|r| r.valid(&boot.boot_id, time));
        if !apps.ready() || shutting_down || reconnecting { return; }
        // Only finish an access request already issued to this exact boot.
        // Never complete a request still waiting for its qualifying next boot.
        if let Some(id) = self.pending.as_ref().filter(|p|
            p.target_boot.as_deref() == Some(boot.boot_id.as_str()) && time < p.expires_at)
            .map(|p| p.id.clone()) {
            self.acknowledge(&id, &boot.boot_id, time);
        }
        if self.pending.is_none() { self.expired = None; }
    }

    pub fn poll(&mut self, boot: &Boot, now: f64) -> Option<Launch> {
        self.boot_id = Some(boot.boot_id.clone());
        self.boot_time = Some(boot.boot_time);
        if self.reconnect.as_ref().is_some_and(|r| r.boot_id != boot.boot_id) { self.reconnect = None; }
        if self.shutdown.as_ref().is_some_and(|s| s.boot_id != boot.boot_id) { self.shutdown = None; }
        if self.pending.as_ref().is_some_and(|p| p.expires_at <= now) {
            self.expired = self.pending.take().map(|p|p.id);
        }
        let pending = self.pending.as_ref()?;
        let baseline = pending.baseline.as_ref()?;
        // Five seconds tolerates small phone/PC clock differences.
        if pending.allow_current_boot {
            if baseline != &boot.boot_id { self.pending = None; return None; }
        } else if baseline == &boot.boot_id {
            if !pending.allow_resume { return None; }
        } else if boot.boot_time < pending.created_at - 5.0 { return None; }
        let record_success = pending.target_boot.is_none() && !pending.allow_current_boot && baseline != &boot.boot_id;
        let launch = Launch { id: pending.id.clone(), expires_at: pending.expires_at };
        self.pending.as_mut().unwrap().target_boot = Some(boot.boot_id.clone());
        if record_success {
            self.last_successful_wake_at = Some(now);
            self.add_event("wake_succeeded", now, Some(boot.boot_id.clone()));
        }
        Some(launch)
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
        let uptime = if online { self.boot_time.filter(|boot_time| boot_time.is_finite() && *boot_time <= time + 60.0)
            .map(|boot_time| (time - boot_time).max(0.0)) } else { None };
        let stage = if self.awaiting_boot(time) && self.shutting_down_current_boot() && online {
            "waiting_for_shutdown"
        } else if self.awaiting_boot(time) {
            "waiting_for_boot"
        } else if self.shutdown.as_ref().is_some_and(|s| time < s.expires_at && self.boot_id.as_deref() == Some(&s.boot_id)) {
            if online { "shutting_down" } else { "offline" }
        } else if online && self.reconnect.as_ref().is_some_and(|r| !r.acknowledged && r.valid(self.boot_id.as_deref().unwrap_or(""), time)) {
            "reconnecting_codex"
        } else if let Some(pending) = &self.pending {
            if pending.expires_at <= time { "expired" }
            else if !online || pending.target_boot.as_ref() != self.boot_id.as_ref() { "waiting_for_boot" }
            else if !apps.clash { "starting_mihomo" }
            else if !apps.proxy { "waiting_for_proxy" }
            else if !apps.codex { "starting_codex" }
            else if !apps.paired { "pairing_required" }
            else { "confirming" }
        } else if self.expired.is_some() && !online { "expired" }
        else if online && apps.codex && !apps.paired { "pairing_required" }
        else if online && apps.ready() { "ready" }
        else if online { "online" } else { "offline" };
        json!({"ok":true,"pc_online":online,"stage":stage,"last_seen":last_seen,
            "request_id":self.pending.as_ref().map(|p|p.id.clone()).or_else(||self.expired.clone()).or_else(||self.completed.clone()),
            "expires_at":self.pending.as_ref().map(|p|p.expires_at),"apps":apps,
            "last_completed_at":self.completed_at,"pc_uptime_seconds":uptime,
            "last_successful_wake_at":self.last_successful_wake_at,"history":self.history,
            "wake_retry":if self.awaiting_boot(time) {self.pending.as_ref().map(|p|json!({
                "attempts":p.wake_attempts,"interval_seconds":5,"until":p.expires_at,
                "next_attempt_at":p.last_wake_attempt.map(|last|last+5.0).unwrap_or(time)
            }))} else {None}})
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
        assert_eq!(q.status(Some(1002.0),&apps,1002.0)["stage"],"starting_mihomo");
        apps.clash = true;
        assert_eq!(q.status(Some(1002.0),&apps,1002.0)["stage"],"waiting_for_proxy");
        apps.proxy = true;
        assert_eq!(q.status(Some(1002.0),&apps,1002.0)["stage"],"starting_codex");
        apps.codex = true;
        assert_eq!(q.status(Some(1002.0),&apps,1002.0)["stage"],"pairing_required");
        apps.paired = true;
        assert_eq!(q.status(Some(1002.0),&apps,1002.0)["stage"],"confirming");
        q.acknowledge(&"a".repeat(32),"new",1003.0);
        assert_eq!(q.status(Some(1002.0),&apps,1003.0)["stage"],"ready");
        assert_eq!(q.status(Some(1002.0),&apps,1020.0)["stage"],"offline");
        q.request("b".repeat(32),1100.0);
        assert_eq!(q.status(Some(1701.0),&apps,1701.0)["stage"],"expired");
    }

    #[test]
    fn online_start_uses_current_boot_and_cannot_cross_reboot() {
        let mut q = Queue::default();
        assert!(!q.start_online("a".repeat(32),1000.0));
        q.poll(&boot("current",900.0),1000.0);
        assert!(q.start_online("a".repeat(32),1001.0));
        assert!(q.poll(&boot("current",900.0),1002.0).is_some());
        let mut q: Queue = serde_json::from_slice(&serde_json::to_vec(&q).unwrap()).unwrap();
        assert!(q.poll(&boot("next",1003.0),1004.0).is_none());
        assert!(q.pending.is_none());
    }

    #[test]
    fn shutdown_is_short_lived_boot_bound_and_not_replayable() {
        let mut s = Shutdown {id:"a".repeat(32),boot_id:"current".into(),expires_at:1060.0,acknowledged:false};
        assert!(s.valid("current",1000.0));
        assert!(!s.valid("next",1000.0));
        assert!(!s.valid("current",1060.0));
        assert!(!s.valid("current",900.0));
        s.acknowledged=true;
        assert!(!s.valid("current",1000.0));
        s.acknowledged=false; s.id="shutdown.exe /f".into();
        assert!(!s.valid("current",1000.0));
    }

    #[test]
    fn wake_history_distinguishes_online_start_and_records_new_boot_once() {
        let mut q = Queue::default();
        q.poll(&boot("online", 900.0), 1000.0);
        assert!(q.start_online("a".repeat(32), 1001.0));
        q.poll(&boot("online", 900.0), 1002.0);
        assert_eq!(q.last_successful_wake_at, None, "starting apps on an already-running PC is not a successful wake");
        q.acknowledge(&"a".repeat(32), "online", 1003.0);
        q.request("b".repeat(32), 1010.0);
        q.poll(&boot("next", 1011.0), 1012.0);
        q.poll(&boot("next", 1011.0), 1015.0);
        assert_eq!(q.last_successful_wake_at, Some(1012.0));
        assert_eq!(q.history.iter().filter(|event| event.event_type == "wake_succeeded").count(), 1);
    }

    #[test]
    fn history_is_bounded_and_uptime_requires_a_fresh_heartbeat() {
        let mut q = Queue::default();
        q.poll(&boot("pc", 900.0), 1000.0);
        for i in 0..25 { q.add_event("test", 1000.0 + i as f64, None); }
        assert_eq!(q.history.len(), 20);
        let fresh = q.status(Some(1024.0), &Apps::default(), 1025.0);
        assert_eq!(fresh["pc_uptime_seconds"], 125.0);
        let stale = q.status(Some(1000.0), &Apps::default(), 1025.0);
        assert!(stale["pc_uptime_seconds"].is_null());
    }

    #[test]
    fn reconnect_command_is_boot_bound_and_expires() {
        let command = Reconnect { id: "a".repeat(32), boot_id: "pc".into(), expires_at: 1060.0, acknowledged: false };
        assert!(command.valid("pc", 1000.0));
        assert!(!command.valid("other", 1000.0));
        assert!(!command.valid("pc", 1060.0));
        assert!(!Reconnect { acknowledged: true, ..command.clone() }.valid("pc",1000.0));
    }

    #[test]
    fn browser_actions_require_private_token_and_same_origin() {
        let allowed=|origin,site,header,token|browser_action_allowed(origin,site,header,token,"private-token");
        assert!(allowed(Some("https://wake.ppapxd784.xyz"),Some("same-origin"),Some("1"),Some("private-token")));
        assert!(!allowed(Some("https://evil.example"),Some("cross-site"),Some("1"),Some("private-token")));
        assert!(!allowed(Some("null"),None,Some("1"),Some("private-token")));
        assert!(!allowed(None,Some("cross-site"),Some("1"),Some("private-token")));
        assert!(!allowed(None,None,Some("1"),Some("wrong")));
        assert!(!allowed(None,None,None,Some("private-token")));
    }

    #[test]
    fn wake_during_shutdown_waits_for_new_boot_and_keeps_retrying() {
        let mut q = Queue::default();
        q.poll(&boot("old", 900.0), 1000.0);
        q.shutdown = Some(Shutdown { id:"c".repeat(32), boot_id:"old".into(), expires_at:1060.0, acknowledged:false });
        q.request_access("a".repeat(32), 1001.0, true);
        assert!(q.shutdown.is_some(), "Queuing wake must not cancel shutdown");
        assert_eq!(q.status(Some(1000.0), &Apps::default(), 1001.0)["stage"], "waiting_for_shutdown");
        assert!(q.wake_retry_due(1001.0));
        q.mark_wake_attempt(1001.0);
        assert!(!q.wake_retry_due(1005.9));
        assert!(q.wake_retry_due(1006.0));
        q.mark_wake_attempt(1006.0);
        q.request_access("b".repeat(32), 1007.0, true);
        assert_eq!(q.pending.as_ref().unwrap().id, "a".repeat(32));
        assert_eq!(q.pending.as_ref().unwrap().expires_at, 1601.0);
        assert_eq!(q.pending.as_ref().unwrap().wake_attempts, 2);
        assert!(q.poll(&boot("old", 900.0), 1008.0).is_none());
        assert!(q.wake_retry_due(1011.0), "Old heartbeat must not stop retries");
        let mut q: Queue = serde_json::from_slice(&serde_json::to_vec(&q).unwrap()).unwrap();
        assert!(!q.wake_retry_due(1010.0), "Restart preserves the retry schedule");
        assert_eq!(q.status(Some(1008.0), &Apps::default(), 1025.0)["stage"], "waiting_for_boot");
        assert!(q.poll(&boot("new", 1026.0), 1027.0).is_some());
        assert!(!q.wake_retry_due(1030.0), "Qualifying new boot stops packets");
        assert!(q.shutdown.is_none());
    }

    #[test]
    fn heartbeat_finishes_issued_request_when_launch_ack_was_lost() {
        let mut q = Queue::default();
        let current = boot("current",900.0);
        let ready = Apps { clash:true, proxy:true, codex:true, paired:true };
        q.poll(&current,1000.0);
        q.request_access("a".repeat(32),1001.0,true);
        q.poll(&current,1002.0).unwrap();
        let mut q: Queue = serde_json::from_slice(&serde_json::to_vec(&q).unwrap()).unwrap();
        q.reconcile_heartbeat(&current,&Apps::default(),1003.0);
        assert!(q.pending.is_some(), "Unready host cannot complete a launch");
        q.reconcile_heartbeat(&current,&ready,1004.0);
        assert!(q.poll(&current,1004.0).is_none());
        assert_eq!(q.completed.as_deref(),Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"));
        assert_eq!(q.status(Some(1004.0),&ready,1004.0)["stage"],"ready");
        q.expired=Some("stale".into());
        q.reconcile_heartbeat(&current,&ready,1005.0);
        assert!(q.expired.is_none());
    }

    #[test]
    fn heartbeat_cannot_cancel_acknowledged_shutdown_or_new_boot_gate() {
        let mut q = Queue::default();
        let current = boot("current",900.0);
        let ready = Apps { clash:true, proxy:true, codex:true, paired:true };
        q.poll(&current,1000.0);
        q.shutdown=Some(Shutdown { id:"c".repeat(32),boot_id:"current".into(),expires_at:1010.0,acknowledged:true });
        q.request_access("a".repeat(32),1001.0,true);
        q.reconcile_heartbeat(&current,&ready,1020.0);
        assert!(q.poll(&current,1020.0).is_none());
        assert!(q.shutdown.is_some());
        assert!(q.awaiting_boot(1020.0));
        let next=boot("next",1021.0);
        q.reconcile_heartbeat(&next,&ready,1022.0);
        assert!(q.shutdown.is_none());
        assert!(q.pending.is_some(), "A new boot must first receive its launch");
        assert!(q.poll(&next,1022.0).is_some());
        q.reconcile_heartbeat(&next,&ready,1023.0);
        assert!(q.pending.is_none());
    }

    #[test]
    fn heartbeat_cleans_expired_commands_but_preserves_live_reconnect() {
        let mut q=Queue::default();
        let current=boot("current",900.0);
        let ready=Apps { clash:true,proxy:true,codex:true,paired:true };
        q.poll(&current,1000.0);
        q.start_online("a".repeat(32),1001.0);
        q.reconnect=Some(Reconnect { id:"b".repeat(32),boot_id:"current".into(),expires_at:1010.0,acknowledged:false });
        q.reconcile_heartbeat(&current,&ready,1002.0);
        assert!(q.pending.is_some());
        assert!(q.reconnect.is_some());
        q.shutdown=Some(Shutdown { id:"c".repeat(32),boot_id:"current".into(),expires_at:1005.0,acknowledged:false });
        q.reconcile_heartbeat(&current,&ready,1011.0);
        assert!(q.reconnect.is_none());
        assert!(q.shutdown.is_none());
        assert!(q.pending.is_none());
    }

    #[test]
    fn offline_access_accepts_same_boot_after_heartbeat_gap_and_reload() {
        let mut q = Queue::default();
        q.poll(&boot("current", 900.0), 1000.0);
        q.request_access("a".repeat(32), 1020.0, false);
        assert!(q.wake_retry_due(1020.0));
        let mut q: Queue = serde_json::from_slice(&serde_json::to_vec(&q).unwrap()).unwrap();
        let launch = q.poll(&boot("current", 900.0), 1021.0).unwrap();
        assert!(!q.wake_retry_due(1021.0));
        assert_eq!(q.last_successful_wake_at, None);
        q.acknowledge(&launch.id, "current", 1022.0);
        let apps = Apps { clash:true, proxy:true, codex:true, paired:true };
        assert_eq!(q.status(Some(1022.0), &apps, 1022.0)["stage"], "ready");
    }

    #[test]
    fn offline_access_after_shutdown_still_requires_a_new_boot() {
        let mut q = Queue::default();
        q.poll(&boot("current", 900.0), 1000.0);
        q.shutdown = Some(Shutdown { id:"c".repeat(32), boot_id:"current".into(), expires_at:1010.0, acknowledged:true });
        q.request_access("a".repeat(32), 1020.0, false);
        assert!(q.poll(&boot("current",900.0),1021.0).is_none());
        assert!(q.wake_retry_due(1021.0));
        assert!(q.poll(&boot("next",1022.0),1023.0).is_some());
    }

    #[test]
    fn expired_request_does_not_hide_a_healthy_online_host() {
        let mut q = Queue::default();
        q.poll(&boot("current",900.0),1000.0);
        q.expired = Some("old-request".into());
        let apps = Apps { clash:true, proxy:true, codex:true, paired:true };
        assert_eq!(q.status(Some(1000.0),&apps,1001.0)["stage"],"ready");
        assert_eq!(q.status(Some(1000.0),&apps,1020.0)["stage"],"expired");
    }

    #[test]
    fn wake_retries_expire_and_online_access_never_sends_packets() {
        let mut q = Queue::default();
        q.poll(&boot("old", 900.0), 1000.0);
        q.request_access("a".repeat(32), 1001.0, true);
        assert!(!q.wake_retry_due(1001.0));
        assert!(q.poll(&boot("old", 900.0), 1002.0).is_some());
        q.acknowledge(&"a".repeat(32), "old", 1003.0);
        q.request_access("b".repeat(32), 1004.0, false);
        assert!(q.wake_retry_due(1004.0));
        q.mark_wake_attempt(1004.0);
        assert!(!q.wake_retry_due(1003.0));
        assert!(q.wake_retry_due(1603.9));
        assert!(!q.wake_retry_due(1604.0));
        assert_eq!(q.status(None, &Apps::default(), 1604.0)["stage"], "expired");
    }
}
