//! 공유 폴더(종류 `shared-folder`, 계획 194 2부, 기능 `shared-folders`): 파일 풀의 폴더 하나를 여러 VM에 virtiofs로 붙인다.
//! VM은 [`VmShare`]로 폴더를 가리키고, 노드는 폴더마다 `virtiofsd` 하나를 띄운다.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::resource::{Kind, Resource, ResourceSpec};
use crate::storage::{PoolBackend, StoragePool};

pub type SharedFolder = Resource<ShareSpec, ShareStatus>;

/// VM 하나에 붙이는 공유 폴더 수의 상한
pub const MAX_PER_VM: usize = 4;
/// 태그의 길이 상한(virtiofs 장치의 태그 칸은 36바이트)
pub const MAX_TAG: usize = 36;
/// 주인 하나로 보일 때 쓸 수 있는 가장 큰 UID·GID
pub const MAX_OWNER: u32 = 65_535;
/// 공유 폴더 하나가 가질 수 있는 스냅샷 수(Ceph의 `mds_max_snaps_per_dir` 기본값)
pub const MAX_SNAPSHOTS: usize = 100;
/// 크기 제한의 하한(1 MiB — 0은 Ceph에서 제한 없음이다)
pub const MIN_QUOTA: u64 = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ShareSpec {
    /// 스토리지 폴더(없으면 루트)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub folder: Option<Uuid>,
    /// 파일을 둘 풀 이름(`cephfs`나 `nfs`). 만든 뒤에는 바꿀 수 없다.
    pub pool: String,
    /// 크기 제한(바이트). Orbivisor가 만든 CephFS에서만 쓴다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub quota_bytes: Option<u64>,
    /// 스냅샷 일정. Orbivisor가 만든 CephFS에서만 쓴다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub snapshots: Option<ShareSnapshots>,
}

/// 스냅샷 일정: `every_hours`마다 하나를 만들고 일정이 만든 것을 `keep`개만 남긴다. 손으로 만든 것은 지우지 않는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ShareSnapshots {
    /// 1~168시간
    pub every_hours: u16,
    /// 1~99개
    pub keep: u16,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct ShareStatus {
    /// 폴더를 만들었다. VM에 붙일 수 있다.
    pub ready: bool,
    /// 지우는 중이다. VM에 새로 붙일 수 없다(상태 머신이 막는다).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub deleting: bool,
    /// 파일 시스템 안의 경로(Orbivisor가 만든 CephFS에서 Ceph가 정한 것). API 응답에는 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(ignore))]
    pub path: Option<String>,
    /// 쓰는 크기(바이트). NFS는 알 수 없어 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub used_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub snapshots: Vec<ShareSnapshot>,
    /// 만들기나 바꾸기가 실패한 까닭
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ShareSnapshot {
    pub name: String,
    /// 만든 때(유닉스 ms)
    pub created_at: u64,
    /// 일정이 만들었다(`keep`을 넘으면 지운다).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub scheduled: bool,
}

impl ResourceSpec for ShareSpec {
    const KIND: Kind = Kind::SharedFolder;
    type Status = ShareStatus;
}

/// VM에 붙인 공유 폴더 하나. 켜진 VM에서 바꾸면 껐다 켤 때 적용된다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct VmShare {
    /// 공유 폴더 이름
    pub share: String,
    /// 게스트가 마운트할 때 쓰는 이름(영문 소문자·숫자·`-` 1~36자, VM 안에서 겹치지 않음)
    pub tag: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub read_only: bool,
    /// 모든 파일을 게스트에서 이 UID·GID의 것으로 보인다. NFS는 늘 이렇게 보이고 비우면 `0:0`이다. CephFS에서 비우면 게스트가 준 주인이
    /// 그대로 남는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub owner: Option<ShareOwner>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ShareOwner {
    /// 0~65535
    pub uid: u32,
    /// 0~65535
    pub gid: u32,
}

/// 노드가 공유 폴더가 있는 VM을 켤 수 있는지(`NodeStatus.shares`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeShares {
    pub ready: bool,
    /// 켤 수 없는 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub reason: Option<String>,
}

impl From<Result<(), String>> for NodeShares {
    fn from(r: Result<(), String>) -> Self {
        Self {
            ready: r.is_ok(),
            reason: r.err(),
        }
    }
}

