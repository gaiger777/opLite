//! 디스크 암호화 키 공급자(계획 103 §9): `key-provider list|show|create builtin|create kmip|default|rotate|restore|delete`,
//! 그리고 `vm create --encrypt`·`volume create --encrypt`가 쓰는 암호화 요청과 `vm encrypt|decrypt`. 내장 공급자를 만들거나
//! 키를 바꾸면 복구 키를 한 번만 보인다(다시 볼 수 없음 — 경고와 함께).

use std::io::Write;
use std::path::PathBuf;

use anyhow::{Context, bail};
use clap::{Args, Subcommand};
use serde_json::{Value, json};

use crate::client::{Client, seg};
use crate::output::{cell, json as print_json};

/// `key-provider`
#[derive(Subcommand)]
pub(crate) enum KeyProviderCmd {
    /// 공급자 목록(종류·기본·현재 KEK·KEK를 보유한 노드 수)
    List,
    /// 공급자 하나(KMIP 클라이언트 키는 제외하고 표시)
    Show { provider: String },
    /// 공급자를 생성한다(admin). 첫 공급자는 기본으로 설정된다.
    Create {
        #[command(subcommand)]
        kind: CreateKind,
    },
    /// 이 공급자를 기본으로 설정(암호화를 요청하면서 공급자를 지정하지 않으면 사용)
    Default { provider: String },
    /// KEK를 교체하고 이 공급자를 사용하는 모든 볼륨·VM·백업의 디스크 키를 다시 래핑한다(디스크 데이터는 그대로). 내장 공급자는 새
    /// 복구 키를 한 번 표시한다.
    Rotate { provider: String },
    /// 모든 노드가 KEK를 잃었을 때 복구 키로 이 노드의 KEK를 복구한다(내장 공급자만).
    Restore {
        provider: String,
        /// 복구 키(`OPK1-…`)가 든 파일(웹에서 다운로드한 .txt도 가능 — `OPK1-`로 시작하는 줄을 사용한다)
        #[arg(long, value_name = "FILE")]
        recovery_key_file: PathBuf,
    },
    /// 공급자를 삭제한다(사용 중인 볼륨·VM이 있으면 서버가 거부한다).
    Delete { provider: String },
}

#[derive(Subcommand)]
pub(crate) enum CreateKind {
    /// 클러스터 내장: KEK는 노드에만 저장하고(클러스터 DB에는 저장하지 않음), 종이 복구 키를 한 번 표시한다.
    Builtin {
        name: String,
        /// 기본 공급자로 설정
        #[arg(long)]
        default: bool,
    },
    /// 외부 KMS(KMIP 1.4): KEK를 KMS에 생성하고 노드 메모리에만 보관한다.
    Kmip(Box<KmipArgs>),
}

#[derive(Args)]
pub(crate) struct KmipArgs {
    name: String,
    /// KMS 주소 `host[:port]`(여러 번 — 순서대로 시도, 포트 기본 5696)
    #[arg(long = "address", value_name = "HOST[:PORT]", required = true)]
    addresses: Vec<String>,
    /// 서버 CA(PEM 파일)
    #[arg(long, value_name = "FILE")]
    ca: PathBuf,
    /// 클라이언트 인증서(PEM 파일)
    #[arg(long, value_name = "FILE")]
    cert: PathBuf,
    /// 클라이언트 키(PEM 파일)
    #[arg(long, value_name = "FILE")]
    key: PathBuf,
    /// KMIP 사용자 이름(비밀번호 없이 전송한다)
    #[arg(long)]
    username: Option<String>,
    /// 기본 공급자로 설정
    #[arg(long)]
    default: bool,
}

/// `--encrypt[=PROVIDER]`(`vm create`·`volume create`): 값이 없으면 기본 공급자
#[derive(Args, Default)]
pub(crate) struct EncryptArg {
    /// 암호화한다(계획 103). `--encrypt=PROVIDER`이면 그 키 공급자, 없으면 기본 공급자.
    #[arg(long, value_name = "PROVIDER", num_args = 0..=1, require_equals = true, default_missing_value = "")]
    encrypt: Option<String>,
}

