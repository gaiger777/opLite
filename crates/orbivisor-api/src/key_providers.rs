//! 키 공급자 `/api/v1/key-providers`(계획 103 §3·§9): 만들기(builtin — KEK를 이 노드 키 디렉터리에 쓰고 복구 키를 한 번
//! 보인다, kmip — KMS에 키를 `Create`·`Activate`·`Get`하고 메모리에만 둔다)·기본 바꾸기·KEK 회전(감싼 DEK를 모두 다시
//! 감쌈)·복구 키로 KEK 되살리기(builtin만)·지우기. 목록과 조회는 `resources`의 공통
//! 핸들러다. 읽기는 `cluster.read`, 그 밖은 `cluster.admin`(새 권한 없음). 보기·watch·감사에는 KMIP 클라이언트 키가 없다.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_store::crypto::MasterKey;
use orbivisor_types::backup::BackupSpec;
use orbivisor_types::disk_key::{Kek, Purpose};
use orbivisor_types::key_provider::{
    KeyProvider, KeyProviderKind, KeyProviderSpec, KmipConfig, KmipKey, VolumeEncryption,
};
use orbivisor_types::node::DISK_ENCRYPTION;
use orbivisor_types::resource::{Resource, ResourceSpec};
use orbivisor_types::storage::VolumeSpec;
use orbivisor_types::vm::VmSpec;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::{check_name, lookup};
use crate::state::AppState;

/// 만들기 본문
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateKeyProviderRequest {
    pub name: String,
    pub kind: KeyProviderKind,
    /// 기본 공급자로. 첫 공급자는 늘 기본이다.
    #[serde(default)]
    pub default: bool,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
}

/// 기본 바꾸기 본문
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateKeyProviderRequest {
    /// 참이면 이 공급자를 기본으로(다른 공급자는 기본이 아니게 된다). 기본인 공급자를 거짓으로 할 수는 없다(다른 것을
    /// 기본으로).
    pub default: bool,
}

/// 복구 키로 KEK 되살리기 본문
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RestoreKeyProviderRequest {
    /// 공급자 이름
    pub name: String,
    /// 만들 때(또는 마지막 회전 때) 받은 복구 키(`OPK1-…`)
    pub recovery_key: String,
}

impl std::fmt::Debug for RestoreKeyProviderRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RestoreKeyProviderRequest")
            .field("name", &self.name)
            .field("recovery_key", &"***")
            .finish()
    }
}

/// 만들기·회전의 답: 공급자와 지금 KEK의 복구 키(이때 한 번만 보인다 — 다시 볼 수 없다)
#[derive(Serialize, ToSchema)]
pub struct KeyProviderWithRecovery {
    #[schema(inline)]
    pub provider: KeyProvider,
    /// 종이 복구 키(`OPK1-…`, builtin만 — kmip은 KMS가 백업이라 없다). 모든 노드가 KEK를 잃으면
    /// `POST /key-providers/restore`에 준다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub recovery_key: Option<String>,
    /// 회전에서 다시 감싼 볼륨·VM 수(만들기는 0)
    pub rewrapped: usize,
}

impl std::fmt::Debug for KeyProviderWithRecovery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyProviderWithRecovery")
            .field("provider", &self.provider)
            .field("recovery_key", &"***")
            .field("rewrapped", &self.rewrapped)
            .finish()
    }
}

/// 보기(KMIP 클라이언트 키를 뺌)
pub(crate) fn public(mut p: KeyProvider) -> KeyProvider {
    p.spec.redact();
    p
}

fn recovery_key(kek: &Kek) -> String {
    MasterKey::from_bytes(*kek.as_bytes()).recovery_key()
}

fn builtin_only(p: &KeyProvider) -> Result<(), ApiError> {
    match p.spec.kind {
        KeyProviderKind::Builtin {} => Ok(()),
        KeyProviderKind::Kmip(_) => Err(ApiError::bad_request(format!(
            "key provider {:?} is a kmip provider; this works on builtin providers only",
            p.name
        ))),
    }
}

