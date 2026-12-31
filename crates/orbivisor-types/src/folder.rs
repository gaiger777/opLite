//! 인벤토리 폴더(계획 62). 종류마다(VM·네트워크·스토리지 풀) 따로 중첩 트리를 이루고, 권한(grant)이 아래로
//! 전파되며, VM 폴더와 네트워크 폴더(계획 66: 라우터·유동 IP 수)에는 할당량을 건다. 계획 83의 공간(`workspace`)은
//! 세 종류의 리소스를 함께 담는 폴더다(팀 하나에 VM·네트워크·풀을 묶고 grant 한 번).

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::quota::QuotaDimension;
use crate::resource::{Kind, Resource, ResourceSpec};

/// 폴더. 리소스 이름은 폴더 id 문자열이다(이름 표는 종류 전체에서 하나라서, 형제마다 같은 화면 이름 `prod`를
/// 쓰려고 화면 이름을 스펙의 `name`에 둔다).
pub type Folder = Resource<FolderSpec, FolderStatus>;

/// 루트에서 가장 깊은 폴더까지의 단계 수 상한(루트 바로 아래가 1).
pub const MAX_FOLDER_DEPTH: usize = 16;
/// 폴더 화면 이름의 최대 길이(문자 수)
pub const MAX_FOLDER_NAME: usize = 64;
/// 클러스터 전체 폴더 수 상한(세 트리 합). 색인 다시 만들기가 폴더 수 × 깊이라서 둔다(리뷰 2 N6).
pub const MAX_FOLDERS: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct FolderSpec {
    /// 화면 이름. 형제 사이에서 대소문자 무시로 겹치지 않는다(상태 머신이 막는다).
    pub name: String,
    /// 이 폴더가 속한 트리
    pub kind: FolderKind,
    /// 부모 폴더. 없으면 그 종류의 루트 바로 아래다. 부모는 같은 종류나 공간이어야 한다(공간의 부모는 공간만,
    /// [`FolderKind::accepts`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub parent: Option<Uuid>,
    /// 하위 트리 할당량. VM 폴더(VM 차원)와 네트워크 폴더(`routers`·`floating_ips`, 계획 66)에만 둔다. 없으면 상한이 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub quota: Option<FolderQuota>,
    /// 하위의 모든 VM을 신뢰된 노드에서만 켠다(계획 205). VM 폴더와 공간에만 둔다. 거짓이면 쓰지 않아 옛 노드도 푼다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub trusted_hosts: bool,
}

impl ResourceSpec for FolderSpec {
    const KIND: Kind = Kind::Folder;
    type Status = FolderStatus;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct FolderStatus {}

/// 폴더 트리의 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum FolderKind {
    /// VM과 템플릿
    Vm,
    Network,
    /// 스토리지 풀과 공유 폴더, S3 버킷
    Storage,
    /// 공간(계획 83): 세 트리의 리소스를 함께 담는다. 옛 노드는 이 값을 풀지 못하므로 모든 노드가
    /// `folder-workspaces`를 알 때만 쓴다.
    Workspace,
    /// 호스트(계획 101): 노드와 노드 그룹. 모든 노드가 `folder-hosts`를 알 때만 쓴다.
    Host,
}

/// 공간에 걸 수 있는 할당량 차원(VM 폴더 ∪ 네트워크 폴더)
const WORKSPACE_QUOTA: [QuotaDimension; 10] = [
    QuotaDimension::Vcpus,
    QuotaDimension::MemoryMib,
    QuotaDimension::DiskBytes,
    QuotaDimension::Vms,
    QuotaDimension::DedicatedVcpus,
    QuotaDimension::BackupBytes,
    QuotaDimension::Routers,
    QuotaDimension::FloatingIps,
    QuotaDimension::Networks,
    QuotaDimension::LoadBalancers,
];

