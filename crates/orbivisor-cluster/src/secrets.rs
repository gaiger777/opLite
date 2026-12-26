//! 저장된 비밀 잠그기(계획 172): 타입 있는 쓰기는 비밀 칸을 잠가 로그로 보내고, 타입 있는 읽기는 푼다. 상태 머신·
//! 스냅샷·watch·`get_raw`는 잠근 값만 본다. 켜지 않은 클러스터(`ClusterSpec.secrets.current` 없음)의 쓰기는 그대로다.

use std::sync::Arc;

use orbivisor_types::disk_key::{Kek, KekLookup};
use orbivisor_types::resource::{Kind, ResourceSpec};
use orbivisor_types::sealed;
use serde_json::Value;
use uuid::Uuid;

use crate::cluster::{Cluster, ClusterError, Typed, from_raw};
use crate::types::RawResource;

/// 키가 없는 노드(위트니스)
pub(crate) struct NoKeys;

impl KekLookup for NoKeys {
    fn kek(&self, _: &str) -> Option<Kek> {
        None
    }
}

impl Cluster {
    /// 저장된 비밀을 잠그고 풀 키를 준다. 없으면 잠근 비밀은 빈 글자로 읽힌다.
    pub fn with_secret_keys(mut self, keys: Arc<dyn KekLookup>) -> Self {
        self.secret_keys = keys;
        self
    }

    /// 쓸 값의 비밀 칸을 지금 키로 잠근다. 키가 없거나 저장된 비밀을 풀지 못하는 노드는 거절한다: 그 노드가 읽은 빈
    /// 글자를 되쓰면 비밀이 지워진다.
    pub(crate) fn seal(
        &self,
        kind: Kind,
        id: Uuid,
        spec: &mut Value,
        status: &mut Value,
    ) -> Result<(), ClusterError> {
        let part = if sealed::in_status(kind) {
            &*status
        } else {
            &*spec
        };
        if !sealed::has_secrets(kind) || part.is_null() {
            return Ok(());
        }
        // 클러스터 정보를 쓰는 중이면 그 안의 키부터 쓴다(켜는 쓰기가 자기 비밀도 잠그게).
        let current =
            |cluster: &Value| Some(cluster.pointer("/secrets/current")?.as_str()?.to_string());
        let key_id = match kind {
            Kind::Cluster => current(spec),
            _ => self
                .list_raw(Kind::Cluster)?
                .1
                .first()
                .and_then(|c| current(&c.spec)),
        };
        let Some(key_id) = key_id else {
            return Ok(());
        };
        let key = self
            .secret_keys
            .kek(&key_id)
            .ok_or(ClusterError::SecretsLocked)?;
        let stored = self.get_raw(kind, id)?;
        if let Some(mut r) = stored.clone()
            && !sealed::open(kind, id, &mut r.spec, &mut r.status, &*self.secret_keys)
        {
            return Err(ClusterError::SecretsLocked);
        }
        let stored = stored.as_ref().map(|r| (&r.spec, &r.status));
        sealed::seal(kind, id, spec, status, &key, stored);
        Ok(())
    }

    /// 저장된 리소스의 비밀 칸을 푼다.
    pub(crate) fn opened<S: ResourceSpec>(
        &self,
        mut r: RawResource,
    ) -> Result<Typed<S>, ClusterError> {
        if !sealed::open(
            S::KIND,
            r.id,
            &mut r.spec,
            &mut r.status,
            &*self.secret_keys,
        ) {
            tracing::debug!(kind = S::KIND.as_str(), name = %r.name, "cannot open a stored secret");
        }
        from_raw(r)
    }
}