/// 새 KEK를 이 노드 키 디렉터리에 쓴다.
fn new_kek(state: &AppState) -> Result<Kek, ApiError> {
    let kek = Kek::generate();
    state.keys.store(&kek).map_err(ApiError::internal)?;
    Ok(kek)
}

fn kmip_error(e: crate::kmip::KmipError) -> ApiError {
    use crate::kmip::KmipError;
    match e {
        KmipError::Config(_) => ApiError::bad_request(e.to_string()),
        KmipError::Unreachable(_) => {
            ApiError::new(StatusCode::BAD_GATEWAY, "kms_unreachable", e.to_string())
        }
        KmipError::Failed { .. } | KmipError::Protocol(_) => {
            ApiError::new(StatusCode::BAD_GATEWAY, "kms_error", e.to_string())
        }
    }
}

/// KMS에 새 KEK를 만든다(`Create` 이름 `orbivisor-<클러스터 id 앞 8자>-<공급자>-<n>` → `Activate` → `Get`). 키는 이 노드
/// 메모리에만 두고 `cfg.keys`에 KMIP 고유 식별자를 더한다.
async fn new_kmip_kek(
    state: &AppState,
    cfg: &mut KmipConfig,
    provider: &str,
) -> Result<Kek, ApiError> {
    let client = crate::kmip::Client::new(cfg).map_err(kmip_error)?;
    let cluster = crate::cluster::cluster_info(state)?.id.simple().to_string();
    let name = format!(
        "orbivisor-{}-{provider}-{}",
        &cluster[..8],
        cfg.keys.len() + 1
    );
    let (key_id, kek) = client.create_key(&name).await.map_err(kmip_error)?;
    let kek_id = state.keys.keep_in_memory(&kek);
    cfg.keys.push(KmipKey { kek_id, key_id });
    Ok(kek)
}

/// `keep`이 아닌 기본 공급자들을 기본이 아니게
async fn clear_other_defaults(state: &AppState, keep: Uuid) -> Result<(), ApiError> {
    for p in state.cluster.list::<KeyProviderSpec>()?.1 {
        if p.id != keep && p.spec.default {
            let mut spec = p.spec;
            spec.default = false;
            state
                .cluster
                .update_spec(p.id, Some(p.revision), p.labels, &spec)
                .await?;
        }
    }
    Ok(())
}

