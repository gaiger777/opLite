//! 버킷의 접근 키가 할 수 있는 일을 적은 S3 버킷 정책(계획 195 설계 §4). 게이트웨이가 지키므로 Orbivisor가 멈춰 있어도 듣는다.
//!
//! 할 수 없는 일은 모두 `Deny`로 적는다. 객체의 주인은 올린 키라서, 정책이 허용하지 않기만 한 일은 객체의 ACL로 통과한다: 만료를
//! `Allow`의 조건으로만 두면 만료된 키가 자기가 올린 객체를 계속 읽는다. 게이트웨이가 듣지 않는 `NotAction`은 쓰지 않는다.

use serde_json::{Value, json};

use crate::bucket::{BucketKey, KeyAccess};

/// 모든 버킷의 주인인 게이트웨이 사용자. 아무에게도 그 키를 주지 않는다.
pub const OWNER: &str = "orbivisor";

const READ: &[&str] = &[
    "s3:ListBucket",
    "s3:ListBucketVersions",
    "s3:GetObject",
    "s3:GetObjectVersion",
    "s3:GetObjectTagging",
    "s3:GetObjectRetention",
    "s3:GetObjectLegalHold",
    "s3:GetBucketLocation",
    "s3:GetBucketVersioning",
    "s3:GetBucketObjectLockConfiguration",
];
const WRITE: &[&str] = &[
    "s3:PutObject",
    "s3:PutObjectTagging",
    "s3:PutObjectRetention",
    "s3:PutObjectLegalHold",
    "s3:DeleteObject",
    "s3:DeleteObjectVersion",
    "s3:DeleteObjectTagging",
    "s3:AbortMultipartUpload",
    "s3:ListMultipartUploadParts",
    "s3:ListBucketMultipartUploads",
];
/// 올리기만. 나눠 올린 조각의 목록은 `s3:List*`에 들어 볼 수 없다.
const UPLOAD: &[&str] = &["s3:PutObject", "s3:AbortMultipartUpload"];
/// 어떤 키도 하지 못하는 일: ACL과 버킷 설정 바꾸기, 버킷 지우기, 잠금 지나치기
const NEVER: &[&str] = &[
    "s3:PutObjectAcl",
    "s3:PutObjectVersionAcl",
    "s3:PutBucket*",
    "s3:DeleteBucket*",
    "s3:PutLifecycleConfiguration",
    "s3:BypassGovernanceRetention",
];

/// `access`의 키가 할 수 있는 일과 할 수 없는 일
fn actions(access: KeyAccess) -> (Vec<&'static str>, Vec<&'static str>) {
    let (allow, deny): (Vec<&[&str]>, &[&str]) = match access {
        KeyAccess::ReadWrite => (vec![READ, WRITE], &[]),
        KeyAccess::ReadOnly => (
            vec![READ],
            &["s3:PutObject*", "s3:Delete*", "s3:AbortMultipartUpload"],
        ),
        KeyAccess::WriteOnly => (
            vec![UPLOAD],
            &[
                "s3:Get*",
                "s3:List*",
                "s3:Delete*",
                "s3:PutObjectTagging",
                "s3:PutObjectVersionTagging",
                "s3:PutObjectRetention",
                "s3:PutObjectLegalHold",
            ],
        ),
    };
    (allow.concat(), [deny, NEVER].concat())
}

