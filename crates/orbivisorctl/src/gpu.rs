//! GPU(계획 94-7 — 설계 §12): `gpu list`(클러스터 GPU 표 `GET /gpus`), `gpu pools`, `gpu pool create|get|set|delete`(`--dry-run`은
//! 노드가 vfio에 묶을 함수 목록), `node gpu check|set`, VM의 `--gpu POOL[:PROFILE][xN][@DEVICE]`·`--node-group`·`--gpu-policy`·
//! `--gpu-guest-metrics`, `vm move VM NODE --cold`(꺼서 옮기기 Task), `vm gpu VM`(할당과 GPU 지표 요약).

use std::io::Write;

use anyhow::{Context, bail};
use clap::{ArgGroup, Args, Subcommand, ValueEnum};
use orbivisor_types::gpu::{
    CheckLine, CheckState, GpuAssignment, GpuList, GpuMode, GpuMovePolicy, GpuPoolSpec, GpuRequest,
    GpuRow, GpuSelector, PoolDevice, Strictness,
};
use reqwest::Method;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::cli::{Switch, put_node};
use crate::client::{Client, MIGRATE_WAIT, seg};
use crate::metrics::{RangeArg, RangeArgs};
use crate::output::{cell, json as print_json, table};

/// `gpu`
#[derive(Subcommand)]
pub(crate) enum GpuCmd {
    /// 클러스터 GPU 표: 노드·주소·모델·드라이버·풀·사용 중인 VM·최신 사용률·메모리·온도·전력
    List,
    /// GPU 풀 목록: 방식·장치 조건·프로필·용량(사용/전체)·준비된 노드·활성화 여부
    Pools,
    /// GPU 풀(admin): 같은 방식으로 사용하는 같은 종류 GPU의 모음. VM은 풀 이름과 프로필로 GPU를 요청한다.
    Pool {
        #[command(subcommand)]
        cmd: GpuPoolCmd,
    },
    /// 클러스터 기본 GPU 이동 정책: GPU VM을 라이브 마이그레이션할 수 없을 때(노드 비우기·DPM·페일백)의 동작. VM의
    /// `--gpu-policy`가 우선한다. 값 없이 실행하면 현재 값을 표시하고, 값을 지정하면 변경한다(admin, 모든 노드가
    /// `gpu-default-policy`를 지원해야 함).
    Policy {
        #[arg(value_enum)]
        policy: Option<PolicyArg>,
    },
}

/// `gpu pool`
#[derive(Subcommand)]
pub(crate) enum GpuPoolCmd {
    /// 풀을 생성한다. 장치는 조건(`--vendor`·`--device`·`--node-group`)으로 선택하거나 개별로 지정한다(`--pci`). 노드가
    /// 선택한 장치를 풀 방식대로 구성한다(passthrough는 vfio-pci에 바인딩, mig는 비었을 때 MIG 배치). `--dry-run`은
    /// 생성하지 않고 바인딩할 함수를 표시한다.
    Create(Box<PoolCreate>),
    Get {
        pool: String,
    },
    /// 지정한 값만 변경한다(목록은 전체 교체). `--dry-run`은 변경하지 않고 바인딩할 함수를 표시한다.
    Set(Box<PoolSet>),
    /// 풀을 삭제한다. 장치는 원래 드라이버로 복원된다(GPU를 사용하는 VM이 있으면 409 `gpu_pool_in_use`).
    Delete {
        pool: String,
    },
}

/// 풀 방식
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum ModeArg {
    /// 장치 전체를 할당(vfio-pci). 프로필이 없다.
    Passthrough,
    /// 시분할 vGPU: NVIDIA 형식(`L40S-4Q`), AMD MxGPU·Intel SR-IOV는 GPU를 VF N개로 분할한 단위(`FLEX170-4`·`MI300X-8`)
    Vgpu,
    /// MIG 인스턴스 기반 vGPU(형식 이름 `A100-3-20C`, `--mig-layout`이 필요)
    Mig,
}

impl From<ModeArg> for GpuMode {
    fn from(m: ModeArg) -> GpuMode {
        match m {
            ModeArg::Passthrough => GpuMode::Passthrough,
            ModeArg::Vgpu => GpuMode::Vgpu,
            ModeArg::Mig => GpuMode::Mig,
        }
    }
}

/// hard·soft
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum StrictArg {
    Hard,
    Soft,
}

impl From<StrictArg> for Strictness {
    fn from(s: StrictArg) -> Strictness {
        match s {
            StrictArg::Hard => Strictness::Hard,
            StrictArg::Soft => Strictness::Soft,
        }
    }
}

/// GPU VM 이동 정책
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum PolicyArg {
    /// 노드 비우기·DPM을 중지하고 사유를 표시한다(기본).
    Block,
    /// 정지하고 다른 GPU 노드에서 시작한다.
    Restart,
    /// 정지한 상태로 둔다.
    Stop,
}

impl From<PolicyArg> for GpuMovePolicy {
    fn from(p: PolicyArg) -> GpuMovePolicy {
        match p {
            PolicyArg::Block => GpuMovePolicy::Block,
            PolicyArg::Restart => GpuMovePolicy::Restart,
            PolicyArg::Stop => GpuMovePolicy::Stop,
        }
    }
}

#[derive(Args)]
pub(crate) struct PoolCreate {
    name: String,
    #[arg(long, value_enum)]
    mode: ModeArg,
    /// PCI vendor id(16진수 4자리, 예: `10de`)
    #[arg(long, value_name = "ID", required_unless_present = "pci")]
    vendor: Option<String>,
    /// 장치를 개별로 지정한다 `NODE/ADDRESS`(여러 번 지정 가능, 예: `svc01/0000:41:00.0`). 조건(`--vendor` 등)과 함께
    /// 사용하지 않는다.
    #[arg(long, value_name = "NODE/ADDRESS", value_parser = parse_pci,
          conflicts_with_all = ["vendor", "devices", "node_group", "vf"])]
    pci: Vec<PoolDevice>,
    /// passthrough에서 PF 대신 SR-IOV VF를 선택한다.
    #[arg(long)]
    vf: bool,
    /// 이 풀을 요청할 수 있는 VM 폴더(경로나 id, 여러 번 지정 가능). 없으면 모든 폴더
    #[arg(long = "allowed-folder", value_name = "FOLDER")]
    allowed_folders: Vec<String>,
    /// PCI device id(예: `20b5`, 여러 번 또는 쉼표로 지정). 없으면 그 제조사의 모든 장치
    #[arg(long = "device", value_name = "ID", value_delimiter = ',')]
    devices: Vec<String>,
    /// 이 노드 그룹의 노드만
    #[arg(long, value_name = "GROUP")]
    node_group: Option<String>,
    /// 허용하는 vGPU 형식(vgpu·mig, 여러 번 또는 쉼표로 지정). 없으면 노드가 제공하는 모든 형식
    #[arg(long = "vgpu-type", value_name = "TYPE", value_delimiter = ',')]
    vgpu_types: Vec<String>,
    /// GPU별 MIG 배치(mig, 예: `3g.40gb,2g.20gb,2g.20gb`)
    #[arg(long, value_name = "PROFILE,...", value_delimiter = ',')]
    mig_layout: Vec<String>,
    #[arg(long)]
    description: Option<String>,
    /// 생성하지 않고 노드가 vfio에 바인딩할 함수를 표시한다.
    #[arg(long)]
    dry_run: bool,
}

#[derive(Args)]
#[command(group(ArgGroup::new("change").required(true).multiple(true).args([
    "vendor", "devices", "node_group", "vgpu_types", "no_vgpu_types", "mig_layout", "description",
    "enable", "disable", "pci", "allowed_folders", "no_allowed_folders",
])))]
pub(crate) struct PoolSet {
    pool: String,
    /// 개별 지정한 장치 목록 전체를 변경한다 `NODE/ADDRESS`(개별 지정 풀만)
    #[arg(long, value_name = "NODE/ADDRESS", value_parser = parse_pci,
          conflicts_with_all = ["vendor", "devices", "node_group"])]
    pci: Vec<PoolDevice>,
    /// 요청할 수 있는 VM 폴더 목록 전체를 변경한다(경로나 id).
    #[arg(long = "allowed-folder", value_name = "FOLDER")]
    allowed_folders: Vec<String>,
    /// 폴더 제한을 제거한다(모든 폴더).
    #[arg(long, conflicts_with = "allowed_folders")]
    no_allowed_folders: bool,
    #[arg(long, value_name = "ID")]
    vendor: Option<String>,
    /// device id 목록 전체를 변경한다.
    #[arg(long = "device", value_name = "ID", value_delimiter = ',')]
    devices: Vec<String>,
    /// 노드 그룹(`""`이면 제거한다)
    #[arg(long, value_name = "GROUP")]
    node_group: Option<String>,
    /// 허용 vGPU 형식 목록 전체를 변경한다.
    #[arg(long = "vgpu-type", value_name = "TYPE", value_delimiter = ',')]
    vgpu_types: Vec<String>,
    /// 허용 vGPU 형식 목록을 비운다(노드가 제공하는 모든 형식).
    #[arg(long, conflicts_with = "vgpu_types")]
    no_vgpu_types: bool,
    /// MIG 배치를 변경한다(사용 중인 VM이 있는 GPU는 비워질 때까지 그대로 — 상태 `layout_pending`).
    #[arg(long, value_name = "PROFILE,...", value_delimiter = ',')]
    mig_layout: Vec<String>,
    /// 설명(`""`이면 제거한다)
    #[arg(long)]
    description: Option<String>,
    /// 새 요청에 장치를 할당한다.
    #[arg(long)]
    enable: bool,
    /// 새 요청에 장치를 할당하지 않는다(연결된 VM은 그대로).
    #[arg(long, conflicts_with = "enable")]
    disable: bool,
    #[arg(long)]
    dry_run: bool,
}