/// 키 공급자를 만든다. builtin: KEK를 새로 만들어 이 노드의 키 디렉터리(`{state_dir}/keys`)에 쓰고(Raft에는 두지 않음 —
/// 다른 노드는 `KekFetch`로 받는다) 복구 키를 한 번 돌려준다. kmip: KMS에 연결해 AES-256 키를 `Create`·`Activate`·`Get`하고
/// (`kek_id`는 받은 키의 지문, KMIP 고유 식별자는 `kind.kmip.keys`) 이 노드 메모리에만 둔다 — 설정이 틀리면 400, KMS에 닿지
/// 않으면 502 `kms_unreachable`, KMS가 거절하면 502 `kms_error`. 첫 공급자는 기본이다. 모든 노드가 `disk-encryption`을
/// 알아야 한다(409 `cluster_upgrading`).
#[utoipa::path(post, path = "/key-providers", tag = "key-providers",
    request_body = CreateKeyProviderRequest,
    responses((status = 201, body = KeyProviderWithRecovery), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_key_provider(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CreateKeyProviderRequest>,
) -> Result<(StatusCode, Json<KeyProviderWithRecovery>), ApiError> {
    state.authorize(&principal, Action::Write, KeyProviderSpec::KIND)?;
    check_name(&req.name)?;
    require_feature(&state.cluster, DISK_ENCRYPTION)?;
    let providers = state.cluster.list::<KeyProviderSpec>()?.1;
    let first = providers.is_empty();
    let mut kind = req.kind;
    let (kek, recovery) = match &mut kind {
        KeyProviderKind::Builtin {} => {
            let kek = new_kek(&state)?;
            let recovery = recovery_key(&kek);
            (kek, Some(recovery))
        }
        KeyProviderKind::Kmip(cfg) => {
            if !cfg.keys.is_empty() {
                return Err(ApiError::bad_request(
                    "kind.kmip.keys is filled in by the server",
                ));
            }
            // KMS에 남는 키를 줄이려 이름 겹침을 먼저 본다.
            if providers.iter().any(|p| p.name == req.name) {
                return Err(ApiError::conflict(
                    "name_taken",
                    format!("key provider {:?} already exists", req.name),
                ));
            }
            (new_kmip_kek(&state, cfg, &req.name).await?, None)
        }
    };
    let spec = KeyProviderSpec {
        kind,
        default: req.default || first,
        kek_id: kek.id(),
    };
    let mut provider = Resource::new(req.name, spec);
    provider.labels = req.labels;
    provider.revision = state.cluster.create(&provider).await?;
    if provider.spec.default {
        clear_other_defaults(&state, provider.id).await?;
    }
    audit.detail(format!(
        "key_provider.create {} kek {}",
        provider.name, provider.spec.kek_id
    ));
    Ok((
        StatusCode::CREATED,
        Json(KeyProviderWithRecovery {
            provider: public(provider),
            recovery_key: recovery,
            rewrapped: 0,
        }),
    ))
}

/// 기본 공급자를 바꾼다(클러스터에 기본은 하나).
#[utoipa::path(put, path = "/key-providers/{key}", tag = "key-providers",
    params(("key" = String, Path, description = "id or name")),
    request_body = UpdateKeyProviderRequest,
    responses((status = 200, body = Resource<KeyProviderSpec, orbivisor_types::key_provider::KeyProviderStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn update_key_provider(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<UpdateKeyProviderRequest>,
) -> Result<Json<KeyProvider>, ApiError> {
    state.authorize(&principal, Action::Write, KeyProviderSpec::KIND)?;
    let p = lookup::<KeyProviderSpec>(&state.cluster, &key)?;
    if req.default != p.spec.default {
        if !req.default {
            return Err(ApiError::bad_request(
                "a cluster keeps one default key provider; make another provider the default instead",
            ));
        }
        let mut spec = p.spec.clone();
        spec.default = true;
        state
            .cluster
            .update_spec(p.id, Some(p.revision), p.labels.clone(), &spec)
            .await?;
        clear_other_defaults(&state, p.id).await?;
        audit.detail(format!("key_provider.default {}", p.name));
    }
    Ok(Json(public(lookup::<KeyProviderSpec>(
        &state.cluster,
        &p.id.to_string(),
    )?)))
}

/// 감싼 DEK `enc`를 `new`로 다시 감싼다(붙는 자료는 그대로 — `shared_from`이 있으면 그 볼륨 id).
async fn rewrap(
    state: &AppState,
    enc: &VolumeEncryption,
    id: Uuid,
    purpose: Purpose,
    new: &Kek,
) -> Result<VolumeEncryption, ApiError> {
    let aad_id = enc.shared_from.unwrap_or(id);
    let old = crate::key_ring::kek(state, &enc.kek_id)
        .await
        .ok_or_else(|| {
            ApiError::conflict(
                "kek_unavailable",
                format!(
                    "no node has key {:?} that wraps the key of {id}; restore it first",
                    enc.kek_id
                ),
            )
        })?;
    let dek = old
        .unwrap(enc, aad_id, purpose)
        .map_err(|e| ApiError::conflict("kek_unavailable", format!("{id}: {e}")))?;
    let mut out = new.wrap(&enc.provider, &dek, aad_id, purpose);
    out.shared_from = enc.shared_from;
    Ok(out)
}

/// KEK를 바꾼다: 새 KEK를 이 노드에 쓰고(다른 노드는 `KekFetch`로 받는다) 이 공급자를 쓰는 모든 볼륨·VM의 DEK를 다시 감싼 뒤
/// 공급자의 `kek_id`를 바꾼다. 디스크 데이터는 그대로다. 옛 키 파일은 남긴다(옛 백업). 새 복구 키를 한 번 돌려준다(옛 복구 키는
/// 지금 KEK를 되살리지 못한다). kmip은 KMS에 새 키를 만들어 먼저 `kind.kmip.keys`에 더하고(다시 감싸다 멈춰도 노드가 새 키를
/// 받을 수 있게) 다시 감싼다. 옛 KMIP 키는 목록에 남긴다(옛 백업 — KMS에서 지우지 않음). 복구 키는 없다.
#[utoipa::path(post, path = "/key-providers/{key}/rotate", tag = "key-providers",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = KeyProviderWithRecovery), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn rotate_key_provider(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<KeyProviderWithRecovery>, ApiError> {
    state.authorize(&principal, Action::Write, KeyProviderSpec::KIND)?;
    let p = lookup::<KeyProviderSpec>(&state.cluster, &key)?;
    require_feature(&state.cluster, DISK_ENCRYPTION)?;
    let new = match &p.spec.kind {
        KeyProviderKind::Builtin {} => new_kek(&state)?,
        KeyProviderKind::Kmip(cfg) => {
            let mut spec = p.spec.clone();
            let mut cfg = cfg.clone();
            let kek = new_kmip_kek(&state, &mut cfg, &p.name).await?;
            spec.kind = KeyProviderKind::Kmip(cfg);
            state
                .cluster
                .update_spec(p.id, Some(p.revision), p.labels.clone(), &spec)
                .await?;
            kek
        }
    };
    let new_id = new.id();
    let mut rewrapped = 0;
    for v in state.cluster.list::<VolumeSpec>()?.1 {
        let Some(enc) = v.spec.encryption.as_ref().filter(|e| e.provider == p.name) else {
            continue;
        };
        if enc.kek_id == new_id {
            continue;
        }
        let mut spec = v.spec.clone();
        spec.encryption = Some(rewrap(&state, enc, v.id, Purpose::Disk, &new).await?);
        state
            .cluster
            .update_spec(v.id, Some(v.revision), v.labels, &spec)
            .await?;
        rewrapped += 1;
    }
    for vm in state.cluster.list::<VmSpec>()?.1 {
        let Some(enc) = vm.spec.encryption.as_ref().filter(|e| e.provider == p.name) else {
            continue;
        };
        if enc.kek_id == new_id {
            continue;
        }
        let mut spec = vm.spec.clone();
        spec.encryption = Some(rewrap(&state, enc, vm.id, Purpose::Tpm, &new).await?);
        state
            .cluster
            .update_spec(vm.id, Some(vm.revision), vm.labels, &spec)
            .await?;
        rewrapped += 1;
    }
    // 백업 기록의 감싼 DEK 사본(계획 103-3): 디스크 사본(상태)과 담은 VM 스펙의 vTPM DEK(스펙)
    for b in state.cluster.list::<BackupSpec>()?.1 {
        let ours = |e: &Option<VolumeEncryption>| {
            e.as_ref()
                .is_some_and(|e| e.provider == p.name && e.kek_id != new_id)
        };
        if b.status.disks.iter().any(|d| ours(&d.encryption)) {
            let mut status = b.status.clone();
            for d in &mut status.disks {
                if ours(&d.encryption) {
                    let enc = d.encryption.take().expect("checked");
                    d.encryption = Some(rewrap(&state, &enc, b.id, Purpose::Disk, &new).await?);
                    rewrapped += 1;
                }
            }
            state
                .cluster
                .update_status_checked::<BackupSpec>(b.id, b.revision, &status)
                .await?;
        }
        if ours(&b.spec.vm_spec.encryption) {
            let b = lookup::<BackupSpec>(&state.cluster, &b.id.to_string())?;
            let mut spec = b.spec.clone();
            let enc = spec.vm_spec.encryption.take().expect("checked");
            spec.vm_spec.encryption =
                Some(rewrap(&state, &enc, b.spec.vm, Purpose::Tpm, &new).await?);
            state
                .cluster
                .update_spec(b.id, Some(b.revision), b.labels, &spec)
                .await?;
            rewrapped += 1;
        }
    }
    let p = lookup::<KeyProviderSpec>(&state.cluster, &p.id.to_string())?;
    let mut spec = p.spec.clone();
    let old_id = std::mem::replace(&mut spec.kek_id, new_id);
    state
        .cluster
        .update_spec(p.id, Some(p.revision), p.labels.clone(), &spec)
        .await?;
    audit.detail(format!(
        "key_provider.rotate {} kek {old_id} -> {} rewrapped {rewrapped}",
        p.name, spec.kek_id
    ));
    Ok(Json(KeyProviderWithRecovery {
        provider: public(lookup::<KeyProviderSpec>(
            &state.cluster,
            &p.id.to_string(),
        )?),
        recovery_key: matches!(spec.kind, KeyProviderKind::Builtin {}).then(|| recovery_key(&new)),
        rewrapped,
    }))
}

/// 복구 키로 이 노드의 KEK 파일을 되살린다(예: 모든 노드를 다시 설치한 뒤). 복구 키의 KEK id가 공급자의 지금 `kek_id`와
/// 같아야 한다(400). 다른 노드는 `KekFetch`로 이 노드에게 받는다. kmip 공급자는 400(KMS가 백업이다).
#[utoipa::path(post, path = "/key-providers/restore", tag = "key-providers",
    request_body = RestoreKeyProviderRequest,
    responses((status = 200, body = Resource<KeyProviderSpec, orbivisor_types::key_provider::KeyProviderStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn restore_key_provider(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<RestoreKeyProviderRequest>,
) -> Result<Json<KeyProvider>, ApiError> {
    state.authorize(&principal, Action::Write, KeyProviderSpec::KIND)?;
    let p = lookup::<KeyProviderSpec>(&state.cluster, &req.name)?;
    builtin_only(&p)?;
    require_feature(&state.cluster, DISK_ENCRYPTION)?;
    let mk = MasterKey::from_recovery_key(&req.recovery_key)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let kek = Kek::from_bytes(*mk.as_bytes());
    if kek.id() != p.spec.kek_id {
        return Err(ApiError::bad_request(format!(
            "the recovery key is not the current key of key provider {:?} ({})",
            p.name, p.spec.kek_id
        ))
        .with_code("recovery_key_mismatch"));
    }
    state.keys.store(&kek).map_err(ApiError::internal)?;
    audit.detail(format!(
        "key_provider.restore {} kek {}",
        p.name, p.spec.kek_id
    ));
    Ok(Json(public(p)))
}

/// 공급자를 지운다. 볼륨·VM이 이 공급자를 쓰면 409 `key_provider_in_use`(`details.users` — `kind/name`), 다른 공급자가 있는데
/// 이것이 기본이면 409 `key_provider_default`다. 키 파일은 남긴다(옛 백업).
#[utoipa::path(delete, path = "/key-providers/{key}", tag = "key-providers",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_key_provider(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<StatusCode, ApiError> {
    state.authorize(&principal, Action::Write, KeyProviderSpec::KIND)?;
    let p = lookup::<KeyProviderSpec>(&state.cluster, &key)?;
    let uses = |e: &Option<VolumeEncryption>| e.as_ref().is_some_and(|e| e.provider == p.name);
    let mut users: Vec<String> = state
        .cluster
        .list::<VolumeSpec>()?
        .1
        .into_iter()
        .filter(|v| uses(&v.spec.encryption))
        .map(|v| format!("volume/{}", v.name))
        .collect();
    users.extend(
        state
            .cluster
            .list::<VmSpec>()?
            .1
            .into_iter()
            .filter(|v| uses(&v.spec.encryption))
            .map(|v| format!("vm/{}", v.name)),
    );
    if !users.is_empty() {
        let mut e = ApiError::conflict(
            "key_provider_in_use",
            format!(
                "key provider {:?} wraps the keys of {}",
                p.name,
                users.join(", ")
            ),
        );
        e.details = Some(serde_json::json!({ "users": users }));
        return Err(e);
    }
    if p.spec.default && state.cluster.list::<KeyProviderSpec>()?.1.len() > 1 {
        return Err(ApiError::conflict(
            "key_provider_default",
            "make another key provider the default first",
        ));
    }
    state
        .cluster
        .delete::<KeyProviderSpec>(p.id, Some(p.revision))
        .await?;
    audit.detail(format!("key_provider.delete {}", p.name));
    Ok(StatusCode::NO_CONTENT)
}
