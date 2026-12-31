//! S3 버킷(종류 `s3-bucket`, 계획 195 2부, 기능 `s3-buckets`)과 그 접근 키. 키 하나가 Ceph의 게이트웨이 사용자 하나다. 비밀 키는
//! 만들 때 응답에 한 번만 나가고 여기에는 없다. 키가 할 수 있는 일은 게이트웨이가 [`bucket_policy`](crate::bucket_policy)로 지킨다.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::resource::{Kind, Resource, ResourceSpec};
use crate::security_group::Cidr;

pub type S3Bucket = Resource<BucketSpec, BucketStatus>;

/// 버킷 하나의 접근 키 수의 상한
pub const MAX_KEYS: usize = 50;
/// 키 하나의 허용 주소 수의 상한
pub const MAX_SOURCES: usize = 8;
/// 크기 제한의 하한(1 MiB — 0은 Ceph에서 제한 없음이다)
pub const MIN_QUOTA: u64 = 1 << 20;
/// 객체 잠금과 수명 주기의 날 수의 상한(10년). 잠금은 관리자도 풀지 못한다.
pub const MAX_DAYS: u16 = 3650;
/// 끝나지 않은 나눠 올리기를 지우는 날 수
pub const ABORT_DAYS: u16 = 7;
/// 교체할 때 옛 키를 남기는 시간의 상한과 기본값(시간)
pub const MAX_OVERLAP_HOURS: u16 = 7 * 24;
pub const DEFAULT_OVERLAP_HOURS: u16 = 24;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct BucketSpec {
    /// 스토리지 폴더(없으면 루트)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub folder: Option<Uuid>,
    /// 크기 제한(바이트). 게이트웨이마다 자기가 아는 만큼만 세므로 조금 넘칠 수 있다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub quota_bytes: Option<u64>,
    /// 객체 수 제한
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub quota_objects: Option<u64>,
    /// 버전 관리. 끄면 새 버전을 만들지 않을 뿐, 있는 버전은 남는다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub versioning: bool,
    /// 객체 잠금(COMPLIANCE)의 기본 기간(1~3650일). 만들 때만 켤 수 있고 버전 관리가 함께 켜진다. 바꾼 기간은 새로 쓰는 객체부터 듣는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub lock_days: Option<u16>,
    #[serde(default, skip_serializing_if = "BucketLifecycle::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub lifecycle: BucketLifecycle,
    /// 접근 키. 따로 있는 끝점으로만 만들고 바꾼다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub keys: Vec<BucketKey>,
}

/// 스스로 지우는 규칙. 끝나지 않은 나눠 올리기는 늘 [`ABORT_DAYS`]일 뒤 지운다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct BucketLifecycle {
    /// 올린 지 이만큼 지난 객체를 지운다(1~3650일). 버전 관리가 켜져 있으면 삭제 표시만 남기고 옛 버전이 된다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub expire_days: Option<u16>,
    /// 옛 버전이 된 지 이만큼 지난 것을 지운다(1~3650일). 잠긴 버전은 잠금이 풀린 뒤에 지워진다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub old_versions_days: Option<u16>,
}

impl BucketLifecycle {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// 키가 할 수 있는 일
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum KeyAccess {
    /// 목록·읽기·쓰기·지우기(옛 버전 포함)
    #[default]
    ReadWrite,
    /// 목록과 읽기
    ReadOnly,
    /// 올리기만. 읽지도 나열하지도 지우지도 못한다.
    WriteOnly,
}

impl KeyAccess {
    pub const ALL: [KeyAccess; 3] = [Self::ReadWrite, Self::ReadOnly, Self::WriteOnly];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadWrite => "read_write",
            Self::ReadOnly => "read_only",
            Self::WriteOnly => "write_only",
        }
    }
}