/// `--pci NODE/ADDRESS`
fn parse_pci(s: &str) -> Result<PoolDevice, String> {
    match s.split_once('/') {
        Some((node, address)) if !node.is_empty() && !address.is_empty() => Ok(PoolDevice {
            node: node.into(),
            address: address.into(),
        }),
        _ => Err(format!("{s:?}: use NODE/ADDRESS, e.g. svc01/0000:41:00.0")),
    }
}

/// `--allowed-folder`들을 VM 폴더 id로(루트는 폴더가 아니다)
async fn folder_ids(client: &Client, folders: &[String]) -> anyhow::Result<Vec<Uuid>> {
    let mut out = Vec::with_capacity(folders.len());
    for f in folders {
        let id = crate::access::resolve_folder(client, "vm", f)
            .await?
            .with_context(|| {
                format!("--allowed-folder {f:?}: the root is every folder; leave the option out")
            })?;
        out.push(id.parse().with_context(|| format!("folder id {id:?}"))?);
    }
    Ok(out)
}

/// `gpu pool create`의 spec(풀을 보지 않는 모양 검사를 먼저 한다). `allowed_folders`는 찾은 폴더 id다.
fn pool_create_spec(a: &PoolCreate, allowed_folders: Vec<Uuid>) -> anyhow::Result<GpuPoolSpec> {
    let spec = GpuPoolSpec {
        mode: a.mode.into(),
        select: a.vendor.as_ref().map(|vendor| GpuSelector {
            vendor_id: vendor.clone(),
            device_ids: a.devices.clone(),
            node_group: a.node_group.clone(),
            vf: a.vf,
            ..Default::default()
        }),
        devices: a.pci.clone(),
        vgpu_types: a.vgpu_types.clone(),
        mig_layout: a.mig_layout.clone(),
        allowed_folders,
        description: a.description.clone(),
        enabled: true,
    };
    spec.validate()
        .with_context(|| format!("gpu pool {}", a.name))?;
    Ok(spec)
}

/// `gpu pool set`의 새 spec: 읽은 풀의 spec에서 준 값만 바꾼다(모르는 칸은 그대로 둔다). `folders`는 `--allowed-folder`의 id다.
fn pool_set_spec(a: &PoolSet, current: &Value, folders: Vec<Uuid>) -> anyhow::Result<Value> {
    let mut spec = current["spec"].clone();
    let obj = spec.as_object_mut().context("the pool has no spec")?;
    if !a.pci.is_empty() {
        if obj.get("select").is_some_and(|s| !s.is_null()) {
            bail!(
                "gpu pool {} picks devices by model; use --vendor/--device/--node-group",
                a.pool
            );
        }
        obj.insert("devices".into(), json!(a.pci));
    }
    if !folders.is_empty() {
        obj.insert("allowed_folders".into(), json!(folders));
    }
    if a.no_allowed_folders {
        obj.remove("allowed_folders");
    }
    let changes_select = a.vendor.is_some() || !a.devices.is_empty() || a.node_group.is_some();
    if changes_select {
        let Some(select) = obj.get_mut("select").and_then(Value::as_object_mut) else {
            bail!(
                "gpu pool {} lists its devices by hand; change them with --pci",
                a.pool
            );
        };
        if let Some(v) = &a.vendor {
            select.insert("vendor_id".into(), json!(v));
        }
        if !a.devices.is_empty() {
            select.insert("device_ids".into(), json!(a.devices));
        }
        set_or_remove(select, "node_group", a.node_group.as_deref());
    }
    if !a.vgpu_types.is_empty() {
        obj.insert("vgpu_types".into(), json!(a.vgpu_types));
    }
    if a.no_vgpu_types {
        obj.remove("vgpu_types");
    }
    if !a.mig_layout.is_empty() {
        obj.insert("mig_layout".into(), json!(a.mig_layout));
    }
    set_or_remove(obj, "description", a.description.as_deref());
    if a.enable || a.disable {
        obj.insert("enabled".into(), json!(a.enable));
    }
    Ok(spec)
}

/// `Some("")`이면 칸을 빼고, `Some(v)`면 넣고, `None`이면 그대로
pub(crate) fn set_or_remove(obj: &mut Map<String, Value>, key: &str, v: Option<&str>) {
    match v {
        Some("") => {
            obj.remove(key);
        }
        Some(v) => {
            obj.insert(key.into(), json!(v));
        }
        None => {}
    }
}

/// 미리 보기 답 `{"bind":[{"node","address","functions":[…]}]}`의 표
fn bind_lines(out: &mut dyn Write, reply: &Value) -> std::io::Result<()> {
    let rows: Vec<Vec<String>> = reply["bind"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|b| {
            let functions: Vec<String> = b["functions"]
                .as_array()
                .into_iter()
                .flatten()
                .map(cell)
                .collect();
            vec![
                cell(&b["node"]),
                cell(&b["address"]),
                if functions.is_empty() {
                    "-".into()
                } else {
                    functions.join(",")
                },
            ]
        })
        .collect();
    if rows.is_empty() {
        return writeln!(out, "nothing to bind to vfio-pci");
    }
    writeln!(out, "would bind to vfio-pci:")?;
    table(out, &["NODE", "ADDRESS", "FUNCTIONS"], &rows)
}

/// `gpu pools`의 열
const POOL_HEADERS: &[&str] = &[
    "NAME", "MODE", "DEVICES", "PROFILES", "CAPACITY", "NODES", "ENABLED",
];

/// 풀이 장치를 고르는 조건의 짧은 글: `10de:20b5,20b6 group=gpu` 또는 `2 by hand`
fn select_cell(spec: &Value) -> String {
    let s = &spec["select"];
    if !s.is_object() {
        let n = spec["devices"].as_array().map_or(0, Vec::len);
        return format!("{n} by hand");
    }
    let ids: Vec<String> = s["device_ids"]
        .as_array()
        .into_iter()
        .flatten()
        .map(cell)
        .collect();
    let mut text = cell(&s["vendor_id"]);
    if !ids.is_empty() {
        text = format!("{text}:{}", ids.join(","));
    }
    if let Some(g) = s["node_group"].as_str() {
        text.push_str(&format!(" group={g}"));
    }
    text
}

fn list_cell(v: &Value) -> String {
    let items: Vec<String> = v.as_array().into_iter().flatten().map(cell).collect();
    if items.is_empty() {
        "-".into()
    } else {
        items.join(",")
    }
}

/// `gpu pools`의 한 행. 자리는 프로필마다 `쓰임/전체`(passthrough는 프로필 없이)
fn pool_row(p: &Value) -> Vec<String> {
    let spec = &p["spec"];
    let profiles = if spec["mig_layout"].is_array() {
        list_cell(&spec["mig_layout"])
    } else {
        list_cell(&spec["vgpu_types"])
    };
    let capacity: Vec<String> = p["status"]["capacity"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let used = format!("{}/{}", cell(&c["used"]), cell(&c["total"]));
            match c["profile"].as_str() {
                Some(profile) => format!("{profile} {used}"),
                None => used,
            }
        })
        .collect();
    let nodes = p["status"]["nodes"].as_array().cloned().unwrap_or_default();
    let ready = nodes.iter().filter(|n| n["ready"] == true).count();
    vec![
        cell(&p["name"]),
        cell(&spec["mode"]),
        select_cell(spec),
        profiles,
        if capacity.is_empty() {
            "-".into()
        } else {
            capacity.join(", ")
        },
        format!("{ready}/{} ready", nodes.len()),
        cell(&json!(spec["enabled"].as_bool().unwrap_or(true))),
    ]
}

