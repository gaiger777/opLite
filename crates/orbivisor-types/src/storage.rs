use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::node::{Node, PoolState, SanPath, SanPathState};
use crate::resource::{Kind, Resource, ResourceSpec};
use crate::runtime::ImageFormat;
use crate::secret::Secret;

pub type StoragePool = Resource<StoragePoolSpec, StoragePoolStatus>;
pub type Volume = Resource<VolumeSpec, VolumeStatus>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct StoragePoolSpec {
    pub backend: PoolBackend,
    /// 이 풀을 쓸 수 있는 노드. 비어 있으면 모든 노드.
    #[serde(default)]
    pub nodes: Vec<Uuid>,
    /// 모든 노드가 같은 데이터를 보는 공유 스토리지인지. NFS·RBD·공유 LVM 풀은 늘 공유다(`is_shared`).
    #[serde(default)]
    pub shared: bool,
    /// 백업 파일(`{루트}/backups/`)을 둘 수 있는 백업 풀인지. dir·NFS 풀만 된다. 켜도 VM 디스크는 그대로 둔다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub backups: bool,
    /// 든 스토리지 폴더(계획 62, `Folder` id). 없으면 스토리지 트리의 루트이고 쓰지 않아 옛 노드도 풀을 푼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub folder: Option<Uuid>,
    /// 백업 잠금 정책(계획 78 §3.1, 1~3650일, 백업 풀만): 이 풀의 `ready` 백업은 만든 뒤 이 날 수 동안 누구도 지우지
    /// 못한다. 늘리기만 된다. 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, minimum = 1, maximum = 3650)
    )]
    pub backup_lock_days: Option<u32>,
    /// 볼륨을 지울 때 남은 데이터를 지우는 방법(계획 127-5). `none`(기본)이면 쓰지 않아 옛 노드도 풀을 푼다(넣기는 기능
    /// `volume-wipe` 뒤).
    #[serde(default, skip_serializing_if = "WipeMode::is_none")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub wipe_on_delete: WipeMode,
}

/// 볼륨을 지우기 전에 그 내용을 지우는 방법(계획 127-5). 암호화 볼륨은 방법과 상관없이 LUKS 머리를 0으로 덮는다(암호 지우기).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum WipeMode {
    /// 지우지 않는다(지금까지와 같다).
    #[default]
    None,
    /// 볼륨 전체를 0으로 덮어쓴다(파일은 쓰인 부분만). 크기에 비례해 걸린다.
    Zero,
    /// 저장소에 블록을 돌려준다(블록 장치 `BLKDISCARD`, 파일 구멍 뚫기). 빠르지만 물리 매체에서 지워지는지는 저장소에 달렸다.
    Discard,
}

impl WipeMode {
    pub fn is_none(&self) -> bool {
        *self == WipeMode::None
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            WipeMode::None => "none",
            WipeMode::Zero => "zero",
            WipeMode::Discard => "discard",
        }
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl ResourceSpec for StoragePoolSpec {
    const KIND: Kind = Kind::StoragePool;
    type Status = StoragePoolStatus;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case", tag = "kind", deny_unknown_fields)]
pub enum PoolBackend {
    /// 로컬 디렉터리에 이미지 파일을 둔다.
    Dir {
        #[cfg_attr(feature = "openapi", schema(value_type = String))]
        path: PathBuf,
    },
    /// NFS 내보내기를 노드마다 마운트하고 그 안에 이미지 파일을 둔다. 늘 공유 풀이다.
    Nfs {
        /// 호스트 이름 또는 IP. IPv6는 `[...]` 없이 적는다.
        server: String,
        /// 서버의 내보내기 경로(절대 경로)
        export: String,
        /// `mount -o`에 넘길 쉼표 목록(예: `hard,timeo=600`). 늘 붙는 `nosuid,nodev,noexec,retry=0` 뒤에
        /// 붙고, 마운트의 성격을 바꾸는 옵션(`bind`, `remount`, `exec` 등)은 받지 않는다. 버전이 없으면
        /// 4.1(서버가 모르면 서버와 정한 버전).
        #[serde(default)]
        options: Option<String>,
    },
    /// 노드의 LVM thin pool에 볼륨마다 thin LV(`opl-{id}`, raw)를 둔다. 노드 로컬 풀이고, VG와 thin
    /// pool은 관리자가 노드마다 같은 이름으로 만들어 둔다.
    LvmThin {
        /// 볼륨 그룹 이름
        vg: String,
        /// VG 안의 thin pool LV 이름
        thinpool: String,
    },
    /// 노드의 ZFS 데이터셋 아래에 볼륨마다 sparse zvol(`{dataset}/opl-{id}`, raw)을 둔다. 노드 로컬
    /// 풀이고, 데이터셋은 관리자가 노드마다 같은 이름으로 만들어 둔다.
    Zfs {
        /// zvol을 둘 데이터셋 이름(예: `tank/opl`)
        dataset: String,
    },
    /// Ceph RBD 풀에 볼륨마다 raw 이미지(`opl-{id}`)를 둔다. 모든 노드가 같은 이미지를 보는 공유
    /// 풀이고, Ceph 클러스터와 노드의 ceph.conf·키링은 관리자가 준비해 둔다.
    Rbd {
        /// Ceph 풀 이름
        pool: String,
        /// 풀 안의 RBD 네임스페이스. 없으면 기본 네임스페이스.
        #[serde(default)]
        namespace: Option<String>,
        /// Ceph 클라이언트 id(`client.` 없이). 없으면 `admin`.
        #[serde(default)]
        user: Option<String>,
        /// ceph.conf 절대 경로. 없으면 Ceph 기본(`/etc/ceph/ceph.conf`).
        #[serde(default)]
        conf: Option<String>,
    },
    /// 여러 노드가 함께 보는 LUN 위의 공유 VG(lvmlockd)에 볼륨마다 두꺼운 LV(`opl-{id}`, raw)를 둔다.
    /// 늘 공유 풀이고, 공유 VG와 lvmlockd·sanlock은 관리자가 준비해 둔다.
    LvmShared {
        /// 공유 볼륨 그룹 이름
        vg: String,
        /// VG가 놓인 iSCSI LUN. 있으면 노드가 그 타깃에 로그인한다. 없으면 LUN이 이미 보인다(FC 등).
        #[serde(default)]
        iscsi: Option<IscsiTarget>,
        /// VG가 놓인 NVMe/TCP 서브시스템(계획 181). 있으면 노드가 거기에 붙는다. `iscsi`와 함께 쓰지 못한다. 없으면 쓰지 않아
        /// 옛 노드도 풀을 푼다(기능 `san-connect`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        nvme: Option<NvmeTarget>,
    },
    /// CephFS 파일 시스템(계획 194, 기능 `ceph-fs`)을 노드마다 마운트하고 그 안에 이미지 파일을 둔다. 늘 공유 풀이다. 커널
    /// 클라이언트를 쓰고, 마운트에는 늘 `nosuid,nodev,noexec`가 붙는다.
    Cephfs {
        /// 파일 시스템 이름
        fs: String,
        /// 파일 시스템 안에서 풀로 쓸 폴더(절대 경로). 없으면 맨 위
        #[serde(default)]
        path: Option<String>,
        /// Ceph 클라이언트 id(`client.` 없이). 없으면 `admin`. 비밀 키는 conf와 같은 폴더의 `ceph.client.{user}.secret`(키만 든
        /// 파일)이 있으면 거기서, 없으면 conf의 키링에서 읽는다.
        #[serde(default)]
        user: Option<String>,
        /// ceph.conf 절대 경로. 없으면 Ceph 기본(`/etc/ceph/ceph.conf`).
        #[serde(default)]
        conf: Option<String>,
    },
}

/// 노드가 붙을 NVMe/TCP 서브시스템(계획 181)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NvmeTarget {
    /// 붙을 포털 `호스트[:포트]` 또는 `[IPv6][:포트]`(포트가 없으면 4420). 1~[`MAX_NVME_PORTALS`]개, 둘 이상이면 커널의 다중 경로
    pub portals: Vec<String>,
    /// 서브시스템 NQN(`nqn.`으로 시작)
    pub nqn: String,
    /// DH-HMAC-CHAP 인증. 없으면 인증 없이 붙는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub auth: Option<NvmeAuth>,
}

/// NVMe DH-HMAC-CHAP 키. 비밀은 iSCSI CHAP처럼 쓰기만 한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NvmeAuth {
    /// 노드가 자기를 증명하는 키(`DHHC-1:…:…:`). 쓰기만 — 응답에 없다.
    #[serde(default, skip_serializing_if = "Secret::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = String, write_only))]
    pub key: Secret,
    /// 배열도 노드에 자기를 증명한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub mutual: Option<NvmeMutual>,
}

/// 배열 쪽 DH-HMAC-CHAP 키
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NvmeMutual {
    /// 배열의 키(`DHHC-1:…:…:`). 노드의 키와 달라야 한다. 쓰기만 — 응답에 없다.
    #[serde(default, skip_serializing_if = "Secret::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = String, write_only))]
    pub key: Secret,
}

/// NVMe 포털 수 상한
pub const MAX_NVME_PORTALS: usize = 8;

impl NvmeTarget {
    /// 노드가 커널 옵션 문자열(쉼표로 나눔)에 넣기 전에도 다시 부른다.
    pub fn validate(&self) -> Result<(), PoolError> {
        if !(1..=MAX_NVME_PORTALS).contains(&self.portals.len()) {
            return Err(PoolError::NvmePortalCount(self.portals.len()));
        }
        let mut seen = std::collections::BTreeSet::new();
        for portal in &self.portals {
            if !valid_portal(portal) {
                return Err(PoolError::BadNvmePortal(portal.clone()));
            }
            if !seen.insert(nvme_address(portal)) {
                return Err(PoolError::DuplicateNvmePortal(portal.clone()));
            }
        }
        if !valid_nqn(&self.nqn) {
            return Err(PoolError::BadNqn(self.nqn.clone()));
        }
        if let Some(auth) = &self.auth {
            let mutual = auth.mutual.as_ref().map(|m| &m.key);
            for key in std::iter::once(&auth.key).chain(mutual) {
                if !valid_dhchap_key(key.expose()) {
                    return Err(PoolError::BadDhchapKey);
                }
            }
            if mutual == Some(&auth.key) {
                return Err(PoolError::SameMutualKey);
            }
        }
        Ok(())
    }
}

/// 검사를 지난 NVMe 포털의 (소문자 호스트, 포트). 대괄호는 벗기고 포트가 없으면 4420.
pub fn nvme_address(portal: &str) -> (String, u16) {
    let (host, port) = match portal.strip_prefix('[').and_then(|r| r.split_once(']')) {
        Some((host, port)) => (host, port.strip_prefix(':')),
        None => match portal.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (portal, None),
        },
    };
    let port = port.and_then(|p| p.parse().ok()).unwrap_or(4420);
    (host.to_ascii_lowercase(), port)
}

/// NQN: `nqn.`으로 시작하는 보이는 ASCII 223바이트 이하. 커널 옵션을 나누는 쉼표는 받지 않는다.
fn valid_nqn(nqn: &str) -> bool {
    (5..=223).contains(&nqn.len())
        && nqn.starts_with("nqn.")
        && nqn.bytes().all(|c| c.is_ascii_graphic() && c != b',')
}

/// `DHHC-1:<00~03>:<base64(키 32·48·64바이트 + CRC-32 리틀 엔디언)>:`
fn valid_dhchap_key(key: &str) -> bool {
    use base64::Engine;
    let Some((hash, data)) = key
        .strip_prefix("DHHC-1:")
        .and_then(|k| k.strip_suffix(':'))
        .and_then(|k| k.split_once(':'))
    else {
        return false;
    };
    let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(data) else {
        return false;
    };
    let Some((secret, sum)) = raw.split_last_chunk::<4>() else {
        return false;
    };
    // 해시 01·02·03은 키 길이가 정해져 있다(00은 세 길이 모두).
    let length = match hash {
        "00" => matches!(secret.len(), 32 | 48 | 64),
        "01" => secret.len() == 32,
        "02" => secret.len() == 48,
        "03" => secret.len() == 64,
        _ => false,
    };
    length && crc32(secret) == u32::from_le_bytes(*sum)
}

/// CRC-32(IEEE)
fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |c, _| {
            (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg())
        })
    })
}

/// 노드가 로그인할 iSCSI 타깃
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct IscsiTarget {
    /// `호스트[:포트]` 또는 `[IPv6][:포트]`
    pub portal: String,
    /// 더 로그인할 포털(계획 91 — iSCSI 다중 경로, 최대 [`MAX_EXTRA_PORTALS`]개, 겹침·`portal`과 같은 것 없음). 비면 쓰지 않아
    /// 옛 노드도 풀을 푼다(기능 `iscsi-chap`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub portals: Vec<String>,
    /// 타깃 이름(`iqn.`·`eui.`·`naa.`로 시작)
    pub target: String,
    /// CHAP 인증(계획 91). 없으면 쓰지 않아 옛 노드도 풀을 푼다(기능 `iscsi-chap`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub chap: Option<IscsiChap>,
}

impl IscsiTarget {
    /// 로그인할 포털 모두(`portal` 먼저)
    pub fn all_portals(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.portal.as_str()).chain(self.portals.iter().map(String::as_str))
    }

    /// 계획 91의 칸(CHAP·추가 포털)을 쓰는지. 쓰지 않으면 노드는 옛 길(발견 → 로그인) 그대로 로그인한다.
    pub fn extended(&self) -> bool {
        self.chap.is_some() || !self.portals.is_empty()
    }
}

/// 추가 포털 수 상한(`portal`과 합쳐 8)
pub const MAX_EXTRA_PORTALS: usize = 7;

/// iSCSI CHAP 자격(계획 91 §4.1): 노드가 타깃에 자기를 증명한다. 모든 노드가 같은 자격을 쓴다. 비밀은 Raft에만 두고 API 보기·
/// watch·설정 이력·선언형 내보내기에서 뺀다(보기에서 빠진 비밀은 비어 있는 값으로 읽히고 적지 않는다).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct IscsiChap {
    /// CHAP 사용자 이름(1~255바이트, 보이는 ASCII)
    pub user: String,
    /// CHAP 비밀(12~255바이트, 보이는 ASCII). 쓰기만 — 응답에 없다.
    #[serde(default, skip_serializing_if = "Secret::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = String, write_only))]
    pub secret: Secret,
    /// 상호 CHAP: 타깃이 노드에 자기를 증명한다. 비밀은 단방향 비밀과 달라야 한다(RFC 3720).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub mutual: Option<ChapPair>,
}

/// 상호 CHAP의 타깃 쪽 자격
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ChapPair {
    /// 타깃의 CHAP 사용자 이름(1~255바이트, 보이는 ASCII)
    pub user: String,
    /// 타깃의 CHAP 비밀(12~255바이트, 보이는 ASCII). 쓰기만 — 응답에 없다.
    #[serde(default, skip_serializing_if = "Secret::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = String, write_only))]
    pub secret: Secret,
}

impl IscsiChap {
    /// 사용자 이름 1~255바이트·비밀 12~255바이트, 모두 보이는 ASCII(0x21~0x7e), 상호 비밀은 단방향 비밀과 다름.
    /// 오류 글에는 비밀을 넣지 않는다.
    pub fn validate(&self) -> Result<(), PoolError> {
        let pairs = std::iter::once((&self.user, &self.secret))
            .chain(self.mutual.iter().map(|m| (&m.user, &m.secret)));
        for (user, secret) in pairs {
            if !chap_text(user, 1) {
                return Err(PoolError::BadChapUser(user.clone()));
            }
            if !chap_text(secret.expose(), 12) {
                return Err(PoolError::BadChapSecret);
            }
        }
        if self
            .mutual
            .as_ref()
            .is_some_and(|m| m.secret == self.secret)
        {
            return Err(PoolError::SameMutualSecret);
        }
        Ok(())
    }
}

/// Ceph 클라이언트 id와 conf 경로 검사(RBD·CephFS 풀이 함께 쓴다)
fn check_ceph_client(user: Option<&str>, conf: Option<&str>) -> Result<(), PoolError> {
    if let Some(user) = user {
        if !valid_ceph_name(user) {
            return Err(PoolError::BadRbdName(user.into()));
        }
        // `rbd --id`, QEMU `user`, `mount.ceph`는 `client.` 없는 id를 받는다.
        if user.starts_with("client.") {
            return Err(PoolError::RbdUserPrefix(user.into()));
        }
    }
    if let Some(conf) = conf
        && (!conf.starts_with('/') || conf.chars().any(|c| c.is_control() || ",:=".contains(c)))
    {
        return Err(PoolError::BadRbdConf(conf.into()));
    }
    Ok(())
}

/// CHAP 사용자·비밀 꼴: `min`~255바이트의 보이는 ASCII
fn chap_text(s: &str, min: usize) -> bool {
    (min..=255).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_graphic())
}