impl FolderKind {
    pub const ALL: [FolderKind; 5] = [
        FolderKind::Vm,
        FolderKind::Network,
        FolderKind::Storage,
        FolderKind::Workspace,
        FolderKind::Host,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            FolderKind::Vm => "vm",
            FolderKind::Network => "network",
            FolderKind::Storage => "storage",
            FolderKind::Workspace => "workspace",
            FolderKind::Host => "host",
        }
    }

    /// 이 종류의 폴더가 `other`(리소스의 트리 종류나 자식 폴더의 종류)를 담을 수 있다: 같은 종류이거나 이 폴더가
    /// 공간이다. 그래서 리소스는 자기 트리 종류의 폴더나 공간에 들고, 종류 폴더의 부모는 같은 종류나 공간, 공간의
    /// 부모는 공간뿐이다(계획 83 설계 §3).
    pub fn accepts(self, other: FolderKind) -> bool {
        self == other || self == FolderKind::Workspace
    }

    /// 이 종류의 리소스가 사는 트리(공간이 아닌 종류 폴더). 폴더에 들지 않는 종류는 None이다.
    pub fn of(kind: Kind) -> Option<FolderKind> {
        match kind {
            Kind::Vm => Some(FolderKind::Vm),
            Kind::Network
            | Kind::Router
            | Kind::FloatingIp
            | Kind::LoadBalancer
            | Kind::NetworkMigration
            | Kind::TlsCertificate
            | Kind::SecurityGroup => Some(FolderKind::Network),
            Kind::StoragePool | Kind::SharedFolder | Kind::S3Bucket => Some(FolderKind::Storage),
            Kind::Node | Kind::NodeGroup => Some(FolderKind::Host),
            _ => None,
        }
    }

    /// 이 트리에 드는 리소스 종류(앞이 트리의 주 종류). 네트워크 폴더에는 라우터·유동 IP(계획 66)와 부하 분산기·네트워크
    /// 옮기기(계획 67)도 든다.
    pub fn member_kinds(self) -> &'static [Kind] {
        match self {
            FolderKind::Vm => &[Kind::Vm],
            FolderKind::Network => &[
                Kind::Network,
                Kind::Router,
                Kind::FloatingIp,
                Kind::LoadBalancer,
                Kind::NetworkMigration,
                Kind::TlsCertificate,
                Kind::SecurityGroup,
            ],
            FolderKind::Storage => &[Kind::StoragePool, Kind::SharedFolder, Kind::S3Bucket],
            FolderKind::Host => &[Kind::Node, Kind::NodeGroup],
            FolderKind::Workspace => &[
                Kind::Vm,
                Kind::Network,
                Kind::Router,
                Kind::FloatingIp,
                Kind::LoadBalancer,
                Kind::NetworkMigration,
                Kind::TlsCertificate,
                Kind::SecurityGroup,
                Kind::StoragePool,
                Kind::SharedFolder,
                Kind::S3Bucket,
                Kind::Node,
                Kind::NodeGroup,
            ],
        }
    }

    /// 이 트리의 폴더에 걸 수 있는 할당량 차원
    pub fn quota_dimensions(self) -> &'static [QuotaDimension] {
        match self {
            FolderKind::Vm => &[
                QuotaDimension::Vcpus,
                QuotaDimension::MemoryMib,
                QuotaDimension::DiskBytes,
                QuotaDimension::Vms,
                QuotaDimension::DedicatedVcpus,
                QuotaDimension::BackupBytes,
            ],
            FolderKind::Network => &[
                QuotaDimension::Routers,
                QuotaDimension::FloatingIps,
                QuotaDimension::Networks,
                QuotaDimension::LoadBalancers,
            ],
            FolderKind::Storage | FolderKind::Host => &[],
            FolderKind::Workspace => &WORKSPACE_QUOTA,
        }
    }
}

/// 폴더 `folder`가 `ancestor`이거나 그 하위 트리에 드는지(계획 101). `parents`는 폴더 id → 부모다. 고리나 모르는 폴더는
/// 거기서 멈춘다.
pub fn within(
    parents: &std::collections::BTreeMap<Uuid, Option<Uuid>>,
    folder: Option<Uuid>,
    ancestor: Uuid,
) -> bool {
    let mut at = folder;
    for _ in 0..=MAX_FOLDER_DEPTH {
        match at {
            Some(id) if id == ancestor => return true,
            Some(id) => at = parents.get(&id).copied().flatten(),
            None => return false,
        }
    }
    false
}