/// 접근 키 하나. 비밀은 없다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct BucketKey {
    pub name: String,
    /// 게이트웨이 사용자의 이름([`BucketKey::new_uid`]). 다시 쓰지 않는다.
    pub uid: String,
    /// 접근 키 ID. 아직 만드는 중이면 없고, 그동안은 아무 힘이 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub access_key: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub access: KeyAccess,
    /// 이때부터 쓸 수 없다(유닉스 ms). 게이트웨이의 시계로 듣는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub expires_at: Option<u64>,
    /// 이 주소에서만 쓸 수 있다(비면 어디서나)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default, value_type = Vec<String>))]
    pub sources: Vec<Cidr>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub disabled: bool,
    /// 교체되어 물러나는 키다. `expires_at`이 지나면 저절로 지운다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub replaced: bool,
    /// 만든 사람
    pub created_by: String,
    /// 만든 때(유닉스 ms)
    pub created_at: u64,
}

impl BucketKey {
    /// 게이트웨이 사용자의 새 이름. 정책은 없는 사용자도 받아들이므로, 이름을 다시 쓰면 옛 정책이 새 키에 듣는다.
    pub fn new_uid() -> String {
        format!("ork-{}", Uuid::now_v7().simple())
    }

    /// [`new_uid`](Self::new_uid)가 만든 모양인지
    pub fn is_uid(uid: &str) -> bool {
        let id = uid.strip_prefix("ork-").unwrap_or_default();
        id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    }

    pub fn expired(&self, now_ms: u64) -> bool {
        self.expires_at.is_some_and(|t| t <= now_ms)
    }

