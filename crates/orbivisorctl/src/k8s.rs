//! `orbivisorctl k8s credentials create <클러스터>`(계획 88-4 — 설계 §7.6): 쿠버네티스 클러스터 하나의 자격 꾸러미. VM 폴더
//! (`/k8s/<클러스터>`, 없으면), 사용자 정의 역할(없으면), 전역 역할 없는 사용자 셋 `k8s-<클러스터>-{capi,csi,ccm}`과 grant(새로 만든
//! 사용자만), 울타리(`k8s.orbivisor.io/cluster=<클러스터>`)·범위·만료가 있는 토큰 셋을 만들고 Secret YAML 셋을 표준 출력에 낸다.
//! 다시 부르면 폴더·사용자·grant는 그대로 두고, 토큰이 이미 있으면 `--rotate`로만 새로 만든다(옛 토큰은 지움). 비밀은 표준
//! 출력에만 간다.

use std::io::Write;

use anyhow::{Context, bail};
use clap::{Args, Subcommand};
use serde_json::{Value, json};

use crate::access::{Folders, grant_target, role_ref};
use crate::cli::items;
use crate::client::{Client, fingerprint, seg};
use crate::output::cell;

/// 울타리 레이블 키(서버의 `K8S_CLUSTER_LABEL`)
const CLUSTER_LABEL: &str = "k8s.orbivisor.io/cluster";

#[derive(Debug, Subcommand)]
pub(crate) enum K8sCmd {
    /// Kubernetes 구성 요소(CAPI·CSI·CCM)의 자격 증명
    Credentials {
        #[command(subcommand)]
        cmd: CredentialsCmd,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum CredentialsCmd {
    /// 폴더·사용자 3개·grant·범위 제한 토큰을 생성하고 Secret YAML 3개(워크로드 클러스터의 `orbivisor-csi`·`orbivisor-ccm`, 관리 클러스터의
    /// `orbivisor-capi-credentials`)를 출력한다.
    Create(CreateArgs),
}

#[derive(Debug, Clone, Args)]
pub(crate) struct CreateArgs {
    /// Kubernetes 클러스터 이름(DNS 레이블: 소문자·숫자·`-`, 63자까지)
    pub cluster: String,
    /// VM 폴더(기본 `/k8s/<클러스터>`, 없으면 생성한다)
    #[arg(long)]
    pub folder: Option<String>,
    /// VM 디스크·PV를 저장할 스토리지 풀(여러 개)
    #[arg(long = "pool", required = true)]
    pub pools: Vec<String>,
    /// VM NIC를 연결할 네트워크(여러 개)
    #[arg(long = "network", required = true)]
    pub networks: Vec<String>,
    /// 로드 밸런서를 둘 네트워크 폴더(예: `network:/k8s`). 없으면 CAPI·CCM이 로드 밸런서를 생성하지 못한다.
    #[arg(long)]
    pub lb_network: Option<String>,
    /// 외부 VIP를 할당받을 공급자 네트워크(여러 개): CCM의 서비스 LB(계획 88-8)와 CAPI 엔드포인트 LB(`externalNetwork`)
    #[arg(long = "external-network")]
    pub external_networks: Vec<String>,
    /// CAPI가 복제할 템플릿 VM(여러 개)
    #[arg(long = "template")]
    pub templates: Vec<String>,
    /// 토큰 유효 기간(`<일>d`, 1~3650일)
    #[arg(long, default_value = "365d")]
    pub expires: String,
    /// 이미 있는 토큰 3개를 새로 발급한다(이전 토큰은 삭제한다).
    #[arg(long)]
    pub rotate: bool,
}

/// 구성 요소 하나
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Component {
    Capi,
    Csi,
    Ccm,
}

const COMPONENTS: [Component; 3] = [Component::Capi, Component::Csi, Component::Ccm];

impl Component {
    fn as_str(self) -> &'static str {
        match self {
            Component::Capi => "capi",
            Component::Csi => "csi",
            Component::Ccm => "ccm",
        }
    }
}

/// grant 하나의 대상(풀기 전)
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Root,
    /// `grant_target`이 받는 인자(`vm:/k8s/a`, `pool/ceph` …)
    Arg(String),
}

