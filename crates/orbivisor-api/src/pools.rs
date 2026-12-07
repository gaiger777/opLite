//! 스토리지 풀 보기의 비밀 가림(계획 91 §5): 공유 LVM 풀의 iSCSI CHAP 비밀(`backend.iscsi.chap.secret`·
//! `backend.iscsi.chap.mutual.secret`)은 Raft에만 두고 목록·조회·만들기·바꾸기 응답과 watch 이벤트에서 뺀다. 설정 이력은
//! `orbivisor_types::history`(`$secret` 표시), 선언형 내보내기는 `secretRef`가 같은 칸을 가린다(시험이 본다).

use orbivisor_types::storage::{PoolBackend, StoragePoolSpec};
use serde_json::Value;

/// 응답으로 보낼 풀 스펙에서 CHAP 비밀을 비운다(빈 비밀은 적지 않으므로 JSON에 칸이 없다). `chap`이 있으면 비밀이 있다는 뜻이다
/// (만들 때 비밀이 필수).
pub(crate) fn redact(spec: &mut StoragePoolSpec) {
    if let PoolBackend::LvmShared {
        iscsi: Some(target),
        ..
    } = &mut spec.backend
        && let Some(chap) = &mut target.chap
    {
        chap.secret = Default::default();
        if let Some(mutual) = &mut chap.mutual {
            mutual.secret = Default::default();
        }
    }
}

/// 풀 스펙 JSON에서 CHAP 비밀을 뺀다(watch 이벤트).
pub(crate) fn redact_json(spec: &mut Value) {
    if let Some(chap) = spec
        .pointer_mut("/backend/iscsi/chap")
        .and_then(Value::as_object_mut)
    {
        chap.remove("secret");
        if let Some(mutual) = chap.get_mut("mutual").and_then(Value::as_object_mut) {
            mutual.remove("secret");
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
        let full = spec();
        let masked = history_mask(Kind::StoragePool, None, &full);
        for path in [
            "/backend/iscsi/chap/secret",
            "/backend/iscsi/chap/mutual/secret",
        ] {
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
                "/backend/iscsi/chap/mutual/secret"
            ]
        );
    }
}