    /// 지금 쓸 수 있는 키인지
    pub fn live(&self, now_ms: u64) -> bool {
        self.access_key.is_some() && !self.disabled && !self.expired(now_ms)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct BucketStatus {
    /// 버킷을 만들었다.
    pub ready: bool,
    /// 지우는 중이다.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub deleting: bool,
    /// 쓰는 크기(바이트). 옛 버전과 끝나지 않은 나눠 올리기까지 센다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub used_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub objects: Option<u64>,
    /// 설정과 키를 게이트웨이에 마지막으로 맞춘 때(유닉스 ms)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub applied_at: Option<u64>,
    /// 만들기·바꾸기·지우기나 스펙대로 되돌리기가 실패한 까닭
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub error: Option<String>,
}

impl ResourceSpec for BucketSpec {
    const KIND: Kind = Kind::S3Bucket;
    type Status = BucketStatus;
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BucketError {
    #[error(
        "a bucket name has 3-63 lowercase letters, digits or -, and starts and ends with a letter or digit"
    )]
    Name,
    #[error("the size limit of a bucket must be at least 1 MiB")]
    Quota,
    #[error("the object limit of a bucket must be at least 1")]
    Objects,
    #[error("{0} must be 1-{MAX_DAYS} days")]
    Days(&'static str),
    #[error("a bucket with object lock keeps versions; versioning cannot be off")]
    LockNeedsVersions,
    #[error("a bucket can have at most {MAX_KEYS} access keys")]
    TooManyKeys,
    #[error("an access key can have at most {MAX_SOURCES} source addresses")]
    TooManySources,
    #[error("access key {0:?} exists already")]
    KeyTwice(String),
}

/// 버킷 이름: S3의 규칙에서 점을 뺀 것(점은 `버킷.host`의 인증서와 맞지 않는다)
pub fn validate_name(name: &str) -> Result<(), BucketError> {
    if name.len() < 3 || crate::resource::validate_name(name).is_err() {
        return Err(BucketError::Name);
    }
    Ok(())
}

impl BucketSpec {
    pub fn validate(&self) -> Result<(), BucketError> {
        if self.quota_bytes.is_some_and(|q| q < MIN_QUOTA) {
            return Err(BucketError::Quota);
        }
        if self.quota_objects == Some(0) {
            return Err(BucketError::Objects);
        }
        for (what, days) in [
            ("lock_days", self.lock_days),
            ("expire_days", self.lifecycle.expire_days),
            ("old_versions_days", self.lifecycle.old_versions_days),
        ] {
            if days.is_some_and(|d| !(1..=MAX_DAYS).contains(&d)) {
                return Err(BucketError::Days(what));
            }
        }
        if self.lock_days.is_some() && !self.versioning {
            return Err(BucketError::LockNeedsVersions);
        }
        if self.keys.len() > MAX_KEYS {
            return Err(BucketError::TooManyKeys);
        }
        for (i, key) in self.keys.iter().enumerate() {
            if key.sources.len() > MAX_SOURCES {
                return Err(BucketError::TooManySources);
            }
            if self.keys[..i].iter().any(|k| k.name == key.name) {
                return Err(BucketError::KeyTwice(key.name.clone()));
            }
        }
        Ok(())
    }

    /// S3 API의 수명 주기 설정(`PUT ?lifecycle`)
    pub fn lifecycle_xml(&self) -> String {
        let rule = |id: &str, body: &str| {
            format!(
                "<Rule><ID>{id}</ID><Filter><Prefix></Prefix></Filter><Status>Enabled</Status>{body}</Rule>"
            )
        };
        let mut body = format!(
            "<AbortIncompleteMultipartUpload><DaysAfterInitiation>{ABORT_DAYS}</DaysAfterInitiation>\
             </AbortIncompleteMultipartUpload>"
        );
        if let Some(days) = self.lifecycle.expire_days {
            let _ = write!(body, "<Expiration><Days>{days}</Days></Expiration>");
        }
        let mut rules = String::new();
        if let Some(days) = self.lifecycle.old_versions_days {
            let _ = write!(
                body,
                "<NoncurrentVersionExpiration><NoncurrentDays>{days}</NoncurrentDays>\
                 </NoncurrentVersionExpiration>"
            );
            // 버전이 모두 지워진 뒤 남는 삭제 표시. 날 수와 한 규칙에 함께 둘 수 없다.
            rules = rule(
                "orbivisor-markers",
                "<Expiration><ExpiredObjectDeleteMarker>true</ExpiredObjectDeleteMarker></Expiration>",
            );
        }
        format!(
            "<LifecycleConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">{}{rules}\
             </LifecycleConfiguration>",
            rule("orbivisor", &body)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn key(name: &str) -> BucketKey {
        BucketKey {
            name: name.into(),
            uid: "ork-1".into(),
            access_key: Some("AK".into()),
            access: KeyAccess::ReadWrite,
            expires_at: None,
            sources: Vec::new(),
            disabled: false,
            replaced: false,
            created_by: "admin".into(),
            created_at: 1,
        }
    }

    #[test]
    fn bucket_storage_format_is_stable() {
        let empty: BucketSpec = serde_json::from_value(json!({})).unwrap();
        assert_eq!(empty, BucketSpec::default());
        assert_eq!(serde_json::to_value(&empty).unwrap(), json!({}));
        assert_eq!(
            serde_json::to_value(BucketStatus::default()).unwrap(),
            json!({ "ready": false })
        );
        let full = BucketSpec {
            folder: Some(Uuid::from_u128(1)),
            quota_bytes: Some(MIN_QUOTA),
            quota_objects: Some(10),
            versioning: true,
            lock_days: Some(30),
            lifecycle: BucketLifecycle {
                expire_days: Some(90),
                old_versions_days: Some(7),
            },
            keys: vec![BucketKey {
                access: KeyAccess::WriteOnly,
                expires_at: Some(5),
                sources: vec!["10.0.0.0/8".parse().unwrap()],
                disabled: true,
                replaced: true,
                ..key("app")
            }],
        };
        full.validate().unwrap();
        let json = json!({
            "folder": Uuid::from_u128(1), "quota_bytes": MIN_QUOTA, "quota_objects": 10,
            "versioning": true, "lock_days": 30,
            "lifecycle": { "expire_days": 90, "old_versions_days": 7 },
            "keys": [{
                "name": "app", "uid": "ork-1", "access_key": "AK", "access": "write_only",
                "expires_at": 5, "sources": ["10.0.0.0/8"], "disabled": true, "replaced": true,
                "created_by": "admin", "created_at": 1,
            }],
        });
        assert_eq!(serde_json::to_value(&full).unwrap(), json);
        assert_eq!(serde_json::from_value::<BucketSpec>(json).unwrap(), full);
        for a in KeyAccess::ALL {
            assert_eq!(serde_json::to_value(a).unwrap(), a.as_str());
        }
    }

    #[test]
    fn bucket_names_follow_s3_without_dots() {
        for ok in ["abc", "a-1", "123", &"a".repeat(63)] {
            assert_eq!(validate_name(ok), Ok(()), "{ok}");
        }
        for bad in [
            "",
            "ab",
            "a.b",
            "Abc",
            "a_b",
            "-ab",
            "ab-",
            "가나다",
            &"a".repeat(64),
        ] {
            assert_eq!(validate_name(bad), Err(BucketError::Name), "{bad}");
        }
    }

    #[test]
    fn bucket_settings_are_checked() {
        let spec = |f: fn(&mut BucketSpec)| {
            let mut s = BucketSpec::default();
            f(&mut s);
            s.validate()
        };
        assert_eq!(spec(|_| {}), Ok(()));
        assert_eq!(
            spec(|s| s.quota_bytes = Some(MIN_QUOTA - 1)),
            Err(BucketError::Quota)
        );
        assert_eq!(
            spec(|s| s.quota_objects = Some(0)),
            Err(BucketError::Objects)
        );
        assert_eq!(
            spec(|s| s.lock_days = Some(1)),
            Err(BucketError::LockNeedsVersions)
        );
        assert_eq!(
            spec(|s| (s.versioning, s.lock_days) = (true, Some(MAX_DAYS))),
            Ok(())
        );
        for days in [0, MAX_DAYS + 1] {
            for (what, set) in [
                (
                    "lock_days",
                    (|s, d| (s.versioning, s.lock_days) = (true, Some(d)))
                        as fn(&mut BucketSpec, u16),
                ),
                ("expire_days", |s, d| s.lifecycle.expire_days = Some(d)),
                ("old_versions_days", |s, d| {
                    s.lifecycle.old_versions_days = Some(d)
                }),
            ] {
                let mut s = BucketSpec::default();
                set(&mut s, days);
                assert_eq!(s.validate(), Err(BucketError::Days(what)), "{days}");
            }
        }
        let mut s = BucketSpec {
            keys: (0..MAX_KEYS).map(|i| key(&format!("k{i}"))).collect(),
            ..BucketSpec::default()
        };
        assert_eq!(s.validate(), Ok(()));
        s.keys[1].name = "k0".into();
        assert_eq!(s.validate(), Err(BucketError::KeyTwice("k0".into())));
        s.keys[1].name = "k1".into();
        s.keys.push(key("one-more"));
        assert_eq!(s.validate(), Err(BucketError::TooManyKeys));
        s.keys.truncate(1);
        s.keys[0].sources = vec!["10.0.0.0/8".parse().unwrap(); MAX_SOURCES];
        assert_eq!(s.validate(), Ok(()));
        s.keys[0].sources.push("10.0.0.0/8".parse().unwrap());
        assert_eq!(s.validate(), Err(BucketError::TooManySources));
    }

    #[test]
    fn a_key_lives_until_it_expires() {
        let mut k = key("app");
        assert!(k.live(0));
        k.expires_at = Some(100);
        assert!(k.live(99) && !k.live(100) && k.expired(100));
        k.expires_at = None;
        k.disabled = true;
        assert!(!k.live(0));
        k.disabled = false;
        k.access_key = None;
        assert!(!k.live(0));
        let (a, b) = (BucketKey::new_uid(), BucketKey::new_uid());
        assert!(a != b && a.len() == 36 && a.starts_with("ork-"), "{a}");
    }

    #[test]
    fn lifecycle_always_ends_unfinished_uploads() {
        let mut spec = BucketSpec::default();
        let xml = spec.lifecycle_xml();
        assert!(xml.contains("<DaysAfterInitiation>7</DaysAfterInitiation>"));
        assert!(!xml.contains("Expiration>"), "{xml}");
        spec.lifecycle.expire_days = Some(30);
        let xml = spec.lifecycle_xml();
        assert!(xml.contains("<Expiration><Days>30</Days></Expiration>"));
        assert!(!xml.contains("DeleteMarker"));
        spec.lifecycle.old_versions_days = Some(5);
        let xml = spec.lifecycle_xml();
        assert!(xml.contains("<NoncurrentDays>5</NoncurrentDays>"));
        // 삭제 표시를 지우는 것은 날 수와 다른 규칙이다.
        assert_eq!(xml.matches("<Rule>").count(), 2);
        let (first, second) = xml.split_once("</Rule>").unwrap();
        assert!(first.contains("<Days>30</Days>") && !first.contains("DeleteMarker"));
        assert!(second.contains("ExpiredObjectDeleteMarker>true<"));
    }
}
