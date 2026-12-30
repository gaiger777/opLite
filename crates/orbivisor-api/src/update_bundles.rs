//! 업데이트 묶음(계획 152): `POST /update-bundles`가 서명한 묶음 파일을 받아 노드마다 준비(맞는 패키지 가져오기·확인·설치 시험)를
//! 시키고, 클러스터 업그레이드(`packages: file`)가 준비한 패키지를 깐다.
//!
//! 믿는 것은 서명뿐이다. 받는 노드는 파일 맨 앞의 목록·서명을 확인하기 전에는 패키지를 쓰지 않고, 다른 노드는 Raft의 목록을 자기
//! 키([`AppState::advisory_key`] — 릴리스 키 또는 `[security] advisory_public_key`)로 다시 확인한 뒤 해시로 받은 파일을 본다.
//! 깔기 바로 앞에도 다시 본다. 확인을 건너뛰는 길은 없다.
//!
//! 자리는 `{data_dir}/updates/<묶음 id>/<파일>`(0700)이다. 쓰다 만 것은 `.part-…`에 두고, 리소스가 없는 디렉터리는 [`sweep`]가
//! 지운다.

use std::collections::BTreeMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::body::{Body, BodyDataStream};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use bytes::Bytes;
use futures_util::StreamExt;
use orbivisor_cluster::types::{NodeId, Rejection};
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_peer::file_restore::{DownloadHead, DownloadPiece, DownloadStream, FileRestoreFault};
use orbivisor_peer::{Peers, UpdateBundleFileRequest, UpdateBundleSource};
use orbivisor_types::node::{NodeSpec, UPDATE_BUNDLES, UPGRADE_ROLLBACK};
use orbivisor_types::resource::Resource;
use orbivisor_types::task::{TaskOp, TaskSpec};
use orbivisor_types::update_bundle::{
    BundleError, BundleManifest, BundleNode, BundlePackage, MANIFEST_NAME, MAX_BUNDLES,
    MAX_MANIFEST, PackageKind, ROLLBACK_FLOOR, RollbackSeen, SIGNATURE_NAME, UpdateBundle,
    UpdateBundleSpec, os_targets, verify,
};
use orbivisor_types::upgrade::ClusterUpgradeSpec;
use orbivisor_types::version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::cluster::{missing_feature, require_feature};
use crate::error::{ApiError, Json};
use crate::resources::lookup;
use crate::state::AppState;
use crate::tasks::create_task;
use crate::updates::{LOCK_TIMEOUT, Updates, sh_quote, tail};

/// 묶음을 받은 뒤 남아 있어야 하는 공간
const RESERVE: u64 = 1 << 30;
const BLOCK: usize = 512;
/// 마지막 패키지 뒤에 받는 0(tar의 끝 채움) 한도
const MAX_TRAILER: usize = 64 << 10;
/// 거절한 뒤 읽어 버리는 본문 한도
const MAX_DISCARD: usize = 512 << 20;
/// 노드 사이 한 조각
const CHUNK: usize = 1 << 20;
/// 다른 노드의 첫 답·다음 조각을 기다리는 시간
const PEER_TIMEOUT: Duration = Duration::from_secs(60);
/// 설치 시험 명령의 한도
const TEST_TIMEOUT: Duration = Duration::from_secs(180);
/// 남은 디렉터리를 치우는 간격
const SWEEP_EVERY: Duration = Duration::from_secs(3600);

/// 이 노드가 가진 묶음 파일. API·Task·노드 사이 서버가 함께 쓴다.
pub struct BundleFiles {
    pub(crate) cluster: Arc<Cluster>,
    root: PathBuf,
    /// 받기·치우기는 한 번에 하나(치우기가 아직 리소스가 없는 새 디렉터리를 지우지 않게)
    writing: tokio::sync::Mutex<()>,
    /// OS 패치 파일(계획 199)도 준다: 이 노드와 NFS 풀의 마운트 자리
    pools: Option<(Uuid, PathBuf)>,
}

impl BundleFiles {
    pub fn new(cluster: Arc<Cluster>, root: PathBuf) -> Self {
        Self {
            cluster,
            root,
            writing: tokio::sync::Mutex::new(()),
            pools: None,
        }
    }

    /// 고른 OS 패치 파일(ISO 볼륨)도 다른 노드에 준다.
    pub fn with_patch_files(mut self, node: Uuid, mount_root: PathBuf) -> Self {
        self.pools = Some((node, mount_root));
        self
    }

    pub fn root(&self) -> &FsPath {
        &self.root
    }

    pub(crate) fn dir(&self, bundle: Uuid) -> PathBuf {
        self.root.join(bundle.to_string())
    }

    pub(crate) fn path(&self, bundle: Uuid, package: &BundlePackage) -> PathBuf {
        self.dir(bundle).join(&package.file)
    }

    async fn make_dir(&self, dir: &FsPath) -> std::io::Result<()> {
        private_dir(&self.root).await?;
        private_dir(dir).await
    }

    /// 리소스가 없는 묶음 디렉터리와 쓰다 만 것을 지운다. 받는 중이면 다음에 한다.
    pub async fn sweep(&self) {
        let Ok(_guard) = self.writing.try_lock() else {
            return;
        };
        let Ok(mut entries) = tokio::fs::read_dir(&self.root).await else {
            return;
        };
        let mut found = Vec::new();
        while let Ok(Some(e)) = entries.next_entry().await {
            found.push(e);
        }
        // 디렉터리를 먼저 본다: 준비가 만든 디렉터리는 그때 이미 리소스가 있다(거꾸로 보면 그 사이에 만든 것을 지운다).
        let Ok((_, bundles)) = self.cluster.list::<UpdateBundleSpec>() else {
            return;
        };
        for e in found {
            let name = e.file_name().to_string_lossy().into_owned();
            // 이 모듈이 만드는 이름(묶음 id, `.part-<묶음 id>`)만 지운다.
            let Ok(id) = name.strip_prefix(".part-").unwrap_or(&name).parse::<Uuid>() else {
                continue;
            };
            if !name.starts_with(".part-") && bundles.iter().any(|b| b.id == id) {
                remove_old_checks(&e.path()).await;
            } else {
                tracing::info!(path = %e.path().display(), "removing a leftover update bundle");
                if let Err(e) = tokio::fs::remove_dir_all(e.path()).await {
                    tracing::warn!(error = %e, "cannot remove a leftover update bundle");
                }
            }
        }
    }