/// 유닉스 ms를 정책의 시각으로. 초 아래는 버린다(늦지 않고 이르게 끝난다).
fn time(ms: u64) -> String {
    let secs = i64::try_from(ms / 1000).unwrap_or(i64::MAX);
    let at = jiff::Timestamp::from_second(secs).unwrap_or(jiff::Timestamp::MAX);
    at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// 버킷 `name`의 정책(JSON). 만드는 중이거나 꺼졌거나 만료된 키는 벽 밖에 있어 아무것도 하지 못한다.
pub fn bucket_policy(name: &str, keys: &[BucketKey], now_ms: u64) -> String {
    let live: Vec<&BucketKey> = keys.iter().filter(|k| k.live(now_ms)).collect();
    let users = |uids: &[&str]| {
        let arns: Vec<String> = uids
            .iter()
            .map(|u| format!("arn:aws:iam:::user/{u}"))
            .collect();
        json!({ "AWS": arns })
    };
    let resource = json!([
        format!("arn:aws:s3:::{name}"),
        format!("arn:aws:s3:::{name}/*")
    ]);
    let inside: Vec<&str> = [OWNER]
        .into_iter()
        .chain(live.iter().map(|k| k.uid.as_str()))
        .collect();
    // 벽: 익명, 다른 버킷의 키, ACL로 넘겨받은 사용자
    let mut statements = vec![json!({
        "Effect": "Deny", "NotPrincipal": users(&inside), "Action": "s3:*", "Resource": resource,
    })];
    for access in KeyAccess::ALL {
        let uids: Vec<&str> = live
            .iter()
            .filter(|k| k.access == access)
            .map(|k| k.uid.as_str())
            .collect();
        if uids.is_empty() {
            continue;
        }
        let (allow, deny) = actions(access);
        for (effect, list) in [("Allow", allow), ("Deny", deny)] {
            statements.push(json!({
                "Effect": effect, "Principal": users(&uids), "Action": list, "Resource": resource,
            }));
        }
    }
    for key in &live {
        // 따로 적는다. 한 문장에 두면 둘 다 맞아야 거절한다.
        let expiry = key
            .expires_at
            .map(|t| json!({ "DateGreaterThanEquals": { "aws:CurrentTime": time(t) } }));
        let sources = (!key.sources.is_empty())
            .then(|| json!({ "NotIpAddress": { "aws:SourceIp": key.sources } }));
        for condition in [expiry, sources].into_iter().flatten() {
            statements.push(json!({
                "Effect": "Deny", "Principal": users(&[&key.uid]), "Action": "s3:*",
                "Resource": resource, "Condition": condition,
            }));
        }
    }
    json!({ "Version": "2012-10-17", "Statement": statements }).to_string()
}

/// 두 정책이 같은 뜻인지(빈칸과 칸의 차례는 보지 않는다)
pub fn same_policy(a: &str, b: &str) -> bool {
    let parse = |s: &str| serde_json::from_str::<Value>(s).ok();
    parse(a).is_some_and(|a| Some(a) == parse(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bucket::{MAX_KEYS, MAX_SOURCES};

    fn key(uid: &str, access: KeyAccess) -> BucketKey {
        BucketKey {
            name: uid.into(),
            uid: uid.into(),
            access_key: Some("AK".into()),
            access,
            expires_at: None,
            sources: Vec::new(),
            disabled: false,
            replaced: false,
            created_by: "admin".into(),
            created_at: 0,
        }
    }

    fn statements(keys: &[BucketKey]) -> Vec<Value> {
        let policy: Value = serde_json::from_str(&bucket_policy("data", keys, 1000)).unwrap();
        policy["Statement"].as_array().unwrap().clone()
    }

    fn arn(uid: &str) -> String {
        format!("arn:aws:iam:::user/{uid}")
    }

    /// 정책의 이름 꼴(`s3:Put*`)이 `action`에 듣는지
    fn covers(list: &Value, action: &str) -> bool {
        let one = |p: &Value| {
            let p = p.as_str().unwrap();
            match p.strip_suffix('*') {
                Some(head) => action.starts_with(head),
                None => p == action,
            }
        };
        match list {
            Value::Array(all) => all.iter().any(one),
            one_only => one(one_only),
        }
    }

    #[test]
    fn the_wall_names_only_the_owner_and_live_keys() {
        let off = BucketKey {
            disabled: true,
            ..key("off", KeyAccess::ReadWrite)
        };
        let over = BucketKey {
            expires_at: Some(1000),
            ..key("over", KeyAccess::ReadWrite)
        };
        let unfinished = BucketKey {
            access_key: None,
            ..key("unfinished", KeyAccess::ReadWrite)
        };
        let all = [key("app", KeyAccess::ReadWrite), off, over, unfinished];
        let list = statements(&all);
        let wall = &list[0];
        assert_eq!(wall["Effect"], "Deny");
        assert_eq!(wall["Action"], "s3:*");
        assert_eq!(
            wall["Resource"],
            json!(["arn:aws:s3:::data", "arn:aws:s3:::data/*"])
        );
        assert_eq!(
            wall["NotPrincipal"],
            json!({ "AWS": [arn("orbivisor"), arn("app")] })
        );
        // 벽 밖의 키는 다른 문장에도 없다.
        let text = bucket_policy("data", &all, 1000);
        assert!(!text.contains("user/off") && !text.contains("user/over"));
        assert!(!text.contains("unfinished"));
        // 키가 없으면 벽만 남는다.
        assert_eq!(statements(&all[1..]).len(), 1);
    }

    #[test]
    fn every_access_denies_what_it_does_not_allow() {
        let object = [
            "s3:GetObject",
            "s3:GetObjectVersion",
            "s3:GetObjectAcl",
            "s3:GetObjectVersionAcl",
            "s3:GetObjectTagging",
            "s3:PutObject",
            "s3:PutObjectAcl",
            "s3:PutObjectVersionAcl",
            "s3:PutObjectTagging",
            "s3:PutObjectRetention",
            "s3:PutObjectLegalHold",
            "s3:DeleteObject",
            "s3:DeleteObjectVersion",
            "s3:DeleteObjectTagging",
            "s3:AbortMultipartUpload",
        ];
        for access in KeyAccess::ALL {
            let list = statements(&[key("app", access)]);
            assert_eq!(list.len(), 3, "{access:?}");
            let (allow, deny) = (&list[1], &list[2]);
            assert_eq!(
                (&allow["Effect"], &deny["Effect"]),
                (&json!("Allow"), &json!("Deny"))
            );
            for s in [allow, deny] {
                assert_eq!(s["Principal"], json!({ "AWS": [arn("app")] }));
            }
            // 객체의 주인이 ACL로 할 수 있는 일은 허용이 아니면 거절이다.
            for action in object {
                let (yes, no) = (
                    covers(&allow["Action"], action),
                    covers(&deny["Action"], action),
                );
                assert!(!(yes && no), "{access:?} {action}");
                // ACL 읽기는 해가 없어 적지 않는다.
                let harmless = action.starts_with("s3:Get") && action.ends_with("Acl");
                assert!(yes || no || harmless, "{access:?} {action}");
            }
            for action in allow["Action"].as_array().unwrap() {
                assert!(
                    !covers(&deny["Action"], action.as_str().unwrap()),
                    "{action}"
                );
            }
            for action in [
                "s3:PutObjectAcl",
                "s3:PutObjectVersionAcl",
                "s3:PutBucketPolicy",
                "s3:PutBucketVersioning",
                "s3:PutBucketObjectLockConfiguration",
                "s3:PutLifecycleConfiguration",
                "s3:DeleteBucket",
                "s3:DeleteBucketPolicy",
                "s3:BypassGovernanceRetention",
            ] {
                assert!(covers(&deny["Action"], action), "{access:?} {action}");
            }
        }
        let deny = |access| statements(&[key("app", access)])[2]["Action"].clone();
        for action in ["s3:GetObject", "s3:ListBucket", "s3:DeleteObject"] {
            assert!(covers(&deny(KeyAccess::WriteOnly), action), "{action}");
        }
        for action in ["s3:PutObject", "s3:DeleteObject", "s3:AbortMultipartUpload"] {
            assert!(covers(&deny(KeyAccess::ReadOnly), action), "{action}");
        }
    }

    #[test]
    fn expiry_and_sources_are_separate_denies() {
        let limited = BucketKey {
            // 2026-01-02 03:04:05.999Z
            expires_at: Some(1_767_323_045_999),
            sources: vec![
                "10.0.0.0/8".parse().unwrap(),
                "2001:db8::1".parse().unwrap(),
            ],
            ..key("app", KeyAccess::ReadOnly)
        };
        let list = statements(&[limited, key("free", KeyAccess::ReadOnly)]);
        assert_eq!(list.len(), 5);
        assert_eq!(
            list[3]["Condition"],
            json!({ "DateGreaterThanEquals": { "aws:CurrentTime": "2026-01-02T03:04:05Z" } })
        );
        assert_eq!(
            list[4]["Condition"],
            json!({ "NotIpAddress": { "aws:SourceIp": ["10.0.0.0/8", "2001:db8::1/128"] } })
        );
        for s in &list[3..] {
            assert_eq!(
                (&s["Effect"], &s["Action"]),
                (&json!("Deny"), &json!("s3:*"))
            );
            assert_eq!(s["Principal"], json!({ "AWS": [arn("app")] }));
        }
    }

    #[test]
    fn no_not_action_and_no_star_principal() {
        let mut keys = Vec::new();
        for access in KeyAccess::ALL {
            for bits in 0..8u8 {
                keys.push(BucketKey {
                    expires_at: (bits & 1 > 0).then_some(5000),
                    sources: if bits & 2 > 0 {
                        vec!["10.0.0.0/8".parse().unwrap()]
                    } else {
                        Vec::new()
                    },
                    disabled: bits & 4 > 0,
                    ..key(&format!("{}-{bits}", access.as_str()), access)
                });
            }
        }
        for n in 0..=keys.len() {
            for s in statements(&keys[..n]) {
                assert!(s.get("NotAction").is_none(), "{s}");
                let who = s.get("Principal").or(s.get("NotPrincipal")).unwrap();
                let who = who["AWS"].as_array().unwrap();
                assert!(!who.is_empty() && who.iter().all(|a| a != "*"), "{s}");
                assert!(s["Effect"] == "Deny" || s.get("Condition").is_none(), "{s}");
            }
        }
    }

    /// 정책은 객체 저장소의 속성 하나(상한 64 KiB)에 들어간다.
    #[test]
    fn fifty_keys_fit() {
        let source = "1111:2222:3333:4444:5555:6666:7777:8888/128";
        let keys: Vec<BucketKey> = (0..MAX_KEYS)
            .map(|i| BucketKey {
                uid: BucketKey::new_uid(),
                expires_at: Some(u64::MAX),
                sources: vec![source.parse().unwrap(); MAX_SOURCES],
                ..key("", KeyAccess::ALL[i % 3])
            })
            .collect();
        let len = bucket_policy(&"b".repeat(63), &keys, 1000).len();
        assert!(len < 64 * 1024, "{len}");
    }

    #[test]
    fn policies_are_compared_by_meaning() {
        let policy = bucket_policy("data", &[key("app", KeyAccess::ReadOnly)], 1000);
        let value: Value = serde_json::from_str(&policy).unwrap();
        assert!(same_policy(
            &policy,
            &serde_json::to_string_pretty(&value).unwrap()
        ));
        assert!(!same_policy(&policy, &bucket_policy("data", &[], 1000)));
        assert!(!same_policy(&policy, ""));
        assert!(!same_policy("", ""));
    }
}
