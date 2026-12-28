//! 올린 TLS 인증서(`TlsCertificate` — 네트워크 트리, 계획 178-3): 개인 키는 비밀 칸(`secretRef`면 저장한 값 그대로). 바꾸기는
//! 사슬과 키를 함께 보낸다(`PATCH`).

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use orbivisor_cluster::Cluster;
use orbivisor_types::authz::Privilege;
use orbivisor_types::folder::FolderKind;
use orbivisor_types::manifest::{ManifestKind, ManifestState};
use orbivisor_types::resource::Kind;
use orbivisor_types::tls_certificate::TlsCertificateSpec;
use serde_json::{Value, json};
use uuid::Uuid;

use super::secret::{missing, refs_to_keep, restore_kept};
use super::{
    Adapter, Check, Done, Fut, Live, Update, World, bad, lives_of, problem, roundtrip, typed,
    write_labels_as,
};
use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::declarative::Problem;
use crate::error::{ApiError, Json};
use crate::resources::CreateRequest;
use crate::state::AppState;
use crate::tls_certificates::{
    TlsCertificatePatch, check, clean_chain, create_tls_certificate, delete_tls_certificate,
    patch_tls_certificate,
};

pub(crate) struct TlsCertificateAdapter;

const SECRETS: &[&str] = &["key_pem"];

impl Adapter for TlsCertificateAdapter {
    fn tree(&self) -> Option<FolderKind> {
        Some(FolderKind::Network)
    }

    fn lives(&self, cluster: &Cluster) -> Result<Vec<Live>, ApiError> {
        lives_of::<TlsCertificateSpec>(cluster, ManifestKind::TlsCertificate)
    }

    fn to_store(
        &self,
        spec: &Value,
        _name: &str,
        folder: Option<Uuid>,
        _state: Option<ManifestState>,
        _world: &World,
    ) -> Result<Value, String> {
        let mut out = super::with(spec, "folder", folder.map(|f| Value::String(f.to_string())));
        refs_to_keep(&mut out, SECRETS);
        Ok(out)
    }

    /// 처리기가 저장하는 꼴로 다듬어 견준다(사슬 사이의 설명 글, 키의 앞뒤 빈 줄).
    fn normalize(&self, store: &Value) -> Result<Value, String> {
        let mut out = roundtrip::<TlsCertificateSpec>(store)?;
        if let Some(chain) = out["chain_pem"].as_str() {
            out["chain_pem"] = json!(clean_chain(chain));
        }
        if let Some(key) = out["key_pem"].as_str().filter(|k| k.contains("-----BEGIN")) {
            out["key_pem"] = json!(format!("{}\n", key.trim()));
        }
        Ok(out)
    }

    fn keep_server_fields(
        &self,
        _state: &AppState,
        _declared: &Value,
        desired: &mut Value,
        live: &Value,
    ) {
        restore_kept(desired, live, SECRETS);
    }

    fn updatable(&self) -> Update {
        Update::Fields(&["chain_pem", "key_pem"])
    }

    fn secret_paths(&self) -> &'static [&'static str] {
        SECRETS
    }

    /// 사슬과 함께 붙여 넣은 개인 키를 묶음에 남기지 않는다.
    fn redact_declared(&self, spec: &mut Value) {
        if let Some(chain) = spec["chain_pem"].as_str() {
            spec["chain_pem"] = json!(clean_chain(chain));
        }
    }

    fn keeps_id_on_restore(&self) -> bool {
        true
    }

    fn may_create(
        &self,
        state: &AppState,
        principal: &Principal,
        _desired: &Value,
        folder: Option<Uuid>,
    ) -> Result<(), ApiError> {
        state.authz.require_new(
            principal,
            Privilege::NetworkConfig,
            Kind::TlsCertificate,
            folder,
        )
    }

    fn update_route(&self) -> (&'static str, &'static str) {
        ("PATCH", "/tls-certificates/{key}")
    }

    fn delete_route(&self) -> (&'static str, &'static str) {
        ("DELETE", "/tls-certificates/{key}")
    }

    /// 풀리지 않은 비밀, 사슬과 키의 짝과 끝난 날(처리기의 검사)
    fn precheck<'a>(&'a self, c: Check<'a>) -> Fut<'a, Vec<Problem>> {
        Box::pin(async move {
            let out = missing(c.desired, SECRETS);
            if !out.is_empty() {
                return Ok(out);
            }
            let spec = typed::<TlsCertificateSpec>(c.desired).ok();
            let bad = spec.and_then(|mut s| check(&mut s).err());
            Ok(bad.map(|e| problem(None, e)).into_iter().collect())
        })
    }

    fn create<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        principal: &'a Principal,
        name: String,
        labels: BTreeMap<String, String>,
        spec: Value,
    ) -> Fut<'a, Done> {
        Box::pin(async move {
            let spec: TlsCertificateSpec = typed(&spec).map_err(bad)?;
            let (_, Json(made)) = Box::pin(create_tls_certificate(
                State(state.clone()),
                principal.clone(),
                AuditNote::detached(),
                Json(CreateRequest { name, labels, spec }),
            ))
            .await?;
            Ok(Done {
                id: made.certificate.id,
                task: None,
            })
        })
    }

    fn update<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        _principal: &'a Principal,
        live: &'a Live,
        _labels: BTreeMap<String, String>,
        desired: Value,
        _fields: Vec<String>,
    ) -> Fut<'a, Done> {
        Box::pin(async move {
            let spec: TlsCertificateSpec = typed(&desired).map_err(bad)?;
            Box::pin(patch_tls_certificate(
                State(state.clone()),
                AuditNote::detached(),
                Path(live.id.to_string()),
                super::if_match(live.revision),
                Json(TlsCertificatePatch {
                    chain_pem: spec.chain_pem,
                    key_pem: spec.key_pem.expose().to_string(),
                }),
            ))
            .await?;
            Ok(Done {
                id: live.id,
                task: None,
            })
        })
    }

    fn delete<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        principal: &'a Principal,
        live: &'a Live,
    ) -> Fut<'a, Done> {
        Box::pin(async move {
            Box::pin(delete_tls_certificate(
                State(state.clone()),
                principal.clone(),
                AuditNote::detached(),
                Path(live.id.to_string()),
                super::if_match(live.revision),
            ))
            .await?;
            Ok(Done {
                id: live.id,
                task: None,
            })
        })
    }

    fn write_labels<'a>(
        &'a self,
        cluster: &'a Cluster,
        id: Uuid,
        revision: u64,
        labels: BTreeMap<String, String>,
    ) -> Fut<'a, ()> {
        write_labels_as::<TlsCertificateSpec>(cluster, id, revision, labels)
    }
}
