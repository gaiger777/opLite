//! Ceph 자동 구성(계획 56): Orbivisor 클러스터 하나에 Orbivisor가 노드에 설치·구성하는 Ceph 클러스터 하나.
//! `CephCluster` 리소스(이름 `ceph` 하나뿐)가 fsid·네트워크·키와 mon·mgr·OSD 노드를 담는다. OSD 하나하나와
//! health·PG는 Raft에 두지 않고 Ceph에서 그때그때 읽는다([`CephReport`]).

use std::fmt;
use std::net::IpAddr;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::node::Node;
use crate::resource::{Kind, Resource, ResourceSpec};
use crate::s3::CephS3;
use crate::security_group::Cidr;
use crate::vm::{Vm, VmPhase};

pub type CephCluster = Resource<CephSpec, CephStatus>;

impl CephCluster {
    /// RBD 클라이언트 키의 권한을 풀마다로 좁히는 클러스터인지. 풀을 정하지 않은 `profile rbd`는 파일 시스템(계획 194)과 S3(계획
    /// 195)의 풀도 읽고 쓴다.
    pub fn narrows_rbd(&self) -> bool {
        self.status.fs.is_some() || self.spec.s3.is_some()
    }
}

/// `CephCluster` 리소스의 이름(클러스터에 하나뿐)
pub const CEPH_NAME: &str = "ceph";
/// 노드가 RBD 풀에 붙는 Ceph 사용자(`client.orbivisor`)의 id(0세대 — 키를 바꾸면 [`client_id`])
pub const CLIENT_ID: &str = "orbivisor";

/// 세대 `generation`의 클라이언트 id(계획 131-3): 0은 `orbivisor`, N은 `orbivisor-N`. 한 Ceph 이름에는 키가 하나라 키를 바꿀
/// 때마다 새 이름을 쓴다(켜진 QEMU는 옛 이름·키로 그대로 돈다).
pub fn client_id(generation: u32) -> String {
    if generation == 0 {
        CLIENT_ID.to_string()
    } else {
        format!("{CLIENT_ID}-{generation}")
    }
}

/// 노드가 CephFS를 마운트하는 Ceph 사용자의 id(계획 194). 세대는 [`client_id`]와 함께 간다.
pub fn fs_client_id(generation: u32) -> String {
    if generation == 0 {
        format!("{CLIENT_ID}-fs")
    } else {
        format!("{CLIENT_ID}-fs-{generation}")
    }
}

/// Orbivisor가 만든 마운트 사용자의 이름([`fs_client_id`])인지
pub fn is_fs_client_id(id: &str) -> bool {
    let generation = id.rsplit('-').next().and_then(|n| n.parse().ok());
    id == fs_client_id(0) || generation.is_some_and(|g| id == fs_client_id(g))
}

/// mon 수의 상한
pub const MAX_MONS: usize = 5;
/// OSD를 둘 수 있는 디스크의 최소 크기(5 GiB)
pub const MIN_OSD_BYTES: u64 = 5 << 30;
/// 구성할 수 있는 Ceph의 가장 낮은 판(18 = reef)
pub const MIN_MAJOR: u32 = 18;

/// 만든 뒤 바뀌지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CephSpec {
    pub fsid: Uuid,
    /// mon과 클라이언트가 쓰는 망
    pub public_network: Cidr,
    /// OSD 복제 트래픽 망(ceph.conf에만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cluster_network: Option<Cidr>,
    /// API 응답·watch에 내보내지 않는다.
    pub keys: CephKeys,
    /// S3 게이트웨이의 설정(계획 195). 옛 노드는 이 칸을 풀지 못하므로 기능 `ceph-s3`가 모든 노드에 있을 때만 적는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s3: Option<CephS3>,
}

impl ResourceSpec for CephSpec {
    const KIND: Kind = Kind::Ceph;
    type Status = CephStatus;
}

/// Ceph 비밀 키(base64, `ceph-authtool --gen-print-key` 모양)
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct CephKeys {
    /// `mon.`
    pub mon: String,
    /// `client.admin`
    pub admin: String,
    /// `client.bootstrap-osd`
    pub bootstrap_osd: String,
    /// 지금 클라이언트 키(`client.{client_id(client_gen)}`)
    pub client: String,
    /// 지금 클라이언트 키의 세대(계획 131-3 — 0이면 `client.orbivisor`). 옛 노드는 이 칸을 풀지 못하므로 기능
    /// `ceph-key-rotation`이 모든 노드에 있을 때만 바뀐다.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub client_gen: u32,
    /// 바꾸는 중인 다음 세대(`client_gen + 1`)의 키: Ceph에 넣었고 노드 키링에도 쓰지만 아직 풀이 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_next: Option<String>,
    /// 바꾼 뒤 아직 지우지 않은 옛 키(켜진 VM이 쓸 수 있다)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub client_old: Vec<CephOldKey>,
    /// CephFS를 마운트하는 키(계획 194 — 파일 시스템을 만들 때 생긴다). QEMU가 쥐는 `client`와 따로다. 옛 노드는 이 칸을 풀지
    /// 못하므로 기능 `ceph-fs`가 모든 노드에 있을 때만 채운다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fs: Option<CephFsKeys>,
}

/// CephFS 마운트 키(`client.{fs_client_id(client_gen)}`). 세대는 [`CephKeys::client_gen`]을 따른다.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct CephFsKeys {
    pub key: String,
    /// 바꾸는 중인 다음 세대의 키
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// 바꾼 뒤 아직 지우지 않은 옛 키
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub old: Vec<CephOldKey>,
}

impl fmt::Debug for CephFsKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CephFsKeys")
            .field("key", &"***")
            .field("next", &self.next.as_ref().map(|_| "***"))
            .field("old", &self.old)
            .finish()
    }
}

/// 노드 `node`의 MDS 이름. Ceph는 숫자로 시작하는 MDS 이름을 받지 않는다.
pub fn mds_name(node: &str) -> String {
    if node.starts_with(|c: char| c.is_ascii_digit()) {
        format!("mds-{node}")
    } else {
        node.to_string()
    }
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl CephKeys {
    /// 노드 키링에 쓸 클라이언트 키들(세대, 키): 지금, 다음, 옛 키
    pub fn client_keys(&self) -> Vec<(u32, &str)> {
        let mut keys = vec![(self.client_gen, self.client.as_str())];
        if let Some(next) = &self.client_next {
            keys.push((self.client_gen + 1, next.as_str()));
        }
        keys.extend(
            self.client_old
                .iter()
                .map(|o| (o.generation, o.key.as_str())),
        );
        keys
    }

    /// 노드가 비밀 파일로 쓸 CephFS 키들(세대, 키): 지금, 다음, 옛 키. 파일 시스템이 없으면 비었다.
    pub fn fs_keys(&self) -> Vec<(u32, &str)> {
        let Some(fs) = &self.fs else {
            return Vec::new();
        };
        let mut keys = vec![(self.client_gen, fs.key.as_str())];
        if let Some(next) = &fs.next {
            keys.push((self.client_gen + 1, next.as_str()));
        }
        keys.extend(fs.old.iter().map(|o| (o.generation, o.key.as_str())));
        keys
    }

    /// 키링에 든 가장 새 세대(교체 중이면 다음 세대)
    pub fn newest_gen(&self) -> u32 {
        self.client_gen + u32::from(self.client_next.is_some())
    }
}

// 키가 로그에 나가지 않게 가린다.
impl fmt::Debug for CephKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CephKeys")
            .field("mon", &"***")
            .field("admin", &"***")
            .field("bootstrap_osd", &"***")
            .field("client", &"***")
            .field("client_gen", &self.client_gen)
            .field("client_next", &self.client_next.as_ref().map(|_| "***"))
            .field("client_old", &self.client_old)
            .field("fs", &self.fs)
            .finish()
    }
}

/// 바꾼 뒤 아직 지우지 않은 클라이언트 키(계획 131-3)
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CephOldKey {
    /// 세대(`client.{client_id(generation)}`)
    pub generation: u32,
    pub key: String,
    /// 바꾼 때(유닉스 초)
    pub retired_at: u64,
}

impl fmt::Debug for CephOldKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CephOldKey")
            .field("generation", &self.generation)
            .field("key", &"***")
            .field("retired_at", &self.retired_at)
            .finish()
    }
}

/// `POST /ceph/keys/revoke`(계획 131-3)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CephKeyRevokeRequest {
    /// 옛 이름으로 붙은 mon 세션을 확인하지 않고 지운다(그 이름으로 도는 VM은 다음 mon 다시 붙기에서 디스크를 잃는다).
    #[serde(default)]
    pub force: bool,
}

/// `GET /ceph`의 클라이언트 키(계획 131-3 — 키는 싣지 않는다)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CephClientView {
    /// 지금 id(`orbivisor`, `orbivisor-1` …)
    pub id: String,
    pub generation: u32,
    /// 다음 키로 바꾸는 중이다.
    pub rotating: bool,
    /// 아직 지우지 않은 옛 id와 바꾼 때
    pub old: Vec<CephOldClient>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CephOldClient {
    pub id: String,
    /// 바꾼 때(유닉스 초)
    pub retired_at: u64,
}

