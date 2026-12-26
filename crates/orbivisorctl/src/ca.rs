//! 잠근 클러스터 CA 키를 쓰는 명령(계획 171). 복구 코드는 묻거나 파일로만 받고, 이 프로세스 밖으로 내지 않는다.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::Args;
use orbivisor_pki::bundle::{NodeBundle, TokenSecret};
use orbivisor_pki::lock::{RecoveryCode, unlock};
use orbivisor_pki::{ClusterCa, fingerprint, node_names};
use orbivisor_types::ca::LockedCaKey;
use orbivisor_types::host::valid_host;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::client::Client;

const API_PORT: u16 = 8006;
const CLUSTER_PORT: u16 = 8007;

#[derive(Debug, Args)]
pub struct RecoveryCodeArgs {
    /// 복구 코드가 든 파일(없으면 터미널에서 묻는다)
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

fn read_file(file: &Path) -> anyhow::Result<String> {
    std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))
}

/// 잠근 클러스터의 합류 토큰을 받을 새 노드
#[derive(Debug, Args)]
pub struct NewNodeArgs {
    /// 새 노드의 이름(설정 `name`과 같아야 한다). CA 키를 잠근 클러스터에서만 쓴다.
    #[arg(long, requires = "address")]
    pub name: Option<String>,
    /// 새 노드의 API 주소 `host[:port]`(설정 `address`). 포트 기본값 8006
    #[arg(long, requires = "name")]
    pub address: Option<String>,
    /// 새 노드의 노드 간 링크 `host[:port]`(설정 `cluster_addresses`의 순서대로 되풀이). 기본값은 `--address`의 호스트와 포트 8007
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
    let server: String = serde_json::from_value(locked.view["address"].clone())?;
    Ok(Zeroizing::new(format!(
        "opl-join://{server}?token={}&ca={}&v=2",
        *secret.token(token),
        fingerprint(&locked.ca_pem)?
    )))
}

#[cfg(test)]
mod tests {
    use orbivisor_pki::lock::lock;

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
    async fn an_unlocked_cluster_never_asks_for_the_code() {
        let (client, ..) = server(false).await;
        let r = signed_join_url(&client, &args("10.0.0.7", &[]), 60, || panic!("asked")).await;
        assert!(format!("{:#}", r.unwrap_err()).contains("not locked"));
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
