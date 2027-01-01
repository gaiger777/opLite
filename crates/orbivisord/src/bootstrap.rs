//! 노드 id, 새 클러스터의 첫 기록(클러스터 정보, 관리자), Node 리소스.

use std::io::Write;
use std::net::IpAddr;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use anyhow::Context;
use orbivisor_cluster::types::{NodeId, Rejection};
use orbivisor_cluster::{Cluster, ClusterError, ZONE_LABEL};
use orbivisor_driver::distro::Distro;
use orbivisor_peer::pki::lock::{RecoveryCode, lock};
use orbivisor_peer::pki::{ClusterCa, NodeTls, cert_names};
use orbivisor_reconciler::HaGuard;
use orbivisor_types::auth::{Role, UserSpec};
use orbivisor_types::ca::SharedKey;
use orbivisor_types::cluster::{ClusterSpec, SecretKeys};
use orbivisor_types::host::same_host;
use orbivisor_types::node::{FEATURES, NodeHa, NodeShutdown, NodeSpec, NodeStatus};
use orbivisor_types::resource::Resource;
use orbivisor_types::version::BUILD;
use orbivisor_types::vm::Arch;
use uuid::Uuid;

use crate::config::Config;
use crate::host::Host;
use crate::member::pki_dir;

pub const NODE_ID_FILE: &str = "node-id";
const NODE_ID_TMP_FILE: &str = "node-id.tmp";
/// 키운 HA 값 기록([`record_raised_ha`]) 한 번의 제한 시간과 다시 해 보는 간격
const HA_RECORD_TIMEOUT: Duration = Duration::from_secs(2);
const HA_RECORD_RETRY: Duration = Duration::from_millis(500);
/// 합류를 받은 노드가 만든 이 노드의 Node 리소스를 이 노드가 따라잡기를 기다리는 시간
const JOIN_RECORD_WAIT: Duration = Duration::from_secs(30);