impl CephClientView {
    pub fn new(keys: &CephKeys) -> Self {
        Self {
            id: client_id(keys.client_gen),
            generation: keys.client_gen,
            rotating: keys.client_next.is_some(),
            old: keys
                .client_old
                .iter()
                .map(|o| CephOldClient {
                    id: client_id(o.generation),
                    retired_at: o.retired_at,
                })
                .collect(),
        }
    }
}

/// Task가 데몬이 실제로 섰음을 확인한 뒤에만 mon·mgr·OSD 노드를 더한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CephStatus {
    pub phase: CephPhase,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mons: Vec<CephMon>,
    /// mgr을 돌리는 노드
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mgrs: Vec<Uuid>,
    /// OSD가 하나 이상 있는 노드
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub osd_nodes: Vec<Uuid>,
    /// 설치한 Ceph의 판(예: `19.2.1 squid`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release: Option<String>,
    /// 부트스트랩하는(한) 노드
    #[serde(skip_serializing_if = "Option::is_none")]
    pub init_node: Option<Uuid>,
    /// 부트스트랩이 실패한 이유
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// 도는(돌) 부트스트랩·mon·mgr Task의 자리(이 Task들은 클러스터 전체에서 한 번에 하나다)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending: Option<CephPending>,
    /// Orbivisor가 유지보수 중인 노드에 건 `noout`(CRUSH 호스트 단위, 계획 130-3). 유지보수가 끝나면 이것만 푼다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub noout: Vec<CephNoout>,
    /// MDS를 돌리는 노드(계획 194)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mds: Vec<Uuid>,
    /// Orbivisor가 만든 CephFS 파일 시스템의 이름(계획 194)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fs: Option<String>,
    /// 그 파일 시스템의 MDS가 모자람(mon 노드의 에이전트가 적고 경보가 본다). 없으면 모자라지 않거나 아직 읽지 못했다.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fs_trouble: Option<CephFsTrouble>,
    /// RBD 클라이언트 키의 권한을 좁힐 때 이미 켜져 있던 QEMU(계획 194). Ceph는 붙은 연결에 붙을 때의 권한을 계속 주므로 파일 시스템의
    /// 객체에 닿을 수 있다. 그 QEMU가 끝나면(옮기거나 껐다 켬) mon 노드의 에이전트가 뺀다.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub wide: Vec<CephWideVm>,
    /// S3 게이트웨이를 돌리는 노드(계획 195)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rgw: Vec<Uuid>,
    /// 그 가운데 게이트웨이가 답하지 않는다고 스스로 적은 노드(경보가 본다). 꺼진 노드는 적지 못하므로 `online`도 함께 봐야 한다.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rgw_down: Vec<Uuid>,
}

/// 켜져 있는 VM의 QEMU 프로세스 하나(계획 194). VM을 옮기거나 껐다 켜면 노드나 켠 때가 달라진다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CephWideVm {
    pub vm: Uuid,
    pub node: Uuid,
    /// VM 상태의 `started_at`(모르는 옛 VM은 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<u64>,
}

impl CephWideVm {
    /// `vm`의 지금 QEMU들: 도는 노드의 것과 무중단 이중화의 보조. 켜져 있지 않으면 없다.
    pub fn of(vm: &Vm) -> Vec<Self> {
        if !matches!(
            vm.status.phase,
            VmPhase::Starting | VmPhase::Running | VmPhase::Stopping | VmPhase::Migrating
        ) {
            return Vec::new();
        }
        let secondary = vm.status.ft.as_ref().and_then(|ft| ft.secondary);
        let nodes = vm.status.node.into_iter().chain(secondary);
        nodes
            .map(|node| Self {
                vm: vm.id,
                node,
                started_at: vm.status.started_at,
            })
            .collect()
    }
}

/// 파일 시스템의 MDS가 모자란 까닭(계획 194)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CephFsTrouble {
    /// active MDS가 없다 — 파일 시스템이 멈춰 있다.
    NoActive,
    /// standby MDS가 없다 — active가 죽으면 멈춘다.
    NoStandby,
}

/// 유지보수 중인 노드의 CRUSH 호스트에 건 `noout`(계획 130-3)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CephNoout {
    pub node: Uuid,
    /// CRUSH 호스트 이름(노드 이름과 다를 수 있다)
    pub host: String,
}

/// 클러스터 전체에서 한 번에 하나만 도는 Ceph Task(부트스트랩·mon·mgr 더하기)의 자리. API가 Task를 만들기 전에
/// 리비전 확인 쓰기로 잡아 여러 노드의 API가 함께 받은 요청도 하나만 지나가게 하고, Task가 끝나면 지운다. 그
/// Task가 끝났거나 끝내 만들어지지 않았으면 다음 요청이 넘겨받는다. 이것을 모르는 옛 노드는 버린다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CephPending {
    pub op: crate::task::TaskOp,
    /// Task를 돌리는 노드
    pub node: Uuid,
    pub task: Uuid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum CephPhase {
    /// 첫 mon·mgr을 세우는 중(실패했으면 다시 할 수 있다)
    #[default]
    Bootstrapping,
    /// mon 정족수와 mgr이 있다. mon·mgr·OSD 더하기와 풀 만들기를 할 수 있다.
    Ready,
}

/// mon 하나. 이름은 노드 이름이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CephMon {
    pub node: Uuid,
    pub name: String,
    /// Ceph public 망 안의 주소
    #[cfg_attr(feature = "openapi", schema(value_type = String, format = "ip"))]
    pub addr: IpAddr,
}

/// Ceph 비밀 키: base64(`u16 le 1`(AES) + `u32 le secs` + `u32 le nanos` + `u16 le 16` + 비밀 16바이트).
/// `ceph-authtool --gen-print-key`와 같은 모양(28바이트, `AQ`로 시작하는 40자)이다.
pub fn encode_key(secret: &[u8; 16], secs: u32, nanos: u32) -> String {
    encode(1, secret, secs, nanos)
}

/// [`encode_key`]와 같되 종류 2(`aes256k`), 비밀 32바이트(44바이트, `Ag`로 시작하는 60자). Ceph 19.2.9부터 새 클러스터는 이
/// 종류만 받는다(계획 194).
pub fn encode_key256(secret: &[u8; 32], secs: u32, nanos: u32) -> String {
    encode(2, secret, secs, nanos)
}

fn encode(kind: u16, secret: &[u8], secs: u32, nanos: u32) -> String {
    let mut bytes = Vec::with_capacity(12 + secret.len());
    bytes.extend_from_slice(&kind.to_le_bytes());
    bytes.extend_from_slice(&secs.to_le_bytes());
    bytes.extend_from_slice(&nanos.to_le_bytes());
    bytes.extend_from_slice(&(secret.len() as u16).to_le_bytes());
    bytes.extend_from_slice(secret);
    STANDARD.encode(bytes)
}

/// [`encode_key`]나 [`encode_key256`] 모양의 키인지
pub fn valid_key(s: &str) -> bool {
    has_shape(s, 1, 16) || is_key256(s)
}

/// [`encode_key256`] 모양(`aes256k`)의 키인지
pub fn is_key256(s: &str) -> bool {
    has_shape(s, 2, 32)
}

fn has_shape(s: &str, kind: u8, secret: u8) -> bool {
    STANDARD.decode(s).is_ok_and(|b| {
        b.len() == 12 + usize::from(secret) && b[0..2] == [kind, 0] && b[10..12] == [secret, 0]
    })
}

/// 노드가 주소 `ip`를 갖는지(노드 주소·클러스터 주소의 IP, 인터페이스 주소) — Ceph가 알리는 OSD 주소로 노드를 찾는다
pub fn node_has_ip(node: &Node, ip: IpAddr) -> bool {
    address_ip(&node.spec.address) == Some(ip)
        || node
            .status
            .cluster_addresses
            .iter()
            .any(|a| address_ip(a) == Some(ip) || a.parse::<IpAddr>().ok() == Some(ip))
        || node
            .status
            .interfaces
            .iter()
            .flat_map(|i| &i.addresses)
            .filter_map(|a| interface_address(a))
            .any(|(a, _)| a == ip)
}

/// 노드 주소(`host:port`·`[v6]:port`)의 호스트가 IP면 그 IP
pub(crate) fn address_ip(address: &str) -> Option<IpAddr> {
    let (host, port) = address.rsplit_once(':')?;
    port.parse::<u16>().ok()?;
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    host.parse().ok()
}

/// 인터페이스 주소(`10.0.0.5/24`)의 IP와 접두사
fn interface_address(s: &str) -> Option<(IpAddr, u8)> {
    let (ip, prefix) = s.split_once('/')?;
    Some((ip.parse().ok()?, prefix.parse().ok()?))
}

