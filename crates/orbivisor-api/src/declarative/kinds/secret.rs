//! 비밀 칸의 "그대로 둠" 참조(계획 73 §6 `SecretValue::Ref`)를 저장 spec으로 잇는 공통 함수. 매니페스트의 참조는 저장
//! 꼴에서 [`KEEP`] 표시가 되고, 바꾸기는 그 자리를 지금 저장한 값으로 채운다(같음 — 비밀이 바뀌지 않는다). 채울 값이 없으면
//! (만들기·지금 비어 있음) 미리 확인이 `secret_missing`으로 막는다. 표시는 처리기에 닿지 않는다.

use serde_json::Value;

use crate::declarative::Problem;
use crate::error::ApiError;

/// 저장 꼴에서 참조 자리의 표시(평문 비밀로 쓰일 수 없는 값 — 처리기에 보내기 전에 막는다)
pub(crate) const KEEP: &str = "\u{1}secretRef";
/// 대상(주소·사용자·CA …)이 바뀌어 저장한 비밀을 채우지 않은 참조 자리의 표시(계획 82 리뷰 1 B1 — 저장한 비밀을 새
/// 대상으로 보내지 않는다. 처리기가 비밀을 빼고 대상을 바꾸면 "다시 달라"로 막는 규칙과 같다)
pub(crate) const MOVED: &str = "\u{1}secretRefMoved";

fn pointer(path: &str) -> String {
    format!("/{}", path.replace('.', "/"))
}

/// 참조(`{"secretRef": …}`)를 [`KEEP`]으로 바꾼다(`to_store`).
pub(crate) fn refs_to_keep(spec: &mut Value, paths: &[&str]) {
    for path in paths {
        if let Some(v) = spec.pointer_mut(&pointer(path))
            && v.get("secretRef").is_some()
        {
            *v = Value::String(KEEP.into());
        }
    }
}

/// [`KEEP`] 자리를 지금 저장한 값으로 채운다(`keep_server_fields`). 지금 값이 없으면 표시가 남는다.
pub(crate) fn restore_kept(desired: &mut Value, live: &Value, paths: &[&str]) {
    for path in paths {
        let p = pointer(path);
        let Some(slot) = desired.pointer_mut(&p) else {
            continue;
        };
        if slot.as_str() != Some(KEEP) {
            continue;
        }
        if let Some(v) = live.pointer(&p).filter(|v| !v.is_null()) {
            *slot = v.clone();
        }
    }
}

/// [`restore_kept`]와 같되 `same`(대상 칸이 지금 값과 모두 같다 — [`same_at`])일 때만 채운다. 다르면 참조 자리를
/// [`MOVED`]로 바꿔 미리 확인·처리기 앞에서 `secret_target_changed`로 막는다.
pub(crate) fn restore_kept_if(desired: &mut Value, live: &Value, paths: &[&str], same: bool) {
    if same {
        restore_kept(desired, live, paths);
        return;
    }
    for path in paths {
        if let Some(slot) = desired.pointer_mut(&pointer(path))
            && slot.as_str() == Some(KEEP)
        {
            *slot = Value::String(MOVED.into());
        }
    }
}

/// `a`와 `b`의 `targets`(JSON 포인터) 자리가 모두 같다(없는 자리끼리도 같다). 견주기 전에 기본값을 채운 꼴(정규화)을 준다.
/// 글은 [`target_text`]로 다듬어 견준다(리뷰 2 — 처리기가 URL·CA를 다듬어 저장하므로, YAML `ca_pem: |`의 끝 줄바꿈 때문에
/// 매번 대상이 바뀐 것으로 보지 않게).
pub(crate) fn same_at(a: &Value, b: &Value, targets: &[&str]) -> bool {
    targets
        .iter()
        .all(|t| target_text(a.pointer(t)) == target_text(b.pointer(t)))
}

/// 대상 칸 하나를 견줄 꼴로: 글은 CRLF를 LF로 바꿔 앞뒤 공백을 떼고(처리기의 `ca_pem`·URL 다듬기와 같다), 빈 글·null은
/// 없는 것이다.
fn target_text(v: Option<&Value>) -> Option<Value> {
    match v? {
        Value::Null => None,
        Value::String(s) => {
            let t = s.replace("\r\n", "\n").trim().to_string();
            (!t.is_empty()).then_some(Value::String(t))
        }
        v => Some(v.clone()),
    }
}