/// `gpu list`의 열
const GPU_HEADERS: &[&str] = &[
    "NODE", "ADDRESS", "MODEL", "DRIVER", "POOL", "VMS", "UTIL", "MEMORY", "TEMP", "POWER",
];

fn opt<T>(v: Option<T>, f: impl Fn(T) -> String) -> String {
    v.map_or_else(|| "-".into(), f)
}

fn gib(mib: u64) -> String {
    format!("{:.1}", mib as f64 / 1024.0)
}

/// `gpu list`의 한 행. 메모리는 표본의 VRAM(없으면 장치의 크기), 쓰는 VM은 `이름(프로필)`
fn gpu_row(r: &GpuRow) -> Vec<String> {
    let d = &r.device;
    let s = r.sample.as_ref();
    let vms: Vec<String> = r
        .uses
        .iter()
        .map(|u| match &u.assignment.profile {
            Some(p) => format!("{}({p})", u.vm_name),
            None => u.vm_name.clone(),
        })
        .collect();
    let memory = match (
        s.and_then(|s| s.fb_used_mib),
        s.and_then(|s| s.fb_total_mib).or(d.memory_mib),
    ) {
        (Some(used), Some(total)) => format!("{}/{} GiB", gib(used), gib(total)),
        (None, Some(total)) => format!("{} GiB", gib(total)),
        _ => "-".into(),
    };
    vec![
        r.node_name.clone(),
        d.address.clone(),
        if d.model.is_empty() {
            format!("{}:{}", d.vendor_id, d.device_id)
        } else {
            d.model.clone()
        },
        d.driver.clone().unwrap_or_else(|| "-".into()),
        r.pool.clone().unwrap_or_else(|| "-".into()),
        if vms.is_empty() {
            "-".into()
        } else {
            vms.join(",")
        },
        opt(s.and_then(|s| s.util), |v| format!("{v:.0}%")),
        memory,
        opt(s.and_then(|s| s.temp_c), |v| format!("{v:.0}C")),
        opt(s.and_then(|s| s.power_w), |v| format!("{v:.0}W")),
    ]
}

pub(crate) async fn gpu(
    client: &Client,
    cmd: GpuCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = |pool: &str| format!("/gpu-pools/{}", seg(pool));
    match cmd {
        GpuCmd::List => {
            let resp = client.get("/gpus").await?;
            if json_out {
                print_json(out, &resp)?;
                return Ok(());
            }
            let list: GpuList = serde_json::from_value(resp).context("unexpected /gpus reply")?;
            let rows: Vec<Vec<String>> = list.items.iter().map(gpu_row).collect();
            table(out, GPU_HEADERS, &rows)?;
        }
        GpuCmd::Policy { policy } => {
            let settings = match policy {
                Some(p) => {
                    client
                        .patch(
                            "/settings",
                            &json!({ "gpu_policy": GpuMovePolicy::from(p) }),
                        )
                        .await?
                }
                None => client.get("/settings").await?,
            };
            let current = settings["spec"]["gpu_policy"].as_str().unwrap_or("block");
            if json_out {
                print_json(out, &json!({ "gpu_policy": current }))?;
            } else {
                writeln!(out, "cluster GPU move policy: {current}")?;
            }
        }
        GpuCmd::Pools => {
            let list = client.get("/gpu-pools").await?;
            crate::cli::print_list(out, json_out, &list, POOL_HEADERS, pool_row)?;
        }
        GpuCmd::Pool { cmd } => match cmd {
            GpuPoolCmd::Get { pool } => print_json(out, &client.get(&path(&pool)).await?)?,
            GpuPoolCmd::Create(a) => {
                let folders = folder_ids(client, &a.allowed_folders).await?;
                let body = json!({ "name": a.name, "spec": pool_create_spec(&a, folders)? });
                if a.dry_run {
                    let reply = client.post("/gpu-pools?dry_run=true", &body).await?;
                    return dry_run_out(out, &reply, json_out);
                }
                client.post("/gpu-pools", &body).await?;
                writeln!(out, "gpu pool {} created", a.name)?;
            }
            GpuPoolCmd::Set(a) => {
                let p = path(&a.pool);
                let current = client.get(&p).await?;
                let folders = folder_ids(client, &a.allowed_folders).await?;
                let spec = pool_set_spec(&a, &current, folders)?;
                let target = if a.dry_run {
                    format!("{p}?dry_run=true")
                } else {
                    p
                };
                let reply = put_spec_at(client, &target, &current, spec).await?;
                if a.dry_run {
                    return dry_run_out(out, &reply, json_out);
                }
                writeln!(out, "gpu pool {} updated", a.pool)?;
            }
            GpuPoolCmd::Delete { pool } => {
                client.delete(&path(&pool)).await?;
                writeln!(out, "gpu pool {pool} deleted")?;
            }
        },
    }
    Ok(())
}

/// 읽은 객체 `current`의 라벨과 새 `spec`을 그 revision으로(`If-Match`) `path`에 다시 쓴다.
pub(crate) async fn put_spec_at(
    client: &Client,
    path: &str,
    current: &Value,
    spec: Value,
) -> anyhow::Result<Value> {
    let labels = current.get("labels").cloned().unwrap_or_else(|| json!({}));
    client
        .send(
            client
                .request(Method::PUT, path)
                .header(reqwest::header::IF_MATCH, cell(&current["revision"]))
                .json(&json!({ "labels": labels, "spec": spec })),
        )
        .await
}

fn dry_run_out(out: &mut (dyn Write + Send), reply: &Value, json_out: bool) -> anyhow::Result<()> {
    if json_out {
        print_json(out, reply)?;
    } else {
        bind_lines(out, reply)?;
    }
    Ok(())
}

/// `node gpu`
#[derive(Subcommand)]
pub(crate) enum NodeGpuCmd {
    /// 준비 점검: IOMMU·인터럽트 재매핑·vfio·NVIDIA·장치별 격리·드라이버·VF·MIG. 줄마다 ok|warn|fail과 해결 명령 한 줄
    Check { node: String },
    /// 노드 GPU 설정(admin): SR-IOV VF 수와 GPU로 사용하지 않을 장치. 지정한 항목만 전체 교체한다.
    Set(NodeGpuSet),
    /// 노드 GPU 하나의 지표 기록 요약(사용률·메모리·온도·전력… — `GET /metrics/gpu/{node}/{address}`, 기본 최근 1시간)
    History {
        node: String,
        /// GPU의 PCI 주소(예: `0000:41:00.0`)
        address: String,
        #[command(flatten)]
        range: RangeArgs,
    },
}

#[derive(Args)]
#[command(group(ArgGroup::new("change").required(true).multiple(true).args([
    "vfs", "no_vfs", "exclude", "no_exclude",
])))]
pub(crate) struct NodeGpuSet {
    node: String,
    /// PF의 SR-IOV VF 수 `ADDRESS=N`(여러 번 지정 가능, VF 목록 전체를 변경한다). NVIDIA는 0이 아니면 모든 VF를 활성화한다.
    #[arg(long, value_name = "ADDRESS=N", value_parser = parse_vfs)]
    vfs: Vec<(String, u16)>,
    /// VF 설정을 모두 제거한다.
    #[arg(long, conflicts_with = "vfs")]
    no_vfs: bool,
    /// GPU로 사용하지 않을 장치 주소(여러 번 지정 가능, 목록 전체를 변경한다 — 예: 호스트 콘솔 GPU)
    #[arg(long, value_name = "ADDRESS")]
    exclude: Vec<String>,
    /// 제외 목록을 비운다.
    #[arg(long, conflicts_with = "exclude")]
    no_exclude: bool,
}

fn parse_vfs(s: &str) -> Result<(String, u16), String> {
    let (a, n) = s
        .split_once('=')
        .ok_or_else(|| format!("{s:?}: expected ADDRESS=N (e.g. 0000:41:00.0=8)"))?;
    if !orbivisor_types::gpu::is_pci_address(a) {
        return Err(format!("{a:?} is not a PCI address (e.g. 0000:41:00.0)"));
    }
    let n = n
        .parse::<u16>()
        .map_err(|_| format!("{n:?} is not a VF count"))?;
    Ok((a.to_string(), n))
}

