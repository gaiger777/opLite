//! 무중단 이중화(FT, 계획 177)의 QEMU 쪽. FT VM은 따로 꾸린 QEMU(COLO가 되는 판)로만 켠다.

use std::sync::atomic::Ordering;

use orbivisor_qemu::Accel;
use orbivisor_types::ft::NodeFt;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::*;
use crate::ft_gate::Gate;
use crate::migration::MIRROR_CANCELLED;

/// COLO가 두 노드에서 이어지는 것을 본 가장 앞 판
const MIN_QEMU: (u32, u32) = (11, 1);
const NOT_INSTALLED: &str = "the package orbivisor-qemu-ft is not installed";

/// 이 노드가 FT VM을 돌릴 수 있는지. FT용 QEMU를 실행해 본다.
pub async fn probe(host: &HostProfile, allow_emulated: bool) -> NodeFt {
    let (qemu, checked) = match &host.ft_qemu {
        Some(path) => check_qemu(path).await,
        None => (None, Err(NOT_INSTALLED.into())),
    };
    // HVF에서는 보조의 손님이 멈춘 채 도는 것으로 보이므로 설정으로도 열지 않는다.
    let emulated = host.accel == Accel::Tcg;
    let reason = if host.accel != Accel::Kvm && !(emulated && allow_emulated) {
        Some(crate::container::NO_VIRTUALIZATION.into())
    } else {
        checked.err()
    };
    NodeFt {
        ready: reason.is_none(),
        emulated: emulated && reason.is_none(),
        qemu,
        reason,
    }
}

/// FT용 QEMU의 판과, COLO를 할 수 없으면 그 까닭
async fn check_qemu(path: &Path) -> (Option<String>, Result<(), String>) {
    if !path.exists() {
        return (None, Err(NOT_INSTALLED.into()));
    }
    let (version, objects, formats) = tokio::join!(
        ask(path, &["--version"]),
        ask(path, &["-M", "none", "-object", "help"]),
        ask(path, &["-M", "none", "-drive", "format=help"]),
    );
    let shown = version;
    let Some(version) = crate::migration::parse_qemu_version(&shown) else {
        let why = format!("{} does not run", path.display());
        return (None, Err(why));
    };
    // 같은 판이라도 우리 패치가 다르면 다른 것이다. 꾸린 번호가 괄호 안에 있다(packaging/qemu-ft/build.sh).
    let build = shown.split_once('(').and_then(|(_, r)| r.split_once(')'));
    let full = match build {
        Some((build, _)) => format!("{version} ({build})"),
        None => version.clone(),
    };
    let mut parts = version.split('.').map(|n| n.parse::<u32>().unwrap_or(0));
    let found = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    let has = |text: &str, word: &str| text.split_whitespace().any(|w| w == word);
    let missing = if found < MIN_QEMU {
        Some(format!(
            "QEMU {version} is too old; fault tolerance needs {}.{} or newer",
            MIN_QEMU.0, MIN_QEMU.1
        ))
    } else if !has(&objects, "colo-compare") || !has(&objects, "filter-rewriter") {
        Some(format!("QEMU {version} was built without colo-compare"))
    } else if !has(&formats, "replication") {
        Some(format!("QEMU {version} was built without disk replication"))
    } else {
        None
    };
    (Some(full), missing.map_or(Ok(()), Err))
}

/// `path`를 `args`로 실행해 낸 표준 출력. 실행하지 못하면 비었다.
async fn ask(path: &Path, args: &[&str]) -> String {
    let run = tokio::process::Command::new(path)
        .args(args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(Duration::from_secs(10), run).await {
        Ok(Ok(out)) => String::from_utf8_lossy(&out.stdout).into_owned(),
        _ => String::new(),
    }
}

/// 보조 QEMU의 실행 디렉터리 표시 파일
pub(super) const SECONDARY_MARK: &str = "ft-secondary";
/// 보조가 덧씌움 이미지를 두는 VM 상태 디렉터리 안 폴더
const OVERLAY_DIR: &str = "ft";
/// 보조였던 이 노드가 이겼고, 덧씌움에 아직 디스크로 합치지 않은 쓰기가 있다. 이 파일이 없으면 덧씌움은 버린다: 밖으로 말하기 전이라 주의
/// 쓰기가 다 든 디스크가 그대로 옳다.
const TAKEN_MARK: &str = "taken";
/// 이 노드가 맡은 보조([`FtSeat`]). 덧씌움과 함께 지운다.
const SEAT_FILE: &str = "seat.json";
/// VM 상태 디렉터리에서 본 [`SEAT_FILE`]의 자리([`OVERLAY_DIR`] 안)
pub(crate) const SEAT_PATH: &str = "ft/seat.json";
/// 덧씌움에 남아 있어야 하는 자리: 디스크 크기 합의 이만큼과 이 바이트 가운데 큰 쪽
const OVERLAY_PERCENT: u64 = 10;
const OVERLAY_MIN_BYTES: u64 = 2 << 30;
/// 덧씌움의 자리가 모자랄 때의 오류에 들어 있는 말
pub const NO_ROOM: &str = "not enough space";
/// 출력이 같을 때도 이만큼마다 체크포인트를 한다(밀리초).
const CHECKPOINT_MS: u64 = 2000;
/// 메모리를 다 보내기까지의 한도
const SEED_MEMORY_TIMEOUT: Duration = Duration::from_secs(1800);
/// 짝을 잃은 보조가 하던 체크포인트를 놓기까지
const LEAVE_TIMEOUT: Duration = Duration::from_secs(1);
/// 합치는 동안 상태 디스크에 남은 자리가 이보다 적으면 손님을 멈춘다.
const MERGE_ROOM: u64 = 1 << 30;
/// 덧씌움을 디스크로 합치기까지의 한도
const MERGE_TIMEOUT: Duration = Duration::from_secs(1800);
/// 두 쪽이 함께 돌기 시작하기까지, 또는 홀로 돌기까지의 한도
const SETTLE_TIMEOUT: Duration = Duration::from_secs(30);

// FT가 QEMU 안에 만드는 것은 모두 `ft-`로 시작한다. [`QemuHypervisor::unprotect`]가 이름으로 찾아 치운다.
const PREFIX: &str = "ft-";
const TLS: &str = "ft-tls";
const PEER: &str = "ft-peer";
const IOTHREAD: &str = "ft-io";
/// 넘겨받은 연결의 순번을 고쳐 주는 필터. 연결이 살아 있는 동안 있어야 하므로 이중화를 풀어도 남긴다.
const REWRITER: &str = "ft-rew";

/// 보조가 듣는 포트. `mirror`와 `compare`는 NIC마다 하나다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FtLinks {
    pub migrate: u16,
    pub nbd: u16,
    pub mirror: Vec<u16>,
    pub compare: Vec<u16>,
}

/// 이 노드가 맡은 보조. VM의 기록은 주의 디스크만 알므로, 데몬이 다시 떠도 자리로 돌아가게 덧씌움 곁에 적어 둔다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FtSeat {
    /// 이중화를 시작한 기록의 회차
    pub epoch: u64,
    /// 보조의 디스크로 쓰는 이 노드의 볼륨(`spec.disks` 순)
    pub volumes: Vec<Uuid>,
    pub spec: VmRuntimeSpec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FtProgress {
    /// 두 QEMU가 짝으로 돈다.
    pub colo: bool,
    /// 짝과 떨어졌고 QEMU가 [`QemuHypervisor::take_over`]를 기다린다.
    pub left: bool,
    /// 켜진 뒤 모든 vCPU가 돈 시간의 합
    pub vcpu_ns: u64,
    /// 보조의 덧씌움을 둔 곳에 남은 바이트. 덧씌움이 없으면 없다.
    #[serde(default)]
    pub overlay_left: Option<u64>,
}

async fn ask_qmp(qmp: &QmpClient, cmd: &'static str, args: Value) -> Result<Value, DriverError> {
    qmp_call(qmp.execute(cmd, Some(args)), cmd).await
}