/// VM이 쓰는 공유 폴더: 스펙의 것과, 스펙에서 떼었어도 도는 QEMU가 아직 쓰는 것
pub fn in_use(vm: &crate::vm::Vm) -> impl Iterator<Item = &VmShare> {
    let running = vm.status.hardware.iter().flat_map(|hw| &hw.shares);
    vm.spec.shares.iter().chain(running)
}

/// 노드에 따로 마운트할 폴더(Orbivisor가 만든 CephFS의 subvolume). 풀의 마운트를 지나지 않으므로 게스트의 `df`가 크기 제한을 보고,
/// virtiofsd에는 폴더 밖이 없다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareMount {
    pub fs: String,
    pub path: String,
    pub user: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conf: Option<String>,
}

/// 노드가 VM을 켤 때 쓰는 공유 폴더 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeShare {
    pub tag: String,
    /// 노드에서 그 폴더의 자리
    pub dir: PathBuf,
    /// 있으면 `dir`에 먼저 마운트한다. 없으면 `dir`은 마운트된 풀 안에 있다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mount: Option<ShareMount>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<ShareOwner>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ShareError {
    #[error("a shared folder needs a CephFS or NFS pool; {0:?} is not one")]
    Pool(String),
    #[error(
        "a size limit and snapshots need a CephFS file system that Orbivisor manages; pool {0:?} is not one"
    )]
    Unmanaged(String),
    #[error("the size limit of a shared folder must be at least 1 MiB")]
    Quota,
    #[error("shared folder snapshots need every_hours 1-168 and keep 1-99")]
    Schedule,
    #[error("a VM can use at most {MAX_PER_VM} shared folders")]
    TooMany,
    #[error("{0:?} is not a shared folder tag (1-{MAX_TAG} lowercase letters, digits or -)")]
    Tag(String),
    #[error("shared folder tag {0:?} is given twice")]
    TagTwice(String),
    #[error("shared folder {0:?} is attached twice")]
    ShareTwice(String),
    #[error("the owner of a shared folder must be a uid and gid of 0-{MAX_OWNER}")]
    Owner,
}

impl ShareSpec {
    /// 풀 `pool`에 만들 수 있는지. `managed`는 풀이 Orbivisor가 만든 CephFS인지(크기 제한과 스냅샷에는 그 관리자 키가 든다)
    pub fn validate(&self, pool: &StoragePool, managed: bool) -> Result<(), ShareError> {
        if !matches!(
            pool.spec.backend,
            PoolBackend::Cephfs { .. } | PoolBackend::Nfs { .. }
        ) {
            return Err(ShareError::Pool(pool.name.clone()));
        }
        if (self.quota_bytes.is_some() || self.snapshots.is_some()) && !managed {
            return Err(ShareError::Unmanaged(pool.name.clone()));
        }
        if self.quota_bytes.is_some_and(|q| q < MIN_QUOTA) {
            return Err(ShareError::Quota);
        }
        if self
            .snapshots
            .is_some_and(|s| !(1..=168).contains(&s.every_hours) || !(1..=99).contains(&s.keep))
        {
            return Err(ShareError::Schedule);
        }
        Ok(())
    }
}

/// VM 하나에 붙인 공유 폴더들
pub fn validate(shares: &[VmShare]) -> Result<(), ShareError> {
    if shares.len() > MAX_PER_VM {
        return Err(ShareError::TooMany);
    }
    for (i, s) in shares.iter().enumerate() {
        let ok = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
        if s.tag.is_empty() || s.tag.len() > MAX_TAG || !s.tag.bytes().all(ok) {
            return Err(ShareError::Tag(s.tag.clone()));
        }
        if shares[..i].iter().any(|o| o.tag == s.tag) {
            return Err(ShareError::TagTwice(s.tag.clone()));
        }
        if shares[..i].iter().any(|o| o.share == s.share) {
            return Err(ShareError::ShareTwice(s.share.clone()));
        }
        if s.owner.is_some_and(|o| o.uid.max(o.gid) > MAX_OWNER) {
            return Err(ShareError::Owner);
        }
    }
    Ok(())
}

