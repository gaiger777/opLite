//! 네트워크 영역(계획 107 §2·§7): `zone list|show|create|update|delete`. 영역은 네트워크가 펼쳐지는 곳(노드의 Linux
//! 브리지·커널 VXLAN·OVN 오버레이·OVN 물리망)이고, 네트워크는 `network create NAME --zone Z [--tag N]`로 그 안에 만든다.
//! 이미 있는 네트워크의 영역은 리더가 만든다. 쓰기는 admin만.

use std::collections::BTreeMap;
use std::io::Write;

use anyhow::Context;
use clap::{ArgGroup, Args, Subcommand};
use orbivisor_types::evpn::EvpnFabric;
use orbivisor_types::network::NetworkSpec;
use orbivisor_types::network_zone::{NetworkZoneSpec, TagRange, ZoneBacking};
use serde_json::{Value, json};

use crate::client::{Client, seg};
use crate::output::{cell, json as print_json};
use crate::routing::{parse_neighbor, with_kept};

/// `zone`
#[derive(Subcommand)]
pub(crate) enum ZoneCmd {
    /// 영역 목록(종류·기반·네트워크 수·준비된 노드·사용 가능 여부)
    List,
    /// 영역 하나(JSON)
    Show { zone: String },
    /// 영역을 생성한다(admin). 기반 네트워크 하나에 영역 하나이다.
    Create(ZoneCreate),
    /// 설명·MTU·태그 범위를 변경한다(admin). 기반 네트워크는 변경할 수 없다.
    Update(ZoneUpdate),
    /// 영역을 삭제한다(admin). 해당 영역의 네트워크가 없어야 한다.
    Delete { zone: String },
}

#[derive(Args)]
#[command(group(ArgGroup::new("backing").required(true).args(["bridge", "vxlan", "evpn_asn", "overlay", "physnet"])))]
pub(crate) struct ZoneCreate {
    name: String,
    /// 노드마다 있는 Linux 브리지(예: vmbr0) — 네트워크는 VLAN 태그로 구분된다.
    #[arg(long, value_name = "BRIDGE")]
    bridge: Option<String>,
    /// 커널 VXLAN(OVN 없이 노드 간 터널) — 네트워크는 VNI로 구분된다.
    #[arg(long)]
    vxlan: bool,
    /// BGP EVPN으로 물리 네트워크까지 연장하는 VXLAN. 노드의 AS 번호이며 --neighbor, --vtep, --tags가 필요하다.
    #[arg(long, value_name = "ASN", requires_all = ["neighbors", "vteps", "tags"])]
    evpn_asn: Option<u32>,
    /// EVPN 이웃 `IP,asn=N[,password-env=VAR|password-file=PATH|password=none]`(1-4번, 모든 노드가 연결한다)
    #[arg(long = "neighbor", value_parser = parse_neighbor, requires = "evpn_asn",
          value_name = "IP,asn=N[,password-env=VAR|password-file=PATH|password=none]")]
    neighbors: Vec<Value>,
    /// VXLAN을 주고받을 클러스터 외부의 VTEP 주소(여러 번)
    #[arg(long = "vtep", value_name = "IP", requires = "evpn_asn")]
    vteps: Vec<std::net::Ipv4Addr>,
    /// OVN Geneve 오버레이(라우터·유동 IP·분산 방화벽). SDN(OVN)이 구성되어 있어야 사용할 수 있다.
    #[arg(long)]
    overlay: bool,
    /// OVN 물리 네트워크(`node sdn --physnet`의 이름) — 네트워크는 VLAN 태그로 구분된다.
    #[arg(long, value_name = "PHYSNET")]
    physnet: Option<String>,
    /// 새 네트워크의 기본 MTU(vxlan·overlay만, 1280-9000)
    #[arg(long)]
    mtu: Option<u16>,
    /// 태그를 자동으로 선택할 범위 `A-B`(vxlan은 VNI, bridge·physnet은 VLAN)
    #[arg(long, value_name = "A-B", value_parser = parse_tags)]
    tags: Option<TagRange>,
    #[arg(long)]
    description: Option<String>,
}