impl StoragePoolSpec {
    /// 백엔드별 값 검사. API가 풀을 만들 때 부른다.
    pub fn validate(&self) -> Result<(), PoolError> {
        // 백업 파일은 파일 시스템이 있는 dir·NFS 풀에만 둔다.
        if self.backups
            && !matches!(
                self.backend,
                PoolBackend::Dir { .. } | PoolBackend::Nfs { .. } | PoolBackend::Cephfs { .. }
            )
        {
            return Err(PoolError::BackupsNotSupported);
        }
        if let Some(days) = self.backup_lock_days {
            if !self.backups {
                return Err(PoolError::BackupLockWithoutBackups);
            }
            if !(1..=crate::backup_lock::MAX_LOCK_DAYS).contains(&days) {
                return Err(PoolError::BackupLockDays(days));
            }
        }
        match &self.backend {
            PoolBackend::Dir { path } => {
                if !path.is_absolute() {
                    return Err(PoolError::RelativePath(path.clone()));
                }
            }
            PoolBackend::Nfs {
                server,
                export,
                options,
            } => {
                if !valid_server(server) {
                    return Err(PoolError::BadServer(server.clone()));
                }
                if !export.starts_with('/') || export.chars().any(char::is_control) {
                    return Err(PoolError::BadExport(export.clone()));
                }
                if let Some(options) = options
                    && (options.is_empty()
                        || options.chars().any(|c| c.is_whitespace() || c.is_control())
                        || options.split(',').any(denied_option))
                {
                    return Err(PoolError::BadOptions(options.clone()));
                }
            }
            PoolBackend::LvmThin { vg, thinpool } => {
                for name in [vg, thinpool] {
                    if !valid_lvm_name(name) {
                        return Err(PoolError::BadLvmName(name.clone()));
                    }
                }
            }
            PoolBackend::Zfs { dataset } => {
                if !valid_zfs_dataset(dataset) {
                    return Err(PoolError::BadZfsDataset(dataset.clone()));
                }
            }
            PoolBackend::Rbd {
                pool,
                namespace,
                user,
                conf,
            } => {
                for name in std::iter::once(pool).chain(namespace) {
                    if !valid_ceph_name(name) {
                        return Err(PoolError::BadRbdName(name.clone()));
                    }
                }
                check_ceph_client(user.as_deref(), conf.as_deref())?;
            }
            PoolBackend::Cephfs {
                fs,
                path,
                user,
                conf,
            } => {
                if !valid_ceph_name(fs) {
                    return Err(PoolError::BadRbdName(fs.clone()));
                }
                if let Some(path) = path
                    && (!path.starts_with('/')
                        || path.split('/').any(|p| p == "..")
                        || path.chars().any(|c| c.is_control() || c == ','))
                {
                    return Err(PoolError::BadCephfsPath(path.clone()));
                }
                check_ceph_client(user.as_deref(), conf.as_deref())?;
            }
            PoolBackend::LvmShared { vg, iscsi, nvme } => {
                if !valid_lvm_name(vg) {
                    return Err(PoolError::BadLvmName(vg.clone()));
                }
                if let Some(t) = nvme {
                    if iscsi.is_some() {
                        return Err(PoolError::IscsiAndNvme);
                    }
                    t.validate()?;
                }
                if let Some(t) = iscsi {
                    for portal in t.all_portals() {
                        if !valid_portal(portal) {
                            return Err(PoolError::BadIscsiPortal(portal.into()));
                        }
                    }
                    if t.portals.len() > MAX_EXTRA_PORTALS {
                        return Err(PoolError::TooManyIscsiPortals(t.portals.len()));
                    }
                    let mut seen = std::collections::BTreeSet::new();
                    for portal in t.all_portals() {
                        if !seen.insert(portal.to_ascii_lowercase()) {
                            return Err(PoolError::DuplicateIscsiPortal(portal.into()));
                        }
                    }
                    if !valid_iscsi_target(&t.target) {
                        return Err(PoolError::BadIscsiTarget(t.target.clone()));
                    }
                    if let Some(chap) = &t.chap {
                        chap.validate()?;
                    }
                }
            }
        }
        Ok(())
    }
}

/// NFS 서버: IPv6 주소이거나, 공백·`:`·`,`·`/`·`[`·`]` 없는 ASCII 이름·IPv4.
/// `mount`의 인자 `server:export`가 옵션으로 읽히지 않게 `-`로 시작하지 않는다.
fn valid_server(server: &str) -> bool {
    if server.parse::<std::net::Ipv6Addr>().is_ok() {
        return true;
    }
    !server.is_empty()
        && !server.starts_with('-')
        && server
            .bytes()
            .all(|c| c.is_ascii_graphic() && !b":,/[]".contains(&c))
}

/// iSCSI 포털: `호스트[:포트]` 또는 `[IPv6][:포트]`. 호스트는 NFS 서버와 같은 규칙이되 IPv6는
/// 포트와 헷갈리지 않게 `[...]`로 감싼다. 포트는 1–65535.
fn valid_portal(portal: &str) -> bool {
    let (host_ok, port) = match portal.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((addr, port)) => (addr.parse::<std::net::Ipv6Addr>().is_ok(), port),
            None => return false,
        },
        None => match portal.find(':') {
            Some(i) => (valid_server(&portal[..i]), &portal[i..]),
            None => (valid_server(portal), ""),
        },
    };
    host_ok
        && (port.is_empty()
            || port.strip_prefix(':').is_some_and(|p| {
                !p.is_empty()
                    && p.bytes().all(|c| c.is_ascii_digit())
                    && p.parse::<u16>().is_ok_and(|n| n > 0)
            }))
}

/// iSCSI 타깃 이름: `iqn.`·`eui.`·`naa.`로 시작하고 소문자·숫자·`.`·`:`·`-`로만 된 223바이트 이하
fn valid_iscsi_target(target: &str) -> bool {
    target.len() <= 223
        && ["iqn.", "eui.", "naa."]
            .iter()
            .any(|p| target.len() > p.len() && target.starts_with(p))
        && target
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b".:-".contains(&c))
}

/// LVM 이름(VG, LV): `A-Za-z0-9+_.-`의 1–127자이고 `-`로 시작하지 않는다(명령 옵션으로 읽히지 않게).
/// LVM이 받지 않는 이름(`.`·`..`, `snapshot`·`pvmove`로 시작, [`LVM_RESERVED`]를 담은 것)도 거절한다.
fn valid_lvm_name(name: &str) -> bool {
    (1..=127).contains(&name.len())
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"+_.-".contains(&c))
        && name != "."
        && name != ".."
        && !name.starts_with("snapshot")
        && !name.starts_with("pvmove")
        && !LVM_RESERVED.iter().any(|r| name.contains(r))
}

/// ZFS 데이터셋 이름: 177자 이하이고(zvol 스냅샷 `{dataset}/opl-{uuid}@{uuid}`가 ZFS 이름 상한
/// 255자 안에 들게) `/`로 나뉜 구성 요소가 비지 않는다. 구성 요소는
/// `A-Za-z0-9_.:-`로만 되고 `-`로 시작하지 않으며(명령 옵션으로 읽히지 않게) `.`·`..`이 아니다.
/// 첫 구성 요소(풀 이름)는 문자로 시작한다.
fn valid_zfs_dataset(name: &str) -> bool {
    name.len() <= 177
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('-')
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.:-".contains(&c))
        })
}

/// Ceph 이름(풀, 네임스페이스, 클라이언트 id): `A-Za-z0-9_.-`의 1–63자이고 `-`로 시작하지 않는다
/// (명령 옵션으로 읽히지 않게). QEMU 옵션 문자열에도 그대로 들어간다.
pub fn valid_ceph_name(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
}

/// LVM이 내부 LV 이름에 쓰므로 LV 이름에 담을 수 없는 문자열
const LVM_RESERVED: [&str; 12] = [
    "_cdata", "_cmeta", "_corig", "_mimage", "_mlog", "_pmspare", "_rimage", "_rmeta", "_tdata",
    "_tmeta", "_vorigin", "_vdata",
];

/// 받지 않는 마운트 옵션(`=` 앞 이름, 대소문자 무시). 다른 경로를 연결하거나(`bind`, `rbind`,
/// `move`), 기존 마운트를 바꾸거나(`remount`), 장치·setuid·실행을 허용하거나(`dev`, `suid`, `exec`),
/// 다른 프로그램을 부르는(`helper`, `x-*`, 그중 `X-mount.*`) 옵션, 마운트하지 못해도 뒤에서 다시
/// 시도하며 성공으로 돌아오는(`bg`) 옵션이다. opld는 늘 `nosuid,nodev,noexec,retry=0`을 붙인다.
fn denied_option(option: &str) -> bool {
    let name = option
        .split_once('=')
        .map_or(option, |(name, _)| name)
        .to_ascii_lowercase();
    matches!(
        name.as_str(),
        "bind" | "rbind" | "remount" | "move" | "suid" | "dev" | "exec" | "helper" | "bg"
    ) || name.starts_with("x-")
}

/// 모든 노드가 같은 데이터를 보는 풀인지. NFS·CephFS·RBD·공유 LVM 풀은 `shared` 값과 상관없이 공유이고,
/// LVM-thin·ZFS 풀은 늘 노드 로컬이다.
pub fn is_shared(pool: &StoragePool) -> bool {
    match pool.spec.backend {
        PoolBackend::Dir { .. } => pool.spec.shared,
        PoolBackend::Nfs { .. }
        | PoolBackend::Cephfs { .. }
        | PoolBackend::Rbd { .. }
        | PoolBackend::LvmShared { .. } => true,
        PoolBackend::LvmThin { .. } | PoolBackend::Zfs { .. } => false,
    }
}

/// [`pool_identity`]가 보는 노드 쪽 사실(그 풀을 확인한 노드의 `PoolState`에서)
#[derive(Debug, Clone, Copy, Default)]
pub struct PoolIdentityInput<'a> {
    /// RBD·CephFS 풀이 놓인 Ceph 클러스터의 fsid(`PoolState.ceph_fsid`)
    pub ceph_fsid: Option<&'a str>,
    /// 공유 LVM 풀의 VG(`PoolState.shared_vg`, 계획 91-4)
    pub shared_vg: Option<&'a crate::node::SharedVgState>,
}

impl<'a> PoolIdentityInput<'a> {
    /// 노드가 알린 풀 상태에서
    pub fn of(state: Option<&'a PoolState>) -> Self {
        Self {
            ceph_fsid: state.and_then(|s| s.ceph_fsid.as_deref()),
            shared_vg: state.and_then(|s| s.shared_vg.as_ref()),
        }
    }
}

/// 두 클러스터가 같은 저장소를 보는지 견줄 풀의 정체(계획 90 §8.4, 순수): NFS는 `nfs://<서버><내보내기>`(서버는 소문자,
/// IP는 표준 꼴, IPv6는 괄호, 내보내기는 `/`로 시작하고 겹친·끝 `/` 없음), RBD는 `rbd://<ceph fsid>/<풀>[/<네임스페이스>]`
/// (fsid는 노드가 풀을 확인할 때 읽은 `PoolState.ceph_fsid` — 모르면 정체 없음), 공유 LVM은 `lvm-shared://<VG UUID>`(계획
/// 91-4 §9.2 — 잠금 종류가 `sanlock`일 때만: sanlock 잠금 공간은 VG 안에 있어 같은 VG를 보는 모든 호스트가 어느 클러스터든
/// 같은 잠금을 쓴다. dlm은 corosync 클러스터마다 잠금이 따로라 정체 없음. UUID는 LVM 꼴 그대로 — 대소문자 구분). IQN·WWN은
/// 쓰지 않는다(경로마다 이름이 다르고 같은 LUN에 새 VG를 만들면 내용이 다르다). dir·LVM-thin·ZFS는 정체가 없다(늘 복사).
pub fn pool_identity(backend: &PoolBackend, input: PoolIdentityInput<'_>) -> Option<String> {
    let ceph_fsid = input.ceph_fsid;
    match backend {
        PoolBackend::Nfs { server, export, .. } => {
            let host = server.trim().trim_start_matches('[').trim_end_matches(']');
            let host = match host.parse::<std::net::IpAddr>() {
                Ok(std::net::IpAddr::V6(v6)) => match v6.to_ipv4_mapped() {
                    Some(v4) => v4.to_string(),
                    None => format!("[{v6}]"),
                },
                Ok(ip) => ip.to_string(),
                Err(_) => host.trim_end_matches('.').to_ascii_lowercase(),
            };
            let parts: Vec<&str> = export.split('/').filter(|p| !p.is_empty()).collect();
            Some(format!("nfs://{host}/{}", parts.join("/")))
        }
        PoolBackend::Rbd {
            pool, namespace, ..
        } => {
            let fsid = ceph_fsid?.trim().to_ascii_lowercase();
            if fsid.is_empty() {
                return None;
            }
            Some(match namespace.as_deref().filter(|n| !n.is_empty()) {
                Some(ns) => format!("rbd://{fsid}/{pool}/{ns}"),
                None => format!("rbd://{fsid}/{pool}"),
            })
        }
        PoolBackend::Cephfs { fs, path, .. } => {
            let fsid = ceph_fsid?.trim().to_ascii_lowercase();
            if fsid.is_empty() {
                return None;
            }
            let path = path.as_deref().unwrap_or_default();
            let parts = path.split('/').filter(|p| !p.is_empty() && *p != ".");
            Some(parts.fold(format!("cephfs://{fsid}/{fs}"), |id, part| {
                format!("{id}/{part}")
            }))
        }
        PoolBackend::LvmShared { .. } => {
            let vg = input.shared_vg?;
            let uuid = vg.uuid.trim();
            (vg.lock_type == "sanlock" && !uuid.is_empty()).then(|| format!("lvm-shared://{uuid}"))
        }
        PoolBackend::Dir { .. } | PoolBackend::LvmThin { .. } | PoolBackend::Zfs { .. } => None,
    }
}

/// 이 백엔드의 `format` 볼륨이 스냅샷을 담을 수 있는지. 파일 풀(dir, nfs, cephfs)은 qcow2 내부 스냅샷,
/// LVM-thin 풀은 raw 볼륨의 thin 스냅샷, ZFS 풀은 raw zvol의 ZFS 스냅샷, RBD 풀은 raw 이미지의 RBD
/// 스냅샷이다. 공유 LVM 풀은 LV 위 qcow2의 내부 스냅샷(계획 91 §7.2 — 파일 풀과 같은 방식)이고 raw LV는 담지 못한다.
pub fn pool_kind_supports_snapshots(backend: &PoolBackend, format: ImageFormat) -> bool {
    match backend {
        PoolBackend::Dir { .. }
        | PoolBackend::Nfs { .. }
        | PoolBackend::Cephfs { .. }
        | PoolBackend::LvmShared { .. } => format == ImageFormat::Qcow2,
        PoolBackend::LvmThin { .. } | PoolBackend::Zfs { .. } | PoolBackend::Rbd { .. } => {
            format == ImageFormat::Raw
        }
    }
}

/// 공유 LVM qcow2 볼륨의 클러스터 크기(계획 91 §6.1 `cluster_size=128k,extended_l2=on`)
pub const SHARED_QCOW2_CLUSTER: u64 = 128 << 10;

/// 공유 LVM qcow2 볼륨 LV의 여유 최소(64 MiB, 계획 91 §6.1·§7.3)
pub const SHARED_QCOW2_SLACK_MIN: u64 = 64 << 20;

/// 공유 LVM LV 크기의 단위(1 MiB)
pub const SHARED_LV_UNIT: u64 = 1 << 20;

/// 가상 크기 `virtual_bytes`인 공유 LVM qcow2 볼륨(128 KiB 클러스터·extended L2·16비트 refcount)의 모든 클러스터를 쓴
/// 크기 — `qemu-img measure`의 `fully-allocated`와 같은 셈(QEMU `qcow2_calc_prealloc_size`: 머리 1 클러스터 + L2 표 +
/// L1 표 + refcount 표·블록 + 데이터). API가 qemu-img 없이 스냅샷 예약을 셈한다(계획 91 §7.3).
pub fn qcow2_fully_allocated(virtual_bytes: u64) -> u64 {
    const L2E: u64 = 16; // extended L2 항목
    const L1E: u64 = 8;
    const REFTABLE_E: u64 = 8;
    const REFCOUNT_BITS: u64 = 16;
    let c = SHARED_QCOW2_CLUSTER;
    let data = virtual_bytes.div_ceil(c) * c;
    let mut meta = c; // 머리
    let nl2e = (data / c).div_ceil(c / L2E) * (c / L2E);
    meta += nl2e * L2E;
    let nl1e = (nl2e * L2E / c).div_ceil(c / L1E) * (c / L1E);
    meta += nl1e * L1E;
    // refcount 표·블록(QEMU `qcow2_refcount_metadata_size`, 넉넉히 늘리기 없음)
    let clusters = (meta + data) / c;
    let (per_block, per_table) = (c * 8 / REFCOUNT_BITS, c / REFTABLE_E);
    let (mut table, mut blocks, mut n) = (0u64, 0u64, 0u64);
    loop {
        let last = n;
        blocks = (clusters + table + blocks).div_ceil(per_block);
        table = blocks.div_ceil(per_table);
        n = clusters + blocks + table;
        if n == last {
            break;
        }
    }
    meta + (blocks + table) * c + data
}

/// 스냅샷 예약 셈의 입력(계획 91 §7.3)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SnapshotReserve {
    /// 지금 가상 크기의 모든 클러스터를 쓴 크기([`qcow2_fully_allocated`] — M)
    pub fully_allocated: u64,
    /// 만들고 난 뒤 이 볼륨의 내부 스냅샷 수(VM 스냅샷 + 볼륨 스냅샷 + 끝나지 않은 백업 임시 스냅샷 — n)
    pub snapshots_after: u32,
    /// 이 볼륨에 든 메모리 상태의 합(메모리 스냅샷의 `vmstate`는 VM의 첫 디스크에만 든다 — V)
    pub vmstate_bytes: u64,
}