/// 스펙 JSON에서 파일 시스템 안의 경로를 뺀다. API 보기·watch 이벤트가 쓴다.
pub fn redact_status_json(status: &mut serde_json::Value) {
    if let Some(s) = status.as_object_mut() {
        s.remove("path");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pool(backend: serde_json::Value) -> StoragePool {
        Resource::new(
            "files",
            serde_json::from_value(json!({ "backend": backend })).unwrap(),
        )
    }

    fn share(share: &str, tag: &str) -> VmShare {
        VmShare {
            share: share.into(),
            tag: tag.into(),
            read_only: false,
            owner: None,
        }
    }

    #[test]
    fn a_plain_share_writes_only_its_pool() {
        let spec: ShareSpec = serde_json::from_value(json!({ "pool": "files" })).unwrap();
        assert_eq!(
            serde_json::to_value(&spec).unwrap(),
            json!({ "pool": "files" })
        );
        assert_eq!(
            serde_json::to_value(share("docs", "docs")).unwrap(),
            json!({ "share": "docs", "tag": "docs" })
        );
        assert_eq!(
            serde_json::to_value(ShareStatus::default()).unwrap(),
            json!({ "ready": false })
        );
    }

    #[test]
    fn limits_and_snapshots_need_a_managed_file_system() {
        let cephfs = pool(json!({ "kind": "cephfs", "fs": "files" }));
        let nfs = pool(json!({ "kind": "nfs", "server": "n", "export": "/e" }));
        let dir = pool(json!({ "kind": "dir", "path": "/srv" }));
        let plain = ShareSpec {
            folder: None,
            pool: "files".into(),
            quota_bytes: None,
            snapshots: None,
        };
        for p in [&cephfs, &nfs] {
            assert_eq!(plain.validate(p, false), Ok(()));
        }
        assert_eq!(
            plain.validate(&dir, false),
            Err(ShareError::Pool("files".into()))
        );
        let snapshots = |every_hours, keep| ShareSpec {
            snapshots: Some(ShareSnapshots { every_hours, keep }),
            ..plain.clone()
        };
        let limit = |bytes| ShareSpec {
            quota_bytes: Some(bytes),
            ..plain.clone()
        };
        for s in [limit(MIN_QUOTA), snapshots(168, 99)] {
            assert_eq!(s.validate(&cephfs, true), Ok(()));
            for p in [&cephfs, &nfs] {
                assert_eq!(
                    s.validate(p, false),
                    Err(ShareError::Unmanaged("files".into()))
                );
            }
        }
        assert_eq!(
            limit(MIN_QUOTA - 1).validate(&cephfs, true),
            Err(ShareError::Quota)
        );
        for (every_hours, keep) in [(0, 1), (169, 1), (1, 0), (1, 100)] {
            assert_eq!(
                snapshots(every_hours, keep).validate(&cephfs, true),
                Err(ShareError::Schedule)
            );
        }
    }

    #[test]
    fn tags_are_short_and_do_not_repeat() {
        let tag36 = "a".repeat(MAX_TAG);
        assert_eq!(validate(&[share("a", &tag36), share("b", "b-2")]), Ok(()));
        for bad in ["", "Data", "a_b", "a/b", "가", &"a".repeat(MAX_TAG + 1)] {
            assert_eq!(
                validate(&[share("a", bad)]),
                Err(ShareError::Tag(bad.into())),
                "{bad:?}"
            );
        }
        assert_eq!(
            validate(&[share("a", "x"), share("b", "x")]),
            Err(ShareError::TagTwice("x".into()))
        );
        assert_eq!(
            validate(&[share("a", "x"), share("a", "y")]),
            Err(ShareError::ShareTwice("a".into()))
        );
        let five: Vec<_> = (0..5)
            .map(|i| share(&format!("s{i}"), &format!("t{i}")))
            .collect();
        assert_eq!(validate(&five[..4]), Ok(()));
        assert_eq!(validate(&five), Err(ShareError::TooMany));
        let mut owned = share("a", "a");
        owned.owner = Some(ShareOwner {
            uid: MAX_OWNER,
            gid: 0,
        });
        assert_eq!(validate(&[owned.clone()]), Ok(()));
        owned.owner = Some(ShareOwner {
            uid: 0,
            gid: MAX_OWNER + 1,
        });
        assert_eq!(validate(&[owned]), Err(ShareError::Owner));
    }

    #[test]
    fn the_path_is_removed_from_views() {
        let mut v = serde_json::to_value(ShareStatus {
            ready: true,
            path: Some("/volumes/orbivisor/x".into()),
            ..ShareStatus::default()
        })
        .unwrap();
        redact_status_json(&mut v);
        assert_eq!(v, json!({ "ready": true }));
    }
}