/// 처음 시작할 때 만든 노드 id를 계속 쓴다. Raft 노드 id이자 Node 리소스 id다.
pub fn node_id(data_dir: &Path) -> anyhow::Result<Uuid> {
    let path = data_dir.join(NODE_ID_FILE);
    match std::fs::read_to_string(&path) {
        Ok(s) => Uuid::try_parse(s.trim()).with_context(|| format!("bad {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let id = Uuid::now_v7();
            set_node_id(data_dir, id)?;
            Ok(id)
        }
        Err(e) => Err(e.into()),
    }
}

/// 노드 id를 `id`로 바꾼다. 아직 클러스터에 속하지 않은 노드만 — 미리 서명한 합류 토큰이 id를 정한다(계획 171).
pub fn set_node_id(data_dir: &Path, id: Uuid) -> anyhow::Result<()> {
    // 임시 파일에 쓰고 바꿔 넣어, 도중에 죽어도 반쯤 쓴 id가 남지 않게 한다.
    let tmp = data_dir.join(NODE_ID_TMP_FILE);
    let mut file = std::fs::File::create(&tmp)?;
    writeln!(file, "{id}")?;
    file.sync_all()?;
    std::fs::rename(&tmp, data_dir.join(NODE_ID_FILE))?;
    Ok(())
}

/// `cluster init`의 SDN(계획 92 §4.2 — 제어 소켓 응답의 `sdn`): 켰는지, 못 켰으면 그 까닭
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct InitSdn {
    pub on: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// 첫 노드가 OVN을 돌릴 수 없는 까닭(꾸러미를 깔지도 찾지도 않고 본다 — 계획 92 §4.2): Linux가 아님, Debian·RHEL 계열이
/// 아님, underlay 없음, `[sdn] central_packages`가 빔. 돌릴 수 있으면 None
pub fn sdn_init_blocker(
    os: &str,
    distro: &Distro,
    underlay: Option<IpAddr>,
    packages: &[String],
) -> Option<String> {
    let reason = if os == "macos" {
        "this node runs macOS; SDN (OVN) needs Linux nodes".to_string()
    } else if os != "linux" {
        format!("this node runs {os}; SDN (OVN) needs Linux nodes")
    } else if let Distro::Other(_) = distro {
        format!(
            "this node runs {}; SDN (OVN) setup supports Debian/Ubuntu and RHEL-family distributions",
            distro.name()
        )
    } else if underlay.is_none() {
        "this node has no underlay address (the Geneve tunnel address); set [network] underlay"
            .to_string()
    } else if packages.is_empty() {
        "[sdn] central_packages is empty".to_string()
    } else {
        return None;
    };
    Some(reason)
}

/// 새 클러스터의 첫 기록: 클러스터 정보(이름, CA), 이 노드, `admin` 사용자. 돌려준 비밀번호는
/// 저장하지 않는다(해시만 남는다). `sdn`은 제어 소켓 요청의 칸이다(계획 92 §4.2): `Some(true)`면 이 노드가 OVN을 돌릴 수
/// 있을 때만 SDN(자동 관리)과 OVN CA를 함께 만들고, 없거나 `Some(false)`면 계획 92 전과 같다. SDN을 어떻게 했는지를
/// 함께 돌려준다(요청에 칸이 없었으면 None).
#[allow(clippy::too_many_arguments)]
pub async fn create_cluster(
    cluster: &Cluster,
    config: &Config,
    host: &Host,
    name: &str,
    ca: &ClusterCa,
    sdn: Option<bool>,
    lock_ca: bool,
    secret_key: Option<String>,
) -> anyhow::Result<(String, Option<RecoveryCode>, Option<InitSdn>)> {
    let decided = match sdn {
        None => None,
        Some(false) => Some(InitSdn {
            on: false,
            reason: None,
        }),
        Some(true) => {
            let blocker = sdn_init_blocker(
                std::env::consts::OS,
                &Distro::detect(),
                config.underlay().await,
                &config.sdn.central_packages,
            );
            Some(InitSdn {
                on: blocker.is_none(),
                reason: blocker,
            })
        }
    };
    let on = decided.as_ref().is_some_and(|d| d.on);
    let (password, code) =
        write_new_cluster(cluster, config, host, name, ca, on, lock_ca, secret_key).await?;
    Ok((password, code, decided))
}

/// [`create_cluster`]의 쓰기. `sdn`이면 자동 관리를 켠 SDN을 만든다.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn write_new_cluster(
    cluster: &Cluster,
    config: &Config,
    host: &Host,
    name: &str,
    ca: &ClusterCa,
    sdn: bool,
    lock_ca: bool,
    secret_key: Option<String>,
) -> anyhow::Result<(String, Option<RecoveryCode>)> {
    let mut info = Resource::new(
        name,
        ClusterSpec {
            ca_cert_pem: ca.cert_pem.clone(),
            // 비밀은 처음부터 잠가 쓴다(계획 172). 키는 이 노드의 키 고리에 있다.
            secrets: secret_key.map(|id| SecretKeys {
                current: Some(id),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    // 잠그면 평문 키는 저장소에 한 번도 닿지 않는다. 저장소는 지운 값도 한동안 갖고 있다.
    let code = lock_ca.then(RecoveryCode::generate);
    match &code {
        Some(code) => {
            info.spec.ca_key_locked = Some(lock(ca, code, info.id)?);
            info.spec.shared_key = Some(SharedKey::new(orbivisor_api::random_hex(32)));
        }
        None => info.spec.ca_key_pem = ca.key_pem.clone(),
    }
    cluster.create(&info).await?;
    register_node(cluster, config, host).await?;
    let password = Uuid::new_v4().simple().to_string();
    let admin = Resource::new(
        "admin",
        UserSpec {
            password_hash: orbivisor_api::hash_password(password.clone())
                .await
                .map_err(|e| anyhow::anyhow!(e.message))?,
            role: Role::Admin,
            session_epoch: 0,
            realm: None,
            subject: None,
            external_groups: vec![],
            password: Default::default(),
            scim: None,
        },
    );
    cluster.create(&admin).await?;
    // 계획 86 §4.4: 이 판이 만든 새 클러스터만 오버커밋 한도(×4.0·×1.0)로 시작한다(업그레이드한 클러스터는 한도 없음).
    orbivisor_api::install_new_cluster_overcommit(cluster).await?;
    // 계획 92 §4.2: SDN을 켠 새 클러스터는 자동 관리자가 이 노드에 첫 중앙을 세운다(꾸러미 설치를 기다리지 않는다).
    if sdn {
        let NodeId(id) = cluster.id();
        orbivisor_api::install_new_cluster_sdn(cluster, id).await?;
    }
    Ok((password, code))
}

/// 다시 시작한 노드의 역할(합류할 때 정해진 Node `spec.witness`)이 설정의 `witness`와 같은지 본다.
/// 로컬 저장소만 읽는다. Node 리소스가 아직 없으면 그대로 둔다.
pub fn check_role(cluster: &Cluster, config: &Config) -> anyhow::Result<()> {
    let NodeId(id) = cluster.id();
    let Some(node) = cluster.get::<NodeSpec>(id)? else {
        return Ok(());
    };
    match (node.spec.witness, config.witness) {
        (true, false) => anyhow::bail!(
            "this node joined as a witness but orbivisord.toml says witness = false; leave the cluster \
             and join again to change the role"
        ),
        (false, true) => anyhow::bail!(
            "this node joined as a non-witness node but orbivisord.toml says witness = true; leave the \
             cluster and join again to change the role"
        ),
        _ => Ok(()),
    }
}

/// 이 노드의 Node 리소스가 없으면 만들고(역할은 설정의 `witness`), 있으면 주소와 zone 레이블(`[node] zone`이
/// 있을 때만)을 맞춘다.
async fn ensure_node(cluster: &Cluster, config: &Config) -> anyhow::Result<()> {
    let NodeId(id) = cluster.id();
    let address = config.api_address();
    // 앞뒤 공백은 잘라 적는다(`" rack-a"`와 `"rack-a"`를 다른 zone으로 보지 않게).
    let zone = config.node.zone.as_deref().map(str::trim);
    let node = match cluster.get::<NodeSpec>(id)? {
        Some(node) => node,
        None => {
            let mut node = Resource::new(
                config.name.clone(),
                NodeSpec {
                    folder: None,
                    sdn: None,
                    host_resources: None,
                    address: address.clone(),
                    maintenance: false,
                    witness: config.witness,
                    roles: None,
                    gpu: None,
                },
            );
            node.id = id;
            if let Some(zone) = zone {
                node.labels.insert(ZONE_LABEL.into(), zone.to_string());
            }
            match cluster.create(&node).await {
                Ok(_) => return Ok(()),
                // 합류를 받은 노드가 이 노드의 Node 리소스를 먼저 만들었는데 이 노드의 저장소가 아직 그것을 적용하지
                // 못했다(막 합류해 로그를 따라잡는 중). 따라잡은 뒤 그 기록을 맞춘다.
                Err(ClusterError::Rejected(Rejection::AlreadyExists { id: taken, .. }))
                    if taken == id =>
                {
                    cluster.read_index(JOIN_RECORD_WAIT).await.context(
                        "this node's record exists in the cluster but this node cannot catch up to it",
                    )?;
                    let node = cluster
                        .get::<NodeSpec>(id)?
                        .context("this node's record vanished while catching up to it")?;
                    // 같은 id라도 다른 이름의 기록은 이 노드의 것이 아니다.
                    if node.name != config.name {
                        anyhow::bail!(
                            "node id {id} is recorded as node {:?}, not {:?}",
                            node.name,
                            config.name
                        );
                    }
                    node
                }
                Err(e) => return Err(e.into()),
            }
        }
    };
    if node.spec.address != address
        || zone.is_some_and(|z| node.labels.get(ZONE_LABEL).map(String::as_str) != Some(z))
    {
        let mut labels = node.labels;
        if let Some(zone) = zone {
            labels.insert(ZONE_LABEL.into(), zone.to_string());
        }
        let spec = NodeSpec {
            address,
            ..node.spec
        };
        cluster.update_spec(id, None, labels, &spec).await?;
    }
    Ok(())
}

/// 이 노드의 Node 리소스를 만들거나 주소를 맞추고, 온라인 상태와 용량, 브리지, 아키텍처, HA 펜싱,
/// underlay, 방화벽 여부, 버전, 업데이트 확인 여부를 기록한다.
pub async fn register_node(cluster: &Cluster, config: &Config, host: &Host) -> anyhow::Result<()> {
    let underlay = config.underlay().await;
    record_node(cluster, config, host, underlay).await
}

/// 이 노드에 설정한 HA 값(`configured`, [`Config::node_ha`])이 기록된 값(`stored`)보다 크다: 리더가 등록 전까지
/// 기록된 값으로 일찍 복구할 수 있다. 펜싱을 새로 켰거나 `recover_after`(watchdog 포함)·`fence_after` 가운데
/// 하나라도 커졌으면 true다. 펜싱을 껐거나 같거나 작아졌으면 false다.
pub fn ha_raised(stored: Option<&NodeHa>, configured: Option<&NodeHa>) -> bool {
    let Some(configured) = configured else {
        return false;
    };
    let Some(stored) = stored else {
        return true;
    };
    configured.recover_after_secs > stored.recover_after_secs
        || configured.fence_after_secs.unwrap_or(0) > stored.fence_after_secs.unwrap_or(0)
}

/// 키운 HA 값(`status.ha`)만 먼저 기록하고 `guard`의 붙들기([`HaGuard::hold_until_recorded`])를 푼다. 전체 등록
/// ([`register_node`])은 이름 풀기·브리지 읽기로 오래 걸릴 수 있고, 그동안 `arm`하지 못하면 이전 프로세스가 켜 둔
/// watchdog을 아무도 쓰다듬지 않아 호스트가 재시작된다. 그래서 `status.ha` 하나만 짧게(시도마다
/// [`HA_RECORD_TIMEOUT`], [`HA_RECORD_RETRY`]마다) 쓸 때까지 다시 한다.
pub async fn record_raised_ha(cluster: &Cluster, config: &Config, guard: &HaGuard) {
    let ha = config.node_ha();
    loop {
        let write = update_node_status(cluster, |status| {
            if status.ha == ha {
                return false;
            }
            status.ha = ha;
            true
        });
        match tokio::time::timeout(HA_RECORD_TIMEOUT, write).await {
            Ok(Ok(())) => break,
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "cannot record the longer HA timings; will retry")
            }
            Err(_) => tracing::warn!("recording the longer HA timings timed out; will retry"),
        }
        tokio::time::sleep(HA_RECORD_RETRY).await;
    }
    guard.recorded();
}

/// `register_node`의 기록. `underlay`는 정한 underlay다(None이면 풀지 못한 것).
async fn record_node(
    cluster: &Cluster,
    config: &Config,
    host: &Host,
    underlay: Option<IpAddr>,
) -> anyhow::Result<()> {
    ensure_node(cluster, config).await?;
    end_shutdown_maintenance(cluster).await?;
    let bridges = host.bridges().await;
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
    let memory_mib = crate::host::memory_mib();
    // 다른 노드가 모두 `cpu-models`를 알 때만 CPU 탐침 결과를 쓴다(계획 63 §12).
    let cpu_ready = crate::cpu::cpu_models_ready(cluster, &config.name);
    // 해시보다 카탈로그를 먼저 만든다(검사기와 같은 차례) — 리더가 그 사이에 기준을 셈하면 이 노드가 빠져 기준이
    // 올랐다 내려온다(리뷰 1 I1).
    // 올리지 못하면 새 해시를 쓰지 않고 앞 것을 둔다(리뷰 2 #2). 검사 회차가 다시 올리고 쓴다.
    let published = match &host.cpu {
        Some(crate::cpu::Probed::Ok { catalog, cpu }) if cpu_ready => {
            crate::cpu::publish(cluster, &cpu.catalog, catalog).await
        }
        _ => true,
    };
    // NUMA 토폴로지(계획 64)도 모든 노드가 `numa`를 알 때만 쓴다. 아니면 이미 적힌 것을 지우지 않는다.
    let numa_ready = host.topology.is_some() && crate::topology::numa_ready(cluster, &config.name);
    // tc 속도 제한(계획 67)은 모든 노드가 `sdn-services`를 알 때만 쓴다. 아니면 이미 적힌 것을 지우지 않는다.
    let qos_ready = crate::sdn::services_ready(cluster, &config.name);
    let file_restore =
        crate::file_restore::node_value(cluster, &config.name, host.file_restore.as_deref());
    // 게스트 도구 ISO(계획 96 §4.1): 판·SHA-256을 알린다(마이그레이션 받는 쪽 확인·웹).
    let guest_tools = crate::guest_tools::find(&config.guest_tools_dir()).map(|t| t.info);
    update_node_status(cluster, |status| {
        let previous = status.cpu.take();
        let stored = status.topology.take();
        // 저장소 닿음(계획 68)은 그 보고 루프가 고친다. 다시 등록할 때 지우지 않는다.
        let stores = std::mem::take(&mut status.backup_stores);
        // 잠금 모드 결과(계획 104)는 검사 루프가 바뀔 때만 쓴다. 다시 등록할 때 지우지 않는다.
        let lockdown = status.lockdown.take();
        // 보안 사실(계획 104 §3)도 검사 루프가 쓴다.
        let security = status.security.take();
        // TPM quote(계획 105)는 attest 루프가 새 challenge에만 쓴다.
        let attestation = status.attestation.take();
        // 실행 파일 감시(계획 170)는 검사 루프가 쓴다. "처음 본 때"를 이어 가므로 지우지 않는다.
        let exec_watch = status.exec_watch.take();
        // 쓰는 CA(계획 171)는 `CertKeeper`가 바뀔 때만 쓴다.
        let ca = status.ca.take();
        // 내장 DHCP 상태(계획 107 §5.3)는 DHCP 에이전트가 바뀔 때만 쓴다.
        let dhcp = status.dhcp.take();
        // 감사 사슬 닻(계획 127-1)은 닻 루프가 쓴다. 켤 때 자기 로그를 지난 닻과 견주므로 지우지 않는다.
        let audit = status.audit.take();
        // 구성 요소 판(계획 143-5)은 등록 작업이 따로 잰다. 지우지 않는다.
        let components = std::mem::take(&mut status.components);
        // OVN 인증서(계획 173)는 `CertKeeper`가 바뀔 때만 쓴다. 지우면 다른 노드가 믿음을 거둔다.
        let ovn_pins = std::mem::take(&mut status.ovn_pins);
        // SDN 상태는 에이전트가 다시 읽는다. OVN TLS 단계만 이어 둔다: 없으면 다른 노드가 이 노드를 기다리지 않고 옛것을 버린다.
        let sdn = status.sdn.take().and_then(|s| {
            let ovn_tls = Some(s.ovn_tls?);
            Some(orbivisor_types::sdn::NodeSdn {
                ovn_tls,
                ..Default::default()
            })
        });
        *status = NodeStatus {
            ovn_pins,
            crypto: None,
            lockdown,
            security,
            attestation,
            boot_id: crate::host::boot_id(),
            exec_watch,
            ca,
            // 드라이버가 살핀 기밀 컴퓨팅 능력(계획 106 §3). x86_64 KVM 노드가 아니면(위트니스 포함) 없다.
            confidential: host.confidential.clone(),
            containers: host.containers.clone(),
            shares: host.shares.clone(),
            ft: host.ft.clone(),
            dhcp,
            audit,
            backup_stores: stores,
            // 파일 복원 도우미(계획 69): 검사한 이미지와 지금 세션 수(검사 전이면 None — 알림 루프가 검사 뒤 쓴다).
            file_restore: file_restore.clone(),
            sdn,
            qos: if qos_ready { host.qos } else { status.qos },
            // 시작할 때 열어 본 vhost-net(계획 139-1). 위트니스는 VM을 돌리지 않는다.
            vhost_net: host.vhost_net && !config.witness,
            topology: match &host.topology {
                Some(t) if numa_ready => Some(crate::topology::keep_time(stored.as_ref(), t)),
                _ => stored,
            },
            // 탐침 결과(실패면 앞 카탈로그에 오류만). 쓰지 못하면 이미 적힌 것을 지우지 않는다.
            cpu: match &host.cpu {
                Some(probed) if cpu_ready && published => Some(probed.node_cpu(previous.as_ref())),
                _ => previous,
            },
            online: true,
            cpus,
            memory_mib,
            memory_installed_mib: crate::host::memory_installed_mib(),
            memory_kdump_mib: crate::host::memory_kdump_mib(),
            ceph_key_gen: None,
            hypervisor: host.hypervisor_name(),
            // 브리지 목록을 얻지 못하면 기록된 목록을 그대로 둔다.
            bridges: bridges.clone().unwrap_or_else(|| status.bridges.clone()),
            arch: Some(host.profile.arch),
            // 풀 상태는 풀 새로 고침이 쓴다. 이미 적힌 것을 지우지 않는다.
            pools: std::mem::take(&mut status.pools),
            san: status.san.take(),
            // 펜싱이 꺼져 있으면 None이라 리더가 이 노드의 HA VM을 옮기지 않는다.
            ha: config.node_ha(),
            // 실제 프로필과 링크 수로 고른 것인지(계획 117 §c — 장애 미리보기가 프로필을 바꿔 셀 때)
            ha_profile: if config.witness {
                None
            } else {
                config.ha.node_profile()
            },
            // 리스 끊김 셈과 불안정 표시(계획 117 §b)는 리더가 쓴다. 지우지 않는다.
            lease_losses: std::mem::take(&mut status.lease_losses),
            unstable: status.unstable.take(),
            // 이름을 풀지 못하면(설정·IP 리터럴이 아님) 기록된 값을 지킨다(잠깐 DNS가 안 된다고
            // VXLAN 네트워크를 잃지 않게).
            underlay: underlay.or(status.underlay),
            firewall: host.firewall.is_some(),
            version: Some(BUILD.to_string()),
            // 업데이트 확인이 쓴 결과는 지우지 않는다. 꺼진 노드는 None이다(다시 확인을 받지 않는다).
            updates: config
                .reports_updates()
                .then(|| status.updates.take().unwrap_or_default()),
            // OS 보안 패치(계획 199)는 그 확인이 쓴다. 지우지 않는다.
            os_patches: status.os_patches.take(),
            features: node_features(config),
            cluster_addresses: announced_links(config),
            // 다시 시작했으니 지난 호스트 종료 표시는 지운다(얼린 노드가 풀린다).
            shutdown: None,
            // 이웃 확인 결과는 `FenceWatch`가 쓴다. 지우지 않는다.
            fence_check: status.fence_check.take(),
            // 인터페이스와 HA 검사 결과는 노드의 검사기가 쓴다. 지우지 않는다.
            interfaces: std::mem::take(&mut status.interfaces),
            checks: std::mem::take(&mut status.checks),
            hotplug: Some(host.hotplug),
            // 드라이버가 살핀 TPM·Secure Boot 능력(계획 59). 위트니스는 없다.
            firmware_caps: Some(host.firmware_caps),
            known_ports: Default::default(),
            // 하드웨어 요약(계획 82)은 하드웨어 수집기가 쓴다. 지우지 않는다(값이 같으면 다시 쓰지 않는다).
            hardware: status.hardware.take(),
            // 흐름 수집기 상태(계획 89-3)는 수집기가 쓴다. 지우지 않는다.
            flows: status.flows.take(),
            // 전력 요약(계획 93-1)은 하드웨어 수집기가 쓴다. 지우지 않는다.
            power: status.power.take(),
            gpus: None,
            guest_tools: guest_tools.clone(),
            qemu_isolation: host.qemu_isolation(),
            // 계획 118: 다시 켜졌는지(클러스터 업그레이드)와 데이터 형식 번호
            started_at: Some(process_started_at()),
            data_format: Some(crate::data_format::DATA_FORMAT),
            components,
            // 노드가 재부팅됐으면 장치가 없다. 암호화 에이전트가 맞춘 뒤 다시 쓴다.
            wire: None,
            mirrors: Vec::new(),
            bgp: Vec::new(),
            evpn: None,
            usb: Vec::new(),
        };
        true
    })
    .await
}

/// 지난 호스트 종료 때 정책(`migrate`)이 켠 유지보수를 끈다. 관리자가 켠 유지보수(표시의 `maintenance`가
/// false)는 그대로 둔다. 표시는 등록이 지운다.
async fn end_shutdown_maintenance(cluster: &Cluster) -> anyhow::Result<()> {
    let NodeId(id) = cluster.id();
    loop {
        let Some(node) = cluster.get::<NodeSpec>(id)? else {
            return Ok(());
        };
        if !node.spec.maintenance || !node.status.shutdown.is_some_and(|s| s.maintenance) {
            return Ok(());
        }
        tracing::info!("ending the maintenance the last host shutdown turned on");
        let spec = NodeSpec {
            maintenance: false,
            ..node.spec
        };
        match cluster
            .update_spec(id, Some(node.revision), node.labels, &spec)
            .await
        {
            Ok(_) => return Ok(()),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.into()),
        }
    }
}

/// 호스트 종료 표시를 쓴다(과반수가 없으면 쓰기 제한 시간 뒤 실패).
pub async fn mark_shutdown(cluster: &Cluster, shutdown: NodeShutdown) -> anyhow::Result<()> {
    update_node_status(cluster, |status| {
        status.shutdown = Some(shutdown);
        true
    })
    .await
}

/// 이 빌드가 아는 기능([`FEATURES`]). 위트니스도 적는다(새 기능의 API는 모든 노드를 본다). `orbivisor-layout`은 이
/// 노드의 배치가 맞을 때만이다([`crate::layout::aligned`] — 다른 노드가 새 이름으로 적은 경로를 이 노드가 열 수 있음).
fn features() -> Vec<String> {
    feature_list(crate::layout::aligned(Path::new("/")))
}

fn feature_list(layout_aligned: bool) -> Vec<String> {
    let mut list: Vec<String> = FEATURES
        .iter()
        .filter(|f| layout_aligned || **f != orbivisor_types::node::ORBIVISOR_LAYOUT)
        .map(|f| f.to_string())
        .collect();
    // 내장 DHCP(계획 107 §5.3)는 AF_PACKET이 있는 Linux 노드만 — 스케줄러가 내장 DHCP NIC가 있는 VM을 이 노드에만 놓는다.
    if cfg!(target_os = "linux") {
        list.push(orbivisor_types::node::KERNEL_DHCP.to_string());
    }
    list
}

/// 이 노드가 알릴 기능: 빌드의 기능과, 포트 80 HTTP-01 리스너를 켰으면 `http01`(계획 73 §11.3 — 노드 설정이다)
fn node_features(config: &Config) -> Vec<String> {
    let mut f = features();
    if config.api.http_listen.is_some() && !config.witness {
        f.push(orbivisor_types::node::HTTP01.to_string());
    }
    f
}

/// 알릴 클러스터 링크: 설정의 링크 가운데 호스트가 지금 노드 인증서의 이름에 있는 것. 다시 서명하지 못해 이름이
/// 빠진 링크로는 다른 노드가 TLS로 닿지 못하므로 알리지 않고 경고한다(빠진 링크가 바뀔 때만, `refresh_features`가
/// 주기적으로 부른다). 인증서를 읽지 못하면 모두 알린다.
pub(crate) fn announced_links(config: &Config) -> Vec<String> {
    let links = config.cluster_links();
    let names = match NodeTls::load(&pki_dir(config)) {
        Ok(Some(tls)) => cert_names(&tls.cert_pem).ok(),
        _ => None,
    };
    let Some(names) = names else {
        return links;
    };
    let (named, missing): (Vec<_>, Vec<_>) = config
        .cluster_hosts()
        .into_iter()
        .zip(links)
        .partition(|(host, _)| names.iter().any(|n| same_host(n, host)));
    let missing: Vec<_> = missing.into_iter().map(|(_, link)| link).collect();
    if newly_missing(&MISSING_LINKS, &missing) {
        tracing::warn!(
            ?missing,
            "the node certificate does not name these cluster links; not announcing them"
        );
    }
    named.into_iter().map(|(_, link)| link).collect()
}

/// 마지막으로 본 알리지 않는 링크([`announced_links`])
static MISSING_LINKS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// 알리지 않는 링크 `missing`이 있고 `last`(지난번에 본 것)와 다르면 true다. `last`를 `missing`으로 바꾼다.
fn newly_missing(last: &Mutex<Vec<String>>, missing: &[String]) -> bool {
    let mut last = last.lock().unwrap();
    let changed = *last != missing;
    if changed {
        *last = missing.to_vec();
    }
    changed && !missing.is_empty()
}

/// 위트니스의 Node 리소스를 만들거나 주소를 맞추고, 온라인 상태와 아키텍처만 기록한다. VM을 돌리지
/// 않으므로 용량·하이퍼바이저·브리지·풀은 비운다.
pub async fn register_witness(cluster: &Cluster, config: &Config) -> anyhow::Result<()> {
    ensure_node(cluster, config).await?;
    update_node_status(cluster, |status| {
        *status = NodeStatus {
            online: true,
            arch: Some(Arch::native()),
            version: Some(BUILD.to_string()),
            started_at: Some(process_started_at()),
            data_format: Some(crate::data_format::DATA_FORMAT),
            features: features(),
            cluster_addresses: announced_links(config),
            ..NodeStatus::default()
        };
        true
    })
    .await
}

/// 기록된 이 노드의 status에 등록한 칸이 없으면(`cpus` 0 — 등록은 늘 1 이상을 쓴다) 다시 등록한다. 합류 직후 이 노드의
/// 복제본이 Node 리소스를 아직(또는 잠깐) 보지 못하면 [`update_node_status`]가 쓰지 않고 끝나 hypervisor·underlay·기능이
/// 빈 채로 남는다(실험실 92-6: 다시 합류한 노드의 chassis를 자동 관리자가 "no underlay"로 건너뜀). 등록했으면 true
pub async fn register_node_if_lost(
    cluster: &Cluster,
    config: &Config,
    host: &Host,
) -> anyhow::Result<bool> {
    let NodeId(id) = cluster.id();
    match cluster.get::<NodeSpec>(id)? {
        Some(node) if node.status.cpus == 0 => {
            tracing::info!(
                "this node's registration is missing from its status; registering again"
            );
            register_node(cluster, config, host).await?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// 브리지가 바뀌었으면(관리자가 만들거나 지움) 기록한다. 바뀌지 않았거나 목록을 얻지 못하면
/// 쓰지 않는다.
pub async fn refresh_bridges(cluster: &Cluster, host: &Host) -> anyhow::Result<()> {
    let Some(bridges) = host.bridges().await else {
        return Ok(());
    };
    update_node_status(cluster, |status| {
        if status.bridges == bridges {
            return false;
        }
        tracing::info!(?bridges, "bridges changed");
        status.bridges = bridges.clone();
        true
    })
    .await
}

/// 기능 표시와 클러스터 링크가 이 빌드의 목록·설정과 다르면 고쳐 쓴다. 롤링 업그레이드 중 옛 버전 리더가 이
/// 노드의 status를 다시 쓰면(모르는 `features`·`cluster_addresses`를 빼고) 지워지므로 주기적으로 되살린다. 같으면
/// 쓰지 않는다.
pub async fn refresh_features(cluster: &Cluster, config: &Config) -> anyhow::Result<()> {
    let features = node_features(config);
    let links = announced_links(config);
    update_node_status(cluster, |status| {
        if status.features == features && status.cluster_addresses == links {
            return false;
        }
        tracing::info!(?features, ?links, "restoring the recorded features");
        status.features = features.clone();
        status.cluster_addresses = links.clone();
        true
    })
    .await
}

/// 정상 종료할 때 오프라인으로 표시한다. 실패해도 종료는 계속한다.
pub async fn mark_offline(cluster: &Cluster) {
    let result = update_node_status(cluster, |status| {
        status.online = false;
        true
    })
    .await;
    if let Err(e) = result {
        tracing::warn!(error = %e, "cannot mark node offline");
    }
}

/// 이 노드의 status를 `change`로 고쳐 쓴다(`false`면 쓰지 않는다). status의 다른 필드는 다른
/// 작업(풀 새로 고침)도 쓰므로 revision을 확인하며 쓰고, 그 사이 누가 썼으면 다시 읽어 다시 고친다.
pub(crate) async fn update_node_status(
    cluster: &Cluster,
    mut change: impl FnMut(&mut NodeStatus) -> bool,
) -> anyhow::Result<()> {
    let NodeId(id) = cluster.id();
    loop {
        let Some(node) = cluster.get::<NodeSpec>(id)? else {
            return Ok(());
        };
        let mut status = node.status;
        if !change(&mut status) {
            return Ok(());
        }
        match cluster
            .update_status_checked::<NodeSpec>(id, node.revision, &status)
            .await
        {
            Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => return Ok(()),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.into()),
        }
    }
}

/// 이 프로세스가 처음 등록한 때(유닉스 ms, 계획 118 `NodeStatus.started_at`). 같은 프로세스가 다시 등록해도 같다.
pub(crate) fn process_started_at() -> u64 {
    static STARTED: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *STARTED.get_or_init(orbivisor_types::task::now_ms)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;

    /// 기능 목록의 기대값: `orbivisor-layout`은 시험 호스트의 배치가 맞을 때만이다([`crate::layout::aligned`]). Linux 시험
    /// 호스트는 끝에 `kernel-dhcp`(계획 107)가 붙는다.
    fn on_this_host(list: &[&str]) -> Vec<String> {
        let aligned = crate::layout::aligned(Path::new("/"));
        let mut out: Vec<String> = list
            .iter()
            .filter(|f| aligned || **f != "orbivisor-layout")
            .map(|f| f.to_string())
            .collect();
        if cfg!(target_os = "linux") {
            out.push("kernel-dhcp".into());
        }
        out
    }

    #[test]
    fn the_layout_feature_follows_the_node_layout() {
        assert!(feature_list(true).iter().any(|f| f == "orbivisor-layout"));
        assert!(!feature_list(false).iter().any(|f| f == "orbivisor-layout"));
        let linux = usize::from(cfg!(target_os = "linux"));
        assert_eq!(feature_list(false).len() + 1, FEATURES.len() + linux);
    }

    /// 계획 107 §5.3: 내장 DHCP(`kernel-dhcp`)는 Linux 노드만 알린다(`FEATURES`에는 없다).
    #[test]
    fn kernel_dhcp_is_announced_on_linux_only() {
        let has = feature_list(true).iter().any(|f| f == "kernel-dhcp");
        assert_eq!(has, cfg!(target_os = "linux"));
        assert!(!FEATURES.contains(&"kernel-dhcp"));
    }
    use async_trait::async_trait;
    use openraft::ServerState;
    use orbivisor_cluster::memnet::MemRouter;
    use orbivisor_cluster::types::OrbNode;
    use orbivisor_cluster::{ClusterConfig, Typed};
    use orbivisor_driver::{DriverError, Firewall, HostNet, Overlay, OverlayChanges, Tap};
    use orbivisor_types::node::{
        BridgeInfo, Fencing, NodeHa, NodeHotplug, NodeUpdates, PoolState, ShutdownAction,
    };

    use crate::config::FencingSetting;

    /// 정해 둔 브리지를 돌려준다. `None`이면 `ip`가 실패한 것처럼 오류를 낸다.
    #[derive(Debug)]
    struct FakeNet(Option<Vec<BridgeInfo>>);

    #[async_trait]
    impl HostNet for FakeNet {
        async fn bridges(&self) -> Result<Vec<BridgeInfo>, DriverError> {
            self.0.clone().ok_or(DriverError::ToolFailed {
                tool: "ip",
                stderr: "boom".into(),
            })
        }
        async fn create_tap(&self, _: &Tap) -> Result<(), DriverError> {
            unimplemented!()
        }
        async fn delete_vm_taps(&self, _: Uuid) -> Result<(), DriverError> {
            unimplemented!()
        }
        async fn delete_tap(&self, _: &str) -> Result<(), DriverError> {
            unimplemented!()
        }
        async fn sync_overlays(
            &self,
            _: &str,
            _: &[Overlay],
        ) -> Result<OverlayChanges, DriverError> {
            unimplemented!()
        }
    }

    #[derive(Debug)]
    struct FakeFirewall;

    #[async_trait]
    impl Firewall for FakeFirewall {
        async fn apply(&self, _: &str) -> Result<(), DriverError> {
            Ok(())
        }
    }

    /// 계획 92 §4.2: 첫 노드가 OVN을 돌릴 수 없는 까닭(꾸러미를 보지 않음)
    #[test]
    fn sdn_init_blockers() {
        let ip = Some(IpAddr::from([10, 0, 0, 1]));
        let pk = vec!["ovn-central".to_string()];
        let other = Distro::Other("arch".into());
        let unknown = Distro::Other(String::new());
        type Case<'a> = (
            &'a str,
            &'a Distro,
            Option<IpAddr>,
            &'a [String],
            Option<&'a str>,
        );
        let cases: [Case; 8] = [
            ("linux", &Distro::Debian, ip, &pk, None),
            ("linux", &Distro::Rhel, ip, &pk, None),
            ("macos", &Distro::Debian, ip, &pk, Some("runs macOS")),
            ("freebsd", &Distro::Debian, ip, &pk, Some("runs freebsd")),
            ("linux", &other, ip, &pk, Some("runs arch")),
            ("linux", &unknown, ip, &pk, Some("an unknown distribution")),
            ("linux", &Distro::Debian, None, &pk, Some("no underlay")),
            (
                "linux",
                &Distro::Rhel,
                ip,
                &[],
                Some("central_packages is empty"),
            ),
        ];
        for (os, distro, underlay, packages, want) in cases {
            let got = sdn_init_blocker(os, distro, underlay, packages);
            match want {
                None => assert_eq!(got, None, "{os} {distro:?}"),
                Some(w) => assert!(
                    got.as_deref().is_some_and(|g| g.contains(w)),
                    "{os} {distro:?} {underlay:?}: {got:?}"
                ),
            }
        }
    }

    /// 계획 92 §4.2: SDN을 켠 새 클러스터는 자동 관리 SDN(잠금·표지·첫 노드)을 같은 차례에 만들고, 끈 클러스터는 계획 92
    /// 전과 같다(SDN 없음).
    #[tokio::test]
    async fn new_cluster_with_and_without_sdn() {
        use orbivisor_types::sdn::{SDN_NAME, SdnAuto, SdnPhase, SdnSpec};
        let ca = ClusterCa::generate("c").unwrap();
        for sdn in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (cluster, id) = single_node(dir.path()).await;
            let config = test_config();
            let mut host = Host::from_config(&config, "t").unwrap();
            host.net = None;
            write_new_cluster(&cluster, &config, &host, "c", &ca, sdn, false, None)
                .await
                .unwrap();
            let info = cluster.list::<ClusterSpec>().unwrap().1.remove(0);
            // OVN 인증서는 노드끼리 고정한다(계획 173).
            assert!(info.spec.ovn_ca.is_none());
            let found = cluster.get_by_name::<SdnSpec>(SDN_NAME).unwrap();
            if !sdn {
                assert!(found.is_none());
                cluster.shutdown().await.unwrap();
                continue;
            }
            let found = found.unwrap();
            assert!(found.spec.lockdown);
            assert_eq!(found.spec.auto, Some(SdnAuto::default()));
            assert_eq!(found.status.phase, SdnPhase::Bootstrapping);
            assert_eq!(found.status.init_node, Some(id.0));
            assert!(found.status.auto.unwrap().created_with_cluster);
            cluster.shutdown().await.unwrap();
        }
    }

    /// 소켓 요청에 칸이 없으면(옛 CLI·시험·devserver) 응답에 `sdn`이 없고 SDN을 만들지 않는다. `Some(false)`는 까닭 없이 끔.
    #[tokio::test]
    async fn init_without_the_sdn_field_keeps_sdn_off() {
        use orbivisor_types::sdn::{SDN_NAME, SdnSpec};
        let ca = ClusterCa::generate("c").unwrap();
        for (asked, want) in [
            (None, None),
            (
                Some(false),
                Some(InitSdn {
                    on: false,
                    reason: None,
                }),
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (cluster, _) = single_node(dir.path()).await;
            let config = test_config();
            let mut host = Host::from_config(&config, "t").unwrap();
            host.net = None;
            let (_, _, sdn) =
                create_cluster(&cluster, &config, &host, "c", &ca, asked, false, None)
                    .await
                    .unwrap();
            assert_eq!(sdn, want);
            assert!(cluster.get_by_name::<SdnSpec>(SDN_NAME).unwrap().is_none());
            cluster.shutdown().await.unwrap();
        }
        assert_eq!(
            serde_json::to_value(InitSdn {
                on: false,
                reason: Some("why".into())
            })
            .unwrap(),
            serde_json::json!({ "on": false, "reason": "why" })
        );
    }

    #[test]
    fn node_id_is_created_once() {
        let dir = tempfile::tempdir().unwrap();
        let id = node_id(dir.path()).unwrap();
        assert_eq!(node_id(dir.path()).unwrap(), id);
        std::fs::write(dir.path().join(NODE_ID_FILE), "garbage").unwrap();
        assert!(node_id(dir.path()).is_err());
    }

    /// 멤버가 이 노드 하나인 클러스터. 리더가 될 때까지 기다린다.
    pub(crate) async fn single_node(dir: &Path) -> (Cluster, NodeId) {
        let router = MemRouter::default();
        let id = NodeId(Uuid::now_v7());
        let cluster = Cluster::open(ClusterConfig::new(id, dir), router.network(id))
            .await
            .unwrap();
        router.register(id, &cluster);
        let members = BTreeMap::from([(id, OrbNode::single(id.to_string()))]);
        cluster.initialize(members).await.unwrap();
        cluster
            .raft()
            .unwrap()
            .wait(Some(Duration::from_secs(10)))
            .metrics(|m| m.state == ServerState::Leader, "leader")
            .await
            .unwrap();
        (cluster, id)
    }

    /// address는 IP 리터럴이다(등록이 이름을 풀지 않게).
    pub(crate) fn test_config() -> Config {
        toml::from_str(
            "name = \"n\"\naddress = \"10.0.0.1\"\n[hypervisor]\naccel = \"tcg\"\nsystemd_scope = false",
        )
        .unwrap()
    }

    #[tokio::test]
    async fn registration_records_the_host_architecture() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let config = test_config();
        // 컴파일된 아키텍처가 아니라 HostProfile의 것을 기록한다.
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        for arch in [Arch::X86_64, Arch::Aarch64] {
            host.profile.arch = arch;
            register_node(&cluster, &config, &host).await.unwrap();
            let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
            assert_eq!(node.status.arch, Some(arch));
        }
        cluster.shutdown().await.unwrap();
    }

    /// 등록 칸이 빠진 status(합류 직후 쓰지 못함)는 다시 등록하고, 등록된 status는 건드리지 않는다.
    #[tokio::test]
    async fn a_lost_registration_is_registered_again() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let config = test_config();
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        ensure_node(&cluster, &config).await.unwrap();
        assert!(
            register_node_if_lost(&cluster, &config, &host)
                .await
                .unwrap()
        );
        let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        assert!(node.status.cpus > 0);
        assert!(!node.status.features.is_empty());
        assert!(
            !register_node_if_lost(&cluster, &config, &host)
                .await
                .unwrap()
        );
        assert_eq!(
            cluster.get::<NodeSpec>(id.0).unwrap().unwrap().revision,
            node.revision
        );
        cluster.shutdown().await.unwrap();
    }

    /// 합류를 받은 리더가 만든 Node 리소스를 이 노드의 저장소가 아직 적용하지 못했어도 등록이 성공한다(만들기가
    /// `already exists`로 거부되면 따라잡아 주소를 맞춘다). 이름이 다른 노드의 기록이면 거부한다.
    #[tokio::test]
    async fn registration_waits_for_the_record_the_leader_made_at_join() {
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let router = MemRouter::default();
        let leader = {
            let id = NodeId(Uuid::now_v7());
            let c = Cluster::open(ClusterConfig::new(id, dirs[0].path()), router.network(id))
                .await
                .unwrap();
            router.register(id, &c);
            c.initialize(BTreeMap::from([(id, OrbNode::single(id.to_string()))]))
                .await
                .unwrap();
            c.raft()
                .unwrap()
                .wait(Some(Duration::from_secs(10)))
                .metrics(|m| m.state == ServerState::Leader, "leader")
                .await
                .unwrap();
            c
        };
        let id = NodeId(Uuid::now_v7());
        let joined = Cluster::open(ClusterConfig::new(id, dirs[1].path()), router.network(id))
            .await
            .unwrap()
            .with_forwarder(router.forwarder(id));
        router.register(id, &joined);
        leader
            .add_learner(id, OrbNode::single(id.to_string()))
            .await
            .unwrap();
        let config = test_config();
        let mut node = Resource::new(
            "other".to_string(),
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "10.0.0.9".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        node.id = id.0;
        // 이 노드의 복제가 멈춘 사이 리더가 합류 처리로 이 노드의 Node 리소스를 만든다(주소는 아직 옛 값). 복제는
        // 등록이 만들기를 거부당한 뒤에 되살린다.
        let register = async |node: &Typed<NodeSpec>| {
            router.block_raft(id);
            leader.create(node).await.unwrap();
            assert!(joined.get::<NodeSpec>(id.0).unwrap().is_none());
            let heal = {
                let router = router.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    router.heal(id);
                })
            };
            let result = ensure_node(&joined, &config).await;
            heal.await.unwrap();
            result
        };
        // 같은 id에 이름이 다른 기록은 이 노드의 것이 아니다.
        let err = register(&node).await.unwrap_err();
        assert!(err.to_string().contains("other"), "{err:#}");
        leader.delete::<NodeSpec>(id.0, None).await.unwrap();
        joined.read_index(Duration::from_secs(10)).await.unwrap();
        assert!(joined.get::<NodeSpec>(id.0).unwrap().is_none());

        node.name = config.name.clone();
        register(&node).await.unwrap();
        let stored = joined.get::<NodeSpec>(id.0).unwrap().unwrap();
        assert_eq!(stored.spec.address, config.api_address());
        joined.shutdown().await.unwrap();
        leader.shutdown().await.unwrap();
    }

    /// 설정의 클러스터 링크(없으면 `address` 하나)를 기록하고, 설정을 바꿔 다시 등록하면 그 값으로 바꾼다.
    #[tokio::test]
    async fn registration_records_the_cluster_links() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let mut config = test_config();
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        let links = || {
            let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
            node.status.cluster_addresses
        };
        register_node(&cluster, &config, &host).await.unwrap();
        assert_eq!(links(), ["10.0.0.1:8007"]);
        config.cluster_addresses = vec!["10.1.0.1".into(), "10.0.0.1".into()];
        register_node(&cluster, &config, &host).await.unwrap();
        assert_eq!(links(), ["10.1.0.1:8007", "10.0.0.1:8007"]);
        cluster.shutdown().await.unwrap();
    }

    /// 노드 인증서에 이름이 없는 링크(다시 서명 실패)는 알리지 않는다. 이름은 값으로 비교한다.
    #[tokio::test]
    async fn registration_announces_only_links_named_in_the_certificate() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let mut config = test_config();
        config.data_dir = dir.path().join("data");
        config.cluster_addresses = vec!["fd00::1".into(), "10.1.0.1".into(), "10.0.0.1".into()];
        let ca = ClusterCa::generate("t").unwrap();
        let (key_pem, csr) = orbivisor_peer::pki::node_key_and_csr().unwrap();
        let names = ["10.0.0.1".to_string(), "fd00:0::1".into()];
        NodeTls {
            ca_pem: ca.cert_pem.clone(),
            cert_pem: ca.sign_node(&csr, id.0, &names).unwrap(),
            key_pem,
        }
        .save(&pki_dir(&config))
        .unwrap();
        assert_eq!(
            announced_links(&config),
            ["[fd00::1]:8007", "10.0.0.1:8007"]
        );

        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        register_node(&cluster, &config, &host).await.unwrap();
        let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        assert_eq!(
            node.status.cluster_addresses,
            ["[fd00::1]:8007", "10.0.0.1:8007"]
        );
        cluster.shutdown().await.unwrap();
    }

    /// 알리지 않는 링크의 경고는 그 집합이 바뀔 때만 한다(같은 것을 주기적으로 되풀이하지 않음).
    #[test]
    fn missing_links_are_warned_only_when_they_change() {
        let last = Mutex::new(Vec::new());
        let a = ["10.1.0.1:8007".to_string()];
        let ab = ["10.1.0.1:8007".to_string(), "10.2.0.1:8007".into()];
        assert!(!newly_missing(&last, &[]));
        assert!(newly_missing(&last, &a));
        assert!(!newly_missing(&last, &a));
        assert!(newly_missing(&last, &ab));
        assert!(!newly_missing(&last, &ab));
        assert!(!newly_missing(&last, &[]));
        assert!(newly_missing(&last, &a));
    }

    /// `[ha]`의 펜싱을 기록하고, 설정을 바꿔 다시 등록하면 그 값으로 바꾼다. `off`면 없다.
    #[tokio::test]
    async fn registration_records_the_ha_fencing() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let mut config = test_config();
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        config.ha.fencing = FencingSetting::Process;
        config.ha.fence_after_secs = Some(2);
        register_node(&cluster, &config, &host).await.unwrap();
        let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        assert_eq!(
            node.status.ha,
            Some(NodeHa {
                fencing: Fencing::Process,
                recover_after_secs: 4,
                fence_after_secs: Some(2),
            })
        );
        config.ha.fencing = FencingSetting::Off;
        register_node(&cluster, &config, &host).await.unwrap();
        let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        assert_eq!(node.status.ha, None);
        cluster.shutdown().await.unwrap();
    }

    /// `[network] underlay`를, 없으면 `address`의 IP를 기록한다. 이름을 풀지 못하면(None) 기록된 값을
    /// 그대로 둔다(잠깐 DNS가 안 된다고 VM이 쓰는 VXLAN 장치를 지우지 않게).
    #[tokio::test]
    async fn registration_records_the_underlay() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let mut config = test_config();
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        let underlay = || {
            cluster
                .get::<NodeSpec>(id.0)
                .unwrap()
                .unwrap()
                .status
                .underlay
        };
        // 이름을 풀지 못한 새 노드에는 없다.
        record_node(&cluster, &config, &host, None).await.unwrap();
        assert_eq!(underlay(), None);
        config.network.underlay = Some("10.1.0.5".parse().unwrap());
        register_node(&cluster, &config, &host).await.unwrap();
        assert_eq!(underlay(), Some("10.1.0.5".parse().unwrap()));
        config.network.underlay = None;
        config.address = "fd00::5".into();
        register_node(&cluster, &config, &host).await.unwrap();
        assert_eq!(underlay(), Some("fd00::5".parse().unwrap()));
        record_node(&cluster, &config, &host, None).await.unwrap();
        assert_eq!(underlay(), Some("fd00::5".parse().unwrap()));
        cluster.shutdown().await.unwrap();
    }

    /// 드라이버가 읽은 핫플러그 능력을 기록한다(위트니스는 없다 — 위트니스 시험).
    #[tokio::test]
    async fn registration_records_the_hotplug_capabilities() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let config = test_config();
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        host.hotplug = NodeHotplug {
            cpu: true,
            memory: false,
            memory_prealloc: false,
        };
        register_node(&cluster, &config, &host).await.unwrap();
        let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        assert_eq!(node.status.hotplug, Some(host.hotplug));
        cluster.shutdown().await.unwrap();
    }

    /// 드라이버가 읽은 TPM·Secure Boot 능력을 기록한다(계획 59).
    #[tokio::test]
    async fn registration_records_the_firmware_capabilities() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let config = test_config();
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        host.firmware_caps = orbivisor_types::node::FirmwareCaps {
            tpm: true,
            secure_boot: false,
        };
        register_node(&cluster, &config, &host).await.unwrap();
        let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        assert_eq!(node.status.firmware_caps, Some(host.firmware_caps));
        cluster.shutdown().await.unwrap();
    }

    /// 드라이버가 읽은 기밀 컴퓨팅 능력을 기록한다(계획 106 §3 — `firmware_caps`처럼 노드 값이 이긴다, 없으면 지운다).
    #[tokio::test]
    async fn registration_records_the_confidential_capabilities() {
        use orbivisor_types::cvm::{CvmState, CvmSupport, NodeConfidential};
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let config = test_config();
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        let support = |state| CvmSupport {
            state,
            reason: None,
            slots: Some(509),
            firmware: Some("/fw/snp.fd".into()),
            firmware_sha256: Some("ab".into()),
            qgs: false,
        };
        host.confidential = Some(NodeConfidential {
            sev_snp: support(CvmState::Ready),
            tdx: support(CvmState::Unsupported),
        });
        register_node(&cluster, &config, &host).await.unwrap();
        let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        assert_eq!(node.status.confidential, host.confidential);
        host.confidential = None;
        register_node(&cluster, &config, &host).await.unwrap();
        let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        assert_eq!(node.status.confidential, None);
        cluster.shutdown().await.unwrap();
    }

    /// 등록 전에 읽은 CPU 탐침 결과를 기록한다(계획 63). 실패면 앞 카탈로그를 두고 오류만, 탐침이 없으면 기록된 것을
    /// 지우지 않는다.
    #[tokio::test]
    async fn registration_records_the_cpu_probe() {
        use crate::cpu::Probed;
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let config = test_config();
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        let cpu = || cluster.get::<NodeSpec>(id.0).unwrap().unwrap().status.cpu;
        register_node(&cluster, &config, &host).await.unwrap();
        assert_eq!(cpu(), None);
        let ok = Probed::new(Ok(orbivisor_driver::mock_cpu_probe()), "kvm", 7);
        host.cpu = Some(ok.clone());
        register_node(&cluster, &config, &host).await.unwrap();
        assert_eq!(cpu(), Some(ok.node_cpu(None)));
        // 해시가 가리키는 카탈로그는 해시와 함께 이미 있다(리뷰 1 I1 — 검사기 회차를 기다리지 않는다).
        let hash = ok.node_cpu(None).catalog;
        assert!(
            cluster
                .get_by_name::<orbivisor_types::cpu::CpuCatalogSpec>(&hash)
                .unwrap()
                .is_some()
        );
        host.cpu = Some(Probed::new(
            Err(orbivisor_driver::DriverError::CpuProbe("gone".into())),
            "kvm",
            8,
        ));
        register_node(&cluster, &config, &host).await.unwrap();
        let failed = cpu().unwrap();
        assert_eq!(failed.catalog, ok.node_cpu(None).catalog);
        assert!(failed.error.is_some());
        host.cpu = None;
        register_node(&cluster, &config, &host).await.unwrap();
        assert_eq!(cpu(), Some(failed));
        cluster.shutdown().await.unwrap();
    }

    /// 등록 전에 읽은 NUMA 토폴로지를 기록한다(계획 64). `probed_at`만 다르면 저장된 것을 두고, 탐침이 없으면(macOS)
    /// 기록된 것을 지우지 않는다.
    #[tokio::test]
    async fn registration_records_the_topology() {
        use orbivisor_types::numa::NodeTopology;
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let config = test_config();
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        let topology = || {
            cluster
                .get::<NodeSpec>(id.0)
                .unwrap()
                .unwrap()
                .status
                .topology
        };
        register_node(&cluster, &config, &host).await.unwrap();
        assert_eq!(topology(), None);
        let probed = NodeTopology {
            sockets: 2,
            probed_at: 5,
            ..NodeTopology::default()
        };
        host.topology = Some(probed.clone());
        register_node(&cluster, &config, &host).await.unwrap();
        assert_eq!(topology(), Some(probed.clone()));
        host.topology = Some(NodeTopology {
            probed_at: 9,
            ..probed.clone()
        });
        register_node(&cluster, &config, &host).await.unwrap();
        assert_eq!(topology(), Some(probed.clone()));
        host.topology = None;
        register_node(&cluster, &config, &host).await.unwrap();
        assert_eq!(topology(), Some(probed));
        cluster.shutdown().await.unwrap();
    }

    /// `[node] zone`을 노드 레이블 `zone`으로 적는다. 다른 레이블은 그대로 두고, zone이 없으면 레이블을
    /// 건드리지 않는다(API로 둔 zone).
    #[tokio::test]
    async fn registration_records_the_zone_label() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let mut config = test_config();
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        let labels = || cluster.get::<NodeSpec>(id.0).unwrap().unwrap().labels;
        config.node.zone = Some("rack-a".into());
        register_node(&cluster, &config, &host).await.unwrap();
        assert_eq!(labels().get("zone").map(String::as_str), Some("rack-a"));
        let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        let mut other = node.labels.clone();
        other.insert("owner".into(), "ops".into());
        cluster
            .update_spec(id.0, None, other, &node.spec)
            .await
            .unwrap();
        // 앞뒤 공백은 잘라 적는다.
        config.node.zone = Some(" rack-b ".into());
        register_node(&cluster, &config, &host).await.unwrap();
        let got = labels();
        assert_eq!(got.get("zone").map(String::as_str), Some("rack-b"));
        assert_eq!(got.get("owner").map(String::as_str), Some("ops"));
        config.node.zone = None;
        register_node(&cluster, &config, &host).await.unwrap();
        assert_eq!(labels(), got);
        cluster.shutdown().await.unwrap();
    }

    /// 방화벽(nftables)이 있는지 기록하고, 다시 등록하면 그때의 값으로 바꾼다.
    #[tokio::test]
    async fn registration_records_the_firewall() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let config = test_config();
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        let firewall = || {
            cluster
                .get::<NodeSpec>(id.0)
                .unwrap()
                .unwrap()
                .status
                .firewall
        };
        register_node(&cluster, &config, &host).await.unwrap();
        assert!(!firewall());
        host.firewall = Some(Arc::new(FakeFirewall));
        register_node(&cluster, &config, &host).await.unwrap();
        assert!(firewall());
        host.firewall = None;
        register_node(&cluster, &config, &host).await.unwrap();
        assert!(!firewall());
        cluster.shutdown().await.unwrap();
    }

    /// 등록할 때 이 빌드의 버전과 기능을 쓴다(옛 버전으로 적힌 값도 바꾼다).
    #[tokio::test]
    async fn registration_records_the_build_version() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let config = test_config();
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        let version = || {
            cluster
                .get::<NodeSpec>(id.0)
                .unwrap()
                .unwrap()
                .status
                .version
        };
        let features = || {
            cluster
                .get::<NodeSpec>(id.0)
                .unwrap()
                .unwrap()
                .status
                .features
        };
        register_node(&cluster, &config, &host).await.unwrap();
        assert_eq!(version().as_deref(), Some(BUILD));
        assert_eq!(
            features(),
            on_this_host(&[
                "node-drain",
                "incremental-backup",
                "incremental-replication",
                "storage-migration",
                "metrics",
                "node-roles",
                "shared-sessions",
                "vip",
                "lease-liveness",
                "voter-limit",
                "observer",
                "multi-link",
                "ha-placement",
                "fast-ha",
                "ha-checks",
                "placement",
                "hotplug",
                "node-replication",
                "ceph-setup",
                "install-media",
                "templates",
                "vtpm",
                "guest-agent",
                "metrics-history",
                "notifications",
                "folders",
                "two-factor",
                "cpu-models",
                "numa",
                "sdn",
                "sdn-routing",
                "sdn-services",
                "backup-store",
                "file-restore",
                "vm-check",
                "vmware-migrate",
                "vm-export",
                "declarative",
                "config-history",
                "acme",
                "orbivisor-layout",
                "operator-dashboard",
                "link-alerts",
                "restore-remap",
                "dr-plans",
                "chunked-uploads",
                "backup-locks",
                "store-recover",
                "backup-suspicion",
                "vm-metrics-list",
                "alert-safety",
                "ovn-ca",
                "capacity-forecast",
                "folder-workspaces",
                "rule-builder",
                "hardware-health",
                "ai-assistant",
                "metering",
                "overcommit",
                "disk-ids",
                "disk-attach",
                "volume-snapshots",
                "k8s-integration",
                "sg-remote-group",
                "sg-audit",
                "flow-observe",
                "flow-suggestions",
                "guest-os",
                "fleet-view",
                "fleet-migrate",
                "ai-create-draft",
                "iscsi-chap",
                "lvm-shared-qcow2",
                "lvm-shared-identity",
                "sdn-builtin",
                "power-metrics",
                "dpm",
                "usage-energy",
                "gpu",
                "deploy-gpus",
                "gpu-default-policy",
                "guest-tools",
                "pool-import-files",
                "folder-hosts",
                "spaces-only",
                "metrics-stream",
                "free-page-reporting",
                "disk-encryption",
                "lockdown",
                "hardened-vm",
                "host-trust",
                "confidential-vm",
                "network-zones",
                "kernel-ipam",
                "recovery-check",
                "alert-silence",
                "backup-api",
                "image-library",
                "ha-flap",
                "cluster-upgrade",
                "license-keys",
                "disk-move",
                "shared-disks",
                "api-token-policy",
                "pdu-power",
                "vm-batch",
                "ai-openai-compatible",
                "ai-mcp-server",
                "ai-mcp-client",
                "live-nic-ip",
                "nic-multiqueue",
                "ceph-lifecycle",
                "ceph-maintenance",
                "ceph-pool-policy",
                "volume-wipe",
                "audit-chain",
                "login-policy",
                "ha-live-enable",
                "ceph-pool-change",
                "ceph-crush-topology",
                "ceph-key-rotation",
                "router-policies",
                "node-logs",
                "vm-serial-log",
                "ai-log-tools",
                "nic-allowed-addresses",
                "single-voter",
                "guest-agent-update",
                "guest-tools-rerun",
                "migrate-machine-pin",
                "security-advisories",
                "state-backup",
                "restore-running-on",
                "encrypted-disk-move",
                "host-reserve",
                "guest-tools-inject",
                "audit-hardening",
                "update-bundles",
                "pdu-fence",
                "clone-snapshot",
                "lb-autoscale",
                "guest-watch-app",
                "user-prefs",
                "clone-many",
                "tpm-identity",
                "exec-watch",
                "ca-lock",
                "sealed-secrets",
                "cluster-rename",
                "ovn-pins",
                "containers",
                "container-vm",
                "vm-ft",
                "upgrade-rollback",
                "os-patching",
                "role-menus",
                "san-connect",
                "lb-metrics",
                "lb-proxy",
                "lb-tls",
                "wire-encryption",
                "port-mirror",
                "sdn-failover",
                "router-bgp",
                "evpn-zone",
                "usb-redirect",
                "memory-reclaim",
                "fc-san",
                "volume-reclaim",
                "storage-balance",
                "saml-scim",
                "ceph-fs",
                "shared-folders",
                "ceph-s3",
                "s3-buckets",
                "dr-replication",
                "recovery-proof",
                "ransomware-guard",
                "ai-remediation",
                "trust-placement",
                "snapshot-time",
            ])
        );
        update_node_status(&cluster, |status| {
            status.version = Some("0.0.1".into());
            status.features.clear();
            true
        })
        .await
        .unwrap();
        register_node(&cluster, &config, &host).await.unwrap();
        assert_eq!(version().as_deref(), Some(BUILD));
        assert_eq!(
            features(),
            on_this_host(&[
                "node-drain",
                "incremental-backup",
                "incremental-replication",
                "storage-migration",
                "metrics",
                "node-roles",
                "shared-sessions",
                "vip",
                "lease-liveness",
                "voter-limit",
                "observer",
                "multi-link",
                "ha-placement",
                "fast-ha",
                "ha-checks",
                "placement",
                "hotplug",
                "node-replication",
                "ceph-setup",
                "install-media",
                "templates",
                "vtpm",
                "guest-agent",
                "metrics-history",
                "notifications",
                "folders",
                "two-factor",
                "cpu-models",
                "numa",
                "sdn",
                "sdn-routing",
                "sdn-services",
                "backup-store",
                "file-restore",
                "vm-check",
                "vmware-migrate",
                "vm-export",
                "declarative",
                "config-history",
                "acme",
                "orbivisor-layout",
                "operator-dashboard",
                "link-alerts",
                "restore-remap",
                "dr-plans",
                "chunked-uploads",
                "backup-locks",
                "store-recover",
                "backup-suspicion",
                "vm-metrics-list",
                "alert-safety",
                "ovn-ca",
                "capacity-forecast",
                "folder-workspaces",
                "rule-builder",
                "hardware-health",
                "ai-assistant",
                "metering",
                "overcommit",
                "disk-ids",
                "disk-attach",
                "volume-snapshots",
                "k8s-integration",
                "sg-remote-group",
                "sg-audit",
                "flow-observe",
                "flow-suggestions",
                "guest-os",
                "fleet-view",
                "fleet-migrate",
                "ai-create-draft",
                "iscsi-chap",
                "lvm-shared-qcow2",
                "lvm-shared-identity",
                "sdn-builtin",
                "power-metrics",
                "dpm",
                "usage-energy",
                "gpu",
                "deploy-gpus",
                "gpu-default-policy",
                "guest-tools",
                "pool-import-files",
                "folder-hosts",
                "spaces-only",
                "metrics-stream",
                "free-page-reporting",
                "disk-encryption",
                "lockdown",
                "hardened-vm",
                "host-trust",
                "confidential-vm",
                "network-zones",
                "kernel-ipam",
                "recovery-check",
                "alert-silence",
                "backup-api",
                "image-library",
                "ha-flap",
                "cluster-upgrade",
                "license-keys",
                "disk-move",
                "shared-disks",
                "api-token-policy",
                "pdu-power",
                "vm-batch",
                "ai-openai-compatible",
                "ai-mcp-server",
                "ai-mcp-client",
                "live-nic-ip",
                "nic-multiqueue",
                "ceph-lifecycle",
                "ceph-maintenance",
                "ceph-pool-policy",
                "volume-wipe",
                "audit-chain",
                "login-policy",
                "ha-live-enable",
                "ceph-pool-change",
                "ceph-crush-topology",
                "ceph-key-rotation",
                "router-policies",
                "node-logs",
                "vm-serial-log",
                "ai-log-tools",
                "nic-allowed-addresses",
                "single-voter",
                "guest-agent-update",
                "guest-tools-rerun",
                "migrate-machine-pin",
                "security-advisories",
                "state-backup",
                "restore-running-on",
                "encrypted-disk-move",
                "host-reserve",
                "guest-tools-inject",
                "audit-hardening",
                "update-bundles",
                "pdu-fence",
                "clone-snapshot",
                "lb-autoscale",
                "guest-watch-app",
                "user-prefs",
                "clone-many",
                "tpm-identity",
                "exec-watch",
                "ca-lock",
                "sealed-secrets",
                "cluster-rename",
                "ovn-pins",
                "containers",
                "container-vm",
                "vm-ft",
                "upgrade-rollback",
                "os-patching",
                "role-menus",
                "san-connect",
                "lb-metrics",
                "lb-proxy",
                "lb-tls",
                "wire-encryption",
                "port-mirror",
                "sdn-failover",
                "router-bgp",
                "evpn-zone",
                "usb-redirect",
                "memory-reclaim",
                "fc-san",
                "volume-reclaim",
                "storage-balance",
                "saml-scim",
                "ceph-fs",
                "shared-folders",
                "ceph-s3",
                "s3-buckets",
                "dr-replication",
                "recovery-proof",
                "ransomware-guard",
                "ai-remediation",
                "trust-placement",
                "snapshot-time",
            ])
        );
        cluster.shutdown().await.unwrap();
    }

    /// 옛 버전 리더가 status를 다시 쓰며 지운 기능 표시와 클러스터 링크를 주기 갱신이 되살린다. 같으면 쓰지 않는다.
    #[tokio::test]
    async fn refresh_restores_features_erased_by_an_old_leader() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let config = test_config();
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        let node = || cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        register_node(&cluster, &config, &host).await.unwrap();
        let revision = node().revision;
        refresh_features(&cluster, &config).await.unwrap();
        assert_eq!(node().revision, revision);
        // 옛 리더는 모르는 `features`·`cluster_addresses`를 빼고 status를 다시 쓴다.
        update_node_status(&cluster, |status| {
            status.features.clear();
            status.cluster_addresses.clear();
            true
        })
        .await
        .unwrap();
        assert!(node().status.features.is_empty());
        refresh_features(&cluster, &config).await.unwrap();
        assert_eq!(node().status.cluster_addresses, config.cluster_links());
        assert!(!node().status.cluster_addresses.is_empty());
        assert_eq!(
            node().status.features,
            on_this_host(&[
                "node-drain",
                "incremental-backup",
                "incremental-replication",
                "storage-migration",
                "metrics",
                "node-roles",
                "shared-sessions",
                "vip",
                "lease-liveness",
                "voter-limit",
                "observer",
                "multi-link",
                "ha-placement",
                "fast-ha",
                "ha-checks",
                "placement",
                "hotplug",
                "node-replication",
                "ceph-setup",
                "install-media",
                "templates",
                "vtpm",
                "guest-agent",
                "metrics-history",
                "notifications",
                "folders",
                "two-factor",
                "cpu-models",
                "numa",
                "sdn",
                "sdn-routing",
                "sdn-services",
                "backup-store",
                "file-restore",
                "vm-check",
                "vmware-migrate",
                "vm-export",
                "declarative",
                "config-history",
                "acme",
                "orbivisor-layout",
                "operator-dashboard",
                "link-alerts",
                "restore-remap",
                "dr-plans",
                "chunked-uploads",
                "backup-locks",
                "store-recover",
                "backup-suspicion",
                "vm-metrics-list",
                "alert-safety",
                "ovn-ca",
                "capacity-forecast",
                "folder-workspaces",
                "rule-builder",
                "hardware-health",
                "ai-assistant",
                "metering",
                "overcommit",
                "disk-ids",
                "disk-attach",
                "volume-snapshots",
                "k8s-integration",
                "sg-remote-group",
                "sg-audit",
                "flow-observe",
                "flow-suggestions",
                "guest-os",
                "fleet-view",
                "fleet-migrate",
                "ai-create-draft",
                "iscsi-chap",
                "lvm-shared-qcow2",
                "lvm-shared-identity",
                "sdn-builtin",
                "power-metrics",
                "dpm",
                "usage-energy",
                "gpu",
                "deploy-gpus",
                "gpu-default-policy",
                "guest-tools",
                "pool-import-files",
                "folder-hosts",
                "spaces-only",
                "metrics-stream",
                "free-page-reporting",
                "disk-encryption",
                "lockdown",
                "hardened-vm",
                "host-trust",
                "confidential-vm",
                "network-zones",
                "kernel-ipam",
                "recovery-check",
                "alert-silence",
                "backup-api",
                "image-library",
                "ha-flap",
                "cluster-upgrade",
                "license-keys",
                "disk-move",
                "shared-disks",
                "api-token-policy",
                "pdu-power",
                "vm-batch",
                "ai-openai-compatible",
                "ai-mcp-server",
                "ai-mcp-client",
                "live-nic-ip",
                "nic-multiqueue",
                "ceph-lifecycle",
                "ceph-maintenance",
                "ceph-pool-policy",
                "volume-wipe",
                "audit-chain",
                "login-policy",
                "ha-live-enable",
                "ceph-pool-change",
                "ceph-crush-topology",
                "ceph-key-rotation",
                "router-policies",
                "node-logs",
                "vm-serial-log",
                "ai-log-tools",
                "nic-allowed-addresses",
                "single-voter",
                "guest-agent-update",
                "guest-tools-rerun",
                "migrate-machine-pin",
                "security-advisories",
                "state-backup",
                "restore-running-on",
                "encrypted-disk-move",
                "host-reserve",
                "guest-tools-inject",
                "audit-hardening",
                "update-bundles",
                "pdu-fence",
                "clone-snapshot",
                "lb-autoscale",
                "guest-watch-app",
                "user-prefs",
                "clone-many",
                "tpm-identity",
                "exec-watch",
                "ca-lock",
                "sealed-secrets",
                "cluster-rename",
                "ovn-pins",
                "containers",
                "container-vm",
                "vm-ft",
                "upgrade-rollback",
                "os-patching",
                "role-menus",
                "san-connect",
                "lb-metrics",
                "lb-proxy",
                "lb-tls",
                "wire-encryption",
                "port-mirror",
                "sdn-failover",
                "router-bgp",
                "evpn-zone",
                "usb-redirect",
                "memory-reclaim",
                "fc-san",
                "volume-reclaim",
                "storage-balance",
                "saml-scim",
                "ceph-fs",
                "shared-folders",
                "ceph-s3",
                "s3-buckets",
                "dr-replication",
                "recovery-proof",
                "ransomware-guard",
                "ai-remediation",
                "trust-placement",
                "snapshot-time",
            ])
        );
        cluster.shutdown().await.unwrap();
    }

    #[test]
    fn ha_raised_only_when_the_configured_timings_grow() {
        use orbivisor_types::node::Fencing;
        let ha = |fencing, fence_after: Option<u64>, recover_after| NodeHa {
            fencing,
            recover_after_secs: recover_after,
            fence_after_secs: fence_after,
        };
        let fast = ha(Fencing::Watchdog, Some(10), 22);
        let safe = ha(Fencing::Watchdog, Some(30), 62);
        // fast → safe, 펜싱을 새로 켬, 계획 51 전 기록(fence_after 없음)
        assert!(ha_raised(Some(&fast), Some(&safe)));
        assert!(ha_raised(None, Some(&fast)));
        assert!(ha_raised(
            Some(&ha(Fencing::Watchdog, None, 22)),
            Some(&fast)
        ));
        // process → watchdog(recover_after만 커짐)
        assert!(ha_raised(
            Some(&ha(Fencing::Process, Some(10), 12)),
            Some(&fast)
        ));
        // 같거나 작아짐, 펜싱을 끔
        assert!(!ha_raised(Some(&fast), Some(&fast)));
        assert!(!ha_raised(Some(&safe), Some(&fast)));
        assert!(!ha_raised(Some(&fast), None));
        assert!(!ha_raised(None, None));
    }

    /// 키운 HA 값은 `status.ha` 하나만 써서 붙들기를 푼다: 전체 등록(이름 풀기·브리지 읽기·온라인 표시)을
    /// 기다리지 않는다.
    #[tokio::test]
    async fn raised_ha_timings_are_recorded_alone_and_release_the_guard() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let cluster = Arc::new(cluster);
        let config: Config = toml::from_str(
            "name = \"n\"\naddress = \"10.0.0.1\"\n[hypervisor]\naccel = \"tcg\"\nsystemd_scope = false\n[ha]\nfencing = \"process\"",
        )
        .unwrap();
        ensure_node(&cluster, &config).await.unwrap();
        let guard = HaGuard::spawn(cluster.clone(), config.ha.guard_config().unwrap());
        guard.subscribe().wait_for(|s| s.fresh).await.unwrap();
        guard.hold_until_recorded();
        assert!(matches!(
            guard.arm(),
            Err(orbivisor_reconciler::ha::ArmError::Unrecorded)
        ));
        record_raised_ha(&cluster, &config, &guard).await;
        guard.arm().unwrap();
        let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        assert_eq!(node.status.ha, config.node_ha());
        assert!(config.node_ha().is_some());
        // 등록의 다른 기록은 아직 없다.
        assert!(!node.status.online);
        assert_eq!(node.status.version, None);
        guard.close();
        cluster.shutdown().await.unwrap();
    }

    /// OVN 인증서와 OVN TLS 단계(계획 173)는 다시 등록해도 남는다: 지우면 다른 노드가 믿음을 거두거나 이 노드를 세지 않고
    /// 앞서간다.
    #[tokio::test]
    async fn registration_keeps_the_ovn_pins() {
        use orbivisor_types::sdn::{NodeSdn, OvnTlsState, pin::OvnPin};
        let dir = tempfile::tempdir().unwrap();
        let (cluster, _) = single_node(dir.path()).await;
        let config = test_config();
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        register_node(&cluster, &config, &host).await.unwrap();
        let pins = vec![OvnPin {
            cert_pem: "c".into(),
            node_cert_pem: "n".into(),
            sig: "s".into(),
        }];
        let tls = OvnTlsState {
            trusts: vec!["a1".into()],
            cert: Some("a1".into()),
            ..Default::default()
        };
        update_node_status(&cluster, |status| {
            status.ovn_pins = pins.clone();
            status.sdn = Some(NodeSdn {
                ovn_version: Some("24.03.4".into()),
                ovn_tls: Some(tls.clone()),
                ..Default::default()
            });
            true
        })
        .await
        .unwrap();
        register_node(&cluster, &config, &host).await.unwrap();
        let (_, nodes) = cluster.list::<NodeSpec>().unwrap();
        assert_eq!(nodes[0].status.ovn_pins, pins);
        let sdn = nodes[0].status.sdn.clone().unwrap();
        assert_eq!(sdn.ovn_tls, Some(tls));
        // 나머지 칸은 SDN 에이전트가 다시 읽을 때까지 모른다.
        assert_eq!(sdn.ovn_version, None);
    }

    /// 다시 등록해도 이웃 확인 결과(`fence_check`, `FenceWatch`가 쓴다)와 인터페이스·HA 검사 결과(검사기가 쓴다)를
    /// 지우지 않는다.
    #[tokio::test]
    async fn registration_keeps_the_fence_check_interfaces_and_checks() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let config = test_config();
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        register_node(&cluster, &config, &host).await.unwrap();
        let check = orbivisor_types::node::FenceCheck {
            at: 7,
            by: "n2".into(),
            error: Some("ipmi: timed out".into()),
        };
        let interfaces = vec![orbivisor_types::node::NodeInterface {
            mtu: None,
            parent: None,
            vlan_id: None,
            lldp: None,
            admin_up: None,
            name: "eno1".into(),
            kind: orbivisor_types::node::InterfaceKind::Ethernet,
            state: "up".into(),
            carrier: Some(true),
            speed_mbps: None,
            mac: None,
            master: None,
            addresses: vec!["10.0.0.5/24".into()],
            bond: None,
        }];
        let checks = vec![orbivisor_types::ha_check::CheckReport::new(
            "stor",
            orbivisor_types::ha_check::CheckState::Failing,
            Some("no carrier".into()),
            Some(5),
        )];
        update_node_status(&cluster, |status| {
            status.fence_check = Some(check.clone());
            status.interfaces = interfaces.clone();
            status.checks = checks.clone();
            true
        })
        .await
        .unwrap();
        register_node(&cluster, &config, &host).await.unwrap();
        let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        assert_eq!(node.status.fence_check, Some(check));
        assert_eq!(node.status.interfaces, interfaces);
        assert_eq!(node.status.checks, checks);
        cluster.shutdown().await.unwrap();
    }

    /// 주기 갱신도 노드 인증서에 이름이 있는 링크만 되살린다.
    #[tokio::test]
    async fn refresh_restores_only_links_named_in_the_certificate() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let mut config = test_config();
        config.data_dir = dir.path().join("data");
        config.cluster_addresses = vec!["10.0.0.1".into(), "10.1.0.1".into()];
        let ca = ClusterCa::generate("t").unwrap();
        let (key_pem, csr) = orbivisor_peer::pki::node_key_and_csr().unwrap();
        NodeTls {
            ca_pem: ca.cert_pem.clone(),
            cert_pem: ca.sign_node(&csr, id.0, &["10.0.0.1".into()]).unwrap(),
            key_pem,
        }
        .save(&pki_dir(&config))
        .unwrap();
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        register_node(&cluster, &config, &host).await.unwrap();
        update_node_status(&cluster, |status| {
            status.cluster_addresses = vec!["10.0.0.1:8007".into(), "10.1.0.1:8007".into()];
            true
        })
        .await
        .unwrap();
        refresh_features(&cluster, &config).await.unwrap();
        let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        assert_eq!(node.status.cluster_addresses, ["10.0.0.1:8007"]);
        cluster.shutdown().await.unwrap();
    }

    /// 업데이트가 켜진 노드는 `updates`를 기록하고(처음엔 빈 값) 확인 결과를 다시 등록해도 지키며,
    /// 꺼지면 지운다.
    #[tokio::test]
    async fn registration_records_whether_updates_are_checked() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let mut config = test_config();
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        let updates = || {
            cluster
                .get::<NodeSpec>(id.0)
                .unwrap()
                .unwrap()
                .status
                .updates
        };
        config.updates.enabled = Some(true);
        register_node(&cluster, &config, &host).await.unwrap();
        assert_eq!(updates(), Some(NodeUpdates::default()));
        let checked = NodeUpdates {
            checked_at: Some(1_793_000_000),
            error: Some("apt-get update -q failed".into()),
            ..NodeUpdates::default()
        };
        update_node_status(&cluster, |status| {
            status.updates = Some(checked.clone());
            true
        })
        .await
        .unwrap();
        register_node(&cluster, &config, &host).await.unwrap();
        assert_eq!(updates(), Some(checked));
        config.updates.enabled = Some(false);
        register_node(&cluster, &config, &host).await.unwrap();
        assert_eq!(updates(), None);
        cluster.shutdown().await.unwrap();
    }

    /// 위트니스는 역할과 온라인, 아키텍처만 기록하고 VM을 돌리는 데 쓰는 값은 비운다.
    #[tokio::test]
    async fn witness_registration_records_only_the_role_and_architecture() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        // underlay와 업데이트를 설정해도 기록하지 않는다.
        let config: Config = toml::from_str(
            "name = \"w\"\naddress = \"10.0.0.9\"\nwitness = true\n[network]\nunderlay = \"10.1.0.9\"\n\
             [updates]\nenabled = true",
        )
        .unwrap();
        register_witness(&cluster, &config).await.unwrap();
        let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        assert_eq!(node.name, "w");
        assert!(node.spec.witness);
        assert_eq!(node.spec.address, "10.0.0.9:8006");
        assert_eq!(
            node.status,
            NodeStatus {
                online: true,
                arch: Some(Arch::native()),
                version: Some(BUILD.to_string()),
                features: on_this_host(&[
                    "node-drain",
                    "incremental-backup",
                    "incremental-replication",
                    "storage-migration",
                    "metrics",
                    "node-roles",
                    "shared-sessions",
                    "vip",
                    "lease-liveness",
                    "voter-limit",
                    "observer",
                    "multi-link",
                    "ha-placement",
                    "fast-ha",
                    "ha-checks",
                    "placement",
                    "hotplug",
                    "node-replication",
                    "ceph-setup",
                    "install-media",
                    "templates",
                    "vtpm",
                    "guest-agent",
                    "metrics-history",
                    "notifications",
                    "folders",
                    "two-factor",
                    "cpu-models",
                    "numa",
                    "sdn",
                    "sdn-routing",
                    "sdn-services",
                    "backup-store",
                    "file-restore",
                    "vm-check",
                    "vmware-migrate",
                    "vm-export",
                    "declarative",
                    "config-history",
                    "acme",
                    "orbivisor-layout",
                    "operator-dashboard",
                    "link-alerts",
                    "restore-remap",
                    "dr-plans",
                    "chunked-uploads",
                    "backup-locks",
                    "store-recover",
                    "backup-suspicion",
                    "vm-metrics-list",
                    "alert-safety",
                    "ovn-ca",
                    "capacity-forecast",
                    "folder-workspaces",
                    "rule-builder",
                    "hardware-health",
                    "ai-assistant",
                    "metering",
                    "overcommit",
                    "disk-ids",
                    "disk-attach",
                    "volume-snapshots",
                    "k8s-integration",
                    "sg-remote-group",
                    "sg-audit",
                    "flow-observe",
                    "flow-suggestions",
                    "guest-os",
                    "fleet-view",
                    "fleet-migrate",
                    "ai-create-draft",
                    "iscsi-chap",
                    "lvm-shared-qcow2",
                    "lvm-shared-identity",
                    "sdn-builtin",
                    "power-metrics",
                    "dpm",
                    "usage-energy",
                    "gpu",
                    "deploy-gpus",
                    "gpu-default-policy",
                    "guest-tools",
                    "pool-import-files",
                    "folder-hosts",
                    "spaces-only",
                    "metrics-stream",
                    "free-page-reporting",
                    "disk-encryption",
                    "lockdown",
                    "hardened-vm",
                    "host-trust",
                    "confidential-vm",
                    "network-zones",
                    "kernel-ipam",
                    "recovery-check",
                    "alert-silence",
                    "backup-api",
                    "image-library",
                    "ha-flap",
                    "cluster-upgrade",
                    "license-keys",
                    "disk-move",
                    "shared-disks",
                    "api-token-policy",
                    "pdu-power",
                    "vm-batch",
                    "ai-openai-compatible",
                    "ai-mcp-server",
                    "ai-mcp-client",
                    "live-nic-ip",
                    "nic-multiqueue",
                    "ceph-lifecycle",
                    "ceph-maintenance",
                    "ceph-pool-policy",
                    "volume-wipe",
                    "audit-chain",
                    "login-policy",
                    "ha-live-enable",
                    "ceph-pool-change",
                    "ceph-crush-topology",
                    "ceph-key-rotation",
                    "router-policies",
                    "node-logs",
                    "vm-serial-log",
                    "ai-log-tools",
                    "nic-allowed-addresses",
                    "single-voter",
                    "guest-agent-update",
                    "guest-tools-rerun",
                    "migrate-machine-pin",
                    "security-advisories",
                    "state-backup",
                    "restore-running-on",
                    "encrypted-disk-move",
                    "host-reserve",
                    "guest-tools-inject",
                    "audit-hardening",
                    "update-bundles",
                    "pdu-fence",
                    "clone-snapshot",
                    "lb-autoscale",
                    "guest-watch-app",
                    "user-prefs",
                    "clone-many",
                    "tpm-identity",
                    "exec-watch",
                    "ca-lock",
                    "sealed-secrets",
                    "cluster-rename",
                    "ovn-pins",
                    "containers",
                    "container-vm",
                    "vm-ft",
                    "upgrade-rollback",
                    "os-patching",
                    "role-menus",
                    "san-connect",
                    "lb-metrics",
                    "lb-proxy",
                    "lb-tls",
                    "wire-encryption",
                    "port-mirror",
                    "sdn-failover",
                    "router-bgp",
                    "evpn-zone",
                    "usb-redirect",
                    "memory-reclaim",
                    "fc-san",
                    "volume-reclaim",
                    "storage-balance",
                    "saml-scim",
                    "ceph-fs",
                    "shared-folders",
                    "ceph-s3",
                    "s3-buckets",
                    "dr-replication",
                    "recovery-proof",
                    "ransomware-guard",
                    "ai-remediation",
                    "trust-placement",
                    "snapshot-time",
                ]),
                cluster_addresses: vec!["10.0.0.9:8007".into()],
                started_at: Some(process_started_at()),
                data_format: Some(crate::data_format::DATA_FORMAT),
                ..NodeStatus::default()
            }
        );

        mark_offline(&cluster).await;
        register_witness(&cluster, &config).await.unwrap();
        let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        assert!(node.spec.witness);
        assert!(node.status.online);
        cluster.shutdown().await.unwrap();
    }

    /// 합류할 때 정한 역할과 설정의 `witness`가 다르면 시작하지 않는다. Node 리소스가 없으면 본다.
    #[tokio::test]
    async fn a_role_change_in_the_config_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, _) = single_node(dir.path()).await;
        let witness: Config =
            toml::from_str("name = \"w\"\naddress = \"h\"\nwitness = true").unwrap();
        let normal = test_config();
        check_role(&cluster, &witness).unwrap();
        check_role(&cluster, &normal).unwrap();

        register_witness(&cluster, &witness).await.unwrap();
        check_role(&cluster, &witness).unwrap();
        let err = check_role(&cluster, &normal).unwrap_err().to_string();
        assert!(
            err.contains("joined as a witness but orbivisord.toml says witness = false"),
            "{err}"
        );

        let NodeId(id) = cluster.id();
        let node = cluster.get::<NodeSpec>(id).unwrap().unwrap();
        let spec = NodeSpec {
            witness: false,
            ..node.spec
        };
        cluster
            .update_spec(id, None, node.labels, &spec)
            .await
            .unwrap();
        check_role(&cluster, &normal).unwrap();
        let err = check_role(&cluster, &witness).unwrap_err().to_string();
        assert!(
            err.contains("joined as a non-witness node but orbivisord.toml says witness = true"),
            "{err}"
        );
        cluster.shutdown().await.unwrap();
    }

    /// 다시 등록하면 호스트 종료 표시를 지우고, 표시가 켠 유지보수만 끈다(관리자가 켠 것은 둔다).
    #[tokio::test]
    async fn registration_clears_the_shutdown_mark_and_its_maintenance() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let config = test_config();
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        register_node(&cluster, &config, &host).await.unwrap();
        let set_maintenance = |on: bool| {
            let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
            let spec = NodeSpec {
                maintenance: on,
                ..node.spec
            };
            let cluster = &cluster;
            async move {
                cluster
                    .update_spec(id.0, None, node.labels, &spec)
                    .await
                    .unwrap();
            }
        };
        let node = || cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        for (by_policy, kept) in [(true, false), (false, true)] {
            set_maintenance(true).await;
            mark_shutdown(
                &cluster,
                NodeShutdown {
                    action: ShutdownAction::Migrate,
                    maintenance: by_policy,
                    at: 7,
                },
            )
            .await
            .unwrap();
            mark_offline(&cluster).await;
            assert_eq!(node().status.shutdown.unwrap().at, 7);
            register_node(&cluster, &config, &host).await.unwrap();
            let after = node();
            assert_eq!(after.status.shutdown, None);
            assert!(after.status.online);
            assert_eq!(after.spec.maintenance, kept, "set by policy: {by_policy}");
        }
        cluster.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn failed_bridge_listing_keeps_the_recorded_bridges() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let config = test_config();
        let host = |bridges: Option<Vec<BridgeInfo>>| Host {
            net: Some(Arc::new(FakeNet(bridges))),
            ..Host::from_config(&config, "t").unwrap()
        };
        let br0 = vec![BridgeInfo {
            name: "br0".into(),
            vlan_filtering: false,
        }];
        let (ok, failing) = (host(Some(br0.clone())), host(None));
        let recorded = || {
            cluster
                .get::<NodeSpec>(id.0)
                .unwrap()
                .unwrap()
                .status
                .bridges
        };

        // 새 노드는 목록을 얻지 못하면 브리지가 없다.
        register_node(&cluster, &config, &failing).await.unwrap();
        assert_eq!(recorded(), vec![]);
        register_node(&cluster, &config, &ok).await.unwrap();
        assert_eq!(recorded(), br0);
        // 이미 기록된 브리지는 목록을 얻지 못해도 지우지 않는다.
        refresh_bridges(&cluster, &failing).await.unwrap();
        assert_eq!(recorded(), br0);
        register_node(&cluster, &config, &failing).await.unwrap();
        assert_eq!(recorded(), br0);
        refresh_bridges(&cluster, &host(Some(vec![])))
            .await
            .unwrap();
        assert_eq!(recorded(), vec![]);
        cluster.shutdown().await.unwrap();
    }

    /// 풀 새로 고침이 쓴 `pools`를 브리지 기록과 오프라인 표시가 지우지 않는다. 읽은 뒤 쓰기 전에 다른
    /// 쪽이 status를 써도 그 값을 지키며 다시 쓴다.
    #[tokio::test(flavor = "multi_thread")]
    async fn node_status_writes_keep_pools_written_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, id) = single_node(dir.path()).await;
        let config = test_config();
        let mut host = Host::from_config(&config, "t").unwrap();
        host.net = None;
        register_node(&cluster, &config, &host).await.unwrap();
        let pools = BTreeMap::from([("local".to_string(), PoolState::default())]);
        // 처음 고칠 때 풀 새로 고침이 끼어든다.
        let mut first = true;
        update_node_status(&cluster, |status| {
            if std::mem::take(&mut first) {
                let mut meanwhile = status.clone();
                meanwhile.pools = pools.clone();
                tokio::task::block_in_place(|| {
                    tokio::runtime::Handle::current()
                        .block_on(cluster.update_status::<NodeSpec>(id.0, &meanwhile))
                })
                .unwrap();
            }
            status.bridges = vec![BridgeInfo {
                name: "br0".into(),
                vlan_filtering: false,
            }];
            true
        })
        .await
        .unwrap();
        let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        assert_eq!(node.status.pools, pools);
        assert_eq!(node.status.bridges.len(), 1);

        mark_offline(&cluster).await;
        let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        assert!(!node.status.online);
        assert_eq!(node.status.pools, pools);

        // 다시 시작해 등록해도 풀 새로 고침이 먼저 쓴 pools를 지우지 않는다.
        register_node(&cluster, &config, &host).await.unwrap();
        let node = cluster.get::<NodeSpec>(id.0).unwrap().unwrap();
        assert!(node.status.online);
        assert_eq!(node.status.pools, pools);
        cluster.shutdown().await.unwrap();
    }
}
