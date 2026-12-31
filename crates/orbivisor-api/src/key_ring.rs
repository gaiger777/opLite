//! 노드의 KEK 고리(계획 103 §2·§3): 키 공급자의 KEK를 노드 메모리에 둔다. builtin은 시작할 때 키 디렉터리
//! (`{state_dir}/keys/<kek_id>.key`, 디렉터리 0700·파일 0600, 날 32바이트)에서 읽고, 공급자의 KEK가 없으면 다른 노드에게
//! 노드 사이 `KekFetch`로 받아 파일에 쓴다([`KeyRingKeeper`]). 같은 고리를 노드 사이 서버가 [`KekSource`]로 다른 노드에게
//! 준다(builtin만). kmip KEK(103-4)는 KMS에서 `Get`해 메모리에만 둔다 — 파일에 쓰지 않고 다른 노드에게도 주지 않는다. KMS에
//! 닿지 않으면 다시 묻는 간격을 늘린다(10초에서 두 배씩, 5분까지). 노드 상태 `crypto`에 가진 KEK id(`ready_keks`)와 키를
//! 갖지 못한 공급자(`provider_errors`)를 적는다.
//!
//! TPM 2.0이 있으면(계획 172) 키 파일을 `systemd-creds`로 봉인해 `<kek_id>.cred`로 두고 `.key`를 지운다. PCR에는 묶지 않는다(펌웨어
//! 업데이트로 잠기지 않게). TPM을 비우거나 바꾸면 풀지 못하므로 다른 노드나 상태 백업에도 있는 키만 봉인한다([`KeyRing::seal`]).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::{NodeId, Rejection};
use orbivisor_peer::KekSource;
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::disk_key::{KEY_BYTES, Kek};
use orbivisor_types::key_provider::{KeyProviderKind, KeyProviderSpec, KmipConfig};
use orbivisor_types::node::{KeyProviderError, NodeCrypto, NodeSpec};
use orbivisor_types::state_backup::StateBackupSpec;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::state::AppState;

/// 다른 노드에게 KEK를 묻는 시간 제한
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
/// KMS를 다시 묻는 간격의 처음과 끝
const KMIP_RETRY_MIN: Duration = Duration::from_secs(10);
const KMIP_RETRY_MAX: Duration = Duration::from_secs(300);

/// TPM 명령 하나의 시간 한도와, 실패한 뒤 다시 부르기까지의 간격
const TPM_TIMEOUT: Duration = Duration::from_secs(5);
const TPM_RETRY: Duration = Duration::from_secs(60);

/// 키 파일을 TPM으로 봉인하는 길
#[derive(Debug, Clone)]
pub struct TpmSeal {
    /// `systemd-creds`
    pub command: PathBuf,
    /// TPM에 닿는 TCTI(설정 `[attest] tcti`)
    pub device: String,
}

