//! 잠근 클러스터 CA 키를 쓰는 명령(계획 171). 복구 코드는 묻거나 파일로만 받고, 이 프로세스 밖으로 내지 않는다.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::{Args, Subcommand};
use orbivisor_pki::bundle::{NodeBundle, TokenSecret};
use orbivisor_pki::lock::{RecoveryCode, unlock};
use orbivisor_pki::request::{NodeHosts, check, check_names, csr_key, issue, new_names};
use orbivisor_pki::{ClusterCa, fingerprint, node_names, rotation};
use orbivisor_types::ca::{LockedCaKey, SignRequest};
use orbivisor_types::host::valid_host;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::ask::{Confirm, clean};
use crate::cli::unix_time;
use crate::client::Client;
use crate::output::{json as print_json, table};

const API_PORT: u16 = 8006;
const CLUSTER_PORT: u16 = 8007;

#[derive(Debug, Args)]
pub struct RecoveryCodeArgs {
    /// 복구 코드가 저장된 파일(없으면 터미널에서 입력받는다)
    #[arg(long, value_name = "FILE")]
    pub recovery_code_file: Option<PathBuf>,
}

impl RecoveryCodeArgs {
    pub fn read(&self) -> anyhow::Result<RecoveryCode> {
        let text = Zeroizing::new(match &self.recovery_code_file {
            Some(file) => read_file(file)?,
            None => rpassword::prompt_password("recovery code: ")?,
        });
        Ok(RecoveryCode::parse(&text)?)
    }
}

pub(crate) fn read_file(file: &Path) -> anyhow::Result<String> {
    std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))
}

/// CA 키가 잠긴 클러스터의 합류 토큰을 받을 새 노드
#[derive(Debug, Args)]
pub struct NewNodeArgs {
    /// 새 노드의 이름(설정 `name`과 같아야 한다). CA 키가 잠긴 클러스터에서만 사용한다.
    #[arg(long, requires = "address")]
    pub name: Option<String>,
    /// 새 노드의 API 주소 `host[:port]`(설정 `address`). 포트 기본값 8006
    #[arg(long, requires = "name")]
    pub address: Option<String>,
    /// 새 노드의 노드 간 링크 `host[:port]`(설정 `cluster_addresses`의 순서대로 반복 지정). 기본값은 `--address`의 호스트와 포트 8007
    #[arg(long, requires = "name")]
    pub cluster_address: Vec<String>,
    /// 새 노드가 위트니스다.
    #[arg(long, requires = "name")]
    pub witness: bool,
    #[command(flatten)]
    pub code: RecoveryCodeArgs,
}

/// `host[:port]`(IPv6은 `[addr]:port`나 `addr`) → (호스트, `host:port`)
fn endpoint(text: &str, default_port: u16) -> anyhow::Result<(String, String)> {
    let bare = |h: &str| h.trim_start_matches('[').trim_end_matches(']').to_string();
    let (host, port) = if valid_host(text) {
        (text.to_string(), default_port)
    } else {
        match text.rsplit_once(':') {
            Some((h, p)) if !text.ends_with(']') => (
                bare(h),
                p.parse()
                    .with_context(|| format!("invalid port in {text:?}"))?,
            ),
            _ => (bare(text), default_port),
        }
    };
    if !valid_host(&host) || port == 0 {
        bail!("invalid address {text:?}: expected host[:port]");
    }
    let shown = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    Ok((host, shown))
}

/// 서버에서 읽은 잠근 CA 키
pub struct LockedCa {
    cluster: Uuid,
    ca_pem: String,
    locked: LockedCaKey,
    view: Value,
}

impl LockedCa {
    pub async fn get(client: &Client) -> anyhow::Result<Self> {
        let view = client.get("/cluster/ca/lock").await?;
        let Some(locked) = view.get("locked").filter(|l| !l.is_null()) else {
            bail!("the cluster CA key is not locked, so no recovery code is needed");
        };
        Ok(Self {
            cluster: serde_json::from_value(view["cluster"].clone())?,
            ca_pem: serde_json::from_value(view["ca_pem"].clone())?,
            locked: serde_json::from_value(locked.clone())?,
            view,
        })
    }