/// 폴더 할당량. 하위 트리 전체의 합에 건다. 칸마다 없으면 그 차원은 상한이 없다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct FolderQuota {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub vcpus: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub memory_mib: Option<u64>,
    /// 붙은 볼륨의 가상 크기 합(바이트)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub disk_bytes: Option<u64>,
    /// 템플릿 아닌 VM 수
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub vms: Option<u64>,
    /// 전용 VM의 vCPU 자리(핫플러그 상한 + 에뮬레이터 `isolate` 1, 계획 64)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub dedicated_vcpus: Option<u64>,
    /// 라우터 수(계획 66, 네트워크 폴더만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub routers: Option<u64>,
    /// 유동 IP 수(계획 66, 네트워크 폴더만). 부하 분산기의 바깥 VIP도 하나씩 센다(계획 67).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub floating_ips: Option<u64>,
    /// 네트워크 수(계획 67, 네트워크 폴더만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub networks: Option<u64>,
    /// 부하 분산기 수(계획 67, 네트워크 폴더만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub load_balancers: Option<u64>,
    /// 하위 트리 VM들의 백업이 차지한다고 보는 바이트(계획 68 §13, VM 폴더만): 저장소 백업은 처음 쓴 바이트, 풀 백업은
    /// 파일 크기 합. 지운 VM의 백업은 백업한 때의 VM 폴더에 든다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub backup_bytes: Option<u64>,
    /// GPU 풀마다 쓰는 GPU 단위의 합(계획 94 §11 — passthrough 장치·vGPU·MIG 인스턴스 하나 = 1, VM 폴더만). 켤 때 센다.
    /// 비면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub gpus: std::collections::BTreeMap<String, u32>,
}

impl FolderQuota {
    /// 어느 차원에도 상한이 없다.
    pub fn is_empty(&self) -> bool {
        *self == FolderQuota::default()
    }
}

/// 폴더 하위 트리의 사용량(할당 기준, 전원과 무관). 할당량과 같은 칸이다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FolderUsage {
    pub vcpus: u64,
    pub memory_mib: u64,
    pub disk_bytes: u64,
    pub vms: u64,
    /// 전용 VM의 vCPU 자리(계획 64). 0이면 쓰지 않아 지금 응답 그대로다.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub dedicated_vcpus: u64,
    /// 라우터 수(계획 66). 0이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub routers: u64,
    /// 유동 IP 수(계획 66, 부하 분산기의 바깥 VIP 포함). 0이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub floating_ips: u64,
    /// 네트워크 수(계획 67). 0이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub networks: u64,
    /// 부하 분산기 수(계획 67). 0이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub load_balancers: u64,
    /// 백업 바이트(계획 68). 0이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub backup_bytes: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum FolderError {
    #[error(
        "invalid folder name {0:?}: use 1-64 characters without '/', control characters or surrounding spaces"
    )]
    BadName(String),
    #[error("a quota can only be set on a vm, network or workspace folder")]
    QuotaOnNonVm,
    #[error("quota {0} cannot be set on a {1} folder")]
    QuotaDimension(QuotaDimension, &'static str),
    #[error("a folder cannot be its own parent")]
    OwnParent,
    #[error("trusted hosts can only be required on a vm or workspace folder")]
    TrustOnNonVm,
}

impl FolderSpec {
    /// 스펙만으로 보는 검사. 부모가 있는지·종류가 같은지·순환·깊이는 상태 머신이 본다.
    pub fn validate(&self, id: Uuid) -> Result<(), FolderError> {
        validate_folder_name(&self.name)?;
        if let Some(quota) = &self.quota {
            let allowed = self.kind.quota_dimensions();
            if allowed.is_empty() {
                return Err(FolderError::QuotaOnNonVm);
            }
            if let Some(d) = QuotaDimension::ALL
                .into_iter()
                .find(|d| d.limit(quota).is_some() && !allowed.contains(d))
            {
                return Err(FolderError::QuotaDimension(d, self.kind.as_str()));
            }
        }
        if self.trusted_hosts && !matches!(self.kind, FolderKind::Vm | FolderKind::Workspace) {
            return Err(FolderError::TrustOnNonVm);
        }
        if self.parent == Some(id) {
            return Err(FolderError::OwnParent);
        }
        Ok(())
    }