/// 쓰는 사용자 정의 역할(이름, 권한). 클러스터마다 같은 역할을 쓴다.
const ROLES: &[(&str, &[&str])] = &[
    (
        "k8s-capi-vms",
        &[
            "vm.create",
            "vm.delete",
            "vm.config",
            "vm.power",
            "vm.disk",
            "system.read",
        ],
    ),
    // CSI는 PV를 붙이고 떼고 늘린다(붙은 디스크 늘리기는 VM 폴더의 `storage.allocate`) — `vm.config` 없음
    (
        "k8s-csi-vms",
        &["vm.disk", "storage.allocate", "system.read"],
    ),
    ("k8s-clone", &["vm.clone", "system.read"]),
    ("k8s-allocate", &["storage.allocate", "system.read"]),
    ("k8s-assign", &["network.assign", "system.read"]),
    ("k8s-lb", &["network.config", "system.read"]),
    ("k8s-read", &["system.read"]),
    ("k8s-cluster-read", &["cluster.read", "system.read"]),
];

/// 구성 요소의 grant(역할 이름, 대상) — 설계 §7.6 표
fn grants(c: Component, a: &CreateArgs, folder: &str) -> Vec<(&'static str, Target)> {
    let vm_folder = Target::Arg(format!("vm:{folder}"));
    let mut out = Vec::new();
    match c {
        Component::Capi => {
            out.push(("k8s-capi-vms", vm_folder));
            out.extend(
                a.templates
                    .iter()
                    .map(|t| ("k8s-clone", Target::Arg(format!("vm/{t}")))),
            );
            out.extend(
                a.pools
                    .iter()
                    .map(|p| ("k8s-allocate", Target::Arg(format!("pool/{p}")))),
            );
            // 끝점 부하 분산기의 바깥 VIP(`endpoint.loadBalancer.externalNetwork`)도 그 공급자 네트워크의
            // `network.assign`이다(계획 88-11 실험실 e2e가 찾음 — 없으면 403)
            out.extend(
                a.networks
                    .iter()
                    .chain(&a.external_networks)
                    .map(|n| ("k8s-assign", Target::Arg(format!("network/{n}")))),
            );
            out.extend(
                a.lb_network
                    .iter()
                    .map(|l| ("k8s-lb", Target::Arg(lb_folder(l)))),
            );
            // 장애 영역(노드 레이블 `zone`, 계획 88-9)은 `GET /nodes`의 `cluster.read`
            out.push(("k8s-cluster-read", Target::Root));
        }
        Component::Csi => {
            out.push(("k8s-csi-vms", vm_folder));
            out.extend(
                a.pools
                    .iter()
                    .map(|p| ("k8s-allocate", Target::Arg(format!("pool/{p}")))),
            );
        }
        // CCM(계획 88-8): 노드 VM을 부하 분산기 멤버로 넣는 것은 VM 폴더의 `network.config`(VM 스펙은 못 바꿈), VIP·멤버·
        // 바깥 VIP 네트워크는 `network.assign`, 노드 영역(노드 레이블 `zone`)은 `GET /nodes`의 `cluster.read`
        Component::Ccm => {
            out.push(("k8s-lb", vm_folder));
            out.extend(
                a.networks
                    .iter()
                    .chain(&a.external_networks)
                    .map(|n| ("k8s-assign", Target::Arg(format!("network/{n}")))),
            );
            out.extend(
                a.lb_network
                    .iter()
                    .map(|l| ("k8s-lb", Target::Arg(lb_folder(l)))),
            );
            out.push(("k8s-cluster-read", Target::Root));
        }
    }
    out
}

