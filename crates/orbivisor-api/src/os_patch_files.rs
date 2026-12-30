//! 폐쇄망의 패치 파일(계획 199 3단계): 클러스터 설정 `os_patches.source`로 고른 ISO 볼륨 하나를 노드들이 저장소 대신 쓴다.
//!
//! 풀이 보이는 노드는 볼륨의 파일을 바로 마운트하고, 아니면 가진 노드에서 `{data_dir}/os-patch/{id}.iso`로 받아 둔다(롤링 중에 그 노드가
//! 재부팅해도 남은 노드가 계속한다). ISO는 믿지 않는다: 읽기 전용·`nodev,nosuid,noexec`로 마운트하고, 패키지는 노드에 이미 있는
//! 배포판의 키로 확인한다.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::Cluster;
use orbivisor_cluster::types::NodeId;
use orbivisor_driver::{DirStorage, check_pool_root};
use orbivisor_peer::file_restore::{DownloadHead, DownloadPiece, DownloadStream, FileRestoreFault};
use orbivisor_peer::{Peers, UpdateBundleFileRequest};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::os_patch_cmd::{
    OsName, Repos, apt_keyring, apt_source_args, apt_sources, dnf_source_args, find_repos,
    has_advisories, made_at, mount_args, rpm_keys,
};
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use orbivisor_types::storage::{
    StoragePoolSpec, Volume, VolumePhase, VolumeSpec, pool_listed_on, pool_usable_on,
};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use crate::updates::tail;

/// 업데이트 묶음의 흐름(`UpdateBundleFile`)에서 패치 파일을 뜻하는 이름. 묶음의 패키지 이름에는 `/`가 없다.
pub(crate) const PATCH_FILE: &str = "os-patch/iso";
/// 다른 노드의 첫 답·다음 조각을 기다리는 시간
const PEER_TIMEOUT: Duration = Duration::from_secs(60);
const MOUNT_TIMEOUT: Duration = Duration::from_secs(60);
/// 받은 뒤 디스크에 남길 자리
const RESERVE: u64 = 2 << 30;

/// 클러스터가 고른 패치 파일(ISO 볼륨 id)
pub(crate) fn chosen(cluster: &Cluster) -> Option<Uuid> {
    let settings = cluster.get_by_name::<SettingsSpec>(SETTINGS_NAME).ok()??;
    settings.spec.os_patches?.source
}

/// 볼륨 파일의 이 노드 경로. 풀이 이 노드의 것이 아니거나 파일이 없으면 None
fn local_path(
    cluster: &Cluster,
    node: Uuid,
    mount_root: &Path,
    volume: &Volume,
) -> Option<PathBuf> {
    let pool = cluster
        .get_by_name::<StoragePoolSpec>(&volume.spec.pool)
        .ok()??;
    if !pool_listed_on(&pool, node) {
        return None;
    }
    check_pool_root(&pool, mount_root).ok()?;
    let path = DirStorage::volume_path(&pool, mount_root, volume.id, volume.spec.format);
    path.is_file().then_some(path)
}

/// 패치 파일의 볼륨. `id`가 클러스터가 고른 것도, 끝나지 않은 게스트 패치 Task가 쓰는 것도 아니면 까닭
fn volume_of(cluster: &Cluster, id: Uuid) -> Result<Volume, String> {
    if chosen(cluster) != Some(id) && !crate::guest_patches::in_use(cluster).contains(&id) {
        return Err("this is not a patch file that is in use".into());
    }
    let volume = cluster.get::<VolumeSpec>(id).ok().flatten();
    volume
        .filter(|v| v.status.phase == VolumePhase::Ready)
        .ok_or_else(|| "the chosen patch file no longer exists".into())
}

/// 다른 노드에 쓰는 패치 파일을 준다. 쓰는 것만 준다: 다른 볼륨의 id를 넘겨도 읽지 못한다.
pub(crate) async fn serve(
    cluster: &Cluster,
    node: Uuid,
    mount_root: &Path,
    id: Uuid,
) -> Result<(DownloadHead, DownloadStream), FileRestoreFault> {
    let missing = |why: String| FileRestoreFault::new(404, "not_found", why);
    let volume = volume_of(cluster, id).map_err(missing)?;
    let path = local_path(cluster, node, mount_root, &volume)
        .ok_or_else(|| missing("this node does not have the patch file".into()))?;
    let unreadable = |e: std::io::Error| missing(format!("cannot read the patch file: {e}"));
    let file = tokio::fs::File::open(path).await.map_err(unreadable)?;
    let size = file.metadata().await.map_err(unreadable)?.len();
    let head = DownloadHead {
        name: volume.name.clone(),
        content_type: "application/octet-stream".into(),
        size: Some(size),
        format: "iso".into(),
        describe: volume.name,
    };
    Ok((head, crate::update_bundles::file_pieces(file)))
}