/// `node gpu set`의 새 노드 본문: spec `gpu`에서 준 칸만 바꾸고, 둘 다 비면 `gpu`를 뺀다.
fn node_gpu_body(node: &Value, a: &NodeGpuSet) -> Value {
    let mut spec = node["spec"].clone();
    let mut gpu = spec["gpu"].as_object().cloned().unwrap_or_default();
    if !a.vfs.is_empty() {
        let vfs: Map<String, Value> = a.vfs.iter().map(|(k, n)| (k.clone(), json!(n))).collect();
        gpu.insert("vfs".into(), Value::Object(vfs));
    }
    if a.no_vfs {
        gpu.remove("vfs");
    }
    if !a.exclude.is_empty() {
        gpu.insert("exclude".into(), json!(a.exclude));
    }
    if a.no_exclude {
        gpu.remove("exclude");
    }
    if let Some(obj) = spec.as_object_mut() {
        if gpu.is_empty() {
            obj.remove("gpu");
        } else {
            obj.insert("gpu".into(), Value::Object(gpu));
        }
    }
    let labels = node.get("labels").cloned().unwrap_or_else(|| json!({}));
    json!({ "labels": labels, "spec": spec })
}

/// 점검 표와 고칠 명령 줄
fn check_lines(out: &mut dyn Write, lines: &[CheckLine]) -> std::io::Result<()> {
    if lines.is_empty() {
        return writeln!(out, "no GPU checks (the node has not reported GPUs)");
    }
    let state = |s: CheckState| match s {
        CheckState::Ok => "ok",
        CheckState::Warn => "warn",
        CheckState::Fail => "fail",
    };
    let rows: Vec<Vec<String>> = lines
        .iter()
        .map(|l| vec![state(l.state).into(), l.item.clone(), l.detail.clone()])
        .collect();
    table(out, &["STATE", "ITEM", "DETAIL"], &rows)?;
    for l in lines {
        if let Some(fix) = &l.fix {
            writeln!(out, "fix {}: {fix}", l.item)?;
        }
    }
    Ok(())
}

pub(crate) async fn node_gpu(
    client: &Client,
    cmd: NodeGpuCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        NodeGpuCmd::Check { node } => {
            let resp = client
                .get(&format!("/nodes/{}/gpu-check", seg(&node)))
                .await?;
            if json_out {
                print_json(out, &resp)?;
                return Ok(());
            }
            let lines: Vec<CheckLine> = serde_json::from_value(resp["items"].clone())
                .context("unexpected gpu-check reply")?;
            check_lines(out, &lines)?;
        }
        NodeGpuCmd::History {
            node,
            address,
            range,
        } => {
            let range = if range.given() {
                range
            } else {
                RangeArgs {
                    range: Some(RangeArg::Hour),
                    ..Default::default()
                }
            };
            let q = range.query(crate::metrics::now_ms())?;
            let reply = client
                .send(
                    client
                        .request(
                            Method::GET,
                            &format!("/metrics/gpu/{}/{}", seg(&node), seg(&address)),
                        )
                        .query(&q),
                )
                .await?;
            if json_out {
                print_json(out, &reply)?;
                return Ok(());
            }
            let reply = serde_json::from_value(reply).context("unexpected GPU metrics reply")?;
            crate::metrics::history_table(out, &reply)?;
        }
        NodeGpuCmd::Set(a) => {
            put_node(client, &a.node, |n| node_gpu_body(n, &a)).await?;
            writeln!(out, "node {}: GPU settings updated", a.node)?;
        }
    }
    Ok(())
}

/// `vm create|set`의 GPU 값. 지정하지 않은 값은 그대로다.
#[derive(Debug, Default, Clone, PartialEq, Eq, Args)]
pub(crate) struct VmGpuArgs {
    /// GPU 요청 `POOL[:PROFILE][xN][@DEVICE][,soft][,display]`(여러 번 지정 가능, `vm set`은 목록 전체를 변경한다):
    /// 예 `a100x2`, `l40s:L40S-4Q`, `a100@0000:41:00.0`(그 장치에 고정 — `--node`가 필요, `,soft`면 그 장치를
    /// 사용할 수 없을 때 같은 풀의 다른 장치), `a100,display`(이 GPU를 주 화면으로 — 에뮬레이션 화면 비활성화).
    /// vgpu·mig 풀은 프로필이 필요하다. x와 숫자로 끝나는 이름은 개수를 지정해야 한다(`rtx6000x1`). 실행 중인 VM은
    /// 다음 시작 때 변경된다.
    #[arg(
        long = "gpu",
        value_name = "POOL[:PROFILE][xN][@DEVICE][,soft][,display]",
        value_parser = parse_gpu
    )]
    pub gpus: Vec<GpuRequest>,
    /// 이 노드 그룹의 노드에 배치한다(`vm set`에서 `""`이면 제거한다).
    #[arg(long, value_name = "GROUP")]
    pub node_group: Option<String>,
    /// 노드 그룹의 적용 수준: hard(필수, 기본 — 그룹 외부에 배치하지 않음)·soft(권장, 벌점)
    #[arg(long, value_enum, requires = "node_group")]
    pub node_group_mode: Option<StrictArg>,
    /// GPU VM을 라이브 마이그레이션할 수 없을 때(노드 비우기·DPM)의 동작(기본 block)
    #[arg(long, value_enum)]
    pub gpu_policy: Option<PolicyArg>,
    /// passthrough GPU 지표를 게스트 에이전트(`nvidia-smi`)로 읽는다.
    #[arg(long, value_enum, value_name = "on|off")]
    pub gpu_guest_metrics: Option<Switch>,
}

impl VmGpuArgs {
    pub fn given(&self) -> bool {
        *self != Self::default()
    }

    /// VM spec에 준 값만 넣는다. `--gpu`는 청구 목록 전체, `--node-group`은 `placement`의 그룹(다른 칸은 그대로).
    pub fn apply(&self, spec: &mut Value) {
        if !self.gpus.is_empty() {
            spec["gpus"] = json!(self.gpus);
        }
        if let Some(group) = &self.node_group {
            let mut placement = spec["placement"].as_object().cloned().unwrap_or_default();
            set_or_remove(&mut placement, "node_group", Some(group));
            match self.node_group_mode.map(Strictness::from) {
                Some(Strictness::Soft) if !group.is_empty() => {
                    placement.insert("mode".into(), json!("soft"));
                }
                _ => {
                    placement.remove("mode");
                }
            }
            set_placement(spec, placement);
        }
        if let Some(p) = self.gpu_policy {
            spec["gpu_policy"] = json!(GpuMovePolicy::from(p));
        }
        match self.gpu_guest_metrics {
            Some(Switch::On) => spec["gpu_guest_metrics"] = json!(true),
            Some(Switch::Off) => {
                if let Some(obj) = spec.as_object_mut() {
                    obj.remove("gpu_guest_metrics");
                }
            }
            None => {}
        }
    }
}

/// `placement`를 쓰되, 남은 것이 없으면(고정 아님·그룹 없음·신뢰 요구 없음) 칸을 뺀다.
pub(crate) fn set_placement(spec: &mut Value, mut placement: Map<String, Value>) {
    if placement.get("pinned") == Some(&json!(false)) {
        placement.remove("pinned");
    }
    let Some(obj) = spec.as_object_mut() else {
        return;
    };
    if placement.is_empty() {
        obj.remove("placement");
    } else {
        placement.entry("pinned").or_insert_with(|| json!(false));
        obj.insert("placement".into(), Value::Object(placement));
    }
}

/// `--gpu POOL[:PROFILE][xN][@DEVICE][,soft][,display]`
pub(crate) fn parse_gpu(s: &str) -> Result<GpuRequest, String> {
    let mut parts = s.split(',');
    let main = parts.next().unwrap_or_default();
    let (mut pin, mut display) = (Strictness::Hard, false);
    for flag in parts {
        match flag {
            "soft" => pin = Strictness::Soft,
            "display" => display = true,
            other => {
                return Err(format!(
                    "{s:?}: unknown option {other:?} after ',' (soft or display)"
                ));
            }
        }
    }
    let mut request = parse_gpu_main(s, main)?;
    request.pin = pin;
    request.display = display;
    request.validate().map_err(|e| format!("{s:?}: {e}"))?;
    Ok(request)
}

/// `POOL[:PROFILE][xN][@DEVICE]`(`s`는 오류 글에 쓰는 전체 값)
fn parse_gpu_main(s: &str, main: &str) -> Result<GpuRequest, String> {
    let (rest, device) = match main.rsplit_once('@') {
        Some((r, d)) => (r, Some(d.to_string())),
        None => (main, None),
    };
    let (rest, count) = match rest.rsplit_once('x') {
        Some((r, n)) if !r.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
            let count = n.parse::<u8>().ok().filter(|c| (1..=8).contains(c)).ok_or_else(|| {
                format!(
                    "{s:?}: count {n} is not 1-8 (a name that ends in x and digits needs a count, e.g. {rest}x1)"
                )
            })?;
            (r, count)
        }
        _ => (rest, 1),
    };
    let (pool, profile) = match rest.split_once(':') {
        Some((p, profile)) if !profile.is_empty() => (p, Some(profile.to_string())),
        Some(_) => return Err(format!("{s:?}: the profile after ':' is empty")),
        None => (rest, None),
    };
    let request = GpuRequest {
        profile,
        count,
        device,
        ..GpuRequest::new(pool)
    };
    request.validate().map_err(|e| format!("{s:?}: {e}"))?;
    Ok(request)
}