    pub fn unlock(&self, code: &RecoveryCode) -> anyhow::Result<ClusterCa> {
        Ok(unlock(&self.locked, code, self.cluster, &self.ca_pem)?)
    }
}

/// 새 노드의 인증서를 여기서 만들어 토큰에 감싸 올리고 조인 URL을 돌려준다. 서버에는 토큰의 비밀도, CA 키도, 감싸지 않은
/// 노드 키도 보내지 않는다.
pub async fn signed_join_url(
    client: &Client,
    node: &NewNodeArgs,
    ttl: u64,
    code: impl FnOnce() -> anyhow::Result<RecoveryCode>,
) -> anyhow::Result<Zeroizing<String>> {
    let (Some(name), Some(address)) = (&node.name, &node.address) else {
        bail!("--name and --address are required");
    };
    let (api_host, address) = endpoint(address, API_PORT)?;
    let links = match node.cluster_address.as_slice() {
        [] => vec![endpoint(&api_host, CLUSTER_PORT)?],
        given => given
            .iter()
            .map(|a| endpoint(a, CLUSTER_PORT))
            .collect::<anyhow::Result<_>>()?,
    };
    let locked = LockedCa::get(client)
        .await
        .context("run `cluster join-token` without --name if the CA key is not locked")?;
    // 서버가 준 주소는 root가 셸에 붙여 넣을 명령에 들어간다.
    let server: String = serde_json::from_value(locked.view["address"].clone())?;
    let (_, server) = endpoint(&server, API_PORT).context("the server reports a bad address")?;
    let id = client
        .get(&format!(
            "/cluster/join-tokens/node-id?name={}",
            crate::client::seg(name)
        ))
        .await?;
    let id: Uuid = serde_json::from_value(id["node"].clone())?;

    let mut hosts = vec![api_host.as_str()];
    hosts.extend(links.iter().map(|(host, _)| host.as_str()));
    let api_names: Vec<String> = serde_json::from_value(locked.view["api_names"].clone())?;
    let tag: String = serde_json::from_value(locked.view["tag"].clone())?;
    let bundle = {
        let ca = locked.unlock(&code()?)?;
        NodeBundle::issue(&ca, id, name, &node_names(&hosts), &api_names, &tag)?
    };
    let (token, secret) = (Uuid::now_v7(), TokenSecret::generate());
    client
        .post(
            "/cluster/join-tokens/signed",
            &json!({
                "token": token,
                "check_hash": hex::encode(Sha256::digest(secret.check_value())),
                "ttl_secs": ttl,
                "join": {
                    "bundle": secret.wrap(&bundle, token),
                    "node": id,
                    "name": name,
                    "address": address,
                    "cluster_addresses": links.iter().map(|(_, l)| l).collect::<Vec<_>>(),
                    "witness": node.witness,
                },
            }),
        )
        .await?;
    Ok(Zeroizing::new(format!(
        "opl-join://{server}?token={}&ca={}&v=2",
        *secret.token(token),
        fingerprint(&locked.ca_pem)?
    )))
}

#[derive(Debug, Subcommand)]
pub enum CaCmd {
    /// CA 키 잠금 여부와 서명 대기 중인 노드 인증서
    Status,
    /// 대기 중인 노드 인증서를 표시하고, 확인을 받은 뒤 복구 코드로 CA 키를 잠금 해제해 이 컴퓨터에서 서명한다.
    /// 다른 노드의 주소를 요구하는 요청은 거부한다.
    Sign {
        /// 확인을 생략한다.
        #[arg(long)]
        yes: bool,
        #[command(flatten)]
        code: RecoveryCodeArgs,
    },
    /// 클러스터 CA를 새 CA로 교체하고 새 키를 복구 코드로 잠근다. 다시 실행하면 이어서 진행한다.
    Rotate(crate::ca_rotate::RotateArgs),
}