/// 이 노드의 패치 파일
pub struct PatchFiles {
    pub cluster: Arc<Cluster>,
    pub node: Uuid,
    /// NFS·CephFS 풀이 마운트되는 자리
    pub mount_root: PathBuf,
    /// 받은 사본과 마운트 지점을 두는 자리(root만)
    pub dir: PathBuf,
    pub peers: Option<Arc<Peers>>,
    pub mount: PathBuf,
    pub umount: PathBuf,
    /// 배포판이 저장소 키를 두는 폴더(`/etc/pki/rpm-gpg`)
    pub keys: PathBuf,
}

/// 마운트한 패치 파일. 다 쓰면 [`PatchFiles::close`]
#[derive(Debug)]
pub(crate) struct Source {
    /// 저장소 대신 이것만 쓰게 하는 패키지 관리자의 인자
    pub args: Vec<String>,
    pub advisories: bool,
    /// 파일을 만든 시각
    pub made: Option<String>,
}

impl PatchFiles {
    fn mount_point(&self) -> PathBuf {
        self.dir.join("mnt")
    }

    async fn command(&self, program: &Path, args: &[std::ffi::OsString]) -> Result<(), String> {
        let run = tokio::process::Command::new(program)
            .args(args)
            .env("LC_ALL", "C")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output();
        let name = program.file_name().unwrap_or_default().to_string_lossy();
        let out = tokio::time::timeout(MOUNT_TIMEOUT, run)
            .await
            .map_err(|_| format!("{name} did not finish in time"))?
            .map_err(|e| format!("cannot run {name}: {e}"))?;
        if out.status.success() {
            return Ok(());
        }
        Err(tail(&String::from_utf8_lossy(&out.stderr), 3))
    }

    /// 남은 마운트를 푼다. 마운트하지 않았으면 아무 일도 없다.
    pub(crate) async fn close(&self) {
        let at = self.mount_point();
        // 마운트 지점이 비어 있으면 지워진다. 마운트가 있으면 지워지지 않는다(EBUSY).
        if !at.exists() || tokio::fs::remove_dir(&at).await.is_ok() {
            return;
        }
        if let Err(e) = self.command(&self.umount, &[at.clone().into()]).await {
            tracing::warn!(error = %e, "cannot unmount the OS patch file");
        }
        let _ = tokio::fs::remove_dir(&at).await;
    }

    /// 고른 패치 파일이 없을 때: 받아 둔 사본을 치운다.
    pub(crate) async fn forget(&self) {
        self.keep_only(None).await;
    }

    /// 사본 가운데 `id`의 것만 남긴다.
    async fn keep_only(&self, id: Option<Uuid>) {
        let keep = id.map(|id| format!("{id}.iso"));
        let Ok(mut entries) = tokio::fs::read_dir(&self.dir).await else {
            return;
        };
        while let Ok(Some(e)) = entries.next_entry().await {
            let name = e.file_name().to_string_lossy().into_owned();
            let ours = name.ends_with(".iso") || name.ends_with(".part");
            if ours && Some(&name) != keep.as_ref() {
                let _ = tokio::fs::remove_file(e.path()).await;
            }
        }
    }

    /// 고른 패치 파일 `id`를 마운트하고 이 OS의 저장소를 찾는다.
    pub(crate) async fn open(&self, id: Uuid, os: &OsName) -> Result<Source, String> {
        let volume = volume_of(&self.cluster, id)?;
        crate::update_bundles::private_dir(&self.dir)
            .await
            .map_err(|e| format!("cannot use {}: {e}", self.dir.display()))?;
        let file = match local_path(&self.cluster, self.node, &self.mount_root, &volume) {
            Some(path) => {
                self.keep_only(None).await;
                path
            }
            None => {
                self.keep_only(Some(id)).await;
                self.copy(&volume).await?
            }
        };
        self.close().await;
        let at = self.mount_point();
        tokio::fs::create_dir(&at)
            .await
            .map_err(|e| format!("the patch file is still in use: {e}"))?;
        let source = match self
            .command(&self.mount, &mount_args(&file, &at, true))
            .await
        {
            Err(e) => Err(format!("cannot open the patch file {:?}: {e}", volume.name)),
            Ok(()) => self.repositories(&at, os).await,
        };
        if source.is_err() {
            self.close().await;
        }
        source
    }