/// 노드의 mon 주소: 노드 주소의 IP가 망 `net` 안이면 그것, 아니면 인터페이스(이름 순)의 주소 가운데 망 안의 첫 것.
pub fn mon_addr(node: &Node, net: &Cidr) -> Option<IpAddr> {
    if let Some(ip) = address_ip(&node.spec.address).filter(|ip| net.contains(*ip)) {
        return Some(ip);
    }
    let mut interfaces: Vec<_> = node.status.interfaces.iter().collect();
    interfaces.sort_by(|a, b| a.name.cmp(&b.name));
    interfaces
        .iter()
        .flat_map(|i| &i.addresses)
        .filter_map(|a| interface_address(a))
        .map(|(ip, _)| ip)
        .find(|ip| net.contains(*ip))
}

/// `public_network`를 주지 않았을 때의 망: 노드 주소의 호스트가 IP면 그 IP를 가진 인터페이스의 망. 호스트가
/// 이름이거나 그 IP를 가진 인터페이스가 없으면 None.
pub fn default_public_network(node: &Node) -> Option<Cidr> {
    let ip = address_ip(&node.spec.address)?;
    node.status
        .interfaces
        .iter()
        .flat_map(|i| &i.addresses)
        .filter_map(|a| interface_address(a))
        .find(|(a, _)| *a == ip)
        .and_then(|(a, prefix)| Cidr::network(a, prefix))
}

/// 노드의 디스크 하나(`lsblk`의 최상위 디스크)와 OSD로 쓸 수 있는지
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeDisk {
    /// 예: `/dev/sdb`
    pub path: String,
    /// `/dev/disk/by-id/…`(재부팅해도 같은 디스크)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub by_id: Option<String>,
    pub size_bytes: u64,
    pub rotational: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub serial: Option<String>,
    #[serde(flatten)]
    pub state: DiskState,
}

/// 디스크를 OSD로 쓸 수 있는지
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum DiskState {
    /// 비어 있다.
    Available,
    /// 지워야 쓸 수 있다(파티션 표·파일 시스템 서명·다른 VG·다른 Ceph의 흔적).
    Wipeable { reasons: Vec<String> },
    /// 지우기로도 쓸 수 없다(시스템 디스크·마운트·스왑·풀 VG·이 Ceph의 OSD 등).
    InUse { reason: String },
}

/// Ceph에서 읽은 클러스터 상태
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct CephReport {
    pub health: CephHealth,
    pub mons: Vec<MonReport>,
    /// 정족수에 든 mon 이름
    pub quorum: Vec<String>,
    pub mgr: MgrReport,
    pub osds: Vec<OsdReport>,
    /// up OSD가 하나 이상 있는 호스트 수
    pub osd_hosts_up: u32,
    pub pgs: PgReport,
    /// 복구 진행(계획 130-5 — 예전 노드의 보고서에는 없어 0)
    pub recovery: CephRecovery,
    pub usage: Usage,
    pub pools: Vec<PoolReport>,
    /// Orbivisor가 만든 파일 시스템(계획 194 — 없으면 쓰지 않음)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub fs: Option<CephFsReport>,
    /// 읽은 시각(유닉스 초)
    pub read_at: u64,
    /// 읽은 노드
    pub via: Uuid,
}

/// `ceph fs status`에서 읽은 파일 시스템(계획 194)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct CephFsReport {
    pub name: String,
    /// active MDS(없으면 파일 시스템이 멈춰 있다)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub active: Option<String>,
    pub standby: Vec<String>,
    /// rank 0을 맡은 MDS의 상태(`active`, `replay` 등). 맡은 MDS가 없으면 빈 글자
    pub state: String,
    /// 붙은 클라이언트(마운트) 수
    pub clients: u32,
    /// 데이터 풀이 쓴 바이트(사본 포함)와 더 쓸 수 있는 바이트(사본을 뺀 것)
    pub used_bytes: u64,
    pub available_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct CephHealth {
    /// `HEALTH_OK`, `HEALTH_WARN`, `HEALTH_ERR`
    pub status: String,
    pub checks: Vec<CephHealthCheck>,
}

impl CephHealth {
    /// 데몬을 차례로 다시 켜면 안 되는 상태인지: `HEALTH_ERR`이고, 그 까닭이 옛 키 종류(`AUTH_INSECURE_*`)만은 아니다. 그 검사는
    /// 옛 Ceph를 19.2.9로 올린 뒤에 남는 설정 이야기라 데이터와 상관없는데, 막으면 업그레이드를 이어 갈 수 없다.
    pub fn stops_restart(&self) -> bool {
        let mut errors = self
            .checks
            .iter()
            .filter(|c| c.severity == "HEALTH_ERR" && !c.muted)
            .peekable();
        self.status == "HEALTH_ERR"
            && (errors.peek().is_none() || errors.any(|c| !c.code.starts_with("AUTH_INSECURE_")))
    }
}

/// health 검사 하나(예: `TOO_FEW_OSDS`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct CephHealthCheck {
    pub code: String,
    /// `HEALTH_WARN`, `HEALTH_ERR`
    pub severity: String,
    pub summary: String,
    pub count: u64,
    pub muted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct MonReport {
    pub name: String,
    /// v2 주소(`10.0.0.1:3300`)
    pub addr: String,
    pub in_quorum: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct MgrReport {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub active: Option<String>,
    pub standbys: Vec<String>,
    pub available: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct OsdReport {
    pub id: u32,
    pub host: String,
    pub up: bool,
    #[serde(rename = "in")]
    pub in_: bool,
    /// 장치 클래스(`hdd`, `ssd`, `nvme`)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub class: Option<String>,
    /// CRUSH 무게
    pub weight: f64,
    /// 노드의 장치(예: `/dev/sdb`)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub device: Option<String>,
    pub total_bytes: u64,
    pub used_bytes: u64,
    /// OSD의 public 주소(`osd metadata`의 `front_addr`, 계획 130)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = String, nullable = false, default))]
    pub addr: Option<IpAddr>,
    /// 이 OSD가 있는 Orbivisor 노드 이름(CRUSH 호스트 이름이나 주소로 찾음 — API가 채운다, 계획 130)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub node: Option<String>,
    /// `ceph osd perf`의 commit·apply 지연(ms, 계획 130-5 — 못 읽으면 없음)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub commit_latency_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub apply_latency_ms: Option<u32>,
    /// 호스트 위의 CRUSH 자리(`osd tree`의 조상 — 계획 131-2)
    #[serde(skip_serializing_if = "CephCrushPlace::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub crush: CephCrushPlace,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct PgReport {
    pub total: u64,
    /// 상태(`active+clean` 등)와 그 PG 수
    pub states: Vec<(String, u64)>,
}

/// `ceph status`의 `pgmap`에서 읽은 복구 진행(계획 130-5). 남은 것이 없으면 모두 0이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct CephRecovery {
    /// 사본이 모자란 객체 사본 수와 그 분모(`degraded_objects`/`degraded_total`)
    pub degraded_objects: u64,
    pub degraded_total: u64,
    /// 자리를 옮겨야 하는 객체 사본 수와 그 분모
    pub misplaced_objects: u64,
    pub misplaced_total: u64,
    /// 어느 OSD에도 없는 객체(데이터 잃음)
    pub unfound_objects: u64,
    /// 지금 복구 속도
    pub recovering_bytes_per_sec: u64,
    pub recovering_objects_per_sec: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct Usage {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct PoolReport {
    pub name: String,
    pub id: u64,
    /// 복제 수
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub size: Option<u32>,
    pub stored_bytes: u64,
    pub max_available_bytes: u64,
    /// 0~1
    pub percent_used: f64,
    /// 이 Ceph 풀을 쓰는 Orbivisor 스토리지 풀
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub orbivisor_pool: Option<String>,
    /// I/O를 받는 가장 적은 사본 수(계획 131-1)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub min_size: Option<u32>,
    /// CRUSH 규칙 이름(계획 131-1)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub crush_rule: Option<String>,
    /// 규칙이 고르는 장치 종류(없으면 모든 장치, 계획 131-1)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub device_class: Option<String>,
    /// 규칙의 장애 영역(`host`·`osd`·`rack`… — 규칙을 못 읽었거나 모르는 모양이면 없음, 계획 131-1)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub failure_domain: Option<String>,
    /// 이레이저 코딩 풀(계획 131-1)
    #[serde(skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub erasure: bool,
}

/// `GET /ceph`의 응답. 키는 담지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CephView {
    pub fsid: Uuid,
    #[cfg_attr(feature = "openapi", schema(value_type = String, example = "10.0.0.0/24"))]
    pub public_network: Cidr,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(value_type = String, nullable = false, default, example = "10.1.0.0/24")
    )]
    pub cluster_network: Option<Cidr>,
    pub phase: CephPhase,
    pub mons: Vec<CephMon>,
    pub mgrs: Vec<Uuid>,
    pub osd_nodes: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub release: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub init_node: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_error: Option<String>,
    /// 노드가 관리 Ceph에 붙는 클라이언트 설정(`/etc/orbivisor/ceph/ceph.conf`)
    pub managed_conf: String,
    /// 끝나지 않은 Ceph Task
    pub tasks: Vec<Uuid>,
    /// 유지보수라 Orbivisor가 `noout`을 건 노드와 CRUSH 호스트(계획 130-3)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub noout: Vec<CephNoout>,
    /// 노드가 RBD 풀에 붙는 클라이언트 이름(계획 131-3 — 키 없이)
    pub client: CephClientView,
    /// MDS를 돌리는 노드(계획 194)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub mds: Vec<Uuid>,
    /// 파일 시스템 이름(계획 194)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub fs: Option<String>,
    /// 파일 시스템을 만들었는지. 만들다 멈춰 이름만 있으면 거짓이고, 그때는 마지막 MDS도 뺄 수 있다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub fs_made: bool,
    /// 파일 시스템을 만들기 전부터 켜져 있어 스토리지 연결이 옛(넓은) 권한을 쥔 VM(계획 194). 실시간 마이그레이션하거나 껐다 켜면 빠진다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub wide_vms: Vec<Uuid>,
}