impl EncryptArg {
    /// 만들기 본문의 `spec.encryption`(`{}` 또는 `{"provider": …}`). 주지 않았으면 없음
    pub(crate) fn request(&self) -> Option<Value> {
        self.encrypt.as_deref().map(|p| {
            if p.is_empty() {
                json!({})
            } else {
                json!({ "provider": p })
            }
        })
    }

    /// 본문 `spec`에 암호화 요청을 얹는다.
    pub(crate) fn apply(&self, spec: &mut Value) {
        if let Some(e) = self.request() {
            spec["encryption"] = e;
        }
    }
}

/// PEM 파일을 읽는다(PEM 블록이 아니면 오류).
fn pem(path: &PathBuf) -> anyhow::Result<String> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    if !text.contains("-----BEGIN ") {
        bail!("{} is not a PEM file", path.display());
    }
    Ok(text.trim().to_string())
}

/// 복구 키 파일에서 `OPK1-` 줄(없으면 첫 줄)
fn recovery_key(path: &PathBuf) -> anyhow::Result<String> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("OPK1-"))
        .or_else(|| text.lines().map(str::trim).find(|l| !l.is_empty()))
        .unwrap_or_default();
    if line.is_empty() {
        bail!("{} is empty", path.display());
    }
    Ok(line.to_string())
}

/// `key-provider create`의 본문
fn create_body(kind: &CreateKind) -> anyhow::Result<Value> {
    Ok(match kind {
        CreateKind::Builtin { name, default } => {
            let mut body = json!({ "name": name, "kind": { "builtin": {} } });
            if *default {
                body["default"] = json!(true);
            }
            body
        }
        CreateKind::Kmip(a) => {
            let mut kmip = json!({
                "addresses": a.addresses,
                "ca_pem": pem(&a.ca)?,
                "client_cert_pem": pem(&a.cert)?,
                "client_key": pem(&a.key)?,
            });
            if let Some(u) = &a.username {
                kmip["username"] = json!(u);
            }
            let mut body = json!({ "name": a.name, "kind": { "kmip": kmip } });
            if a.default {
                body["default"] = json!(true);
            }
            body
        }
    })
}

fn kind_name(p: &Value) -> &'static str {
    if p["spec"]["kind"].get("kmip").is_some() {
        "kmip"
    } else {
        "builtin"
    }
}

const HEADERS: &[&str] = &["NAME", "KIND", "DEFAULT", "KEK", "READY", "ADDRESSES"];

/// 목록 한 행: READY는 지금 KEK를 가진 노드 수 / VM을 돌리는 노드 수(위트니스 빼고)
fn row(p: &Value, nodes: &[Value]) -> Vec<String> {
    let kek = &p["spec"]["kek_id"];
    let workers: Vec<&Value> = nodes
        .iter()
        .filter(|n| n["spec"]["witness"] != true)
        .collect();
    let ready = workers
        .iter()
        .filter(|n| {
            n["status"]["crypto"]["ready_keks"]
                .as_array()
                .is_some_and(|k| k.contains(kek))
        })
        .count();
    let addresses = p["spec"]["kind"]["kmip"]["addresses"]
        .as_array()
        .map(|a| a.iter().map(cell).collect::<Vec<_>>().join(","))
        .unwrap_or_else(|| "-".into());
    vec![
        cell(&p["name"]),
        kind_name(p).into(),
        if p["spec"]["default"] == true {
            "yes"
        } else {
            "no"
        }
        .into(),
        cell(kek),
        format!("{ready}/{}", workers.len()),
        addresses,
    ]
}

/// 복구 키를 보인다(한 번뿐 — 경고와 함께)
fn print_recovery(out: &mut (dyn Write + Send), name: &str, key: &str) -> anyhow::Result<()> {
    writeln!(out, "recovery key: {key}")?;
    writeln!(
        out,
        "store it now, away from the cluster; it is not shown again. If every node loses the key of {name}, restore it with `key-provider restore {name} --recovery-key-file FILE`"
    )?;
    Ok(())
}

