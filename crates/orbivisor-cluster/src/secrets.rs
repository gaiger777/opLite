//! 저장된 비밀 잠그기(계획 172): 타입 있는 쓰기는 비밀 칸을 잠가 로그로 보내고, 타입 있는 읽기는 푼다. 상태 머신·
//! 스냅샷·watch·`get_raw`는 잠근 값만 본다. 켜지 않은 클러스터(`ClusterSpec.secrets.current` 없음)의 쓰기는 그대로다.

use std::collections::BTreeMap;
use std::sync::Arc;

use orbivisor_types::cluster::SecretKeys;
use orbivisor_types::disk_key::{Kek, KekLookup};
use orbivisor_types::resource::{Kind, ResourceSpec};
use orbivisor_types::sealed;
use serde_json::Value;
use uuid::Uuid;

use crate::cluster::{Cluster, ClusterError, Typed, from_raw};
use crate::types::{Command, LeaderRequest, RawResource, Rejection};

/// 키가 없는 노드(위트니스)
pub(crate) struct NoKeys;

impl KekLookup for NoKeys {
    fn kek(&self, _: &str) -> Option<Kek> {
        None
    }
}

/// 클러스터 정보의 spec이 가리키는 지금 비밀 키
fn current(cluster: &Value) -> Option<String> {
    Some(cluster.pointer("/secrets/current")?.as_str()?.to_string())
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
        let key_id = match kind {
            Kind::Cluster => current(spec),
            _ => self.current_secret_key()?,
        };
        let Some(key_id) = key_id else {
            return Ok(());
        };
        let stored = self.get_raw(kind, id)?;
        // 비밀이 없는 기록(CHAP 없는 풀 따위)은 키가 없어도 쓴다.
        if sealed::stored(kind, spec, status).is_empty()
            && stored
                .as_ref()
                .is_none_or(|r| sealed::stored(kind, &r.spec, &r.status).is_empty())
        {
            return Ok(());
        }
        // 키 없이 읽은 뒤 이 쓰기 전에 키가 왔을 수 있다.
        if let Some(r) = &stored
            && sealed::blanks(kind, spec, status, (&r.spec, &r.status))
        {
            return Err(ClusterError::SecretsLocked);
        }
        let key = self
            .secret_keys
            .kek(&key_id)
            .ok_or(ClusterError::SecretsLocked)?;
        if let Some(mut r) = stored.clone()
            && !sealed::open(kind, id, &mut r.spec, &mut r.status, &*self.secret_keys)
        {
            return Err(ClusterError::SecretsLocked);
        }
        let stored = stored.as_ref().map(|r| (&r.spec, &r.status));
        sealed::seal(kind, id, spec, status, &key, stored);
        Ok(())
    }

    /// 비밀이 있는 기록 수를 잠근 키 id마다 센다(평문이 남은 기록은 빈 글자). 여러 키로 잠근 기록은 키마다 든다.
    pub fn secret_key_use(&self) -> Result<BTreeMap<String, u32>, ClusterError> {
        let mut out = BTreeMap::new();
        for kind in Kind::ALL.into_iter().filter(|k| sealed::has_secrets(*k)) {
            for r in self.list_raw(kind)?.1 {
                for id in sealed::keys_used(kind, &r.spec, &r.status) {
                    *out.entry(id).or_default() += 1;
                }
            }
        }
        Ok(out)
    }

    /// 저장된 비밀의 자리: 종류, 이름, 칸. 값은 담지 않는다.
    pub fn stored_secrets(&self) -> Result<Vec<(Kind, String, String)>, ClusterError> {
        let mut out = Vec::new();
        for kind in Kind::ALL.into_iter().filter(|k| sealed::has_secrets(*k)) {
            for r in self.list_raw(kind)?.1 {
                for path in sealed::stored(kind, &r.spec, &r.status) {
                    out.push((kind, r.name.clone(), path));
                }
            }
        }
        Ok(out)
    }

    /// 지금 키로 잠기지 않은 비밀을 다시 잠가 쓰고 그 기록 수를 돌려준다. 풀지 못하는 기록과 그새 바뀐 기록은 다음 회차에 남긴다.
    /// 값은 그대로이므로 설정 이력에 줄을 남기지 않는다(출처 없는 명령).
    pub async fn reseal(&self) -> Result<u32, ClusterError> {
        let Some(key_id) = self.current_secret_key()? else {
            return Ok(0);
        };
        let key = self
            .secret_keys
            .kek(&key_id)
            .ok_or(ClusterError::SecretsLocked)?;
        let mut done = 0;
        for kind in Kind::ALL.into_iter().filter(|k| sealed::has_secrets(*k)) {
            for mut r in self.list_raw(kind)?.1 {
                if sealed::keys_used(kind, &r.spec, &r.status)
                    .iter()
                    .all(|id| *id == key_id)
                {
                    continue;
                }
                let (id, revision) = (r.id, r.revision);
                if !sealed::open(kind, id, &mut r.spec, &mut r.status, &*self.secret_keys) {
                    tracing::warn!(kind = kind.as_str(), name = %r.name, "cannot open a stored secret to seal it again");
                    continue;
                }
                sealed::seal(kind, id, &mut r.spec, &mut r.status, &key, None);
                let command = if sealed::in_status(kind) {
                    Command::UpdateStatusIf {
                        kind,
                        id,
                        expected_revision: revision,
                        status: r.status,
                    }
                } else {
                    Command::UpdateSpec {
                        kind,
                        id,
                        expected_revision: Some(revision),
                        labels: r.labels,
                        spec: r.spec,
                    }
                };
                match self.request(LeaderRequest::Write { command }).await {
                    Ok(_) => done += 1,
                    Err(ClusterError::Rejected(
                        Rejection::RevisionMismatch { .. } | Rejection::NotFound { .. },
                    )) => {}
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(done)
    }

    /// 저장된 비밀을 푸는 데 쓰이는 키들(상태 백업에 넣는다). 켜지 않은 클러스터는 비었다. 지금 키가 이 노드에 없으면 오류다.
    pub fn secret_keys_in_use(&self) -> Result<Vec<Kek>, ClusterError> {
        let Some(info) = self.list_raw(Kind::Cluster)?.1.into_iter().next() else {
            return Ok(Vec::new());
        };
        let Some(keys) = info.spec.get("secrets").filter(|s| !s.is_null()) else {
            return Ok(Vec::new());
        };
        let keys: SecretKeys = serde_json::from_value(keys.clone())?;
        let mut out = Vec::new();
        if let Some(id) = &keys.current {
            out.push(
                self.secret_keys
                    .kek(id)
                    .ok_or(ClusterError::SecretsLocked)?,
            );
        }
        // 나눠 갖는 중인 키와 물러난 키는 있으면 넣는다.
        out.extend(
            keys.next
                .iter()
                .chain(keys.retired.keys())
                .filter_map(|id| self.secret_keys.kek(id)),
        );
        Ok(out)
    }

    fn current_secret_key(&self) -> Result<Option<String>, ClusterError> {
        Ok(self
            .list_raw(Kind::Cluster)?
            .1
            .first()
            .and_then(|c| current(&c.spec)))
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