impl CephView {
    pub fn new(ceph: &CephCluster, managed_conf: String, tasks: Vec<Uuid>) -> Self {
        let (spec, status) = (&ceph.spec, &ceph.status);
        // 이중화된 VM은 QEMU가 둘이다.
        let mut wide_vms: Vec<Uuid> = status.wide.iter().map(|w| w.vm).collect();
        wide_vms.dedup();
        Self {
            fsid: spec.fsid,
            public_network: spec.public_network,
            cluster_network: spec.cluster_network,
            phase: status.phase,
            mons: status.mons.clone(),
            mgrs: status.mgrs.clone(),
            osd_nodes: status.osd_nodes.clone(),
            release: status.release.clone(),
            init_node: status.init_node,
            last_error: status.last_error.clone(),
            managed_conf,
            tasks,
            noout: status.noout.clone(),
            client: CephClientView::new(&spec.keys),
            mds: status.mds.clone(),
            fs: status.fs.clone(),
            fs_made: status.fs.is_some() && spec.keys.fs.is_some(),
            wide_vms,
        }
    }
}

/// `GET /ceph/status`의 응답: 보고서와, 지금 읽지 못해 마지막으로 읽은 보고서를 돌려줄 때의 표시
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CephStatusView {
    #[serde(flatten)]
    pub report: CephReport,
    /// 참이면 `report`는 `read_at`에 읽은 마지막 보고서다(지금은 읽지 못함).
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub stale: bool,
    /// 지금 읽지 못한 이유(`stale`일 때)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
}

/// `POST /ceph`: 노드 `node`에 첫 mon·mgr을 세운다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CephInitRequest {
    /// 이름이나 id
    pub node: String,
    /// mon과 클라이언트의 망(CIDR). 없으면 노드 주소가 든 인터페이스의 망
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub public_network: Option<String>,
    /// OSD 복제 트래픽 망(CIDR)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub cluster_network: Option<String>,
}

/// `POST /ceph/mons`·`/ceph/mgrs`·`/ceph/clients`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CephNodeRequest {
    /// 이름이나 id
    pub node: String,
}

/// `POST /ceph/osds`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CephOsdRequest {
    /// 이름이나 id
    pub node: String,
    /// `/dev/sdb`나 `/dev/disk/by-id/…`
    pub device: String,
    /// 디스크의 파티션·파일 시스템·LVM을 지우고 쓴다.
    #[serde(default)]
    pub wipe: bool,
}

/// `POST /ceph/pools`: Ceph 풀을 만들어 Orbivisor RBD 풀 `name`으로 등록한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CephPoolRequest {
    /// Orbivisor 스토리지 풀 이름
    pub name: String,
    /// Ceph 풀 이름. 없으면 `name`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub pool: Option<String>,
    /// 복제 수(1~3). 없으면 min(3, OSD가 있는 호스트 수). 이레이저 코딩이면 메타 풀의 복제 수다(주지 않는다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub size: Option<u8>,
    /// 저장 정책(계획 130-4): 이레이저 코딩·장치 종류·장애 영역. 없으면 복제·모든 장치·호스트.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub policy: Option<CephPoolPolicy>,
}

/// `POST /ceph/fs`(계획 194): 파일 시스템을 만들어 Orbivisor CephFS 풀 `name`으로 등록한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CephFsRequest {
    /// 파일 시스템이자 스토리지 풀의 이름. 없으면 `files`. Ceph 풀은 `{name}-meta`와 `{name}-data`다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub name: Option<String>,
    /// 두 풀의 복제 수(1~3). 없으면 min(3, OSD가 있는 호스트 수)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub size: Option<u8>,
    /// 저장 정책: 장치 종류·장애 영역(이레이저 코딩은 되지 않는다). 없으면 모든 장치·호스트.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub policy: Option<CephPoolPolicy>,
    /// MDS를 더할 노드(이름이나 id). 없으면 MDS가 둘이 되게 여유 메모리가 많은 노드에 더한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub mds: Option<Vec<String>>,
}

/// Ceph 풀의 저장 정책(계획 130-4, vSAN 저장 정책 같은)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CephPoolPolicy {
    /// 이레이저 코딩 `k+m`: 데이터를 이레이저 코딩 풀 `{pool}-data`에 두고 `{pool}`(복제)에는 RBD 메타데이터만 둔다.
    /// 없으면 복제.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ec: Option<CephEc>,
    /// 이 장치 종류(`hdd`·`ssd`·`nvme` — OSD의 CRUSH 장치 종류)의 OSD에만 둔다. 없으면 모든 OSD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub device_class: Option<String>,
    /// 사본(조각)을 나눠 두는 단위. `host`(기본 — 노드 하나를 잃어도 된다), `osd`(시험용 — 한 노드에 다 둘 수 있다).
    #[serde(default, skip_serializing_if = "CephFailureDomain::is_host")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub failure_domain: CephFailureDomain,
}

impl CephPoolPolicy {
    /// 기본 정책(복제·모든 장치·호스트)인지
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// 값 확인: k 2~10, m 1~4, 장치 종류는 소문자·숫자 1~32자
    pub fn validate(&self) -> Result<(), String> {
        if let Some(CephEc { k, m }) = self.ec {
            if !(2..=10).contains(&k) {
                return Err(format!("ec k must be 2 to 10 (got {k})"));
            }
            if !(1..=4).contains(&m) {
                return Err(format!("ec m must be 1 to 4 (got {m})"));
            }
        }
        if let Some(class) = &self.device_class
            && (class.is_empty()
                || class.len() > 32
                || !class
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()))
        {
            return Err(format!(
                "device class {class:?} must be 1 to 32 lowercase letters or digits (hdd, ssd, nvme)"
            ));
        }
        Ok(())
    }
}

/// 풀의 새 자리(계획 131-1): 장치 종류(없으면 모든 OSD)와 장애 영역. 둘 다 새 값이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CephPlacement {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub device_class: Option<String>,
    #[serde(default, skip_serializing_if = "CephFailureDomain::is_host")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub failure_domain: CephFailureDomain,
}

/// `POST /ceph/pools/{pool}/preview`·`/policy`(계획 131-1): 이미 있는 Ceph 풀의 정책 바꾸기. 준 것만 바꾼다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CephPoolChangeRequest {
    /// 새 복제 수(1~3). min_size를 주지 않으면 Ceph 기본 셈(`size - size/2`)으로 함께 맞춘다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub size: Option<u8>,
    /// 새 min_size(1~size): 사본이 이만큼 있어야 읽고 쓴다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub min_size: Option<u8>,
    /// 새 자리(장치 종류·장애 영역). 바꾸면 풀의 데이터 거의 모두가 옮겨진다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub placement: Option<CephPlacement>,
    /// min_size 1(사본 하나만 남아도 쓰기를 받음 — 그 사본을 잃으면 데이터를 잃는다)을 알고 한다.
    #[serde(default)]
    pub allow_min_size_one: bool,
}

/// `ceph-pool-change` Task가 할 일(계획 131-1). API가 확인한 값이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CephPoolChange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub size: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub min_size: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub placement: Option<CephPlacement>,
}

/// 풀 정책 값(계획 131-1)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CephPoolSettings {
    pub size: u32,
    pub min_size: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub device_class: Option<String>,
    /// 장애 영역(모르면 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub failure_domain: Option<String>,
    /// CRUSH 규칙 이름
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub rule: Option<String>,
}