impl TpmSeal {
    /// `systemd-creds`에 `input`을 넣고 나온 것을 돌려준다. 키 id를 이름으로 묶어 다른 키의 파일로 바꿔치기하지 못하게 한다.
    async fn run(
        &self,
        args: &[&str],
        id: &str,
        input: &[u8],
    ) -> Result<zeroize::Zeroizing<Vec<u8>>, String> {
        use tokio::io::AsyncWriteExt;
        let mut child = tokio::process::Command::new(&self.command)
            .args(args)
            .arg(format!("--tpm2-device={}", self.device))
            .arg(format!("--name={id}"))
            .args(["-", "-"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("cannot run {}: {e}", self.command.display()))?;
        let mut stdin = child.stdin.take().expect("piped");
        let work = async {
            // 입력을 다 읽지 않고 끝난 까닭은 종료 상태와 stderr에 있다.
            let _ = stdin.write_all(input).await;
            drop(stdin);
            child.wait_with_output().await
        };
        let out = tokio::time::timeout(TPM_TIMEOUT, work)
            .await
            .map_err(|_| "the TPM did not answer in time".to_string())?
            .map_err(|e| e.to_string())?;
        let stdout = zeroize::Zeroizing::new(out.stdout);
        if !out.status.success() {
            let why = String::from_utf8_lossy(&out.stderr);
            return Err(why.lines().last().unwrap_or("it failed").to_string());
        }
        Ok(stdout)
    }

    async fn encrypt(&self, kek: &Kek, id: &str) -> Result<Vec<u8>, String> {
        let args = ["encrypt", "--with-key=tpm2", "--tpm2-pcrs="];
        let sealed = self.run(&args, id, kek.as_bytes()).await?;
        Ok(sealed.to_vec())
    }

    async fn decrypt(&self, sealed: &[u8], id: &str) -> Result<Kek, String> {
        let bytes = self.run(&["decrypt"], id, sealed).await?;
        parse_kek(&bytes)
            .filter(|k| k.id() == id)
            .ok_or_else(|| "it is not the key that the file name says".into())
    }
}

/// 이 노드가 가진 KEK(id → 키)
pub struct KeyRing {
    dir: PathBuf,
    /// builtin(키 디렉터리에도 있음)
    keks: RwLock<BTreeMap<String, Kek>>,
    /// kmip(메모리에만)
    memory: RwLock<BTreeMap<String, Kek>>,
    /// KMS에서 받지 못한 KEK(id → 다시 물을 때)
    retry: Mutex<BTreeMap<String, Retry>>,
    tpm: Option<TpmSeal>,
    /// `.cred`로 봉인된 파일의 키 id
    sealed: Mutex<BTreeSet<String>>,
    /// TPM이 실패한 키를 다시 해 볼 때. 키마다 둔다: 영영 풀리지 않는 파일(TPM을 비운 뒤의 옛 키)이 다른 키를 막지 않게.
    tpm_next: Mutex<BTreeMap<String, Instant>>,
}

struct Retry {
    failures: u32,
    next: Instant,
    error: String,
}

impl std::fmt::Debug for KeyRing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyRing")
            .field("dir", &self.dir)
            .field("keks", &self.ids())
            .finish()
    }
}