#[derive(Args)]
#[command(group(ArgGroup::new("change").required(true).multiple(true).args([
    "mtu", "no_mtu", "tags", "no_tags", "description", "evpn_asn", "neighbors", "vteps",
])))]
pub(crate) struct ZoneUpdate {
    zone: String,
    #[arg(long)]
    mtu: Option<u16>,
    /// 기본 MTU를 제거한다(종류 기본값).
    #[arg(long, conflicts_with = "mtu")]
    no_mtu: bool,
    #[arg(long, value_name = "A-B", value_parser = parse_tags)]
    tags: Option<TagRange>,
    /// 노드의 AS 번호(evpn 영역만)
    #[arg(long, value_name = "ASN")]
    evpn_asn: Option<u32>,
    /// EVPN 이웃 전체를 교체한다. `IP,asn=N[,password-env=VAR|password-file=PATH|password=none]`(1-4번, 모든 노드가 연결한다)
    #[arg(long = "neighbor", value_parser = parse_neighbor,
          value_name = "IP,asn=N[,password-env=VAR|password-file=PATH|password=none]")]
    neighbors: Vec<Value>,
    /// VXLAN을 주고받을 클러스터 외부의 VTEP 주소 전체를 교체한다(여러 번).
    #[arg(long = "vtep", value_name = "IP")]
    vteps: Vec<std::net::Ipv4Addr>,
    /// 태그 범위를 제거한다(종류 전체).
    #[arg(long, conflicts_with = "tags")]
    no_tags: bool,
    /// 설명(`""`이면 제거한다)
    #[arg(long)]
    description: Option<String>,
}

/// `--tags A-B`
fn parse_tags(s: &str) -> Result<TagRange, String> {
    let (a, b) = s
        .split_once('-')
        .ok_or_else(|| format!("invalid tag range {s:?}; use A-B"))?;
    let num = |v: &str| {
        v.trim()
            .parse::<u32>()
            .map_err(|_| format!("invalid tag range {s:?}; use A-B"))
    };
    Ok(TagRange {
        start: num(a)?,
        end: num(b)?,
    })
}

/// `zone create`의 spec(모양 검사를 먼저 한다)
fn create_spec(a: &ZoneCreate) -> anyhow::Result<NetworkZoneSpec> {
    let backing = match (&a.bridge, a.vxlan, a.overlay, &a.physnet) {
        _ if a.evpn_asn.is_some() => ZoneBacking::Evpn {},
        (Some(bridge), ..) => ZoneBacking::Bridge {
            bridge: bridge.clone(),
        },
        (None, true, ..) => ZoneBacking::Vxlan {},
        (None, false, true, _) => ZoneBacking::Overlay {},
        (None, false, false, Some(physnet)) => ZoneBacking::Physnet {
            physnet: physnet.clone(),
        },
        (None, false, false, None) => {
            anyhow::bail!("give --bridge, --vxlan, --evpn-asn, --overlay or --physnet")
        }
    };
    let spec = NetworkZoneSpec {
        backing,
        description: a.description.clone().unwrap_or_default(),
        mtu: a.mtu,
        tags: a.tags,
        evpn: match a.evpn_asn {
            None => None,
            Some(asn) => Some(fabric(asn, &a.neighbors, &a.vteps, &Value::Null)?),
        },
    };
    spec.validate()
        .with_context(|| format!("zone {}", a.name))?;
    Ok(spec)
}

fn fabric(
    asn: u32,
    neighbors: &[Value],
    vteps: &[std::net::Ipv4Addr],
    old: &Value,
) -> anyhow::Result<EvpnFabric> {
    let neighbors = with_kept(neighbors, old);
    Ok(serde_json::from_value(
        json!({ "asn": asn, "neighbors": neighbors, "vteps": vteps }),
    )?)
}

/// `zone update`의 새 spec: 읽은 영역에서 준 값만 바꾼다(뒷받침은 그대로).
fn update_spec(a: &ZoneUpdate, current: &Value) -> anyhow::Result<NetworkZoneSpec> {
    let mut spec: NetworkZoneSpec = serde_json::from_value(current["spec"].clone())
        .context("the zone's spec is not one this client knows")?;
    if let Some(mtu) = a.mtu {
        spec.mtu = Some(mtu);
    }
    if a.no_mtu {
        spec.mtu = None;
    }
    if let Some(tags) = a.tags {
        spec.tags = Some(tags);
    }
    if a.no_tags {
        spec.tags = None;
    }
    if let Some(d) = &a.description {
        spec.description = d.clone();
    }
    if a.evpn_asn.is_some() || !a.neighbors.is_empty() || !a.vteps.is_empty() {
        let e = spec.evpn.as_mut().context("this is not an evpn zone")?;
        e.asn = a.evpn_asn.unwrap_or(e.asn);
        if !a.vteps.is_empty() {
            e.vteps.clone_from(&a.vteps);
        }
        if !a.neighbors.is_empty() {
            let old = &current["spec"]["evpn"];
            e.neighbors = fabric(e.asn, &a.neighbors, &e.vteps, old)?.neighbors;
        }
    }
    spec.validate()
        .with_context(|| format!("zone {}", a.zone))?;
    Ok(spec)
}

const HEADERS: &[&str] = &["NAME", "KIND", "BACKING", "NETWORKS", "NODES", "USABLE"];