    /// 켜질 때와 [`SWEEP_EVERY`]마다 치운다.
    pub async fn sweep_every(self: Arc<Self>) {
        loop {
            self.sweep().await;
            tokio::time::sleep(SWEEP_EVERY).await;
        }
    }
}

/// 다른 노드가 자기 패키지를 가져간다. 목록에 있는 이름만 주므로 경로를 넘길 수 없다.
#[async_trait]
impl UpdateBundleSource for BundleFiles {
    async fn file(
        &self,
        req: UpdateBundleFileRequest,
    ) -> Result<(DownloadHead, DownloadStream), FileRestoreFault> {
        if let Some((node, root)) = &self.pools
            && req.file == crate::os_patch_files::PATCH_FILE
        {
            return crate::os_patch_files::serve(&self.cluster, *node, root, req.bundle).await;
        }
        let missing = || {
            FileRestoreFault::new(
                404,
                "not_found",
                format!("this node does not have update package {:?}", req.file),
            )
        };
        let package = self
            .cluster
            .get::<UpdateBundleSpec>(req.bundle)
            .ok()
            .flatten()
            .and_then(|b| b.spec.shown())
            .and_then(|m| m.packages.into_iter().find(|p| p.file == req.file))
            .ok_or_else(missing)?;
        let file = tokio::fs::File::open(self.path(req.bundle, &package))
            .await
            .map_err(|_| missing())?;
        let head = DownloadHead {
            name: package.file.clone(),
            content_type: "application/octet-stream".into(),
            size: Some(package.size),
            format: package.kind.as_str().into(),
            describe: package.file,
        };
        Ok((head, file_pieces(file)))
    }
}

/// 파일을 조각으로 흘린다. 받는 쪽이 흐름을 버리면 그만둔다.
pub(crate) fn file_pieces(mut file: tokio::fs::File) -> DownloadStream {
    let (tx, rx) = tokio::sync::mpsc::channel(4);
    tokio::spawn(async move {
        loop {
            let mut buf = vec![0; CHUNK];
            let piece = match file.read(&mut buf).await {
                Ok(0) => {
                    let _ = tx.send(Ok(DownloadPiece::Done { entries: 1 })).await;
                    return;
                }
                Ok(n) => {
                    buf.truncate(n);
                    Ok(DownloadPiece::Data(buf.into()))
                }
                Err(e) => Err(e.to_string()),
            };
            let failed = piece.is_err();
            if tx.send(piece).await.is_err() || failed {
                return;
            }
        }
    });
    rx
}

pub(crate) async fn private_dir(dir: &FsPath) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    tokio::fs::create_dir_all(dir).await?;
    tokio::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).await
}

// ---- 받기 ----

/// 요청 본문을 정한 만큼씩 읽는다. `idle` 동안 오지 않으면 끊는다.
struct Incoming {
    body: BodyDataStream,
    left: Bytes,
    idle: Duration,
}

impl Incoming {
    /// 거절한 본문의 나머지를 읽어 버린다(한도까지, 끊기거나 멈추면 그만).
    async fn discard(&mut self) {
        let mut seen = 0;
        while seen < MAX_DISCARD
            && let Ok(Some(piece)) = self.piece(CHUNK).await
        {
            seen += piece.len();
        }
    }

    /// 다음 바이트들(많아야 `max`). 본문이 끝났으면 `None`
    async fn piece(&mut self, max: usize) -> Result<Option<Bytes>, ApiError> {
        while self.left.is_empty() {
            match tokio::time::timeout(self.idle, self.body.next()).await {
                Err(_) => {
                    return Err(ApiError::new(
                        StatusCode::REQUEST_TIMEOUT,
                        "upload_stalled",
                        "the upload stopped sending data",
                    ));
                }
                Ok(None) => return Ok(None),
                Ok(Some(Err(e))) => {
                    return Err(ApiError::bad_request(format!("the upload broke off: {e}")));
                }
                Ok(Some(Ok(b))) => self.left = b,
            }
        }
        Ok(Some(self.left.split_to(self.left.len().min(max))))
    }

    /// 꼭 `n`바이트(작은 것 — 머리·목록)
    async fn exact(&mut self, n: usize) -> Result<Vec<u8>, ApiError> {
        let mut out = Vec::with_capacity(n);
        while out.len() < n {
            let piece = self.piece(n - out.len()).await?.ok_or_else(cut_short)?;
            out.extend_from_slice(&piece);
        }
        Ok(out)
    }

    /// 다음 항목의 머리. 이름과 크기
    async fn header(&mut self) -> Result<(String, u64), ApiError> {
        let block = self.exact(BLOCK).await?;
        entry(&block).ok_or_else(|| {
            invalid("the file is not an Orbivisor update bundle (an unexpected tar entry)")
        })
    }

    async fn padding(&mut self, size: u64) -> Result<(), ApiError> {
        let pad = (size.next_multiple_of(BLOCK as u64) - size) as usize;
        self.exact(pad).await.map(drop)
    }

    /// 이름이 `name`이고 `max`바이트까지인 작은 항목
    async fn small(&mut self, name: &str, max: usize) -> Result<Vec<u8>, ApiError> {
        let (found, size) = self.header().await?;
        if found != name {
            return Err(invalid(format!(
                "the bundle must hold {name} here, not {found:?}"
            )));
        }
        if size > max as u64 {
            return Err(invalid(format!("{name} is larger than {max} bytes")));
        }
        let data = self.exact(size as usize).await?;
        self.padding(size).await?;
        Ok(data)
    }
}

/// tar 머리 한 블록 → 이름과 크기. 보통 파일만(링크·디렉터리·확장 머리·앞붙임 이름은 `None`)
fn entry(block: &[u8]) -> Option<(String, u64)> {
    let text = |r: std::ops::Range<usize>| {
        let field = &block[r];
        let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
        std::str::from_utf8(&field[..end]).ok()
    };
    let octal = |r| u64::from_str_radix(text(r)?.trim_matches(' '), 8).ok();
    let sum: u64 = block
        .iter()
        .enumerate()
        .map(|(i, &b)| {
            if (148..156).contains(&i) {
                32
            } else {
                u64::from(b)
            }
        })
        .sum();
    if octal(148..156)? != sum || !matches!(block[156], b'0' | 0) {
        return None;
    }
    // GNU tar의 머리("ustar  ")는 앞붙임 칸을 다른 데 쓰지만 보통 파일이면 비어 있다.
    if &block[257..262] != b"ustar" || block[345] != 0 {
        return None;
    }
    Some((text(0..100)?.to_string(), octal(124..136)?))
}