impl KeyRing {
    /// `dir`의 `<kek_id>.key`를 읽는다. 디렉터리가 없으면 빈 고리이고, 읽지 못하거나 id가 맞지 않는 파일은 건너뛴다(경고).
    pub fn open(dir: impl Into<PathBuf>) -> KeyRing {
        let dir = dir.into();
        let mut keks = BTreeMap::new();
        let mut sealed = BTreeSet::new();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if let Some(id) = name.strip_suffix(".cred") {
                    sealed.insert(id.to_string());
                    continue;
                }
                let Some(id) = name.strip_suffix(".key") else {
                    continue;
                };
                match read_kek(&path) {
                    Some(kek) if kek.id() == id => {
                        keks.insert(id.to_string(), kek);
                    }
                    _ => tracing::warn!(path = %path.display(), "skipping an unreadable key file"),
                }
            }
        }
        KeyRing {
            dir,
            keks: RwLock::new(keks),
            memory: RwLock::default(),
            retry: Mutex::default(),
            tpm: None,
            sealed: Mutex::new(sealed),
            tpm_next: Mutex::default(),
        }
    }

    /// 키 파일을 이 TPM으로 봉인하고 푼다.
    pub fn with_tpm(mut self, tpm: Option<TpmSeal>) -> KeyRing {
        self.tpm = tpm;
        self
    }

    fn file(&self, kek_id: &str, suffix: &str) -> PathBuf {
        self.dir.join(format!("{kek_id}.{suffix}"))
    }

    fn sealed(&self) -> BTreeSet<String> {
        self.sealed.lock().expect("key ring lock").clone()
    }

    /// 이 키로 지금 TPM을 불러도 되면 그것
    fn tpm(&self, kek_id: &str) -> Option<&TpmSeal> {
        let next = self.tpm_next.lock().expect("key ring lock");
        self.tpm
            .as_ref()
            .filter(|_| next.get(kek_id).is_none_or(|at| *at <= Instant::now()))
    }

    fn tpm_failed(&self, kek_id: &str) {
        self.tpm_next
            .lock()
            .expect("key ring lock")
            .insert(kek_id.to_string(), Instant::now() + TPM_RETRY);
    }

    /// 봉인된 파일 가운데 아직 풀지 않은 것을 푼다. 풀지 못한 키는 부른 쪽이 다른 노드에게 받는다.
    pub async fn unseal(&self) {
        let locked = self
            .sealed()
            .into_iter()
            .filter(|id| self.stored(id).is_none());
        for id in locked {
            let Some(tpm) = self.tpm(&id) else { continue };
            let opened = match std::fs::read(self.file(&id, "cred")) {
                Ok(sealed) => tpm.decrypt(&sealed, &id).await,
                Err(e) => Err(e.to_string()),
            };
            match opened {
                Ok(kek) => {
                    self.keks.write().expect("key ring lock").insert(id, kek);
                }
                Err(e) => {
                    tracing::warn!(kek_id = %id, error = %e, "the TPM cannot open a key file; asking the other nodes for the key");
                    self.tpm_failed(&id);
                }
            }
        }
    }

    /// `ids` 가운데 평문 파일로 있는 키를 TPM으로 봉인한다. 풀리는 것을 확인한 뒤에만 평문 파일을 지운다.
    pub async fn seal(&self, ids: &BTreeSet<String>) {
        for id in ids {
            let Some(tpm) = self.tpm(id) else { continue };
            let Some(kek) = self.stored(id).filter(|_| self.file(id, "key").exists()) else {
                continue;
            };
            let done = async {
                let sealed = tpm.encrypt(&kek, id).await?;
                tpm.decrypt(&sealed, id).await?;
                self.write_file(id, "cred", &sealed)
                    .map_err(|e| e.to_string())?;
                self.sealed
                    .lock()
                    .expect("key ring lock")
                    .insert(id.clone());
                std::fs::remove_file(self.file(id, "key")).map_err(|e| e.to_string())
            };
            match done.await {
                Ok(()) => tracing::info!(kek_id = %id, "sealed a key file with the TPM"),
                Err(e) => {
                    tracing::warn!(kek_id = %id, error = %e, "cannot seal a key file with the TPM");
                    self.tpm_failed(id);
                }
            }
        }
    }

    /// 임시 파일에 쓰고 이름을 바꾼다. 디렉터리까지 디스크에 내린다: 이 파일을 믿고 옛 파일을 지운다.
    fn write_file(&self, kek_id: &str, suffix: &str, bytes: &[u8]) -> std::io::Result<()> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)?;
        let tmp = self.dir.join(format!(".{kek_id}.{suffix}.tmp"));
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, self.file(kek_id, suffix))?;
        std::fs::File::open(&self.dir)?.sync_all()
    }

    pub fn get(&self, kek_id: &str) -> Option<Kek> {
        self.stored(kek_id).or_else(|| {
            self.memory
                .read()
                .expect("key ring lock")
                .get(kek_id)
                .cloned()
        })
    }

    /// 키 디렉터리에 있는 KEK(builtin)
    fn stored(&self, kek_id: &str) -> Option<Kek> {
        self.keks
            .read()
            .expect("key ring lock")
            .get(kek_id)
            .cloned()
    }

    /// 가진 KEK id(이름 순)
    pub fn ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .keks
            .read()
            .expect("key ring lock")
            .keys()
            .chain(self.memory.read().expect("key ring lock").keys())
            .cloned()
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// KEK를 메모리에만 둔다(kmip). 돌려주는 것은 그 id다.
    pub fn keep_in_memory(&self, kek: &Kek) -> String {
        let id = kek.id();
        self.memory
            .write()
            .expect("key ring lock")
            .insert(id.clone(), kek.clone());
        self.retry.lock().expect("key ring lock").remove(&id);
        id
    }

    /// KMS에서 받지 못한 `kek_id`를 지금 다시 물어도 되는지. 아직 이르면 마지막 오류.
    fn retry_due(&self, kek_id: &str) -> Result<(), String> {
        match self.retry.lock().expect("key ring lock").get(kek_id) {
            Some(r) if Instant::now() < r.next => Err(r.error.clone()),
            _ => Ok(()),
        }
    }

    /// KMS에서 받지 못함을 적는다(다시 묻는 간격을 두 배로).
    fn failed(&self, kek_id: &str, error: String) {
        let mut retry = self.retry.lock().expect("key ring lock");
        let failures = retry.get(kek_id).map_or(0, |r| r.failures) + 1;
        let wait = KMIP_RETRY_MIN
            .saturating_mul(1 << (failures - 1).min(8))
            .min(KMIP_RETRY_MAX);
        retry.insert(
            kek_id.to_string(),
            Retry {
                failures,
                next: Instant::now() + wait,
                error,
            },
        );
    }

    /// KEK를 키 디렉터리에 쓰고(임시 파일 → 이름 바꾸기) 고리에 넣는다. 돌려주는 것은 그 id다.
    pub fn store(&self, kek: &Kek) -> std::io::Result<String> {
        let id = kek.id();
        self.write_file(&id, "key", kek.as_bytes())?;
        // 풀지 못한 옛 봉인 파일이 있으면 이것으로 갈음한다.
        self.remove_sealed(&id)?;
        self.keks
            .write()
            .expect("key ring lock")
            .insert(id.clone(), kek.clone());
        Ok(id)
    }

    /// 키 디렉터리와 고리에서 지운다(물러난 비밀 키 — 계획 172). 없으면 아무것도 하지 않는다.
    pub fn remove(&self, kek_id: &str) -> std::io::Result<()> {
        self.remove_sealed(kek_id)?;
        if self.stored(kek_id).is_some() {
            absent_ok(std::fs::remove_file(self.file(kek_id, "key")))?;
            self.keks.write().expect("key ring lock").remove(kek_id);
        }
        Ok(())
    }

    fn remove_sealed(&self, kek_id: &str) -> std::io::Result<()> {
        if self.sealed().contains(kek_id) {
            absent_ok(std::fs::remove_file(self.file(kek_id, "cred")))?;
            self.sealed.lock().expect("key ring lock").remove(kek_id);
        }
        Ok(())
    }
}