/// `zone list`의 한 행. 쓸 수 없으면 까닭(`no (bridge_missing)`)
fn row(z: &Value) -> Vec<String> {
    let backing = &z["spec"]["backing"];
    let on = match backing["kind"].as_str() {
        Some("bridge") => cell(&backing["bridge"]),
        Some("physnet") => cell(&backing["physnet"]),
        _ => "-".into(),
    };
    let usable = if z["usable"] == true {
        "yes".to_string()
    } else {
        format!("no ({})", cell(&z["reason"]))
    };
    vec![
        cell(&z["name"]),
        cell(&backing["kind"]),
        on,
        cell(&z["networks"]),
        format!("{}/{}", cell(&z["nodes_ready"]), cell(&z["nodes_total"])),
        usable,
    ]
}

/// 영역 목록(`GET /network-zones`)에서 뒷받침 열쇠 → 영역 이름. 옛 서버·읽을 수 없으면 비어 있다.
pub(crate) async fn names_by_key(client: &Client) -> BTreeMap<String, String> {
    let Ok(list) = client.get("/network-zones").await else {
        return BTreeMap::new();
    };
    list["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|z| {
            let backing: ZoneBacking = serde_json::from_value(z["spec"]["backing"].clone()).ok()?;
            Some((backing.key(), z["name"].as_str()?.to_string()))
        })
        .collect()
}

/// 네트워크(목록 항목)의 영역 이름. 모르면 `-`
pub(crate) fn zone_of(network: &Value, zones: &BTreeMap<String, String>) -> String {
    serde_json::from_value::<NetworkSpec>(network["spec"].clone())
        .ok()
        .and_then(|s| zones.get(&s.zone_key()).cloned())
        .unwrap_or_else(|| "-".into())
}

