//! Local write-ahead intent and immutable result for negotiated scoped Edits.
//! Only explicit HTTP receipt ACK retires a result. Never replay an edit.
use super::{http_client::post_json_with_auth, RunnerConfig};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use webcodex_core::runner_protocol::{RunnerResultPayload, RunnerResultResponse};

const LIMIT: usize = 256;
const MAX_BYTES: usize = 2 * 1024 * 1024;
const ACK_RETENTION_SECS: u64 = 86_400;
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn hash(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}

#[derive(Serialize, Deserialize)]
struct Record {
    request_id: String,
    client_id: String,
    instance: String,
    created_at: u64,
    state: State,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
enum State {
    Intent,
    Result { payload: RunnerResultPayload },
    Acknowledged { at: u64 },
}

pub(crate) struct EditResultOutbox {
    root: PathBuf,
}
impl EditResultOutbox {
    pub(crate) fn for_runner(client: &str, server: &str) -> Result<Self, String> {
        let namespace = hash(&format!(
            "edit-outbox-v1\0{}\0{}",
            server.trim().trim_end_matches('/'),
            client
        ));
        Ok(Self {
            root: webcodex_runner_config::paths::default_client_state_base_dir()?
                .join("runner-edit-results-v1")
                .join(namespace),
        })
    }
    fn path(&self, id: &str) -> PathBuf {
        self.root.join(format!("{}.json", hash(id)))
    }
    fn lock(&self) -> Result<fs::File, String> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true).mode(0o700);
            builder
                .create(&self.root)
                .map_err(|_| "edit outbox directory unavailable")?;
        }
        #[cfg(not(unix))]
        fs::create_dir_all(&self.root).map_err(|_| "edit outbox directory unavailable")?;
        let metadata =
            fs::symlink_metadata(&self.root).map_err(|_| "edit outbox root unavailable")?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err("invalid edit outbox root".into());
        }
        let lockpath = self.root.join("lock");
        let mut opts = fs::OpenOptions::new();
        opts.create(true).read(true).write(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        if fs::symlink_metadata(&lockpath).is_ok_and(|m| !m.is_file() || m.file_type().is_symlink())
        {
            return Err("invalid edit outbox lock".into());
        }
        let lock = opts
            .open(lockpath)
            .map_err(|_| "edit outbox lock unavailable")?;
        lock.lock_exclusive()
            .map_err(|_| "edit outbox lock failed")?;
        Ok(lock)
    }
    fn read(path: &Path) -> Result<Record, String> {
        let metadata = fs::symlink_metadata(path).map_err(|_| "edit outbox record missing")?;
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || metadata.len() > MAX_BYTES as u64
        {
            return Err("invalid edit outbox record".into());
        }
        let mut bytes = Vec::new();
        fs::File::open(path)
            .map_err(|_| "edit outbox record unreadable")?
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "edit outbox record unreadable")?;
        if bytes.len() > MAX_BYTES {
            return Err("oversized edit outbox record".into());
        }
        serde_json::from_slice(&bytes).map_err(|_| "invalid edit outbox record".into())
    }
    fn write(&self, record: &Record, first: bool) -> Result<(), String> {
        let bytes = serde_json::to_vec(record).map_err(|_| "edit receipt encoding failed")?;
        if bytes.len() > MAX_BYTES {
            return Err("edit receipt exceeds outbox bound".into());
        }
        let mut tmp = tempfile::NamedTempFile::new_in(&self.root)
            .map_err(|_| "edit outbox write unavailable")?;
        tmp.write_all(&bytes)
            .and_then(|_| tmp.as_file().sync_all())
            .map_err(|_| "edit outbox fsync failed")?;
        if first {
            tmp.persist_noclobber(self.path(&record.request_id))
                .map_err(|_| "edit outbox intent already exists")?;
        } else {
            tmp.persist(self.path(&record.request_id))
                .map_err(|_| "edit outbox atomic replace failed")?;
        }
        #[cfg(unix)]
        fs::File::open(&self.root)
            .and_then(|d| d.sync_all())
            .map_err(|_| "edit outbox directory fsync failed")?;
        Ok(())
    }
    // Keep memory bounded independently of the total retained receipt bytes.
    // Acknowledged tombstones alone are eligible for time-based pruning.
    fn record_paths(&self) -> Result<Vec<PathBuf>, String> {
        let mut paths = Vec::new();
        for entry in fs::read_dir(&self.root).map_err(|_| "edit outbox scan failed")? {
            let path = entry.map_err(|_| "edit outbox scan failed")?.path();
            if path.extension().and_then(|x| x.to_str()) != Some("json") {
                continue;
            }
            if paths.len() >= LIMIT {
                return Err("edit outbox capacity exhausted".into());
            }
            paths.push(path);
        }
        paths.sort();
        Ok(paths)
    }
    fn prune_acknowledged(&self) -> Result<usize, String> {
        let mut count = 0;
        for path in self.record_paths()? {
            let record = Self::read(&path)?;
            if self.path(&record.request_id) != path {
                return Err("edit outbox identity mismatch".into());
            }
            if matches!(record.state,State::Acknowledged{at} if now().saturating_sub(at)>ACK_RETENTION_SECS)
            {
                fs::remove_file(&path).map_err(|_| "edit outbox prune failed")?;
            } else {
                count += 1;
            }
        }
        Ok(count)
    }
    /// Only first durable intent permits execution. Existing intent, result,
    /// or ACK is never authority to execute again, even under a new instance.
    pub(crate) fn prepare(&self, id: &str, client: &str, instance: &str) -> Result<bool, String> {
        let _lock = self.lock()?;
        if self.path(id).exists() {
            let r = Self::read(&self.path(id))?;
            if r.request_id != id || r.client_id != client {
                return Err("edit outbox identity mismatch".into());
            }
            return Ok(false);
        }
        if self.prune_acknowledged()? >= LIMIT {
            return Err("edit outbox capacity exhausted".into());
        }
        self.write(
            &Record {
                request_id: id.into(),
                client_id: client.into(),
                instance: instance.into(),
                created_at: now(),
                state: State::Intent,
            },
            true,
        )?;
        Ok(true)
    }
    pub(crate) fn record_result(&self, payload: RunnerResultPayload) -> Result<(), String> {
        let _lock = self.lock()?;
        let mut r = Self::read(&self.path(&payload.result.request_id))?;
        if r.request_id != payload.result.request_id
            || r.client_id != payload.result.client_id
            || r.instance != payload.result.runner_instance_id
            || !matches!(r.state, State::Intent)
        {
            return Err("edit outbox result identity mismatch".into());
        }
        r.state = State::Result { payload };
        self.write(&r, false)
    }
    /// Bound every sweep; network runs outside the local file lock. No
    /// re-attribution of receipts from a prior Runner process.
    fn pending_after(
        &self,
        client: &str,
        instance: &str,
        recover_old: bool,
        cursor: &mut Option<PathBuf>,
    ) -> Result<Vec<RunnerResultPayload>, String> {
        let _lock = self.lock()?;
        let paths = self.record_paths()?;
        let start = cursor
            .as_ref()
            .map_or(0, |after| paths.partition_point(|p| p <= after));
        let mut batch = Vec::new();
        // Rotate even when the oldest receipt is permanently rejected.
        // At most four payloads are retained per sweep.
        for path in paths.iter().skip(start).chain(paths.iter().take(start)) {
            let r = Self::read(path)?;
            if self.path(&r.request_id) != *path {
                return Err("edit outbox identity mismatch".into());
            }
            *cursor = Some(path.clone());
            if r.client_id == client && (r.instance == instance || recover_old) {
                if let State::Result { payload } = r.state {
                    batch.push(payload);
                }
            }
            if batch.len() == 4 {
                break;
            }
        }
        Ok(batch)
    }
    #[cfg(test)]
    fn pending(&self, client: &str, instance: &str) -> Result<Vec<RunnerResultPayload>, String> {
        self.pending_after(client, instance, false, &mut None)
    }
    fn acknowledge(&self, payload: &RunnerResultPayload) -> Result<(), String> {
        let _lock = self.lock()?;
        let mut r = Self::read(&self.path(&payload.result.request_id))?;
        if r.instance != payload.result.runner_instance_id
            || r.client_id != payload.result.client_id
        {
            return Err("edit outbox ACK identity mismatch".into());
        }
        match &r.state {
            State::Acknowledged { .. } => return Ok(()),
            State::Result { payload: stored }
                if serde_json::to_vec(stored).ok() == serde_json::to_vec(payload).ok() => {}
            _ => return Err("edit outbox ACK receipt mismatch".into()),
        }
        r.state = State::Acknowledged { at: now() };
        self.write(&r, false)
    }
    fn deliver(
        &self,
        client: &str,
        instance: &str,
        recover_old: bool,
        cursor: &mut Option<PathBuf>,
        mut send: impl FnMut(&RunnerResultPayload) -> bool,
    ) -> Result<(), String> {
        for payload in self.pending_after(client, instance, recover_old, cursor)? {
            if send(&payload) {
                self.acknowledge(&payload)?;
            }
        }
        Ok(())
    }
}