fn absent_ok(done: std::io::Result<()>) -> std::io::Result<()> {
    match done {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

fn read_kek(path: &Path) -> Option<Kek> {
    parse_kek(&zeroize::Zeroizing::new(std::fs::read(path).ok()?))
}

fn parse_kek(bytes: &[u8]) -> Option<Kek> {
    let arr: [u8; KEY_BYTES] = bytes.try_into().ok()?;
    Some(Kek::from_bytes(arr))
}

impl orbivisor_types::disk_key::KekLookup for KeyRing {
    fn kek(&self, kek_id: &str) -> Option<Kek> {
        self.get(kek_id)
    }
}

#[async_trait]
impl KekSource for KeyRing {
    /// builtin KEK만 준다(kmip KEK는 노드마다 KMS에서 받는다).
    async fn kek(&self, kek_id: &str) -> Option<[u8; KEY_BYTES]> {
        self.stored(kek_id).map(|k| *k.as_bytes())
    }
}

/// kmip 공급자 설정 가운데 `kek_id`를 KMS에 둔 것
fn kmip_config_for(state: &AppState, kek_id: &str) -> Option<KmipConfig> {
    state
        .cluster
        .list::<KeyProviderSpec>()
        .ok()?
        .1
        .into_iter()
        .find_map(|p| match p.spec.kind {
            KeyProviderKind::Kmip(c) if c.key_id(kek_id).is_some() => Some(c),
            _ => None,
        })
}

/// KMS에서 `kek_id`를 `Get`해(받은 키의 지문이 맞아야) 메모리에 둔다.
pub(crate) async fn kmip_fetch(
    state: &AppState,
    cfg: &KmipConfig,
    kek_id: &str,
) -> Result<Kek, String> {
    // 신뢰되지 않은 노드는 KMS에서도 디스크 키를 받지 않는다(계획 205 §4).
    let boot = (state
        .cluster
        .get::<NodeSpec>(state.node)
        .map_err(|e| e.to_string())?)
    .and_then(|n| n.status.boot_id);
    let refusal = (state.cluster).trust_refusal(state.node, boot.as_deref(), None);
    if let Some(why) = refusal.map_err(|e| e.to_string())? {
        return Err(format!(
            "this node is not trusted ({why}); it gets no disk keys"
        ));
    }
    let key_id = cfg
        .key_id(kek_id)
        .ok_or_else(|| format!("the provider does not list key {kek_id}"))?;
    let client = crate::kmip::Client::new(cfg).map_err(|e| e.to_string())?;
    let kek = client.get_key(key_id).await.map_err(|e| e.to_string())?;
    if kek.id() != kek_id {
        return Err(format!(
            "the KMS key {key_id:?} is not key {kek_id} (it was replaced?)"
        ));
    }
    state.keys.keep_in_memory(&kek);
    Ok(kek)
}

/// KEK `kek_id`: 이 노드에 있으면 그것, kmip KEK면 KMS에서 받아 메모리에, 아니면 온라인인 다른 노드에게 차례로 받아(받은
/// 키의 id가 맞아야) 파일에 쓴다.
pub(crate) async fn kek(state: &AppState, kek_id: &str) -> Option<Kek> {
    if let Some(k) = state.keys.get(kek_id) {
        return Some(k);
    }
    if let Some(cfg) = kmip_config_for(state, kek_id) {
        return kmip_fetch(state, &cfg, kek_id)
            .await
            .inspect_err(|e| tracing::warn!(kek_id, error = %e, "cannot get a key from the KMS"))
            .ok();
    }
    let peers = state.peers.as_ref()?;
    let nodes = state.cluster.list::<NodeSpec>().ok()?.1;
    let members = state.cluster.members();
    for node in nodes
        .iter()
        .filter(|n| n.id != state.node && n.status.online && !n.spec.witness)
    {
        let Some(addr) = members.addr(NodeId(node.id)) else {
            continue;
        };
        match peers
            .kek_fetch(NodeId(node.id), addr, kek_id, FETCH_TIMEOUT)
            .await
        {
            Ok(Some(bytes)) => {
                let kek = Kek::from_bytes(bytes);
                if kek.id() != kek_id {
                    tracing::warn!(node = %node.name, kek_id, "a node sent a key that does not match its id");
                    continue;
                }
                if let Err(e) = state.keys.store(&kek) {
                    tracing::warn!(kek_id, error = %e, "cannot write the key file");
                }
                return Some(kek);
            }
            Ok(None) => {}
            Err(e) => tracing::debug!(node = %node.name, kek_id, error = %e, "cannot fetch a key"),
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct KeyRingKeeperConfig {
    /// 공급자의 KEK가 이 노드에 있는지 다시 보는 간격
    pub tick: Duration,
}

impl Default for KeyRingKeeperConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(10),
        }
    }
}

/// 모든 노드에서 도는 KEK 맞추기: 공급자의 지금 KEK가 없으면 받아 오고(builtin은 다른 노드, kmip은 KMS) 노드 상태
/// `crypto`를 고친다.
pub struct KeyRingKeeper {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl KeyRingKeeper {
    pub fn spawn(state: Arc<AppState>, config: KeyRingKeeperConfig) -> Self {
        let (shutdown, mut rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let mut interval = tokio::time::interval(config.tick);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = &mut rx => return,
                    _ = interval.tick() => {}
                }
                sync_once(&state).await;
                let now = crate::backups::now();
                if let Err(e) = crate::stored_secrets::tick(&state, now).await {
                    tracing::warn!(error = %e, "cannot go on sealing the stored secrets");
                }
            }
        });
        Self { shutdown, task }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

/// 저장된 비밀(계획 172)의 키 가운데 이 노드에 없는 것을 다른 노드에게 받는다. 모두 있으면 참이다. 물러난 키도 받는다: 그 키로 잠근
/// 기록이 아직 있을 수 있다.
pub async fn sync_secret_keys(state: &AppState) -> bool {
    let secrets = match state.cluster.list::<ClusterSpec>() {
        Ok((_, list)) => list.into_iter().next().and_then(|c| c.spec.secrets),
        Err(_) => return false,
    }
    .unwrap_or_default();
    for id in &secrets.dropped {
        if let Err(e) = state.keys.remove(id) {
            tracing::warn!(kek_id = %id, error = %e, "cannot delete the file of a replaced key");
        }
    }
    state.keys.unseal().await;
    let mut all = true;
    for id in [secrets.current, secrets.next]
        .into_iter()
        .flatten()
        .chain(secrets.retired.into_keys())
    {
        if kek(state, &id).await.is_none() {
            tracing::warn!(kek_id = %id, "no online node has this key of the stored secrets yet");
            all = false;
        }
    }
    all
}

/// 한 번 맞추기(시험이 직접 부른다)
pub async fn sync_once(state: &AppState) {
    sync_secret_keys(state).await;
    // TPM을 잃어 풀지 못한 봉인 파일은 지금 쓰는 곳이 없는 키라도 다시 받는다. 가진 노드가 없으면 파일을 그대로 둔다.
    for id in state.keys.sealed() {
        kek(state, &id).await;
    }
    let Ok((_, providers)) = state.cluster.list::<KeyProviderSpec>() else {
        return;
    };
    let mut provider_errors = Vec::new();
    for p in &providers {
        let id = &p.spec.kek_id;
        if state.keys.get(id).is_some() {
            continue;
        }
        let error = match &p.spec.kind {
            KeyProviderKind::Builtin {} => match kek(state, id).await {
                Some(_) => continue,
                None => format!("no online node has key {id} yet"),
            },
            KeyProviderKind::Kmip(cfg) => match state.keys.retry_due(id) {
                Err(last) => last,
                Ok(()) => match kmip_fetch(state, cfg, id).await {
                    Ok(_) => continue,
                    Err(e) => {
                        state.keys.failed(id, e.clone());
                        e
                    }
                },
            },
        };
        tracing::warn!(provider = %p.name, kek_id = %id, error = %error, "this node does not have the key of a key provider");
        provider_errors.push(KeyProviderError {
            provider: p.name.clone(),
            error,
        });
    }
    if providers.is_empty() && state.keys.ids().is_empty() {
        return;
    }
    match kept_elsewhere(state) {
        Ok(ids) => state.keys.seal(&ids).await,
        Err(e) => tracing::debug!(error = %e, "cannot tell which keys can be sealed"),
    }
    let crypto = NodeCrypto {
        ready_keks: state.keys.ids(),
        tpm_keks: state.keys.sealed().into_iter().collect(),
        provider_errors,
    };
    if let Err(e) = write_crypto(state, crypto).await {
        tracing::debug!(error = %e, "cannot write the node crypto status");
    }
}

/// 이 노드의 TPM을 잃어도 되찾을 수 있는 키: 온라인인 다른 노드가 가졌다고 알렸거나 마지막 상태 백업에 들었다.
fn kept_elsewhere(state: &AppState) -> Result<BTreeSet<String>, ClusterError> {
    let mut ids: BTreeSet<String> = state
        .cluster
        .list::<NodeSpec>()?
        .1
        .into_iter()
        .filter(|n| n.id != state.node && n.status.online)
        .filter_map(|n| n.status.crypto)
        .flat_map(|c| c.ready_keks)
        .collect();
    let backups = state.cluster.list::<StateBackupSpec>()?.1;
    ids.extend(backups.into_iter().flat_map(|b| b.status.secret_keys));
    Ok(ids)
}

async fn write_crypto(state: &AppState, crypto: NodeCrypto) -> Result<(), ClusterError> {
    loop {
        let Some(node) = state.cluster.get::<NodeSpec>(state.node)? else {
            return Ok(());
        };
        if node.status.crypto.as_ref() == Some(&crypto) {
            return Ok(());
        }
        let mut status = node.status;
        status.crypto = Some(crypto.clone());
        match state
            .cluster
            .update_status_checked::<NodeSpec>(state.node, node.revision, &status)
            .await
        {
            Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => return Ok(()),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn stores_with_private_modes_and_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let keys = dir.path().join("keys");
        let ring = KeyRing::open(&keys);
        assert!(ring.ids().is_empty());
        let kek = Kek::generate();
        let id = ring.store(&kek).unwrap();
        assert_eq!(id, kek.id());
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&keys), 0o700);
        assert_eq!(mode(&keys.join(format!("{id}.key"))), 0o600);
        // 이름과 id가 맞지 않는 파일·길이가 틀린 파일은 건너뛴다.
        std::fs::write(keys.join("kek-bogus.key"), [0u8; 32]).unwrap();
        std::fs::write(keys.join("short.key"), [0u8; 3]).unwrap();
        let again = KeyRing::open(&keys);
        assert_eq!(again.ids(), vec![id.clone()]);
        assert_eq!(again.get(&id), Some(kek));
    }

    /// 가짜 `systemd-creds`: 봉인한 것 앞에 TPM 번호(`tpm` 파일)와 이름을 적고, 둘이 맞을 때만 푼다.
    fn fake_tpm(dir: &Path) -> TpmSeal {
        let command = dir.join("systemd-creds");
        let script = r#"#!/bin/sh
tpm=$(cat "$(dirname "$0")/tpm") || exit 1
for a; do case $a in --name=*) name=${a#--name=};; esac; done
case $1 in
encrypt) echo "$tpm $name"; base64;;
decrypt) read -r t n; [ "$t $n" = "$tpm $name" ] || { echo "State not recoverable" >&2; exit 1; }; base64 -d;;
esac
"#;
        std::fs::write(&command, script).unwrap();
        std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("tpm"), "tpm1").unwrap();
        TpmSeal {
            command,
            device: "device:/dev/tpmrm0".into(),
        }
    }

    #[tokio::test]
    async fn key_files_are_sealed_with_the_tpm_and_replaced_after_a_tpm_reset() {
        let dir = tempfile::tempdir().unwrap();
        let keys = dir.path().join("keys");
        let tpm = fake_tpm(dir.path());
        let open = || KeyRing::open(&keys).with_tpm(Some(tpm.clone()));
        let names = || {
            let mut v: Vec<String> = std::fs::read_dir(&keys)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            v.sort();
            v
        };
        let ring = open();
        let (kek, alone) = (Kek::generate(), Kek::generate());
        let id = ring.store(&kek).unwrap();
        let alone = ring.store(&alone).unwrap();
        // 다른 곳에도 있는 키만 봉인한다.
        ring.seal(&BTreeSet::from([id.clone()])).await;
        let mut want = vec![format!("{id}.cred"), format!("{alone}.key")];
        want.sort();
        assert_eq!(names(), want);
        let mode = std::fs::metadata(keys.join(format!("{id}.cred"))).unwrap();
        assert_eq!(mode.permissions().mode() & 0o777, 0o600);
        assert_eq!(ring.get(&id), Some(kek.clone()));

        // 다시 시작: TPM으로 푼다.
        let ring = open();
        assert_eq!(ring.get(&id), None);
        ring.unseal().await;
        assert_eq!(ring.get(&id), Some(kek.clone()));

        // 봉인 파일을 다른 키의 이름으로 바꿔치기하면 풀리지 않는다.
        let other = Kek::generate().id();
        std::fs::copy(
            keys.join(format!("{id}.cred")),
            keys.join(format!("{other}.cred")),
        )
        .unwrap();
        let ring = open();
        ring.unseal().await;
        assert_eq!(ring.get(&other), None);
        ring.remove(&other).unwrap();

        // TPM을 비웠다: 풀지 못하고, 다른 노드에게 받은 키가 옛 파일을 갈음한다.
        std::fs::write(dir.path().join("tpm"), "tpm2").unwrap();
        let ring = open();
        ring.unseal().await;
        assert_eq!(ring.get(&id), None);
        ring.store(&kek).unwrap();
        assert!(!keys.join(format!("{id}.cred")).exists());
        let ring = open();
        assert_eq!(ring.get(&id), Some(kek.clone()));
        ring.seal(&BTreeSet::from([id.clone()])).await;
        ring.remove(&id).unwrap();
        assert_eq!(names(), [format!("{alone}.key")]);

        // TPM이 답하지 않으면 평문 파일이 그대로 남는다.
        std::fs::remove_file(dir.path().join("tpm")).unwrap();
        ring.seal(&BTreeSet::from([alone.clone()])).await;
        assert_eq!(names(), [format!("{alone}.key")]);
    }

    /// 풀리지 않는 봉인 파일(교체된 옛 키)이 다른 키를 막지 않는다.
    #[tokio::test]
    async fn a_file_that_does_not_open_does_not_block_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let keys = dir.path().join("keys");
        let tpm = fake_tpm(dir.path());
        let ring = KeyRing::open(&keys).with_tpm(Some(tpm.clone()));
        let good = ring.store(&Kek::generate()).unwrap();
        ring.seal(&BTreeSet::from([good.clone()])).await;
        // id 순서로 앞과 뒤에 하나씩
        for bad in ["kek-0", "kek-zzzz"] {
            std::fs::write(keys.join(format!("{bad}.cred")), "old\n").unwrap();
        }
        let ring = KeyRing::open(&keys).with_tpm(Some(tpm));
        ring.unseal().await;
        assert_eq!(ring.ids(), [good]);
    }
}