pub(crate) async fn key_provider(
    client: &Client,
    cmd: KeyProviderCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = |p: &str| format!("/key-providers/{}", seg(p));
    match cmd {
        KeyProviderCmd::List => {
            let list = client.get("/key-providers").await?;
            // 노드를 읽지 못하면(루트 `cluster.read` 없음 — 목록도 못 읽는다) 준비 수는 빈다.
            let nodes = client.get("/nodes").await.unwrap_or_default();
            let nodes = nodes["items"].as_array().cloned().unwrap_or_default();
            crate::cli::print_list(out, json_out, &list, HEADERS, |p| row(p, &nodes))?;
        }
        KeyProviderCmd::Show { provider } => print_json(out, &client.get(&path(&provider)).await?)?,
        KeyProviderCmd::Create { kind } => {
            let body = create_body(&kind)?;
            let created = client.post("/key-providers", &body).await?;
            let name = cell(&body["name"]);
            if json_out {
                print_json(out, &created)?;
            } else {
                writeln!(
                    out,
                    "key provider {name} created (kek {})",
                    cell(&created["provider"]["spec"]["kek_id"])
                )?;
                if let Some(key) = created["recovery_key"].as_str() {
                    print_recovery(out, &name, key)?;
                }
            }
        }
        KeyProviderCmd::Default { provider } => {
            client
                .put(&path(&provider), &json!({ "default": true }))
                .await?;
            writeln!(out, "key provider {provider} is the default")?;
        }
        KeyProviderCmd::Rotate { provider } => {
            let r = client
                .post(&format!("{}/rotate", path(&provider)), &json!({}))
                .await?;
            if json_out {
                print_json(out, &r)?;
            } else {
                writeln!(
                    out,
                    "key provider {provider}: new kek {}, re-wrapped {} keys",
                    cell(&r["provider"]["spec"]["kek_id"]),
                    cell(&r["rewrapped"])
                )?;
                if let Some(key) = r["recovery_key"].as_str() {
                    print_recovery(out, &provider, key)?;
                }
            }
        }
        KeyProviderCmd::Restore {
            provider,
            recovery_key_file,
        } => {
            let body =
                json!({ "name": provider, "recovery_key": recovery_key(&recovery_key_file)? });
            client.post("/key-providers/restore", &body).await?;
            writeln!(out, "key provider {provider}: key restored on this node")?;
        }
        KeyProviderCmd::Delete { provider } => {
            client.delete(&path(&provider)).await?;
            writeln!(out, "key provider {provider} deleted")?;
        }
    }
    Ok(())
}