/// `GET /cluster/ca/requests`에서 서명에 쓰는 것
pub(crate) struct Requests {
    cluster: Uuid,
    /// 서명할 CA(교체에서 인증서를 바꾸는 동안은 새 CA)
    pub ca_pem: String,
    /// 교체하는 동안의 옛 CA. 이 CLI가 믿는 것일 때만 있다.
    old_ca_pem: Option<String>,
    locked: Option<LockedCaKey>,
    list: Vec<Pending>,
    nodes: Vec<NodeHosts>,
    api_names: Vec<String>,
    s3_names: Vec<String>,
    view: Value,
}

pub(crate) struct Pending {
    id: Uuid,
    node: String,
    created_at: i64,
    signed: bool,
    request: SignRequest,
}

impl Requests {
    pub async fn get(client: &Client) -> anyhow::Result<Self> {
        fn field<T: serde::de::DeserializeOwned>(v: &Value, key: &str) -> anyhow::Result<T> {
            serde_json::from_value(v[key].clone()).with_context(|| format!("bad {key:?} in reply"))
        }
        let view = client.get("/cluster/ca/requests").await?;
        let list = |key: &str| view[key].as_array().cloned().unwrap_or_default();
        Ok(Self {
            cluster: field(&view, "cluster")?,
            ca_pem: field(&view, "ca_pem")?,
            old_ca_pem: match (
                field::<Option<String>>(&view, "old_ca_pem")?,
                &client.ca_pem,
            ) {
                (Some(old), Some(pinned))
                    if rotation::fingerprints(pinned)?.contains(&fingerprint(&old)?) =>
                {
                    Some(old)
                }
                _ => None,
            },
            locked: field(&view, "locked")?,
            list: list("requests")
                .iter()
                .map(|r| {
                    Ok(Pending {
                        id: field(r, "id")?,
                        node: field(r, "node_name")?,
                        created_at: field(r, "created_at")?,
                        signed: field(r, "signed")?,
                        request: field(r, "request")?,
                    })
                })
                .collect::<anyhow::Result<_>>()?,
            nodes: list("nodes")
                .iter()
                .map(|n| {
                    Ok(NodeHosts {
                        id: field(n, "id")?,
                        name: field(n, "name")?,
                        hosts: field(n, "hosts")?,
                    })
                })
                .collect::<anyhow::Result<_>>()?,
            api_names: field(&view, "api_names")?,
            // S3를 모르는 버전의 노드에는 없다.
            s3_names: field::<Option<_>>(&view, "s3_names")?.unwrap_or_default(),
            view,
        })
    }

    /// 서명하지 않을 까닭. 서버가 아니라 여기서 다시 본다.
    fn refusal(&self, request: &SignRequest) -> Option<String> {
        check(request, &self.ca_pem)
            .or_else(|e| match &self.old_ca_pem {
                Some(old) => check(request, old),
                None => Err(e),
            })
            .and_then(|()| check_names(request, &self.nodes, &self.api_names, &self.s3_names))
            .err()
            .map(|e| e.to_string())
    }

    /// 서명하지 않았고 거절할 것이 아닌 요청
    fn signable(&self) -> Vec<&Pending> {
        let open = self.list.iter().filter(|r| !r.signed);
        open.filter(|r| self.refusal(&r.request).is_none())
            .collect()
    }

    /// 서명하지 않은 요청 가운데 거절할 것과 까닭
    pub fn refused(&self) -> Vec<String> {
        self.list
            .iter()
            .filter(|r| !r.signed)
            .filter_map(|r| Some(format!("{}: {}", r.node, self.refusal(&r.request)?)))
            .collect()
    }

    /// 노드가 새로 바라는 이름. 관리자가 봐야 한다.
    fn new_names(&self, request: &SignRequest) -> anyhow::Result<String> {
        Ok(new_names(request, &self.nodes, &self.api_names)?.join(", "))
    }

    fn print(&self, out: &mut (dyn Write + Send)) -> anyhow::Result<()> {
        let rows: Vec<Vec<String>> = self
            .list
            .iter()
            .map(|r| {
                let state = match self.refusal(&r.request) {
                    Some(why) => format!("refused: {why}"),
                    None if r.signed => "signed".into(),
                    None => "waiting".into(),
                };
                [
                    &r.node,
                    r.request.purpose.as_str(),
                    &r.request.names.join(", "),
                    &self.new_names(&r.request).unwrap_or_default(),
                    &r.request.reason,
                    &unix_time(r.created_at),
                    &state,
                ]
                .map(clean)
                .to_vec()
            })
            .collect();
        table(
            out,
            &[
                "NODE",
                "FOR",
                "NAMES",
                "NEW NAMES",
                "REASON",
                "ASKED",
                "STATE",
            ],
            &rows,
        )?;
        Ok(())
    }
}

