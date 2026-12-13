//! 암호화 VM·볼륨의 DEK 만들기(계획 103-3 설계 §7): 만들기 본문의 요청(`{}`·`{"provider": …}`)을 공급자의 지금 KEK로 감싼
//! 새 DEK로 바꾸고, 복사·복원처럼 같은 DEK를 다른 id로 옮기거나 새 DEK로 바꾸는 일을 한 곳에서 한다. KEK는 이 노드의 고리에
//! 없으면 다른 노드에게 받는다([`crate::key_ring::kek`]).

use orbivisor_types::disk_key::{Dek, Kek, Purpose};
use orbivisor_types::key_provider::{KeyProvider, KeyProviderSpec, VolumeEncryption};
use orbivisor_types::node::DISK_ENCRYPTION;
use uuid::Uuid;

use crate::cluster::require_feature;
use crate::error::ApiError;
use crate::state::AppState;

/// 쓸 공급자: 이름이 비면 기본 공급자. 공급자가 없으면 400 `no_key_provider`, 이름이 없으면 400.
pub(crate) fn provider(state: &AppState, name: &str) -> Result<KeyProvider, ApiError> {
    let (_, providers) = state.cluster.list::<KeyProviderSpec>()?;
    let found = match name {
        "" => providers.into_iter().find(|p| p.spec.default),
        name => providers.into_iter().find(|p| p.name == name),
    };
    found.ok_or_else(|| match name {
        "" => ApiError::new(
            axum::http::StatusCode::BAD_REQUEST,
            "no_key_provider",
            "no default key provider; create one under /key-providers first",
        ),
        name => ApiError::bad_request(format!("key provider {name:?} not found")),
    })
}

/// KEK `kek_id`(이 노드에 없으면 다른 노드에게 받는다). 없으면 409 `kek_unavailable`.
pub(crate) async fn kek(state: &AppState, kek_id: &str) -> Result<Kek, ApiError> {
    crate::key_ring::kek(state, kek_id).await.ok_or_else(|| {
        ApiError::conflict(
            "kek_unavailable",
            format!("no node has the key encryption key {kek_id:?}; restore the key provider"),
        )
    })
}

/// 만들기 본문의 요청 `req`를 새 DEK로 채운다(기능 `disk-encryption`). `id`는 볼륨(또는 VM) id다. 요청이 아니면(서버가 정하는
/// 칸이 있음) 400.
pub(crate) async fn fill(
    state: &AppState,
    req: &VolumeEncryption,
    id: Uuid,
    purpose: Purpose,
) -> Result<VolumeEncryption, ApiError> {
    require_feature(&state.cluster, DISK_ENCRYPTION)?;
    if !req.is_request() {
        return Err(ApiError::bad_request(
            "encryption takes only {} or {\"provider\": name}; the server makes the key",
        ));
    }
    let p = provider(state, &req.provider)?;
    fresh(state, &p, id, purpose).await
}

/// 공급자 `p`의 지금 KEK로 감싼 새 DEK
pub(crate) async fn fresh(
    state: &AppState,
    p: &KeyProvider,
    id: Uuid,
    purpose: Purpose,
) -> Result<VolumeEncryption, ApiError> {
    let kek = kek(state, &p.spec.kek_id).await?;
    Ok(kek.wrap(&p.name, &Dek::generate(), id, purpose))
}

/// `enc`(붙는 자료 `from` — `shared_from`이 있으면 그것)의 DEK를 푼다.
pub(crate) async fn unwrap(
    state: &AppState,
    enc: &VolumeEncryption,
    from: Uuid,
    purpose: Purpose,
) -> Result<Dek, ApiError> {
    let kek = kek(state, &enc.kek_id).await?;
    kek.unwrap(enc, enc.shared_from.unwrap_or(from), purpose)
        .map_err(|e| ApiError::conflict("kek_unavailable", format!("{from}: {e}")))
}

/// `enc`(붙는 자료 `from`)와 같은 DEK를 `to`의 붙는 자료로 다시 감싼다(같은 KEK). 바이트 그대로의 복사본(블록 풀 원래 복사,
/// 백업 기록의 사본)이 쓴다.
pub(crate) async fn moved(
    state: &AppState,
    enc: &VolumeEncryption,
    from: Uuid,
    to: Uuid,
    purpose: Purpose,
) -> Result<VolumeEncryption, ApiError> {
    let dek = unwrap(state, enc, from, purpose).await?;
    let kek = kek(state, &enc.kek_id).await?;
    Ok(kek.wrap(&enc.provider, &dek, to, purpose))
}