/// `vm encrypt`·`vm decrypt`: 꺼진 VM의 디스크를 새 볼륨으로 바꾸는 Task(기본은 끝날 때까지 기다린다)
pub(crate) async fn vm_crypt(
    client: &Client,
    vm: &str,
    encrypt: bool,
    provider: Option<&str>,
    no_wait: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let (action, body) = if encrypt {
        let body = match provider {
            Some(p) => json!({ "provider": p }),
            None => json!({}),
        };
        ("encrypt", body)
    } else {
        ("decrypt", Value::Null)
    };
    let p = format!("/vms/{}/{action}", seg(vm));
    let task = if body.is_null() {
        client
            .send(client.request(reqwest::Method::POST, &p))
            .await?
    } else {
        client.post(&p, &body).await?
    };
    if no_wait {
        writeln!(out, "vm {vm}: {action} task {}", cell(&task["id"]))?;
    } else {
        client.wait_task(&task).await?;
        writeln!(out, "vm {vm} {action}ed")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::fake_api::{Reply, fake_api_with};

    #[derive(Parser)]
    struct T {
        #[command(subcommand)]
        cmd: KeyProviderCmd,
    }

    fn parse(args: &[&str]) -> Result<KeyProviderCmd, clap::Error> {
        T::try_parse_from(std::iter::once("key-provider").chain(args.iter().copied()))
            .map(|t| t.cmd)
    }

    #[derive(Parser)]
    struct E {
        #[command(flatten)]
        e: EncryptArg,
    }

    /// `--encrypt`는 기본 공급자(`{}`), `--encrypt=P`는 그 공급자, 없으면 평문. 띄어 쓴 값은 받지 않는다(다음 인자를
    /// 먹지 않게).
    #[test]
    fn encrypt_arg() {
        let req = |args: &[&str]| {
            E::try_parse_from(std::iter::once("x").chain(args.iter().copied()))
                .map(|e| e.e.request())
        };
        assert_eq!(req(&[]).unwrap(), None);
        assert_eq!(req(&["--encrypt"]).unwrap(), Some(json!({})));
        assert_eq!(
            req(&["--encrypt=kms"]).unwrap(),
            Some(json!({ "provider": "kms" }))
        );
        assert!(req(&["--encrypt", "kms"]).is_err());
    }

    /// 만들기 본문: builtin은 이름·종류, kmip은 PEM 파일을 읽어 넣는다(PEM이 아니면 오류)
    #[test]
    fn create_bodies() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, text: &str| {
            let p = dir.path().join(name);
            std::fs::write(&p, text).unwrap();
            p.to_str().unwrap().to_string()
        };
        let ca = file(
            "ca.pem",
            "-----BEGIN CERTIFICATE-----\nAA\n-----END CERTIFICATE-----\n",
        );
        let key = file(
            "key.pem",
            "-----BEGIN PRIVATE KEY-----\nBB\n-----END PRIVATE KEY-----\n",
        );
        let bad = file("bad.pem", "hello");
        let body = |args: &[&str]| match parse(args).unwrap() {
            KeyProviderCmd::Create { kind } => create_body(&kind),
            _ => unreachable!(),
        };
        assert_eq!(
            body(&["create", "builtin", "local"]).unwrap(),
            json!({ "name": "local", "kind": { "builtin": {} } })
        );
        assert_eq!(
            body(&["create", "builtin", "local", "--default"]).unwrap(),
            json!({ "name": "local", "kind": { "builtin": {} }, "default": true })
        );
        assert_eq!(
            body(&[
                "create",
                "kmip",
                "kms",
                "--address",
                "a:5696",
                "--address",
                "b",
                "--ca",
                &ca,
                "--cert",
                &ca,
                "--key",
                &key,
                "--username",
                "orbi",
            ])
            .unwrap(),
            json!({ "name": "kms", "kind": { "kmip": {
                "addresses": ["a:5696", "b"],
                "ca_pem": "-----BEGIN CERTIFICATE-----\nAA\n-----END CERTIFICATE-----",
                "client_cert_pem": "-----BEGIN CERTIFICATE-----\nAA\n-----END CERTIFICATE-----",
                "client_key": "-----BEGIN PRIVATE KEY-----\nBB\n-----END PRIVATE KEY-----",
                "username": "orbi",
            } } })
        );
        let err = body(&[
            "create",
            "kmip",
            "kms",
            "--address",
            "a",
            "--ca",
            &bad,
            "--cert",
            &ca,
            "--key",
            &key,
        ])
        .unwrap_err();
        assert!(err.to_string().contains("not a PEM file"), "{err}");
        // 주소·CA·인증서·키는 모두 있어야 한다.
        assert!(
            parse(&[
                "create", "kmip", "kms", "--ca", &ca, "--cert", &ca, "--key", &key
            ])
            .is_err()
        );
        assert!(
            parse(&[
                "create",
                "kmip",
                "kms",
                "--address",
                "a",
                "--cert",
                &ca,
                "--key",
                &key
            ])
            .is_err()
        );
        // 복구 키 파일: 웹에서 내려받은 글의 `OPK1-` 줄을 쓴다.
        let txt = file(
            "k.txt",
            "Orbivisor key provider local\nkek-1\nOPK1-AAAA-BBBB\nstore it\n",
        );
        assert_eq!(
            recovery_key(&PathBuf::from(&txt)).unwrap(),
            "OPK1-AAAA-BBBB"
        );
    }

    /// 목록 표(KEK를 가진 노드 수 — 위트니스 빼고)와 요청들, 복구 키는 한 번 보인다
    #[tokio::test]
    async fn list_and_requests() {
        let list = json!({ "items": [
            { "name": "local", "spec": { "kind": { "builtin": {} }, "default": true, "kek_id": "kek-1" } },
            { "name": "kms", "spec": { "kind": { "kmip": { "addresses": ["a:5696", "b"], "ca_pem": "x", "client_cert_pem": "y" } }, "kek_id": "kek-2" } }
        ] });
        let nodes = json!({ "items": [
            { "spec": {}, "status": { "crypto": { "ready_keks": ["kek-1", "kek-2"] } } },
            { "spec": {}, "status": { "crypto": { "ready_keks": ["kek-1"] } } },
            { "spec": { "witness": true }, "status": {} }
        ] });
        let (client, seen) = fake_api_with(move |s| match (s.method(), s.path()) {
            ("GET", "/api/v1/key-providers") => Reply::Json(200, list.clone()),
            ("GET", "/api/v1/nodes") => Reply::Json(200, nodes.clone()),
            ("POST", "/api/v1/key-providers") => Reply::Json(
                201,
                json!({ "provider": { "name": "local", "spec": { "kek_id": "kek-1" } }, "recovery_key": "OPK1-XYZ", "rewrapped": 0 }),
            ),
            ("POST", "/api/v1/key-providers/local/rotate") => Reply::Json(
                200,
                json!({ "provider": { "name": "local", "spec": { "kek_id": "kek-3" } }, "recovery_key": "OPK1-NEW", "rewrapped": 4 }),
            ),
            _ => Reply::Json(200, json!({})),
        })
        .await;
        let mut out = Vec::new();
        key_provider(&client, KeyProviderCmd::List, false, &mut out)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "NAME   KIND     DEFAULT  KEK    READY  ADDRESSES\n\
             local  builtin  yes      kek-1  2/2    -\n\
             kms    kmip     no       kek-2  1/2    a:5696,b\n"
        );
        let mut out = Vec::new();
        for cmd in [
            parse(&["create", "builtin", "local"]).unwrap(),
            parse(&["default", "local"]).unwrap(),
            parse(&["rotate", "local"]).unwrap(),
            parse(&["delete", "kms"]).unwrap(),
        ] {
            key_provider(&client, cmd, false, &mut out).await.unwrap();
        }
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.starts_with(
                "key provider local created (kek kek-1)\nrecovery key: OPK1-XYZ\nstore it now"
            ),
            "{text}"
        );
        assert!(
            text.contains("key provider local is the default\n"),
            "{text}"
        );
        assert!(
            text.contains(
                "key provider local: new kek kek-3, re-wrapped 4 keys\nrecovery key: OPK1-NEW\n"
            ),
            "{text}"
        );
        assert!(text.ends_with("key provider kms deleted\n"), "{text}");
        let seen = seen.lock().unwrap();
        let lines: Vec<&str> = seen.iter().skip(2).map(|s| s.line.as_str()).collect();
        assert_eq!(
            lines,
            [
                "POST /api/v1/key-providers HTTP/1.1",
                "PUT /api/v1/key-providers/local HTTP/1.1",
                "POST /api/v1/key-providers/local/rotate HTTP/1.1",
                "DELETE /api/v1/key-providers/kms HTTP/1.1",
            ]
        );
        assert_eq!(seen[3].body, json!({ "default": true }));
    }

    /// `vm encrypt`는 공급자(없으면 빈 본문 — 기본), `vm decrypt`는 본문 없이. `--no-wait`이면 Task id만
    #[tokio::test]
    async fn vm_encrypt_and_decrypt() {
        let (client, seen) = fake_api_with(move |_| Reply::Json(202, json!({ "id": "t1" }))).await;
        let mut out = Vec::new();
        vm_crypt(&client, "web", true, Some("kms"), true, &mut out)
            .await
            .unwrap();
        vm_crypt(&client, "web", true, None, true, &mut out)
            .await
            .unwrap();
        vm_crypt(&client, "web", false, None, true, &mut out)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "vm web: encrypt task t1\nvm web: encrypt task t1\nvm web: decrypt task t1\n"
        );
        let seen = seen.lock().unwrap();
        let lines: Vec<&str> = seen.iter().map(|s| s.line.as_str()).collect();
        assert!(
            lines.ends_with(&[
                "POST /api/v1/vms/web/encrypt HTTP/1.1",
                "POST /api/v1/vms/web/encrypt HTTP/1.1",
                "POST /api/v1/vms/web/decrypt HTTP/1.1",
            ]),
            "{lines:?}"
        );
        let n = seen.len();
        assert_eq!(seen[n - 3].body, json!({ "provider": "kms" }));
        assert_eq!(seen[n - 2].body, json!({}));
    }
}