pub async fn run(
    client: &Client,
    cmd: CaCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
    confirm: Confirm<'_>,
) -> anyhow::Result<()> {
    let all = Requests::get(client).await?;
    match cmd {
        CaCmd::Status if json_out => print_json(out, &all.view)?,
        CaCmd::Status => {
            let state = if all.locked.is_some() {
                "locked with a recovery code"
            } else {
                "not locked (every node can sign certificates)"
            };
            writeln!(out, "CA key: {state}")?;
            writeln!(out, "CA fingerprint: {}", fingerprint(&all.ca_pem)?)?;
            if !all.list.is_empty() {
                all.print(out)?;
            }
        }
        CaCmd::Rotate(_) => unreachable!("handled with the login file"),
        CaCmd::Sign { yes, code } => sign(client, &all, yes, || code.read(), out, confirm).await?,
    }
    Ok(())
}

async fn sign(
    client: &Client,
    all: &Requests,
    yes: bool,
    code: impl FnOnce() -> anyhow::Result<RecoveryCode>,
    out: &mut (dyn Write + Send),
    confirm: Confirm<'_>,
) -> anyhow::Result<()> {
    let Some(locked) = &all.locked else {
        bail!("the cluster CA key is not locked: nodes sign their own certificates");
    };
    if !all.view["old_ca_pem"].is_null() {
        bail!("the cluster CA is being replaced; `cluster ca rotate` signs these certificates");
    }
    let waiting = all.list.iter().filter(|r| !r.signed).count();
    if waiting == 0 {
        writeln!(out, "no certificate is waiting to be signed")?;
        return Ok(());
    }
    all.print(out)?;
    let refused = all.refused().len();
    if waiting > refused {
        if !yes && !confirm(&format!("Sign {} certificate(s)?", waiting - refused))? {
            bail!("nothing was signed");
        }
        let ca = unlock(locked, &code()?, all.cluster, &all.ca_pem)?;
        sign_waiting(client, &all.signable(), &ca, out).await?;
    }
    if refused > 0 {
        bail!("{refused} request(s) were refused and not signed");
    }
    Ok(())
}

/// 노드 id마다 `orbivisord trust-ca`가 찍은 키의 지문
pub(crate) type NodeKeys = HashMap<Uuid, Vec<String>>;

/// `--node-key <노드 id>=sha256:…[,sha256:…]`
pub(crate) fn parse_node_key(text: &str) -> Result<(Uuid, Vec<String>), String> {
    let parse = || {
        let (id, keys) = text.split_once('=')?;
        let keys: Vec<String> = keys.split(',').map(str::to_string).collect();
        let ok = |k: &String| {
            k.strip_prefix("sha256:")
                .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        };
        keys.iter()
            .all(ok)
            .then_some((Uuid::try_parse(id).ok()?, keys))
    };
    parse().ok_or_else(|| "expected what `orbivisord trust-ca` printed on the node".into())
}

/// CA를 교체하는 동안 요청마다 관리자가 볼 것을 본다. 같은 것은 한 번만 묻는다.
pub(crate) struct Approver<'a> {
    /// 노드에서 확인한 키. 있으면(옛 CA를 믿을 수 없는 교체) 여기 없는 키는 묻는다.
    pub keys: Option<NodeKeys>,
    pub yes: bool,
    pub confirm: Confirm<'a>,
    pub decided: HashMap<(Uuid, String, Vec<String>), bool>,
}

