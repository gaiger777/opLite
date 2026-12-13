//! 노드의 KEK 고리(계획 103 §2·§3): builtin 키 공급자의 KEK를 노드 메모리에 둔다. 시작할 때 키 디렉터리
//! (`{state_dir}/keys/<kek_id>.key`, 디렉터리 0700·파일 0600, 날 32바이트)에서 읽고, 공급자의 KEK가 없으면 다른 노드에게
//! 노드 사이 `KekFetch`로 받아 파일에 쓴다([`KeyRingKeeper`]). 같은 고리를 노드 사이 서버가 [`KekSource`]로 다른 노드에게
//! 준다. 노드 상태 `crypto.ready_keks`에 가진 KEK id를 적는다.

use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::{NodeId, Rejection};
use orbivisor_peer::KekSource;
use orbivisor_types::disk_key::{KEY_BYTES, Kek};
use orbivisor_types::key_provider::{KeyProviderKind, KeyProviderSpec};
use orbivisor_types::node::{NodeCrypto, NodeSpec};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::state::AppState;

/// 다른 노드에게 KEK를 묻는 시간 제한
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// 이 노드가 가진 KEK(id → 키)
pub struct KeyRing {
    dir: PathBuf,
    keks: RwLock<BTreeMap<String, Kek>>,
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
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(id) = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .and_then(|n| n.strip_suffix(".key"))
                else {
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
        }
    }

    pub fn get(&self, kek_id: &str) -> Option<Kek> {
        self.keks
            .read()
            .expect("key ring lock")
            .get(kek_id)
            .cloned()
    }

    /// 가진 KEK id(이름 순)
    pub fn ids(&self) -> Vec<String> {
        self.keks
            .read()
            .expect("key ring lock")
            .keys()
            .cloned()
            .collect()
    }

    /// KEK를 키 디렉터리에 쓰고(임시 파일 → 이름 바꾸기) 고리에 넣는다. 돌려주는 것은 그 id다.
    pub fn store(&self, kek: &Kek) -> std::io::Result<String> {
        let id = kek.id();
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)?;
        let path = self.dir.join(format!("{id}.key"));
        let tmp = self.dir.join(format!(".{id}.key.tmp"));
        {
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            f.write_all(kek.as_bytes())?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, &path)?;
        self.keks
            .write()
            .expect("key ring lock")
            .insert(id.clone(), kek.clone());
        Ok(id)
    }
}

fn read_kek(path: &Path) -> Option<Kek> {
    let bytes = zeroize::Zeroizing::new(std::fs::read(path).ok()?);
    let arr: [u8; KEY_BYTES] = bytes.as_slice().try_into().ok()?;
    Some(Kek::from_bytes(arr))
}

impl orbivisor_types::disk_key::KekLookup for KeyRing {
    fn kek(&self, kek_id: &str) -> Option<Kek> {
        self.get(kek_id)
    }
}

#[async_trait]
impl KekSource for KeyRing {
    async fn kek(&self, kek_id: &str) -> Option<[u8; KEY_BYTES]> {
        self.get(kek_id).map(|k| *k.as_bytes())
    }
}

/// KEK `kek_id`: 이 노드에 있으면 그것, 없으면 온라인인 다른 노드에게 차례로 받아(받은 키의 id가 맞아야) 파일에 쓴다.
pub(crate) async fn kek(state: &AppState, kek_id: &str) -> Option<Kek> {
    if let Some(k) = state.keys.get(kek_id) {
        return Some(k);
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

/// 모든 노드에서 도는 KEK 맞추기: builtin 공급자의 지금 KEK가 없으면 받아 오고 노드 상태 `crypto`를 고친다.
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
            }
        });
        Self { shutdown, task }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

/// 한 번 맞추기(시험이 직접 부른다)
pub async fn sync_once(state: &AppState) {
    let Ok((_, providers)) = state.cluster.list::<KeyProviderSpec>() else {
        return;
    };
    for p in &providers {
        if matches!(p.spec.kind, KeyProviderKind::Builtin {})
            && state.keys.get(&p.spec.kek_id).is_none()
            && kek(state, &p.spec.kek_id).await.is_none()
        {
            tracing::warn!(provider = %p.name, kek_id = %p.spec.kek_id, "this node does not have the key of a key provider yet");
        }
    }
    if providers.is_empty() && state.keys.ids().is_empty() {
        return;
    }
    let crypto = NodeCrypto {
        ready_keks: state.keys.ids(),
    };
    if let Err(e) = write_crypto(state, crypto).await {
        tracing::debug!(error = %e, "cannot write the node crypto status");
    }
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
}