fn taps(vm: &VmRuntimeSpec) -> impl Iterator<Item = &str> {
    vm.nics.iter().filter_map(|nic| match &nic.backend {
        NicBackend::Tap { ifname, .. } => Some(ifname.as_str()),
        _ => None,
    })
}

/// `list` 명령이 답한 이름(`key`) 가운데 FT가 만든 것
async fn ours(
    qmp: &QmpClient,
    list: &'static str,
    args: Value,
    key: &str,
) -> Result<Vec<String>, DriverError> {
    let found = ask_qmp(qmp, list, args).await?;
    Ok(found
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| o[key].as_str())
        .filter(|n| n.starts_with(PREFIX))
        .map(str::to_string)
        .collect())
}

/// NIC 번호(`nic{i}`, 그 netdev는 `net{i}`)를 차례로
async fn nics(qmp: &QmpClient) -> Result<Vec<usize>, DriverError> {
    let ids = qmp_call(qmp.peripheral_ids(), "QMP qom-list").await?;
    let mut nics: Vec<usize> = ids
        .iter()
        .filter_map(|id| id.strip_prefix("nic")?.parse().ok())
        .collect();
    nics.sort();
    Ok(nics)
}

struct Disk {
    n: usize,
    node: String,
    size: u64,
}

async fn disks(qmp: &QmpClient) -> Result<Vec<Disk>, DriverError> {
    let nodes = qmp_call(qmp.query_block_nodes(), "QMP query-named-block-nodes").await?;
    let find = |node: String| {
        let size = nodes.iter().find(|n| n.node_name == node)?.size?;
        Some(Disk {
            n: disk_index(&node)?,
            node,
            size,
        })
    };
    let names = query_disk_nodes(qmp).await?;
    Ok(names.into_iter().filter_map(find).collect())
}

/// 디스크 장치가 `node`를 쓰게 한다.
async fn set_drive(qmp: &QmpClient, n: usize, node: &str) -> Result<(), DriverError> {
    let path = format!("/machine/peripheral/disk{n}-dev");
    qmp_call(qmp.qom_set(&path, "drive", json!(node)), "QMP qom-set").await
}

/// 장치를 디스크에서 떼어 같은 크기의 빈 노드에 둔다. 디스크를 새 노드 아래에 넣으려면 장치가 놓아야 한다.
async fn park(qmp: &QmpClient, disk: &Disk) -> Result<(), DriverError> {
    let gap =
        json!({ "driver": "null-co", "node-name": format!("ft-gap{}", disk.n), "size": disk.size });
    qmp_call(qmp.blockdev_add(gap), "QMP blockdev-add").await?;
    set_drive(qmp, disk.n, &format!("ft-gap{}", disk.n)).await
}

async fn unpark(qmp: &QmpClient, disk: &Disk, node: &str) -> Result<(), DriverError> {
    set_drive(qmp, disk.n, node).await?;
    let gap = format!("ft-gap{}", disk.n);
    qmp_call(qmp.blockdev_del(&gap), "QMP blockdev-del").await
}

fn quorum(n: usize, child: &str) -> Value {
    json!({
        "driver": "quorum", "node-name": format!("ft-q{n}"), "read-pattern": "fifo",
        "vote-threshold": 1, "children": [child],
    })
}

async fn add_object(qmp: &QmpClient, args: Value) -> Result<(), DriverError> {
    ask_qmp(qmp, "object-add", args).await.map(drop)
}

/// tap은 패킷 앞에 virtio 머리말을 붙이므로 필터 모두에 알린다. 하나라도 빠지면 머리말을 패킷으로 읽는다.
fn filter(kind: &str, id: String, net: usize, queue: &str, dev: Option<(&str, String)>) -> Value {
    let mut args = json!({
        "qom-type": kind, "id": id, "netdev": format!("net{net}"), "queue": queue,
        "vnet_hdr_support": true,
    });
    if let Some((key, dev)) = dev {
        args[key] = json!(dev);
    }
    args
}

/// 상대 노드와 잇는 패킷 통로. 듣는 쪽은 상대 인증서의 노드까지 본다.
async fn packet_link(
    qmp: &QmpClient,
    id: String,
    host: &str,
    port: u16,
    listen: bool,
) -> Result<(), DriverError> {
    let mut data = json!({
        "addr": { "type": "inet", "data": { "host": host, "port": port.to_string() } },
        "server": listen, "tls-creds": TLS, "nodelay": true,
    });
    if listen {
        data["wait"] = json!(false);
        data["tls-authz"] = json!(PEER);
    }
    let backend = json!({ "type": "socket", "data": data });
    ask_qmp(qmp, "chardev-add", json!({ "id": id, "backend": backend }))
        .await
        .map(drop)
}

async fn set_migration(
    qmp: &QmpClient,
    pause_before_switchover: bool,
    params: Value,
) -> Result<(), DriverError> {
    let caps = [
        ("events", true),
        ("return-path", true),
        ("x-colo", true),
        ("pause-before-switchover", pause_before_switchover),
    ];
    qmp_call(
        qmp.migrate_set_capabilities(&caps),
        "QMP migrate-set-capabilities",
    )
    .await?;
    ask_qmp(qmp, "migrate-set-parameters", params)
        .await
        .map(drop)
}

/// vCPU 스레드들이 CPU를 쓴 시간. `running`으로 보이면서 나아가지 않는 손님을 가려낸다.
async fn vcpu_time(qmp: &QmpClient, pid: u32) -> Result<u64, DriverError> {
    let cpus = ask_qmp(qmp, "query-cpus-fast", json!({})).await?;
    let mut total = 0;
    for tid in cpus.as_array().into_iter().flatten() {
        let path = format!("/proc/{pid}/task/{}/schedstat", tid["thread-id"]);
        let stat = std::fs::read_to_string(path)?;
        let ran = stat.split_whitespace().next().and_then(|n| n.parse().ok());
        total += ran.unwrap_or(0u64);
    }
    Ok(total)
}

async fn colo_mode(qmp: &QmpClient) -> Result<bool, DriverError> {
    let status = ask_qmp(qmp, "query-colo-status", json!({})).await?;
    Ok(matches!(
        status["mode"].as_str(),
        Some("primary" | "secondary")
    ))
}

/// 짝으로 도는 손님은 멈춰 둘 수 없다. 체크포인트마다 QEMU가 다시 돌린다.
pub(super) async fn refuse_paired(id: Uuid, qmp: &QmpClient) -> Result<(), DriverError> {
    // FT를 모르는 QEMU에는 이 명령이 없다.
    match colo_mode(qmp).await {
        Ok(true) => Err(DriverError::InvalidSpec(format!(
            "VM {id} is protected by fault tolerance; pause fault tolerance first"
        ))),
        Ok(false) | Err(DriverError::Qmp(QmpError::Command { .. })) => Ok(()),
        Err(e) => Err(e),
    }
}

impl QemuHypervisor {
    /// VM의 tap을 모두 막거나 연다.
    pub async fn gate(&self, vm: &VmRuntimeSpec, state: Gate) -> Result<(), DriverError> {
        for tap in taps(vm) {
            let Some(gate) = &self.ft_gate else {
                return Err(DriverError::InvalidSpec(
                    "ft_unavailable: this node cannot block the network of a VM (nftables)".into(),
                ));
            };
            gate.set(tap, state).await?;
        }
        Ok(())
    }

    /// 끝난 VM의 tap 규칙을 지운다.
    pub async fn ungate(&self, vm: &VmRuntimeSpec) -> Result<(), DriverError> {
        for tap in taps(vm) {
            if let Some(gate) = &self.ft_gate {
                gate.remove(tap).await?;
            }
        }
        Ok(())
    }

    /// 짝이 있는 tap들의 ARP를 지금부터 `keep` 동안 살려 둔다.
    pub async fn refresh_taps(&self, taps: &[String], keep: Duration) -> Result<(), DriverError> {
        match &self.ft_gate {
            Some(gate) => gate.refresh(taps, keep).await,
            None => Ok(()),
        }
    }