pub(crate) async fn zone(
    client: &Client,
    cmd: ZoneCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = |z: &str| format!("/network-zones/{}", seg(z));
    match cmd {
        ZoneCmd::List => {
            let list = client.get("/network-zones").await?;
            crate::cli::print_list(out, json_out, &list, HEADERS, row)?;
        }
        ZoneCmd::Show { zone } => print_json(out, &client.get(&path(&zone)).await?)?,
        ZoneCmd::Create(a) => {
            let body = json!({ "name": a.name, "spec": create_spec(&a)? });
            client.post("/network-zones", &body).await?;
            writeln!(out, "zone {} created", a.name)?;
        }
        ZoneCmd::Update(a) => {
            let p = path(&a.zone);
            let current = client.get(&p).await?;
            let spec = update_spec(&a, &current)?;
            crate::gpu::put_spec_at(client, &p, &current, json!(spec)).await?;
            writeln!(out, "zone {} updated", a.zone)?;
        }
        ZoneCmd::Delete { zone } => {
            client.delete(&path(&zone)).await?;
            writeln!(out, "zone {zone} deleted")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[derive(Parser)]
    struct T {
        #[command(subcommand)]
        cmd: ZoneCmd,
    }

    fn parse(args: &[&str]) -> Result<ZoneCmd, clap::Error> {
        T::try_parse_from(std::iter::once("zone").chain(args.iter().copied())).map(|t| t.cmd)
    }

    fn create(args: &[&str]) -> anyhow::Result<Value> {
        match parse(&[&["create", "z"][..], args].concat()).unwrap() {
            ZoneCmd::Create(a) => Ok(json!(create_spec(&a)?)),
            _ => unreachable!(),
        }
    }

    /// 뒷받침 넷 가운데 하나, MTU·태그 범위는 종류 규칙대로(검증은 타입이 한다)
    #[test]
    fn create_parsing_and_spec() {
        assert_eq!(
            create(&["--bridge", "vmbr0", "--tags", "100-199"]).unwrap(),
            json!({ "backing": { "kind": "bridge", "bridge": "vmbr0" }, "tags": { "start": 100, "end": 199 } })
        );
        assert_eq!(
            create(&["--vxlan", "--mtu", "1400", "--description", "tenants"]).unwrap(),
            json!({ "backing": { "kind": "vxlan" }, "description": "tenants", "mtu": 1400 })
        );
        assert_eq!(
            create(&["--overlay"]).unwrap(),
            json!({ "backing": { "kind": "overlay" } })
        );
        assert_eq!(
            create(&["--physnet", "ext"]).unwrap(),
            json!({ "backing": { "kind": "physnet", "physnet": "ext" } })
        );
        for bad in [
            &["create", "z"][..],
            &["create", "z", "--vxlan", "--overlay"],
            &["create", "z", "--bridge", "vmbr0", "--physnet", "ext"],
            &["create", "z", "--vxlan", "--tags", "5"],
            &[
                "create",
                "z",
                "--evpn-asn",
                "65010",
                "--vtep",
                "10.0.0.3",
                "--tags",
                "1-9",
            ],
            &["create", "z", "--vxlan", "--vtep", "10.0.0.3"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        for (args, why) in [
            (&["--bridge", "vmbr0", "--mtu", "1400"][..], "mtu"),
            (&["--overlay", "--tags", "1-10"], "tags"),
            (&["--vxlan", "--tags", "10-5"], "tag range"),
        ] {
            let err = format!("{:#}", create(args).unwrap_err());
            assert!(err.contains(why), "{args:?}: {err}");
        }
    }

    #[test]
    fn evpn_zones_take_a_fabric() {
        let peer = "10.0.0.3,asn=65000";
        let args = [
            "--evpn-asn",
            "65010",
            "--neighbor",
            peer,
            "--vtep",
            "10.0.0.3",
            "--tags",
            "100-199",
        ];
        let made = create(&args).unwrap();
        let fabric = json!({ "asn": 65010, "vteps": ["10.0.0.3"],
            "neighbors": [{ "address": "10.0.0.3", "asn": 65000 }] });
        assert_eq!(made["evpn"], fabric);
        // 바꿀 때 지정하지 않은 비밀번호는 가린 채 되보내 저장한 것을 둔다.
        let mut current = json!({ "spec": made });
        current["spec"]["evpn"]["neighbors"][0]["password"] = "********".into();
        let update = |args: &[&str]| match parse(&[&["update", "z"][..], args].concat()).unwrap() {
            ZoneCmd::Update(a) => update_spec(&a, &current).map(|s| json!(s)["evpn"].clone()),
            _ => unreachable!(),
        };
        let e = update(&["--neighbor", peer, "--vtep", "10.0.0.4"]).unwrap();
        assert_eq!(e["neighbors"][0]["password"], "********");
        assert_eq!(
            (&e["asn"], &e["vteps"]),
            (&json!(65010), &json!(["10.0.0.4"]))
        );
        let e = update(&["--neighbor", "10.0.0.3,asn=65000,password=none"]).unwrap();
        assert_eq!(e["neighbors"][0].get("password"), None);
        assert!(update(&["--no-tags"]).is_err());
    }

    /// 바꾸기는 준 값만, 뒷받침은 그대로
    #[test]
    fn update_changes_given_values() {
        let current = json!({ "spec": {
            "backing": { "kind": "vxlan" }, "description": "old", "mtu": 1400,
            "tags": { "start": 1, "end": 99 }
        } });
        let update = |args: &[&str]| match parse(&[&["update", "z"][..], args].concat()).unwrap() {
            ZoneCmd::Update(a) => json!(update_spec(&a, &current).unwrap()),
            _ => unreachable!(),
        };
        assert_eq!(
            update(&["--no-mtu", "--tags", "100-200", "--description", ""]),
            json!({ "backing": { "kind": "vxlan" }, "tags": { "start": 100, "end": 200 } })
        );
        assert_eq!(
            update(&["--mtu", "9000", "--no-tags"]),
            json!({ "backing": { "kind": "vxlan" }, "description": "old", "mtu": 9000 })
        );
        assert!(parse(&["update", "z"]).is_err());
        assert!(parse(&["update", "z", "--mtu", "1400", "--no-mtu"]).is_err());
    }

    /// 목록 행: 뒷받침 이름, 노드 준비 n/m, 못 쓰면 까닭
    #[test]
    fn list_rows_show_backing_and_usability() {
        let rows: Vec<_> = [
            json!({ "name": "bridge-vmbr0", "spec": { "backing": { "kind": "bridge", "bridge": "vmbr0" } },
                "networks": 2, "nodes_ready": 2, "nodes_total": 3, "usable": true }),
            json!({ "name": "overlay", "spec": { "backing": { "kind": "overlay" } },
                "networks": 0, "nodes_ready": 0, "nodes_total": 3, "usable": false, "reason": "sdn_not_ready" }),
        ]
        .iter()
        .map(row)
        .collect();
        assert_eq!(
            rows[0],
            ["bridge-vmbr0", "bridge", "vmbr0", "2", "2/3", "yes"]
        );
        assert_eq!(
            rows[1],
            ["overlay", "overlay", "-", "0", "0/3", "no (sdn_not_ready)"]
        );
        let zones = BTreeMap::from([("bridge/vmbr0".to_string(), "lan-zone".to_string())]);
        assert_eq!(
            zone_of(&json!({ "spec": { "bridge": "vmbr0", "vlan": 5 } }), &zones),
            "lan-zone"
        );
        assert_eq!(
            zone_of(&json!({ "spec": { "vxlan": { "vni": 5 } } }), &zones),
            "-"
        );
    }
}