/// 정책 바꾸기의 미리 보기(계획 131-1). 바이트는 어림이다(쓴 양 기준, Ceph의 압축·가득 참 비율 전).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CephPoolChangePreview {
    /// Ceph 풀
    pub pool: String,
    /// 이 풀을 쓰는 Orbivisor 스토리지 풀
    pub storage_pool: String,
    pub before: CephPoolSettings,
    pub after: CephPoolSettings,
    /// 새 자리(장치 종류가 맞는 up·in OSD)의 장애 영역 수
    pub places: u32,
    /// 규칙이 바뀌어 풀의 데이터 거의 모두가 다른 OSD로 옮겨진다.
    pub moves_data: bool,
    /// 새로 써야 할 바이트(옮김·늘어난 사본)
    pub written_bytes: u64,
    /// 줄어든 사본으로 비는 바이트
    pub freed_bytes: u64,
    /// 장애 영역 하나를 잃으면 이 풀의 읽기·쓰기가 멈춘다(`size - 1 < min_size`).
    pub loss_blocks_io: bool,
    /// 장애 영역 하나를 잃어도 남은 곳에 사본을 다시 채울 자리가 있다(`places > size`).
    pub refill: bool,
    /// 경고 코드: `min-size-one`·`loss-blocks-io`·`no-refill`·`osd-domain`·`moves-data`
    pub warnings: Vec<String>,
}

/// 이레이저 코딩 `k`(데이터 조각)+`m`(패리티 조각)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CephEc {
    pub k: u8,
    pub m: u8,
}

/// CRUSH 장애 영역(계획 130-4)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum CephFailureDomain {
    #[default]
    Host,
    Osd,
    /// 노드 레이블 `rack`으로 지은 CRUSH 버킷(계획 131-2 — 기능 `ceph-crush-topology`)
    Rack,
    /// 노드 레이블 `row`(계획 131-2)
    Row,
    /// 노드 레이블 `room`(계획 131-2)
    Room,
}

impl CephFailureDomain {
    pub fn is_host(&self) -> bool {
        *self == Self::Host
    }

    /// 노드 레이블로 지은 층(랙·줄·방 — 계획 131-2)인지
    pub fn is_topology(&self) -> bool {
        matches!(self, Self::Rack | Self::Row | Self::Room)
    }

    /// CRUSH 버킷 종류 이름(`host`, `osd`, `rack`, `row`, `room`)
    pub fn crush_type(&self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Osd => "osd",
            Self::Rack => "rack",
            Self::Row => "row",
            Self::Room => "room",
        }
    }
}

/// CRUSH에서 호스트 위의 자리(계획 131-2): 방·줄·랙 이름(없으면 그 층 없음). 노드 레이블 `room`·`row`·`rack`과 같다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default, deny_unknown_fields)]
pub struct CephCrushPlace {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub room: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub row: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub rack: Option<String>,
}

impl CephCrushPlace {
    pub fn is_empty(&self) -> bool {
        self.room.is_none() && self.row.is_none() && self.rack.is_none()
    }

    /// 있는 층을 위에서 아래로: `(종류, 이름)`
    pub fn levels(&self) -> impl Iterator<Item = (&'static str, &str)> {
        [
            ("room", &self.room),
            ("row", &self.row),
            ("rack", &self.rack),
        ]
        .into_iter()
        .filter_map(|(kind, name)| name.as_deref().map(|n| (kind, n)))
    }

    /// 장애 영역 층 `domain`의 이름(랙·줄·방이 아니면 없음)
    pub fn of(&self, domain: CephFailureDomain) -> Option<&str> {
        match domain {
            CephFailureDomain::Rack => self.rack.as_deref(),
            CephFailureDomain::Row => self.row.as_deref(),
            CephFailureDomain::Room => self.room.as_deref(),
            CephFailureDomain::Host | CephFailureDomain::Osd => None,
        }
    }
}

/// `ceph-crush-sync` Task가 옮길 호스트 하나(계획 131-2)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CephCrushMove {
    /// CRUSH 호스트 이름
    pub host: String,
    /// 새 자리(비면 `root=default` 바로 아래)
    #[serde(default)]
    pub place: CephCrushPlace,
}

/// `GET /ceph/crush`의 호스트 하나(계획 131-2)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CephCrushHost {
    /// CRUSH 호스트 이름
    pub host: String,
    /// 이 호스트의 Orbivisor 노드 이름(찾지 못하면 없음 — 그대로 둔다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub node: Option<String>,
    /// 지금 자리(`osd tree`)
    pub now: CephCrushPlace,
    /// 노드 레이블이 원하는 자리
    pub want: CephCrushPlace,
    /// 옮겨야 한다(`now != want`).
    pub moves: bool,
}

/// `GET /ceph/crush`(계획 131-2): OSD가 있는 호스트마다 지금·원하는 자리와 레이블대로 짓지 못하는 까닭
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CephCrushView {
    pub hosts: Vec<CephCrushHost>,
    /// 까닭이 하나라도 있으면 맞추기를 거절한다(409 `ceph_crush_invalid`).
    pub problems: Vec<String>,
}

/// `POST /ceph/osds/{id}/remove`(계획 130-2): OSD를 뺀다 — out, 데이터가 옮겨질 때까지 기다림, 멈춤, purge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CephOsdRemoveRequest {
    /// 뺀 뒤 디스크의 LVM·서명을 지운다(`ceph-volume lvm zap --destroy`). 디스크가 이미 없으면 건너뛴다.
    #[serde(default)]
    pub zap: bool,
}

/// `POST /ceph/osds/{id}/replace`(계획 130-2): OSD의 디스크를 바꾼다 — 빼기(id·CRUSH 자리 유지) 뒤 새 디스크 `device`에
/// 같은 id로 다시 만든다. 새 디스크는 같은 노드에 있어야 하고 OSD 더하기와 같은 안전 규칙을 지난다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CephOsdReplaceRequest {
    /// `/dev/sdc`나 `/dev/disk/by-id/…`
    pub device: String,
    /// 새 디스크의 파티션·파일 시스템·LVM을 지우고 쓴다.
    #[serde(default)]
    pub wipe: bool,
}

/// `DELETE /ceph/mons/{node}`·`/ceph/mgrs/{node}`의 질의(계획 130-2)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "openapi", into_params(parameter_in = Query))]
#[serde(deny_unknown_fields)]
pub struct CephRemoveQuery {
    /// mon: 셋 이상에서 셋 아래로 줄여도 뺀다. mgr: 마지막 mgr이어도 뺀다. MDS: standby가 남지 않아도 뺀다.
    #[serde(default)]
    pub force: bool,
}

/// mon 노드에 부탁하는 Ceph 관리 일(노드 사이 RPC `CephAdmin`, 계획 130). admin 키가 없는 노드(OSD만 있는 노드)와 다른
/// 노드의 API가 쓴다. 정해 둔 일만 있고 인자는 숫자 id와 이름뿐이다(명령 줄을 받지 않는다).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum CephAdminOp {
    /// `ceph osd out ID`
    OsdOut { id: u32 },
    /// `ceph osd safe-to-destroy ID` — 안전하지 않으면 `ok: false`와 까닭
    OsdSafeToDestroy { id: u32 },
    /// `ceph osd destroy ID --yes-i-really-mean-it`(id·CRUSH 자리 유지)
    OsdDestroy { id: u32 },
    /// `ceph osd purge ID --yes-i-really-mean-it`
    OsdPurge { id: u32 },
    /// `ceph osd ok-to-stop ID…` — 멈추면 PG가 멈추면 `ok: false`와 까닭(계획 130-3)
    OsdOkToStop { ids: Vec<u32> },
    /// `ceph mon ok-to-stop NAME` — 정족수를 잃으면 `ok: false`와 까닭(계획 130-3)
    MonOkToStop { name: String },
    /// `ceph mds ok-to-stop NAME` — 파일 시스템이 멈추면 `ok: false`와 까닭(계획 194, 기능 `ceph-fs`)
    MdsOkToStop { name: String },
    /// S3 버킷이 없는지 — 있으면 `ok: false`와 까닭(계획 195, 기능 `ceph-s3`)
    S3Empty,
    /// 게이트웨이 사용자를 만든다(계획 195 2부 — 아래 모두 기능 `s3-buckets`). 키는 게이트웨이가 만들고 [`CephAdminReply::keys`]로 온다.
    S3UserCreate { uid: String },
    /// 게이트웨이 사용자의 키. 없는 사용자면 `ok: false`
    S3UserKey { uid: String },
    /// 게이트웨이 사용자를 켜거나 끈다. 없는 사용자를 끄는 것은 된 것으로 본다.
    S3UserEnable { uid: String, on: bool },
    /// 게이트웨이 사용자를 지운다. 없으면 된 것으로 본다.
    S3UserRemove { uid: String },
    /// 버킷의 크기(바이트)와 객체 수 제한. 둘 다 없으면 끈다.
    S3BucketQuota {
        bucket: String,
        bytes: Option<u64>,
        objects: Option<u64>,
    },
    /// Orbivisor가 만든 버킷들의 사용량([`CephAdminReply::buckets`])
    S3Buckets,
}

impl CephAdminOp {
    /// 객체 게이트웨이(계획 195)의 관리 명령인지
    pub fn is_s3(&self) -> bool {
        matches!(
            self,
            Self::S3Empty
                | Self::S3UserCreate { .. }
                | Self::S3UserKey { .. }
                | Self::S3UserEnable { .. }
                | Self::S3UserRemove { .. }
                | Self::S3BucketQuota { .. }
                | Self::S3Buckets
        )
    }
}