    async fn repositories(&self, at: &Path, os: &OsName) -> Result<Source, String> {
        let made = made_at(at);
        match find_repos(at, os)? {
            Repos::Dnf(dirs) => Ok(Source {
                made,
                advisories: has_advisories(&dirs),
                args: dnf_source_args(&dirs, &rpm_keys(&self.keys)),
            }),
            Repos::Apt(repos) => {
                let apt = self.dir.join("apt");
                let lists = apt.join("lists");
                let sources = apt.join("sources.list");
                let write = async {
                    // 앞 파일의 목록이 남아 섞이지 않게 비우고 시작한다.
                    let _ = tokio::fs::remove_dir_all(&apt).await;
                    tokio::fs::create_dir_all(lists.join("partial")).await?;
                    tokio::fs::write(&sources, apt_sources(&repos, apt_keyring(os))).await
                };
                write
                    .await
                    .map_err(|e| format!("cannot prepare the patch file: {e}"))?;
                Ok(Source {
                    made,
                    args: apt_source_args(&sources, &lists),
                    // 보안 저장소의 이름으로 안다.
                    advisories: repos.iter().any(|r| r.release.ends_with("-security")),
                })
            }
        }
    }

    /// 패치 파일 `id`의 이 노드 경로. 풀이 보이지 않으면 받아 둔다(마운트하지 않는다 — 게스트에 디스크로 붙인다).
    pub(crate) async fn path(&self, id: Uuid) -> Result<PathBuf, String> {
        let volume = volume_of(&self.cluster, id)?;
        if let Some(path) = local_path(&self.cluster, self.node, &self.mount_root, &volume) {
            return Ok(path);
        }
        crate::update_bundles::private_dir(&self.dir)
            .await
            .map_err(|e| format!("cannot use {}: {e}", self.dir.display()))?;
        self.copy(&volume).await
    }

    /// 가진 노드에서 받은 사본의 경로. 이미 받았으면 그대로 쓴다.
    async fn copy(&self, volume: &Volume) -> Result<PathBuf, String> {
        let path = self.dir.join(format!("{}.iso", volume.id));
        if path.is_file() {
            return Ok(path);
        }
        let peers = self
            .peers
            .as_ref()
            .ok_or("this node cannot reach other nodes")?;
        let pool = self
            .cluster
            .get_by_name::<StoragePoolSpec>(&volume.spec.pool)
            .map_err(|e| e.to_string())?
            .ok_or("the storage pool of the patch file no longer exists")?;
        let nodes = self
            .cluster
            .list::<NodeSpec>()
            .map_err(|e| e.to_string())?
            .1;
        let mut last = format!("no online node can read storage pool {:?}", pool.name);
        for from in &nodes {
            if from.id == self.node || !from.status.online || !pool_usable_on(&pool, from) {
                continue;
            }
            match self.fetch(peers, from.id, volume.id, &path).await {
                Ok(()) => return Ok(path),
                Err(e) => last = format!("cannot copy the patch file from {}: {e}", from.name),
            }
        }
        Err(last)
    }

    async fn fetch(&self, peers: &Peers, from: Uuid, id: Uuid, to: &Path) -> Result<(), String> {
        let addr = self
            .cluster
            .members()
            .addr(NodeId(from))
            .map(str::to_string);
        let addr = addr.ok_or("the node has left the cluster")?;
        let request = UpdateBundleFileRequest {
            bundle: id,
            file: PATCH_FILE.into(),
        };
        let (head, mut pieces) = peers
            .update_bundle_file(NodeId(from), &addr, request, PEER_TIMEOUT)
            .await
            .map_err(|f| f.message)?;
        let size = head.size.ok_or("the node did not tell the size")?;
        if crate::audit::free_bytes(&self.dir)
            .is_some_and(|free| free < size.saturating_add(RESERVE))
        {
            return Err(format!(
                "not enough free disk space in {} for {} MiB",
                self.dir.display(),
                size >> 20
            ));
        }
        let part = to.with_extension("part");
        let received = async {
            let mut out = tokio::fs::File::create(&part)
                .await
                .map_err(|e| e.to_string())?;
            let mut got = 0u64;
            loop {
                match tokio::time::timeout(PEER_TIMEOUT, pieces.recv()).await {
                    Err(_) => return Err("the transfer stalled".to_string()),
                    Ok(None) => return Err("the transfer broke off".into()),
                    Ok(Some(Err(e))) => return Err(e),
                    Ok(Some(Ok(DownloadPiece::Data(b)))) => {
                        got += b.len() as u64;
                        if got > size {
                            return Err("the file is larger than announced".into());
                        }
                        out.write_all(&b).await.map_err(|e| e.to_string())?;
                    }
                    Ok(Some(Ok(DownloadPiece::Done { .. }))) if got == size => {
                        return out.sync_all().await.map_err(|e| e.to_string());
                    }
                    Ok(Some(Ok(DownloadPiece::Done { .. }))) => {
                        return Err("the file is smaller than announced".into());
                    }
                }
            }
        }
        .await;
        let done = match received {
            Ok(()) => tokio::fs::rename(&part, to)
                .await
                .map_err(|e| e.to_string()),
            Err(e) => Err(e),
        };
        if done.is_err() {
            let _ = tokio::fs::remove_file(&part).await;
        }
        done
    }
}