/// `--lb-network`의 네트워크 트리 폴더 인자(접두사가 없으면 `network:`)
fn lb_folder(s: &str) -> String {
    if s.contains(':') {
        s.to_string()
    } else {
        format!("network:{s}")
    }
}

/// 구성 요소 토큰 범위의 권한(그 grant 역할 권한의 합, 정렬)
fn scope_privileges(grants: &[(&str, Target)]) -> Vec<String> {
    let mut out: Vec<String> = grants
        .iter()
        .flat_map(|(role, _)| {
            ROLES
                .iter()
                .find(|(n, _)| n == role)
                .map_or(&[][..], |(_, p)| *p)
        })
        .map(|p| p.to_string())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// 쿠버네티스 레이블 값·DNS 레이블로 쓸 수 있는 클러스터 이름인지
fn check_cluster(name: &str) -> anyhow::Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 63
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-');
    if !ok {
        bail!(
            "cluster name {name:?} must be a DNS label (lowercase letters, digits and '-', at most 63)"
        );
    }
    Ok(())
}

/// `--expires`(`<일>d`)의 초
fn parse_expires(s: &str) -> anyhow::Result<u64> {
    let days: u64 = s
        .strip_suffix('d')
        .and_then(|d| d.parse().ok())
        .filter(|d| (1..=3650).contains(d))
        .with_context(|| format!("--expires must be <days>d between 1d and 3650d, got {s:?}"))?;
    Ok(days * 86_400)
}

fn user_name(cluster: &str, c: Component) -> String {
    format!("k8s-{cluster}-{}", c.as_str())
}

/// Secret에 넣을 접속 정보
#[derive(Debug, Clone)]
pub(crate) struct Access {
    pub url: String,
    pub ca_fingerprint: Option<String>,
    pub cluster: String,
    pub region: String,
}

/// 한 줄 YAML 값(JSON 문자열은 YAML 큰따옴표 스칼라다)
fn q(s: &str) -> String {
    Value::String(s.to_string()).to_string()
}

/// Secret 하나. `config.yaml`은 구성 요소가 읽는 설정이다.
fn secret(name: &str, namespace: Option<&str>, access: &Access, token: &str) -> String {
    let mut config = format!("url: {}\ntoken: {}\n", q(&access.url), q(token));
    if let Some(fp) = &access.ca_fingerprint {
        config.push_str(&format!("ca_fingerprint: {}\n", q(fp)));
    }
    config.push_str(&format!(
        "cluster: {}\nregion: {}\n",
        q(&access.cluster),
        q(&access.region)
    ));
    let mut out = format!("apiVersion: v1\nkind: Secret\nmetadata:\n  name: {name}\n");
    if let Some(ns) = namespace {
        out.push_str(&format!("  namespace: {ns}\n"));
    }
    out.push_str(&format!(
        "  labels:\n    {CLUSTER_LABEL}: {}\ntype: Opaque\nstringData:\n  config.yaml: |\n",
        q(&access.cluster)
    ));
    for line in config.lines() {
        out.push_str(&format!("    {line}\n"));
    }
    out
}

/// Secret YAML 셋(작업 클러스터의 CSI·CCM은 `kube-system`, 관리 클러스터의 CAPI는 네임스페이스를 정하지 않음)
pub(crate) fn secrets_yaml(access: &Access, capi: &str, csi: &str, ccm: &str) -> String {
    [
        secret("orbivisor-capi-credentials", None, access, capi),
        secret("orbivisor-csi", Some("kube-system"), access, csi),
        secret("orbivisor-ccm", Some("kube-system"), access, ccm),
    ]
    .join("---\n")
}

pub(crate) async fn k8s(
    client: &Client,
    cmd: K8sCmd,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let K8sCmd::Credentials {
        cmd: CredentialsCmd::Create(args),
    } = cmd;
    create(client, &args, out).await
}