impl Approver<'_> {
    /// 서명할 수 있는 요청 가운데 관리자가 허락한 것
    pub fn approved<'r>(
        &mut self,
        all: &'r Requests,
        out: &mut (dyn Write + Send),
    ) -> anyhow::Result<Vec<&'r Pending>> {
        let mut list = Vec::new();
        for r in all.signable() {
            if self.approve(all, r, out)? {
                list.push(r);
            }
        }
        Ok(list)
    }

    fn approve(
        &mut self,
        all: &Requests,
        r: &Pending,
        out: &mut (dyn Write + Send),
    ) -> anyhow::Result<bool> {
        let (id, key) = (r.request.node, csr_key(&r.request.csr_pem)?);
        let asked = (id, key.clone(), r.request.names.clone());
        if let Some(known) = self.decided.get(&asked) {
            return Ok(*known);
        }
        let ok = self.ask(all, r, &key, out)?;
        if !ok {
            writeln!(out, "  not signed: {id}={key}")?;
        }
        self.decided.insert(asked, ok);
        Ok(ok)
    }

    fn ask(
        &mut self,
        all: &Requests,
        r: &Pending,
        key: &str,
        out: &mut (dyn Write + Send),
    ) -> anyhow::Result<bool> {
        let (node, id) = (clean(&r.node), r.request.node);
        if let Some(keys) = &self.keys
            && !keys.get(&id).is_some_and(|k| k.iter().any(|k| k == key))
        {
            writeln!(
                out,
                "  node {node} asks for a certificate with a key that was not given with --node-key:\n    {id}={key}"
            )?;
            let question =
                format!("Did `orbivisord trust-ca` print this node ID and key on node {node}?");
            if self.yes || !(self.confirm)(&question)? {
                return Ok(false);
            }
        }
        let new = clean(&all.new_names(&r.request)?);
        if !new.is_empty() {
            if self.yes {
                bail!(
                    "node {node} asks for names its certificate does not have: {new}; run this without --yes to check them"
                );
            }
            return (self.confirm)(&format!(
                "Node {node} asks for names its certificate does not have: {new}. Sign them?"
            ));
        }
        Ok(true)
    }
}