/// `vm move VM NODE --cold`: 끄고 옮겨 켜는 Task(`vm-move-cold`)를 기다린다. 꺼진 VM은 노드만 바뀐다.
pub(crate) async fn vm_move(
    client: &Client,
    vm: &str,
    node: &str,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let task = client
        .post(
            &format!("/vms/{}/move", seg(vm)),
            &json!({ "node": node, "cold": true }),
        )
        .await?;
    client.wait_task_for(&task, MIGRATE_WAIT).await?;
    writeln!(out, "vm {vm}: moved to {node} (cold)")?;
    Ok(())
}

/// 할당 하나의 인스턴스 칸: mdev UUID, VF 주소, MIG `gi N ci M`, 없으면 `-`
fn instance_cell(a: &GpuAssignment) -> String {
    if let Some(v) = &a.vgpu {
        let at = match (&v.uuid, &v.vf) {
            (Some(u), _) => u.to_string(),
            (None, Some(vf)) => vf.clone(),
            (None, None) => "-".into(),
        };
        return format!("{} {at}", v.type_id);
    }
    if let Some(m) = &a.mig {
        return match m.ci {
            Some(ci) => format!("mig gi {} ci {ci}", m.gi),
            None => format!("mig gi {}", m.gi),
        };
    }
    "-".into()
}

/// 청구 하나를 `POOL[:PROFILE][xN][@DEVICE]`로
fn request_text(r: &GpuRequest) -> String {
    let mut s = r.pool.clone();
    if let Some(p) = &r.profile {
        s = format!("{s}:{p}");
    }
    if r.count != 1 {
        s = format!("{s}x{}", r.count);
    }
    if let Some(d) = &r.device {
        s = format!("{s}@{d}");
    }
    if r.pin == Strictness::Soft {
        s.push_str(",soft");
    }
    if r.display {
        s.push_str(",display");
    }
    s
}

/// `vm gpu VM`: 청구·할당 표와 VM GPU 지표 기록 요약(`GET /metrics/vm-gpu/{id}`, 기본 지난 1시간)
pub(crate) async fn vm_gpu(
    client: &Client,
    vm: &str,
    range: RangeArgs,
    json_out: bool,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let v = client.get(&format!("/vms/{}", seg(vm))).await?;
    let requests: Vec<GpuRequest> =
        serde_json::from_value(v["spec"]["gpus"].clone()).unwrap_or_default();
    let assignments: Vec<GpuAssignment> =
        serde_json::from_value(v["status"]["gpus"].clone()).unwrap_or_default();
    let range = if range.given() {
        range
    } else {
        RangeArgs {
            range: Some(RangeArg::Hour),
            ..Default::default()
        }
    };
    let path = format!("/metrics/vm-gpu/{}", seg(&cell(&v["id"])));
    let metrics = if assignments.is_empty() {
        Ok(Value::Null)
    } else {
        let q = range.query(crate::metrics::now_ms())?;
        client
            .send(client.request(Method::GET, &path).query(&q))
            .await
    };
    if json_out {
        let metrics = metrics.unwrap_or(Value::Null);
        print_json(
            out,
            &json!({ "requests": requests, "assignments": assignments, "metrics": metrics }),
        )?;
        return Ok(());
    }
    if requests.is_empty() && assignments.is_empty() {
        writeln!(out, "vm {vm} has no GPUs")?;
        return Ok(());
    }
    let texts: Vec<String> = requests.iter().map(request_text).collect();
    writeln!(
        out,
        "requests: {}",
        if texts.is_empty() {
            "-".into()
        } else {
            texts.join(", ")
        }
    )?;
    if assignments.is_empty() {
        writeln!(out, "no GPU assigned (the VM is not running)")?;
        return Ok(());
    }
    let names = node_names(client).await;
    let rows: Vec<Vec<String>> = assignments
        .iter()
        .map(|a| {
            let node = a.node.to_string();
            vec![
                a.pool.clone(),
                a.profile.clone().unwrap_or_else(|| "-".into()),
                names
                    .iter()
                    .find(|(id, _)| *id == node)
                    .map_or(node.clone(), |(_, n)| n.clone()),
                a.address.clone(),
                instance_cell(a),
            ]
        })
        .collect();
    table(
        out,
        &["POOL", "PROFILE", "NODE", "ADDRESS", "INSTANCE"],
        &rows,
    )?;
    match metrics {
        Ok(reply) => match serde_json::from_value(reply) {
            Ok(reply) => crate::metrics::history_table(out, &reply)?,
            Err(e) => writeln!(err, "note: unexpected GPU metrics reply: {e}")?,
        },
        Err(e) => writeln!(err, "note: no GPU metrics: {e:#}")?,
    }
    Ok(())
}