/// 내부 스냅샷을 담는 공유 LVM qcow2 볼륨의 LV가 가져야 할 크기(계획 91 §7.3, 순수): `M × (1 + n) + V`에 여유
/// max(64 MiB, 0.5 %)를 더해 1 MiB로 올린다. 스냅샷 뒤 게스트가 모든 블록을 다시 써도(스냅샷마다 디스크 한 벌) LV가 모자라지
/// 않게 하는 최악 몫이다. 스냅샷이 없으면 만들 때의 LV 크기와 같다. 스냅샷을 찍기 전에는 이만큼 늘리기만 하고, 지운 뒤
/// VM이 꺼져 있을 때 이만큼까지 줄인다(계획 190).
pub fn snapshot_reserve(r: SnapshotReserve) -> u64 {
    let base = r
        .fully_allocated
        .saturating_mul(1 + u64::from(r.snapshots_after))
        .saturating_add(r.vmstate_bytes);
    let slack = SHARED_QCOW2_SLACK_MIN.max(base.div_ceil(200));
    base.saturating_add(slack).div_ceil(SHARED_LV_UNIT) * SHARED_LV_UNIT
}

/// 스냅샷 공간 회수(계획 190)가 줄일 만하다고 보는 가장 작은 몫. LV는 익스텐트로 올려 만들므로 예약보다 늘 조금 크다.
pub const RECLAIM_MIN_BYTES: u64 = 64 << 20;

/// 켜진 VM의 디스크 LV를 스냅샷 전에 늘리는 길(계획 91 §7.3 — 91-2 첫 일 탐침 `running_qemu_writes_past_the_old_end_after_lvextend`가
/// 정한다). 탐침 결과에 따라 [`RUNNING_SNAPSHOT_RESERVE`] 한 줄만 바꾼다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunningReserve {
    /// `lvextend`만 한다: 도는 QEMU가 처음 연 길이를 넘어 늘린 곳에 쓴다(oVirt가 기대는 동작).
    Extend,
    /// `lvextend` 뒤 그 VM의 QEMU에게 장치 크기를 다시 읽게 한다(파일 노드 다시 읽기 — 탐침이 Extend를 거절하면).
    ExtendAndRefresh,
    /// 켜진 VM은 늘리지 않는다: 예약이 이미 있어야 찍고, 없으면 "VM을 끄고 찍으라"로 실패한다(마지막 대안).
    OnlyIfReserved,
}

/// 지금 쓰는 켜진 VM 예약 길. **91-2 탐침이 아직 돌지 않았다** — 결과가 오면 여기만 고친다.
pub const RUNNING_SNAPSHOT_RESERVE: RunningReserve = RunningReserve::Extend;

/// 이 백엔드의 볼륨이 담을 수 있는 형식(계획 91 §6.2 — "이 풀은 어떤 형식을 담나"의 한 곳). 첫 값이 형식을 적지 않았을
/// 때의 기본이다([`default_pool_format`]). 파일 풀(dir, nfs, cephfs)은 qcow2·raw, LVM-thin·ZFS·RBD는 raw만, 공유 LVM은
/// `lvm_shared_qcow2`(모든 노드가 [`crate::node::LVM_SHARED_QCOW2`]를 앎)면 LV 위 qcow2·raw, 아니면 raw만이다.
pub fn pool_formats(backend: &PoolBackend, lvm_shared_qcow2: bool) -> &'static [ImageFormat] {
    const FILE: &[ImageFormat] = &[ImageFormat::Qcow2, ImageFormat::Raw];
    const RAW: &[ImageFormat] = &[ImageFormat::Raw];
    match backend {
        PoolBackend::Dir { .. } | PoolBackend::Nfs { .. } | PoolBackend::Cephfs { .. } => FILE,
        PoolBackend::LvmThin { .. } | PoolBackend::Zfs { .. } | PoolBackend::Rbd { .. } => RAW,
        PoolBackend::LvmShared { .. } if lvm_shared_qcow2 => FILE,
        PoolBackend::LvmShared { .. } => RAW,
    }
}

/// 형식을 적지 않은 새 볼륨의 형식: [`pool_formats`]의 첫 값(파일 풀·공유 LVM(기능 있음)은 qcow2, 그 밖은 raw)
pub fn default_pool_format(backend: &PoolBackend, lvm_shared_qcow2: bool) -> ImageFormat {
    pool_formats(backend, lvm_shared_qcow2)[0]
}

/// 볼륨이 파일이 아니라 저장소가 만든 블록 장치·이미지인 풀(LVM-thin, ZFS, RBD, 공유 LVM)인지. 형식과는 따로다(공유 LVM은
/// 블록 장치 위 qcow2도 담는다). QEMU가 블록 장치를 스스로 늘리지 못하므로 실행 중 크기 늘리기는 저장소로 먼저 늘린다.
pub fn pool_is_block(backend: &PoolBackend) -> bool {
    !pool_is_file(backend)
}

/// 볼륨이 노드가 마운트한 폴더의 파일인 풀(dir, nfs, cephfs)인지
pub fn pool_is_file(backend: &PoolBackend) -> bool {
    matches!(
        backend,
        PoolBackend::Dir { .. } | PoolBackend::Nfs { .. } | PoolBackend::Cephfs { .. }
    )
}

/// 노드 `node`가 이 풀의 `format` 볼륨을 열 수 있는지(빌드가 앎): 공유 LVM qcow2 볼륨은
/// [`crate::node::LVM_SHARED_QCOW2`]를 알리는 노드만 연다(옛 노드는 raw만 받아 VM을 켜지 못한다). 그 밖은 늘 참.
pub fn pool_format_known_on(backend: &PoolBackend, format: ImageFormat, node: &Node) -> bool {
    !matches!(backend, PoolBackend::LvmShared { .. })
        || format == ImageFormat::Raw
        || node
            .status
            .features
            .iter()
            .any(|f| f == crate::node::LVM_SHARED_QCOW2)
}

/// 풀의 노드 목록이 이 노드를 허용하는지(`nodes`가 비었거나 포함)
pub fn pool_listed_on(pool: &StoragePool, node: Uuid) -> bool {
    pool.spec.nodes.is_empty() || pool.spec.nodes.contains(&node)
}

/// 공유 LVM 풀 `pool`의 VG(UUID `uuid`)를 준비했다고 알린 노드들의 sanlock host_id(계획 91-4 §9.3, 작은 차례·한 번씩).
/// 그런 노드 가운데 host_id를 모르는 것이 있으면 `None`(겹침을 확인할 수 없다).
pub fn pool_lock_host_ids(pool: &StoragePool, nodes: &[Node], uuid: &str) -> Option<Vec<u16>> {
    let mut ids = std::collections::BTreeSet::new();
    for vg in nodes
        .iter()
        .filter_map(|n| pool_state_on(pool, n)?.shared_vg.as_ref())
        .filter(|vg| vg.uuid == uuid)
    {
        ids.insert(vg.host_id?);
    }
    Some(ids.into_iter().collect())
}

/// 한 클러스터 안에서 공유 LVM 풀 `pool`의 같은 sanlock VG에 같은 host_id를 알린 노드들(계획 91-4 §9.6 — 경보
/// `pool_lock_host_conflict`·`pool get` 경고): (host_id, 노드 이름들) — host_id 차례, 이름 차례. 겹침이 없으면 빔.
pub fn pool_lock_host_clashes(pool: &StoragePool, nodes: &[Node]) -> Vec<(u16, Vec<String>)> {
    if !matches!(pool.spec.backend, PoolBackend::LvmShared { .. }) {
        return Vec::new();
    }
    let mut by: std::collections::BTreeMap<(&str, u16), Vec<String>> = Default::default();
    for n in nodes {
        let Some(vg) = pool_state_on(pool, n).and_then(|s| s.shared_vg.as_ref()) else {
            continue;
        };
        if let (Some(id), "sanlock") = (vg.host_id, vg.lock_type.as_str()) {
            by.entry((vg.uuid.as_str(), id))
                .or_default()
                .push(n.name.clone());
        }
    }
    let mut out: Vec<(u16, Vec<String>)> = by
        .into_iter()
        .filter(|(_, names)| names.len() > 1)
        .map(|((_, id), mut names)| {
            names.sort();
            (id, names)
        })
        .collect();
    out.sort();
    out
}

/// 공유 LVM 풀로 가는 경로가 일부 끊긴 노드 → (이름, 붙은 경로, 적은 경로). 풀이 준비 안 된 노드(모두 끊김)는 세지 않는다.
pub fn pool_missing_paths(pool: &StoragePool, nodes: &[Node]) -> Vec<(String, usize, usize)> {
    let PoolBackend::LvmShared { iscsi, nvme, .. } = &pool.spec.backend else {
        return Vec::new();
    };
    let mut out: Vec<_> = nodes
        .iter()
        .filter(|n| n.status.online)
        .filter_map(|n| {
            let state = pool_state_on(pool, n).filter(|s| s.ready)?;
            let (up, all) = if let Some(t) = nvme {
                let paths = &state.nvme.as_ref()?.paths;
                let live = |p: &&SanPath| p.state == SanPathState::Live;
                (paths.iter().filter(live).count(), t.portals.len())
            } else if let Some(t) = iscsi {
                let sessions = state.iscsi.as_ref()?.sessions as usize;
                (sessions, 1 + t.portals.len())
            } else {
                let all = state.fc.iter().filter(|p| !p.accepted).count();
                (
                    all - state.fc.iter().filter(|p| p.is_missing()).count(),
                    all,
                )
            };
            (up < all).then(|| (n.name.clone(), up, all))
        })
        .collect();
    out.sort();
    out
}

/// 노드가 알린 이 풀의 상태. 상태의 `pool_id`가 풀 id와 다르면(같은 이름으로 다시 만든 풀, 옛 상태)
/// 알리지 않은 것으로 본다.
pub fn pool_state_on<'a>(pool: &StoragePool, node: &'a Node) -> Option<&'a PoolState> {
    node.status
        .pools
        .get(&pool.name)
        .filter(|s| s.pool_id == pool.id)
}

/// 이 노드에서 풀을 쓸 수 있는지: 노드 목록이 허용하고, 노드가 알린 그 풀의 상태가 준비됨.
/// 디렉터리 풀은 노드가 상태를 아직 알리지 않았어도(옛 노드, 첫 새로 고침 전) 쓸 수 있다고 보고
/// 준비되지 않았다고 알렸을 때만 막는다. NFS 풀은 마운트됐다고, LVM-thin 풀은 thin pool이, ZFS 풀은
/// 데이터셋이 있다고, RBD 풀은 Ceph 풀에 닿는다고, 공유 LVM 풀은 공유 VG의 잠금이 시작됐다고 알려야
/// 한다. 위트니스 노드는 풀을 쓰지 않는다.
pub fn pool_usable_on(pool: &StoragePool, node: &Node) -> bool {
    !node.spec.witness
        && pool_listed_on(pool, node.id)
        && match pool_state_on(pool, node) {
            Some(state) => state.ready,
            None => matches!(pool.spec.backend, PoolBackend::Dir { .. }),
        }
}

/// 볼륨의 실제 사용을 다시 재기의 문턱: 64 MiB와 앞 값의 1 % 가운데 큰 것보다 많이 바뀌어야 다시 쓴다.
pub const USAGE_MIN_CHANGE: u64 = 64 << 20;
/// 바뀌지 않았어도 이만큼(ms) 지나면 다시 쓴다(잰 시각을 새로 — 화면의 "측정 시각"이 낡지 않게).
pub const USAGE_REWRITE_MS: u64 = 60 * 60 * 1000;

/// 다시 잰 실제 사용(`new`)을 볼륨 상태에 쓸지: 앞 값이 없거나, 문턱([`USAGE_MIN_CHANGE`]·1 %)보다 많이 바뀌었거나, 앞서 잰
/// 시각을 모르거나 [`USAGE_REWRITE_MS`]가 지났으면. Raft 쓰기를 적게 둔다(볼륨마다 한 시간에 한 번 남짓).
pub fn usage_needs_write(status: &VolumeStatus, new: u64, now_ms: u64) -> bool {
    let Some(old) = status.allocated_bytes else {
        return true;
    };
    old.abs_diff(new) > USAGE_MIN_CHANGE.max(old / 100)
        || status
            .allocated_at
            .is_none_or(|at| now_ms.saturating_sub(at) >= USAGE_REWRITE_MS)
}

/// 볼륨의 실제 사용을 다시 잴 노드(한 노드만 잰다): 로컬 풀은 볼륨이 있는 노드(`status.node`). 공유 풀은 그 볼륨을 디스크로
/// 쓰는 VM이 떠 있는 노드(그 노드에서 풀이 준비됐으면), 아니면 볼륨을 만든 노드(온라인이고 풀이 준비됐으면), 아니면 풀이
/// 준비된 온라인 노드 가운데 id가 가장 작은 것. 준비되지 않은 볼륨·쓸 노드가 없으면 없다.
pub fn usage_owner(
    volume: &Volume,
    pool: &StoragePool,
    nodes: &[Node],
    vms: &[crate::vm::Vm],
) -> Option<Uuid> {
    if volume.status.phase != VolumePhase::Ready || volume.spec.pool != pool.name {
        return None;
    }
    if !is_shared(pool) {
        return volume.status.node;
    }
    let usable = |id: Uuid| {
        nodes
            .iter()
            .find(|n| n.id == id)
            .filter(|n| n.status.online && pool_usable_on(pool, n))
            .map(|n| n.id)
    };
    let running = vms
        .iter()
        .filter(|vm| vm.spec.disks.iter().any(|d| d.volume == volume.name))
        .find_map(crate::capacity::placed_on)
        .and_then(usable);
    running
        .or_else(|| volume.status.node.and_then(usable))
        .or_else(|| {
            nodes
                .iter()
                .filter(|n| n.status.online && pool_usable_on(pool, n))
                .map(|n| n.id)
                .min()
        })
}

/// NFS 풀을 마운트하는 중이라 아직 준비되지 않았다고 노드가 알리는 말
pub const POOL_MOUNT_IN_PROGRESS: &str = "mount in progress";

/// 노드가 풀의 첫 확인을 아직 끝내지 않았는지: 상태를 알리지 않았거나 마운트하는 중. 새 풀은 잠깐 이렇다. 오류를 알린
/// 풀은 아니다.
pub fn pool_check_pending(pool: &StoragePool, node: &Node) -> bool {
    !node.spec.witness
        && pool_listed_on(pool, node.id)
        && pool_state_on(pool, node)
            .is_none_or(|s| !s.ready && s.error.as_deref() == Some(POOL_MOUNT_IN_PROGRESS))
}