/// 요청 `list`에 서명해 올린다.
pub(crate) async fn sign_waiting(
    client: &Client,
    list: &[&Pending],
    ca: &ClusterCa,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    for r in list {
        let path = format!("/cluster/ca/requests/{}/certificate", r.id);
        let cert_pem = issue(ca, &r.request)?;
        client.post(&path, &json!({ "cert_pem": cert_pem })).await?;
        let purpose = r.request.purpose.as_str();
        writeln!(
            out,
            "signed the {purpose} certificate of {}",
            clean(&r.node)
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use orbivisor_pki::lock::lock;
    use orbivisor_pki::request::{answers, sign_request};
    use orbivisor_pki::{NodeTls, node_key_and_csr};
    use orbivisor_types::ca::CertPurpose;

    use super::*;
    use crate::fake_api::{SeenLog, fake_api};

    const NODE: &str = "0197a000-0000-7000-8000-000000000001";

    fn args(address: &str, links: &[&str]) -> NewNodeArgs {
        NewNodeArgs {
            name: Some("node2".into()),
            address: Some(address.into()),
            cluster_address: links.iter().map(|l| l.to_string()).collect(),
            witness: false,
            code: RecoveryCodeArgs {
                recovery_code_file: None,
            },
        }
    }

    async fn server(locked: bool) -> (Client, SeenLog, ClusterCa, RecoveryCode) {
        let ca = ClusterCa::generate("c").unwrap();
        let (code, cluster) = (RecoveryCode::generate(), Uuid::now_v7());
        let mut view = json!({
            "cluster": cluster, "name": "c", "ca_pem": ca.cert_pem, "tag": "0123456789ab",
            "api_names": ["vm.example.com"], "address": "10.0.0.1:8006",
        });
        if locked {
            view["locked"] = json!(lock(&ca, &code, cluster).unwrap());
        }
        let (client, seen) = fake_api(move |method, path| match (method, path) {
            ("GET", p) if p.ends_with("/cluster/ca/lock") => (200, view.clone()),
            ("GET", p) if p.contains("/node-id?name=node2") => (200, json!({ "node": NODE })),
            ("POST", p) if p.ends_with("/join-tokens/signed") => (201, json!({ "expires_at": 1 })),
            other => panic!("unexpected {other:?}"),
        })
        .await;
        (client, seen, ca, code)
    }

    #[tokio::test]
    async fn the_url_opens_the_bundle_the_server_keeps() {
        let (client, seen, ca, code) = server(true).await;
        let shown = code.reveal();
        let url = signed_join_url(&client, &args("10.0.0.7", &[]), 60, || Ok(code))
            .await
            .unwrap();
        let rest = url.strip_prefix("opl-join://10.0.0.1:8006?token=").unwrap();
        let (token, rest) = rest.split_once("&ca=").unwrap();
        let fp = fingerprint(&ca.cert_pem).unwrap();
        assert_eq!(rest, format!("{fp}&v=2"));
        let (id, secret) = TokenSecret::parse(token).unwrap();

        let body = seen.lock().unwrap().last().unwrap().body.clone();
        assert_eq!(body["token"], json!(id));
        assert_eq!(body["ttl_secs"], 60);
        assert_eq!(body["join"]["address"], "10.0.0.7:8006");
        assert_eq!(body["join"]["cluster_addresses"], json!(["10.0.0.7:8007"]));
        let wrapped = serde_json::from_value(body["join"]["bundle"].clone()).unwrap();
        let bundle = secret.unwrap(&wrapped, id, &fp).unwrap();
        assert_eq!(
            (bundle.node.to_string().as_str(), bundle.name.as_str()),
            (NODE, "node2")
        );
        let names = orbivisor_pki::cert_names(&bundle.cert_pem).unwrap();
        assert_eq!(names, ["10.0.0.7", "localhost", "127.0.0.1", "::1"]);
        let names = orbivisor_pki::cert_names(&bundle.api_cert_pem).unwrap();
        assert!(names.contains(&"vm.example.com".into()), "{names:?}");

        // 서버가 받은 것에는 복구 코드도, 토큰의 비밀도, 키도 없다.
        let all = format!("{:?}", seen.lock().unwrap());
        let secret_hex = token.rsplit_once('_').unwrap().1;
        for hidden in [
            shown.as_str(),
            secret_hex,
            &secret.check_value(),
            "PRIVATE KEY",
        ] {
            assert!(!all.contains(hidden));
        }
    }

    #[tokio::test]
    async fn a_wrong_code_sends_nothing() {
        let (client, seen, ..) = server(true).await;
        let wrong = || Ok(RecoveryCode::generate());
        assert!(
            signed_join_url(&client, &args("10.0.0.7", &[]), 60, wrong)
                .await
                .is_err()
        );
        assert!(seen.lock().unwrap().iter().all(|s| s.method() == "GET"));
    }

    #[tokio::test]
    async fn a_server_address_with_shell_text_is_refused() {
        let ca = ClusterCa::generate("c").unwrap();
        let (code, cluster) = (RecoveryCode::generate(), Uuid::now_v7());
        let view = json!({
            "cluster": cluster, "name": "c", "ca_pem": ca.cert_pem, "tag": "0123456789ab",
            "api_names": [], "address": "10.0.0.1:8006';reboot;'",
            "locked": lock(&ca, &code, cluster).unwrap(),
        });
        let (client, _) = fake_api(move |method, path| match method {
            "GET" if path.contains("/node-id") => (200, json!({ "node": NODE })),
            "GET" => (200, view.clone()),
            _ => (201, json!({ "expires_at": 1 })),
        })
        .await;
        let r = signed_join_url(&client, &args("10.0.0.7", &[]), 60, || Ok(code)).await;
        assert!(r.is_err());
    }

    #[tokio::test]
    async fn an_unlocked_cluster_never_asks_for_the_code() {
        let (client, ..) = server(false).await;
        let r = signed_join_url(&client, &args("10.0.0.7", &[]), 60, || panic!("asked")).await;
        assert!(format!("{:#}", r.unwrap_err()).contains("not locked"));
    }

    /// node2가 `names`를 바라는 잠근 클러스터(node1은 10.0.0.1)
    async fn asking(names: &[&str]) -> (Client, SeenLog, ClusterCa, RecoveryCode, SignRequest) {
        let ca = ClusterCa::generate("c").unwrap();
        let (code, cluster) = (RecoveryCode::generate(), Uuid::now_v7());
        let (node, other, id) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let (key_pem, csr) = node_key_and_csr().unwrap();
        let tls = NodeTls {
            ca_pem: ca.cert_pem.clone(),
            cert_pem: ca.sign_node(&csr, node, &["10.0.0.2".into()]).unwrap(),
            key_pem,
        };
        let request = sign_request(
            &tls,
            node,
            CertPurpose::Node,
            &node_key_and_csr().unwrap().0,
            names.iter().map(|n| n.to_string()).collect(),
            "new names: 10.0.0.9".into(),
        )
        .unwrap();
        let view = json!({
            "cluster": cluster, "ca_pem": ca.cert_pem,
            "locked": lock(&ca, &code, cluster).unwrap(),
            "requests": [{
                "id": id, "node_name": "node2", "created_at": 1, "signed": false,
                "request": request,
            }],
            "api_names": [],
            "nodes": [
                { "id": other, "name": "node1", "hosts": ["10.0.0.1"] },
                { "id": node, "name": "node2", "hosts": ["10.0.0.2"] },
            ],
        });
        let (client, seen) = fake_api(move |method, _| match method {
            "GET" => (200, view.clone()),
            _ => (204, Value::Null),
        })
        .await;
        (client, seen, ca, code, request)
    }

    #[tokio::test]
    async fn a_certificate_is_signed_only_after_it_is_shown_and_approved() {
        let (client, seen, ca, code, request) = asking(&["10.0.0.9"]).await;
        let shown = code.reveal();
        let all = Requests::get(&client).await.unwrap();
        let mut out = Vec::new();
        let no = sign(
            &client,
            &all,
            false,
            || panic!("asked"),
            &mut out,
            &mut |_| Ok(false),
        )
        .await;
        assert!(no.is_err());
        let text = String::from_utf8(out).unwrap();
        for part in ["node2", "10.0.0.9", "new names: 10.0.0.9"] {
            assert!(text.contains(part), "{text}");
        }
        assert!(seen.lock().unwrap().iter().all(|s| s.method() == "GET"));

        let mut out = Vec::new();
        sign(&client, &all, false, || Ok(code), &mut out, &mut |_| {
            Ok(true)
        })
        .await
        .unwrap();
        let sent = seen.lock().unwrap().last().unwrap().body.clone();
        let cert = sent["cert_pem"].as_str().unwrap();
        assert!(answers(cert, &request, &ca.cert_pem));
        let log = format!(
            "{:?}{}",
            seen.lock().unwrap(),
            String::from_utf8(out).unwrap()
        );
        assert!(!log.contains(shown.as_str()) && !log.contains("PRIVATE KEY"));
    }

    #[tokio::test]
    async fn another_nodes_address_is_never_signed() {
        let (client, seen, ..) = asking(&["10.0.0.1"]).await;
        let all = Requests::get(&client).await.unwrap();
        let mut out = Vec::new();
        let r = sign(
            &client,
            &all,
            true,
            || panic!("asked"),
            &mut out,
            &mut |_| panic!("asked"),
        )
        .await;
        assert!(r.unwrap_err().to_string().contains("refused"));
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("10.0.0.1 is an address of node node1"),
            "{text}"
        );
        assert!(seen.lock().unwrap().iter().all(|s| s.method() == "GET"));
    }

    /// 교체하는 동안: 노드가 옛 CA의 인증서로 요청했다. 서버가 말한 옛 CA는 이 CLI가 고정한 것일 때만 믿는다.
    #[tokio::test]
    async fn the_old_ca_counts_only_if_this_cli_pinned_it() {
        let (client, _, old, _, request) = asking(&["10.0.0.2"]).await;
        let new = ClusterCa::generate("c").unwrap();
        let mut view = client.get("/cluster/ca/requests").await.unwrap();
        view["ca_pem"] = json!(new.cert_pem);
        view["old_ca_pem"] = json!(old.cert_pem);
        let (client, _) = fake_api(move |_, _| (200, view.clone())).await;
        for (pinned, refused) in [
            (None, true),
            (Some(&new.cert_pem), true),
            (Some(&old.cert_pem), false),
        ] {
            let client = Client::new(&client.base, None, pinned.cloned()).unwrap();
            let all = Requests::get(&client).await.unwrap();
            assert_eq!(all.refusal(&request).is_some(), refused);
        }
    }

    /// 옛 키가 샌 교체: 노드에서 찍힌 그 노드의 키에만 서명한다. 교체에서는 늘어난 이름도 묻는다.
    #[tokio::test]
    async fn only_keys_seen_on_the_node_are_signed() {
        let (client, seen, ca, _, request) = asking(&["10.0.0.2"]).await;
        let all = Requests::get(&client).await.unwrap();
        let (id, key) = (request.node, csr_key(&request.csr_pem).unwrap());
        let posts = || {
            let seen = seen.lock().unwrap();
            seen.iter().filter(|s| s.method() == "POST").count()
        };
        let other = format!("sha256:{}", "0".repeat(64));
        // (준 키, --yes, 답) → (물은 수, 서명한 수)
        for (keys, yes, answer, want) in [
            (Some((id, &key)), true, false, (0, 1)),
            (Some((id, &other)), true, true, (0, 0)),
            // 다른 노드의 키로는 이 노드의 인증서를 받지 못한다.
            (Some((Uuid::now_v7(), &key)), true, true, (0, 0)),
            (Some((id, &other)), false, false, (1, 0)),
            (Some((id, &other)), false, true, (1, 1)),
            (None, true, false, (0, 1)),
        ] {
            let (mut questions, before) = (0, posts());
            let mut confirm = |_: &str| {
                questions += 1;
                Ok(answer)
            };
            let mut approver = Approver {
                keys: keys.map(|(id, k)| HashMap::from([(id, vec![k.clone()])])),
                yes,
                confirm: &mut confirm,
                decided: HashMap::new(),
            };
            for _ in 0..2 {
                let mut out = Vec::new();
                let list = approver.approved(&all, &mut out).unwrap();
                sign_waiting(&client, &list, &ca, &mut out).await.unwrap();
            }
            // 두 번 돌아도 한 번만 묻는다(가짜 서버는 서명한 요청을 그대로 두어 두 번 올린다).
            assert_eq!((questions, (posts() - before) / 2), want, "{keys:?} {yes}");
        }

        let (client, ..) = asking(&["10.0.0.2", "10.0.0.9"]).await;
        let all = Requests::get(&client).await.unwrap();
        for (yes, answer) in [(true, true), (false, false)] {
            let mut confirm = |q: &str| {
                assert!(q.contains("10.0.0.9") && !q.contains("10.0.0.2"), "{q}");
                Ok(answer)
            };
            let mut approver = Approver {
                keys: None,
                yes,
                confirm: &mut confirm,
                decided: HashMap::new(),
            };
            match approver.approved(&all, &mut Vec::new()) {
                Ok(list) => assert!(!yes && list.is_empty()),
                Err(_) => assert!(yes),
            }
        }
    }

    #[test]
    fn a_node_key_is_read_as_the_node_printed_it() {
        let (id, key) = (Uuid::now_v7(), format!("sha256:{}", "ab".repeat(32)));
        assert_eq!(
            parse_node_key(&format!("{id}={key},{key}")).unwrap(),
            (id, vec![key.clone(), key.clone()])
        );
        for bad in [
            key.clone(),
            format!("node1={key}"),
            format!("{id}=sha256:ab"),
        ] {
            assert!(parse_node_key(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn addresses_take_a_default_port() {
        for (text, shown) in [
            ("10.0.0.7", "10.0.0.7:8006"),
            ("n2.lan:9000", "n2.lan:9000"),
            ("fd00::7", "[fd00::7]:8006"),
            ("[fd00::7]", "[fd00::7]:8006"),
            ("[fd00::7]:9000", "[fd00::7]:9000"),
        ] {
            assert_eq!(endpoint(text, API_PORT).unwrap().1, shown);
        }
        for bad in ["", "a b", "10.0.0.7:x", "10.0.0.7:0", "0.0.0.0", "a/b:1"] {
            assert!(endpoint(bad, API_PORT).is_err(), "{bad}");
        }
    }
}