/// 노드 (id, 이름). 읽지 못하면(권한) 비어 id를 그대로 보인다.
pub(crate) async fn node_names(client: &Client) -> Vec<(String, String)> {
    let Ok(list) = client.get("/nodes").await else {
        return Vec::new();
    };
    list["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|n| (cell(&n["id"]), cell(&n["name"])))
        .collect()
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::fake_api::{Reply, fake_api, fake_api_with};

    #[derive(Parser)]
    struct T {
        #[command(subcommand)]
        cmd: GpuCmd,
    }

    #[derive(Parser)]
    struct N {
        #[command(subcommand)]
        cmd: NodeGpuCmd,
    }

    #[derive(Parser)]
    struct V {
        #[command(flatten)]
        gpu: VmGpuArgs,
    }

    fn parse(args: &[&str]) -> Result<GpuCmd, clap::Error> {
        T::try_parse_from(std::iter::once("gpu").chain(args.iter().copied())).map(|t| t.cmd)
    }

    fn vm_args(args: &[&str]) -> VmGpuArgs {
        V::try_parse_from(std::iter::once("vm").chain(args.iter().copied()))
            .unwrap()
            .gpu
    }

    /// `POOL[:PROFILE][xN][@DEVICE]` 표
    #[test]
    fn gpu_request_syntax() {
        let req = |pool: &str, profile: Option<&str>, count: u8, device: Option<&str>| GpuRequest {
            profile: profile.map(str::to_string),
            count,
            device: device.map(str::to_string),
            ..GpuRequest::new(pool)
        };
        for (text, want) in [
            ("a100", req("a100", None, 1, None)),
            ("a100x2", req("a100", None, 2, None)),
            ("l40s:L40S-4Q", req("l40s", Some("L40S-4Q"), 1, None)),
            ("l40s:L40S-4Qx8", req("l40s", Some("L40S-4Q"), 8, None)),
            (
                "a100@0000:41:00.0",
                req("a100", None, 1, Some("0000:41:00.0")),
            ),
            (
                "mig:A100-3-20Cx3@0000:41:00.0",
                req("mig", Some("A100-3-20C"), 3, Some("0000:41:00.0")),
            ),
            ("rtx6000x1", req("rtx6000", None, 1, None)),
            ("mig:3g.40gb", req("mig", Some("3g.40gb"), 1, None)),
            (
                "a100@0000:41:00.0,soft",
                GpuRequest {
                    pin: Strictness::Soft,
                    ..req("a100", None, 1, Some("0000:41:00.0"))
                },
            ),
            (
                "a100,display",
                GpuRequest {
                    display: true,
                    ..req("a100", None, 1, None)
                },
            ),
        ] {
            assert_eq!(parse_gpu(text).unwrap(), want, "{text}");
        }
        for (bad, why) in [
            ("rtx6000", "count 6000 is not 1-8"),
            ("a100x9", "count 9 is not 1-8"),
            ("a100x0", "count 0 is not 1-8"),
            ("a100:", "profile after ':' is empty"),
            ("a100@41:00.0", "not a PCI address"),
            ("A100", "not a valid name"),
            ("", "not a valid name"),
            ("a100,soft", "pin"),
            ("a100,fast", "unknown option \"fast\""),
        ] {
            let err = parse_gpu(bad).unwrap_err();
            assert!(err.contains(why), "{bad}: {err}");
        }
        assert_eq!(
            request_text(&parse_gpu("mig:A100-3-20Cx3@0000:41:00.0").unwrap()),
            "mig:A100-3-20Cx3@0000:41:00.0"
        );
        assert_eq!(request_text(&parse_gpu("a100").unwrap()), "a100");
        assert_eq!(
            request_text(&parse_gpu("a100@0000:41:00.0,display,soft").unwrap()),
            "a100@0000:41:00.0,soft,display"
        );
    }

    /// VM의 GPU 값은 준 것만 spec에 들어가고, 노드 그룹은 `placement`의 다른 칸(고정)을 그대로 둔다.
    #[test]
    fn vm_gpu_values_go_into_the_spec() {
        let a = vm_args(&[
            "--gpu",
            "a100x2",
            "--gpu",
            "l40s:L40S-4Q",
            "--node-group",
            "gpu",
            "--node-group-mode",
            "soft",
            "--gpu-policy",
            "restart",
            "--gpu-guest-metrics",
            "on",
        ]);
        assert!(a.given());
        let mut spec = json!({ "memory_mib": 1024, "placement": { "pinned": true } });
        a.apply(&mut spec);
        assert_eq!(
            spec,
            json!({
                "memory_mib": 1024,
                "gpus": [{ "pool": "a100", "count": 2 }, { "pool": "l40s", "profile": "L40S-4Q" }],
                "placement": { "pinned": true, "node_group": "gpu", "mode": "soft" },
                "gpu_policy": "restart",
                "gpu_guest_metrics": true
            })
        );
        // 그룹을 빼면(`""`) 고정만 남고, 고정도 없으면 `placement`가 빠진다.
        let mut kept = spec.clone();
        vm_args(&["--node-group", "", "--gpu-guest-metrics", "off"]).apply(&mut kept);
        assert_eq!(kept["placement"], json!({ "pinned": true }));
        assert!(kept.get("gpu_guest_metrics").is_none());
        let mut spec = json!({ "placement": { "pinned": false, "node_group": "gpu" } });
        vm_args(&["--node-group", ""]).apply(&mut spec);
        assert_eq!(spec, json!({}));
        // 새 VM의 그룹은 hard(기본 — `mode`를 쓰지 않음)
        let mut spec = json!({});
        vm_args(&["--node-group", "gpu"]).apply(&mut spec);
        assert_eq!(
            spec,
            json!({ "placement": { "pinned": false, "node_group": "gpu" } })
        );
        assert!(!vm_args(&[]).given());
        assert!(V::try_parse_from(["vm", "--node-group-mode", "soft"]).is_err());
        assert!(V::try_parse_from(["vm", "--gpu", "a100x9"]).is_err());
        assert!(V::try_parse_from(["vm", "--gpu-policy", "drain"]).is_err());
    }

    /// 풀 만들기는 조건 셀렉터로, 모양 검사를 먼저 하고, `--dry-run`은 `?dry_run=true`로 묶을 함수를 보인다.
    #[tokio::test]
    async fn pool_create_and_dry_run() {
        let GpuCmd::Pool {
            cmd: GpuPoolCmd::Create(a),
        } = parse(&[
            "pool",
            "create",
            "a100",
            "--mode",
            "mig",
            "--vendor",
            "10de",
            "--device",
            "20b5,20f1",
            "--node-group",
            "gpu",
            "--vgpu-type",
            "A100-3-20C",
            "--mig-layout",
            "3g.40gb,2g.20gb,2g.20gb",
            "--dry-run",
        ])
        .unwrap()
        else {
            unreachable!()
        };
        assert_eq!(
            json!(pool_create_spec(&a, vec![]).unwrap()),
            json!({
                "mode": "mig",
                "select": { "vendor_id": "10de", "device_ids": ["20b5", "20f1"], "node_group": "gpu" },
                "vgpu_types": ["A100-3-20C"],
                "mig_layout": ["3g.40gb", "2g.20gb", "2g.20gb"],
                "enabled": true
            })
        );
        for (args, why) in [
            (
                &["pool", "create", "p", "--mode", "mig", "--vendor", "10de"][..],
                "mig pools need a mig_layout",
            ),
            (
                &[
                    "pool",
                    "create",
                    "p",
                    "--mode",
                    "passthrough",
                    "--vendor",
                    "10DE",
                ],
                "not a PCI id",
            ),
            (
                &[
                    "pool",
                    "create",
                    "p",
                    "--mode",
                    "passthrough",
                    "--vendor",
                    "10de",
                    "--vgpu-type",
                    "X-1Q",
                ],
                "passthrough pools take no vgpu_types",
            ),
        ] {
            let GpuCmd::Pool {
                cmd: GpuPoolCmd::Create(a),
            } = parse(args).unwrap()
            else {
                unreachable!()
            };
            let err = format!("{:#}", pool_create_spec(&a, vec![]).unwrap_err());
            assert!(err.contains(why), "{err}");
        }
        assert!(parse(&["pool", "create", "p", "--vendor", "10de"]).is_err());
        // 손 목록 풀·VF·폴더 제한
        let GpuCmd::Pool {
            cmd: GpuPoolCmd::Create(m),
        } = parse(&[
            "pool",
            "create",
            "p",
            "--mode",
            "passthrough",
            "--pci",
            "svc01/0000:41:00.0",
            "--pci",
            "svc02/0000:81:00.0",
        ])
        .unwrap()
        else {
            unreachable!()
        };
        let team = Uuid::from_u128(7);
        assert_eq!(
            json!(pool_create_spec(&m, vec![team]).unwrap()),
            json!({
                "mode": "passthrough",
                "devices": [
                    { "node": "svc01", "address": "0000:41:00.0" },
                    { "node": "svc02", "address": "0000:81:00.0" },
                ],
                "allowed_folders": [team],
                "enabled": true
            })
        );
        let GpuCmd::Pool {
            cmd: GpuPoolCmd::Create(v),
        } = parse(&[
            "pool",
            "create",
            "p",
            "--mode",
            "passthrough",
            "--vendor",
            "10de",
            "--vf",
        ])
        .unwrap()
        else {
            unreachable!()
        };
        assert_eq!(
            json!(pool_create_spec(&v, vec![]).unwrap())["select"],
            json!({ "vendor_id": "10de", "vf": true })
        );
        assert!(parse(&["pool", "create", "p", "--mode", "passthrough"]).is_err());
        assert!(
            parse(&[
                "pool",
                "create",
                "p",
                "--mode",
                "passthrough",
                "--pci",
                "0000:41:00.0"
            ])
            .is_err()
        );
        assert!(
            parse(&[
                "pool",
                "create",
                "p",
                "--mode",
                "passthrough",
                "--vendor",
                "10de",
                "--pci",
                "a/b"
            ])
            .is_err()
        );
        assert!(parse(&["pool", "create", "p", "--mode", "x", "--vendor", "10de"]).is_err());

        let (client, seen) = fake_api(|_, _| {
            (
                200,
                json!({ "bind": [
                    { "node": "svc01", "address": "0000:41:00.0", "functions": ["0000:41:00.0", "0000:41:00.1"] },
                    { "node": "svc02", "address": "0000:81:00.0", "functions": [] }
                ] }),
            )
        })
        .await;
        let mut out = Vec::new();
        gpu(
            &client,
            GpuCmd::Pool {
                cmd: GpuPoolCmd::Create(a),
            },
            false,
            &mut out,
        )
        .await
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "would bind to vfio-pci:\n\
             NODE   ADDRESS       FUNCTIONS\n\
             svc01  0000:41:00.0  0000:41:00.0,0000:41:00.1\n\
             svc02  0000:81:00.0  -\n"
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].line, "POST /api/v1/gpu-pools?dry_run=true HTTP/1.1");
        assert_eq!(seen[0].body["name"], "a100");
        assert_eq!(seen[0].body["spec"]["mode"], "mig");
        let mut out = Vec::new();
        bind_lines(&mut out, &json!({ "bind": [] })).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "nothing to bind to vfio-pci\n"
        );
    }

    /// `gpu pool set`은 준 값만 바꾸고 읽은 revision으로 다시 쓴다. 손으로 적은 장치의 풀은 조건을 바꿀 수 없다.
    #[tokio::test]
    async fn pool_set_changes_given_values() {
        let pool = json!({
            "name": "l40s", "revision": 4, "labels": { "team": "ml" },
            "spec": {
                "mode": "vgpu",
                "select": { "vendor_id": "10de", "device_ids": ["26b9"], "node_group": "gpu" },
                "vgpu_types": ["L40S-4Q"], "description": "old", "enabled": true
            }
        });
        let GpuCmd::Pool {
            cmd: GpuPoolCmd::Set(a),
        } = parse(&[
            "pool",
            "set",
            "l40s",
            "--node-group",
            "",
            "--vgpu-type",
            "L40S-4Q,L40S-12Q",
            "--description",
            "",
            "--disable",
        ])
        .unwrap()
        else {
            unreachable!()
        };
        assert_eq!(
            pool_set_spec(&a, &pool, vec![]).unwrap(),
            json!({
                "mode": "vgpu",
                "select": { "vendor_id": "10de", "device_ids": ["26b9"] },
                "vgpu_types": ["L40S-4Q", "L40S-12Q"], "enabled": false
            })
        );
        let by_hand = json!({ "spec": { "mode": "passthrough", "devices": [{ "node": "svc01", "address": "0000:41:00.0" }] } });
        let GpuCmd::Pool {
            cmd: GpuPoolCmd::Set(b),
        } = parse(&["pool", "set", "p", "--device", "20b5"]).unwrap()
        else {
            unreachable!()
        };
        assert!(
            format!("{:#}", pool_set_spec(&b, &by_hand, vec![]).unwrap_err()).contains("by hand")
        );
        // 손 목록 바꾸기는 손 목록 풀만, 폴더 제한은 넣고 없앤다
        let GpuCmd::Pool {
            cmd: GpuPoolCmd::Set(c),
        } = parse(&[
            "pool",
            "set",
            "p",
            "--pci",
            "svc02/0000:81:00.0",
            "--allowed-folder",
            "/team",
        ])
        .unwrap()
        else {
            unreachable!()
        };
        let team = Uuid::from_u128(7);
        assert_eq!(
            pool_set_spec(&c, &by_hand, vec![team]).unwrap(),
            json!({
                "mode": "passthrough",
                "devices": [{ "node": "svc02", "address": "0000:81:00.0" }],
                "allowed_folders": [team],
            })
        );
        assert!(
            format!("{:#}", pool_set_spec(&c, &pool, vec![]).unwrap_err()).contains("by model")
        );
        let GpuCmd::Pool {
            cmd: GpuPoolCmd::Set(d),
        } = parse(&["pool", "set", "p", "--no-allowed-folders"]).unwrap()
        else {
            unreachable!()
        };
        let limited = json!({ "spec": { "mode": "passthrough", "allowed_folders": [team] } });
        assert_eq!(
            pool_set_spec(&d, &limited, vec![]).unwrap(),
            json!({ "mode": "passthrough" })
        );
        assert!(parse(&["pool", "set", "p"]).is_err());
        assert!(parse(&["pool", "set", "p", "--enable", "--disable"]).is_err());

        let reply = pool.clone();
        let (client, seen) = fake_api_with(move |s| match s.method() {
            "GET" => Reply::Json(200, reply.clone()),
            _ => Reply::Json(200, json!({})),
        })
        .await;
        let mut out = Vec::new();
        gpu(
            &client,
            GpuCmd::Pool {
                cmd: GpuPoolCmd::Set(a),
            },
            false,
            &mut out,
        )
        .await
        .unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "gpu pool l40s updated\n");
        let seen = seen.lock().unwrap();
        assert_eq!(seen[1].line, "PUT /api/v1/gpu-pools/l40s HTTP/1.1");
        assert_eq!(seen[1].if_match.as_deref(), Some("4"));
        assert_eq!(seen[1].body["labels"], json!({ "team": "ml" }));
        assert_eq!(seen[1].body["spec"]["enabled"], false);
    }

    /// `gpu pools`와 `gpu list`의 표
    #[tokio::test]
    async fn pools_and_gpus_tables() {
        let pools = json!({ "items": [
            { "name": "a100", "spec": { "mode": "passthrough", "select": { "vendor_id": "10de", "device_ids": ["20b5"] } },
              "status": { "nodes": [{ "node": "svc01", "devices": ["0000:41:00.0"], "ready": true },
                                    { "node": "svc02", "devices": ["0000:41:00.0"], "ready": false, "error": "IOMMU off" }],
                          "capacity": [{ "total": 2, "used": 1 }] } },
            { "name": "l40s", "spec": { "mode": "vgpu", "select": { "vendor_id": "10de", "node_group": "gpu" },
                                        "vgpu_types": ["L40S-4Q", "L40S-12Q"], "enabled": false },
              "status": { "capacity": [{ "profile": "L40S-4Q", "total": 12, "used": 3 }, { "profile": "L40S-12Q", "total": 4, "used": 0 }] } },
            { "name": "mig", "spec": { "mode": "mig", "devices": [{ "node": "svc01", "address": "0000:81:00.0" }],
                                       "mig_layout": ["3g.40gb", "2g.20gb"] } }
        ] });
        let gpus = json!({ "items": [
            { "node": "01890000-0000-7000-8000-000000000001", "node_name": "svc01",
              "device": { "address": "0000:41:00.0", "vendor_id": "10de", "device_id": "20b5", "vendor": "nvidia",
                          "model": "NVIDIA A100 80GB PCIe", "isolation": { "state": "isolated" }, "driver": "vfio-pci",
                          "memory_mib": 81920 },
              "pool": "a100",
              "uses": [{ "vm": "01890000-0000-7000-8000-000000000009", "vm_name": "train",
                         "assignment": { "pool": "a100", "node": "01890000-0000-7000-8000-000000000001", "address": "0000:41:00.0" } }],
              "sample": { "address": "0000:41:00.0", "util": 87.4, "fb_used_mib": 40960, "fb_total_mib": 81920,
                          "temp_c": 61.2, "power_w": 250.6 } },
            { "node": "01890000-0000-7000-8000-000000000002", "node_name": "svc02",
              "device": { "address": "0000:81:00.0", "vendor_id": "1002", "device_id": "740f", "vendor": "amd",
                          "model": "", "isolation": { "state": "isolated" } } }
        ] });
        let (client, _) = fake_api(move |_, path| match path {
            "/api/v1/gpu-pools" => (200, pools.clone()),
            _ => (200, gpus.clone()),
        })
        .await;
        let mut out = Vec::new();
        gpu(&client, GpuCmd::Pools, false, &mut out).await.unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "NAME  MODE         DEVICES         PROFILES          CAPACITY                    NODES      ENABLED\n\
             a100  passthrough  10de:20b5       -                 1/2                         1/2 ready  true\n\
             l40s  vgpu         10de group=gpu  L40S-4Q,L40S-12Q  L40S-4Q 3/12, L40S-12Q 0/4  0/0 ready  false\n\
             mig   mig          1 by hand       3g.40gb,2g.20gb   -                           0/0 ready  true\n"
        );
        let mut out = Vec::new();
        gpu(&client, GpuCmd::List, false, &mut out).await.unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "NODE   ADDRESS       MODEL                  DRIVER    POOL  VMS    UTIL  MEMORY         TEMP  POWER\n\
             svc01  0000:41:00.0  NVIDIA A100 80GB PCIe  vfio-pci  a100  train  87%   40.0/80.0 GiB  61C   251W\n\
             svc02  0000:81:00.0  1002:740f              -         -     -      -     -              -     -\n"
        );
    }

    /// `node gpu check`는 표와 고칠 명령 줄, `node gpu set`은 spec `gpu`의 준 칸만 바꾼다(둘 다 비면 `gpu`를 뺀다).
    #[tokio::test]
    async fn node_gpu_check_and_set() {
        let (client, seen) = fake_api_with(|s| match (s.method(), s.path()) {
            ("GET", "/api/v1/nodes/svc01/gpu-check") => Reply::Json(
                200,
                json!({ "items": [
                    { "item": "iommu", "state": "fail", "detail": "IOMMU is off",
                      "fix": "grubby --update-kernel=ALL --args=\"intel_iommu=on amd_iommu=on iommu=pt\" && reboot" },
                    { "item": "0000:41:00.0 isolation", "state": "ok", "detail": "isolated (group 42)" }
                ] }),
            ),
            ("GET", _) => Reply::Json(
                200,
                json!({ "id": "n1", "revision": 7, "spec": { "address": "a:8006", "gpu": { "vfs": { "0000:41:00.0": 4 }, "exclude": ["0000:03:00.0"] } } }),
            ),
            _ => Reply::Json(200, json!({})),
        })
        .await;
        let mut out = Vec::new();
        node_gpu(
            &client,
            NodeGpuCmd::Check {
                node: "svc01".into(),
            },
            false,
            &mut out,
        )
        .await
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "STATE  ITEM                    DETAIL\n\
             fail   iommu                   IOMMU is off\n\
             ok     0000:41:00.0 isolation  isolated (group 42)\n\
             fix iommu: grubby --update-kernel=ALL --args=\"intel_iommu=on amd_iommu=on iommu=pt\" && reboot\n"
        );
        let mut out = Vec::new();
        check_lines(&mut out, &[]).unwrap();
        assert!(String::from_utf8(out).unwrap().starts_with("no GPU checks"));

        let set = |args: &[&str]| -> NodeGpuSet {
            match N::try_parse_from([&["node", "set", "svc01"][..], args].concat())
                .unwrap()
                .cmd
            {
                NodeGpuCmd::Set(s) => s,
                _ => unreachable!(),
            }
        };
        let NodeGpuCmd::Set(a) = N::try_parse_from([
            "node",
            "set",
            "svc01",
            "--vfs",
            "0000:41:00.0=8",
            "--vfs",
            "0000:42:00.0=0",
        ])
        .unwrap()
        .cmd
        else {
            unreachable!()
        };
        let mut out = Vec::new();
        node_gpu(&client, NodeGpuCmd::Set(a), false, &mut out)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "node svc01: GPU settings updated\n"
        );
        {
            let seen = seen.lock().unwrap();
            let put = seen.last().unwrap();
            assert_eq!(put.line, "PUT /api/v1/nodes/svc01 HTTP/1.1");
            assert_eq!(put.if_match.as_deref(), Some("7"));
            assert_eq!(
                put.body,
                json!({ "labels": {}, "spec": { "address": "a:8006", "gpu": {
                    "vfs": { "0000:41:00.0": 8, "0000:42:00.0": 0 }, "exclude": ["0000:03:00.0"] } } })
            );
        }
        let node =
            json!({ "spec": { "address": "a:8006", "gpu": { "exclude": ["0000:03:00.0"] } } });
        assert_eq!(
            node_gpu_body(&node, &set(&["--no-exclude"])),
            json!({ "labels": {}, "spec": { "address": "a:8006" } })
        );
        assert!(N::try_parse_from(["node", "set", "svc01"]).is_err());
        assert!(N::try_parse_from(["node", "set", "svc01", "--vfs", "41:00.0=8"]).is_err());
        assert!(N::try_parse_from(["node", "set", "svc01", "--vfs", "0000:41:00.0=x"]).is_err());
    }

    /// `gpu policy`: 값 없이는 설정을 읽고(없으면 block), 값을 주면 설정 `gpu_policy`를 바꾼다.
    #[tokio::test]
    async fn gpu_policy_reads_and_sets_the_cluster_default() {
        let (client, seen) = fake_api(|method, _| match method {
            "PATCH" => (200, json!({ "spec": { "gpu_policy": "restart" } })),
            _ => (200, json!({ "spec": {} })),
        })
        .await;
        let mut out = Vec::new();
        gpu(&client, parse(&["policy"]).unwrap(), false, &mut out)
            .await
            .unwrap();
        gpu(
            &client,
            parse(&["policy", "restart"]).unwrap(),
            false,
            &mut out,
        )
        .await
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "cluster GPU move policy: block\ncluster GPU move policy: restart\n"
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].line, "GET /api/v1/settings HTTP/1.1");
        assert_eq!(seen[1].line, "PATCH /api/v1/settings HTTP/1.1");
        assert_eq!(seen[1].body, json!({ "gpu_policy": "restart" }));
        assert!(parse(&["policy", "later"]).is_err());
    }

    /// `vm move --cold`는 `{node, cold: true}`를 보내고 Task를 기다린다.
    #[tokio::test]
    async fn vm_move_waits_for_the_task() {
        let (client, seen) = fake_api(|method, _| match method {
            "POST" => (
                202,
                json!({ "id": "t1", "spec": { "op": { "kind": "vm-move-cold" } } }),
            ),
            _ => (
                200,
                json!({ "id": "t1", "status": { "state": "succeeded" } }),
            ),
        })
        .await;
        let mut out = Vec::new();
        vm_move(&client, "train", "svc02", &mut out).await.unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "vm train: moved to svc02 (cold)\n"
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].line, "POST /api/v1/vms/train/move HTTP/1.1");
        assert_eq!(seen[0].body, json!({ "node": "svc02", "cold": true }));
        assert_eq!(seen[1].line, "GET /api/v1/tasks/t1 HTTP/1.1");
    }

    /// `node gpu history`: GPU 하나의 기록 요약(범위를 그대로 묻는다)
    #[tokio::test]
    async fn node_gpu_history_summarises_one_gpu() {
        let (client, seen) = fake_api(|_, _| {
            (
                200,
                json!({
                    "tier": "min1", "step_ms": 60_000, "start": 1_762_387_200_000i64,
                    "columns": { "util": { "avg": [40.0, 60.0], "max": [50.0, 90.0], "min": [30.0, 40.0] } },
                    "stats": { "util": { "avg": 50.0, "max": 90.0, "min": 30.0 } },
                    "pct": { "util": { "p50": 50.0, "p95": 88.0, "approx": false } }
                }),
            )
        })
        .await;
        let N { cmd } =
            N::try_parse_from(["n", "history", "svc01", "0000:41:00.0", "--range", "day"]).unwrap();
        let mut out = Vec::new();
        node_gpu(&client, cmd, false, &mut out).await.unwrap();
        assert!(String::from_utf8(out).unwrap().ends_with(
            "FIELD  AVG   MAX   MIN   P50   P95\n\
                 util   50.0  90.0  30.0  50.0  88.0\n"
        ));
        assert_eq!(
            seen.lock().unwrap()[0].line,
            "GET /api/v1/metrics/gpu/svc01/0000%3A41%3A00.0?range=day HTTP/1.1"
        );
    }

    /// `vm gpu`: 청구·할당 표와 VM GPU 지표 요약(지난 1시간). 꺼진 VM은 청구만.
    #[tokio::test]
    async fn vm_gpu_shows_assignments_and_metrics() {
        let vm = json!({
            "id": "01890000-0000-7000-8000-000000000009", "name": "train",
            "spec": { "gpus": [{ "pool": "l40s", "profile": "L40S-4Q", "count": 2 }] },
            "status": { "gpus": [
                { "pool": "l40s", "profile": "L40S-4Q", "node": "01890000-0000-7000-8000-000000000001",
                  "address": "0000:41:00.0", "vgpu": { "type_id": "nvidia-1155", "uuid": "8c3a2a4e-6f0a-5b7d-9c1e-2f3a4b5c6d7e" } },
                { "pool": "l40s", "profile": "L40S-4Q", "node": "01890000-0000-7000-8000-000000000001",
                  "address": "0000:41:00.0", "vgpu": { "type_id": "1155", "vf": "0000:41:00.4" } }
            ] }
        });
        let off = json!({ "id": "x", "spec": { "gpus": [{ "pool": "a100" }] }, "status": {} });
        let (client, seen) = fake_api(move |_, path| match path {
            "/api/v1/vms/train" => (200, vm.clone()),
            "/api/v1/vms/off" => (200, off.clone()),
            "/api/v1/nodes" => (200, json!({ "items": [{ "id": "01890000-0000-7000-8000-000000000001", "name": "svc01" }] })),
            _ => (
                200,
                json!({
                    "tier": "min1", "step_ms": 60_000, "start": 1_762_387_200_000i64,
                    "columns": { "util": { "avg": [40.0, 60.0], "max": [50.0, 90.0], "min": [30.0, 40.0] } },
                    "stats": { "util": { "avg": 50.0, "max": 90.0, "min": 30.0 } },
                    "pct": { "util": { "p50": 50.0, "p95": 88.0, "approx": false } }
                }),
            ),
        })
        .await;
        let (mut out, mut err) = (Vec::new(), Vec::new());
        vm_gpu(
            &client,
            "train",
            RangeArgs::default(),
            false,
            &mut out,
            &mut err,
        )
        .await
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "requests: l40s:L40S-4Qx2\n\
             POOL  PROFILE  NODE   ADDRESS       INSTANCE\n\
             l40s  L40S-4Q  svc01  0000:41:00.0  nvidia-1155 8c3a2a4e-6f0a-5b7d-9c1e-2f3a4b5c6d7e\n\
             l40s  L40S-4Q  svc01  0000:41:00.0  1155 0000:41:00.4\n\
             2025-11-06T00:00:00Z .. 2025-11-06T00:02:00Z (tier min1, step 1m, 2 points)\n\
             FIELD  AVG   MAX   MIN   P50   P95\n\
             util   50.0  90.0  30.0  50.0  88.0\n"
        );
        assert!(err.is_empty());
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .any(|s| s.line == "GET /api/v1/metrics/vm-gpu/01890000-0000-7000-8000-000000000009?range=hour HTTP/1.1")
        );
        let mut out = Vec::new();
        vm_gpu(
            &client,
            "off",
            RangeArgs::default(),
            false,
            &mut out,
            &mut err,
        )
        .await
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "requests: a100\nno GPU assigned (the VM is not running)\n"
        );
        let mut out = Vec::new();
        vm_gpu(
            &client,
            "off",
            RangeArgs::default(),
            true,
            &mut out,
            &mut err,
        )
        .await
        .unwrap();
        let v: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(
            v,
            json!({ "requests": [{ "pool": "a100" }], "assignments": [], "metrics": null })
        );
    }
}