/// 노드에서 풀이 준비되지 않은 이유. 노드가 알린 오류이고, 상태를 아직 알리지 않았으면 그렇게 적는다.
pub fn pool_error_on(pool: &StoragePool, node: &Node) -> String {
    if node.spec.witness {
        return "witness nodes do not use storage pools".into();
    }
    match pool_state_on(pool, node) {
        Some(state) => state.error.clone().unwrap_or_else(|| "not ready".into()),
        None => "no status reported yet".into(),
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PoolError {
    #[error("pool path must be absolute: {0:?}")]
    RelativePath(PathBuf),
    #[error("invalid nfs server {0:?}: use a host name or IP address without spaces, ':' or ','")]
    BadServer(String),
    #[error("invalid nfs export {0:?}: use an absolute path")]
    BadExport(String),
    #[error(
        "invalid nfs options {0:?}: use a comma-separated list without spaces, \
         and without bind, rbind, remount, move, suid, dev, exec, helper, bg or x-* options"
    )]
    BadOptions(String),
    #[error(
        "invalid lvm name {0:?}: use 1-127 characters from A-Z, a-z, 0-9, '+', '_', '.' and '-', \
         not starting with '-', 'snapshot' or 'pvmove', other than '.' and '..', and without \
         names lvm reserves such as '_tdata' or '_tmeta'"
    )]
    BadLvmName(String),
    #[error(
        "invalid zfs dataset {0:?}: use at most 177 characters in '/'-separated components of \
         A-Z, a-z, 0-9, '_', '.', ':' and '-', none empty, '.', '..' or starting with '-', \
         and the first (the pool name) starting with a letter"
    )]
    BadZfsDataset(String),
    #[error(
        "invalid ceph name {0:?}: use 1-63 characters from A-Z, a-z, 0-9, '_', '.' and '-', \
         not starting with '-'"
    )]
    BadRbdName(String),
    #[error("invalid ceph user {0:?}: write the Ceph user without client.")]
    RbdUserPrefix(String),
    #[error(
        "invalid ceph conf path {0:?}: use an absolute path without control characters, ',', ':' or '='"
    )]
    BadRbdConf(String),
    #[error(
        "invalid cephfs path {0:?}: use an absolute path without '..', ',' or control characters"
    )]
    BadCephfsPath(String),
    #[error(
        "invalid iscsi portal {0:?}: use host[:port] or [ipv6][:port] with a port from 1 to 65535"
    )]
    BadIscsiPortal(String),
    #[error(
        "invalid iscsi target {0:?}: use at most 223 characters from a-z, 0-9, '.', ':' and '-', \
         starting with iqn., eui. or naa."
    )]
    BadIscsiTarget(String),
    #[error("too many extra iscsi portals ({0}): use at most {MAX_EXTRA_PORTALS}")]
    TooManyIscsiPortals(usize),
    #[error("iscsi portal {0:?} is listed twice")]
    DuplicateIscsiPortal(String),
    #[error("invalid chap user {0:?}: use 1-255 visible ASCII characters")]
    BadChapUser(String),
    #[error("invalid chap secret: use 12-255 visible ASCII characters")]
    BadChapSecret,
    #[error("the mutual chap secret must differ from the chap secret")]
    SameMutualSecret,
    #[error("a pool connects with iscsi or nvme, not both")]
    IscsiAndNvme,
    #[error("give 1-{MAX_NVME_PORTALS} nvme portals, not {0}")]
    NvmePortalCount(usize),
    #[error(
        "invalid nvme portal {0:?}: use host[:port] or [ipv6][:port] with a port from 1 to 65535"
    )]
    BadNvmePortal(String),
    #[error("nvme portal {0:?} is listed twice")]
    DuplicateNvmePortal(String),
    #[error(
        "invalid nvme subsystem name {0:?}: use at most 223 visible ASCII characters without ',', starting with nqn."
    )]
    BadNqn(String),
    #[error(
        "invalid nvme key: use a complete DHHC-1:<hash>:<base64>: key (its checksum must match)"
    )]
    BadDhchapKey,
    #[error("the mutual nvme key must differ from the nvme key")]
    SameMutualKey,
    #[error("only dir, nfs and cephfs pools can store backups")]
    BackupsNotSupported,
    #[error("backup_lock_days needs a backup pool (backups: true)")]
    BackupLockWithoutBackups,
    #[error("backup_lock_days {0} is out of range: use 1-{max}", max = crate::backup_lock::MAX_LOCK_DAYS)]
    BackupLockDays(u32),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct StoragePoolStatus {
    pub total_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct VolumeSpec {
    /// StoragePool 리소스 이름
    pub pool: String,
    pub size_bytes: u64,
    pub format: ImageFormat,
    /// 내용 종류(계획 57). 디스크(기본)면 쓰지 않아 옛 노드도 볼륨을 푼다.
    #[serde(default, skip_serializing_if = "VolumeContent::is_disk")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub content: VolumeContent,
    /// 연결 복제(계획 58)면 기반(템플릿 디스크) 볼륨의 id. 기반은 늘 같은 풀에 있다. 없으면 쓰지 않아 옛 노드도
    /// 볼륨을 푼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub base: Option<Uuid>,
    /// 암호화 볼륨(계획 103): 감싼 DEK. 없으면 평문이고 쓰지 않아 옛 노드도 볼륨을 푼다(넣기는 기능 `disk-encryption` 뒤).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub encryption: Option<crate::key_provider::VolumeEncryption>,
    /// 공유 볼륨(계획 121): 여러 VM이 함께 쓰기로 붙인다(공유 풀의 raw 디스크만, 암호화·연결 복제 아님). 거짓이면 쓰지 않아 옛
    /// 노드도 볼륨을 푼다(넣기는 기능 `shared-disks` 뒤).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub shared: bool,
    /// 다른 클러스터의 VM을 복제하는 볼륨이면 그 `VmReplica`의 id(계획 196). VM에 붙이거나 지우거나 크기를 바꿀 수 없다. 없으면 쓰지 않아
    /// 옛 노드도 볼륨을 푼다(넣기는 기능 `dr-replication` 뒤).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub replica_of: Option<Uuid>,
}

/// 공유 볼륨이 될 수 없는 까닭(계획 121): 공유 풀, raw, 디스크, 평문, 연결 복제 아님. 되면 None
pub fn shared_volume_problem(spec: &VolumeSpec, pool: &StoragePool) -> Option<String> {
    if !is_shared(pool) {
        return Some(format!(
            "storage pool {:?} is node-local; a shared volume must be in a shared pool (nfs, shared dir, rbd, lvm-shared)",
            pool.name
        ));
    }
    if spec.format != ImageFormat::Raw {
        return Some("a shared volume must be raw (qcow2 metadata cannot have two writers)".into());
    }
    if !spec.content.is_disk() {
        return Some("only disk volumes can be shared".into());
    }
    if spec.encryption.is_some() {
        return Some("encrypted volumes cannot be shared".into());
    }
    if spec.base.is_some() {
        return Some("a linked clone cannot be shared; flatten it first".into());
    }
    None
}

/// 연결 복제의 기반 스냅샷 태그(RBD `opl-{id}@opl-base`, ZFS `…/opl-{id}@opl-base`). UUID가 아니므로 남은 블록
/// 스냅샷 정리와 VM 스냅샷 목록이 건드리지 않는다.
pub const BASE_TAG: &str = "opl-base";

/// 이 백엔드의 `format` 볼륨을 기반으로 같은 풀에 연결 복제를 만들 수 있는지. 파일 풀(dir, nfs, cephfs)은 qcow2·raw
/// 기반 모두 qcow2 겹층으로, LVM-thin·ZFS·RBD 풀은 raw 볼륨의 네이티브 복제(thin 스냅샷, ZFS clone, RBD clone)로
/// 된다. 공유 LVM 풀은 두꺼운 LV라 되지 않는다.
pub fn pool_supports_linked_clones(backend: &PoolBackend, format: ImageFormat) -> bool {
    match backend {
        PoolBackend::Dir { .. } | PoolBackend::Nfs { .. } | PoolBackend::Cephfs { .. } => true,
        PoolBackend::LvmThin { .. } | PoolBackend::Zfs { .. } | PoolBackend::Rbd { .. } => {
            format == ImageFormat::Raw
        }
        PoolBackend::LvmShared { .. } => false,
    }
}

/// 연결 복제 볼륨 기록의 잘못
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum VolumeError {
    #[error("a linked clone must be in the pool of its base volume {base:?} ({pool:?})")]
    BaseInOtherPool { base: String, pool: String },
    #[error("volume {0:?} is a linked clone itself and cannot be a base; flatten it first")]
    BaseIsLinkedClone(String),
    #[error("volume {0:?} is not a disk and cannot be a base")]
    BaseNotDisk(String),
}

impl VolumeSpec {
    /// 이 볼륨이 `base`(이름 `base_name`)의 연결 복제로 맞는지: 같은 풀, 디스크, 사슬은 1단(기반이 다시 연결
    /// 복제가 아님).
    pub fn check_base(&self, base_name: &str, base: &VolumeSpec) -> Result<(), VolumeError> {
        if base.content != VolumeContent::Disk {
            return Err(VolumeError::BaseNotDisk(base_name.into()));
        }
        if base.base.is_some() {
            return Err(VolumeError::BaseIsLinkedClone(base_name.into()));
        }
        if base.pool != self.pool {
            return Err(VolumeError::BaseInOtherPool {
                base: base_name.into(),
                pool: base.pool.clone(),
            });
        }
        Ok(())
    }
}

/// 이미지 볼륨의 레이블(계획 116 — 설계 §2): 값이 [`IMAGE_ROLE`]인 디스크 볼륨은 이미지 라이브러리의 OS 이미지다(VM이 바로
/// 붙이지 않고 복사해 쓴다). 레이블이라 옛 노드도 그대로 저장·복제한다.
pub const ROLE_LABEL: &str = "orbivisor.io/role";
/// [`ROLE_LABEL`]의 이미지 값
pub const IMAGE_ROLE: &str = "image";

/// 레이블이 이미지 볼륨 표시인지
pub fn is_image(labels: &std::collections::BTreeMap<String, String>) -> bool {
    labels.get(ROLE_LABEL).is_some_and(|v| v == IMAGE_ROLE)
}

/// 레이블에 이미지 표시를 붙이거나(`image`) 뗀다
pub fn set_image(labels: &mut std::collections::BTreeMap<String, String>, image: bool) {
    if image {
        labels.insert(ROLE_LABEL.into(), IMAGE_ROLE.into());
    } else {
        labels.remove(ROLE_LABEL);
    }
}

/// 볼륨의 내용 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum VolumeContent {
    /// VM 디스크
    #[default]
    Disk,
    /// 설치 매체(ISO 9660·UDF 이미지, raw). dir·NFS 풀에만 두고 VM의 CD-ROM 드라이브에 읽기 전용으로 넣는다.
    Iso,
    /// 시스템 컨테이너의 루트(ext4, raw — 계획 175). 노드 커널이 마운트하므로 Orbivisor만 만든다: 올리거나 VM에 붙일 수 없다.
    Rootfs,
    /// 자기 커널로 도는 컨테이너의 루트(계획 176). 손님의 커널이 고쳤으므로 노드 커널은 마운트하지 않는다.
    GuestRootfs,
}

impl VolumeContent {
    pub fn is_disk(&self) -> bool {
        *self == VolumeContent::Disk
    }

    /// 컨테이너의 루트인지
    pub fn is_root(&self) -> bool {
        matches!(self, VolumeContent::Rootfs | VolumeContent::GuestRootfs)
    }
}

/// 이 백엔드의 풀이 ISO 볼륨을 둘 수 있는지. 파일 풀(dir, nfs, cephfs)만 된다.
pub fn pool_holds_isos(backend: &PoolBackend) -> bool {
    pool_is_file(backend)
}

impl ResourceSpec for VolumeSpec {
    const KIND: Kind = Kind::Volume;
    type Status = VolumeStatus;
}

/// 가져올 원본 이미지 형식
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SourceFormat {
    Vmdk,
    Qcow2,
    Raw,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct VolumeStatus {
    pub phase: VolumePhase,
    /// 실제로 디스크에 할당된 크기. 준비될 때 적고, 그 뒤 볼륨을 가진 노드가 5분마다(흔들어) 다시 재어 64 MiB·1 % 넘게
    /// 바뀌었거나 한 시간이 지났으면 다시 쓴다([`usage_owner`]).
    pub allocated_bytes: Option<u64>,
    /// `allocated_bytes`를 잰 시각(유닉스 ms). 이 칸 전에 준비된 볼륨은 첫 다시 재기 전까지 없다. 옛 노드는 이 칸을 버린다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub allocated_at: Option<u64>,
    pub attached_to: Option<Uuid>,
    /// 볼륨을 만든 Task를 실행하는 노드. 그 노드만 시작할 때 남은 고아 볼륨을 정리한다.
    pub node: Option<Uuid>,
    /// 늘리기 Task가 저장소를 늘린 뒤 읽은 실제 크기(계획 62 리뷰 1). 스펙 크기를 이 값까지 올리는 기록은 폴더
    /// 할당량에 막히지 않는다(이미 커진 디스크를 기록에서 숨기지 않게). Task가 기록한 뒤 지운다. 없으면 쓰지 않는다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub disk_bytes: Option<u64>,
    /// 다른 클러스터에서 옮겨 오는 VM의 볼륨(계획 90 설계 §8.3): 예약이 만들고 확정이 지운다. 그동안 이 볼륨은 아직 이
    /// 클러스터 것이 아니다(고아 정리·사용량 재기가 건드리지 않음). 거짓이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub incoming: bool,
}

/// 볼륨 파일이 준비됐는지. VM은 준비된 볼륨만 붙일 수 있다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum VolumePhase {
    /// 파일을 만들거나 가져오는 중
    #[default]
    Pending,
    Ready,
}

/// 볼륨 하나의 스냅샷(계획 88 §7.3, 기능 `volume-snapshots`). 디스크 태그는 [`volume_snapshot_tag`]다. 볼륨의 주인(붙은 VM
/// 또는 풀)을 따라 보이고, 쓰기는 볼륨 풀의 `storage.allocate`다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct VolumeSnapshotSpec {
    /// 찍은 볼륨의 id
    pub volume: Uuid,
}

impl ResourceSpec for VolumeSnapshotSpec {
    const KIND: Kind = Kind::VolumeSnapshot;
    type Status = VolumeSnapshotStatus;
}

pub type VolumeSnapshot = Resource<VolumeSnapshotSpec, VolumeSnapshotStatus>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct VolumeSnapshotStatus {
    pub state: VolumeSnapshotState,
    /// 찍은 때 볼륨의 크기(바이트). 이 스냅샷에서 만드는 볼륨은 이보다 작을 수 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub size_bytes: Option<u64>,
    /// 찍은 시각(유닉스 초)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub created_at: Option<u64>,
    /// 찍지 못한 까닭(`failed`)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum VolumeSnapshotState {
    /// 찍는 중
    #[default]
    Creating,
    Ready,
    /// 찍지 못했다(`error`). 지우면 이름을 다시 쓴다.
    Failed,
}

/// 볼륨 스냅샷 태그의 머리. VM 스냅샷·백업의 태그(UUID)·연결 복제 기반 태그([`BASE_TAG`])와 겹치지 않아 남은 블록 스냅샷
/// 정리·VM 스냅샷 되돌리기의 "가장 최근" 확인이 Orbivisor 스냅샷 자원으로 읽지 않는다.
pub const VOLUME_SNAPSHOT_TAG_PREFIX: &str = "vs-";

/// 볼륨 스냅샷 `id`의 디스크 태그(`vs-<id>` — LVM·ZFS·RBD·qcow2 이름에 모두 쓸 수 있는 글자)
pub fn volume_snapshot_tag(id: Uuid) -> String {
    format!("{VOLUME_SNAPSHOT_TAG_PREFIX}{id}")
}

/// 디스크 태그가 볼륨 스냅샷의 것이면 그 id
pub fn volume_snapshot_of_tag(tag: &str) -> Option<Uuid> {
    tag.strip_prefix(VOLUME_SNAPSHOT_TAG_PREFIX)?.parse().ok()
}

#[cfg(test)]
mod pool_identity_tests {
    use super::*;

    fn nfs(server: &str, export: &str) -> PoolBackend {
        PoolBackend::Nfs {
            server: server.into(),
            export: export.into(),
            options: None,
        }
    }

    fn rbd(pool: &str, namespace: Option<&str>) -> PoolBackend {
        PoolBackend::Rbd {
            pool: pool.into(),
            namespace: namespace.map(Into::into),
            user: Some("opl".into()),
            conf: None,
        }
    }

    fn cephfs(path: Option<&str>) -> PoolBackend {
        PoolBackend::Cephfs {
            fs: "files".into(),
            path: path.map(Into::into),
            user: Some("opl".into()),
            conf: None,
        }
    }

    #[test]
    fn identity_table() {
        let fsid = Some("0851EFA7-C274-4D7D-A734-B3A881914253");
        let cases: Vec<(PoolBackend, Option<&str>, Option<&str>)> = vec![
            (
                cephfs(None),
                fsid,
                Some("cephfs://0851efa7-c274-4d7d-a734-b3a881914253/files"),
            ),
            (
                cephfs(Some("//vm/./a/")),
                fsid,
                Some("cephfs://0851efa7-c274-4d7d-a734-b3a881914253/files/vm/a"),
            ),
            (cephfs(None), None, None),
            (
                nfs("NAS.example.", "/srv/vms/"),
                None,
                Some("nfs://nas.example/srv/vms"),
            ),
            (
                nfs("nas.example", "srv//vms"),
                None,
                Some("nfs://nas.example/srv/vms"),
            ),
            (
                nfs("10.0.0.5", "/export"),
                None,
                Some("nfs://10.0.0.5/export"),
            ),
            (
                nfs("[FD00::5]", "/export"),
                None,
                Some("nfs://[fd00::5]/export"),
            ),
            (
                nfs("fd00:0::5", "/export"),
                None,
                Some("nfs://[fd00::5]/export"),
            ),
            (
                nfs("::ffff:10.0.0.5", "/export"),
                None,
                Some("nfs://10.0.0.5/export"),
            ),
            (
                rbd("vms", None),
                fsid,
                Some("rbd://0851efa7-c274-4d7d-a734-b3a881914253/vms"),
            ),
            (
                rbd("vms", Some("lab")),
                fsid,
                Some("rbd://0851efa7-c274-4d7d-a734-b3a881914253/vms/lab"),
            ),
            (rbd("vms", None), None, None),
            (rbd("vms", None), Some(" "), None),
            (
                PoolBackend::Dir {
                    path: "/var/lib/orbivisor".into(),
                },
                fsid,
                None,
            ),
            (
                PoolBackend::LvmThin {
                    vg: "vg".into(),
                    thinpool: "tp".into(),
                },
                None,
                None,
            ),
            (
                PoolBackend::Zfs {
                    dataset: "tank/opl".into(),
                },
                None,
                None,
            ),
            (
                PoolBackend::LvmShared {
                    vg: "shared".into(),
                    iscsi: None,
                    nvme: None,
                },
                None,
                None,
            ),
        ];
        for (backend, fsid, want) in cases {
            let input = PoolIdentityInput {
                ceph_fsid: fsid,
                shared_vg: None,
            };
            assert_eq!(
                pool_identity(&backend, input).as_deref(),
                want,
                "{backend:?} {fsid:?}"
            );
        }
        // 같은 내보내기를 다르게 적어도 정체가 같다
        assert_eq!(
            pool_identity(&nfs("NAS.example", "/srv/vms"), Default::default()),
            pool_identity(&nfs("nas.example.", "srv/vms/"), Default::default())
        );
    }