fn invalid(why: impl Into<String>) -> ApiError {
    ApiError::bad_request(why.into()).with_code("invalid_bundle")
}

fn cut_short() -> ApiError {
    invalid("the update bundle is cut short")
}

fn bundle_error(e: BundleError) -> ApiError {
    let code = match e {
        BundleError::BadSignature => "bad_signature",
        BundleError::Invalid(_) => "invalid_bundle",
    };
    ApiError::bad_request(e.to_string()).with_code(code)
}

fn io_error(e: std::io::Error) -> ApiError {
    crate::uploads::fs_error(e)
}

/// 쓰다 만 디렉터리. 성공하면 `keep`으로 남긴다(요청이 끊겨 버려져도 지운다).
struct Part(Option<PathBuf>);

impl Drop for Part {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take() {
            tokio::spawn(async move {
                let _ = tokio::fs::remove_dir_all(dir).await;
            });
        }
    }
}

/// 노드 하나의 준비 상태(보기)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct UpdateBundleNodeView {
    pub node: Uuid,
    pub name: String,
    /// `ready`·`failed`·`preparing`·`pending`(아직 하지 않음 — 꺼져 있었던 노드)
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub error: Option<String>,
    pub files: Vec<String>,
    /// 이 판으로 내려갈 수 있는지 본 것(계획 179)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub rollback: Option<RollbackSeen>,
    /// 그 확인이 도는 중이다.
    #[serde(default)]
    #[schema(default)]
    pub checking: bool,
}

/// 올린 묶음(보기)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct UpdateBundleView {
    pub id: Uuid,
    /// 이 묶음이 올리는 판(이름과 같다)
    pub version: String,
    pub created_at: String,
    pub notes: String,
    pub size: u64,
    pub packages: Vec<BundlePackage>,
    /// 올린 때(유닉스 초)
    pub uploaded_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub uploaded_by: Option<String>,
    /// 위트니스가 아닌 노드마다(이름 순)
    pub nodes: Vec<UpdateBundleNodeView>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct UpdateBundleList {
    /// 이 노드에 확인 키가 있는지(없으면 올리기를 거절한다)
    pub key: bool,
    /// 되돌릴 수 있는 가장 낮은 판(계획 179)
    pub rollback_floor: String,
    pub items: Vec<UpdateBundleView>,
}

fn view(cluster: &Cluster, b: &UpdateBundle) -> Result<UpdateBundleView, ApiError> {
    let m = b
        .spec
        .shown()
        .ok_or_else(|| ApiError::internal("the stored update bundle manifest is not readable"))?;
    let tasks = cluster.list::<TaskSpec>()?.1;
    let mut nodes: Vec<_> = cluster
        .list::<NodeSpec>()?
        .1
        .into_iter()
        .filter(|n| !n.spec.witness)
        .map(|n| {
            let running = |op: TaskOp| {
                tasks.iter().any(|t| {
                    t.spec.node == n.id && t.spec.op == op && !t.status.state.is_finished()
                })
            };
            let preparing = running(TaskOp::NodeUpdatePrepare { bundle: b.id });
            let seen = b.status.nodes.get(&n.id);
            UpdateBundleNodeView {
                node: n.id,
                name: n.name,
                state: match seen {
                    _ if preparing => "preparing",
                    None => "pending",
                    Some(s) if s.ready => "ready",
                    Some(_) => "failed",
                }
                .into(),
                error: seen.and_then(|s| s.error.clone()).filter(|_| !preparing),
                files: seen.map(|s| s.files.clone()).unwrap_or_default(),
                // 다른 판에서 한 확인은 지금 노드의 답이 아니다.
                rollback: seen
                    .and_then(|s| s.rollback.clone())
                    .filter(|r| Some(&r.from) == n.status.version.as_ref()),
                checking: running(TaskOp::NodeRollbackCheck { bundle: b.id }),
            }
        })
        .collect();
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(UpdateBundleView {
        id: b.id,
        size: m.bytes(),
        version: m.version,
        created_at: m.created_at,
        notes: m.notes,
        packages: m.packages,
        uploaded_at: b.spec.uploaded_at,
        uploaded_by: b.spec.uploaded_by.clone(),
        nodes,
    })
}

/// 묶음 파일의 본문(이진)
#[derive(ToSchema)]
#[schema(value_type = String, format = Binary)]
#[allow(dead_code)]
pub struct UpdateBundleFile(Vec<u8>);