    /// 이 노드가 맡은 보조들. 이겨서 아직 합치지 않은 것과 QEMU가 이미 끝난 것도 있다.
    pub fn seats(&self) -> Vec<FtSeat> {
        let Ok(vms) = std::fs::read_dir(self.config.state_dir.join("vm")) else {
            return Vec::new();
        };
        let read = |dir: PathBuf| {
            let path = dir.join(OVERLAY_DIR).join(SEAT_FILE);
            let text = std::fs::read(&path).ok()?;
            serde_json::from_slice(&text)
                .inspect_err(
                    |e| tracing::error!(path = %path.display(), error = %e, "cannot read what this node was protecting"),
                )
                .ok()
        };
        vms.flatten().filter_map(|vm| read(vm.path())).collect()
    }

    /// 전원이 나가도 남게 쓴다. cloud-init이 들어 있을 수 있어 데몬만 읽는다.
    fn save_seat(&self, seat: &FtSeat) -> Result<(), DriverError> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let dir = self.overlay_dir(seat.spec.id);
        let text = serde_json::to_vec(seat).map_err(std::io::Error::from)?;
        let part = dir.join("seat.part");
        remove_if_exists(&part)?;
        let mut open = std::fs::File::options();
        let mut file = open.write(true).create_new(true).mode(0o600).open(&part)?;
        file.write_all(&text)?;
        file.sync_all()?;
        std::fs::rename(&part, dir.join(SEAT_FILE))?;
        Ok(std::fs::File::open(&dir)?.sync_all()?)
    }

    fn overlay_dir(&self, id: Uuid) -> PathBuf {
        self.state_dir(id).join(OVERLAY_DIR)
    }

    pub(super) fn has_unmerged_overlays(&self, id: Uuid) -> bool {
        self.overlay_dir(id).join(TAKEN_MARK).exists()
    }

    /// 디스크마다 빈 덧씌움을 만든다. 자리가 모자라면 아무것도 만들지 않는다.
    async fn make_overlays(&self, vm: &VmRuntimeSpec) -> Result<(), DriverError> {
        let mut sizes = Vec::new();
        for disk in &vm.disks {
            sizes.push(virtual_size(disk).await?);
        }
        let dir = self.overlay_dir(vm.id);
        std::fs::create_dir_all(&dir)?;
        let need = OVERLAY_MIN_BYTES.max(sizes.iter().sum::<u64>() / 100 * OVERLAY_PERCENT);
        let available = bytes_left(&dir)?;
        if available < need {
            return Err(DriverError::InvalidSpec(format!(
                "{NO_ROOM} in {} for the changes of the standby: need {need}, available {available}",
                dir.display()
            )));
        }
        for (i, size) in sizes.iter().enumerate() {
            for path in overlay_paths(&dir, slot(vm, i)) {
                remove_if_exists(&path)?;
                let size = size.to_string();
                let path = path.as_os_str();
                let create = ["create", "-q", "-f", "qcow2"].map(AsRef::as_ref);
                qemu_img(&[&create[..], &[path, size.as_ref()]].concat()).await?;
            }
        }
        Ok(())
    }

    /// `seat`의 VM의 보조를 띄워 노드 `primary`의 이중화를 기다린다. 디스크는 빈 볼륨이고, 이중화가 시작되면 주의 것으로 채워진다.
    pub async fn start_secondary(
        &self,
        seat: &FtSeat,
        primary: Uuid,
        listen: &str,
        ports: RangeInclusive<u16>,
    ) -> Result<FtLinks, DriverError> {
        let vm = &seat.spec;
        if self.has_unmerged_overlays(vm.id) {
            return Err(DriverError::InvalidSpec(format!(
                "ft_unmerged: the last failover of VM {} is not merged into its disks yet",
                vm.id
            )));
        }
        let paths = self.paths(vm.id)?;
        if self.handle(vm.id).is_some() || liveness(&paths.pidfile) != Liveness::Dead {
            return Err(DriverError::Migration(format!(
                "VM {} is already running on this node",
                vm.id
            )));
        }
        self.make_overlays(vm).await?;
        let started = async {
            self.save_seat(seat)?;
            self.launch(vm, &paths, Launch::Secondary).await?;
            self.wire_secondary(vm.id, primary, listen, ports).await
        }
        .await;
        if started.is_err() {
            if self.handle(vm.id).is_none() {
                self.kill_and_cleanup(vm.id, &paths).await;
            } else if let Err(e) = self.stop(vm.id, StopMode::Force).await {
                tracing::error!(id = %vm.id, error = %e, "cannot stop the secondary QEMU");
            }
            remove_if_exists(&self.overlay_dir(vm.id).join(SEAT_FILE))?;
        }
        started
    }

    async fn wire_secondary(
        &self,
        id: Uuid,
        primary: Uuid,
        listen: &str,
        ports: RangeInclusive<u16>,
    ) -> Result<FtLinks, DriverError> {
        let handle = self.running_handle(id)?;
        let qmp = &handle.qmp;
        let tls = self.tls_dir()?;
        let add = qmp.add_tls_creds(TLS, &tls, TlsEndpoint::Server);
        qmp_call(add, "QMP object-add").await?;
        // 노드 인증서의 이름은 노드 id 하나다(`orbivisor-pki`의 `sign_node`).
        let peer =
            json!({ "qom-type": "authz-simple", "id": PEER, "identity": format!("CN={primary}") });
        add_object(qmp, peer).await?;

        let disks = disks(qmp).await?;
        for disk in &disks {
            park(qmp, disk).await?;
            self.stack_overlays(id, &handle, disk).await?;
            unpark(qmp, disk, &format!("ft-q{}", disk.n)).await?;
        }

        let _ports = self.incoming_ports.lock().await;
        let mut taken: Vec<u16> = Vec::new();
        let mut pick = || {
            let port = pick_port(listen, ports.clone(), &taken).map_err(|e| {
                DriverError::Migration(match e {
                    NoPort::Busy => format!(
                        "{NO_FREE_MIGRATION_PORT}{}-{} on {listen}",
                        ports.start(),
                        ports.end()
                    ),
                    NoPort::Bind(e) => format!("{CANNOT_LISTEN_FOR_MIGRATION}{listen}: {e}"),
                })
            })?;
            taken.push(port);
            Ok::<_, DriverError>(port)
        };
        let mut links = FtLinks {
            migrate: pick()?,
            nbd: pick()?,
            mirror: Vec::new(),
            compare: Vec::new(),
        };
        for i in nics(qmp).await? {
            let (mirror, compare) = (pick()?, pick()?);
            packet_link(qmp, format!("ft-red-in{i}"), listen, mirror, true).await?;
            packet_link(qmp, format!("ft-red-out{i}"), listen, compare, true).await?;
            for args in [
                filter(
                    "filter-redirector",
                    format!("ft-in{i}"),
                    i,
                    "tx",
                    Some(("indev", format!("ft-red-in{i}"))),
                ),
                filter(
                    "filter-redirector",
                    format!("ft-out{i}"),
                    i,
                    "rx",
                    Some(("outdev", format!("ft-red-out{i}"))),
                ),
                filter("filter-rewriter", format!("{REWRITER}{i}"), i, "all", None),
            ] {
                add_object(qmp, args).await?;
            }
            links.mirror.push(mirror);
            links.compare.push(compare);
        }

        let addr =
            json!({ "type": "inet", "data": { "host": listen, "port": links.nbd.to_string() } });
        let server = json!({ "addr": addr, "tls-creds": TLS, "tls-authz": PEER });
        ask_qmp(qmp, "nbd-server-start", server).await?;
        for disk in &disks {
            let export = format!("ft-export{}", disk.n);
            let add = qmp.block_export_add_nbd(&export, &disk.node, &disk.node);
            qmp_call(add, "QMP block-export-add").await?;
        }
        set_migration(qmp, false, json!({ "tls-creds": TLS, "tls-authz": PEER })).await?;
        let uri = tcp_uri(listen, links.migrate);
        qmp_call(qmp.migrate_incoming(&uri), "QMP migrate-incoming").await?;
        Ok(links)
    }

    /// 보조의 디스크 위에 `ft-hidden`(주가 덮어쓰기 전의 내용)과 `ft-active`(보조 손님의 쓰기)를 얹고 `ft-q`로 묶는다.
    async fn stack_overlays(
        &self,
        id: Uuid,
        handle: &VmHandle,
        disk: &Disk,
    ) -> Result<(), DriverError> {
        let qmp = &handle.qmp;
        let n = disk.n;
        let mut below = disk.node.clone();
        let [hidden, active, _] = overlay_paths(&self.overlay_dir(id), n);
        for (path, name) in [
            (hidden, format!("ft-hidden{n}")),
            (active, format!("ft-active{n}")),
        ] {
            self.add_overlay(id, handle, &path, &name, &below).await?;
            below = name;
        }
        let replication = json!({
            "driver": "replication", "node-name": format!("ft-rep{n}"), "mode": "secondary",
            "top-id": format!("ft-q{n}"), "file": below,
        });
        for node in [replication, quorum(n, &format!("ft-rep{n}"))] {
            qmp_call(qmp.blockdev_add(node), "QMP blockdev-add").await?;
        }
        Ok(())
    }

    /// 노드 `below` 위에 덧씌움 `path`를 `name`으로 얹는다.
    async fn add_overlay(
        &self,
        id: Uuid,
        handle: &VmHandle,
        path: &Path,
        name: &str,
        below: &str,
    ) -> Result<(), DriverError> {
        let qmp = &handle.qmp;
        let file = std::fs::File::options().read(true).write(true).open(path)?;
        if let Some(ctx) = self.running_label(handle, true) {
            crate::selinux::set_fd(std::os::fd::AsFd::as_fd(&file), &ctx)?;
        }
        let set = qmp_call(qmp.add_fd(name, file.into()), "QMP add-fd").await?;
        let node = json!({
            "driver": "qcow2", "node-name": name, "backing": below,
            "file": { "driver": "file", "filename": format!("/dev/fdset/{set}") },
        });
        let added = qmp_call(qmp.blockdev_add(node), "QMP blockdev-add").await;
        release_fdsets(qmp, id, &[set]).await;
        added
    }

    /// 도는 VM을 노드 `host`에서 `links`로 기다리는 보조와 짝짓는다. 실패하면 보통 VM으로 되돌린다(보조는 부른 쪽이 끈다).
    pub async fn protect(
        &self,
        id: Uuid,
        host: &str,
        links: &FtLinks,
        opts: &MirrorOptions,
    ) -> Result<(), DriverError> {
        self.unprotect(id).await?;
        let joined = self.join_secondary(id, host, links, opts).await;
        if let Err(e) = &joined {
            tracing::warn!(%id, error = %e, "cannot start fault tolerance; the VM goes on alone");
            if let Err(undo) = self.unprotect(id).await {
                tracing::error!(%id, error = %undo, "cannot clear a failed start of fault tolerance");
            }
        }
        joined
    }

    async fn join_secondary(
        &self,
        id: Uuid,
        host: &str,
        links: &FtLinks,
        opts: &MirrorOptions,
    ) -> Result<(), DriverError> {
        let handle = self.running_handle(id)?;
        let qmp = &handle.qmp;
        let nics = nics(qmp).await?;
        if (links.mirror.len(), links.compare.len()) != (nics.len(), nics.len()) {
            return Err(DriverError::InvalidSpec(
                "the standby has other NICs than the VM".into(),
            ));
        }
        handle.colo_left.store(false, Ordering::Relaxed);
        let tls = self.tls_dir()?;
        let add = qmp.add_tls_creds(TLS, &tls, TlsEndpoint::Client);
        qmp_call(add, "QMP object-add").await?;

        let disks = disks(qmp).await?;
        let targets: Vec<MirrorTarget> = disks
            .iter()
            .enumerate()
            .map(|(k, disk)| MirrorTarget {
                disk: k,
                host: host.into(),
                port: links.nbd,
                export: format!("disk{}", disk.n),
                tls_hostname: host.into(),
                format: ImageFormat::Raw,
            })
            .collect();
        self.mirror_disks(id, &targets, opts).await?;
        for (disk, target) in disks.iter().zip(&targets) {
            let net = format!("ft-net{}", disk.n);
            let nbd = NbdBlockdev {
                node_name: net.clone(),
                host: host.into(),
                port: links.nbd,
                export: target.export.clone(),
                tls_creds: TLS.into(),
                tls_hostname: host.into(),
            };
            qmp_call(qmp.blockdev_add_nbd(&nbd), "QMP blockdev-add").await?;
            let node = json!({
                "driver": "replication", "node-name": format!("ft-rep{}", disk.n),
                "mode": "primary", "file": net,
            });
            qmp_call(qmp.blockdev_add(node), "QMP blockdev-add").await?;
        }
        add_object(qmp, json!({ "qom-type": "iothread", "id": IOTHREAD })).await?;
        for (k, i) in nics.iter().enumerate() {
            self.compare_packets(&handle, *i, host, links.mirror[k], links.compare[k])
                .await?;
        }

        let params = json!({
            "tls-creds": TLS, "tls-hostname": host, "x-checkpoint-delay": CHECKPOINT_MS,
            "max-bandwidth": 0,
        });
        set_migration(qmp, true, params).await?;
        let uri = tcp_uri(host, links.migrate);
        qmp_call(qmp.migrate(&uri), "QMP migrate").await?;
        let deadline = tokio::time::Instant::now() + SEED_MEMORY_TIMEOUT;
        let cancelled = || opts.cancel.as_ref().is_some_and(|c| *c.borrow());
        let info = wait_or_cancel(qmp, id, deadline, SEED_MEMORY_TIMEOUT, |s| {
            cancelled() || s.is_finished() || *s == MigrationState::PreSwitchover
        })
        .await?;
        if cancelled() {
            return Err(DriverError::Migration(MIRROR_CANCELLED.into()));
        }
        if info.state != MigrationState::PreSwitchover {
            migration_result(info)?;
            return Err(DriverError::Migration(
                "the memory copy ended before the switch".into(),
            ));
        }
        // 손님이 멈춘 지금 미러를 끝내고 replication으로 바꾼다. 도는 동안 바꾸면 그 사이의 쓰기를 잃는다.
        let mirrored: Vec<usize> = (0..disks.len()).collect();
        complete_mirrors(qmp, &mirrored).await?;
        for disk in &disks {
            park(qmp, disk).await?;
            let node = quorum(disk.n, &disk.node);
            qmp_call(qmp.blockdev_add(node), "QMP blockdev-add").await?;
            unpark(qmp, disk, &format!("ft-q{}", disk.n)).await?;
            let change =
                json!({ "parent": format!("ft-q{}", disk.n), "node": format!("ft-rep{}", disk.n) });
            ask_qmp(qmp, "x-blockdev-change", change).await?;
        }
        qmp_call(qmp.migrate_continue(), "QMP migrate-continue").await?;

        let deadline = tokio::time::Instant::now() + SETTLE_TIMEOUT;
        loop {
            if colo_mode(qmp).await?
                && qmp_call(qmp.query_status(), "QMP query-status").await? == RunState::Running
            {
                return Ok(());
            }
            let info = qmp_call(qmp.query_migrate(), "QMP query-migrate").await?;
            if info.state.is_finished() {
                migration_result(info)?;
                return Err(DriverError::Migration(
                    "the standby did not start with the VM".into(),
                ));
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(DriverError::Timeout("the standby to start with the VM"));
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// NIC 하나의 필터: 들어오는 것은 보조에도 보내고, 나가는 것은 두 쪽을 견준 뒤 내보낸다.
    async fn compare_packets(
        &self,
        handle: &VmHandle,
        i: usize,
        host: &str,
        mirror: u16,
        compare: u16,
    ) -> Result<(), DriverError> {
        let qmp = &handle.qmp;
        packet_link(qmp, format!("ft-mirror{i}"), host, mirror, false).await?;
        packet_link(qmp, format!("ft-secondary{i}"), host, compare, false).await?;
        let label = self.running_process_label(handle);
        for (near, far) in [
            (format!("ft-guest{i}"), format!("ft-primary{i}")),
            (format!("ft-release{i}"), format!("ft-compared{i}")),
        ] {
            let pair = std::os::unix::net::UnixStream::pair;
            let (a, b) = crate::selinux::with_socket_label(label.as_deref(), pair)?;
            for (name, end) in [(near, a), (far, b)] {
                qmp_call(qmp.getfd(&name, end.into()), "QMP getfd").await?;
                let addr = json!({ "type": "fd", "data": { "str": name } });
                let backend =
                    json!({ "type": "socket", "data": { "addr": addr, "server": false } });
                ask_qmp(
                    qmp,
                    "chardev-add",
                    json!({ "id": name, "backend": backend }),
                )
                .await?;
            }
        }
        // 넘겨받은 적이 있는 VM은 순번을 고치는 필터보다 앞에 두어야 두 쪽이 같은 패킷을 본다.
        let objects = ours(qmp, "qom-list", json!({ "path": "/objects" }), "name").await?;
        let rewriter = format!("{REWRITER}{i}");
        let rewritten = objects.contains(&rewriter);
        for (kind, id, queue, dev) in [
            (
                "filter-mirror",
                format!("ft-m{i}"),
                "tx",
                ("outdev", format!("ft-mirror{i}")),
            ),
            (
                "filter-redirector",
                format!("ft-r{i}"),
                "rx",
                ("indev", format!("ft-release{i}")),
            ),
            (
                "filter-redirector",
                format!("ft-g{i}"),
                "rx",
                ("outdev", format!("ft-guest{i}")),
            ),
        ] {
            let mut args = filter(kind, id, i, queue, Some(dev));
            if rewritten {
                args["insert"] = json!("before");
                args["position"] = json!(format!("id={rewriter}"));
            }
            add_object(qmp, args).await?;
        }
        let compare = json!({
            "qom-type": "colo-compare", "id": format!("ft-cmp{i}"), "vnet_hdr_support": true,
            "primary_in": format!("ft-primary{i}"), "secondary_in": format!("ft-secondary{i}"),
            "outdev": format!("ft-compared{i}"), "iothread": IOTHREAD,
        });
        add_object(qmp, compare).await
    }

    /// 손님이 돌고 있으면 멈춘 채 `change`를 하고 잇는다. 그 사이 데몬이 죽어도 다시 붙을 때 이어진다([`PAUSED_MARK`]).
    async fn halted(
        &self,
        id: Uuid,
        handle: &VmHandle,
        change: impl Future<Output = Result<(), DriverError>>,
    ) -> Result<(), DriverError> {
        let qmp = &handle.qmp;
        let state = qmp_call(qmp.query_status(), "QMP query-status").await?;
        if state != RunState::Running {
            return change.await;
        }
        let mark = handle.paths.dir.join(PAUSED_MARK);
        self.pausing.lock().unwrap().insert(id);
        let changed = async {
            std::fs::write(&mark, b"")?;
            qmp_call(qmp.stop(), "QMP stop").await?;
            change.await
        }
        .await;
        let continued = qmp_call(qmp.cont(), "QMP cont").await;
        self.pausing.lock().unwrap().remove(&id);
        if continued.is_ok() {
            remove_if_exists(&mark)?;
        }
        changed.and(continued)
    }

    /// 주에서 이중화를 걷고 보통 VM으로 되돌린다. 어느 단계에서 끊겼든 남은 것을 이름으로 찾아 치우므로 여러 번 불러도 같다.
    pub async fn unprotect(&self, id: Uuid) -> Result<(), DriverError> {
        let handle = self.running_handle(id)?;
        if handle.paths.dir.join(SECONDARY_MARK).exists() {
            return Err(DriverError::InvalidSpec(format!(
                "VM {id} is a standby on this node"
            )));
        }
        if self.has_unmerged_overlays(id) {
            return Err(DriverError::InvalidSpec(format!(
                "ft_unmerged: the last failover of VM {id} is not merged into its disks yet"
            )));
        }
        let qmp = &handle.qmp;
        let objects = ours(qmp, "qom-list", json!({ "path": "/objects" }), "name").await?;
        if !objects.iter().any(|o| o == TLS) {
            return Ok(());
        }
        // 한 단계가 실패해도 나머지를 치운다. TLS 객체를 마지막에 지우므로 남은 것이 있으면 다시 부를 수 있다.
        let mut failed: Option<DriverError> = None;
        let mut note = |what: &str, r: Result<(), DriverError>| {
            if let Err(e) = r {
                tracing::warn!(%id, step = what, error = %e, "cannot take down a part of fault tolerance");
                failed.get_or_insert(e);
            }
        };
        // 답이 없는 상대에 묶인 쓰기를 먼저 놓아준다. 하지 않으면 노드를 떼는 명령이 함께 묶인다.
        note("yank", yank(qmp).await);
        let state = qmp_call(qmp.query_migrate(), "QMP query-migrate")
            .await?
            .state;
        let paired = colo_mode(qmp).await?;
        if !paired && state != MigrationState::None && !state.is_finished() {
            note("migration", cancel_and_wait(qmp).await.map(drop));
        }
        note("mirror", clear_jobs(qmp, &[MIRROR_JOB_PREFIX]).await);
        // 미러가 남기는 것. 없으면 QEMU가 없다고 답한다.
        let _ = tokio::time::timeout(QMP_TIMEOUT, qmp.object_del(NBD_TLS_ID)).await;

        let nodes = qmp_call(qmp.query_block_nodes(), "QMP query-named-block-nodes").await?;
        let has = |name: &str| nodes.iter().any(|n| n.node_name == name);
        let disks = disks(qmp).await?;
        for disk in &disks {
            let (q, rep, net) = (
                format!("ft-q{}", disk.n),
                format!("ft-rep{}", disk.n),
                format!("ft-net{}", disk.n),
            );
            if has(&rep) {
                // 아직 끼우지 않았으면 QEMU가 그런 자식이 없다고 답한다.
                let change = json!({ "parent": q, "child": "children.1" });
                match ask_qmp(qmp, "x-blockdev-change", change).await {
                    Ok(_) | Err(DriverError::Qmp(QmpError::Command { .. })) => {}
                    Err(e) => note("quorum child", Err(e)),
                }
                note(
                    "replication",
                    qmp_call(qmp.blockdev_del(&rep), "QMP blockdev-del").await,
                );
            }
            if has(&net) {
                note(
                    "nbd",
                    qmp_call(qmp.blockdev_del(&net), "QMP blockdev-del").await,
                );
            }
        }
        // 견주는 것을 먼저 없애야 그것이 쥔 필터의 통로와 스레드를 지울 수 있다.
        let mut left: Vec<&String> = objects
            .iter()
            .filter(|o| *o != TLS && !o.starts_with(REWRITER))
            .collect();
        left.sort_by_key(|o| (*o == IOTHREAD, !o.starts_with("ft-cmp")));
        for object in left {
            note(
                object,
                qmp_call(qmp.object_del(object), "QMP object-del").await,
            );
        }
        if paired {
            let lost = ask_qmp(qmp, "x-colo-lost-heartbeat", json!({})).await;
            note("colo", lost.map(drop));
        }
        note("continue", settle_alone(qmp, true).await);
        for chardev in ours(qmp, "query-chardev", json!({}), "label").await? {
            let remove = ask_qmp(qmp, "chardev-remove", json!({ "id": chardev })).await;
            note("chardev", remove.map(drop));
        }
        if disks
            .iter()
            .any(|d| has(&format!("ft-q{}", d.n)) || has(&format!("ft-gap{}", d.n)))
        {
            let back = self.halted(id, &handle, async {
                for disk in &disks {
                    self.drop_quorum(qmp, disk).await?;
                }
                Ok(())
            });
            note("disks", back.await);
        }
        let caps = [
            ("x-colo", false),
            ("return-path", false),
            ("pause-before-switchover", false),
        ];
        let caps = qmp.migrate_set_capabilities(&caps);
        note(
            "capabilities",
            qmp_call(caps, "QMP migrate-set-capabilities").await,
        );
        match failed {
            Some(e) => Err(e),
            None => qmp_call(qmp.object_del(TLS), "QMP object-del").await,
        }
    }

    /// 이 노드가 혼자 이어 간다. 기록에서 이긴 뒤에만 부른다. 끊긴 뒤 다시 불러도 같다. 보조였으면 덧씌움이 남으므로 이어서
    /// [`Self::merge`]를 부른다.
    pub async fn take_over(&self, vm: &VmRuntimeSpec) -> Result<(), DriverError> {
        let handle = self.running_handle(vm.id)?;
        let mark = handle.paths.dir.join(SECONDARY_MARK);
        if mark.exists() {
            self.promote(vm, &handle).await?;
            return Ok(remove_if_exists(&mark)?);
        }
        // 묶여 있던 패킷은 짝을 풀 때 나가므로 먼저 연다.
        self.gate(vm, Gate::Open).await?;
        if self.has_unmerged_overlays(vm.id) {
            return Ok(());
        }
        self.unprotect(vm.id).await
    }

    async fn promote(&self, vm: &VmRuntimeSpec, handle: &VmHandle) -> Result<(), DriverError> {
        let (id, qmp) = (vm.id, &handle.qmp);
        if !self.has_unmerged_overlays(id) {
            yank(qmp).await?;
            // 하던 체크포인트를 놓아야 손님의 상태와 디스크가 더 바뀌지 않는다. 알림을 놓쳤으면(다시 붙은 데몬) 다 기다린다.
            let left = async {
                while !handle.colo_left.load(Ordering::Relaxed) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            };
            let _ = tokio::time::timeout(LEAVE_TIMEOUT, left).await;
            // 살아 있는 옛 주가 이 노드의 디스크에 더 쓰지 못하게 한다. 이미 껐으면 QEMU가 켜져 있지 않다고 답한다.
            match qmp_call(qmp.nbd_server_stop(), "QMP nbd-server-stop").await {
                Ok(()) | Err(DriverError::Qmp(QmpError::Command { .. })) => {}
                Err(e) => return Err(e),
            }
            // QEMU는 넘어갈 때 덧씌움 둘을 스스로 디스크로 합치고 곧바로 갈아탄다. 그 뒤의 쓰기까지 디스크에 있으면 덧씌움을 다시 합칠 수
            // 없으므로, 손님의 새 쓰기는 한 겹 위에 따로 받는다. `stop`은 모든 노드를 비운다(flush).
            qmp_call(qmp.stop(), "QMP stop").await?;
            for disk in &disks(qmp).await? {
                let (gap, top) = (format!("ft-gap{}", disk.n), format!("ft-top{}", disk.n));
                match has_node(qmp, &gap).await? {
                    true => set_drive(qmp, disk.n, &gap).await?,
                    false => park(qmp, disk).await?,
                }
                if !has_node(qmp, &top).await? {
                    let [_, _, path] = overlay_paths(&self.overlay_dir(id), disk.n);
                    let below = format!("ft-q{}", disk.n);
                    self.add_overlay(id, handle, &path, &top, &below).await?;
                }
                unpark(qmp, disk, &top).await?;
            }
            let dir = self.overlay_dir(id);
            std::fs::File::create(dir.join(TAKEN_MARK))?.sync_all()?;
            std::fs::File::open(&dir)?.sync_all()?;
        }
        for object in ours(qmp, "qom-list", json!({ "path": "/objects" }), "name").await? {
            if object.starts_with("ft-in") || object.starts_with("ft-out") {
                qmp_call(qmp.object_del(&object), "QMP object-del").await?;
            }
        }
        // 손님이 이어지자마자 내는 GARP가 나가게 먼저 연다.
        self.gate(vm, Gate::Open).await?;
        if colo_mode(qmp).await? {
            ask_qmp(qmp, "x-colo-lost-heartbeat", json!({})).await?;
        }
        settle_alone(qmp, false).await
    }

    /// 이긴 보조의 덧씌움을 도는 채로 디스크에 합치고 보통 VM으로 되돌린다. 할 것이 없거나 끊긴 뒤 다시 불러도 된다. 덧씌움 파일은 남긴다
    /// ([`Self::discard_overlays`]).
    pub async fn merge(&self, id: Uuid) -> Result<(), DriverError> {
        let handle = self.running_handle(id)?;
        let qmp = &handle.qmp;
        if handle.paths.dir.join(SECONDARY_MARK).exists() {
            return Err(DriverError::InvalidSpec(format!(
                "VM {id} has not taken over on this node"
            )));
        }
        if !self.has_unmerged_overlays(id) {
            return self.unprotect(id).await;
        }
        let deadline = tokio::time::Instant::now() + MERGE_TIMEOUT;
        let disks = disks(qmp).await?;
        // 합치는 동안의 쓰기는 노드의 상태를 두는 디스크에 쌓인다. 그 디스크가 차면 클러스터 저장소까지 멈추므로, 차기 전에 손님을 멈추고 합친다.
        let short = || bytes_left(&self.overlay_dir(id)).is_ok_and(|left| left < MERGE_ROOM);
        let caught_up = self.catch_up(qmp, &disks, deadline, &short).await?;
        // 갈아탄 뒤 표시를 지우기까지 손님이 쓰면 안 된다. 그 사이 노드가 죽으면 다음에 켤 때 덧씌움이 새 쓰기를 덮는다.
        self.halted(id, &handle, async {
            let jobs = match caught_up {
                Some(jobs) => jobs,
                None => {
                    tracing::warn!(%id, "little space is left for the writes since the failover; holding the VM until they are merged");
                    let all = self.catch_up(qmp, &disks, deadline, &|| false).await?;
                    all.unwrap_or_default()
                }
            };
            for job in &jobs {
                qmp_call(qmp.job_complete(job), "QMP job-complete").await?;
            }
            wait_commits(qmp, &jobs, deadline, JobInfo::is_concluded, &|| false).await?;
            for job in &jobs {
                qmp_call(qmp.job_dismiss(job), "QMP job-dismiss").await?;
            }
            for disk in &disks {
                release_node(qmp, &format!("ft-top{}", disk.n)).await?;
                self.drop_quorum(qmp, disk).await?;
            }
            // 멈춘 VM의 `stop`은 모든 노드를 비우기만 한다(flush).
            qmp_call(qmp.stop(), "QMP stop").await?;
            self.clear_taken(id)
        })
        .await?;
        self.unprotect(id).await
    }

    /// 덧씌움을 디스크로 옮기는 작업을 (처음부터) 시작해 다 따라잡기를 기다리고, 갈아탈 작업들을 돌려준다. `stop`이 참이 되면 그만두고
    /// `None`이다.
    async fn catch_up(
        &self,
        qmp: &QmpClient,
        disks: &[Disk],
        deadline: tokio::time::Instant,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<Vec<String>>, DriverError> {
        let mut jobs = Vec::new();
        for disk in disks {
            if stop() {
                return Ok(None);
            }
            // QEMU가 하는 합치기는 보이지 않는다. 끝나 갈아타면 그 노드를 쓰는 곳이 없어져 지워진다.
            let active = format!("ft-active{}", disk.n);
            while !release_node(qmp, &active).await? {
                if stop() {
                    return Ok(None);
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(DriverError::Timeout("QEMU to merge the overlays"));
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            release_node(qmp, &format!("ft-hidden{}", disk.n)).await?;
            // 앞선 회차가 이미 갈아탔으면 지워진다. 그때 다시 합치면 그 뒤의 쓰기를 덮는다.
            let (job, top) = (format!("ft-merge{}", disk.n), format!("ft-top{}", disk.n));
            clear_jobs(qmp, &[&job]).await?;
            if !release_node(qmp, &top).await? {
                let args = json!({
                    "job-id": job, "device": top, "base-node": format!("ft-q{}", disk.n),
                    "auto-dismiss": false,
                });
                ask_qmp(qmp, "block-commit", args).await?;
                jobs.push(job);
            }
        }
        let ready = wait_commits(qmp, &jobs, deadline, JobInfo::is_ready, stop).await?;
        Ok(ready.then_some(jobs))
    }

    /// 꺼진 VM의 덧씌움을 디스크에 합친다. 이긴 뒤 다 합치기 전에 QEMU나 노드가 죽은 것이다. 합칠 것이 없으면 아무것도 하지 않는다.
    pub async fn merge_offline(&self, vm: &VmRuntimeSpec) -> Result<(), DriverError> {
        let id = vm.id;
        let paths = self.paths(id)?;
        if self.handle(id).is_some() || liveness(&paths.pidfile) != Liveness::Dead {
            return Err(DriverError::InvalidSpec(format!(
                "VM {id} is running on this node"
            )));
        }
        let dir = self.overlay_dir(id);
        // 폴더는 합쳤다고 기록한 뒤에만 지운다. 없으면 잃은 것이지 합친 것이 아니다.
        if !dir.join(SEAT_FILE).exists() {
            return Err(DriverError::InvalidSpec(format!(
                "ft_unmerged: the changes since the last failover of VM {id} are gone from {}",
                dir.display()
            )));
        }
        if !self.has_unmerged_overlays(id) {
            return Ok(());
        }
        let each = || {
            let overlays = |(i, disk)| (disk, overlay_paths(&dir, slot(vm, i)));
            vm.disks.iter().enumerate().map(overlays)
        };
        // 디스크를 건드리기 전에 모두 성한지 본다. 덧씌움은 가둔 QEMU가 쓴 파일이고 여기는 root이므로, 머리말이 가리키는 다른 파일을 열기
        // 전에 거절하거나(데이터 파일) 지운다(아래 이미지).
        for (disk, paths) in each() {
            if disk.format == ImageFormat::Qcow2 {
                crate::storage::refuse_external_data(&disk.path).await?;
            }
            for path in paths {
                check_overlay(&path).await?;
            }
        }
        for (disk, [hidden, active, top]) in each() {
            let (disk, format) = (disk.path.as_path(), format_name(disk.format));
            // 덧씌움마다 아래 것을 적어 넣고 합친다. 위의 것이 그대로 남으므로 끊겨도 처음부터 다시 하면 된다.
            for (overlay, below, format) in [
                (&active, hidden.as_path(), "qcow2"),
                (&hidden, disk, format),
                (&top, disk, format),
            ] {
                set_below(overlay, Some((below, format))).await?;
                let commit = ["commit", "-q", "-d", "-f", "qcow2"].map(AsRef::as_ref);
                qemu_img(&[&commit[..], &[overlay.as_os_str()]].concat()).await?;
            }
        }
        self.clear_taken(id)
    }

    /// 합치기를 기록한 뒤 덧씌움 파일을 지운다.
    pub fn discard_overlays(&self, id: Uuid) -> Result<(), DriverError> {
        if self.has_unmerged_overlays(id) {
            return Err(DriverError::InvalidSpec(format!(
                "ft_unmerged: the last failover of VM {id} is not merged into its disks yet"
            )));
        }
        match std::fs::remove_dir_all(self.overlay_dir(id)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    fn clear_taken(&self, id: Uuid) -> Result<(), DriverError> {
        let dir = self.overlay_dir(id);
        remove_if_exists(&dir.join(TAKEN_MARK))?;
        Ok(std::fs::File::open(&dir)?.sync_all()?)
    }

    /// 장치를 `ft-q`에서 디스크로 되돌린다. 손님이 멈춰 있어야 하고, 끊긴 뒤 다시 불러도 된다.
    async fn drop_quorum(&self, qmp: &QmpClient, disk: &Disk) -> Result<(), DriverError> {
        let gap = format!("ft-gap{}", disk.n);
        match has_node(qmp, &gap).await? {
            true => set_drive(qmp, disk.n, &gap).await?,
            false => park(qmp, disk).await?,
        }
        let q = format!("ft-q{}", disk.n);
        if has_node(qmp, &q).await? {
            qmp_call(qmp.blockdev_del(&q), "QMP blockdev-del").await?;
        }
        // 보조였으면 합친 뒤의 replication이 디스크를 쥐고 있다.
        release_node(qmp, &format!("ft-rep{}", disk.n)).await?;
        unpark(qmp, disk, &disk.node).await
    }

    /// 살아 있는데 QMP로 다루지 못하는 QEMU에 다시 붙는다.
    pub async fn reattach(&self, id: Uuid) -> Result<(), DriverError> {
        if self.handle(id).is_none() {
            let paths = self.paths(id)?;
            if liveness(&paths.pidfile) == Liveness::Dead {
                return Err(DriverError::NotRunning(id));
            }
            tokio::time::timeout(ATTACH_TIMEOUT, self.attach(id, paths, false))
                .await
                .map_err(|_| DriverError::Timeout("reattach to running QEMU"))??;
            tracing::info!(%id, "reattached to running VM");
        }
        self.continue_if_left_stopped(id).await
    }

    /// 이 노드의 QEMU가 짝과 떨어졌다고 알렸는지([`FtProgress::left`]). QEMU에 묻지 않는다. 돌지 않으면 오류다.
    pub fn has_left(&self, id: Uuid) -> Result<bool, DriverError> {
        Ok(self.running_handle(id)?.colo_left.load(Ordering::Relaxed))
    }

    /// 도는 VM이 이중화용 QEMU로 떴는지. 일반 QEMU로 뜬 VM은 짝의 QEMU와 상태가 맞지 않아 다시 시작해야 한다.
    pub async fn can_pair(&self, id: Uuid) -> Result<bool, DriverError> {
        let handle = self.running_handle(id)?;
        let package = qmp_call(handle.qmp.query_package(), "QMP query-version").await?;
        // packaging/qemu-ft/build.sh의 `--with-pkgversion`
        Ok(package.starts_with("orbivisor-"))
    }

    /// 짝으로 도는지와 손님이 나아간 만큼. 주와 보조 어느 쪽에서든 부른다.
    pub async fn progress(&self, id: Uuid) -> Result<FtProgress, DriverError> {
        let handle = self.running_handle(id)?;
        Ok(FtProgress {
            colo: colo_mode(&handle.qmp).await?,
            left: handle.colo_left.load(Ordering::Relaxed),
            vcpu_ns: vcpu_time(&handle.qmp, handle.pid).await?,
            overlay_left: match bytes_left(&self.overlay_dir(id)) {
                Ok(left) => Some(left),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e.into()),
            },
        })
    }
}

fn bytes_left(dir: &Path) -> std::io::Result<u64> {
    let st = rustix::fs::statvfs(dir)?;
    Ok(st.f_bavail.saturating_mul(st.f_frsize))
}

/// FT의 통로를 모두 끊는다. QEMU는 상대가 사라진 것을 스스로 알지 못해 답을 끝없이 기다릴 수 있다.
async fn yank(qmp: &QmpClient) -> Result<(), DriverError> {
    let all = ask_qmp(qmp, "query-yank", json!({})).await?;
    let ours: Vec<Value> = all
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| {
            let name = i["node-name"].as_str().or(i["id"].as_str());
            i["type"] == "migration"
                || name.is_some_and(|n| n.starts_with(PREFIX) || n.starts_with(MIRROR_JOB_PREFIX))
        })
        .cloned()
        .collect();
    if ours.is_empty() {
        return Ok(());
    }
    ask_qmp(qmp, "yank", json!({ "instances": ours }))
        .await
        .map(drop)
}

/// 짝을 푼 손님이 다시 돌기를 기다린다. `may_pause`면 멈춰 있는 것(사용자가 멈춘 VM)도 받는다.
async fn settle_alone(qmp: &QmpClient, may_pause: bool) -> Result<(), DriverError> {
    let deadline = tokio::time::Instant::now() + SETTLE_TIMEOUT;
    loop {
        let paired = colo_mode(qmp).await?;
        let state = qmp_call(qmp.query_status(), "QMP query-status").await?;
        match state {
            RunState::Running | RunState::Shutdown if !paired => return Ok(()),
            RunState::Paused if !paired && may_pause => return Ok(()),
            _ if tokio::time::Instant::now() >= deadline => {
                tracing::warn!(
                    ?state,
                    paired,
                    "continuing the VM left stopped by fault tolerance"
                );
                return qmp_call(qmp.cont(), "QMP cont").await;
            }
            _ => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    }
}

/// 디스크 `disk{n}`의 덧씌움을 아래부터: 주가 덮어쓰기 전의 내용, 보조 손님의 쓰기, 이긴 뒤 손님의 쓰기
fn overlay_paths(dir: &Path, n: usize) -> [PathBuf; 3] {
    ["hidden", "active", "top"].map(|kind| dir.join(format!("disk{n}-{kind}.qcow2")))
}

fn slot(vm: &VmRuntimeSpec, i: usize) -> usize {
    vm.hotplug.as_ref().map_or(i, |l| l.disk_slot(i))
}

async fn has_node(qmp: &QmpClient, name: &str) -> Result<bool, DriverError> {
    let nodes = qmp_call(qmp.query_block_nodes(), "QMP query-named-block-nodes").await?;
    Ok(nodes.iter().any(|n| n.node_name == name))
}

/// 쓰는 곳이 없는 노드를 지운다. 아직 쓰이면 `false`, 이미 없으면 `true`
async fn release_node(qmp: &QmpClient, name: &str) -> Result<bool, DriverError> {
    if !has_node(qmp, name).await? {
        return Ok(true);
    }
    match qmp_call(qmp.blockdev_del(name), "QMP blockdev-del").await {
        Ok(()) => Ok(true),
        Err(DriverError::Qmp(QmpError::Command { .. })) => Ok(false),
        Err(e) => Err(e),
    }
}

/// `stop`이 참이 되어 그만두면 거짓이다.
async fn wait_commits(
    qmp: &QmpClient,
    ids: &[String],
    deadline: tokio::time::Instant,
    until: fn(&JobInfo) -> bool,
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<bool, DriverError> {
    loop {
        let jobs = query_jobs(qmp).await?;
        let mut done = true;
        for id in ids {
            let job = jobs.iter().find(|j| &j.id == id);
            let failed = match job {
                Some(job) if job.is_concluded() => job.error.clone(),
                Some(_) => None,
                None => Some("the job is gone".into()),
            };
            if let Some(why) = failed {
                return Err(DriverError::Migration(format!(
                    "merging the overlays of the last failover failed: {why}"
                )));
            }
            done &= job.is_some_and(until);
        }
        if done {
            return Ok(true);
        }
        if stop() {
            return Ok(false);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(DriverError::Timeout("the overlays to be merged"));
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// 덧씌움 이미지가 성한지. QEMU가 죽으면 새는 자리는 남을 수 있다(`qemu-img check`의 3).
async fn check_overlay(path: &Path) -> Result<(), DriverError> {
    let damaged = |why: String| {
        DriverError::InvalidSpec(format!("ft_unmerged: {} is damaged: {why}", path.display()))
    };
    let clean = async {
        crate::storage::refuse_external_data(path).await?;
        // `check`는 아래 이미지도 연다.
        set_below(path, None).await
    };
    clean.await.map_err(|e| damaged(e.to_string()))?;
    let check = tokio::process::Command::new("qemu-img")
        .args(["check", "-q", "-f", "qcow2"])
        .arg(path)
        .output();
    let out = check.await?;
    if matches!(out.status.code(), Some(0 | 3)) {
        return Ok(());
    }
    let why = String::from_utf8_lossy(&out.stderr);
    Err(damaged(why.trim().into()))
}

/// 덧씌움의 머리말에 아래 이미지를 적는다(없으면 지운다). 앞서 적혀 있던 것은 열지 않는다.
async fn set_below(overlay: &Path, below: Option<(&Path, &str)>) -> Result<(), DriverError> {
    let rebase = ["rebase", "-q", "-u", "-f", "qcow2"].map(AsRef::as_ref);
    let (path, format) = below.map_or((Path::new(""), None), |(p, f)| (p, Some(f)));
    let mut args = rebase.to_vec();
    if let Some(format) = format {
        args.extend(["-F".as_ref(), format.as_ref()] as [&std::ffi::OsStr; 2]);
    }
    args.extend(["-b".as_ref(), path.as_os_str(), overlay.as_os_str()]);
    qemu_img(&args).await.map(drop)
}

fn format_name(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Qcow2 => "qcow2",
        ImageFormat::Raw => "raw",
    }
}

async fn virtual_size(disk: &RuntimeDisk) -> Result<u64, DriverError> {
    if disk.kind == DiskKind::Rbd {
        return Err(DriverError::InvalidSpec(
            "fault tolerance needs a separate disk on each node".into(),
        ));
    }
    let info = ["info", "--output=json", "-f", format_name(disk.format)].map(AsRef::as_ref);
    let out = qemu_img(&[&info[..], &[disk.path.as_os_str()]].concat()).await?;
    let info: Value = serde_json::from_slice(&out).unwrap_or_default();
    info["virtual-size"].as_u64().ok_or_else(|| {
        DriverError::InvalidSpec(format!("cannot read the size of {}", disk.path.display()))
    })
}

async fn qemu_img(args: &[&std::ffi::OsStr]) -> Result<Vec<u8>, DriverError> {
    let out = tokio::process::Command::new("qemu-img")
        .args(args)
        .output()
        .await?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    Err(DriverError::InvalidSpec(format!(
        "qemu-img failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    )))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use orbivisor_types::vm::Arch;

    use super::*;

    /// `--version`·`-object help`·`-drive format=help`에 답하는 가짜 QEMU
    fn fake(dir: &Path, version: &str, objects: &str, formats: &str) -> PathBuf {
        let path = dir.join(format!("qemu-{version}-{}", objects.len() + formats.len()));
        let script = format!(
            "#!/bin/sh\ncase \"$*\" in\n*--version*) echo 'QEMU emulator version {version} (x)';;\n\
             *'-object help'*) printf '{objects}';;\n*format=help*) echo 'Supported formats: {formats}';;\n\
             *) exit 1;;\nesac\n"
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[tokio::test]
    async fn probe_reports_why() {
        let tmp = tempfile::tempdir().unwrap();
        let objects = "  colo-compare\\n  filter-mirror\\n  filter-rewriter\\n";
        let good = fake(tmp.path(), "11.1.2", objects, "raw replication qcow2");
        let ask = async |accel, qemu: Option<PathBuf>, allow| {
            let mut host = HostProfile::debian(Arch::X86_64, accel);
            host.ft_qemu = qemu;
            probe(&host, allow).await
        };
        let ready = ask(Accel::Kvm, Some(good.clone()), false).await;
        assert_eq!(
            ready,
            NodeFt {
                ready: true,
                reason: None,
                qemu: Some("11.1.2 (x)".into()),
                emulated: false
            }
        );
        let emulated = ask(Accel::Tcg, Some(good.clone()), true).await;
        assert!(emulated.ready && emulated.emulated);

        let missing = tmp.path().join("none");
        let old = fake(tmp.path(), "11.0.3", objects, "raw replication");
        let no_disk = fake(tmp.path(), "11.1.2", objects, "raw qcow2");
        let no_net = fake(tmp.path(), "11.1.2", "  iothread\\n", "raw replication");
        for (accel, qemu, allow, why) in [
            (
                Accel::Tcg,
                Some(good.clone()),
                false,
                "hardware virtualization",
            ),
            // 보조의 손님이 멈춘 채 도는 것으로 보인다.
            (Accel::Hvf, Some(good), true, "hardware virtualization"),
            (Accel::Kvm, None, false, "orbivisor-qemu-ft"),
            (Accel::Kvm, Some(missing), false, "orbivisor-qemu-ft"),
            (Accel::Kvm, Some(old), false, "11.0.3"),
            (Accel::Kvm, Some(no_disk), false, "replication"),
            (Accel::Kvm, Some(no_net), false, "colo-compare"),
        ] {
            let got = ask(accel, qemu, allow).await;
            assert!(!got.ready && !got.emulated, "{why}");
            let reason = got.reason.unwrap_or_default();
            assert!(reason.contains(why), "{why}: {reason}");
        }
    }
}