/// 게이트웨이 사용자의 키. 노드 사이 RPC의 답과 메모리에만 있다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct S3Keys {
    pub access_key: String,
    pub secret_key: crate::secret::Secret,
}

/// Ceph가 아는 버킷 하나
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct S3BucketUsage {
    pub name: String,
    /// 옛 버전과 끝나지 않은 나눠 올리기까지 센 크기
    pub bytes: u64,
    pub objects: u64,
    /// 켜진 제한
    #[serde(default)]
    pub quota_bytes: Option<u64>,
    #[serde(default)]
    pub quota_objects: Option<u64>,
}

/// `POST /ceph/restart`의 본문(계획 130-3)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CephRestartRequest {
    /// 노드마다 Ceph 꾸러미를 저장소의 새 판으로 올린 뒤 다시 켠다.
    #[serde(default)]
    pub upgrade: bool,
}

/// 차례 재시작에서 노드가 다시 켤 데몬(계획 130-3)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum CephDaemon {
    Mon,
    Mgr,
    Osd,
    /// 계획 194(기능 `ceph-fs`)
    Mds,
    /// 계획 195(기능 `ceph-s3`)
    Rgw,
}

/// [`CephAdminOp`]의 답. `ok`가 거짓이면 `detail`이 까닭이다(명령 실패는 RPC 오류다).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CephAdminReply {
    pub ok: bool,
    #[serde(default)]
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<S3Keys>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buckets: Vec<S3BucketUsage>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::{InterfaceKind, NodeInterface, NodeSpec, NodeStatus};

    /// 옛 키 종류의 검사만 남은 HEALTH_ERR은 차례 재시작을 막지 않는다. 다른 오류가 하나라도 있거나 까닭을 모르면 막는다.
    #[test]
    fn old_key_types_alone_do_not_stop_a_restart() {
        let health = |status: &str, checks: &[(&str, &str, bool)]| CephHealth {
            status: status.into(),
            checks: checks
                .iter()
                .map(|(code, severity, muted)| CephHealthCheck {
                    code: (*code).into(),
                    severity: (*severity).into(),
                    muted: *muted,
                    ..Default::default()
                })
                .collect(),
        };
        let old = ("AUTH_INSECURE_SERVICE_TICKETS", "HEALTH_ERR", false);
        let warning = ("OSD_NEARFULL", "HEALTH_WARN", false);
        let full = ("OSD_FULL", "HEALTH_ERR", false);
        assert!(!health("HEALTH_ERR", &[old, warning]).stops_restart());
        assert!(health("HEALTH_ERR", &[old, full]).stops_restart());
        assert!(health("HEALTH_ERR", &[full]).stops_restart());
        assert!(health("HEALTH_ERR", &[]).stops_restart());
        assert!(!health("HEALTH_WARN", &[warning]).stops_restart());
    }

    /// Ceph 문서의 키 예
    const DOC_KEY: &str = "AQBHCbtT6APDHhAA5W00cBchwkQjh3dkKsyPjw==";

    fn keys() -> CephKeys {
        CephKeys {
            mon: "AQAAAAAAAAAAABAAAQIDBAUGBwgJCgsMDQ4PEA==".into(),
            admin: DOC_KEY.into(),
            bootstrap_osd: "AQBHCbtT6APDHhAAAAAAAAAAAAAAAAAAAAAAAA==".into(),
            client: "AQBHCbtT6APDHhAA//////////////////////8=".into(),
            ..Default::default()
        }
    }

    fn node(address: &str, interfaces: &[(&str, &[&str])]) -> Node {
        let mut node = Node::new(
            "node1",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: address.into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        node.status = NodeStatus {
            interfaces: interfaces
                .iter()
                .map(|(name, addresses)| NodeInterface {
                    mtu: None,
                    parent: None,
                    vlan_id: None,
                    lldp: None,
                    admin_up: None,
                    name: name.to_string(),
                    kind: InterfaceKind::Ethernet,
                    state: "up".into(),
                    carrier: Some(true),
                    speed_mbps: None,
                    mac: None,
                    master: None,
                    addresses: addresses.iter().map(|a| a.to_string()).collect(),
                    bond: None,
                })
                .collect(),
            ..Default::default()
        };
        node
    }

    fn cidr(s: &str) -> Cidr {
        s.parse().unwrap()
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    /// 계획 131-3: 세대마다 새 클라이언트 이름. 교체 칸은 비면 쓰지 않아 옛 자료와 같고, Debug와 보기에 키가 없다.
    #[test]
    fn client_generations_and_rotation_fields() {
        assert_eq!(client_id(0), "orbivisor");
        assert_eq!(client_id(3), "orbivisor-3");
        let old = keys();
        let json = serde_json::to_value(&old).unwrap();
        assert_eq!(
            json.as_object().unwrap().keys().collect::<Vec<_>>(),
            ["admin", "bootstrap_osd", "client", "mon"]
        );
        assert_eq!(serde_json::from_value::<CephKeys>(json).unwrap(), old);
        let rotating = CephKeys {
            client_gen: 1,
            client_next: Some("NEXTKEY".into()),
            client_old: vec![CephOldKey {
                generation: 0,
                key: "OLDKEY".into(),
                retired_at: 7,
            }],
            ..keys()
        };
        assert_eq!(rotating.newest_gen(), 2);
        assert_eq!(
            rotating.client_keys(),
            [(1, old.client.as_str()), (2, "NEXTKEY"), (0, "OLDKEY")]
        );
        let debug = format!("{rotating:?}");
        assert!(
            !debug.contains("NEXTKEY") && !debug.contains("OLDKEY"),
            "{debug}"
        );
        let view = serde_json::to_string(&CephClientView::new(&rotating)).unwrap();
        assert_eq!(
            view,
            r#"{"id":"orbivisor-1","generation":1,"rotating":true,"old":[{"id":"orbivisor","retired_at":7}]}"#
        );
    }

    /// 계획 194: CephFS 키는 RBD 키와 세대를 함께 쓴다. 비면 쓰지 않고, Debug와 보기에 키가 없다.
    #[test]
    fn file_system_keys_follow_the_client_generation() {
        assert_eq!(mds_name("node1"), "node1");
        assert_eq!(mds_name("1node"), "mds-1node");
        assert_eq!(fs_client_id(0), "orbivisor-fs");
        assert_eq!(fs_client_id(2), "orbivisor-fs-2");
        assert!(keys().fs_keys().is_empty());
        let keys = CephKeys {
            client_gen: 1,
            fs: Some(CephFsKeys {
                key: "FSKEY".into(),
                next: Some("FSNEXT".into()),
                old: vec![CephOldKey {
                    generation: 0,
                    key: "FSOLD".into(),
                    retired_at: 7,
                }],
            }),
            ..keys()
        };
        assert_eq!(keys.fs_keys(), [(1, "FSKEY"), (2, "FSNEXT"), (0, "FSOLD")]);
        let json = serde_json::to_value(&keys).unwrap();
        assert_eq!(serde_json::from_value::<CephKeys>(json).unwrap(), keys);
        let bare = serde_json::to_value(CephFsKeys {
            key: "K".into(),
            ..Default::default()
        });
        assert_eq!(bare.unwrap(), serde_json::json!({ "key": "K" }));
        let shown = format!(
            "{keys:?}{}",
            serde_json::to_string(&CephClientView::new(&keys)).unwrap()
        );
        assert!(!shown.contains("FSKEY") && !shown.contains("FSNEXT") && !shown.contains("FSOLD"));
    }

    /// 계획 194: 파일 시스템이 없는 클러스터의 상태·보고서는 옛 바이트 그대로다.
    #[test]
    fn ceph_status_without_fs_is_unchanged() {
        let status = CephStatus {
            phase: CephPhase::Ready,
            mgrs: vec![Uuid::nil()],
            ..CephStatus::default()
        };
        assert_eq!(
            serde_json::to_string(&status).unwrap(),
            r#"{"phase":"ready","mgrs":["00000000-0000-0000-0000-000000000000"]}"#
        );
        let report = serde_json::to_value(CephReport::default()).unwrap();
        assert!(report.get("fs").is_none());

        let with = CephStatus {
            mds: vec![Uuid::nil()],
            fs: Some("files".into()),
            ..status
        };
        let json = serde_json::to_value(&with).unwrap();
        assert_eq!(json["fs"], "files");
        assert_eq!(json["mds"], serde_json::json!([Uuid::nil()]));
        assert_eq!(serde_json::from_value::<CephStatus>(json).unwrap(), with);
    }

    /// 알려진 키를 풀어 그 값으로 다시 만들면 같다.
    #[test]
    fn encodes_keys_like_ceph_authtool() {
        let b = STANDARD.decode(DOC_KEY).unwrap();
        assert_eq!(b.len(), 28);
        let secs = u32::from_le_bytes(b[2..6].try_into().unwrap());
        let nanos = u32::from_le_bytes(b[6..10].try_into().unwrap());
        let secret: [u8; 16] = b[12..28].try_into().unwrap();
        assert_eq!(encode_key(&secret, secs, nanos), DOC_KEY);
        assert!(valid_key(DOC_KEY));

        let key = encode_key(&[7; 16], 1_700_000_000, 123_456_789);
        assert!(key.starts_with("AQ"), "{key}");
        assert_eq!(key.len(), 40);
        assert!(valid_key(&key));
    }

    /// `ceph-authtool --key-type aes256k --gen-print-key`(19.2.9)가 만든 키를 풀어 그 값으로 다시 만들면 같다.
    #[test]
    fn encodes_aes256k_keys_like_ceph_authtool() {
        let made = "AgBQZjRrNBPIDyAAJc/Ki1ctzUjjFTIJaRmdhddrXxmS9Zkh16S72mfqcEU=";
        let b = STANDARD.decode(made).unwrap();
        assert_eq!(b.len(), 44);
        let secs = u32::from_le_bytes(b[2..6].try_into().unwrap());
        let nanos = u32::from_le_bytes(b[6..10].try_into().unwrap());
        let secret: [u8; 32] = b[12..44].try_into().unwrap();
        assert_eq!(encode_key256(&secret, secs, nanos), made);
        assert!(valid_key(made) && is_key256(made));
        assert!(!is_key256(DOC_KEY) && !is_key256(""));
    }

    #[test]
    fn rejects_keys_of_another_shape() {
        for bad in [
            "",
            "not base64!",
            // 27바이트
            &STANDARD.encode([1u8; 27]),
            // 종류가 AES(1)가 아님
            &STANDARD.encode([[2u8, 0].as_slice(), &[0; 8], &[16, 0], &[0; 16]].concat()),
            // 비밀 길이가 16이 아님
            &STANDARD.encode([[1u8, 0].as_slice(), &[0; 8], &[32, 0], &[0; 16]].concat()),
            // aes256k(2)인데 비밀이 16바이트
            &STANDARD.encode([[2u8, 0].as_slice(), &[0; 8], &[32, 0], &[0; 16]].concat()),
        ] {
            assert!(!valid_key(bad), "{bad}");
        }
    }

    #[test]
    fn spec_round_trips_and_debug_hides_the_keys() {
        let spec = CephSpec {
            fsid: Uuid::now_v7(),
            public_network: cidr("10.0.0.0/24"),
            cluster_network: None,
            keys: keys(),
            s3: None,
        };
        let json = serde_json::to_value(&spec).unwrap();
        assert!(json.get("cluster_network").is_none(), "{json}");
        assert_eq!(json["public_network"], "10.0.0.0/24");
        assert_eq!(json["keys"]["bootstrap_osd"], keys().bootstrap_osd);
        assert_eq!(serde_json::from_value::<CephSpec>(json).unwrap(), spec);

        let spec = CephSpec {
            cluster_network: Some(cidr("10.1.0.0/24")),
            ..spec
        };
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(json["cluster_network"], "10.1.0.0/24");
        assert_eq!(serde_json::from_value::<CephSpec>(json).unwrap(), spec);

        let debug = format!("{spec:?}");
        let k = keys();
        for key in [&k.mon, &k.admin, &k.bootstrap_osd, &k.client] {
            assert!(!debug.contains(key.as_str()), "{debug}");
        }
        assert!(debug.contains("***"), "{debug}");
        assert_eq!(CephSpec::KIND, Kind::Ceph);
        assert_eq!(Kind::Ceph.as_str(), "ceph");
        assert_eq!(serde_json::to_value(Kind::Ceph).unwrap(), "ceph");
    }

    /// S3를 켜지 않은 클러스터의 저장 바이트는 그대로다(계획 195).
    #[test]
    fn a_ceph_without_s3_is_unchanged() {
        let spec = CephSpec {
            fsid: Uuid::nil(),
            public_network: cidr("10.0.0.0/24"),
            cluster_network: None,
            keys: keys(),
            s3: None,
        };
        let json = serde_json::to_value(&spec).unwrap();
        let mut names: Vec<&String> = json.as_object().unwrap().keys().collect();
        names.sort();
        assert_eq!(names, ["fsid", "keys", "public_network"]);
        let status = serde_json::to_value(CephStatus::default()).unwrap();
        assert!(status.get("rgw").is_none() && status.get("rgw_down").is_none());

        let on = CephSpec {
            s3: Some(CephS3 {
                host: "s3.example.com".into(),
                addresses: Vec::new(),
                port: 443,
                certificate: None,
            }),
            ..spec
        };
        let json = serde_json::to_value(&on).unwrap();
        assert_eq!(
            json["s3"],
            serde_json::json!({ "host": "s3.example.com", "port": 443 })
        );
        assert_eq!(serde_json::from_value::<CephSpec>(json).unwrap(), on);
        assert_eq!(serde_json::to_value(CephDaemon::Rgw).unwrap(), "rgw");
    }

    #[test]
    fn spec_rejects_unknown_fields() {
        let mut json = serde_json::to_value(CephSpec {
            fsid: Uuid::nil(),
            public_network: cidr("10.0.0.0/24"),
            cluster_network: None,
            keys: keys(),
            s3: None,
        })
        .unwrap();
        json["extra"] = serde_json::json!(1);
        assert!(serde_json::from_value::<CephSpec>(json).is_err());
    }

    #[test]
    fn empty_status_is_only_the_phase_and_round_trips() {
        let json = serde_json::to_value(CephStatus::default()).unwrap();
        assert_eq!(json, serde_json::json!({ "phase": "bootstrapping" }));
        assert_eq!(
            serde_json::from_value::<CephStatus>(serde_json::json!({})).unwrap(),
            CephStatus::default()
        );

        let n = Uuid::now_v7();
        let status = CephStatus {
            phase: CephPhase::Ready,
            mons: vec![CephMon {
                node: n,
                name: "node1".into(),
                addr: ip("10.0.0.1"),
            }],
            mgrs: vec![n],
            osd_nodes: vec![n],
            release: Some("19.2.1 squid".into()),
            init_node: Some(n),
            last_error: Some("x".into()),
            pending: Some(CephPending {
                op: crate::task::TaskOp::CephMonAdd,
                node: n,
                task: n,
            }),
            noout: vec![CephNoout {
                node: n,
                host: "node1".into(),
            }],
            mds: vec![n],
            rgw: vec![n],
            rgw_down: vec![n],
            fs: Some("files".into()),
            fs_trouble: Some(CephFsTrouble::NoStandby),
            wide: vec![CephWideVm {
                vm: n,
                node: n,
                started_at: Some(1),
            }],
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["phase"], "ready");
        assert_eq!(
            json["noout"],
            serde_json::json!([{ "node": n, "host": "node1" }])
        );
        assert_eq!(
            json["mons"][0],
            serde_json::json!({ "node": n, "name": "node1", "addr": "10.0.0.1" })
        );
        assert_eq!(
            json["pending"],
            serde_json::json!({ "op": { "kind": "ceph-mon-add" }, "node": n, "task": n })
        );
        assert_eq!(serde_json::from_value::<CephStatus>(json).unwrap(), status);
    }

    /// 계획 130-4: 정책 값 확인
    #[test]
    fn pool_policy_is_checked() {
        assert!(CephPoolPolicy::default().is_default());
        assert!(CephPoolPolicy::default().validate().is_ok());
        let ec = |k, m| CephPoolPolicy {
            ec: Some(CephEc { k, m }),
            ..CephPoolPolicy::default()
        };
        assert!(ec(2, 1).validate().is_ok());
        assert!(ec(1, 1).validate().is_err());
        assert!(ec(4, 5).validate().is_err());
        let class = |c: &str| CephPoolPolicy {
            device_class: Some(c.into()),
            ..CephPoolPolicy::default()
        };
        assert!(class("nvme").validate().is_ok());
        assert!(class("").validate().is_err());
        assert!(class("SSD").validate().is_err());
        assert!(class("--all").validate().is_err());
    }

    #[test]
    fn mon_address_is_the_node_address_when_it_is_in_the_network() {
        let n = node("10.0.0.5:8006", &[("eth0", &["10.0.0.5/24"])]);
        assert_eq!(mon_addr(&n, &cidr("10.0.0.0/24")), Some(ip("10.0.0.5")));
        let n = node("[fd00::5]:8006", &[]);
        assert_eq!(mon_addr(&n, &cidr("fd00::/64")), Some(ip("fd00::5")));
    }

    /// 노드 주소가 망 밖이면 인터페이스 이름 순으로 망 안의 첫 주소다.
    #[test]
    fn mon_address_falls_back_to_interfaces_in_name_order() {
        let n = node(
            "10.0.0.5:8006",
            &[
                ("eth2", &["10.9.0.2/24"]),
                ("eth1", &["192.168.1.1/24", "10.9.0.1/24", "fd09::1/64"]),
                ("eth0", &["10.0.0.5/24"]),
            ],
        );
        assert_eq!(mon_addr(&n, &cidr("10.9.0.0/24")), Some(ip("10.9.0.1")));
        assert_eq!(mon_addr(&n, &cidr("fd09::/64")), Some(ip("fd09::1")));
        let named = node("node1.example:8006", &[("eth0", &["10.9.0.7/24"])]);
        assert_eq!(mon_addr(&named, &cidr("10.9.0.0/24")), Some(ip("10.9.0.7")));
    }

    #[test]
    fn mon_address_is_none_without_an_address_in_the_network() {
        let n = node("10.0.0.5:8006", &[("eth0", &["10.0.0.5/24", "bad"])]);
        assert_eq!(mon_addr(&n, &cidr("10.9.0.0/24")), None);
        assert_eq!(mon_addr(&n, &cidr("fd00::/64")), None);
    }

    #[test]
    fn default_public_network_is_the_network_of_the_node_address() {
        let n = node(
            "10.0.0.5:8006",
            &[("eth1", &["10.9.0.1/24"]), ("eth0", &["10.0.0.5/22"])],
        );
        assert_eq!(default_public_network(&n), Some(cidr("10.0.0.0/22")));
        let v6 = node("[fd00::1:5]:8006", &[("eth0", &["fd00::1:5/64"])]);
        assert_eq!(default_public_network(&v6), Some(cidr("fd00::/64")));
    }

    /// 호스트가 이름이거나 그 IP를 가진 인터페이스가 없으면(루프백 등) 정할 수 없다.
    #[test]
    fn default_public_network_is_none_for_names_and_unknown_addresses() {
        let named = node("node1.example:8006", &[("eth0", &["10.0.0.5/24"])]);
        assert_eq!(default_public_network(&named), None);
        let lo = node("127.0.0.1:8006", &[("eth0", &["10.0.0.5/24"])]);
        assert_eq!(default_public_network(&lo), None);
    }

    #[test]
    fn disk_state_is_tagged_by_state_and_flattened_into_the_disk() {
        assert_eq!(
            serde_json::to_value(DiskState::Wipeable {
                reasons: vec!["gpt partition table".into(), "ext4 filesystem".into()],
            })
            .unwrap(),
            serde_json::json!({ "state": "wipeable",
                                "reasons": ["gpt partition table", "ext4 filesystem"] })
        );
        assert_eq!(
            serde_json::to_value(DiskState::InUse {
                reason: "mounted at /srv".into()
            })
            .unwrap(),
            serde_json::json!({ "state": "in-use", "reason": "mounted at /srv" })
        );
        let disk = NodeDisk {
            path: "/dev/sdb".into(),
            by_id: None,
            size_bytes: 10 << 30,
            rotational: true,
            model: None,
            serial: Some("S1".into()),
            state: DiskState::Available,
        };
        let json = serde_json::to_value(&disk).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "path": "/dev/sdb", "size_bytes": 10u64 << 30, "rotational": true,
                                "serial": "S1", "state": "available" })
        );
        assert_eq!(serde_json::from_value::<NodeDisk>(json).unwrap(), disk);
    }

    /// 뒤 버전이 더한 필드·빠진 필드가 있어도 보고서를 읽는다. OSD의 `in`은 JSON 이름 그대로다.
    #[test]
    fn report_reads_with_defaults_and_names_in() {
        let report: CephReport = serde_json::from_value(serde_json::json!({
            "health": { "status": "HEALTH_OK", "new_field": 1 },
            "osds": [{ "id": 3, "host": "node2", "up": true, "in": true, "weight": 0.5 }],
            "pgs": { "total": 33, "states": [["active+clean", 33]] }
        }))
        .unwrap();
        assert_eq!(report.health.status, "HEALTH_OK");
        assert!(report.osds[0].in_ && report.osds[0].up);
        assert_eq!(report.pgs.states, [("active+clean".to_string(), 33)]);
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["osds"][0]["in"], true);
        assert!(json["osds"][0].get("in_").is_none());
        assert_eq!(
            json["pgs"]["states"][0],
            serde_json::json!(["active+clean", 33])
        );
        assert_eq!(serde_json::from_value::<CephReport>(json).unwrap(), report);
        let empty: CephReport = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(empty, CephReport::default());
    }

    /// 좁히기 전부터 켜져 있던 QEMU인지는 노드와 켠 때로 안다(실시간 마이그레이션은 켠 때를 그대로 둔다).
    #[test]
    fn a_moved_or_restarted_vm_is_another_qemu() {
        let mut vm = Vm::new(
            "web",
            serde_json::from_value(
                serde_json::json!({ "cpu": { "cores": 1 }, "memory_mib": 512, "machine": "q35" }),
            )
            .unwrap(),
        );
        assert_eq!(CephWideVm::of(&vm), []);
        vm.status.phase = VmPhase::Running;
        vm.status.node = Some(Uuid::now_v7());
        vm.status.started_at = Some(1);
        let wide = CephWideVm::of(&vm);
        assert_eq!(wide.len(), 1);
        vm.status.phase = VmPhase::Migrating;
        assert_eq!(CephWideVm::of(&vm), wide);
        let mut moved = vm.clone();
        moved.status.node = Some(Uuid::now_v7());
        assert_ne!(CephWideVm::of(&moved), wide);
        // 무중단 이중화의 보조는 넘어간 뒤에도 같은 QEMU다.
        let other = moved.status.node.unwrap();
        vm.status.ft = Some(
            serde_json::from_value(serde_json::json!({
                "epoch": 1, "state": {"kind": "protected"}, "primary": wide[0].node, "secondary": other,
            }))
            .unwrap(),
        );
        let pair = CephWideVm::of(&vm);
        assert_eq!((pair.len(), &pair[0]), (2, &wide[0]));
        assert_eq!(CephWideVm::of(&moved), pair[1..]);
        vm.status.started_at = Some(2);
        assert!(!CephWideVm::of(&vm).contains(&wide[0]));
    }

    #[test]
    fn view_has_no_keys() {
        let n = Uuid::now_v7();
        let mut ceph = CephCluster::new(
            CEPH_NAME,
            CephSpec {
                fsid: Uuid::now_v7(),
                public_network: cidr("10.0.0.0/24"),
                cluster_network: None,
                keys: keys(),
                s3: None,
            },
        );
        ceph.status.init_node = Some(n);
        let task = Uuid::now_v7();
        let view = CephView::new(&ceph, "/etc/orbivisor/ceph/ceph.conf".into(), vec![task]);
        let text = serde_json::to_string(&view).unwrap();
        let k = keys();
        for key in [&k.mon, &k.admin, &k.bootstrap_osd, &k.client] {
            assert!(!text.contains(key.as_str()), "{text}");
        }
        let json = serde_json::to_value(&view).unwrap();
        assert_eq!(json["phase"], "bootstrapping");
        assert_eq!(json["init_node"], serde_json::json!(n));
        assert_eq!(json["tasks"], serde_json::json!([task]));
        assert_eq!(json["mons"], serde_json::json!([]));
        assert!(json.get("cluster_network").is_none());
    }

    #[test]
    fn requests_default_and_reject_unknown_fields() {
        let osd: CephOsdRequest =
            serde_json::from_value(serde_json::json!({ "node": "node2", "device": "/dev/sdb" }))
                .unwrap();
        assert!(!osd.wipe);
        let pool: CephPoolRequest =
            serde_json::from_value(serde_json::json!({ "name": "vmpool" })).unwrap();
        assert_eq!((pool.pool, pool.size), (None, None));
        assert!(
            serde_json::from_value::<CephNodeRequest>(serde_json::json!({ "node": "a", "x": 1 }))
                .is_err()
        );
        let init: CephInitRequest =
            serde_json::from_value(serde_json::json!({ "node": "node1" })).unwrap();
        assert_eq!(init.public_network, None);
    }

    /// 상태 응답은 보고서 필드를 그대로 펴고, 지금 읽은 것이면 `stale`·`error`를 넣지 않는다.
    #[test]
    fn status_view_flattens_the_report() {
        let report = CephReport {
            quorum: vec!["node1".into()],
            osd_hosts_up: 1,
            ..CephReport::default()
        };
        let fresh = CephStatusView {
            report: report.clone(),
            stale: false,
            error: None,
        };
        let v = serde_json::to_value(&fresh).unwrap();
        assert_eq!(v["quorum"], serde_json::json!(["node1"]));
        assert_eq!(v["osd_hosts_up"], 1);
        assert!(v.get("stale").is_none() && v.get("error").is_none(), "{v}");
        let stale = CephStatusView {
            report,
            stale: true,
            error: Some("timed out".into()),
        };
        let v = serde_json::to_value(&stale).unwrap();
        assert_eq!(
            (v["stale"].clone(), v["error"].clone()),
            (true.into(), "timed out".into())
        );
        let back: CephStatusView = serde_json::from_value(v).unwrap();
        assert_eq!(back, stale);
    }
}
