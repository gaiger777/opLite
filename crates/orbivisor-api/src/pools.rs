//! 스토리지 풀 보기의 비밀 가림(계획 91 §5): 공유 LVM 풀의 iSCSI CHAP 비밀(`backend.iscsi.chap.secret`·
//! `backend.iscsi.chap.mutual.secret`)과 NVMe 키(`backend.nvme.auth.key`·`backend.nvme.auth.mutual.key`, 계획 181)는 Raft에만 두고 목록·조회·만들기·바꾸기 응답과 watch 이벤트에서 뺀다. 설정 이력은
//! `orbivisor_types::history`(`$secret` 표시), 선언형 내보내기는 `secretRef`가 같은 칸을 가린다(시험이 본다).

use orbivisor_types::storage::{PoolBackend, StoragePoolSpec};
use serde_json::Value;

/// 응답으로 보낼 풀 스펙에서 비밀을 비운다(빈 비밀은 적지 않으므로 JSON에 칸이 없다). `chap`·`auth`가 있으면 비밀이 있다는 뜻이다
/// (만들 때 비밀이 필수).
pub(crate) fn redact(spec: &mut StoragePoolSpec) {
    let PoolBackend::LvmShared { iscsi, nvme, .. } = &mut spec.backend else {
        return;
    };
    if let Some(chap) = iscsi.as_mut().and_then(|t| t.chap.as_mut()) {
        chap.secret = Default::default();
        if let Some(mutual) = &mut chap.mutual {
            mutual.secret = Default::default();
        }
    }
    if let Some(auth) = nvme.as_mut().and_then(|t| t.auth.as_mut()) {
        auth.key = Default::default();
        if let Some(mutual) = &mut auth.mutual {
            mutual.key = Default::default();
        }
    }
}

/// 풀 스펙 JSON에서 비밀을 뺀다(watch 이벤트).
pub(crate) fn redact_json(spec: &mut Value) {
    for (at, secret) in [
        ("/backend/iscsi/chap", "secret"),
        ("/backend/nvme/auth", "key"),
    ] {
        let Some(auth) = spec.pointer_mut(at).and_then(Value::as_object_mut) else {
            continue;
        };
        auth.remove(secret);
        if let Some(mutual) = auth.get_mut("mutual").and_then(Value::as_object_mut) {
            mutual.remove(secret);
        }
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::history::{history_mask, secret_mark};
    use orbivisor_types::resource::Kind;
    use serde_json::json;

    use super::*;

    fn spec() -> Value {
        json!({ "backend": { "kind": "lvm-shared", "vg": "san", "iscsi": {
            "portal": "10.0.0.5", "portals": ["10.0.1.5"], "target": "iqn.2003-01.org:opl",
            "chap": { "user": "node", "secret": "node-secret-12",
                      "mutual": { "user": "san", "secret": "target-secret-12" } } } },
            "nodes": [], "shared": true })
    }

    /// 모양만 보는 시험이라 키의 검사합은 맞지 않는다.
    fn nvme_spec() -> Value {
        json!({ "backend": { "kind": "lvm-shared", "vg": "san", "iscsi": null, "nvme": {
            "portals": ["10.0.0.5"], "nqn": "nqn.x:y",
            "auth": { "key": "nvme-secret-12", "mutual": { "key": "array-secret-12" } } } },
            "nodes": [], "shared": true })
    }

    #[test]
    fn nvme_views_drop_only_the_keys() {
        let mut typed: StoragePoolSpec = serde_json::from_value(nvme_spec()).unwrap();
        redact(&mut typed);
        let mut json = nvme_spec();
        redact_json(&mut json);
        assert_eq!(serde_json::to_value(&typed).unwrap(), json);
        assert_eq!(
            json["backend"]["nvme"],
            json!({ "portals": ["10.0.0.5"], "nqn": "nqn.x:y", "auth": { "mutual": {} } })
        );
    }

    #[test]
    fn typed_and_json_views_drop_only_the_secrets() {
        let mut typed: StoragePoolSpec = serde_json::from_value(spec()).unwrap();
        redact(&mut typed);
        let typed = serde_json::to_value(&typed).unwrap();
        let mut json = spec();
        redact_json(&mut json);
        assert_eq!(typed, json);
        let text = json.to_string();
        assert!(!text.contains("secret-12"), "{text}");
        assert_eq!(json["backend"]["iscsi"]["chap"]["user"], "node");
        assert_eq!(json["backend"]["iscsi"]["chap"]["mutual"]["user"], "san");
        assert_eq!(json["backend"]["iscsi"]["portals"][0], "10.0.1.5");
        // 다른 풀·CHAP 없는 풀은 그대로다.
        for other in [
            json!({ "backend": { "kind": "dir", "path": "/p" } }),
            json!({ "backend": { "kind": "lvm-shared", "vg": "san",
                                 "iscsi": { "portal": "p", "target": "iqn.x:y" } } }),
        ] {
            let mut v = other.clone();
            redact_json(&mut v);
            assert_eq!(v, other);
        }
    }

    /// 보기가 뺀 칸은 설정 이력에서도 가린다(`history::secret_paths(StoragePool)`).
    #[test]
    fn history_masks_every_field_the_view_drops() {
        for (full, path) in [
            (spec(), "/backend/iscsi/chap/secret"),
            (spec(), "/backend/iscsi/chap/mutual/secret"),
            (nvme_spec(), "/backend/nvme/auth/key"),
            (nvme_spec(), "/backend/nvme/auth/mutual/key"),
        ] {
            let masked = history_mask(Kind::StoragePool, None, &full);
            let mut view = full.clone();
            redact_json(&mut view);
            assert!(full.pointer(path).is_some() && view.pointer(path).is_none());
            assert_eq!(
                masked.pointer(path).and_then(secret_mark),
                Some("set"),
                "{path}"
            );
        }
        // 선언형 비밀 칸(`manifest::secret_fields`)도 같은 칸이다.
        let fields: Vec<String> = orbivisor_types::manifest::secret_fields(
            orbivisor_types::manifest::ManifestKind::StoragePool,
        )
        .iter()
        .map(|f| format!("/{}", f.replace('.', "/")))
        .collect();
        assert_eq!(
            fields,
            [
                "/backend/iscsi/chap/secret",
                "/backend/iscsi/chap/mutual/secret",
                "/backend/nvme/auth/key",
                "/backend/nvme/auth/mutual/key"
            ]
        );
    }
}