/// 채우지 못한 참조(미리 확인의 문제 — 만들기에는 저장한 비밀이 없다, 대상이 바뀌었다)
pub(crate) fn missing(desired: &Value, paths: &[&str]) -> Vec<Problem> {
    paths
        .iter()
        .filter_map(|path| match desired.pointer(&pointer(path)).and_then(Value::as_str) {
            Some(KEEP) => Some(Problem::error(
                "secret_missing",
                format!(
                    "{path} is a secretRef but nothing is stored to keep; give the secret (secretFrom)"
                ),
                Some((*path).to_string()),
            )),
            Some(MOVED) => Some(Problem::error(
                "secret_target_changed",
                format!(
                    "{path} is a secretRef but the target (address, user or CA) changed; give the secret again (secretFrom)"
                ),
                Some((*path).to_string()),
            )),
            _ => None,
        })
        .collect()
}

/// 처리기에 보내기 전에: 채우지 못한 참조가 있으면 400 `secret_missing`(대상이 바뀌었으면 `secret_target_changed`).
pub(crate) fn ensure_resolved(desired: &Value, paths: &[&str]) -> Result<(), ApiError> {
    match missing(desired, paths).into_iter().next() {
        Some(p) if p.code == "secret_target_changed" => {
            Err(ApiError::bad_request(p.message).with_code("secret_target_changed"))
        }
        Some(p) => Err(ApiError::bad_request(p.message).with_code("secret_missing")),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn references_keep_the_stored_secret_or_report_it_missing() {
        let paths = ["token", "backend.bind_password"];
        let mut spec = json!({ "token": { "secretRef": "Remote/dr/token" },
                               "backend": { "bind_password": { "secretRef": "" }, "url": "u" } });
        refs_to_keep(&mut spec, &paths);
        assert_eq!(spec["token"], KEEP);
        assert_eq!(missing(&spec, &paths).len(), 2);
        assert_eq!(
            ensure_resolved(&spec, &paths).unwrap_err().code,
            "secret_missing"
        );
        let live = json!({ "token": "t0k", "backend": {} });
        restore_kept(&mut spec, &live, &paths);
        assert_eq!(spec["token"], "t0k");
        // 지금 값이 없는 자리는 표시가 남는다.
        assert_eq!(spec["backend"]["bind_password"], KEEP);
        assert_eq!(
            missing(&spec, &paths)[0].path.as_deref(),
            Some("backend.bind_password")
        );
        // 평문은 건드리지 않는다.
        let mut plain = json!({ "token": "new" });
        refs_to_keep(&mut plain, &paths);
        restore_kept(&mut plain, &live, &paths);
        assert_eq!(plain["token"], "new");
        assert!(ensure_resolved(&plain, &paths).is_ok());
    }

    /// 대상이 바뀌면 저장한 비밀을 채우지 않고 `secret_target_changed`로 막는다(계획 82 리뷰 1 B1).
    #[test]
    fn a_changed_target_does_not_get_the_stored_secret() {
        let paths = ["token"];
        let live = json!({ "url": "https://a", "token": "t0k" });
        let mut moved = json!({ "url": "https://evil", "token": { "secretRef": "" } });
        refs_to_keep(&mut moved, &paths);
        let same = same_at(&moved, &live, &["/url"]);
        assert!(!same);
        restore_kept_if(&mut moved, &live, &paths, same);
        assert_eq!(moved["token"], MOVED);
        assert_eq!(missing(&moved, &paths)[0].code, "secret_target_changed");
        assert_eq!(
            ensure_resolved(&moved, &paths).unwrap_err().code,
            "secret_target_changed"
        );
        let mut kept = json!({ "url": "https://a", "token": { "secretRef": "" } });
        refs_to_keep(&mut kept, &paths);
        let same = same_at(&kept, &live, &["/url"]);
        restore_kept_if(&mut kept, &live, &paths, same);
        assert_eq!(kept["token"], "t0k");
    }

    /// 리뷰 2: 처리기가 다듬어 저장한 CA·URL과 YAML 블록(끝 줄바꿈·CRLF)은 같은 대상이다. 빈 글은 없는 것이다.
    #[test]
    fn targets_compare_like_the_handler_stores_them() {
        let live = json!({ "url": "https://a", "ca_pem": "-----BEGIN-----\nX\n-----END-----" });
        let yaml =
            json!({ "url": " https://a ", "ca_pem": "-----BEGIN-----\r\nX\r\n-----END-----\n" });
        assert!(same_at(&yaml, &live, &["/url", "/ca_pem"]));
        assert!(same_at(&json!({ "ca_pem": "" }), &json!({}), &["/ca_pem"]));
        let other = json!({ "url": "https://a", "ca_pem": "-----BEGIN-----\nY\n-----END-----" });
        assert!(!same_at(&other, &live, &["/url", "/ca_pem"]));
    }
}