    /// 계획 91-4: 공유 LVM은 sanlock VG만 `lvm-shared://<VG UUID>`(UUID 그대로 — 대소문자 구분), dlm·잠금 모름·VG 모름·빈
    /// UUID는 정체 없음. 다른 백엔드는 공유 VG 칸을 보지 않는다.
    #[test]
    fn lvm_shared_identity_is_the_vg_uuid_of_sanlock_vgs() {
        use crate::node::SharedVgState;
        let backend = PoolBackend::LvmShared {
            vg: "shared".into(),
            iscsi: None,
            nvme: None,
        };
        let vg = |uuid: &str, lock: &str| SharedVgState {
            uuid: uuid.into(),
            lock_type: lock.into(),
            host_id: Some(1),
        };
        let id = |state: Option<&SharedVgState>| {
            pool_identity(
                &backend,
                PoolIdentityInput {
                    ceph_fsid: None,
                    shared_vg: state,
                },
            )
        };
        let uuid = "Xk3pQ2-aB1c-dE2f-gH3i-jK4l-mN5o-pQ6r7s";
        assert_eq!(
            id(Some(&vg(uuid, "sanlock"))).as_deref(),
            Some("lvm-shared://Xk3pQ2-aB1c-dE2f-gH3i-jK4l-mN5o-pQ6r7s")
        );
        assert_ne!(
            id(Some(&vg(uuid, "sanlock"))),
            id(Some(&vg(&uuid.to_ascii_lowercase(), "sanlock")))
        );
        assert_eq!(id(Some(&vg(uuid, "dlm"))), None);
        assert_eq!(id(Some(&vg(uuid, ""))), None);
        assert_eq!(id(Some(&vg(" ", "sanlock"))), None);
        assert_eq!(id(None), None);
        // host_id를 몰라도 정체는 같다(겹침 검사는 따로).
        let mut unknown = vg(uuid, "sanlock");
        unknown.host_id = None;
        assert_eq!(id(Some(&unknown)), id(Some(&vg(uuid, "sanlock"))));
        let dir = PoolBackend::Dir {
            path: "/var/lib/orbivisor".into(),
        };
        let input = PoolIdentityInput {
            ceph_fsid: None,
            shared_vg: Some(&vg(uuid, "sanlock")),
        };
        assert_eq!(pool_identity(&dir, input), None);
    }