async fn create(
    client: &Client,
    a: &CreateArgs,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    check_cluster(&a.cluster)?;
    let lifetime = parse_expires(&a.expires)?;
    let folder = a
        .folder
        .clone()
        .unwrap_or_else(|| format!("/k8s/{}", a.cluster));
    let folder = folder.strip_prefix("vm:").unwrap_or(&folder).to_string();
    // 토큰이 이미 있으면 `--rotate`로만(먼저 보아 아무것도 만들기 전에 멈춘다)
    let tokens = items(&client.get("/tokens").await?);
    let existing: Vec<&Value> = COMPONENTS
        .iter()
        .filter_map(|c| {
            let name = user_name(&a.cluster, *c);
            tokens.iter().find(|t| t["name"] == name.as_str())
        })
        .collect();
    if !existing.is_empty() && !a.rotate {
        bail!(
            "credentials of cluster {} already exist; give --rotate to make new tokens",
            a.cluster
        );
    }
    ensure_folder(client, &folder).await?;
    ensure_roles(client).await?;
    let users = items(&client.get("/users").await?);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs();
    let mut secrets = Vec::new();
    for c in COMPONENTS {
        let name = user_name(&a.cluster, c);
        let wanted = grants(c, a, &folder);
        let mut targets = Vec::new();
        for (_, t) in &wanted {
            targets.push(match t {
                Target::Root => json!({ "type": "root" }),
                Target::Arg(s) => grant_target(client, s).await?,
            });
        }
        let user = match users.iter().find(|u| u["name"] == name.as_str()) {
            Some(u) => u.clone(),
            None => {
                let password = format!(
                    "{}{}",
                    uuid::Uuid::new_v4().simple(),
                    uuid::Uuid::new_v4().simple()
                );
                client
                    .post(
                        "/users",
                        &json!({ "name": name, "password": password, "role": "none" }),
                    )
                    .await?
            }
        };
        // 빠진 grant만 더한다(앞 실행이 grant 도중에 멈췄어도 다시 부르면 채운다).
        let have = items(
            &client
                .send(
                    client
                        .request(reqwest::Method::GET, "/grants")
                        .query(&[("principal", format!("user/{}", cell(&user["id"])))]),
                )
                .await?,
        );
        for ((role, _), target) in wanted.iter().zip(&targets) {
            let role = role_ref(client, role).await?;
            if have.iter().any(|g| same_grant(&g["spec"], &role, target)) {
                continue;
            }
            let body = json!({
                "principal": { "type": "user", "id": user["id"] },
                "role": role,
                "target": target,
            });
            client.post("/grants", &body).await?;
        }
        if let Some(old) = existing.iter().find(|t| t["name"] == name.as_str()) {
            client
                .delete(&format!(
                    "/tokens/{}",
                    seg(old["id"].as_str().unwrap_or_default())
                ))
                .await?;
        }
        let body = json!({
            "name": name,
            "user": user["id"],
            "expires_at": now + lifetime,
            "scope": {
                "privileges": scope_privileges(&wanted),
                "targets": targets,
                "fence": { CLUSTER_LABEL: a.cluster },
            },
        });
        let created = client.post("/tokens", &body).await?;
        secrets.push(
            created["secret"]
                .as_str()
                .context("the server did not return the token secret")?
                .to_string(),
        );
    }
    let region = client.get("/cluster/features").await?["name"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let access = Access {
        url: client.base.clone(),
        ca_fingerprint: client.ca_pem.as_deref().map(fingerprint).transpose()?,
        cluster: a.cluster.clone(),
        region,
    };
    write!(
        out,
        "{}",
        secrets_yaml(&access, &secrets[0], &secrets[1], &secrets[2])
    )?;
    Ok(())
}

/// 저장된 grant `spec`이 역할 `role`·대상 `target`과 같은지(대상은 종류·id로 견준다)
fn same_grant(spec: &Value, role: &Value, target: &Value) -> bool {
    spec["role"]["id"] == role["id"]
        && spec["role"]["role"] == role["role"]
        && spec["target"]["type"] == target["type"]
        && spec["target"]["id"] == target["id"]
}

/// VM 폴더 경로(`/k8s/a`)의 폴더를 차례로 만든다(있는 것은 그대로).
async fn ensure_folder(client: &Client, path: &str) -> anyhow::Result<()> {
    let names = orbivisor_types::folder::parse_folder_path(path)
        .map_err(|e| anyhow::anyhow!("bad folder path {path:?}: {e}"))?;
    let mut parent: Option<String> = None;
    for (i, name) in names.iter().enumerate() {
        let at = format!("/{}", names[..=i].join("/"));
        let folders = Folders::load(client).await?;
        match folders.resolve(Some("vm"), &at) {
            Ok((_, id)) => parent = id,
            Err(_) => {
                let mut body = json!({ "name": name, "kind": "vm" });
                if let Some(p) = &parent {
                    body["parent"] = json!(p);
                }
                parent = client.post("/folders", &body).await?["id"]
                    .as_str()
                    .map(str::to_string);
            }
        }
    }
    Ok(())
}

/// [`ROLES`]의 사용자 정의 역할을 없으면 만든다(있는 것은 그대로).
async fn ensure_roles(client: &Client) -> anyhow::Result<()> {
    let roles = items(&client.get("/access-roles").await?);
    for (name, privileges) in ROLES {
        if !roles.iter().any(|r| r["name"] == *name) {
            let body = json!({
                "name": name,
                "privileges": privileges,
                "description": "Kubernetes integration (orbivisorctl k8s credentials)",
            });
            client.post("/access-roles", &body).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args() -> CreateArgs {
        CreateArgs {
            cluster: "prod".into(),
            folder: None,
            pools: vec!["ceph".into()],
            networks: vec!["k8s-net".into()],
            lb_network: Some("/k8s".into()),
            external_networks: vec!["public".into()],
            templates: vec!["ubuntu-k8s".into()],
            expires: "365d".into(),
            rotate: false,
        }
    }

    /// 구성 요소의 grant와 토큰 범위 권한(설계 §7.6 표): CSI는 `vm.config`·`vm.create`가 없고 CCM은 읽기와 LB(노드 VM은 멤버로만)뿐이다.
    #[test]
    fn grants_follow_the_design_table() {
        let a = args();
        let capi = grants(Component::Capi, &a, "/k8s/prod");
        assert_eq!(
            capi,
            vec![
                ("k8s-capi-vms", Target::Arg("vm:/k8s/prod".into())),
                ("k8s-clone", Target::Arg("vm/ubuntu-k8s".into())),
                ("k8s-allocate", Target::Arg("pool/ceph".into())),
                ("k8s-assign", Target::Arg("network/k8s-net".into())),
                ("k8s-assign", Target::Arg("network/public".into())),
                ("k8s-lb", Target::Arg("network:/k8s".into())),
                ("k8s-cluster-read", Target::Root),
            ]
        );
        let csi = scope_privileges(&grants(Component::Csi, &a, "/k8s/prod"));
        assert_eq!(csi, ["storage.allocate", "system.read", "vm.disk"]);
        let ccm = grants(Component::Ccm, &a, "/k8s/prod");
        assert_eq!(
            ccm,
            vec![
                ("k8s-lb", Target::Arg("vm:/k8s/prod".into())),
                ("k8s-assign", Target::Arg("network/k8s-net".into())),
                ("k8s-assign", Target::Arg("network/public".into())),
                ("k8s-lb", Target::Arg("network:/k8s".into())),
                ("k8s-cluster-read", Target::Root),
            ]
        );
        assert_eq!(
            scope_privileges(&ccm),
            [
                "cluster.read",
                "network.assign",
                "network.config",
                "system.read"
            ]
        );
        // 역할 이름은 모두 ROLES에 있다.
        for c in COMPONENTS {
            for (role, _) in grants(c, &a, "/x") {
                assert!(ROLES.iter().any(|(n, _)| *n == role), "{role}");
            }
        }
    }

    #[test]
    fn grants_compare_by_role_and_target() {
        let spec = json!({ "principal": { "type": "user", "id": "u" },
                           "role": { "type": "custom", "id": "r1" },
                           "target": { "type": "object", "kind": "storage_pool", "id": "p" } });
        let role = json!({ "type": "custom", "id": "r1" });
        let pool = json!({ "type": "object", "kind": "storage-pool", "id": "p" });
        assert!(same_grant(&spec, &role, &pool));
        assert!(!same_grant(
            &spec,
            &json!({ "type": "custom", "id": "r2" }),
            &pool
        ));
        assert!(!same_grant(&spec, &role, &json!({ "type": "root" })));
        let root = json!({ "role": role, "target": { "type": "root" } });
        assert!(same_grant(&root, &role, &json!({ "type": "root" })));
    }

    #[test]
    fn names_and_lifetimes() {
        assert!(check_cluster("prod-1").is_ok());
        for bad in ["", "Prod", "-a", "a-", "a_b", &"a".repeat(64)] {
            assert!(check_cluster(bad).is_err(), "{bad}");
        }
        assert_eq!(parse_expires("30d").unwrap(), 30 * 86_400);
        for bad in ["0d", "3651d", "1y", "d", "12"] {
            assert!(parse_expires(bad).is_err(), "{bad}");
        }
        assert_eq!(lb_folder("/k8s"), "network:/k8s");
        assert_eq!(lb_folder("workspace:/k8s"), "workspace:/k8s");
    }

    /// Secret YAML 셋 스냅숏(비밀 자리는 가짜). YAML로 읽혀 `config.yaml`이 다시 설정으로 읽힌다.
    #[test]
    fn secrets_yaml_snapshot() {
        let access = Access {
            url: "https://orbi.example:8006".into(),
            ca_fingerprint: Some("sha256:ab12".into()),
            cluster: "prod".into(),
            region: "lab".into(),
        };
        let yaml = secrets_yaml(&access, "CAPI-SECRET", "CSI-SECRET", "CCM-SECRET");
        let want = r#"apiVersion: v1
kind: Secret
metadata:
  name: orbivisor-capi-credentials
  labels:
    k8s.orbivisor.io/cluster: "prod"
type: Opaque
stringData:
  config.yaml: |
    url: "https://orbi.example:8006"
    token: "CAPI-SECRET"
    ca_fingerprint: "sha256:ab12"
    cluster: "prod"
    region: "lab"
---
apiVersion: v1
kind: Secret
metadata:
  name: orbivisor-csi
  namespace: kube-system
  labels:
    k8s.orbivisor.io/cluster: "prod"
type: Opaque
stringData:
  config.yaml: |
    url: "https://orbi.example:8006"
    token: "CSI-SECRET"
    ca_fingerprint: "sha256:ab12"
    cluster: "prod"
    region: "lab"
---
apiVersion: v1
kind: Secret
metadata:
  name: orbivisor-ccm
  namespace: kube-system
  labels:
    k8s.orbivisor.io/cluster: "prod"
type: Opaque
stringData:
  config.yaml: |
    url: "https://orbi.example:8006"
    token: "CCM-SECRET"
    ca_fingerprint: "sha256:ab12"
    cluster: "prod"
    region: "lab"
"#;
        assert_eq!(yaml, want);
        let docs: Vec<Value> = yaml
            .split("---\n")
            .map(|d| serde_saphyr::from_str(d).unwrap())
            .collect();
        assert_eq!(docs.len(), 3);
        let config: Value =
            serde_saphyr::from_str(docs[1]["stringData"]["config.yaml"].as_str().unwrap()).unwrap();
        assert_eq!(config["token"], "CSI-SECRET");
        assert_eq!(config["region"], "lab");
    }
}