fn send_receipt(
    http: &reqwest::blocking::Client,
    server_url: &str,
    token: &str,
    payload: &RunnerResultPayload,
) -> bool {
    matches!(post_json_with_auth::<_,RunnerResultResponse>(
        http,server_url,token,super::result_submission::RUNNER_RESULT_PATH,payload),Ok(r) if r.success)
}

/// One process-owned worker across all transport reconnects. HTTP success is
/// the server commit ACK; stream queue admission alone is not an ACK.
pub(super) fn run_worker(
    cfg: RunnerConfig,
    instance: String,
    shutdown: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    let Ok(outbox) = EditResultOutbox::for_runner(&cfg.client_id, &cfg.server_url) else {
        return;
    };
    let Ok(http) = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
    else {
        return;
    };
    let mut cursor = None;
    let mut last_error = false;
    while !shutdown.load(std::sync::atomic::Ordering::SeqCst) {
        let delivery = outbox.deliver(&cfg.client_id, &instance, true, &mut cursor, |payload| {
            if shutdown.load(std::sync::atomic::Ordering::SeqCst) {
                return false;
            }
            if payload.result.runner_instance_id==instance {
                send_receipt(&http,&cfg.server_url,&cfg.token,payload)
            }else{
                let recovery=webcodex_core::runner_protocol::RunnerRecoveredEditReceipt{
                    recovering_runner_instance_id:instance.clone(),receipt:payload.clone()
                };
                matches!(post_json_with_auth::<_,RunnerResultResponse>(&http,&cfg.server_url,&cfg.token,
                    super::result_submission::RUNNER_RESULT_PATH,&recovery),Ok(r) if r.success)
            }
        });
        if let Err(error) = &delivery {
            if !last_error {
                tracing::warn!(%error,"durable scoped Edit outbox unavailable; unresolved effects retained");
            }
        }
        last_error = delivery.is_err();
        if super::sleep_or_shutdown(Duration::from_secs(2), &shutdown) {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use webcodex_core::runner_protocol::RunnerResultRequest;
    fn receipt() -> RunnerResultPayload {
        RunnerResultRequest {
            request_id: "req-one".into(),
            client_id: "client".into(),
            runner_instance_id: "instance".into(),
            exit_code: Some(0),
            stdout: Some("receipt".into()),
            stderr: None,
            stdout_truncated: false,
            stderr_truncated: false,
            duration_ms: Some(1),
            error: None,
        }
        .into()
    }
    #[test]
    fn edit_outbox_reopens_retries_same_receipt_and_never_reexecutes() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("outbox");
        let outbox = EditResultOutbox { root: root.clone() };
        assert!(outbox.prepare("req-one", "client", "instance").unwrap());
        assert!(!outbox.prepare("req-one", "client", "instance").unwrap());
        outbox.record_result(receipt()).unwrap();
        drop(outbox);
        let outbox = EditResultOutbox { root };
        assert!(!outbox.prepare("req-one", "client", "new-instance").unwrap());
        assert!(outbox.pending("client", "new-instance").unwrap().is_empty());
        outbox
            .deliver("client", "instance", false, &mut None, |_| false)
            .unwrap();
        assert_eq!(outbox.pending("client", "instance").unwrap().len(), 1);
        outbox
            .deliver("client", "instance", false, &mut None, |p| {
                p.result.stdout.as_deref() == Some("receipt")
            })
            .unwrap();
        assert!(outbox.pending("client", "instance").unwrap().is_empty());
        assert!(!outbox.prepare("req-one", "client", "instance").unwrap());
    }
    #[test]
    fn rejected_receipts_do_not_starve_later_results() {
        let t = tempfile::tempdir().unwrap();
        let outbox = EditResultOutbox {
            root: t.path().join("outbox"),
        };
        for i in 0..9 {
            let mut p = receipt();
            p.result.request_id = format!("req-{i}");
            assert!(outbox
                .prepare(&p.result.request_id, "client", "instance")
                .unwrap());
            outbox.record_result(p).unwrap();
        }
        let mut cursor = None;
        let mut seen = std::collections::HashSet::new();
        for _ in 0..3 {
            outbox
                .deliver("client", "instance", false, &mut cursor, |p| {
                    seen.insert(p.result.request_id.clone());
                    false
                })
                .unwrap();
        }
        assert_eq!(seen.len(), 9);
    }

    #[test]
    fn http_failure_and_negative_ack_retain_exact_payload_until_positive_ack() {
        use std::{
            io::{BufRead, BufReader},
            net::TcpListener,
            thread,
        };
        let t = tempfile::tempdir().unwrap();
        let outbox = EditResultOutbox {
            root: t.path().join("outbox"),
        };
        let original = receipt();
        outbox.prepare("req-one", "client", "instance").unwrap();
        outbox.record_result(original.clone()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            for (status, response) in [
                (
                    "503 Service Unavailable",
                    r#"{"success":false,"error":"offline"}"#,
                ),
                ("200 OK", r#"{"success":false,"error":"not committed"}"#),
                ("200 OK", r#"{"success":true}"#),
            ] {
                let (stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(4)))
                    .unwrap();
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert!(line.starts_with("POST /api/shell/agent/result "));
                let mut length = 0;
                let mut authorized = false;
                loop {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = n.trim().parse::<usize>().unwrap();
                    }
                    if line
                        .to_ascii_lowercase()
                        .starts_with("authorization: bearer test-token")
                    {
                        authorized = true;
                    }
                }
                assert!(authorized);
                let mut bytes = vec![0; length];
                reader.read_exact(&mut bytes).unwrap();
                let payload: RunnerResultPayload = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(
                    serde_json::to_value(payload).unwrap(),
                    serde_json::to_value(&original).unwrap()
                );
                write!(reader.get_mut(),"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",response.len()).unwrap();
            }
        });
        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(4))
            .build()
            .unwrap();
        let mut cursor = None;
        for expected in [1, 1, 0] {
            outbox
                .deliver("client", "instance", false, &mut cursor, |p| {
                    send_receipt(&http, &url, "test-token", p)
                })
                .unwrap();
            assert_eq!(
                outbox.pending("client", "instance").unwrap().len(),
                expected
            );
        }
        server.join().unwrap();
        assert!(!outbox.prepare("req-one", "client", "instance").unwrap());
    }

    #[test]
    fn replacement_worker_recovers_old_receipt_without_relabeling_or_reexecution() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("outbox");
        let outbox = EditResultOutbox { root: root.clone() };
        let original = receipt();
        assert!(outbox.prepare("req-one", "client", "instance").unwrap());
        outbox.record_result(original.clone()).unwrap();
        assert!(outbox
            .prepare("req-unresolved", "client", "instance")
            .unwrap());
        drop(outbox);
        let outbox = EditResultOutbox { root };
        assert!(!outbox.prepare("req-one", "client", "new-instance").unwrap());
        assert!(!outbox
            .prepare("req-unresolved", "client", "new-instance")
            .unwrap());
        let mut cursor = None;
        outbox
            .deliver("client", "new-instance", true, &mut cursor, |p| {
                assert_eq!(
                    serde_json::to_value(p).unwrap(),
                    serde_json::to_value(&original).unwrap()
                );
                false
            })
            .unwrap();
        assert_eq!(
            outbox
                .pending_after("client", "new-instance", true, &mut None)
                .unwrap()
                .len(),
            1
        );
        outbox
            .deliver("client", "new-instance", true, &mut cursor, |p| {
                assert_eq!(p.result.runner_instance_id, "instance");
                true
            })
            .unwrap();
        assert!(outbox
            .pending_after("client", "new-instance", true, &mut None)
            .unwrap()
            .is_empty());
        assert!(!outbox
            .prepare("req-unresolved", "client", "new-instance")
            .unwrap());
    }

    #[test]
    fn unresolved_intent_survives_reopen_without_fabricated_result() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("outbox");
        let outbox = EditResultOutbox { root: root.clone() };
        assert!(outbox.prepare("req-one", "client", "instance").unwrap());
        drop(outbox);
        let outbox = EditResultOutbox { root };
        assert!(!outbox.prepare("req-one", "client", "instance").unwrap());
        assert!(outbox.pending("client", "instance").unwrap().is_empty());
    }
}