    /// 계획 91-4: 같은 VG를 준비한 노드들의 host_id(모르는 노드가 있으면 없음)와 클러스터 안 겹침(sanlock만, 다른 VG·옛
    /// 상태·다른 풀은 보지 않음).
    #[test]
    fn lock_host_ids_and_clashes() {
        use crate::node::{NodeSpec, SharedVgState};
        let pool: StoragePool = Resource::new(
            "san",
            StoragePoolSpec {
                backend: PoolBackend::LvmShared {
                    vg: "san".into(),
                    iscsi: None,
                    nvme: None,
                },
                nodes: vec![],
                shared: true,
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        );
        let node = |name: &str, uuid: &str, lock: &str, host: Option<u16>, pool_id: Uuid| {
            let mut n: Node = Resource::new(
                name,
                NodeSpec {
                    folder: None,
                    address: "a".into(),
                    maintenance: false,
                    witness: false,
                    roles: None,
                    sdn: None,
                    host_resources: None,
                    gpu: None,
                },
            );
            n.status.pools.insert(
                "san".into(),
                PoolState {
                    pool_id,
                    ready: true,
                    shared_vg: Some(SharedVgState {
                        uuid: uuid.into(),
                        lock_type: lock.into(),
                        host_id: host,
                    }),
                    ..Default::default()
                },
            );
            n
        };
        let id = pool.id;
        let nodes = vec![
            node("c", "U1", "sanlock", Some(2), id),
            node("a", "U1", "sanlock", Some(1), id),
            node("b", "U1", "sanlock", Some(2), id),
            node("d", "U2", "sanlock", Some(1), id),
            node("e", "U1", "sanlock", Some(1), Uuid::now_v7()),
        ];
        assert_eq!(pool_lock_host_ids(&pool, &nodes, "U1"), Some(vec![1, 2]));
        assert_eq!(pool_lock_host_ids(&pool, &nodes, "U2"), Some(vec![1]));
        assert_eq!(pool_lock_host_ids(&pool, &nodes, "U3"), Some(vec![]));
        assert_eq!(
            pool_lock_host_clashes(&pool, &nodes),
            vec![(2, vec!["b".to_string(), "c".to_string()])]
        );
        let mut unknown = nodes.clone();
        unknown.push(node("f", "U1", "sanlock", None, id));
        assert_eq!(pool_lock_host_ids(&pool, &unknown, "U1"), None);
        let dlm = vec![
            node("a", "U1", "dlm", Some(1), id),
            node("b", "U1", "dlm", Some(1), id),
        ];
        assert!(pool_lock_host_clashes(&pool, &dlm).is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 계획 88-3: 볼륨 스냅샷 태그는 UUID가 아니어서 VM 스냅샷·백업 태그 정리가 고르지 않고, 기반 태그와도 다르다.
    #[test]
    fn volume_snapshot_tags_have_their_own_namespace() {
        let id = Uuid::now_v7();
        let tag = volume_snapshot_tag(id);
        assert_eq!(tag, format!("vs-{id}"));
        assert!(tag.parse::<Uuid>().is_err());
        assert_ne!(tag, BASE_TAG);
        assert_eq!(volume_snapshot_of_tag(&tag), Some(id));
        assert_eq!(volume_snapshot_of_tag(&id.to_string()), None);
        assert_eq!(volume_snapshot_of_tag(BASE_TAG), None);
        assert_eq!(volume_snapshot_of_tag("vs-x"), None);

        let snapshot = VolumeSnapshotStatus::default();
        assert_eq!(
            serde_json::to_value(&snapshot).unwrap(),
            serde_json::json!({ "state": "creating" })
        );
        let spec: VolumeSnapshotSpec =
            serde_json::from_value(serde_json::json!({ "volume": id })).unwrap();
        assert_eq!(spec.volume, id);
        assert!(
            serde_json::from_value::<VolumeSnapshotSpec>(
                serde_json::json!({ "volume": id, "x": 1 })
            )
            .is_err()
        );
    }

    fn usage_status(old: Option<u64>, at: Option<u64>) -> VolumeStatus {
        VolumeStatus {
            phase: VolumePhase::Ready,
            allocated_bytes: old,
            allocated_at: at,
            ..Default::default()
        }
    }

    /// 다시 잰 실제 사용은 64 MiB·1 % 가운데 큰 것보다 많이 바뀌었거나 한 시간이 지났을 때만 쓴다.
    #[test]
    fn usage_is_written_only_on_a_real_change_or_hourly() {
        const MIB: u64 = 1 << 20;
        const GIB: u64 = 1 << 30;
        let now = 10 * USAGE_REWRITE_MS;
        let fresh = Some(now - 60_000);
        // 처음 재면 쓴다
        assert!(usage_needs_write(&usage_status(None, None), 0, now));
        // 작은 볼륨: 64 MiB가 문턱
        assert!(!usage_needs_write(
            &usage_status(Some(100 * MIB), fresh),
            160 * MIB,
            now
        ));
        assert!(usage_needs_write(
            &usage_status(Some(100 * MIB), fresh),
            165 * MIB,
            now
        ));
        assert!(usage_needs_write(
            &usage_status(Some(100 * MIB), fresh),
            35 * MIB,
            now
        ));
        // 큰 볼륨: 1 %가 문턱(100 GiB → 1 GiB)
        assert!(!usage_needs_write(
            &usage_status(Some(100 * GIB), fresh),
            100 * GIB + 900 * MIB,
            now
        ));
        assert!(usage_needs_write(
            &usage_status(Some(100 * GIB), fresh),
            102 * GIB,
            now
        ));
        // 같아도 한 시간이 지났거나 잰 시각을 모르면(이 칸 전의 볼륨) 쓴다
        assert!(!usage_needs_write(
            &usage_status(Some(GIB), Some(now - USAGE_REWRITE_MS + 1)),
            GIB,
            now
        ));
        assert!(usage_needs_write(
            &usage_status(Some(GIB), Some(now - USAGE_REWRITE_MS)),
            GIB,
            now
        ));
        assert!(usage_needs_write(&usage_status(Some(GIB), None), GIB, now));
        // 잰 시각은 앞 칸이 없으면 쓰지 않는다(옛 JSON 그대로)
        let json = serde_json::to_value(usage_status(Some(1), None)).unwrap();
        assert!(json.get("allocated_at").is_none(), "{json}");
    }

    /// 다시 잴 노드: 로컬 풀은 볼륨이 있는 노드, 공유 풀은 한 노드 — 쓰는 VM이 떠 있는 노드, 아니면 만든 노드(온라인이고 풀이
    /// 준비됐으면), 아니면 풀이 준비된 온라인 노드 가운데 id가 가장 작은 것. 준비되지 않은 볼륨은 아무도 재지 않는다.
    #[test]
    fn usage_owner_is_one_node() {
        use crate::node::NodeSpec;
        use crate::vm::{Vm, VmPhase, VmSpec};
        let node = |n: u128, online: bool| {
            let mut node: Node = Resource::new(
                format!("n{n}"),
                NodeSpec {
                    folder: None,
                    address: "a".into(),
                    maintenance: false,
                    witness: false,
                    roles: None,
                    host_resources: None,
                    sdn: None,
                    gpu: None,
                },
            );
            node.id = Uuid::from_u128(n);
            node.status.online = online;
            node
        };
        let pool = |name: &str, backend: serde_json::Value| -> StoragePool {
            Resource::new(
                name,
                serde_json::from_value(serde_json::json!({ "backend": backend })).unwrap(),
            )
        };
        let local = pool(
            "local",
            serde_json::json!({ "kind": "dir", "path": "/srv" }),
        );
        let nas = pool(
            "nas",
            serde_json::json!({ "kind": "nfs", "server": "s", "export": "/x" }),
        );
        let mut nodes = vec![node(1, true), node(2, true), node(3, true)];
        for n in &mut nodes {
            n.status.pools.insert(
                "nas".into(),
                PoolState {
                    pool_id: nas.id,
                    ready: true,
                    ..Default::default()
                },
            );
        }
        let volume = |pool: &str, on: u128| {
            let spec: VolumeSpec = serde_json::from_value(
                serde_json::json!({ "pool": pool, "size_bytes": 1, "format": "qcow2" }),
            )
            .unwrap();
            let mut v: Volume = Resource::new("disk", spec);
            v.status.phase = VolumePhase::Ready;
            v.status.node = Some(Uuid::from_u128(on));
            v
        };
        let vm_on = |on: u128, phase: VmPhase| {
            let spec: VmSpec = serde_json::from_value(serde_json::json!({
                "cpu": { "cores": 1 }, "memory_mib": 64, "machine": "q35",
                "disks": [{ "volume": "disk", "bus": "virtio-blk" }]
            }))
            .unwrap();
            let mut vm: Vm = Resource::new("vm", spec);
            vm.status.node = Some(Uuid::from_u128(on));
            vm.status.phase = phase;
            vm
        };
        let id = Uuid::from_u128;
        // 로컬 풀: 볼륨이 있는 노드(오프라인이어도 — 다른 노드는 그 파일을 보지 못한다)
        assert_eq!(
            usage_owner(&volume("local", 2), &local, &nodes, &[]),
            Some(id(2))
        );
        // 공유 풀: 도는 VM의 노드가 먼저
        let running = [vm_on(3, VmPhase::Running)];
        assert_eq!(
            usage_owner(&volume("nas", 2), &nas, &nodes, &running),
            Some(id(3))
        );
        // 꺼진 VM은 자리가 아니다 → 만든 노드
        let stopped = [vm_on(3, VmPhase::Stopped)];
        assert_eq!(
            usage_owner(&volume("nas", 2), &nas, &nodes, &stopped),
            Some(id(2))
        );
        // 만든 노드가 오프라인이면 준비된 온라인 노드 가운데 가장 작은 id
        nodes[1].status.online = false;
        assert_eq!(
            usage_owner(&volume("nas", 2), &nas, &nodes, &stopped),
            Some(id(1))
        );
        nodes[0].status.pools.get_mut("nas").unwrap().ready = false;
        assert_eq!(
            usage_owner(&volume("nas", 2), &nas, &nodes, &[]),
            Some(id(3))
        );
        // 준비되지 않은 볼륨·다른 풀의 볼륨은 재지 않는다
        let mut pending = volume("local", 2);
        pending.status.phase = VolumePhase::Pending;
        assert_eq!(usage_owner(&pending, &local, &nodes, &[]), None);
        assert_eq!(usage_owner(&volume("nas", 2), &local, &nodes, &[]), None);
    }

    /// 계획 62: 폴더가 없으면 옛 풀 JSON 그대로, 있으면 왕복한다.
    #[test]
    fn pool_folder_is_written_only_when_set() {
        let old = r#"{"backend":{"kind":"dir","path":"/srv/a"},"nodes":[],"shared":false}"#;
        let pool: StoragePoolSpec = serde_json::from_str(old).unwrap();
        assert_eq!(pool.folder, None);
        assert_eq!(serde_json::to_string(&pool).unwrap(), old);
        let folder = Uuid::from_u128(5);
        let pool = StoragePoolSpec {
            folder: Some(folder),
            ..pool
        };
        let json = serde_json::to_value(&pool).unwrap();
        assert_eq!(json["folder"], folder.to_string());
        assert_eq!(
            serde_json::from_value::<StoragePoolSpec>(json).unwrap(),
            pool
        );
    }

    #[test]
    fn dir_pool_deserializes_with_defaults() {
        let spec: StoragePoolSpec = serde_json::from_value(serde_json::json!({
            "backend": { "kind": "dir", "path": "/var/lib/orbivisor/pools/local" }
        }))
        .unwrap();
        assert_eq!(
            spec.backend,
            PoolBackend::Dir {
                path: "/var/lib/orbivisor/pools/local".into()
            }
        );
        assert!(spec.nodes.is_empty());
        assert!(!spec.shared);
    }

    fn nfs(server: &str, export: &str, options: Option<&str>) -> StoragePoolSpec {
        StoragePoolSpec {
            backend: PoolBackend::Nfs {
                server: server.into(),
                export: export.into(),
                options: options.map(Into::into),
            },
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        }
    }

    fn cephfs(fs: &str, path: Option<&str>, user: Option<&str>) -> StoragePoolSpec {
        StoragePoolSpec {
            backend: PoolBackend::Cephfs {
                fs: fs.into(),
                path: path.map(Into::into),
                user: user.map(Into::into),
                conf: None,
            },
            ..nfs("nas", "/x", None)
        }
    }

    /// 계획 194: CephFS 풀은 NFS와 같은 공유 파일 풀이다(백업·ISO·연결 복제를 둔다).
    #[test]
    fn cephfs_is_a_shared_file_pool() {
        let spec: StoragePoolSpec = serde_json::from_value(serde_json::json!({
            "backend": { "kind": "cephfs", "fs": "files" }
        }))
        .unwrap();
        assert_eq!(spec, cephfs("files", None, None));
        assert!(is_shared(&StoragePool::new("files", spec.clone())));
        let backend = &spec.backend;
        assert!(pool_is_file(backend) && !pool_is_block(backend) && pool_holds_isos(backend));
        assert!(pool_supports_linked_clones(backend, ImageFormat::Raw));
        assert!(pool_kind_supports_snapshots(backend, ImageFormat::Qcow2));
        assert_eq!(default_pool_format(backend, false), ImageFormat::Qcow2);
        let backups = StoragePoolSpec {
            backups: true,
            ..spec
        };
        assert_eq!(backups.validate(), Ok(()));

        for path in ["/", "/iso", "/a/b c", "/a/..b"] {
            assert_eq!(
                cephfs("files", Some(path), None).validate(),
                Ok(()),
                "{path}"
            );
        }
        for bad in ["", "iso", "/a/../b", "/..", "/a,b", "/a\nb"] {
            assert_eq!(
                cephfs("files", Some(bad), None).validate(),
                Err(PoolError::BadCephfsPath(bad.into())),
                "{bad}"
            );
        }
        for bad in ["", "a=b", "a/b", "-x", "a,b", "a@b"] {
            let err = Err(PoolError::BadRbdName(bad.into()));
            assert_eq!(cephfs(bad, None, None).validate(), err, "{bad}");
            assert_eq!(cephfs("files", None, Some(bad)).validate(), err, "{bad}");
        }
        assert_eq!(
            cephfs("files", None, Some("client.x")).validate(),
            Err(PoolError::RbdUserPrefix("client.x".into()))
        );
    }

    #[test]
    fn nfs_pool_round_trips_and_options_are_optional() {
        let spec: StoragePoolSpec = serde_json::from_value(serde_json::json!({
            "backend": { "kind": "nfs", "server": "nas.lan", "export": "/srv/vm" }
        }))
        .unwrap();
        assert_eq!(spec, nfs("nas.lan", "/srv/vm", None));
        let with = nfs("10.0.0.5", "/srv/vm", Some("vers=4.2,hard"));
        let json = serde_json::to_value(&with).unwrap();
        assert_eq!(json["backend"]["kind"], "nfs");
        assert_eq!(json["backend"]["options"], "vers=4.2,hard");
        assert_eq!(
            serde_json::from_value::<StoragePoolSpec>(json).unwrap(),
            with
        );
        let typo = serde_json::from_value::<StoragePoolSpec>(serde_json::json!({
            "backend": { "kind": "nfs", "server": "nas", "export": "/x", "opts": "hard" }
        }));
        assert!(typo.is_err());
    }

    #[test]
    fn validates_backend_values() {
        let dir = |path: &str| StoragePoolSpec {
            backend: PoolBackend::Dir { path: path.into() },
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        };
        assert_eq!(dir("/srv/pool").validate(), Ok(()));
        assert_eq!(
            dir("pool").validate(),
            Err(PoolError::RelativePath("pool".into()))
        );
        for server in ["nas.lan", "10.0.0.5", "fd00::5", "::1", "NAS-01"] {
            assert_eq!(nfs(server, "/srv/vm", None).validate(), Ok(()), "{server}");
        }
        for bad in [
            "",
            "nas lan",
            "nas:2049",
            "a,b",
            "[fd00::5]",
            "-oremount",
            "a/b",
        ] {
            assert_eq!(
                nfs(bad, "/srv/vm", None).validate(),
                Err(PoolError::BadServer(bad.into())),
                "{bad}"
            );
        }
        for bad in ["", "srv/vm", "/srv/\nvm"] {
            assert_eq!(
                nfs("nas", bad, None).validate(),
                Err(PoolError::BadExport(bad.into()))
            );
        }
        assert_eq!(
            nfs("nas", "/srv/vm", Some("vers=4.2,hard")).validate(),
            Ok(())
        );
        for bad in ["", "vers=4.2, hard", "hard\t"] {
            assert_eq!(
                nfs("nas", "/srv/vm", Some(bad)).validate(),
                Err(PoolError::BadOptions(bad.into()))
            );
        }
        // 마운트의 성격을 바꾸는 옵션(다른 경로 연결, 기존 마운트 변경, 실행 허용 등)은 받지 않는다.
        for bad in [
            "bind",
            "hard,rbind",
            "remount,rw",
            "move",
            "suid",
            "DEV",
            "exec",
            "helper=foo",
            "x-systemd.automount",
            "X-mount.mkdir",
            "vers=4.2,Exec",
            "bg",
            "hard,BG",
        ] {
            assert_eq!(
                nfs("nas", "/srv/vm", Some(bad)).validate(),
                Err(PoolError::BadOptions(bad.into())),
                "{bad}"
            );
        }
        for ok in [
            "nosuid,nodev,noexec",
            "soft,timeo=600",
            "nconnect=4",
            "sec=krb5",
        ] {
            assert_eq!(nfs("nas", "/srv/vm", Some(ok)).validate(), Ok(()), "{ok}");
        }
    }

    #[test]
    fn nfs_pools_are_always_shared() {
        let mut pool = StoragePool::new(
            "p",
            StoragePoolSpec {
                backend: PoolBackend::Dir {
                    path: "/srv/p".into(),
                },
                nodes: vec![],
                shared: false,
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        );
        assert!(!is_shared(&pool));
        pool.spec.shared = true;
        assert!(is_shared(&pool));
        pool.spec = nfs("nas", "/srv/vm", None);
        assert!(is_shared(&pool));
    }

    #[test]
    fn usable_on_needs_the_node_list_and_a_ready_state() {
        use crate::node::NodeSpec;

        let mut node: Node = Resource::new(
            "n1",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "a".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        let mut pool = StoragePool::new("p", nfs("nas", "/srv/vm", None));
        // 상태를 알리지 않은 노드에서는 NFS 풀을 쓸 수 없다. 디렉터리 풀은 쓸 수 있다.
        assert!(pool_listed_on(&pool, node.id));
        assert!(!pool_usable_on(&pool, &node));
        assert_eq!(pool_error_on(&pool, &node), "no status reported yet");
        let mut dir = StoragePool::new(
            "d",
            StoragePoolSpec {
                backend: PoolBackend::Dir {
                    path: "/srv/d".into(),
                },
                nodes: vec![],
                shared: false,
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        );
        assert!(pool_usable_on(&dir, &node));
        // 디렉터리 풀도 준비되지 않았다고 알렸거나 노드 목록에 없으면 쓸 수 없다.
        let down = PoolState {
            pool_id: dir.id,
            ready: false,
            error: Some("no such directory".into()),
            ..Default::default()
        };
        node.status.pools.insert("d".into(), down);
        assert!(!pool_usable_on(&dir, &node));
        node.status.pools.get_mut("d").unwrap().pool_id = Uuid::now_v7();
        assert!(pool_usable_on(&dir, &node));
        dir.spec.nodes = vec![Uuid::now_v7()];
        assert!(!pool_usable_on(&dir, &node));
        let failed = PoolState {
            pool_id: pool.id,
            ready: false,
            error: Some("mount.nfs: access denied".into()),
            ..Default::default()
        };
        node.status.pools.insert("p".into(), failed);
        assert!(!pool_usable_on(&pool, &node));
        assert_eq!(pool_error_on(&pool, &node), "mount.nfs: access denied");
        node.status.pools.get_mut("p").unwrap().ready = true;
        assert!(pool_usable_on(&pool, &node));
        // 같은 이름의 다른 풀(지우고 다시 만든 풀)이나 pool_id 전의 상태는 알리지 않은 것으로 본다.
        for other in [Uuid::now_v7(), Uuid::nil()] {
            node.status.pools.get_mut("p").unwrap().pool_id = other;
            assert_eq!(pool_state_on(&pool, &node), None);
            assert!(!pool_usable_on(&pool, &node));
            assert_eq!(pool_error_on(&pool, &node), "no status reported yet");
        }
        node.status.pools.get_mut("p").unwrap().pool_id = pool.id;
        assert!(pool_state_on(&pool, &node).is_some_and(|s| s.ready));
        // 노드 목록에 없으면 준비됐다고 알려도 쓸 수 없다.
        pool.spec.nodes = vec![Uuid::now_v7()];
        assert!(!pool_listed_on(&pool, node.id));
        assert!(!pool_usable_on(&pool, &node));
        pool.spec.nodes.push(node.id);
        assert!(pool_usable_on(&pool, &node));
        // 위트니스에서는 준비됐다고 알렸거나 상태가 없어도 되는 디렉터리 풀이라도 쓸 수 없다.
        node.spec.witness = true;
        assert!(!pool_usable_on(&pool, &node));
        assert_eq!(
            pool_error_on(&pool, &node),
            "witness nodes do not use storage pools"
        );
        dir.spec.nodes.clear();
        node.status.pools.remove("d");
        assert!(!pool_usable_on(&dir, &node));
    }

    fn lvm(vg: &str, thinpool: &str) -> StoragePoolSpec {
        StoragePoolSpec {
            backend: PoolBackend::LvmThin {
                vg: vg.into(),
                thinpool: thinpool.into(),
            },
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        }
    }

    #[test]
    fn lvm_thin_pool_round_trips() {
        let spec: StoragePoolSpec = serde_json::from_value(serde_json::json!({
            "backend": { "kind": "lvm-thin", "vg": "vg0", "thinpool": "tp" }
        }))
        .unwrap();
        assert_eq!(spec, lvm("vg0", "tp"));
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(json["backend"]["kind"], "lvm-thin");
        assert_eq!(json["backend"]["thinpool"], "tp");
        let typo = serde_json::from_value::<StoragePoolSpec>(serde_json::json!({
            "backend": { "kind": "lvm-thin", "vg": "vg0", "pool": "tp" }
        }));
        assert!(typo.is_err());
    }

    #[test]
    fn validates_lvm_names() {
        let long = "a".repeat(127);
        for ok in [
            "vg0",
            "opl_vg",
            "a+b.c-d",
            "VG",
            long.as_str(),
            "...",
            "my_snapshot",
            "tdata",
        ] {
            assert_eq!(lvm(ok, "tp").validate(), Ok(()), "{ok}");
            assert_eq!(lvm("vg", ok).validate(), Ok(()), "{ok}");
        }
        let too_long = "a".repeat(128);
        for bad in [
            "",
            "-vg",
            "vg 0",
            "vg/tp",
            "vg:0",
            "그룹",
            too_long.as_str(),
            // LVM이 받지 않는 이름: `.`·`..`, `snapshot`·`pvmove`로 시작, 내부 LV의 접미어 포함
            ".",
            "..",
            "snapshot1",
            "pvmove0",
            "data_tdata",
            "x_tmeta",
            "a_cdata",
            "a_cmeta",
            "a_corig",
            "a_mimage_0",
            "a_mlog",
            "a_pmspare",
            "a_rimage",
            "a_rmeta",
            "a_vorigin",
            "a_vdata",
        ] {
            assert_eq!(
                lvm(bad, "tp").validate(),
                Err(PoolError::BadLvmName(bad.into())),
                "{bad}"
            );
            assert_eq!(
                lvm("vg", bad).validate(),
                Err(PoolError::BadLvmName(bad.into())),
                "{bad}"
            );
        }
    }

    #[test]
    fn lvm_thin_pools_are_node_local_and_need_a_ready_state() {
        use crate::node::NodeSpec;

        let mut pool = StoragePool::new("vg", lvm("vg0", "tp"));
        assert!(!is_shared(&pool));
        pool.spec.shared = true;
        assert!(!is_shared(&pool));
        let mut node: Node = Resource::new(
            "n1",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "a".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        // 디렉터리 풀과 달리 상태를 알리기 전에는 쓸 수 없다.
        assert!(!pool_usable_on(&pool, &node));
        let state = PoolState {
            pool_id: pool.id,
            ready: true,
            ..Default::default()
        };
        node.status.pools.insert("vg".into(), state);
        assert!(pool_usable_on(&pool, &node));
    }

    #[test]
    fn snapshot_support_depends_on_backend_and_format() {
        let dir = PoolBackend::Dir {
            path: "/srv/p".into(),
        };
        let nfs = nfs("nas", "/srv/vm", None).backend;
        let lvm = lvm("vg0", "tp").backend;
        let zfs = zfs("tank/opl").backend;
        for (backend, qcow2, raw) in [
            (&dir, true, false),
            (&nfs, true, false),
            (&lvm, false, true),
            (&zfs, false, true),
            (&rbd("rbd").backend, false, true),
            (&lvm_shared("vg0", None).backend, true, false),
        ] {
            assert_eq!(
                pool_kind_supports_snapshots(backend, ImageFormat::Qcow2),
                qcow2,
                "{backend:?}"
            );
            assert_eq!(
                pool_kind_supports_snapshots(backend, ImageFormat::Raw),
                raw,
                "{backend:?}"
            );
        }
    }

    /// 계획 91-3: qemu-img 없이 셈한 fully-allocated가 `qemu-img measure -O qcow2 -o cluster_size=128k,extended_l2=on`
    /// (QEMU 10)과 같다.
    #[test]
    fn qcow2_fully_allocated_matches_qemu_img_measure() {
        for (size, fully) in [
            (1u64 << 20, 1_703_936u64),
            (1 << 30, 1_074_397_184),
            (10 << 30, 10_739_384_320),
            (100 << 30, 107_389_386_752),
            (1 << 40, 1_099_663_147_008),
            (3_000_000_000, 3_001_024_512),
        ] {
            assert_eq!(qcow2_fully_allocated(size), fully, "{size}");
        }
    }

    /// 계획 91-3 §7.3: LV = M × (1 + n) + V + 여유 max(64 MiB, 0.5 %), 1 MiB로 올림. 메모리는 첫 디스크에만 오므로
    /// 부르는 쪽이 그 디스크에만 V를 준다.
    #[test]
    fn snapshot_reserve_table() {
        const MIB: u64 = 1 << 20;
        let m = qcow2_fully_allocated(10 << 30);
        let r = |n, v| {
            snapshot_reserve(SnapshotReserve {
                fully_allocated: m,
                snapshots_after: n,
                vmstate_bytes: v,
            })
        };
        let up = |b: u64| b.div_ceil(MIB) * MIB;
        // 스냅샷 없음 = 만들 때의 LV(여유 64 MiB — 0.5 %인 약 51 MiB보다 큼)
        assert_eq!(r(0, 0), up(m + 64 * MIB));
        // 스냅샷 0→3: 디스크 한 벌씩, 여유는 0.5 %
        for n in 1..=3u32 {
            let base = m * (1 + u64::from(n));
            assert_eq!(
                r(n, 0),
                up(base + (64 * MIB).max(base.div_ceil(200))),
                "{n}"
            );
        }
        assert!(r(1, 0) < r(2, 0) && r(2, 0) < r(3, 0));
        // 메모리 4 GiB(첫 디스크) — 다른 디스크는 V 없이 셈한다.
        assert_eq!(
            r(1, 4 << 30),
            up(2 * m + (4 << 30) + (2 * m + (4 << 30)).div_ceil(200))
        );
        assert!(r(1, 4 << 30) > r(1, 0));
        // 1 MiB 배수, 작은 디스크도 여유 64 MiB
        let tiny = snapshot_reserve(SnapshotReserve {
            fully_allocated: qcow2_fully_allocated(1 << 20),
            snapshots_after: 1,
            vmstate_bytes: 0,
        });
        assert_eq!(tiny % MIB, 0);
        assert!(tiny >= 2 * qcow2_fully_allocated(1 << 20) + 64 * MIB);
    }

    /// 계획 91-2: 풀이 담는 형식과 기본 형식은 한 표다. 공유 LVM만 기능(모든 노드가 앎)에 따라 qcow2를 더한다.
    #[test]
    fn pool_formats_and_default_format() {
        use ImageFormat::{Qcow2, Raw};
        let dir = PoolBackend::Dir {
            path: "/srv/p".into(),
        };
        let shared = lvm_shared("vg0", None).backend;
        for (backend, with, without, block) in [
            (&dir, &[Qcow2, Raw][..], &[Qcow2, Raw][..], false),
            (
                &nfs("nas", "/srv/vm", None).backend,
                &[Qcow2, Raw],
                &[Qcow2, Raw],
                false,
            ),
            (&lvm("vg0", "tp").backend, &[Raw], &[Raw], true),
            (&zfs("tank/opl").backend, &[Raw], &[Raw], true),
            (&rbd("rbd").backend, &[Raw], &[Raw], true),
            (&shared, &[Qcow2, Raw], &[Raw], true),
        ] {
            assert_eq!(pool_formats(backend, true), with, "{backend:?}");
            assert_eq!(pool_formats(backend, false), without, "{backend:?}");
            assert_eq!(default_pool_format(backend, true), with[0], "{backend:?}");
            assert_eq!(
                default_pool_format(backend, false),
                without[0],
                "{backend:?}"
            );
            assert_eq!(pool_is_block(backend), block, "{backend:?}");
        }
        // 공유 LVM qcow2 볼륨은 기능을 알리는 노드만 연다. raw와 다른 풀은 늘 연다.
        let mut node: Node = Resource::new(
            "n1",
            crate::node::NodeSpec {
                folder: None,
                address: "10.0.0.1:8007".into(),
                maintenance: false,
                witness: false,
                roles: None,
                sdn: None,
                host_resources: None,
                gpu: None,
            },
        );
        assert!(!pool_format_known_on(&shared, Qcow2, &node));
        assert!(pool_format_known_on(&shared, Raw, &node));
        assert!(pool_format_known_on(&dir, Qcow2, &node));
        node.status.features = vec![crate::node::LVM_SHARED_QCOW2.into()];
        assert!(pool_format_known_on(&shared, Qcow2, &node));
    }

    fn zfs(dataset: &str) -> StoragePoolSpec {
        StoragePoolSpec {
            backend: PoolBackend::Zfs {
                dataset: dataset.into(),
            },
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        }
    }

    #[test]
    fn zfs_pool_round_trips() {
        let spec: StoragePoolSpec = serde_json::from_value(serde_json::json!({
            "backend": { "kind": "zfs", "dataset": "tank/opl" }
        }))
        .unwrap();
        assert_eq!(spec, zfs("tank/opl"));
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(json["backend"]["kind"], "zfs");
        assert_eq!(json["backend"]["dataset"], "tank/opl");
        let typo = serde_json::from_value::<StoragePoolSpec>(serde_json::json!({
            "backend": { "kind": "zfs", "pool": "tank/opl" }
        }));
        assert!(typo.is_err());
    }

    #[test]
    fn validates_zfs_dataset_names() {
        // zvol 스냅샷 `{dataset}/opl-{uuid}@{uuid}`가 ZFS 이름 상한 255자를 넘지 않게 177자까지다.
        let long = format!("t/{}", "a".repeat(175));
        for ok in [
            "tank",
            "tank/opl",
            "Tank0/a_b.c:d-e/f",
            "t/x-",
            "t/.x",
            "t/9",
            long.as_str(),
        ] {
            assert_eq!(zfs(ok).validate(), Ok(()), "{ok}");
        }
        let too_long = format!("t/{}", "a".repeat(176));
        for bad in [
            "",
            "/tank",
            "tank/",
            "tank//opl",
            // 풀 이름은 문자로 시작한다.
            "0tank",
            "_tank",
            "-tank",
            ".tank",
            // `-`로 시작하는 구성 요소는 명령 옵션으로 읽힐 수 있다.
            "tank/-opl",
            "tank/opl@snap",
            "tank/opl#bm",
            "tank/my opl",
            "tank/opl+",
            "tank/데이터",
            "tank/.",
            "tank/..",
            too_long.as_str(),
        ] {
            assert_eq!(
                zfs(bad).validate(),
                Err(PoolError::BadZfsDataset(bad.into())),
                "{bad}"
            );
        }
    }

    #[test]
    fn zfs_pools_are_node_local_and_need_a_ready_state() {
        use crate::node::NodeSpec;

        let mut pool = StoragePool::new("z", zfs("tank/opl"));
        assert!(!is_shared(&pool));
        pool.spec.shared = true;
        assert!(!is_shared(&pool));
        let mut node: Node = Resource::new(
            "n1",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "a".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        assert!(!pool_usable_on(&pool, &node));
        let state = PoolState {
            pool_id: pool.id,
            ready: true,
            ..Default::default()
        };
        node.status.pools.insert("z".into(), state);
        assert!(pool_usable_on(&pool, &node));
    }

    fn rbd(pool: &str) -> StoragePoolSpec {
        StoragePoolSpec {
            backend: PoolBackend::Rbd {
                pool: pool.into(),
                namespace: None,
                user: None,
                conf: None,
            },
            nodes: vec![],
            shared: true,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        }
    }

    /// `rbd` 풀의 `namespace`·`user`·`conf`의 값을 바꾼 spec
    fn rbd_with(
        namespace: Option<&str>,
        user: Option<&str>,
        conf: Option<&str>,
    ) -> StoragePoolSpec {
        StoragePoolSpec {
            backend: PoolBackend::Rbd {
                pool: "rbd".into(),
                namespace: namespace.map(Into::into),
                user: user.map(Into::into),
                conf: conf.map(Into::into),
            },
            ..rbd("rbd")
        }
    }

    #[test]
    fn rbd_pool_round_trips_with_optional_fields() {
        let spec: StoragePoolSpec = serde_json::from_value(serde_json::json!({
            "backend": { "kind": "rbd", "pool": "rbd" }, "shared": true
        }))
        .unwrap();
        assert_eq!(spec, rbd("rbd"));
        let full = rbd_with(Some("opl"), Some("opl"), Some("/etc/ceph/opl.conf"));
        let json = serde_json::to_value(&full).unwrap();
        assert_eq!(
            json["backend"],
            serde_json::json!({
                "kind": "rbd", "pool": "rbd", "namespace": "opl", "user": "opl",
                "conf": "/etc/ceph/opl.conf"
            })
        );
        assert_eq!(
            serde_json::from_value::<StoragePoolSpec>(json).unwrap(),
            full
        );
        let typo = serde_json::from_value::<StoragePoolSpec>(serde_json::json!({
            "backend": { "kind": "rbd", "pool": "rbd", "id": "admin" }
        }));
        assert!(typo.is_err());
    }

    #[test]
    fn validates_rbd_names_and_conf() {
        let long = "a".repeat(63);
        for ok in ["rbd", "Opl_vm.1-a", "9", long.as_str()] {
            assert_eq!(rbd(ok).validate(), Ok(()), "{ok}");
            assert_eq!(
                rbd_with(Some(ok), Some(ok), None).validate(),
                Ok(()),
                "{ok}"
            );
        }
        let too_long = "a".repeat(64);
        for bad in [
            "",
            // `-`로 시작하면 명령 옵션으로 읽힐 수 있다.
            "-rbd",
            "rbd/opl",
            "rbd@s",
            "a,b",
            "a:b",
            "a=b",
            "my rbd",
            "데이터",
            too_long.as_str(),
        ] {
            let err = Err(PoolError::BadRbdName(bad.into()));
            assert_eq!(rbd(bad).validate(), err, "pool {bad}");
            assert_eq!(rbd_with(Some(bad), None, None).validate(), err, "ns {bad}");
            assert_eq!(
                rbd_with(None, Some(bad), None).validate(),
                err,
                "user {bad}"
            );
        }
        // `rbd --id`와 QEMU `user`는 `client.` 없는 id를 받는다.
        for user in ["client.admin", "client.opl"] {
            let err = rbd_with(None, Some(user), None).validate().unwrap_err();
            assert_eq!(err, PoolError::RbdUserPrefix(user.into()));
            assert!(
                err.to_string()
                    .contains("write the Ceph user without client."),
                "{err}"
            );
        }
        assert_eq!(
            rbd_with(Some("client.a"), Some("clients"), None).validate(),
            Ok(())
        );
        assert_eq!(
            rbd_with(None, None, Some("/etc/ceph/my ceph.conf")).validate(),
            Ok(())
        );
        // conf는 QEMU 옵션 문자열(`conf=...`)과 `rbd:` 이미지 이름에 들어간다.
        for bad in [
            "",
            "ceph.conf",
            "/etc/ceph/a,b.conf",
            "/etc/ceph/a:b.conf",
            "/etc/ceph/a=b.conf",
            "/etc/ceph/\nceph.conf",
        ] {
            assert_eq!(
                rbd_with(None, None, Some(bad)).validate(),
                Err(PoolError::BadRbdConf(bad.into())),
                "{bad}"
            );
        }
    }

    #[test]
    fn rbd_pools_are_always_shared() {
        let mut pool = StoragePool::new("r", rbd("rbd"));
        assert!(is_shared(&pool));
        pool.spec.shared = false;
        assert!(is_shared(&pool));
        let mut node: Node = Resource::new(
            "n1",
            crate::node::NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "a".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        // 디렉터리 풀과 달리 준비됐다는 상태가 있어야 쓸 수 있다.
        assert!(!pool_usable_on(&pool, &node));
        let state = PoolState {
            pool_id: pool.id,
            ready: true,
            ..Default::default()
        };
        node.status.pools.insert("r".into(), state);
        assert!(pool_usable_on(&pool, &node));
    }

    fn lvm_shared(vg: &str, iscsi: Option<(&str, &str)>) -> StoragePoolSpec {
        StoragePoolSpec {
            backend: PoolBackend::LvmShared {
                vg: vg.into(),
                iscsi: iscsi.map(|(portal, target)| IscsiTarget {
                    portal: portal.into(),
                    portals: vec![],
                    target: target.into(),
                    chap: None,
                }),
                nvme: None,
            },
            nodes: vec![],
            shared: true,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        }
    }

    const IQN: &str = "iqn.2003-01.org.linux-iscsi.san:opl";

    #[test]
    fn lvm_shared_pool_round_trips() {
        let spec: StoragePoolSpec = serde_json::from_value(serde_json::json!({
            "backend": { "kind": "lvm-shared", "vg": "san" }, "shared": true
        }))
        .unwrap();
        assert_eq!(spec, lvm_shared("san", None));
        let full = lvm_shared("san", Some(("10.0.0.5:3260", IQN)));
        let json = serde_json::to_value(&full).unwrap();
        assert_eq!(
            json["backend"],
            serde_json::json!({
                "kind": "lvm-shared", "vg": "san",
                "iscsi": { "portal": "10.0.0.5:3260", "target": IQN }
            })
        );
        assert_eq!(
            serde_json::from_value::<StoragePoolSpec>(json).unwrap(),
            full
        );
        for typo in [
            serde_json::json!({ "kind": "lvm-shared", "vg": "san", "thinpool": "tp" }),
            serde_json::json!({
                "kind": "lvm-shared", "vg": "san",
                "iscsi": { "portal": "nas", "target": IQN, "chap": "secret" }
            }),
            serde_json::json!({ "kind": "lvm-shared", "vg": "san", "iscsi": { "portal": "nas" } }),
        ] {
            let res =
                serde_json::from_value::<StoragePoolSpec>(serde_json::json!({ "backend": typo }));
            assert!(res.is_err(), "{typo}");
        }
    }

    #[test]
    fn validates_lvm_shared_vg_portal_and_target() {
        assert_eq!(lvm_shared("san", None).validate(), Ok(()));
        // VG 이름은 LVM-thin과 같은 규칙이다.
        for bad in ["", "-vg", "a/b", "snapshot"] {
            assert_eq!(
                lvm_shared(bad, None).validate(),
                Err(PoolError::BadLvmName(bad.into())),
                "{bad}"
            );
        }
        for ok in [
            "san.lan",
            "san.lan:3260",
            "10.0.0.5",
            "10.0.0.5:1",
            "NAS-01:65535",
            "[fd00::5]",
            "[::1]:3260",
        ] {
            assert_eq!(
                lvm_shared("san", Some((ok, IQN))).validate(),
                Ok(()),
                "{ok}"
            );
        }
        for bad in [
            "",
            "san lan",
            "-oremount",
            "a,b",
            "a/b",
            "san:",
            "san:0",
            "san:65536",
            "san:+80",
            "san:32a",
            "san:3260:1",
            // IPv6는 포트와 헷갈리지 않게 `[...]`로 감싼다.
            "fd00::5",
            "[fd00::5",
            "[nas]:3260",
            "[fd00::5]3260",
            "[fd00::5]:",
            ":3260",
        ] {
            assert_eq!(
                lvm_shared("san", Some((bad, IQN))).validate(),
                Err(PoolError::BadIscsiPortal(bad.into())),
                "{bad}"
            );
        }
        let long = format!("iqn.{}", "a".repeat(219));
        for ok in [
            IQN,
            "eui.02004567a425678d",
            "naa.52004567ba64678d",
            long.as_str(),
        ] {
            assert_eq!(
                lvm_shared("san", Some(("san", ok))).validate(),
                Ok(()),
                "{ok}"
            );
        }
        let too_long = format!("iqn.{}", "a".repeat(220));
        for bad in [
            "",
            "iqn.",
            "opl",
            "IQN.2003-01.org:opl",
            "iqn.2003-01.org:OPL",
            "iqn.2003-01.org:my opl",
            "iqn.2003-01.org:a,b",
            "iqn.2003-01.org:a_b",
            "-iqn.2003",
            too_long.as_str(),
        ] {
            assert_eq!(
                lvm_shared("san", Some(("san", bad))).validate(),
                Err(PoolError::BadIscsiTarget(bad.into())),
                "{bad}"
            );
        }
    }

    fn chap(user: &str, secret: &str, mutual: Option<(&str, &str)>) -> IscsiChap {
        IscsiChap {
            user: user.into(),
            secret: Secret::new(secret),
            mutual: mutual.map(|(user, secret)| ChapPair {
                user: user.into(),
                secret: Secret::new(secret),
            }),
        }
    }

    /// 계획 91: CHAP·추가 포털. 없으면 옛 바이트 그대로, 있으면 왕복한다. 비밀이 빠진 보기도 풀린다(빈 비밀 — 검사에서 막힘).
    #[test]
    fn iscsi_chap_and_portals_round_trip_and_old_bytes_stay() {
        let old = lvm_shared("san", Some(("10.0.0.5:3260", IQN)));
        assert_eq!(
            serde_json::to_string(&old.backend).unwrap(),
            format!(
                r#"{{"kind":"lvm-shared","vg":"san","iscsi":{{"portal":"10.0.0.5:3260","target":"{IQN}"}}}}"#
            )
        );
        let mut full = old.clone();
        let PoolBackend::LvmShared { iscsi: Some(t), .. } = &mut full.backend else {
            unreachable!()
        };
        t.portals = vec!["10.0.1.5:3260".into()];
        t.chap = Some(chap(
            "node",
            "node-secret-12",
            Some(("san", "target-secret-12")),
        ));
        assert!(t.extended());
        assert_eq!(
            t.all_portals().collect::<Vec<_>>(),
            ["10.0.0.5:3260", "10.0.1.5:3260"]
        );
        let json = serde_json::to_value(&full).unwrap();
        assert_eq!(
            json["backend"]["iscsi"],
            serde_json::json!({
                "portal": "10.0.0.5:3260", "portals": ["10.0.1.5:3260"], "target": IQN,
                "chap": { "user": "node", "secret": "node-secret-12",
                          "mutual": { "user": "san", "secret": "target-secret-12" } }
            })
        );
        assert_eq!(
            serde_json::from_value::<StoragePoolSpec>(json).unwrap(),
            full
        );
        assert_eq!(full.validate(), Ok(()));
        // `Debug`(로그)에는 비밀이 없다.
        let debug = format!("{full:?}");
        assert!(
            !debug.contains("node-secret") && !debug.contains("target-secret"),
            "{debug}"
        );
        // 보기(비밀 뺌)도 풀리고 다시 적으면 비밀 칸이 없다.
        let view: IscsiChap =
            serde_json::from_value(serde_json::json!({ "user": "node" })).unwrap();
        assert!(view.secret.is_empty());
        assert_eq!(
            serde_json::to_value(&view).unwrap(),
            serde_json::json!({ "user": "node" })
        );
        assert_eq!(view.validate(), Err(PoolError::BadChapSecret));
        // 모르는 칸은 거절한다.
        for typo in [
            serde_json::json!({ "user": "u", "secret": "s", "password": "p" }),
            serde_json::json!({ "user": "u", "secret": "s", "mutual": { "user": "t", "pw": "x" } }),
        ] {
            assert!(
                serde_json::from_value::<IscsiChap>(typo.clone()).is_err(),
                "{typo}"
            );
        }
    }

    #[test]
    fn validates_chap_and_extra_portals() {
        let with = |portals: &[&str], c: Option<IscsiChap>| {
            let mut spec = lvm_shared("san", Some(("10.0.0.5:3260", IQN)));
            if let PoolBackend::LvmShared { iscsi: Some(t), .. } = &mut spec.backend {
                t.portals = portals.iter().map(|p| (*p).into()).collect();
                t.chap = c;
            }
            spec.validate()
        };
        let twelve = "abcdefghijk!";
        let max = "x".repeat(255);
        for ok in [
            chap("u", twelve, None),
            chap(&max, &max, None),
            chap(
                "iqn.1994-05.com.redhat:node1",
                "~!@#$%^&*()_+",
                Some(("t", twelve)),
            ),
        ] {
            assert_eq!(with(&[], Some(ok.clone())), Ok(()), "{ok:?}");
        }
        let long = "x".repeat(256);
        for (bad, err) in [
            (
                chap("", twelve, None),
                PoolError::BadChapUser(String::new()),
            ),
            (
                chap("a b", twelve, None),
                PoolError::BadChapUser("a b".into()),
            ),
            (chap("ü", twelve, None), PoolError::BadChapUser("ü".into())),
            (
                chap(&long, twelve, None),
                PoolError::BadChapUser(long.clone()),
            ),
            (chap("u", "abcdefghijk", None), PoolError::BadChapSecret),
            (chap("u", "abcdefghijk l", None), PoolError::BadChapSecret),
            (chap("u", &long, None), PoolError::BadChapSecret),
            (
                chap("u", twelve, Some(("", twelve))),
                PoolError::BadChapUser(String::new()),
            ),
            (
                chap("u", twelve, Some(("t", "short"))),
                PoolError::BadChapSecret,
            ),
            (
                chap("u", twelve, Some(("t", twelve))),
                PoolError::SameMutualSecret,
            ),
        ] {
            assert_eq!(with(&[], Some(bad.clone())), Err(err), "{bad:?}");
        }
        // 오류 글에 비밀이 없다.
        let text = PoolError::BadChapSecret.to_string() + &PoolError::SameMutualSecret.to_string();
        assert!(!text.contains(twelve));

        let seven: Vec<String> = (1..=7).map(|i| format!("10.0.{i}.5")).collect();
        let seven: Vec<&str> = seven.iter().map(String::as_str).collect();
        assert_eq!(with(&seven, None), Ok(()));
        let mut eight = seven.clone();
        eight.push("10.0.9.5");
        assert_eq!(with(&eight, None), Err(PoolError::TooManyIscsiPortals(8)));
        assert_eq!(
            with(&["san-b", "SAN-B"], None),
            Err(PoolError::DuplicateIscsiPortal("SAN-B".into()))
        );
        assert_eq!(
            with(&["10.0.0.5:3260"], None),
            Err(PoolError::DuplicateIscsiPortal("10.0.0.5:3260".into()))
        );
        assert_eq!(
            with(&["fd00::5"], None),
            Err(PoolError::BadIscsiPortal("fd00::5".into()))
        );
    }

    const NQN: &str = "nqn.2014-08.org.nvmexpress:uuid:1b4e28ba";

    /// 검사합이 맞는 DHHC-1 키
    fn dhchap(hash: &str, secret: &[u8]) -> String {
        use base64::Engine;
        let mut raw = secret.to_vec();
        raw.extend(crc32(secret).to_le_bytes());
        let data = base64::engine::general_purpose::STANDARD.encode(raw);
        format!("DHHC-1:{hash}:{data}:")
    }

    fn nvme(portals: &[&str], auth: Option<NvmeAuth>) -> StoragePoolSpec {
        let mut spec = lvm_shared("san", None);
        let PoolBackend::LvmShared { nvme, .. } = &mut spec.backend else {
            unreachable!()
        };
        *nvme = Some(NvmeTarget {
            portals: portals.iter().map(|p| (*p).into()).collect(),
            nqn: NQN.into(),
            auth,
        });
        spec
    }

    /// 계획 181: NVMe 접속은 왕복하고, 없으면 옛 바이트 그대로다. 비밀은 `Debug`에 없다.
    #[test]
    fn nvme_targets_round_trip_and_old_bytes_stay() {
        assert_eq!(
            serde_json::to_string(&lvm_shared("san", None).backend).unwrap(),
            r#"{"kind":"lvm-shared","vg":"san","iscsi":null}"#
        );
        let (host, ctrl) = (dhchap("01", &[7; 32]), dhchap("00", &[9; 48]));
        let spec = nvme(
            &["10.0.0.5", "[fd00::5]:4421"],
            Some(NvmeAuth {
                key: Secret::new(&*host),
                mutual: Some(NvmeMutual {
                    key: Secret::new(&*ctrl),
                }),
            }),
        );
        assert_eq!(spec.validate(), Ok(()));
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(
            json["backend"]["nvme"],
            serde_json::json!({ "portals": ["10.0.0.5", "[fd00::5]:4421"], "nqn": NQN,
                "auth": { "key": host, "mutual": { "key": ctrl } } })
        );
        assert_eq!(
            serde_json::from_value::<StoragePoolSpec>(json).unwrap(),
            spec
        );
        assert!(!format!("{spec:?}").contains("DHHC-1"));
        // 비밀을 뺀 보기도 풀리지만 저장은 못 한다.
        let view: NvmeAuth = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(
            nvme(&["a"], Some(view)).validate(),
            Err(PoolError::BadDhchapKey)
        );
    }

    /// 계획 181: 경로가 일부 끊긴 노드만 센다 — 모두 끊겨 준비 안 된 노드·꺼진 노드·옛 상태는 다른 경보의 일이다.
    #[test]
    fn missing_paths_are_counted_per_ready_node() {
        use crate::node::{IscsiState, NvmeState};
        let mut pool = StoragePool::new("san", lvm_shared("san", None));
        let node = |name: &str, ready: bool, state: PoolState| {
            let spec = serde_json::from_value(serde_json::json!({ "address": "a" })).unwrap();
            let mut n: Node = Resource::new(name, spec);
            n.status.online = true;
            n.status
                .pools
                .insert("san".into(), PoolState { ready, ..state });
            n
        };
        let id = pool.id;
        let sessions = |sessions| PoolState {
            pool_id: id,
            iscsi: Some(IscsiState {
                sessions,
                ..Default::default()
            }),
            ..Default::default()
        };
        let paths = |states: &[SanPathState]| PoolState {
            pool_id: id,
            nvme: Some(NvmeState {
                host_nqn: None,
                paths: states
                    .iter()
                    .map(|&state| SanPath {
                        portal: "p".into(),
                        state,
                    })
                    .collect(),
            }),
            ..Default::default()
        };
        assert!(pool_missing_paths(&pool, &[node("n", true, sessions(0))]).is_empty());
        let fc = |states: &[SanPathState]| PoolState {
            pool_id: id,
            fc: states
                .iter()
                .map(|&state| crate::node::FcPath {
                    port: "p".into(),
                    target: "t".into(),
                    state,
                    accepted: false,
                })
                .collect(),
            ..Default::default()
        };
        let nodes = [
            node("a", true, fc(&[SanPathState::Live, SanPathState::Live])),
            node("b", true, fc(&[SanPathState::Live, SanPathState::Down])),
        ];
        assert_eq!(pool_missing_paths(&pool, &nodes), [("b".into(), 1, 2)]);
        let mut accepted = fc(&[SanPathState::Live, SanPathState::Down]);
        accepted.fc[1].accepted = true;
        assert!(pool_missing_paths(&pool, &[node("b", true, accepted)]).is_empty());
        let PoolBackend::LvmShared { iscsi, .. } = &mut pool.spec.backend else {
            unreachable!()
        };
        *iscsi = Some(
            serde_json::from_value(serde_json::json!({
                "portal": "a", "target": "iqn.x", "portals": ["b"]
            }))
            .unwrap(),
        );
        let mut off = node("off", true, sessions(1));
        off.status.online = false;
        let nodes = [
            node("b", true, sessions(1)),
            node("a", true, sessions(2)),
            node("dead", false, sessions(0)),
            off,
        ];
        assert_eq!(pool_missing_paths(&pool, &nodes), [("b".into(), 1, 2)]);
        pool.spec = nvme(&["a", "b"], None);
        let nodes = [
            node("a", true, paths(&[SanPathState::Live, SanPathState::Live])),
            node(
                "b",
                true,
                paths(&[SanPathState::Live, SanPathState::Connecting]),
            ),
        ];
        assert_eq!(pool_missing_paths(&pool, &nodes), [("b".into(), 1, 2)]);
    }

    #[test]
    fn validates_nvme_targets() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(nvme_address("SAN-A"), ("san-a".into(), 4420));
        assert_eq!(nvme_address("[fd00::5]:4421"), ("fd00::5".into(), 4421));
        assert_eq!(
            nvme(&[], None).validate(),
            Err(PoolError::NvmePortalCount(0))
        );
        assert_eq!(
            nvme(&["a"; 9], None).validate(),
            Err(PoolError::NvmePortalCount(9))
        );
        // 기본 포트를 적은 것과 안 적은 것은 같은 포털이다.
        assert_eq!(
            nvme(&["san-a", "SAN-A:4420"], None).validate(),
            Err(PoolError::DuplicateNvmePortal("SAN-A:4420".into()))
        );
        // 커널 옵션 끼워 넣기
        for bad in ["a,hostnqn=x", "fd00::5", "a:0", "a\nb", ""] {
            assert_eq!(
                nvme(&[bad], None).validate(),
                Err(PoolError::BadNvmePortal(bad.into())),
                "{bad:?}"
            );
        }
        let long = format!("nqn.{}", "x".repeat(220));
        for bad in [
            "nqn.",
            "iqn.x:y",
            "nqn.a,traddr=b",
            "nqn.a b",
            "nqn.a\n",
            &*long,
        ] {
            let mut spec = nvme(&["a"], None);
            if let PoolBackend::LvmShared { nvme: Some(t), .. } = &mut spec.backend {
                t.nqn = bad.into();
            }
            assert_eq!(
                spec.validate(),
                Err(PoolError::BadNqn(bad.into())),
                "{bad:?}"
            );
        }
        let good = dhchap("03", &[1; 64]);
        let auth = |host: &str, ctrl: Option<&str>| {
            nvme(
                &["a"],
                Some(NvmeAuth {
                    key: Secret::new(host),
                    mutual: ctrl.map(|key| NvmeMutual {
                        key: Secret::new(key),
                    }),
                }),
            )
            .validate()
        };
        assert_eq!(auth(&good, None), Ok(()));
        assert_eq!(auth(&good, Some(&good)), Err(PoolError::SameMutualKey));
        let wrong_sum = good.replacen("AQEB", "AQEC", 1);
        assert_ne!(wrong_sum, good);
        for bad in [
            &*wrong_sum,
            &dhchap("01", &[1; 64]),
            &dhchap("04", &[1; 32]),
            &dhchap("00", &[1; 31]),
            good.trim_end_matches(':'),
            "DHHC-1:00::",
            "",
        ] {
            assert_eq!(auth(bad, None), Err(PoolError::BadDhchapKey), "{bad:?}");
            assert_eq!(
                auth(&good, Some(bad)),
                Err(PoolError::BadDhchapKey),
                "{bad:?}"
            );
        }
        let mut both = nvme(&["a"], None);
        if let PoolBackend::LvmShared { iscsi, .. } = &mut both.backend {
            *iscsi = Some(IscsiTarget {
                portal: "a".into(),
                portals: vec![],
                target: IQN.into(),
                chap: None,
            });
        }
        assert_eq!(both.validate(), Err(PoolError::IscsiAndNvme));
    }

    #[test]
    fn lvm_shared_pools_are_always_shared_and_need_a_ready_state() {
        let mut pool = StoragePool::new("s", lvm_shared("san", None));
        assert!(is_shared(&pool));
        pool.spec.shared = false;
        assert!(is_shared(&pool));
        let mut node: Node = Resource::new(
            "n1",
            crate::node::NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "a".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        assert!(!pool_usable_on(&pool, &node));
        let state = PoolState {
            pool_id: pool.id,
            ready: true,
            ..Default::default()
        };
        node.status.pools.insert("s".into(), state);
        assert!(pool_usable_on(&pool, &node));
    }

    #[test]
    fn only_dir_and_nfs_pools_store_backups() {
        let spec = |backend: serde_json::Value| -> StoragePoolSpec {
            serde_json::from_value(serde_json::json!({ "backend": backend, "backups": true }))
                .unwrap()
        };
        for ok in [
            serde_json::json!({ "kind": "dir", "path": "/srv/backups" }),
            serde_json::json!({ "kind": "nfs", "server": "nas", "export": "/srv/backups" }),
        ] {
            let spec = spec(ok);
            assert!(spec.backups);
            assert_eq!(spec.validate(), Ok(()));
        }
        for bad in [
            serde_json::json!({ "kind": "lvm-thin", "vg": "vg0", "thinpool": "tp" }),
            serde_json::json!({ "kind": "zfs", "dataset": "tank/opl" }),
            serde_json::json!({ "kind": "rbd", "pool": "rbd" }),
            serde_json::json!({ "kind": "lvm-shared", "vg": "vg0" }),
        ] {
            let mut spec = spec(bad);
            assert_eq!(spec.validate(), Err(PoolError::BackupsNotSupported));
            spec.backups = false;
            assert_eq!(spec.validate(), Ok(()));
        }
    }

    #[test]
    fn backups_is_left_out_when_false() {
        let spec: StoragePoolSpec = serde_json::from_value(serde_json::json!({
            "backend": { "kind": "dir", "path": "/p" }
        }))
        .unwrap();
        assert!(!spec.backups);
        let json = serde_json::to_value(&spec).unwrap();
        assert!(json.get("backups").is_none(), "{json}");
        let on = StoragePoolSpec {
            backups: true,
            ..spec
        };
        let json = serde_json::to_value(&on).unwrap();
        assert_eq!(json["backups"], true);
        assert_eq!(serde_json::from_value::<StoragePoolSpec>(json).unwrap(), on);
    }

    /// 계획 78: 백업 잠금 날 수는 백업 풀에만, 1~3650일이고 없으면 쓰지 않는다.
    #[test]
    fn backup_lock_days_need_a_backup_pool() {
        let mut spec: StoragePoolSpec = serde_json::from_value(serde_json::json!({
            "backend": { "kind": "dir", "path": "/srv/backups" }, "backups": true
        }))
        .unwrap();
        assert_eq!(spec.backup_lock_days, None);
        assert!(
            serde_json::to_value(&spec)
                .unwrap()
                .get("backup_lock_days")
                .is_none()
        );
        for (days, want) in [
            (0, Err(PoolError::BackupLockDays(0))),
            (1, Ok(())),
            (3650, Ok(())),
            (3651, Err(PoolError::BackupLockDays(3651))),
        ] {
            spec.backup_lock_days = Some(days);
            assert_eq!(spec.validate(), want, "{days}");
        }
        spec.backup_lock_days = Some(30);
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(json["backup_lock_days"], 30);
        assert_eq!(
            serde_json::from_value::<StoragePoolSpec>(json).unwrap(),
            spec
        );
        spec.backups = false;
        assert_eq!(spec.validate(), Err(PoolError::BackupLockWithoutBackups));
    }

    /// 계획 127-5: 지울 때 지우기는 기본 `none`이면 쓰지 않고(옛 노드가 풂), 다른 값은 그대로 오간다.
    #[test]
    fn wipe_on_delete_is_omitted_when_none() {
        let mut spec: StoragePoolSpec = serde_json::from_value(serde_json::json!({
            "backend": { "kind": "dir", "path": "/srv/vms" }
        }))
        .unwrap();
        assert_eq!(spec.wipe_on_delete, WipeMode::None);
        assert!(
            serde_json::to_value(&spec)
                .unwrap()
                .get("wipe_on_delete")
                .is_none()
        );
        for (mode, text) in [(WipeMode::Zero, "zero"), (WipeMode::Discard, "discard")] {
            spec.wipe_on_delete = mode;
            let json = serde_json::to_value(&spec).unwrap();
            assert_eq!(json["wipe_on_delete"], text);
            assert_eq!(mode.as_str(), text);
            assert_eq!(
                serde_json::from_value::<StoragePoolSpec>(json).unwrap(),
                spec
            );
        }
        let bad = serde_json::from_value::<StoragePoolSpec>(serde_json::json!({
            "backend": { "kind": "dir", "path": "/srv/vms" }, "wipe_on_delete": "shred"
        }));
        assert!(bad.is_err());
    }

    #[test]
    fn rejects_unknown_backend_fields() {
        let res = serde_json::from_value::<StoragePoolSpec>(serde_json::json!({
            "backend": { "kind": "dir", "path": "/p", "pth": "/typo" }
        }));
        assert!(res.is_err());
    }

    #[test]
    fn volume_spec_round_trips() {
        let spec = VolumeSpec {
            shared: false,
            encryption: None,
            pool: "local".into(),
            size_bytes: 10 << 30,
            format: ImageFormat::Qcow2,
            content: VolumeContent::Disk,
            base: None,
            replica_of: None,
        };
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(json["format"], "qcow2");
        assert_eq!(serde_json::from_value::<VolumeSpec>(json).unwrap(), spec);
    }

    #[test]
    fn volume_content_is_written_only_for_isos() {
        // 옛 볼륨 JSON은 디스크로 읽고 그대로 쓴다.
        let old = serde_json::json!({ "pool": "local", "size_bytes": 1024, "format": "raw" });
        let disk: VolumeSpec = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(disk.content, VolumeContent::Disk);
        assert!(disk.content.is_disk());
        assert_eq!(serde_json::to_value(&disk).unwrap(), old);

        let json = serde_json::json!({
            "pool": "local", "size_bytes": 1024, "format": "raw", "content": "iso"
        });
        let iso: VolumeSpec = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(iso.content, VolumeContent::Iso);
        assert!(!iso.content.is_disk());
        assert_eq!(serde_json::to_value(&iso).unwrap(), json);

        let typo = serde_json::json!({
            "pool": "local", "size_bytes": 1024, "format": "raw", "content": "cdrom"
        });
        assert!(serde_json::from_value::<VolumeSpec>(typo).is_err());
        let typo = serde_json::json!({
            "pool": "local", "size_bytes": 1024, "format": "raw", "contnet": "iso"
        });
        assert!(serde_json::from_value::<VolumeSpec>(typo).is_err());
    }

    #[test]
    fn only_dir_and_nfs_pools_hold_isos() {
        let backend =
            |json: serde_json::Value| -> PoolBackend { serde_json::from_value(json).unwrap() };
        assert!(pool_holds_isos(&backend(
            serde_json::json!({ "kind": "dir", "path": "/p" })
        )));
        assert!(pool_holds_isos(&backend(
            serde_json::json!({ "kind": "nfs", "server": "nas", "export": "/iso" })
        )));
        for block in [
            serde_json::json!({ "kind": "lvm-thin", "vg": "vg0", "thinpool": "tp" }),
            serde_json::json!({ "kind": "zfs", "dataset": "tank/opl" }),
            serde_json::json!({ "kind": "rbd", "pool": "rbd" }),
            serde_json::json!({ "kind": "lvm-shared", "vg": "vg0" }),
        ] {
            assert!(!pool_holds_isos(&backend(block.clone())), "{block}");
        }
    }

    #[test]
    fn statuses_default_missing_fields() {
        let p: StoragePoolStatus = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(p, StoragePoolStatus::default());
        let v: VolumeStatus = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(v, VolumeStatus::default());
    }

    #[test]
    fn volume_base_is_written_only_for_linked_clones() {
        // 옛 볼륨 JSON은 기반 없이 읽고 바이트까지 그대로 쓴다.
        let old = r#"{"pool":"local","size_bytes":1024,"format":"qcow2"}"#;
        let disk: VolumeSpec = serde_json::from_str(old).unwrap();
        assert_eq!(disk.base, None);
        assert_eq!(serde_json::to_string(&disk).unwrap(), old);

        let base = Uuid::now_v7();
        let clone = VolumeSpec {
            base: Some(base),
            ..disk
        };
        let json = serde_json::to_value(&clone).unwrap();
        assert_eq!(json["base"], base.to_string());
        assert_eq!(serde_json::from_value::<VolumeSpec>(json).unwrap(), clone);
    }

    #[test]
    fn base_tag_is_not_a_uuid() {
        assert!(BASE_TAG.parse::<Uuid>().is_err());
    }

    #[test]
    fn linked_clones_need_a_backend_that_shares_data() {
        let backend =
            |json: serde_json::Value| -> PoolBackend { serde_json::from_value(json).unwrap() };
        for file in [
            serde_json::json!({ "kind": "dir", "path": "/p" }),
            serde_json::json!({ "kind": "nfs", "server": "nas", "export": "/vm" }),
        ] {
            let file = backend(file);
            assert!(pool_supports_linked_clones(&file, ImageFormat::Qcow2));
            assert!(pool_supports_linked_clones(&file, ImageFormat::Raw));
        }
        for block in [
            serde_json::json!({ "kind": "lvm-thin", "vg": "vg0", "thinpool": "tp" }),
            serde_json::json!({ "kind": "zfs", "dataset": "tank/opl" }),
            serde_json::json!({ "kind": "rbd", "pool": "rbd" }),
        ] {
            let block = backend(block);
            assert!(pool_supports_linked_clones(&block, ImageFormat::Raw));
            assert!(!pool_supports_linked_clones(&block, ImageFormat::Qcow2));
        }
        let shared = backend(serde_json::json!({ "kind": "lvm-shared", "vg": "vg0" }));
        assert!(!pool_supports_linked_clones(&shared, ImageFormat::Raw));
    }

    #[test]
    fn a_base_must_be_an_independent_disk_in_the_same_pool() {
        let spec = |pool: &str| VolumeSpec {
            shared: false,
            encryption: None,
            pool: pool.into(),
            size_bytes: 1 << 30,
            format: ImageFormat::Raw,
            content: VolumeContent::Disk,
            base: None,
            replica_of: None,
        };
        let clone = VolumeSpec {
            base: Some(Uuid::now_v7()),
            ..spec("local")
        };
        assert_eq!(clone.check_base("tmpl-disk0", &spec("local")), Ok(()));
        assert_eq!(
            clone.check_base("tmpl-disk0", &spec("nfs")),
            Err(VolumeError::BaseInOtherPool {
                base: "tmpl-disk0".into(),
                pool: "nfs".into()
            })
        );
        let linked = VolumeSpec {
            base: Some(Uuid::now_v7()),
            ..spec("local")
        };
        assert_eq!(
            clone.check_base("web-1-disk0", &linked),
            Err(VolumeError::BaseIsLinkedClone("web-1-disk0".into()))
        );
        let iso = VolumeSpec {
            content: VolumeContent::Iso,
            ..spec("local")
        };
        assert_eq!(
            clone.check_base("debian.iso", &iso),
            Err(VolumeError::BaseNotDisk("debian.iso".into()))
        );
    }
}