/// 업데이트 묶음 파일(`.orbu`)을 올린다(201). 본문은 파일 그대로다. 서명을 이 노드의 릴리스 키로 확인한 뒤에만 패키지를 받고, 다
/// 받으면 노드마다 준비 Task(`node-update-prepare`)를 낸다. 서명이 틀리면 400 `bad_signature`, 꼴이 틀리면 400 `invalid_bundle`,
/// 키가 없으면 409 `no_release_key`, 같은 판이 있으면 409 `name_taken`, 셋을 넘으면 409 `too_many_bundles`.
#[utoipa::path(post, path = "/update-bundles", tag = "cluster",
    request_body(content = UpdateBundleFile, content_type = "application/octet-stream"),
    responses((status = 201, body = UpdateBundleView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn upload_bundle(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    body: Body,
) -> Result<(StatusCode, Json<UpdateBundleView>), ApiError> {
    let mut incoming = Incoming {
        body: body.into_data_stream(),
        left: Bytes::new(),
        idle: state.receive_idle_timeout,
    };
    let result = receive(&state, &principal, &audit, &mut incoming).await;
    if result.is_err() {
        // 본문이 남은 채 답하면 브라우저는 까닭 대신 연결 끊김만 보인다.
        incoming.discard().await;
    }
    result
}

async fn receive(
    state: &AppState,
    principal: &Principal,
    audit: &AuditNote,
    incoming: &mut Incoming,
) -> Result<(StatusCode, Json<UpdateBundleView>), ApiError> {
    let c = &state.cluster;
    require_feature(c, UPDATE_BUNDLES)?;
    let key =
        release_key(state.advisory_key).map_err(|m| ApiError::conflict("no_release_key", m))?;
    let files = state.update_bundles.clone();
    let _writing = files.writing.try_lock().map_err(|_| {
        ApiError::conflict(
            "upload_busy",
            "this node is receiving another update bundle",
        )
    })?;
    if c.list::<UpdateBundleSpec>()?.1.len() >= MAX_BUNDLES {
        return Err(ApiError::conflict(
            "too_many_bundles",
            format!("the cluster keeps {MAX_BUNDLES} update bundles; delete one first"),
        ));
    }
    let manifest = incoming.small(MANIFEST_NAME, MAX_MANIFEST).await?;
    let signature = incoming.small(SIGNATURE_NAME, 64).await?;
    let m = verify(&manifest, &signature, &key).map_err(bundle_error)?;
    if c.get_by_name::<UpdateBundleSpec>(&m.version)?.is_some() {
        return Err(ApiError::conflict(
            "name_taken",
            format!("an update bundle for {} is already uploaded", m.version),
        ));
    }
    let id = Uuid::now_v7();
    let part = files.root.join(format!(".part-{id}"));
    files.make_dir(&part).await.map_err(io_error)?;
    let mut guard = Part(Some(part.clone()));
    if let Some(free) = crate::audit::free_bytes(&part)
        && free < m.bytes() + RESERVE
    {
        return Err(io_error(std::io::ErrorKind::StorageFull.into()));
    }
    for p in &m.packages {
        let (name, size) = incoming.header().await?;
        if name != p.file || size != p.size {
            return Err(invalid(format!(
                "the bundle holds {name:?} ({size} bytes) where the manifest lists {:?} ({} bytes)",
                p.file, p.size
            )));
        }
        let mut out = PackageWriter::create(&part.join(&p.file), p)
            .await
            .map_err(io_error)?;
        while out.left > 0 {
            let max = out.left.min(CHUNK as u64) as usize;
            let piece = incoming.piece(max).await?.ok_or_else(cut_short)?;
            out.write(&piece).await.map_err(invalid)?;
        }
        out.finish().await.map_err(invalid)?;
        incoming.padding(size).await?;
    }
    let mut trailer = 0;
    while let Some(rest) = incoming.piece(CHUNK).await? {
        trailer += rest.len();
        if trailer > MAX_TRAILER || rest.iter().any(|&b| b != 0) {
            return Err(invalid("the bundle holds data after its last package"));
        }
    }
    let dir = files.dir(id);
    tokio::fs::rename(&part, &dir).await.map_err(io_error)?;
    guard.0 = Some(dir.clone());
    let manifest = String::from_utf8(manifest).map_err(|_| invalid("the manifest is not UTF-8"))?;
    let digest = hex::encode(Sha256::digest(manifest.as_bytes()));
    let mut bundle: UpdateBundle = Resource::new(
        m.version.clone(),
        UpdateBundleSpec {
            manifest,
            signature: hex::encode(&signature),
            node: state.node,
            uploaded_at: crate::auth::unix_now(),
            uploaded_by: Some(principal.name.clone()),
        },
    );
    bundle.id = id;
    // 여기부터는 요청이 끊기거나 답을 모르게 끝나도 리소스가 생겼을 수 있다 — 디렉터리를 남긴다(리소스가 없으면 치우기가 지운다).
    guard.0 = None;
    bundle.revision = match c.create(&bundle).await {
        Ok(revision) => revision,
        Err(e) => {
            if matches!(e, ClusterError::Rejected(_)) {
                guard.0 = Some(dir);
            }
            return Err(e.into());
        }
    };
    audit.detail(format!(
        "update-bundle upload {} sha256={digest}",
        m.version
    ));
    // 묶음은 이미 올라갔다: 준비를 시키지 못한 노드는 `pending`으로 보이고 다시 준비할 수 있다.
    if let Err(e) = prepare_all(state, &bundle).await {
        tracing::warn!(error = %e.message, "cannot start preparing the uploaded update bundle");
    }
    Ok((StatusCode::CREATED, Json(view(c, &bundle)?)))
}

fn release_key(key: Option<[u8; 32]>) -> Result<[u8; 32], String> {
    key.ok_or_else(|| {
        "no release public key: this build has no release key and [security] advisory_public_key is not set".into()
    })
}

/// 준비되지 않은 켜진 노드마다 준비 Task를 낸다(이미 도는 노드는 뺀다).
async fn prepare_all(state: &AppState, bundle: &UpdateBundle) -> Result<(), ApiError> {
    let c = &state.cluster;
    for n in view(c, bundle)?.nodes {
        let online = c
            .get::<NodeSpec>(n.node)?
            .is_some_and(|node| node.status.online);
        if online && matches!(n.state.as_str(), "pending" | "failed") {
            let op = TaskOp::NodeUpdatePrepare { bundle: bundle.id };
            create_task(c, op, n.node, n.node).await?;
        }
    }
    Ok(())
}

/// 올린 묶음(새것부터)과 노드마다의 준비, 이 노드에 확인 키가 있는지. 되돌리기 확인에서 나온 기록의 이름은 관리자만 보고, 다른 사용자는
/// 수(`more`)만 본다.
#[utoipa::path(get, path = "/update-bundles", tag = "cluster",
    responses((status = 200, body = UpdateBundleList), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_bundles(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<UpdateBundleList>, ApiError> {
    let mut bundles = state.cluster.list::<UpdateBundleSpec>()?.1;
    bundles.sort_by_key(|b| std::cmp::Reverse(b.id));
    let mut items = bundles
        .iter()
        .map(|b| view(&state.cluster, b))
        .collect::<Result<Vec<_>, _>>()?;
    if !crate::rollback_check::sees_names(&state, &principal) {
        let nodes = items.iter_mut().flat_map(|b| &mut b.nodes);
        for r in nodes.filter_map(|n| n.rollback.as_mut()?.report.as_mut()) {
            r.more += r.problems.len() as u64;
            r.problems.clear();
        }
    }
    Ok(Json(UpdateBundleList {
        key: state.advisory_key.is_some(),
        rollback_floor: ROLLBACK_FLOOR.into(),
        items,
    }))
}

/// 준비하지 못했거나 꺼져 있던 노드에 준비를 다시 시킨다(202).
#[utoipa::path(post, path = "/update-bundles/{key}/actions/prepare", tag = "cluster",
    params(("key" = String, Path, description = "id or version")),
    responses((status = 202, body = UpdateBundleView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn prepare_bundle(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<(StatusCode, Json<UpdateBundleView>), ApiError> {
    let bundle = lookup::<UpdateBundleSpec>(&state.cluster, &key)?;
    prepare_all(&state, &bundle).await?;
    audit.detail(format!("update-bundle prepare {}", bundle.name));
    Ok((StatusCode::ACCEPTED, Json(view(&state.cluster, &bundle)?)))
}

/// 이 묶음의 판으로 내려갈 수 있는지, 더 새 판을 도는 켜진 노드마다 확인을 시킨다(202, 계획 179). 상태 백업이 설정돼 있으면 하나
/// 만든다. 더 새 판을 도는 켜진 노드가 없으면 409 `rollback_not_older`.
#[utoipa::path(post, path = "/update-bundles/{key}/actions/check-rollback", tag = "cluster",
    params(("key" = String, Path, description = "id or version")),
    responses((status = 202, body = UpdateBundleView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn check_bundle_rollback(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<(StatusCode, Json<UpdateBundleView>), ApiError> {
    let c = &state.cluster;
    require_feature(c, UPGRADE_ROLLBACK)?;
    let bundle = lookup::<UpdateBundleSpec>(c, &key)?;
    let newer: Vec<Uuid> = c
        .list::<NodeSpec>()?
        .1
        .into_iter()
        .filter(|n| !n.spec.witness && n.status.online)
        .filter(|n| {
            n.status
                .version
                .as_deref()
                .is_some_and(|v| version::compare(&bundle.name, v).is_lt())
        })
        .map(|n| n.id)
        .collect();
    if newer.is_empty() {
        return Err(ApiError::conflict(
            "rollback_not_older",
            format!("no online node runs a version newer than {}", bundle.name),
        ));
    }
    for n in view(c, &bundle)?.nodes {
        if newer.contains(&n.node) && !n.checking {
            let op = TaskOp::NodeRollbackCheck { bundle: bundle.id };
            create_task(c, op, n.node, n.node).await?;
        }
    }
    // 백업이 없어도 확인은 한다: 업그레이드 점검이 `state_backup`으로 알린다.
    if let Err(e) = crate::state_backup::start(&state).await {
        tracing::info!(error = %e.message, "no state backup was started with the rollback check");
    }
    audit.detail(format!("update-bundle check-rollback {}", bundle.name));
    Ok((StatusCode::ACCEPTED, Json(view(c, &bundle)?)))
}

/// 묶음을 지운다(노드의 파일은 곧 치운다). 끝나지 않은 클러스터 업그레이드가 쓰면 409 `bundle_in_use`.
#[utoipa::path(delete, path = "/update-bundles/{key}", tag = "cluster",
    params(("key" = String, Path, description = "id or version")),
    responses((status = 204), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_bundle(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<StatusCode, ApiError> {
    let c = &state.cluster;
    let bundle = lookup::<UpdateBundleSpec>(c, &key)?;
    if let Some(u) = c
        .list::<ClusterUpgradeSpec>()?
        .1
        .iter()
        .find(|u| u.spec.bundle == Some(bundle.id) && !u.status.state.is_finished())
    {
        return Err(ApiError::conflict(
            "bundle_in_use",
            format!("cluster upgrade {:?} is using this update bundle", u.name),
        ));
    }
    match c.delete::<UpdateBundleSpec>(bundle.id, None).await {
        Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {}
        Err(e) => return Err(e.into()),
    }
    audit.detail(format!(
        "update-bundle delete {} sha256={}",
        bundle.name,
        hex::encode(Sha256::digest(bundle.spec.manifest.as_bytes()))
    ));
    state.update_bundles.sweep().await;
    Ok(StatusCode::NO_CONTENT)
}

/// 패키지 하나를 쓰면서 크기와 해시를 센다.
struct PackageWriter<'a> {
    file: tokio::fs::File,
    hash: Sha256,
    left: u64,
    package: &'a BundlePackage,
}

impl<'a> PackageWriter<'a> {
    async fn create(path: &FsPath, package: &'a BundlePackage) -> std::io::Result<Self> {
        Ok(Self {
            file: tokio::fs::File::create(path).await?,
            hash: Sha256::new(),
            left: package.size,
            package,
        })
    }

    async fn write(&mut self, piece: &[u8]) -> Result<(), String> {
        self.left = self
            .left
            .checked_sub(piece.len() as u64)
            .ok_or_else(|| format!("{} is larger than the manifest says", self.package.file))?;
        self.hash.update(piece);
        self.file.write_all(piece).await.map_err(|e| e.to_string())
    }

    async fn finish(self) -> Result<(), String> {
        let file = &self.package.file;
        if self.left != 0 {
            return Err(format!("{file} is cut short"));
        }
        if hex::encode(self.hash.finalize()) != self.package.sha256 {
            return Err(format!("{file} does not match the signed manifest"));
        }
        self.file.sync_all().await.map_err(|e| e.to_string())
    }
}

/// 파일이 목록의 크기·해시와 같은지
pub(crate) async fn intact(path: &FsPath, package: &BundlePackage) -> bool {
    let Ok(mut file) = tokio::fs::File::open(path).await else {
        return false;
    };
    let mut hash = Sha256::new();
    let mut size = 0u64;
    let mut buf = vec![0; CHUNK];
    loop {
        match file.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                size += n as u64;
                hash.update(&buf[..n]);
            }
            Err(_) => return false,
        }
    }
    size == package.size && hex::encode(hash.finalize()) == package.sha256
}

// ---- 노드에서 준비하고 깔기 ----

/// 꾸러미가 싣는 RPM 서명 공개 키(계획 169, `packaging/rpm/build-rpm.sh`)
pub const RPM_KEY: &str = "/usr/share/orbivisor/keys/RPM-GPG-KEY-orbivisor";

/// 이 노드에 묶음을 준비하고 까는 것
pub struct BundleInstaller {
    pub files: Arc<BundleFiles>,
    pub peers: Option<Arc<Peers>>,
    pub tools: BundleTools,
}

/// 받아 둔 묶음을 확인하고 까는 도구. 클러스터에 붙지 않으므로 데몬이 멈춘 노드(`orbivisord rollback-local`)에서도 쓴다.
pub struct BundleTools {
    /// 묶음마다의 폴더를 두는 곳([`BundleFiles`]의 것과 같다)
    pub root: PathBuf,
    pub key: Option<[u8; 32]>,
    /// 일시 유닛을 띄우고 이어 보는 것(apt가 없는 노드에도 있다)
    pub units: Arc<Updates>,
    /// `rpmkeys`는 이 옆의 것을 쓴다.
    pub rpm: PathBuf,
    /// 지금 깔린 판의 꾸러미가 실어 온 RPM 서명 공개 키([`RPM_KEY`]). 없으면(서명 전의 판) RPM 서명을 보지 않는다.
    pub rpm_key: PathBuf,
    pub os_release: PathBuf,
    /// 이 노드가 도는 판과 그 데이터 형식
    pub build: String,
    pub data_format: u32,
    /// 지금 판의 `check-state`를 돌릴 실행 파일(패키지를 바꾼 뒤에도 도는 판 그대로인 `/proc/self/exe`)
    pub exe: PathBuf,
    /// 앞 판 확인(계획 179)에 넣을 설정 파일과 로컬 기록
    pub local: Option<Arc<dyn crate::rollback_check::LocalState>>,
}

/// 이 노드에 깔 것: 목록과 맞는 패키지들(종류는 하나)
pub(crate) struct Plan {
    pub manifest: BundleManifest,
    pub packages: Vec<BundlePackage>,
    pub kind: PackageKind,
}

impl BundleTools {
    pub(crate) fn path(&self, bundle: Uuid, package: &BundlePackage) -> PathBuf {
        self.root.join(bundle.to_string()).join(&package.file)
    }

    /// 이 노드가 도는 판보다 낮은지(내려가기)
    pub(crate) fn is_older(&self, version: &str) -> bool {
        version::compare(version, &self.build).is_lt()
    }

    /// 서명을 이 노드의 키로 다시 확인하고, 판과 맞는 패키지를 본다.
    pub(crate) fn plan(&self, bundle: &UpdateBundle) -> Result<Plan, String> {
        let manifest = bundle
            .spec
            .verified(&release_key(self.key)?)
            .map_err(|e| e.to_string())?;
        if self.is_older(&manifest.version)
            && version::compare(&manifest.version, ROLLBACK_FLOOR).is_lt()
        {
            return Err(format!(
                "this node runs {}, which cannot go back below {ROLLBACK_FLOOR}",
                self.build
            ));
        }
        let os = std::fs::read_to_string(&self.os_release).unwrap_or_default();
        let targets = os_targets(&os);
        let arch = std::env::consts::ARCH;
        let packages: Vec<_> = manifest.pick(&targets, arch).into_iter().cloned().collect();
        let Some(kind) = packages.first().map(|p| p.kind) else {
            return Err(format!(
                "the bundle has no package for this node ({}, {arch})",
                targets.first().map_or("unknown OS", String::as_str)
            ));
        };
        if packages.iter().any(|p| p.kind != kind) {
            return Err("the bundle lists both deb and rpm packages for this node".into());
        }
        Ok(Plan {
            manifest,
            packages,
            kind,
        })
    }

    fn quoted(&self, bundle: Uuid, plan: &Plan) -> String {
        plan.packages
            .iter()
            .map(|p| sh_quote(&self.path(bundle, p).display().to_string()))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// RPM의 서명을 이 판이 실어 온 키로만 확인한다(계획 169). 노드의 rpm DB에 있는 다른 키(배포판·EPEL)는 보지 않는다.
    pub(crate) async fn check_signatures(&self, bundle: Uuid, plan: &Plan) -> Result<(), String> {
        let has_key = self
            .rpm_key
            .try_exists()
            .map_err(|e| format!("cannot read {}: {e}", self.rpm_key.display()))?;
        if !has_key {
            return Ok(());
        }
        // 종류는 묶음의 목록이 정한다: deb라고 적어 이 확인을 피하지 못하게 한다.
        if plan.kind != PackageKind::Rpm {
            return Err("this node takes only signed rpm packages".into());
        }
        let db = self
            .root
            .join(bundle.to_string())
            .join(format!(".rpmdb-{}", Uuid::new_v4()));
        private_dir(&db)
            .await
            .map_err(|e| format!("cannot create {}: {e}", db.display()))?;
        let checked = async {
            self.rpmkeys(&db, &["--import".as_ref(), self.rpm_key.as_os_str()])
                .await
                .map_err(|e| format!("cannot read {}: {e}", self.rpm_key.display()))?;
            for p in &plan.packages {
                let file = self.path(bundle, p);
                self.rpmkeys(
                    &db,
                    &[
                        "--define".as_ref(),
                        "_pkgverify_level all".as_ref(),
                        "-Kv".as_ref(),
                        file.as_os_str(),
                    ],
                )
                .await
                .map_err(|e| {
                    format!(
                        "{} is not signed with the package key of the installed version: {e}",
                        p.file
                    )
                })?;
            }
            Ok(())
        }
        .await;
        let _ = tokio::fs::remove_dir_all(&db).await;
        checked
    }

    async fn rpmkeys(&self, db: &FsPath, args: &[&std::ffi::OsStr]) -> Result<(), String> {
        let program = self.rpm.with_file_name("rpmkeys");
        let run = tokio::process::Command::new(&program)
            .arg("--dbpath")
            .arg(db)
            .args(args)
            .env("LANG", "C")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output();
        let out = tokio::time::timeout(TEST_TIMEOUT, run)
            .await
            .map_err(|_| "rpmkeys did not finish in time".to_string())?
            .map_err(|e| format!("cannot run {}: {e}", program.display()))?;
        if out.status.success() {
            return Ok(());
        }
        // `-K`는 까닭을 표준 출력에 쓴다.
        let text = [out.stdout, out.stderr].concat();
        Err(tail(&String::from_utf8_lossy(&text), 10))
    }

    /// 깔 수 있는지 시험한다(서명·의존성·충돌·디스크). 네트워크에서 받지 않으므로 모자란 의존성은 여기서 이름과 함께 실패한다.
    pub(crate) async fn test_install(&self, bundle: Uuid, plan: &Plan) -> Result<(), String> {
        self.check_signatures(bundle, plan).await?;
        let older = self.is_older(&plan.manifest.version);
        let (program, args): (&FsPath, &[&str]) = match plan.kind {
            PackageKind::Rpm => (&self.rpm, &["-U", "--test", "--replacepkgs"]),
            PackageKind::Deb => (
                &self.units.config.apt_get,
                &[
                    "-s",
                    "-q",
                    "--no-remove",
                    "--no-install-recommends",
                    "install",
                ],
            ),
        };
        let run = tokio::process::Command::new(program)
            .args(args)
            .args(older.then(|| downgrade_flag(plan.kind)))
            .args(plan.packages.iter().map(|p| self.path(bundle, p)))
            .env("LANG", "C")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output();
        let out = tokio::time::timeout(TEST_TIMEOUT, run)
            .await
            .map_err(|_| "the install test did not finish in time".to_string())?
            .map_err(|e| format!("cannot run {}: {e}", program.display()))?;
        if !out.status.success() {
            return Err(format!(
                "the packages cannot be installed: {}",
                tail(&String::from_utf8_lossy(&out.stderr), 10)
            ));
        }
        if plan.kind == PackageKind::Deb {
            let extra: Vec<String> =
                crate::updates::parse_simulate(&String::from_utf8_lossy(&out.stdout))
                    .into_iter()
                    .map(|p| p.name)
                    .filter(|name| {
                        !plan
                            .packages
                            .iter()
                            .any(|p| p.file.starts_with(&format!("{name}_")))
                    })
                    .collect();
            if !extra.is_empty() {
                return Err(format!(
                    "the packages need others that are not in the bundle; install them first: {}",
                    extra.join(", ")
                ));
            }
        }
        Ok(())
    }

    /// `plan`을 까는 셸 명령
    pub(crate) fn command(&self, bundle: Uuid, plan: &Plan) -> String {
        let files = self.quoted(bundle, plan);
        let flag = if self.is_older(&plan.manifest.version) {
            format!("{} ", downgrade_flag(plan.kind))
        } else {
            String::new()
        };
        match plan.kind {
            PackageKind::Rpm => format!(
                "{} -U --replacepkgs {flag}{files}",
                sh_quote(&self.rpm.display().to_string())
            ),
            PackageKind::Deb => format!(
                "{} -y -q --no-remove --no-install-recommends -o DPkg::Lock::Timeout={LOCK_TIMEOUT} \
                 -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold install {flag}{files}",
                sh_quote(&self.units.config.apt_get.display().to_string())
            ),
        }
    }
}

impl BundleInstaller {
    fn cluster(&self) -> &Cluster {
        &self.files.cluster
    }

    /// Task `node-update-prepare`: 맞는 패키지를 가져와 확인하고 설치를 시험한다. 결과를 묶음 상태에 쓴다.
    pub(crate) async fn prepare(&self, node: Uuid, id: Uuid) -> Result<(), String> {
        let bundle = self.bundle(id)?;
        let result = self.prepare_files(node, &bundle).await;
        let mut rollback = None;
        if result.is_ok()
            && self.tools.is_older(&bundle.name)
            && missing_feature(self.cluster(), UPGRADE_ROLLBACK).is_ok_and(|m| m.is_empty())
        {
            rollback = Some(
                self.tools
                    .rollback_seen(&self.check_rollback(&bundle).await),
            );
        }
        let seen = BundleNode {
            ready: result.is_ok(),
            error: result.as_ref().err().cloned(),
            files: result.as_ref().cloned().unwrap_or_default(),
            at: crate::auth::unix_now(),
            rollback,
        };
        self.record(node, id, |n| *n = seen.clone())
            .await
            .map_err(|e| format!("cannot record the prepared update bundle: {e}"))?;
        result.map(drop)
    }

    pub(crate) fn bundle(&self, id: Uuid) -> Result<UpdateBundle, String> {
        self.cluster()
            .get::<UpdateBundleSpec>(id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "the update bundle was deleted".into())
    }

    async fn prepare_files(
        &self,
        node: Uuid,
        bundle: &UpdateBundle,
    ) -> Result<Vec<String>, String> {
        let plan = self.tools.plan(bundle)?;
        for p in &plan.packages {
            if !intact(&self.files.path(bundle.id, p), p).await {
                self.fetch(node, bundle, p).await?;
            }
        }
        // 이미 이 판이면 깔 것이 없다.
        if plan.manifest.version != self.tools.build {
            self.tools.test_install(bundle.id, &plan).await?;
        }
        Ok(plan.packages.into_iter().map(|p| p.file).collect())
    }

    /// 패키지를 받은 노드, 그다음 이미 준비한 노드에서 가져온다.
    async fn fetch(
        &self,
        node: Uuid,
        bundle: &UpdateBundle,
        package: &BundlePackage,
    ) -> Result<(), String> {
        let ready = bundle
            .status
            .nodes
            .iter()
            .filter(|(_, n)| n.ready && n.files.contains(&package.file))
            .map(|(id, _)| *id)
            .filter(|id| *id != bundle.spec.node);
        let mut last = format!("no other node holds {}", package.file);
        for from in std::iter::once(bundle.spec.node).chain(ready) {
            if from == node {
                continue;
            }
            match self.fetch_from(from, bundle.id, package).await {
                Ok(()) => return Ok(()),
                Err(e) => last = format!("cannot fetch {}: {e}", package.file),
            }
        }
        Err(last)
    }

    async fn fetch_from(
        &self,
        from: Uuid,
        bundle: Uuid,
        package: &BundlePackage,
    ) -> Result<(), String> {
        let peers = self
            .peers
            .as_ref()
            .ok_or("this node cannot reach other nodes")?;
        let addr = self
            .cluster()
            .members()
            .addr(NodeId(from))
            .map(str::to_string)
            .ok_or("the node that holds it has left the cluster")?;
        let request = UpdateBundleFileRequest {
            bundle,
            file: package.file.clone(),
        };
        let (_, mut pieces) = peers
            .update_bundle_file(NodeId(from), &addr, request, PEER_TIMEOUT)
            .await
            .map_err(|f| f.message)?;
        let dir = self.files.dir(bundle);
        self.files.make_dir(&dir).await.map_err(|e| e.to_string())?;
        if crate::audit::free_bytes(&dir).is_some_and(|free| free < package.size + RESERVE) {
            return Err("not enough free disk space".into());
        }
        // `.`으로 시작하는 이름은 목록에 없으므로 패키지와 겹치지 않는다.
        let part = dir.join(format!(".{}.part", package.file));
        let received = async {
            let mut out = PackageWriter::create(&part, package)
                .await
                .map_err(|e| e.to_string())?;
            loop {
                match tokio::time::timeout(PEER_TIMEOUT, pieces.recv()).await {
                    Err(_) => return Err("the transfer stalled".to_string()),
                    Ok(None) => return Err("the transfer broke off".into()),
                    Ok(Some(Err(e))) => return Err(e),
                    Ok(Some(Ok(DownloadPiece::Data(b)))) => out.write(&b).await?,
                    Ok(Some(Ok(DownloadPiece::Done { .. }))) => return out.finish().await,
                }
            }
        }
        .await;
        match received {
            Ok(()) => tokio::fs::rename(&part, self.files.path(bundle, package))
                .await
                .map_err(|e| e.to_string()),
            Err(e) => {
                let _ = tokio::fs::remove_file(&part).await;
                Err(e)
            }
        }
    }

    /// Task `node-package-install`: 다시 확인하고 일시 유닛에서 깐다. `resume`이면 앞 데몬이 띄운 유닛을 이어 본다.
    pub(crate) async fn install(
        &self,
        node: Uuid,
        task: Uuid,
        id: Uuid,
        (rollback, accept_loss): (bool, bool),
        resume: bool,
    ) -> Result<(), String> {
        if resume {
            // 새 데몬은 바로 이 판이므로 판이 아니라 유닛의 결과를 본다. 명령은 앞 데몬이 유닛을 띄우지 못했을 때만 다시 만든다
            // (설치 시험이 돌고 있는 rpm의 잠금을 기다리지 않게).
            return self
                .tools
                .units
                .run_bundle(
                    task,
                    true,
                    self.install_script(node, id, rollback, accept_loss),
                )
                .await;
        }
        if let Some(other) = crate::updates::other_upgrade(self.cluster(), task) {
            return Err(format!(
                "upgrade_in_progress: node {other:?} is being upgraded"
            ));
        }
        let script = self.install_script(node, id, rollback, accept_loss).await?;
        self.tools
            .units
            .run_bundle(task, false, async { Ok(script) })
            .await
    }

    /// 깔 셸 명령. 이미 이 판이어도 깐다: 앞 설치가 바이너리만 바꾸고 끊겼을 수 있고, 다시 깔아도 된다.
    async fn install_script(
        &self,
        node: Uuid,
        id: Uuid,
        rollback: bool,
        accept_loss: bool,
    ) -> Result<String, String> {
        let bundle = self.bundle(id)?;
        let plan = self.tools.plan(&bundle)?;
        let older = self.tools.is_older(&plan.manifest.version);
        if older && !rollback {
            // 업그레이드를 만든 뒤 이 노드만 더 올라갔다.
            return Err(format!(
                "this node runs {}, which is newer than the bundle ({}); start a rollback to go back",
                self.tools.build, plan.manifest.version
            ));
        }
        for p in &plan.packages {
            if !intact(&self.files.path(id, p), p).await {
                let error = format!(
                    "{} is missing or does not match the signed manifest; prepare the update bundle again",
                    p.file
                );
                // 준비됨을 거둬야 다시 준비할 수 있다.
                let seen = BundleNode {
                    ready: false,
                    error: Some(error.clone()),
                    files: Vec::new(),
                    at: crate::auth::unix_now(),
                    rollback: None,
                };
                if let Err(e) = self.record(node, id, |n| *n = seen.clone()).await {
                    tracing::warn!(error = %e, "cannot record the broken update bundle");
                }
                return Err(error);
            }
        }
        self.tools.test_install(id, &plan).await?;
        if older {
            // 확인한 뒤에 새로 생긴 기록도 본다: 여기서 걸리면 이 노드는 지금 판 그대로 돈다.
            let result = self.check_rollback(&bundle).await;
            let seen = self.tools.rollback_seen(&result);
            self.record(node, id, |n| n.rollback = Some(seen.clone()))
                .await
                .map_err(|e| format!("cannot record the rollback check: {e}"))?;
            let report = result?;
            crate::rollback_check::may_go_back(&report, accept_loss)?;
            self.drop_unreadable_tasks(&report).await?;
        }
        Ok(self.tools.command(id, &plan))
    }

    /// 이 노드의 줄을 고쳐 쓴다(다른 노드의 쓰기와 겹치면 다시).
    pub(crate) async fn record(
        &self,
        node: Uuid,
        id: Uuid,
        change: impl Fn(&mut BundleNode),
    ) -> Result<(), ClusterError> {
        let c = self.cluster();
        loop {
            let Some(current) = c.get::<UpdateBundleSpec>(id)? else {
                return Ok(());
            };
            let mut status = current.status;
            change(status.nodes.entry(node).or_insert_with(|| BundleNode {
                ready: false,
                error: None,
                files: Vec::new(),
                at: 0,
                rollback: None,
            }));
            match c
                .update_status_checked::<UpdateBundleSpec>(id, current.revision, &status)
                .await
            {
                Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => return Ok(()),
                Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
                Err(e) => return Err(e),
            }
        }
    }
}

/// 확인이 죽어 남긴 것(`.check-*`)을 치운다. 도는 확인의 것은 그 한도보다 오래되지 않았다.
async fn remove_old_checks(dir: &FsPath) {
    const OLD: Duration = Duration::from_secs(3600);
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return;
    };
    while let Ok(Some(e)) = entries.next_entry().await {
        let old = async {
            let made = e.metadata().await.ok()?.modified().ok()?;
            Some(made.elapsed().ok()? > OLD)
        };
        if e.file_name().to_string_lossy().starts_with(".check-")
            && old.await == Some(true)
            && let Err(error) = tokio::fs::remove_dir_all(e.path()).await
        {
            tracing::warn!(%error, "cannot remove a leftover rollback check");
        }
    }
}

/// 낮은 판을 깔 때 더하는 인자
fn downgrade_flag(kind: PackageKind) -> &'static str {
    match kind {
        PackageKind::Rpm => "--oldpackage",
        PackageKind::Deb => "--allow-downgrades",
    }
}

/// 업그레이드 계획이 쓰는 묶음: 판과 노드마다 준비하지 못한 까닭
pub(crate) struct Chosen {
    pub id: Uuid,
    pub version: String,
    /// 준비된 노드에는 없다.
    pub not_ready: BTreeMap<Uuid, String>,
    /// 이 판으로 내려갈 수 있는지 본 것(계획 179)
    pub rollback: BTreeMap<Uuid, RollbackSeen>,
}

pub(crate) fn choose(cluster: &Cluster, key: &str) -> Result<Chosen, ApiError> {
    let bundle = lookup::<UpdateBundleSpec>(cluster, key)?;
    let v = view(cluster, &bundle)?;
    Ok(Chosen {
        id: v.id,
        version: v.version,
        rollback: bundle
            .status
            .nodes
            .into_iter()
            .filter_map(|(id, n)| Some((id, n.rollback?)))
            .collect(),
        not_ready: v
            .nodes
            .into_iter()
            .filter(|n| n.state != "ready")
            .map(|n| (n.node, n.error.unwrap_or(n.state)))
            .collect(),
    })
}