    /// 형제 이름 중복을 막는 키 `"{부모 id 또는 root}/{소문자 이름}"`. 종류마다 따로 센다.
    pub fn sibling_key(&self) -> String {
        let parent = self
            .parent
            .map_or_else(|| format!("root-{}", self.kind.as_str()), |p| p.to_string());
        format!("{parent}/{}", self.name.to_lowercase())
    }
}

/// 폴더 화면 이름 규칙: 1~64자, `/`(경로 구분자)와 제어 문자가 없고 앞뒤 공백이 없다.
pub fn validate_folder_name(name: &str) -> Result<(), FolderError> {
    let ok = (1..=MAX_FOLDER_NAME).contains(&name.chars().count())
        && name.trim() == name
        && !name.chars().any(|c| c == '/' || c.is_control());
    if ok {
        Ok(())
    } else {
        Err(FolderError::BadName(name.to_string()))
    }
}

/// 폴더 경로(`/teamA/prod`)를 이름 조각으로 나눈다. 루트는 `/`이고 빈 목록이다. 앞 `/`는 있어도 없어도 되고 끝
/// `/`는 무시한다. 조각마다 이름 규칙을 본다.
pub fn parse_folder_path(path: &str) -> Result<Vec<&str>, FolderError> {
    let trimmed = path.strip_prefix('/').unwrap_or(path);
    let trimmed = trimmed.strip_suffix('/').unwrap_or(trimmed);
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let parts: Vec<&str> = trimmed.split('/').collect();
    for p in &parts {
        validate_folder_name(p)?;
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, kind: FolderKind) -> FolderSpec {
        FolderSpec {
            name: name.into(),
            kind,
            parent: None,
            quota: None,
            trusted_hosts: false,
        }
    }

    #[test]
    fn folder_storage_format() {
        let parent = Uuid::from_u128(7);
        let f = FolderSpec {
            parent: Some(parent),
            quota: Some(FolderQuota {
                vcpus: Some(32),
                vms: Some(20),
                ..FolderQuota::default()
            }),
            ..spec("prod", FolderKind::Vm)
        };
        let json = serde_json::to_value(&f).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "name": "prod", "kind": "vm", "parent": parent.to_string(),
                                "quota": { "vcpus": 32, "vms": 20 } })
        );
        assert_eq!(serde_json::from_value::<FolderSpec>(json).unwrap(), f);
        // 루트 바로 아래, 할당량 없음
        let json = serde_json::to_value(spec("Team A", FolderKind::Storage)).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "name": "Team A", "kind": "storage" })
        );
        assert!(
            serde_json::from_value::<FolderSpec>(
                serde_json::json!({ "name": "a", "kind": "vm", "x": 1 })
            )
            .is_err()
        );
        assert!(
            serde_json::from_value::<FolderSpec>(
                serde_json::json!({ "name": "a", "kind": "volume" })
            )
            .is_err()
        );
        assert_eq!(FolderSpec::KIND, Kind::Folder);
        assert_eq!(serde_json::to_value(Kind::Folder).unwrap(), "folder");
    }

    #[test]
    fn validates_folder_specs() {
        let id = Uuid::from_u128(1);
        for ok in ["prod", "Team A", "팀-가", "a", &"x".repeat(64)] {
            assert_eq!(spec(ok, FolderKind::Vm).validate(id), Ok(()), "{ok}");
        }
        for bad in ["", " a", "a ", "a/b", "/", "a\nb", &"x".repeat(65)] {
            assert!(
                matches!(
                    spec(bad, FolderKind::Vm).validate(id),
                    Err(FolderError::BadName(_))
                ),
                "{bad:?}"
            );
        }
        let quota = Some(FolderQuota {
            vms: Some(1),
            ..FolderQuota::default()
        });
        let f = FolderSpec {
            quota: quota.clone(),
            ..spec("a", FolderKind::Storage)
        };
        assert_eq!(f.validate(id), Err(FolderError::QuotaOnNonVm));
        // 계획 66: 네트워크 폴더에는 라우터·유동 IP 수만, VM 폴더에는 VM 차원만
        let f = FolderSpec {
            quota,
            ..spec("a", FolderKind::Network)
        };
        assert_eq!(
            f.validate(id),
            Err(FolderError::QuotaDimension(QuotaDimension::Vms, "network"))
        );
        let net_quota = Some(FolderQuota {
            routers: Some(2),
            floating_ips: Some(5),
            ..FolderQuota::default()
        });
        let f = FolderSpec {
            quota: net_quota.clone(),
            ..spec("a", FolderKind::Network)
        };
        assert_eq!(f.validate(id), Ok(()));
        let f = FolderSpec {
            quota: net_quota.clone(),
            ..spec("a", FolderKind::Vm)
        };
        assert_eq!(
            f.validate(id),
            Err(FolderError::QuotaDimension(QuotaDimension::Routers, "vm"))
        );
        assert_eq!(
            f.validate(id).unwrap_err().to_string(),
            "quota routers cannot be set on a vm folder"
        );
        let f = FolderSpec {
            quota: net_quota,
            ..spec("a", FolderKind::Storage)
        };
        assert_eq!(f.validate(id), Err(FolderError::QuotaOnNonVm));
        let f = FolderSpec {
            parent: Some(id),
            ..spec("a", FolderKind::Vm)
        };
        assert_eq!(f.validate(id), Err(FolderError::OwnParent));
    }

    #[test]
    fn sibling_key_ignores_case_and_separates_trees() {
        let p = Uuid::from_u128(9);
        let a = FolderSpec {
            parent: Some(p),
            ..spec("Prod", FolderKind::Vm)
        };
        assert_eq!(a.sibling_key(), format!("{p}/prod"));
        assert_eq!(spec("Prod", FolderKind::Vm).sibling_key(), "root-vm/prod");
        assert_ne!(
            spec("prod", FolderKind::Vm).sibling_key(),
            spec("prod", FolderKind::Network).sibling_key()
        );
    }

    #[test]
    fn folder_kind_maps_resource_kinds() {
        for fk in FolderKind::ALL {
            for kind in fk.member_kinds() {
                let tree = FolderKind::of(*kind).unwrap();
                assert!(fk.accepts(tree), "{fk:?} {kind:?}");
                if fk != FolderKind::Workspace {
                    assert_eq!(tree, fk);
                }
            }
            assert_eq!(serde_json::to_value(fk).unwrap(), fk.as_str());
        }
        assert_eq!(FolderKind::Network.member_kinds()[0], Kind::Network);
        // 폴더에 드는 종류는 모두 어느 트리의 member_kinds에 있다.
        for kind in Kind::ALL {
            if let Some(fk) = FolderKind::of(kind) {
                assert!(fk.member_kinds().contains(&kind), "{kind:?}");
            }
        }
        assert_eq!(FolderKind::of(Kind::Volume), None);
        assert_eq!(FolderKind::of(Kind::Folder), None);
    }

    /// 계획 83: 공간은 세 트리의 리소스와 모든 종류의 자식 폴더를 받고, 종류 폴더는 같은 종류만 받는다. 할당량
    /// 차원은 VM ∪ 네트워크, 형제 키의 루트는 `root-workspace`.
    #[test]
    fn workspace_accepts_every_tree() {
        use FolderKind::*;
        let table = [
            (Vm, Vm, true),
            (Vm, Network, false),
            (Vm, Workspace, false),
            (Network, Network, true),
            (Network, Storage, false),
            (Storage, Storage, true),
            (Storage, Workspace, false),
            (Workspace, Vm, true),
            (Workspace, Network, true),
            (Workspace, Storage, true),
            (Workspace, Workspace, true),
            (Workspace, Host, true),
            (Host, Host, true),
            (Host, Vm, false),
            (Host, Workspace, false),
            (Vm, Host, false),
        ];
        for (holder, held, ok) in table {
            assert_eq!(holder.accepts(held), ok, "{holder:?} holds {held:?}");
        }
        let mut union: Vec<Kind> = [Vm, Network, Storage, Host]
            .iter()
            .flat_map(|k| k.member_kinds())
            .copied()
            .collect();
        let mut ws = Workspace.member_kinds().to_vec();
        union.sort_by_key(|k| k.as_str());
        ws.sort_by_key(|k| k.as_str());
        assert_eq!(ws, union);
        assert_eq!(Workspace.member_kinds()[0], Kind::Vm);
        let mut dims: Vec<QuotaDimension> = [Vm, Network]
            .iter()
            .flat_map(|k| k.quota_dimensions())
            .copied()
            .collect();
        dims.sort_by_key(|d| d.as_str());
        let mut wdims = Workspace.quota_dimensions().to_vec();
        wdims.sort_by_key(|d| d.as_str());
        assert_eq!(wdims, dims);
        assert_eq!(wdims.len(), QuotaDimension::ALL.len());
        // 저장 형식: "workspace"로 왕복하고, VM·네트워크 할당량을 함께 건다.
        let f = FolderSpec {
            quota: Some(FolderQuota {
                vcpus: Some(64),
                routers: Some(1),
                ..FolderQuota::default()
            }),
            ..spec("team-a", Workspace)
        };
        let json = serde_json::to_value(&f).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "name": "team-a", "kind": "workspace",
                                "quota": { "vcpus": 64, "routers": 1 } })
        );
        assert_eq!(serde_json::from_value::<FolderSpec>(json).unwrap(), f);
        assert_eq!(f.validate(Uuid::from_u128(1)), Ok(()));
        assert_eq!(f.sibling_key(), "root-workspace/team-a");
    }

    #[test]
    fn parses_folder_paths() {
        assert_eq!(parse_folder_path("/").unwrap(), Vec::<&str>::new());
        assert_eq!(parse_folder_path("").unwrap(), Vec::<&str>::new());
        assert_eq!(
            parse_folder_path("/teamA/prod").unwrap(),
            vec!["teamA", "prod"]
        );
        assert_eq!(parse_folder_path("teamA/").unwrap(), vec!["teamA"]);
        for bad in ["//a", "/a//b", "/ a", "/a /b"] {
            assert!(parse_folder_path(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn empty_quota() {
        assert!(FolderQuota::default().is_empty());
        let q: FolderQuota = serde_json::from_str("{}").unwrap();
        assert!(q.is_empty());
        assert_eq!(serde_json::to_string(&q).unwrap(), "{}");
        assert!(serde_json::from_str::<FolderQuota>(r#"{"cpus":1}"#).is_err());
    }

    /// 계획 67: 네트워크·부하 분산기 수가 없으면 옛 할당량·사용량 JSON이 바이트까지 같고, 있으면 왕복한다. 네트워크
    /// 폴더에만 걸린다.
    #[test]
    fn network_and_load_balancer_quotas_are_written_only_when_set() {
        let old = r#"{"routers":1,"floating_ips":4}"#;
        let q: FolderQuota = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string(&q).unwrap(), old);
        let old =
            r#"{"vcpus":0,"memory_mib":0,"disk_bytes":0,"vms":0,"routers":1,"floating_ips":2}"#;
        let u: FolderUsage = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string(&u).unwrap(), old);
        let q = FolderQuota {
            networks: Some(10),
            load_balancers: Some(2),
            ..FolderQuota::default()
        };
        let json = serde_json::to_string(&q).unwrap();
        assert_eq!(json, r#"{"networks":10,"load_balancers":2}"#);
        assert_eq!(serde_json::from_str::<FolderQuota>(&json).unwrap(), q);
        let u = FolderUsage {
            networks: 3,
            load_balancers: 1,
            ..FolderUsage::default()
        };
        let json = serde_json::to_string(&u).unwrap();
        assert_eq!(
            json,
            r#"{"vcpus":0,"memory_mib":0,"disk_bytes":0,"vms":0,"networks":3,"load_balancers":1}"#
        );
        assert_eq!(serde_json::from_str::<FolderUsage>(&json).unwrap(), u);
        let id = Uuid::from_u128(1);
        let f = FolderSpec {
            quota: Some(q.clone()),
            ..spec("a", FolderKind::Network)
        };
        assert_eq!(f.validate(id), Ok(()));
        let f = FolderSpec {
            quota: Some(q),
            ..spec("a", FolderKind::Vm)
        };
        assert_eq!(
            f.validate(id),
            Err(FolderError::QuotaDimension(QuotaDimension::Networks, "vm"))
        );
        assert_eq!(
            FolderKind::of(Kind::LoadBalancer),
            Some(FolderKind::Network)
        );
        assert_eq!(
            FolderKind::of(Kind::NetworkMigration),
            Some(FolderKind::Network)
        );
    }

    /// 계획 68: 백업 바이트가 없으면 옛 할당량·사용량 JSON이 바이트까지 같고, 있으면 왕복한다. VM 폴더에만 걸리고, 백업
    /// 저장소는 폴더에 들지 않는다(루트).
    #[test]
    fn backup_bytes_quota_is_written_only_when_set() {
        let old = r#"{"vcpus":8,"dedicated_vcpus":4}"#;
        let q: FolderQuota = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string(&q).unwrap(), old);
        let old = r#"{"vcpus":2,"memory_mib":1024,"disk_bytes":10,"vms":1}"#;
        let u: FolderUsage = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string(&u).unwrap(), old);
        let q = FolderQuota {
            backup_bytes: Some(2 << 40),
            ..FolderQuota::default()
        };
        let json = serde_json::to_string(&q).unwrap();
        assert_eq!(json, r#"{"backup_bytes":2199023255552}"#);
        assert_eq!(serde_json::from_str::<FolderQuota>(&json).unwrap(), q);
        let u = FolderUsage {
            backup_bytes: 5,
            ..FolderUsage::default()
        };
        let json = serde_json::to_string(&u).unwrap();
        assert_eq!(
            json,
            r#"{"vcpus":0,"memory_mib":0,"disk_bytes":0,"vms":0,"backup_bytes":5}"#
        );
        assert_eq!(serde_json::from_str::<FolderUsage>(&json).unwrap(), u);
        let id = Uuid::from_u128(1);
        let f = FolderSpec {
            quota: Some(q.clone()),
            ..spec("a", FolderKind::Vm)
        };
        assert_eq!(f.validate(id), Ok(()));
        let f = FolderSpec {
            quota: Some(q),
            ..spec("a", FolderKind::Network)
        };
        assert_eq!(
            f.validate(id),
            Err(FolderError::QuotaDimension(
                QuotaDimension::BackupBytes,
                "network"
            ))
        );
        assert_eq!(FolderKind::of(Kind::BackupStore), None);
    }

    /// 계획 66: 새 차원이 없으면 옛 할당량·사용량 JSON이 바이트까지 같고, 있으면 왕복한다.
    #[test]
    fn network_quota_fields_are_written_only_when_set() {
        let old = r#"{"vcpus":32,"memory_mib":65536,"vms":20,"dedicated_vcpus":4}"#;
        let q: FolderQuota = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string(&q).unwrap(), old);
        let old = r#"{"vcpus":2,"memory_mib":1024,"disk_bytes":10,"vms":1}"#;
        let u: FolderUsage = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string(&u).unwrap(), old);
        let q = FolderQuota {
            routers: Some(1),
            floating_ips: Some(4),
            ..FolderQuota::default()
        };
        let json = serde_json::to_string(&q).unwrap();
        assert_eq!(json, r#"{"routers":1,"floating_ips":4}"#);
        assert_eq!(serde_json::from_str::<FolderQuota>(&json).unwrap(), q);
        let u = FolderUsage {
            routers: 1,
            floating_ips: 2,
            ..FolderUsage::default()
        };
        let json = serde_json::to_string(&u).unwrap();
        assert_eq!(
            json,
            r#"{"vcpus":0,"memory_mib":0,"disk_bytes":0,"vms":0,"routers":1,"floating_ips":2}"#
        );
        assert_eq!(serde_json::from_str::<FolderUsage>(&json).unwrap(), u);
    }
}
