//! S3 버킷(`S3Bucket` — 계획 195 2부). 접근 키는 매니페스트에 없다: 비밀은 만들 때 한 번만 보이므로 선언으로 만들 수 없다. 객체 잠금은 만들
//! 때만 켤 수 있고, 켜면 버전 관리가 함께 켜진다. 만들기·바꾸기·지우기는 Task를 만들고 적용은 그 Task를 기다린다. 지우기는 빈 버킷만
//! 된다(객체까지 지우려면 `DELETE /buckets/{key}?purge=true`).

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use orbivisor_cluster::Cluster;
use orbivisor_types::authz::Privilege;
use orbivisor_types::bucket::BucketSpec;
use orbivisor_types::folder::FolderKind;
use orbivisor_types::manifest::{ManifestKind, ManifestState};
use orbivisor_types::resource::Kind;
use serde_json::Value;
use uuid::Uuid;

use super::{
    Adapter, Check, Done, Fut, Live, Update, World, bad, lives_of, problem, typed, with, without,
    write_labels_as,
};
use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::buckets::{BucketPatch, DeleteBucketQuery, create_bucket, delete_bucket, patch_bucket};
use crate::declarative::Problem;
use crate::error::{ApiError, Json, Query};
use crate::resources::CreateRequest;
use crate::state::AppState;

pub(crate) struct BucketAdapter;

impl Adapter for BucketAdapter {
    fn tree(&self) -> Option<FolderKind> {
        Some(FolderKind::Storage)
    }

    fn lives(&self, cluster: &Cluster) -> Result<Vec<Live>, ApiError> {
        lives_of::<BucketSpec>(cluster, ManifestKind::S3Bucket)
    }

    fn to_manifest(&self, spec: &Value, _world: &World) -> Value {
        without(spec, &["folder", "keys"])
    }

    fn to_store(
        &self,
        spec: &Value,
        _name: &str,
        folder: Option<Uuid>,
        _state: Option<ManifestState>,
        _world: &World,
    ) -> Result<Value, String> {
        if spec.get("keys").is_some() {
            return Err(
                "keys: access keys are not part of a manifest; make them with \
                        `orbivisorctl bucket key create`"
                    .into(),
            );
        }
        let folder = folder.map(|f| Value::String(f.to_string()));
        Ok(with(spec, "folder", folder))
    }

    fn normalize(&self, store: &Value) -> Result<Value, String> {
        let mut spec: BucketSpec = typed(store)?;
        spec.keys.clear();
        spec.versioning |= spec.lock_days.is_some();
        Ok(serde_json::to_value(spec).expect("a spec serializes"))
    }

    fn updatable(&self) -> Update {
        Update::Fields(&[
            "quota_bytes",
            "quota_objects",
            "versioning",
            "lock_days",
            "lifecycle",
        ])
    }

    fn may_create(
        &self,
        state: &AppState,
        principal: &Principal,
        _desired: &Value,
        folder: Option<Uuid>,
    ) -> Result<(), ApiError> {
        let allocate = Privilege::StorageAllocate;
        state
            .authz
            .require_new(principal, allocate, Kind::S3Bucket, folder)
    }

    fn update_route(&self) -> (&'static str, &'static str) {
        ("PATCH", "/buckets/{key}")
    }

    fn delete_route(&self) -> (&'static str, &'static str) {
        ("DELETE", "/buckets/{key}")
    }

    fn precheck<'a>(&'a self, check: Check<'a>) -> Fut<'a, Vec<Problem>> {
        Box::pin(async move {
            let Ok(mut spec) = typed::<BucketSpec>(check.desired) else {
                return Ok(Vec::new());
            };
            let had = check.live.map(|l| !l.spec["lock_days"].is_null());
            let checked = match had {
                Some(had) if had != spec.lock_days.is_some() => {
                    Err(crate::buckets::lock_is_fixed())
                }
                _ => crate::buckets::check_new(check.state, check.name, &mut spec),
            };
            let found = checked.err().map(|e| problem(None, e));
            Ok(found.into_iter().collect())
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
            let spec: BucketSpec = typed(&spec).map_err(bad)?;
            let (_, Json(task)) = Box::pin(create_bucket(
                State(state.clone()),
                principal.clone(),
                AuditNote::detached(),
                Json(CreateRequest { name, labels, spec }),
            ))
            .await?;
            Ok(Done {
                id: task.spec.target,
                task: Some(task.id),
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
            let spec: BucketSpec = typed(&desired).map_err(bad)?;
            let (_, Json(task)) = Box::pin(patch_bucket(
                State(state.clone()),
                AuditNote::detached(),
                Path(live.id.to_string()),
                super::if_match(live.revision),
                Json(BucketPatch {
                    quota_bytes: Some(spec.quota_bytes),
                    quota_objects: Some(spec.quota_objects),
                    versioning: Some(spec.versioning),
                    lock_days: Some(spec.lock_days),
                    lifecycle: Some(spec.lifecycle),
                }),
            ))
            .await?;
            Ok(Done {
                id: live.id,
                task: Some(task.id),
            })
        })
    }

    fn delete<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        _principal: &'a Principal,
        live: &'a Live,
    ) -> Fut<'a, Done> {
        Box::pin(async move {
            let (_, Json(task)) = Box::pin(delete_bucket(
                State(state.clone()),
                AuditNote::detached(),
                Path(live.id.to_string()),
                Query(DeleteBucketQuery { purge: false }),
                super::if_match(live.revision),
            ))
            .await?;
            Ok(Done {
                id: live.id,
                task: Some(task.id),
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
        write_labels_as::<BucketSpec>(cluster, id, revision, labels)
    }
}
