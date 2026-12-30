//! `orbivisorctl ceph …`와 `node disks`: Orbivisor가 노드에 설치·구성하는 Ceph(부트스트랩, mon·mgr·OSD 더하기,
//! 풀 만들기와 등록, 클라이언트 꾸러미, 상태). 바꾸는 명령은 Task를 만들고 기본으로 끝날 때까지 기다린다.

use std::collections::BTreeSet;
use std::io::{BufRead, Write};

use anyhow::{Context, bail};
use clap::{Args, Subcommand};
use orbivisor_types::ceph::{
    CephFsReport, CephRecovery, CephReport, CephStatusView, DiskState, NodeDisk,
};
use serde_json::{Value, json};

use crate::ceph_s3::{RgwCmd, S3Cmd};
use crate::client::{CEPH_WAIT, Client, seg};
use crate::output::{bytes, cell, json as print_json, table};

#[derive(Subcommand)]
pub(crate) enum CephCmd {
    /// 노드 NODE에 Ceph 패키지를 apt(RHEL 계열은 dnf)로 설치하고 첫 모니터·매니저를 구성한다. 실패하면 같은 노드로 다시 실행해 이어서
    /// 진행한다.
    Init {
        node: String,
        /// 모니터와 클라이언트의 네트워크(CIDR). 없으면 노드 주소가 속한 인터페이스의 네트워크
        #[arg(long)]
        public_network: Option<String>,
        /// OSD 복제 트래픽 네트워크(CIDR)
        #[arg(long)]
        cluster_network: Option<String>,
        /// Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// Ceph 상태(health와 검사, 모니터 정족수, 매니저, OSD, PG, 사용량, 풀)
    Status,
    /// 모니터(3이나 5개 권장)
    Mon {
        #[command(subcommand)]
        cmd: MonCmd,
    },
    /// 매니저(하나가 active, 나머지는 standby)
    Mgr {
        #[command(subcommand)]
        cmd: MgrCmd,
    },
    /// OSD(노드의 디스크 하나에 하나, ceph-volume LVM·BlueStore)
    Osd {
        #[command(subcommand)]
        cmd: OsdCmd,
    },
    /// Ceph 풀을 생성해 Orbivisor RBD 스토리지 풀로 등록한다.
    Pool {
        #[command(subcommand)]
        cmd: CephPoolCmd,
    },
    /// CephFS 파일 시스템(계획 194 — ISO·백업·VM 디스크를 두는 공유 스토리지 풀)
    Fs {
        #[command(subcommand)]
        cmd: CephFsCmd,
    },
    /// CephFS의 메타데이터 서버(하나가 active, 나머지는 standby)
    Mds {
        #[command(subcommand)]
        cmd: MdsCmd,
    },
    /// S3 오브젝트 스토리지(계획 195)
    S3 {
        #[command(subcommand)]
        cmd: S3Cmd,
    },
    /// S3 게이트웨이를 실행하는 노드(계획 195)
    Rgw {
        #[command(subcommand)]
        cmd: RgwCmd,
    },
    /// RBD 풀만 사용하는 노드(데몬이 없는 노드)의 Ceph 클라이언트 패키지
    Client {
        #[command(subcommand)]
        cmd: CephClientCmd,
    },
    /// Ceph 데몬을 한 노드씩 재시작한다: 모니터 노드마다(정족수가 모두 복구될 때까지) → 매니저 노드마다 → OSD 노드마다(noout을 설정하고
    /// PG가 모두 active+clean이 될 때까지) → MDS와 S3 게이트웨이. `--upgrade`면 노드마다 먼저 Ceph 패키지를 저장소의 새 버전으로 업그레이드한다.
    Restart {
        #[arg(long)]
        upgrade: bool,
        /// 확인을 생략한다(터미널이 아니면 있어야 한다).
        #[arg(long)]
        yes: bool,
        /// Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// CRUSH 계층을 노드 레이블 `room`·`row`·`rack`대로 구성(계획 131-2). 명령이 없으면 호스트마다 현재 위치 → 레이블이 지정한
    /// 위치를 표시한다.
    Crush {
        #[command(subcommand)]
        cmd: Option<CephCrushCmd>,
    },
    /// 노드가 RBD 풀에 연결하는 클라이언트 키(계획 131-3). 명령이 없으면 현재 이름과 삭제하지 않은 이전 이름을 표시한다.
    Key {
        #[command(subcommand)]
        cmd: Option<CephKeyCmd>,
    },
}

#[derive(Subcommand)]
pub(crate) enum CephKeyCmd {
    /// 현재 클라이언트 이름과 삭제하지 않은 이전 이름
    Show,
    /// 새 이름·키(`client.orbivisor-N`)로 교체한다. 켜진 VM은 이전 이름으로 계속 실행된다.
    Rotate {
        /// 확인을 생략한다(터미널이 아니면 있어야 한다).
        #[arg(long)]
        yes: bool,
        /// Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 이전 이름·키를 Ceph에서 삭제한다. 이전 이름으로 연결된 VM이 있으면 실패한다.
    Revoke {
        /// 연결된 세션을 확인하지 않고 삭제한다(그 VM은 디스크를 잃을 수 있다).
        #[arg(long)]
        force: bool,
        /// 확인을 생략한다(터미널이 아니면 있어야 한다).
        #[arg(long)]
        yes: bool,
        /// Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
}

/// `GET /ceph`의 클라이언트 키 줄들(키는 오지 않는다)
fn key_lines(view: &Value) -> Vec<String> {
    let client = &view["client"];
    let mut lines = vec![format!("client: client.{}", cell(&client["id"]))];
    if client["rotating"].as_bool() == Some(true) {
        lines.push("rotating: a new key is being added".into());
    }
    for old in client["old"].as_array().into_iter().flatten() {
        lines.push(format!("old: client.{} (not revoked)", cell(&old["id"])));
    }
    lines
}

#[derive(Subcommand)]
pub(crate) enum CephCrushCmd {
    /// 호스트마다 현재 위치와 레이블이 지정한 위치, 레이블대로 구성할 수 없는 원인
    Show,
    /// 레이블대로 호스트를 이동한다(버킷을 생성하고 이동 — 그 계층을 장애 영역으로 사용하는 풀의 데이터가 재배치된다).
    Apply {
        /// 확인을 생략한다(터미널이 아니면 있어야 한다).
        #[arg(long)]
        yes: bool,
        /// Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
}

/// CRUSH 자리 한 줄(`room=hall/rack=r1`, 비면 `default`)
fn crush_place(p: &Value) -> String {
    let parts: Vec<String> = ["room", "row", "rack"]
        .iter()
        .filter_map(|k| p[*k].as_str().map(|v| format!("{k}={v}")))
        .collect();
    if parts.is_empty() {
        "default".into()
    } else {
        parts.join("/")
    }
}

/// `ceph crush`의 표와 까닭
fn crush_lines(view: &Value) -> (Vec<Vec<String>>, Vec<String>) {
    let rows = view["hosts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|h| {
            vec![
                cell(&h["host"]),
                cell(&h["node"]),
                crush_place(&h["now"]),
                crush_place(&h["want"]),
                if h["moves"] == true { "move" } else { "ok" }.to_string(),
            ]
        })
        .collect();
    let problems = view["problems"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| format!("problem: {}", p.as_str().unwrap_or_default()))
        .collect();
    (rows, problems)
}

#[derive(Subcommand)]
pub(crate) enum MonCmd {
    /// 노드에 모니터를 추가한다(5개까지).
    Add {
        node: String,
        /// Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 노드의 모니터를 제거한다(정족수가 깨지면 거부, 마지막 모니터는 제거할 수 없음).
    Remove(DaemonRemove),
}

#[derive(Args)]
pub(crate) struct DaemonRemove {
    pub(crate) node: String,
    /// 모니터: 3개 미만으로 줄어도 제거한다. 매니저: 마지막이어도 제거한다. MDS: standby가 남지 않아도 제거한다.
    /// S3 게이트웨이: 하나만 남거나 S3를 사용할 수 없게 되어도 제거한다.
    #[arg(long)]
    pub(crate) force: bool,
    /// 확인 없이 실행한다(터미널이 아니면 필요하다).
    #[arg(long)]
    pub(crate) yes: bool,
    /// Task를 기다리지 않는다.
    #[arg(long)]
    pub(crate) no_wait: bool,
}

#[derive(Subcommand)]
pub(crate) enum MgrCmd {
    /// 노드에 (standby) 매니저를 추가한다.
    Add {
        node: String,
        /// Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 노드의 매니저를 제거한다(마지막 매니저는 `--force`).
    Remove(DaemonRemove),
}

#[derive(Subcommand)]
pub(crate) enum MdsCmd {
    /// 노드에 (standby) MDS를 추가한다.
    Add {
        node: String,
        /// Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 노드의 MDS를 제거한다(standby가 남지 않으면 `--force`, 파일 시스템이 있으면 마지막 MDS는 제거할 수 없음).
    Remove(DaemonRemove),
}

#[derive(Subcommand)]
pub(crate) enum CephFsCmd {
    /// CephFS 파일 시스템을 생성해 Orbivisor 스토리지 풀 NAME으로 등록한다. MDS가 없으면 먼저 노드 둘에 추가한다.
    Create {
        /// 파일 시스템과 스토리지 풀의 이름(Ceph 풀은 `NAME-meta`·`NAME-data`)
        #[arg(default_value = "files")]
        name: String,
        /// 복제 수 1~3(기본: min(3, OSD가 있는 호스트 수))
        #[arg(long, value_parser = clap::value_parser!(u8).range(1..=3))]
        size: Option<u8>,
        /// 이 장치 종류(hdd, ssd, nvme)의 OSD에만 저장한다.
        #[arg(long)]
        device_class: Option<String>,
        /// 사본을 분산하는 단위: host(기본), osd(테스트용), rack·row·room
        #[arg(long, value_parser = ["host", "osd", "rack", "row", "room"])]
        failure_domain: Option<String>,
        /// MDS를 추가할 노드(여러 번 지정). 없으면 MDS가 둘이 되게 여유 메모리가 많은 노드
        #[arg(long = "mds", value_name = "NODE")]
        mds: Vec<String>,
        /// Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum OsdCmd {
    /// 노드의 디스크(`/dev/sdb`나 `/dev/disk/by-id/…`) 전체에 OSD를 생성한다. 사용 가능 여부는 `node disks NODE`로 확인한다.
    Add(OsdAdd),
    /// OSD 표(호스트, 장치, 클래스, 크기, 사용량, up·in)
    List,
    /// OSD를 제거한다: out → 데이터가 다른 OSD로 이동할 때까지 대기 → 중지 → purge(→ `--zap`이면 디스크 초기화).
    Remove {
        id: u32,
        /// 제거한 뒤 그 OSD의 LVM을 삭제한다(디스크를 다시 사용할 때).
        #[arg(long)]
        zap: bool,
        /// 확인 없이 실행한다(터미널이 아니면 필요하다).
        #[arg(long)]
        yes: bool,
        /// Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// OSD의 디스크를 교체한다: 제거(id 유지) 후 같은 노드의 새 디스크 DEVICE에 같은 id로 다시 생성한다.
    Replace {
        id: u32,
        device: String,
        /// 새 디스크의 파티션 표·파일 시스템·LVM을 삭제하고 사용한다.
        #[arg(long)]
        wipe: bool,
        /// 확인 없이 실행한다(터미널이 아니면 필요하다).
        #[arg(long)]
        yes: bool,
        /// Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
}

#[derive(Args)]
pub(crate) struct OsdAdd {
    pub(crate) node: String,
    pub(crate) device: String,
    /// 디스크의 파티션 표·파일 시스템·LVM을 삭제하고 사용한다.
    #[arg(long)]
    pub(crate) wipe: bool,
    /// `--wipe`를 확인 없이 실행한다(터미널이 아니면 필요하다).
    #[arg(long)]
    pub(crate) yes: bool,
    /// Task를 기다리지 않는다.
    #[arg(long)]
    pub(crate) no_wait: bool,
}

#[derive(Subcommand)]
pub(crate) enum CephPoolCmd {
    /// Ceph 풀을 생성하고 Orbivisor RBD 풀 NAME(사용자 `orbivisor`, 관리 conf)으로 등록한다.
    Create {
        name: String,
        /// Ceph 풀 이름(기본: NAME)
        #[arg(long)]
        ceph_pool: Option<String>,
        /// 복제 수 1~3(기본: min(3, OSD가 있는 호스트 수)). 1은 사본이 하나뿐이다.
        #[arg(long, value_parser = clap::value_parser!(u8).range(1..=3), conflicts_with = "ec")]
        size: Option<u8>,
        /// 이레이저 코딩 K+M(예: 4+2): 데이터를 데이터 청크 K개와 패리티 청크 M개로 분할해 저장한다(데이터 풀 `{Ceph 풀}-data`).
        /// 배치 위치(호스트, `--failure-domain osd`면 OSD)가 K+M개 있어야 한다.
        #[arg(long, value_parser = parse_ec)]
        ec: Option<(u8, u8)>,
        /// 이 장치 종류(hdd, ssd, nvme)의 OSD에만 저장한다.
        #[arg(long)]
        device_class: Option<String>,
        /// 사본·청크를 분산하는 단위: host(기본 — 노드 하나를 잃어도 된다), osd(테스트용 — 한 노드에 모두 저장될 수 있다),
        /// rack·row·room(노드 레이블로 구성한 CRUSH 계층 — `ceph crush`, 계획 131-2)
        #[arg(long, value_parser = ["host", "osd", "rack", "row", "room"])]
        failure_domain: Option<String>,
        /// Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
    /// 기존 Ceph 풀 POOL의 정책을 변경한다(계획 131-1): 복제 수·min_size·장치 종류·장애 영역. 먼저 예상되는 영향
    /// (데이터 이동, 장애 영역 하나를 잃을 때 I/O 중단)을 표시하고 풀 이름을 다시 입력받아 확인한다.
    Policy(PoolPolicy),
}

#[derive(Args)]
pub(crate) struct PoolPolicy {
    /// Ceph 풀 이름(`ceph status`의 CEPH-POOL)
    pub(crate) pool: String,
    /// 새 복제 수 1~3(min_size를 지정하지 않으면 Ceph 기본 계산식으로 함께 조정)
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=3))]
    pub(crate) size: Option<u8>,
    /// 새 min_size(1~size): 사본이 이만큼 있어야 읽고 쓸 수 있다.
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=3))]
    pub(crate) min_size: Option<u8>,
    /// 새 장치 종류(hdd, ssd, nvme, 모든 OSD는 any). 지정하면 장애 영역도 새 값으로 설정된다(기본 host).
    #[arg(long)]
    pub(crate) device_class: Option<String>,
    /// 새 장애 영역(host, osd, rack, row, room). 지정하면 장치 종류도 새 값으로 설정된다(기본 any).
    #[arg(long, value_parser = ["host", "osd", "rack", "row", "room"])]
    pub(crate) failure_domain: Option<String>,
    /// min_size 1(사본이 하나만 남아도 쓰기를 허용)의 위험을 인지하고 실행한다.
    #[arg(long)]
    pub(crate) allow_min_size_one: bool,
    /// 미리 보기만 한다(변경하지 않음).
    #[arg(long)]
    pub(crate) preview: bool,
    /// 확인 없이 실행한다(터미널이 아니면 필요하다).
    #[arg(long)]
    pub(crate) yes: bool,
    /// Task를 기다리지 않는다.
    #[arg(long)]
    pub(crate) no_wait: bool,
}

/// `ceph pool policy`의 본문
fn policy_body(args: &PoolPolicy) -> Value {
    let mut body = json!({});
    if let Some(size) = args.size {
        body["size"] = json!(size);
    }
    if let Some(min) = args.min_size {
        body["min_size"] = json!(min);
    }
    if args.device_class.is_some() || args.failure_domain.is_some() {
        let mut placement = serde_json::Map::new();
        if let Some(class) = args.device_class.as_deref().filter(|c| *c != "any") {
            placement.insert("device_class".into(), json!(class));
        }
        if let Some(domain) = &args.failure_domain {
            placement.insert("failure_domain".into(), json!(domain));
        }
        body["placement"] = Value::Object(placement);
    }
    if args.allow_min_size_one {
        body["allow_min_size_one"] = json!(true);
    }
    body
}

/// 정책 바꾸기 미리 보기의 줄들
fn preview_lines(p: &Value) -> Vec<String> {
    let settings = |s: &Value| {
        format!(
            "size {} min_size {} class {} domain {}",
            cell(&s["size"]),
            cell(&s["min_size"]),
            s["device_class"].as_str().unwrap_or("any"),
            s["failure_domain"].as_str().unwrap_or("?")
        )
    };
    let mut lines = vec![
        format!(
            "pool {} (storage pool {})",
            cell(&p["pool"]),
            cell(&p["storage_pool"])
        ),
        format!("  now:   {}", settings(&p["before"])),
        format!("  after: {}", settings(&p["after"])),
        format!("  places: {}", cell(&p["places"])),
    ];
    let written = p["written_bytes"].as_u64().unwrap_or(0);
    let freed = p["freed_bytes"].as_u64().unwrap_or(0);
    if p["moves_data"] == true {
        lines.push(format!(
            "  moves almost all of the pool's data (about {} to write)",
            bytes(&json!(written))
        ));
    } else if written > 0 {
        lines.push(format!(
            "  writes about {} of new copies",
            bytes(&json!(written))
        ));
    }
    if freed > 0 {
        lines.push(format!("  frees about {}", bytes(&json!(freed))));
    }
    for w in p["warnings"].as_array().into_iter().flatten() {
        let text = match w.as_str().unwrap_or_default() {
            "min-size-one" => {
                "min_size 1: writes are accepted on a single copy; losing it loses data"
            }
            "loss-blocks-io" => "losing one failure domain stops reads and writes on this pool",
            "no-refill" => {
                "after losing one failure domain there is no room to make the copies again"
            }
            "osd-domain" => "failure domain osd may keep every copy on one node",
            "moves-data" => "the pool's data moves to other OSDs (recovery traffic for a while)",
            other => other,
        };
        lines.push(format!("  warning: {text}"));
    }
    lines
}

/// `K+M`(예: `4+2`)
pub(crate) fn parse_ec(s: &str) -> Result<(u8, u8), String> {
    let (k, m) = s
        .split_once('+')
        .ok_or_else(|| format!("{s:?} is not K+M (for example 4+2)"))?;
    let num = |v: &str| {
        v.trim()
            .parse::<u8>()
            .map_err(|_| format!("{s:?} is not K+M (for example 4+2)"))
    };
    Ok((num(k)?, num(m)?))
}

#[derive(Subcommand)]
pub(crate) enum CephClientCmd {
    /// 노드들(`--all`이면 위트니스가 아닌 모든 노드)에 Ceph 클라이언트 패키지(`ceph-common`·`qemu-block-extra`)를
    /// 설치한다.
    Install {
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        nodes: Vec<String>,
        #[arg(long)]
        all: bool,
        /// Task를 기다리지 않는다.
        #[arg(long)]
        no_wait: bool,
    },
}

/// mon이 짝수 개일 때의 경고
const EVEN_MONS: &str = "an odd number of monitors (3 or 5) keeps quorum best";

/// `ceph fs create`의 본문
fn fs_body(
    name: &str,
    size: Option<u8>,
    device_class: Option<&str>,
    failure_domain: Option<&str>,
    mds: &[String],
) -> Value {
    let mut body = json!({ "name": name });
    if let Some(size) = size {
        body["size"] = json!(size);
    }
    let mut policy = serde_json::Map::new();
    if let Some(class) = device_class {
        policy.insert("device_class".into(), json!(class));
    }
    if let Some(domain) = failure_domain {
        policy.insert("failure_domain".into(), json!(domain));
    }
    if !policy.is_empty() {
        body["policy"] = Value::Object(policy);
    }
    if !mds.is_empty() {
        body["mds"] = json!(mds);
    }
    body
}

/// size 2의 경고
pub(crate) const SIZE_TWO: &str = "size 2 can lose data when one copy is down; 3 is recommended";

/// `ceph status`의 풀 표 열
const POOL_HEADERS: &[&str] = &["POOL", "CEPH-POOL", "SIZE", "STORED", "AVAIL"];

/// `ceph osd list`의 열
const OSD_HEADERS: &[&str] = &[
    "ID", "HOST", "DEVICE", "CLASS", "SIZE", "USED", "LATENCY", "UP", "IN",
];

/// `node disks`의 열
const DISK_HEADERS: &[&str] = &["DEVICE", "BY-ID", "SIZE", "TYPE", "MODEL", "STATE"];

pub(crate) async fn ceph(
    client: &Client,
    cmd: CephCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        CephCmd::Init {
            node,
            public_network,
            cluster_network,
            no_wait,
        } => {
            let mut body = json!({ "node": node });
            if let Some(net) = public_network {
                body["public_network"] = json!(net);
            }
            if let Some(net) = cluster_network {
                body["cluster_network"] = json!(net);
            }
            let task = client.post("/ceph", &body).await?;
            if no_wait {
                return started(out, &task);
            }
            wait(client, &task, &node, err).await?;
            let view = client.get("/ceph").await?;
            writeln!(
                out,
                "ceph: cluster {} ready (monitor and manager on {node})",
                cell(&view["fsid"])
            )?;
        }
        CephCmd::Status => {
            let view = client.get("/ceph/status").await?;
            if json_out {
                return Ok(print_json(out, &view)?);
            }
            let view: CephStatusView =
                serde_json::from_value(view).context("unexpected Ceph status")?;
            if let Some(warning) = stale_warning(&view, now_secs()) {
                writeln!(err, "{warning}")?;
            }
            for line in status_lines(&view.report) {
                writeln!(out, "{line}")?;
            }
            if !view.report.pools.is_empty() {
                writeln!(out)?;
                table(out, POOL_HEADERS, &pool_rows(&view.report))?;
            }
            if view.report.fs.is_some() {
                warn_wide(client, err).await?;
            }
        }
        CephCmd::Mon {
            cmd: MonCmd::Add { node, no_wait },
        } => {
            // 더한 뒤의 mon 수(읽지 못하면 경고만 건너뛴다 — POST가 오류를 알린다)
            let count = client
                .get("/ceph")
                .await
                .ok()
                .and_then(|v| v["mons"].as_array().map(|m| m.len() + 1));
            let task = client.post("/ceph/mons", &json!({ "node": node })).await?;
            if let Some(warning) = count.and_then(mon_warning) {
                writeln!(err, "warning: {warning}")?;
            }
            if no_wait {
                return started(out, &task);
            }
            wait(client, &task, &node, err).await?;
            writeln!(out, "ceph: monitor on {node} is in quorum")?;
        }
        CephCmd::Crush {
            cmd: None | Some(CephCrushCmd::Show),
        } => {
            let view = client.get("/ceph/crush").await?;
            if json_out {
                return Ok(print_json(out, &view)?);
            }
            let (rows, problems) = crush_lines(&view);
            table(out, &["HOST", "NODE", "NOW", "LABELS", "STATE"], &rows)?;
            for p in problems {
                writeln!(out, "{p}")?;
            }
        }
        CephCmd::Crush {
            cmd: Some(CephCrushCmd::Apply { yes, no_wait }),
        } => {
            let view = client.get("/ceph/crush").await?;
            let (rows, problems) = crush_lines(&view);
            for r in rows.iter().filter(|r| r[4] == "move") {
                writeln!(err, "{}: {} -> {}", r[0], r[2], r[3])?;
            }
            for p in problems {
                writeln!(err, "{p}")?;
            }
            confirm(
                "move the Ceph hosts to where their node labels put them",
                "crush",
                yes,
                err,
            )?;
            let task = client.post("/ceph/crush", &json!({})).await?;
            if no_wait {
                return started(out, &task);
            }
            wait(client, &task, &task_node(client, &task).await, err).await?;
            writeln!(out, "ceph: CRUSH hosts moved")?;
        }
        CephCmd::Key {
            cmd: None | Some(CephKeyCmd::Show),
        } => {
            let view = client.get("/ceph").await?;
            if json_out {
                return Ok(print_json(out, &view["client"])?);
            }
            for line in key_lines(&view) {
                writeln!(out, "{line}")?;
            }
        }
        CephCmd::Key {
            cmd: Some(CephKeyCmd::Rotate { yes, no_wait }),
        } => {
            confirm(
                "add a new Ceph client name and key and switch the storage pools to it",
                "key",
                yes,
                err,
            )?;
            let task = client.post("/ceph/keys/rotate", &json!({})).await?;
            if no_wait {
                return started(out, &task);
            }
            wait(client, &task, &task_node(client, &task).await, err).await?;
            let view = client.get("/ceph").await?;
            writeln!(
                out,
                "ceph: client key rotated (now client.{})",
                cell(&view["client"]["id"])
            )?;
        }
        CephCmd::Key {
            cmd:
                Some(CephKeyCmd::Revoke {
                    force,
                    yes,
                    no_wait,
                }),
        } => {
            confirm(
                if force {
                    "delete the old Ceph client keys without checking who still uses them"
                } else {
                    "delete the old Ceph client keys"
                },
                "key",
                yes,
                err,
            )?;
            let task = client
                .post("/ceph/keys/revoke", &json!({ "force": force }))
                .await?;
            if no_wait {
                return started(out, &task);
            }
            wait(client, &task, &task_node(client, &task).await, err).await?;
            writeln!(out, "ceph: old client keys revoked")?;
        }
        CephCmd::Restart {
            upgrade,
            yes,
            no_wait,
        } => {
            confirm(
                if upgrade {
                    "upgrade the Ceph packages and restart every Ceph daemon, one node at a time"
                } else {
                    "restart every Ceph daemon, one node at a time"
                },
                "ceph",
                yes,
                err,
            )?;
            let task = client
                .post("/ceph/restart", &json!({ "upgrade": upgrade }))
                .await?;
            if no_wait {
                return started(out, &task);
            }
            wait(client, &task, &task_node(client, &task).await, err).await?;
            let what = if upgrade {
                "upgraded and restarted"
            } else {
                "restarted"
            };
            writeln!(out, "ceph: every daemon {what}")?;
        }
        CephCmd::Mon {
            cmd: MonCmd::Remove(args),
        } => daemon_remove(client, "mon", &args, out, err).await?,
        CephCmd::Mgr {
            cmd: MgrCmd::Remove(args),
        } => daemon_remove(client, "mgr", &args, out, err).await?,
        CephCmd::Osd {
            cmd:
                OsdCmd::Remove {
                    id,
                    zap,
                    yes,
                    no_wait,
                },
        } => {
            let name = format!("osd.{id}");
            confirm(
                &format!("remove {name} (its data moves to other OSDs first)"),
                &name,
                yes,
                err,
            )?;
            let task = client
                .post(&format!("/ceph/osds/{id}/remove"), &json!({ "zap": zap }))
                .await?;
            if no_wait {
                return started(out, &task);
            }
            wait(client, &task, &task_node(client, &task).await, err).await?;
            writeln!(out, "ceph: {name} removed")?;
        }
        CephCmd::Osd {
            cmd:
                OsdCmd::Replace {
                    id,
                    device,
                    wipe,
                    yes,
                    no_wait,
                },
        } => {
            let name = format!("osd.{id}");
            confirm(
                &format!(
                    "replace the disk of {name} with {device}{}",
                    if wipe { " (erasing it)" } else { "" }
                ),
                &name,
                yes,
                err,
            )?;
            let task = client
                .post(
                    &format!("/ceph/osds/{id}/replace"),
                    &json!({ "device": device, "wipe": wipe }),
                )
                .await?;
            if no_wait {
                return started(out, &task);
            }
            wait(client, &task, &task_node(client, &task).await, err).await?;
            writeln!(out, "ceph: {name} is back on {device}")?;
        }
        CephCmd::Mgr {
            cmd: MgrCmd::Add { node, no_wait },
        } => {
            let task = client.post("/ceph/mgrs", &json!({ "node": node })).await?;
            if no_wait {
                return started(out, &task);
            }
            wait(client, &task, &node, err).await?;
            writeln!(out, "ceph: manager on {node} is running")?;
        }
        CephCmd::S3 { cmd } => crate::ceph_s3::s3(client, cmd, json_out, out, err).await?,
        CephCmd::Rgw { cmd } => crate::ceph_s3::rgw(client, cmd, out, err).await?,
        CephCmd::Mds {
            cmd: MdsCmd::Add { node, no_wait },
        } => {
            let task = client.post("/ceph/mds", &json!({ "node": node })).await?;
            if no_wait {
                return started(out, &task);
            }
            wait(client, &task, &node, err).await?;
            writeln!(out, "ceph: metadata server on {node} is running")?;
        }
        CephCmd::Mds {
            cmd: MdsCmd::Remove(args),
        } => daemon_remove(client, "mds", &args, out, err).await?,
        CephCmd::Fs {
            cmd:
                CephFsCmd::Create {
                    name,
                    size,
                    device_class,
                    failure_domain,
                    mds,
                    no_wait,
                },
        } => {
            let body = fs_body(
                &name,
                size,
                device_class.as_deref(),
                failure_domain.as_deref(),
                &mds,
            );
            let task = client.post("/ceph/fs", &body).await?;
            let size = &task["spec"]["op"]["size"];
            if *size == 2 {
                writeln!(err, "warning: {SIZE_TWO}")?;
            }
            if no_wait {
                return started(out, &task);
            }
            wait(client, &task, &task_node(client, &task).await, err).await?;
            writeln!(
                out,
                "ceph: file system {name} (size {}) is ready as the storage pool {name}",
                cell(size)
            )?;
        }
        CephCmd::Osd {
            cmd: OsdCmd::Add(args),
        } => osd_add(client, &args, out, err).await?,
        CephCmd::Osd { cmd: OsdCmd::List } => {
            let view = client.get("/ceph/status").await?;
            if json_out {
                return Ok(print_json(out, &view["osds"])?);
            }
            let view: CephStatusView =
                serde_json::from_value(view).context("unexpected Ceph status")?;
            if let Some(warning) = stale_warning(&view, now_secs()) {
                writeln!(err, "{warning}")?;
            }
            table(out, OSD_HEADERS, &osd_rows(&view.report))?;
        }
        CephCmd::Pool {
            cmd:
                CephPoolCmd::Create {
                    name,
                    ceph_pool,
                    size,
                    ec,
                    device_class,
                    failure_domain,
                    no_wait,
                },
        } => {
            let mut body = json!({ "name": name });
            if let Some(pool) = &ceph_pool {
                body["pool"] = json!(pool);
            }
            if let Some(size) = size {
                body["size"] = json!(size);
            }
            // 저장 정책(계획 130-4)
            let mut policy = serde_json::Map::new();
            if let Some((k, m)) = ec {
                policy.insert("ec".into(), json!({ "k": k, "m": m }));
            }
            if let Some(class) = &device_class {
                policy.insert("device_class".into(), json!(class));
            }
            if let Some(domain) = &failure_domain {
                policy.insert("failure_domain".into(), json!(domain));
            }
            if !policy.is_empty() {
                body["policy"] = Value::Object(policy);
            }
            let task = client.post("/ceph/pools", &body).await?;
            // 서버가 고른 size(주지 않았으면 min(3, 호스트 수))
            let op = &task["spec"]["op"];
            if op["size"] == 2 && ec.is_none() {
                writeln!(err, "warning: {SIZE_TWO}")?;
            }
            if failure_domain.as_deref() == Some("osd") {
                writeln!(
                    err,
                    "warning: failure domain osd may keep every copy on one node; losing that node can lose data"
                )?;
            }
            if let Some((_, 1)) = ec {
                writeln!(
                    err,
                    "warning: with m=1 reads and writes stop while any node holding a piece is down (min_size k+1)"
                )?;
            }
            if no_wait {
                return started(out, &task);
            }
            let nodes = crate::cli::items(&client.get("/nodes").await?);
            let runs_on = crate::cli::name_of(&nodes, &task["spec"]["node"]);
            wait(client, &task, &runs_on, err).await?;
            writeln!(
                out,
                "ceph: storage pool {name} (Ceph pool {}, size {}) is ready",
                cell(&op["pool"]),
                cell(&op["size"])
            )?;
        }
        CephCmd::Pool {
            cmd: CephPoolCmd::Policy(args),
        } => {
            let pool = args.pool.clone();
            let path = |what: &str| format!("/ceph/pools/{}/{what}", seg(&pool));
            let body = policy_body(&args);
            let preview = client.post(&path("preview"), &body).await?;
            if json_out && args.preview {
                return Ok(print_json(out, &preview)?);
            }
            if args.preview {
                for line in preview_lines(&preview) {
                    writeln!(out, "{line}")?;
                }
                return Ok(());
            }
            for line in preview_lines(&preview) {
                writeln!(err, "{line}")?;
            }
            confirm(
                &format!("change the policy of the Ceph pool {pool}"),
                &pool,
                args.yes,
                err,
            )?;
            let task = client.post(&path("policy"), &body).await?;
            if args.no_wait {
                return started(out, &task);
            }
            wait(client, &task, &task_node(client, &task).await, err).await?;
            writeln!(out, "ceph: policy of {pool} changed")?;
        }
        CephCmd::Client {
            cmd:
                CephClientCmd::Install {
                    nodes,
                    all,
                    no_wait,
                },
        } => {
            let nodes = if all {
                let list = crate::cli::items(&client.get("/nodes").await?);
                client_nodes(&list)
            } else {
                nodes
            };
            if nodes.is_empty() {
                bail!("no node to install the Ceph client packages on");
            }
            // 노드마다 Task를 먼저 모두 만든다(노드들이 함께 설치한다).
            let mut tasks = Vec::new();
            for node in &nodes {
                let task = client
                    .post("/ceph/clients", &json!({ "node": node }))
                    .await?;
                tasks.push((node, task));
            }
            for (node, task) in tasks {
                if no_wait {
                    started(out, &task)?;
                    continue;
                }
                wait(client, &task, node, err).await?;
                writeln!(out, "ceph: client packages installed on {node}")?;
            }
        }
    }
    Ok(())
}

/// `ceph osd add`: 디스크를 확인하고(`--wipe`면 장치 이름을 다시 쳐서) OSD Task를 만들고 기다린 뒤 새 OSD를 알린다.
async fn osd_add(
    client: &Client,
    args: &OsdAdd,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let (node, device) = (args.node.as_str(), args.device.as_str());
    // 노드의 디스크 목록에서 그 디스크(없으면 서버가 400으로 알린다)
    let disks: Vec<NodeDisk> =
        serde_json::from_value(client.get(&format!("/nodes/{}/disks", seg(node))).await?)
            .context("unexpected disk list")?;
    let disk = disks
        .into_iter()
        .find(|d| d.path == device || d.by_id.as_deref() == Some(device));
    if args.wipe && !args.yes {
        use std::io::IsTerminal;
        let disk = wipe_target(node, device, disk.as_ref())?;
        let stdin = std::io::stdin();
        if !stdin.is_terminal() {
            bail!("--wipe erases all data on {node}:{device}; pass --yes to confirm it");
        }
        write!(err, "{}", wipe_question(node, disk))?;
        err.flush()?;
        let mut answer = String::new();
        stdin.lock().read_line(&mut answer)?;
        if !confirm_wipe(device, disk, &answer) {
            bail!("cancelled");
        }
    }
    let task = client
        .post(
            "/ceph/osds",
            &json!({ "node": node, "device": request_device(device, disk.as_ref()), "wipe": args.wipe }),
        )
        .await?;
    if args.no_wait {
        return started(out, &task);
    }
    wait(client, &task, node, err).await?;
    let path = disk.map_or_else(|| device.to_string(), |d| d.path);
    // 새 OSD는 Ceph에서 읽는다(읽지 못하면 만들었다고만 알린다).
    let report = match client.get("/ceph/status?refresh=true").await {
        Ok(v) => serde_json::from_value::<CephStatusView>(v)
            .ok()
            .map(|v| v.report),
        Err(_) => None,
    };
    let osd = report.as_ref().and_then(|r| new_osd(r, node, &path));
    match osd {
        Some((id, true)) => writeln!(out, "ceph: osd.{id} on {node} {path} is up")?,
        Some((id, false)) => writeln!(out, "ceph: osd.{id} on {node} {path} created (not up yet)")?,
        None => writeln!(out, "ceph: OSD on {node} {path} created")?,
    }
    Ok(())
}

/// `node disks`: 노드의 디스크마다 OSD로 쓸 수 있는지
pub(crate) async fn node_disks(
    client: &Client,
    node: &str,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let list = client.get(&format!("/nodes/{}/disks", seg(node))).await?;
    if json_out {
        return Ok(print_json(out, &list)?);
    }
    let disks: Vec<NodeDisk> = serde_json::from_value(list).context("unexpected disk list")?;
    table(out, DISK_HEADERS, &disk_rows(&disks))?;
    Ok(())
}

/// mon·mgr·MDS 빼기(계획 130-2, 194): 이름을 다시 쳐서 확인하고 `DELETE /ceph/{mons,mgrs,mds}/{node}`
pub(crate) async fn daemon_remove(
    client: &Client,
    kind: &str,
    args: &DaemonRemove,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let node = args.node.as_str();
    let (what, kinds) = match kind {
        "mon" => ("monitor", "mons"),
        "mgr" => ("manager", "mgrs"),
        "rgw" => ("S3 gateway", "rgw"),
        _ => ("metadata server", "mds"),
    };
    confirm(
        &format!("remove the Ceph {what} on {node}"),
        node,
        args.yes,
        err,
    )?;
    let mut path = format!("/ceph/{kinds}/{}", seg(node));
    if args.force {
        path.push_str("?force=true");
    }
    let task = client.delete(&path).await?;
    if args.no_wait {
        return started(out, &task);
    }
    wait(client, &task, node, err).await?;
    writeln!(out, "ceph: {what} on {node} removed")?;
    Ok(())
}

/// 지우는 일의 확인: `--yes`가 아니면 터미널에서 `name`을 다시 치게 한다(터미널이 아니면 `--yes`가 있어야 한다).
pub(crate) fn confirm(
    question: &str,
    name: &str,
    yes: bool,
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    use std::io::IsTerminal;
    if yes {
        return Ok(());
    }
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        bail!("{question}: pass --yes to confirm it");
    }
    write!(err, "{question}? type {name} to confirm: ")?;
    err.flush()?;
    let mut answer = String::new();
    stdin.lock().read_line(&mut answer)?;
    if !confirmed(name, &answer) {
        bail!("cancelled");
    }
    Ok(())
}

fn confirmed(name: &str, answer: &str) -> bool {
    answer.trim() == name
}

/// Task를 돌리는 노드의 이름(읽지 못하면 id)
pub(crate) async fn task_node(client: &Client, task: &Value) -> String {
    match client.get("/nodes").await {
        Ok(list) => crate::cli::name_of(&crate::cli::items(&list), &task["spec"]["node"]),
        Err(_) => cell(&task["spec"]["node"]),
    }
}

/// `--no-wait`: 만든 Task를 알린다.
pub(crate) fn started(out: &mut (dyn Write + Send), task: &Value) -> anyhow::Result<()> {
    let id = task["id"].as_str().context("response has no task id")?;
    writeln!(
        out,
        "ceph: task {id} started; follow it with `orbivisorctl task get {id}`"
    )?;
    Ok(())
}

/// Ceph Task가 끝날 때까지 기다리며 진행 단계가 바뀔 때마다 한 줄을 알린다.
pub(crate) async fn wait(
    client: &Client,
    task: &Value,
    node: &str,
    err: &mut (dyn Write + Send),
) -> anyhow::Result<Value> {
    let mut last = None;
    client
        .wait_task_watch(task, CEPH_WAIT, |t| {
            if let Some(line) = stage_line(&t["status"]["progress"], node, &mut last) {
                // 진행 줄을 쓰지 못해도(stderr가 닫힘) 계속 기다린다.
                let _ = writeln!(err, "{line}");
            }
            Ok(())
        })
        .await
}

/// Task 진행 단계가 지난번과 다르면 알릴 줄(`ceph: installing-packages on node1`)
fn stage_line(progress: &Value, node: &str, last: &mut Option<String>) -> Option<String> {
    let stage = progress["stage"].as_str()?;
    if last.as_deref() == Some(stage) {
        return None;
    }
    *last = Some(stage.to_string());
    Some(format!("ceph: {stage} on {node}"))
}

/// mon이 `count`개가 될 때의 경고(짝수)
fn mon_warning(count: usize) -> Option<&'static str> {
    count.is_multiple_of(2).then_some(EVEN_MONS)
}

/// 지금 읽지 못해 마지막 보고서를 보일 때의 경고
fn stale_warning(view: &CephStatusView, now: u64) -> Option<String> {
    view.stale.then(|| {
        format!(
            "warning: Ceph status from {}s ago: {}",
            now.saturating_sub(view.report.read_at),
            view.error.as_deref().unwrap_or("unknown error")
        )
    })
}

/// 지금 시각(유닉스 초)
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// health 검사의 심각도 표시(`[WRN]`·`[ERR]`)
fn severity_tag(severity: &str) -> &str {
    match severity {
        "HEALTH_WARN" => "WRN",
        "HEALTH_ERR" => "ERR",
        other => other.strip_prefix("HEALTH_").unwrap_or(other),
    }
}

/// `ceph status`의 줄들(풀 표 앞)
fn status_lines(r: &CephReport) -> Vec<String> {
    let mut lines = vec![format!("health: {}", r.health.status)];
    for c in &r.health.checks {
        lines.push(format!(
            "  [{}] {}: {}{}",
            severity_tag(&c.severity),
            c.code,
            c.summary,
            if c.muted { " (muted)" } else { "" }
        ));
    }
    lines.push(format!(
        "mon: {} (quorum {})",
        r.mons.len(),
        if r.quorum.is_empty() {
            "none".to_string()
        } else {
            r.quorum.join(",")
        }
    ));
    let mut mgr = match &r.mgr.active {
        Some(active) => format!("mgr: {active} (active)"),
        None => "mgr: no active manager".to_string(),
    };
    if !r.mgr.standbys.is_empty() {
        mgr.push_str(&format!(", standbys: {}", r.mgr.standbys.join(",")));
    }
    lines.push(mgr);
    lines.extend(r.fs.as_ref().map(fs_line));
    let hosts: BTreeSet<&str> = r.osds.iter().map(|o| o.host.as_str()).collect();
    lines.push(format!(
        "osd: {} up, {} in, {} host{}",
        r.osds.iter().filter(|o| o.up).count(),
        r.osds.iter().filter(|o| o.in_).count(),
        hosts.len(),
        if hosts.len() == 1 { "" } else { "s" }
    ));
    let pgs = if r.pgs.states.is_empty() {
        r.pgs.total.to_string()
    } else {
        r.pgs
            .states
            .iter()
            .map(|(state, n)| format!("{n} {state}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    lines.push(format!("pgs: {pgs}"));
    if let Some(line) = recovery_line(&r.recovery) {
        lines.push(line);
    }
    lines.push(format!(
        "usage: {} used, {} / {} available",
        bytes(&r.usage.used_bytes.into()),
        bytes(&r.usage.available_bytes.into()),
        bytes(&r.usage.total_bytes.into())
    ));
    lines
}

/// 넓은 권한을 아직 쥔 VM이 있으면 알린다.
pub(crate) async fn warn_wide(client: &Client, err: &mut (dyn Write + Send)) -> anyhow::Result<()> {
    let wide = client.get("/ceph").await?["wide_vms"].take();
    let ids = wide.as_array().into_iter().flatten();
    let ids: Vec<&str> = ids.filter_map(|v| v.as_str()).collect();
    if !ids.is_empty() {
        let vms = client.get("/vms").await?;
        writeln!(err, "{}", wide_warning(&ids, &vms["items"]))?;
    }
    Ok(())
}

/// 파일 시스템이나 S3를 만들기 전부터 켜져 있어 넓은 권한을 쥔 VM(`ids`)의 경고. 이름을 모르면(볼 권한이 없음) id를 보인다.
fn wide_warning(ids: &[&str], vms: &Value) -> String {
    let name = |id: &str| {
        let vms = vms.as_array().into_iter().flatten();
        let mut found = vms.filter(|vm| vm["id"] == id);
        cell(found.next().map_or(&json!(id), |vm| &vm["name"]))
    };
    let mut names: Vec<String> = ids.iter().map(|id| name(id)).collect();
    names.sort();
    format!(
        "warning: VMs that still use the storage permissions from before the file system or S3 was created: {}; \
         live-migrate them or turn them off and on",
        names.join(", ")
    )
}

/// CephFS 줄(계획 194): active·standby MDS, 붙은 클라이언트 수, 사용량
fn fs_line(fs: &CephFsReport) -> String {
    let active = match &fs.active {
        Some(name) if fs.state == "active" => format!("{name} (active)"),
        Some(name) => format!("{name} ({})", fs.state),
        None => "no active metadata server".to_string(),
    };
    let standby = if fs.standby.is_empty() {
        "no standby".to_string()
    } else {
        format!("standbys: {}", fs.standby.join(","))
    };
    format!(
        "fs: {}, {active}, {standby}, {} client{}, {} used, {} available",
        fs.name,
        fs.clients,
        if fs.clients == 1 { "" } else { "s" },
        bytes(&fs.used_bytes.into()),
        bytes(&fs.available_bytes.into())
    )
}

/// 복구 진행 줄(계획 130-5 — 사본이 모자라거나 옮길 것이 있을 때만): 비율, 속도, 남은 시간(지금 속도로 센 어림)
fn recovery_line(r: &CephRecovery) -> Option<String> {
    if r.degraded_objects == 0 && r.misplaced_objects == 0 && r.unfound_objects == 0 {
        return None;
    }
    let pct = |n: u64, total: u64| {
        if total == 0 {
            0.0
        } else {
            n as f64 * 100.0 / total as f64
        }
    };
    let mut line = format!(
        "recovery: {:.1}% degraded ({}/{}), {:.1}% misplaced",
        pct(r.degraded_objects, r.degraded_total),
        r.degraded_objects,
        r.degraded_total,
        pct(r.misplaced_objects, r.misplaced_total)
    );
    if r.unfound_objects > 0 {
        line.push_str(&format!(", {} unfound", r.unfound_objects));
    }
    if let Some(left) =
        (r.degraded_objects + r.misplaced_objects).checked_div(r.recovering_objects_per_sec)
    {
        line.push_str(&format!(
            ", {}/s, about {} left",
            bytes(&r.recovering_bytes_per_sec.into()),
            duration(left)
        ));
    }
    Some(line)
}

/// 남은 시간(`45s`, `12m`, `3h 5m`)
fn duration(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        _ => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
    }
}

/// `ceph status`의 풀 표
fn pool_rows(r: &CephReport) -> Vec<Vec<String>> {
    r.pools
        .iter()
        .map(|p| {
            vec![
                p.orbivisor_pool.clone().unwrap_or_else(|| "-".into()),
                p.name.clone(),
                p.size.map_or_else(|| "-".into(), |s| s.to_string()),
                bytes(&p.stored_bytes.into()),
                bytes(&p.max_available_bytes.into()),
            ]
        })
        .collect()
}

/// `ceph osd list`의 표
fn osd_rows(r: &CephReport) -> Vec<Vec<String>> {
    r.osds
        .iter()
        .map(|o| {
            vec![
                o.id.to_string(),
                o.host.clone(),
                o.device.clone().unwrap_or_else(|| "-".into()),
                o.class.clone().unwrap_or_else(|| "-".into()),
                bytes(&o.total_bytes.into()),
                bytes(&o.used_bytes.into()),
                o.commit_latency_ms
                    .map_or_else(|| "-".into(), |ms| format!("{ms}ms")),
                if o.up { "up" } else { "down" }.into(),
                if o.in_ { "in" } else { "out" }.into(),
            ]
        })
        .collect()
}

/// 디스크 상태 칸(`available`, `wipeable: gpt partition table, ext4 filesystem`, `in use: mounted at /`)
fn disk_state(state: &DiskState) -> String {
    match state {
        DiskState::Available => "available".into(),
        DiskState::Wipeable { reasons } => format!("wipeable: {}", reasons.join(", ")),
        DiskState::InUse { reason } => format!("in use: {reason}"),
    }
}

/// `node disks`의 표
fn disk_rows(disks: &[NodeDisk]) -> Vec<Vec<String>> {
    disks
        .iter()
        .map(|d| {
            vec![
                d.path.clone(),
                d.by_id.as_deref().map_or_else(
                    || "-".into(),
                    |b| b.strip_prefix("/dev/disk/by-id/").unwrap_or(b).to_string(),
                ),
                bytes(&d.size_bytes.into()),
                if d.rotational { "hdd" } else { "ssd" }.into(),
                d.model.clone().unwrap_or_else(|| "-".into()),
                disk_state(&d.state),
            ]
        })
        .collect()
}

/// `--wipe`의 확인 질문
fn wipe_question(node: &str, disk: &NodeDisk) -> String {
    let what = match &disk.state {
        DiskState::Wipeable { reasons } => format!(" ({})", reasons.join(", ")),
        _ => String::new(),
    };
    format!(
        "erase all data on {node}:{}{what}? type the device name to confirm: ",
        disk.path
    )
}

/// 지우기 확인에 친 이름이 그 디스크인지: 준 장치 이름, 디스크 경로(`/dev/sdb`)나 그 이름(`sdb`), by-id 경로
fn confirm_wipe(device: &str, disk: &NodeDisk, input: &str) -> bool {
    let input = input.trim();
    !input.is_empty()
        && (input == device
            || input == disk.path
            || disk.path.strip_prefix("/dev/") == Some(input)
            || disk.by_id.as_deref() == Some(input))
}

/// 지우고 쓸 디스크(묻기 전에): 노드의 디스크 목록에 없으면 무엇을 지울지 보일 수 없으므로 그만둔다.
fn wipe_target<'a>(
    node: &str,
    device: &str,
    disk: Option<&'a NodeDisk>,
) -> anyhow::Result<&'a NodeDisk> {
    disk.ok_or_else(|| {
        anyhow::anyhow!("node {node} has no disk {device}; see `orbivisorctl node disks {node}`")
    })
}

/// 보낼 장치: 목록에서 찾은(확인한) 디스크면 그 by-id 경로(없으면 장치 경로) — 그사이 이름이 바뀌어도 같은 디스크다.
fn request_device(device: &str, disk: Option<&NodeDisk>) -> String {
    disk.map_or_else(
        || device.to_string(),
        |d| d.by_id.clone().unwrap_or_else(|| d.path.clone()),
    )
}

/// 노드 `node`의 장치 `path`에 있는 OSD 가운데 id가 가장 큰 것(새로 만든 것)과 up인지. CRUSH 호스트 이름이 노드
/// 이름과 같은 OSD를 먼저 보고, 그런 것이 없으면(호스트 이름이 다른 노드) 장치만으로 고른다.
fn new_osd(r: &CephReport, node: &str, path: &str) -> Option<(u32, bool)> {
    let on_device: Vec<_> = r
        .osds
        .iter()
        .filter(|o| o.device.as_deref() == Some(path))
        .collect();
    let on_host: Vec<_> = on_device.iter().filter(|o| o.host == node).collect();
    let newest = if on_host.is_empty() {
        on_device.into_iter().max_by_key(|o| o.id)
    } else {
        on_host.into_iter().max_by_key(|o| o.id).copied()
    };
    newest.map(|o| (o.id, o.up))
}

/// `client install --all`의 노드: 위트니스가 아닌 모든 노드(이름)
fn client_nodes(nodes: &[Value]) -> Vec<String> {
    nodes
        .iter()
        .filter(|n| n["spec"]["witness"] != true)
        .filter_map(|n| n["name"].as_str().map(str::to_string))
        .collect()
}

#[cfg(test)]
mod tests {
    use orbivisor_types::ceph::{
        CephHealth, CephHealthCheck, MgrReport, MonReport, OsdReport, PgReport, PoolReport, Usage,
    };

    use super::*;

    fn report() -> CephReport {
        CephReport {
            health: CephHealth {
                status: "HEALTH_WARN".into(),
                checks: vec![
                    CephHealthCheck {
                        code: "TOO_FEW_OSDS".into(),
                        severity: "HEALTH_WARN".into(),
                        summary: "OSD count 1 < osd_pool_default_size 3".into(),
                        count: 1,
                        muted: false,
                    },
                    CephHealthCheck {
                        code: "MON_DOWN".into(),
                        severity: "HEALTH_ERR".into(),
                        summary: "1/3 mons down, quorum node1,node2".into(),
                        count: 1,
                        muted: true,
                    },
                ],
            },
            mons: ["node1", "node2", "node3"]
                .iter()
                .map(|n| MonReport {
                    name: n.to_string(),
                    addr: "10.0.0.1:3300".into(),
                    in_quorum: true,
                })
                .collect(),
            quorum: vec!["node1".into(), "node2".into(), "node3".into()],
            mgr: MgrReport {
                active: Some("node1".into()),
                standbys: vec!["node2".into()],
                available: true,
            },
            osds: vec![
                osd(0, "host-a", true, true, Some("/dev/sdb")),
                osd(1, "host-a", true, true, Some("/dev/sdc")),
                osd(2, "host-b", false, true, None),
                osd(3, "host-b", true, false, Some("/dev/sdb")),
            ],
            osd_hosts_up: 2,
            pgs: PgReport {
                total: 129,
                states: vec![("active+clean".into(), 120), ("peering".into(), 9)],
            },
            recovery: CephRecovery::default(),
            usage: Usage {
                total_bytes: 40 << 30,
                used_bytes: 1288490189,
                available_bytes: 38 << 30,
            },
            pools: vec![
                PoolReport {
                    name: ".mgr".into(),
                    id: 1,
                    size: Some(3),
                    stored_bytes: 590368,
                    max_available_bytes: 12 << 30,
                    percent_used: 0.0,
                    orbivisor_pool: None,
                    ..Default::default()
                },
                PoolReport {
                    name: "vmpool".into(),
                    id: 2,
                    size: Some(3),
                    stored_bytes: 1 << 30,
                    max_available_bytes: 12 << 30,
                    percent_used: 0.08,
                    orbivisor_pool: Some("vms".into()),
                    ..Default::default()
                },
            ],
            fs: None,
            read_at: 1_000,
            via: uuid::Uuid::nil(),
        }
    }

    fn osd(id: u32, host: &str, up: bool, in_: bool, device: Option<&str>) -> OsdReport {
        OsdReport {
            id,
            host: host.into(),
            up,
            in_,
            class: Some("hdd".into()),
            weight: 0.0059,
            device: device.map(str::to_string),
            total_bytes: 10 << 30,
            used_bytes: 1 << 20,
            ..OsdReport::default()
        }
    }

    fn disk(path: &str, by_id: Option<&str>, state: DiskState) -> NodeDisk {
        NodeDisk {
            path: path.into(),
            by_id: by_id.map(str::to_string),
            size_bytes: 100 << 30,
            rotational: true,
            model: Some("QEMU HARDDISK".into()),
            serial: None,
            state,
        }
    }

    fn rendered(headers: &[&str], rows: &[Vec<String>]) -> String {
        let mut out = Vec::new();
        table(&mut out, headers, rows).unwrap();
        String::from_utf8(out).unwrap()
    }

    /// 계획 131-1: 정책 바꾸기의 본문(`any`는 장치 종류 없음)과 미리 보기 줄
    #[test]
    fn pool_policy_body_and_preview() {
        let args = PoolPolicy {
            pool: "vms".into(),
            size: Some(2),
            min_size: None,
            device_class: Some("any".into()),
            failure_domain: Some("osd".into()),
            allow_min_size_one: true,
            preview: false,
            yes: false,
            no_wait: false,
        };
        assert_eq!(
            policy_body(&args),
            json!({ "size": 2, "placement": { "failure_domain": "osd" }, "allow_min_size_one": true })
        );
        let lines = preview_lines(&json!({
            "pool": "vms", "storage_pool": "vms",
            "before": { "size": 3, "min_size": 2, "failure_domain": "host" },
            "after": { "size": 2, "min_size": 1, "failure_domain": "osd" },
            "places": 5, "moves_data": true, "written_bytes": 2048, "freed_bytes": 0,
            "warnings": ["min-size-one"]
        }));
        assert_eq!(
            lines,
            [
                "pool vms (storage pool vms)",
                "  now:   size 3 min_size 2 class any domain host",
                "  after: size 2 min_size 1 class any domain osd",
                "  places: 5",
                "  moves almost all of the pool's data (about 2.0KiB to write)",
                "  warning: min_size 1: writes are accepted on a single copy; losing it loses data",
            ]
        );
    }

    /// 계획 131-2: `ceph crush`의 표(자리는 `room=…/rack=…`, 비면 default)와 까닭
    #[test]
    fn key_view_lines() {
        let view = json!({ "client": { "id": "orbivisor-2", "generation": 2, "rotating": true,
                                       "old": [{ "id": "orbivisor-1", "retired_at": 5 }] } });
        assert_eq!(
            key_lines(&view),
            [
                "client: client.orbivisor-2",
                "rotating: a new key is being added",
                "old: client.orbivisor-1 (not revoked)",
            ]
        );
    }

    #[test]
    fn crush_view_lines() {
        let (rows, problems) = crush_lines(&json!({
            "hosts": [
                { "host": "node1", "node": "node1", "now": {}, "want": { "room": "hall", "rack": "r1" }, "moves": true },
                { "host": "far", "now": { "rack": "r9" }, "want": { "rack": "r9" }, "moves": false }
            ],
            "problems": ["rack \"node2\" has the name of a Ceph host"]
        }));
        assert_eq!(
            rows,
            [
                ["node1", "node1", "default", "room=hall/rack=r1", "move"],
                ["far", "-", "rack=r9", "rack=r9", "ok"],
            ]
        );
        assert_eq!(
            problems,
            ["problem: rack \"node2\" has the name of a Ceph host"]
        );
    }

    #[test]
    fn ec_is_k_plus_m() {
        assert_eq!(parse_ec("4+2"), Ok((4, 2)));
        assert_eq!(parse_ec(" 2 + 1 "), Ok((2, 1)));
        assert!(parse_ec("4").is_err());
        assert!(parse_ec("4+x").is_err());
    }

    /// 계획 130-5: 복구 줄은 남은 것이 있을 때만, 속도가 있으면 남은 시간과 함께
    #[test]
    fn recovery_line_shows_progress_and_time_left() {
        assert_eq!(recovery_line(&CephRecovery::default()), None);
        let r = CephRecovery {
            degraded_objects: 300,
            degraded_total: 6000,
            misplaced_objects: 60,
            misplaced_total: 6000,
            recovering_bytes_per_sec: 4 << 20,
            recovering_objects_per_sec: 2,
            ..CephRecovery::default()
        };
        assert_eq!(
            recovery_line(&r).unwrap(),
            "recovery: 5.0% degraded (300/6000), 1.0% misplaced, 4.0MiB/s, about 3m left"
        );
        let stuck = CephRecovery {
            degraded_objects: 1,
            degraded_total: 10,
            unfound_objects: 1,
            ..CephRecovery::default()
        };
        assert_eq!(
            recovery_line(&stuck).unwrap(),
            "recovery: 10.0% degraded (1/10), 0.0% misplaced, 1 unfound"
        );
        assert_eq!(duration(4000), "1h 6m");
    }

    #[test]
    fn removal_needs_the_exact_name() {
        assert!(confirmed("osd.3", "osd.3\n"));
        assert!(confirmed("node2", "  node2 "));
        assert!(!confirmed("osd.3", "3"));
        assert!(!confirmed("osd.3", ""));
    }

    #[test]
    fn names_the_vms_with_the_old_permissions() {
        let vms = json!([{ "id": "b", "name": "web" }, { "id": "c", "name": "db" }]);
        assert_eq!(
            wide_warning(&["b", "a"], &vms),
            "warning: VMs that still use the storage permissions from before the file system or \
             S3 was created: a, web; live-migrate them or turn them off and on"
        );
    }

    #[test]
    fn status_lines_show_checks_daemons_pgs_and_usage() {
        assert_eq!(
            status_lines(&report()),
            [
                "health: HEALTH_WARN",
                "  [WRN] TOO_FEW_OSDS: OSD count 1 < osd_pool_default_size 3",
                "  [ERR] MON_DOWN: 1/3 mons down, quorum node1,node2 (muted)",
                "mon: 3 (quorum node1,node2,node3)",
                "mgr: node1 (active), standbys: node2",
                "osd: 3 up, 3 in, 2 hosts",
                "pgs: 120 active+clean, 9 peering",
                "usage: 1.2GiB used, 38.0GiB / 40.0GiB available",
            ]
        );
        // 빈 클러스터(mgr 없음, OSD 없음)
        let empty = CephReport {
            health: CephHealth {
                status: "HEALTH_OK".into(),
                checks: Vec::new(),
            },
            ..CephReport::default()
        };
        assert_eq!(
            status_lines(&empty),
            [
                "health: HEALTH_OK",
                "mon: 0 (quorum none)",
                "mgr: no active manager",
                "osd: 0 up, 0 in, 0 hosts",
                "pgs: 0",
                "usage: 0B used, 0B / 0B available",
            ]
        );
    }

    /// 계획 194: MDS가 없거나 standby가 없으면 상태 줄에 그대로 보인다.
    #[test]
    fn file_system_line_shows_missing_metadata_servers() {
        let mut fs = CephFsReport {
            name: "files".into(),
            active: Some("node1".into()),
            standby: vec!["node2".into()],
            state: "active".into(),
            clients: 3,
            ..CephFsReport::default()
        };
        assert_eq!(
            fs_line(&fs),
            "fs: files, node1 (active), standbys: node2, 3 clients, 0B used, 0B available"
        );
        fs.state = "replay".into();
        fs.standby.clear();
        fs.clients = 1;
        assert_eq!(
            fs_line(&fs),
            "fs: files, node1 (replay), no standby, 1 client, 0B used, 0B available"
        );
        fs.active = None;
        assert_eq!(
            fs_line(&fs),
            "fs: files, no active metadata server, no standby, 1 client, 0B used, 0B available"
        );
        let lines = status_lines(&CephReport {
            fs: Some(fs),
            ..report()
        });
        assert!(lines[5].starts_with("fs: files"), "{lines:?}");
    }

    #[test]
    fn file_system_body_has_only_what_was_given() {
        assert_eq!(
            fs_body("files", None, None, None, &[]),
            json!({ "name": "files" })
        );
        assert_eq!(
            fs_body("nas", Some(2), Some("ssd"), Some("rack"), &["n1".into()]),
            json!({
                "name": "nas", "size": 2, "mds": ["n1"],
                "policy": { "device_class": "ssd", "failure_domain": "rack" },
            })
        );
    }

    #[test]
    fn stale_status_warns_with_age_and_error() {
        let mut view = CephStatusView {
            report: report(),
            stale: false,
            error: None,
        };
        assert_eq!(stale_warning(&view, 1_030), None);
        view.stale = true;
        view.error = Some("no monitor node is online".into());
        assert_eq!(
            stale_warning(&view, 1_030).as_deref(),
            Some("warning: Ceph status from 30s ago: no monitor node is online")
        );
    }

    #[test]
    fn pool_and_osd_tables() {
        let r = report();
        assert_eq!(
            rendered(POOL_HEADERS, &pool_rows(&r)),
            "POOL  CEPH-POOL  SIZE  STORED    AVAIL\n\
             -     .mgr       3     576.5KiB  12.0GiB\n\
             vms   vmpool     3     1.0GiB    12.0GiB\n"
        );
        assert_eq!(
            rendered(OSD_HEADERS, &osd_rows(&r)),
            "ID  HOST    DEVICE    CLASS  SIZE     USED    LATENCY  UP    IN\n\
             0   host-a  /dev/sdb  hdd    10.0GiB  1.0MiB  -        up    in\n\
             1   host-a  /dev/sdc  hdd    10.0GiB  1.0MiB  -        up    in\n\
             2   host-b  -         hdd    10.0GiB  1.0MiB  -        down  in\n\
             3   host-b  /dev/sdb  hdd    10.0GiB  1.0MiB  -        up    out\n"
        );
        // 새 OSD는 그 노드(CRUSH 호스트)·장치의 id가 가장 큰 것이다. 호스트 이름이 노드 이름과 다르면 장치만으로.
        assert_eq!(new_osd(&r, "host-a", "/dev/sdb"), Some((0, true)));
        assert_eq!(new_osd(&r, "host-b", "/dev/sdb"), Some((3, true)));
        assert_eq!(new_osd(&r, "node9", "/dev/sdb"), Some((3, true)));
        assert_eq!(new_osd(&r, "host-a", "/dev/sdz"), None);
    }

    #[test]
    fn disk_table_shows_state_and_reasons() {
        let disks = [
            disk(
                "/dev/sdb",
                Some("/dev/disk/by-id/wwn-0x5000c500a1b2c3d4"),
                DiskState::Available,
            ),
            disk(
                "/dev/sdc",
                None,
                DiskState::Wipeable {
                    reasons: vec!["gpt partition table".into(), "ext4 filesystem".into()],
                },
            ),
            NodeDisk {
                rotational: false,
                model: None,
                ..disk(
                    "/dev/nvme0n1",
                    None,
                    DiskState::InUse {
                        reason: "system disk (/ is on it)".into(),
                    },
                )
            },
        ];
        assert_eq!(
            rendered(DISK_HEADERS, &disk_rows(&disks)),
            "DEVICE        BY-ID                   SIZE      TYPE  MODEL          STATE\n\
             /dev/sdb      wwn-0x5000c500a1b2c3d4  100.0GiB  hdd   QEMU HARDDISK  available\n\
             /dev/sdc      -                       100.0GiB  hdd   QEMU HARDDISK  wipeable: gpt partition table, ext4 filesystem\n\
             /dev/nvme0n1  -                       100.0GiB  ssd   -              in use: system disk (/ is on it)\n"
        );
    }

    #[test]
    fn wipe_needs_the_device_name_typed_again() {
        let d = disk(
            "/dev/sdb",
            Some("/dev/disk/by-id/wwn-0x5000c500a1b2c3d4"),
            DiskState::Wipeable {
                reasons: vec!["gpt partition table".into(), "ext4 filesystem".into()],
            },
        );
        assert_eq!(
            wipe_question("node2", &d),
            "erase all data on node2:/dev/sdb (gpt partition table, ext4 filesystem)? type the device name to confirm: "
        );
        for ok in ["/dev/sdb\n", "sdb\n", "  sdb  "] {
            assert!(confirm_wipe("/dev/sdb", &d, ok), "{ok:?}");
        }
        // by-id로 준 장치는 그 이름으로도 받는다.
        assert!(confirm_wipe(
            "/dev/disk/by-id/wwn-0x5000c500a1b2c3d4",
            &d,
            "/dev/disk/by-id/wwn-0x5000c500a1b2c3d4"
        ));
        for bad in ["", "\n", "y", "yes", "/dev/sdc", "sdb1", "/dev/sd"] {
            assert!(!confirm_wipe("/dev/sdb", &d, bad), "{bad:?}");
        }
    }

    /// `--wipe`는 목록에 있는 디스크만 묻는다. 보내는 장치는 확인한 디스크의 by-id(없으면 장치) 경로다.
    #[test]
    fn wipe_targets_a_listed_disk_and_sends_its_by_id_path() {
        let d = disk(
            "/dev/sdb",
            Some("/dev/disk/by-id/wwn-0x5000c500a1b2c3d4"),
            DiskState::Available,
        );
        assert_eq!(wipe_target("node2", "/dev/sdb", Some(&d)).unwrap(), &d);
        assert_eq!(
            wipe_target("node2", "/dev/sdz", None)
                .unwrap_err()
                .to_string(),
            "node node2 has no disk /dev/sdz; see `orbivisorctl node disks node2`"
        );
        assert_eq!(
            request_device("/dev/sdb", Some(&d)),
            "/dev/disk/by-id/wwn-0x5000c500a1b2c3d4"
        );
        let plain = disk("/dev/loop2", None, DiskState::Available);
        assert_eq!(request_device("loop2", Some(&plain)), "/dev/loop2");
        assert_eq!(request_device("/dev/sdz", None), "/dev/sdz");
    }

    #[test]
    fn progress_lines_once_per_stage() {
        let mut last = None;
        let p = |stage: &str| json!({ "stage": stage, "done_bytes": 0, "total_bytes": 0 });
        assert_eq!(
            stage_line(&p("installing-packages"), "node1", &mut last).as_deref(),
            Some("ceph: installing-packages on node1")
        );
        assert_eq!(
            stage_line(&p("installing-packages"), "node1", &mut last),
            None
        );
        assert_eq!(stage_line(&Value::Null, "node1", &mut last), None);
        assert_eq!(
            stage_line(&p("creating-monitor"), "node1", &mut last).as_deref(),
            Some("ceph: creating-monitor on node1")
        );
    }

    #[test]
    fn even_monitor_counts_warn() {
        assert_eq!(mon_warning(1), None);
        assert_eq!(mon_warning(2), Some(EVEN_MONS));
        assert_eq!(mon_warning(3), None);
        assert_eq!(mon_warning(4), Some(EVEN_MONS));
    }

    #[test]
    fn client_install_all_skips_witnesses() {
        let nodes = [
            json!({ "name": "node1", "spec": { "witness": false } }),
            json!({ "name": "w", "spec": { "witness": true } }),
            json!({ "name": "node2", "spec": {} }),
        ];
        assert_eq!(client_nodes(&nodes), ["node1", "node2"]);
    }
}
