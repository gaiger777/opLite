//! 스마트 PDU(계획 123): `pdu list|show|add|set|test|probe|remove`. 비밀번호는 명령줄에 두지 않는다 — `--secrets-file`(줄마다
//! `password=…`·`priv_password=…`·`control_password=…`·`control_priv_password=…`)이나 터미널 입력으로 받는다. 노드 매핑은
//! `node hardware set --pdu-outlet PDU/콘센트`, 깨우기는 `node power set --wake pdu`다.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

use anyhow::{Context, bail};
use clap::{Args, Subcommand};
use reqwest::Method;
use serde_json::{Value, json};

use crate::client::{Client, seg};
use crate::output::{cell, json as print_json, table};

/// `pdu`
#[derive(Subcommand)]
pub(crate) enum PduCmd {
    /// PDU 목록(프로토콜·주소·제조사·읽기 상태·콘센트 수)
    List,
    /// PDU 하나(비밀번호는 저장 여부만 표시)와 매핑한 노드
    Show { pdu: String },
    /// PDU를 등록한다(admin). SNMP는 v3 authPriv(SHA-256·AES)가 기본이다.
    Add(Box<PduArgs>),
    /// PDU 설정을 변경한다(지정한 필드만 — 주소·사용자 등을 변경하면 비밀번호도 다시 입력한다).
    Set(Box<PduArgs>),
    /// API 노드에서 PDU를 한 번 읽어 콘센트를 표시한다(5초에 한 번).
    Test { pdu: String },
    /// Redfish PDU 인증서의 SHA-256 지문을 조회한다(자격 증명은 보내지 않는다).
    Probe {
        /// 호스트[:포트](기본 443)
        address: String,
    },
    /// PDU를 삭제한다(노드가 해당 콘센트를 사용하면 서버가 거부한다).
    Remove { pdu: String },
}

#[derive(Args, Default, Debug)]
pub(crate) struct PduArgs {
    pub name: String,
    /// 호스트 이름이나 IP(`:포트` 가능 — SNMP 161, Redfish 443)
    #[arg(long)]
    pub address: Option<String>,
    #[arg(long, value_parser = ["snmp", "redfish"])]
    pub protocol: Option<String>,
    /// SNMP 제조사 프로필(기본 `auto` — sysObjectID로 감지)
    #[arg(long, value_parser = ["auto", "apc", "raritan", "eaton", "vertiv"])]
    pub vendor: Option<String>,
    /// SNMP 버전(v2c는 `--allow-legacy`와 함께만 — 커뮤니티가 평문으로 전송된다)
    #[arg(long, value_parser = ["v3", "v2c"])]
    pub snmp_version: Option<String>,
    /// SNMPv3 인증(sha1은 `--allow-legacy`와 함께만)
    #[arg(long, value_parser = ["sha256", "sha384", "sha512", "sha1"])]
    pub auth: Option<String>,
    /// 읽기 계정(SNMPv3 사용자·Redfish 계정 — 읽기 전용 계정을 권장한다)
    #[arg(long)]
    pub user: Option<String>,
    /// Redfish 서버 인증서의 SHA-256 지문(`pdu probe`로 조회한다)
    #[arg(long)]
    pub fingerprint: Option<String>,
    /// Redfish `RackPDUs/{id}`의 id(없으면 첫 멤버)
    #[arg(long)]
    pub rack_pdu: Option<String>,
    /// SNMP v2c·SHA-1을 허용한다(보안 점검이 경고한다).
    #[arg(long, value_name = "BOOL")]
    pub allow_legacy: Option<bool>,
    /// 리더가 읽는 간격(15~30초)
    #[arg(long)]
    pub poll_secs: Option<u32>,
    /// 콘센트 켜기·끄기 계정(깨우기 방법 `pdu` — 별도의 쓰기 계정)
    #[arg(long, conflicts_with = "no_control")]
    pub control_user: Option<String>,
    /// 콘센트 제어를 비활성화한다(쓰기 자격 증명을 삭제한다).
    #[arg(long)]
    pub no_control: bool,
    /// 비밀번호 파일(줄마다 `password=`·`priv_password=`·`control_password=`·`control_priv_password=`).
    /// 없으면 `add`는 터미널에서 입력받는다.
    #[arg(long, value_name = "FILE")]
    pub secrets_file: Option<PathBuf>,
}

/// 비밀번호 파일을 읽는다(`key=value` 줄, `#` 줄은 무시).
fn read_secrets(path: &PathBuf) -> anyhow::Result<BTreeMap<String, String>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            bail!("{}: lines must be key=value", path.display());
        };
        let k = k.trim();
        if ![
            "password",
            "priv_password",
            "control_password",
            "control_priv_password",
        ]
        .contains(&k)
        {
            bail!("{}: unknown key {k:?}", path.display());
        }
        out.insert(k.to_string(), v.to_string());
    }
    Ok(out)
}

/// 비밀번호 칸이 필요하면 터미널에서 묻는다(`add`만).
fn prompt_missing(spec: &Value, secrets: &mut BTreeMap<String, String>) -> anyhow::Result<()> {
    let v3 = spec["protocol"] == "snmp" && spec["snmp_version"] != "v2c";
    let mut wanted = vec![("password", "read password (SNMP v2c: community): ")];
    if v3 {
        wanted.push(("priv_password", "read privacy (AES) password: "));
    }
    if spec["control"].is_object() {
        wanted.push(("control_password", "control password: "));
        if v3 {
            wanted.push(("control_priv_password", "control privacy (AES) password: "));
        }
    }
    for (key, prompt) in wanted {
        if !secrets.contains_key(key) {
            secrets.insert(key.into(), rpassword::prompt_password(prompt)?);
        }
    }
    Ok(())
}

/// 준 칸을 스펙(PUT·POST 몸 꼴 — 비밀번호 없이)에 겹쳐 쓴다.
fn apply(a: &PduArgs, spec: &mut Value, secrets: &BTreeMap<String, String>) {
    let o = spec.as_object_mut().expect("an object spec");
    for (key, value) in [
        ("address", &a.address),
        ("protocol", &a.protocol),
        ("vendor", &a.vendor),
        ("snmp_version", &a.snmp_version),
        ("auth", &a.auth),
        ("fingerprint", &a.fingerprint),
        ("rack_pdu", &a.rack_pdu),
    ] {
        if let Some(v) = value {
            o.insert(key.into(), json!(v));
        }
    }
    if let Some(v) = a.allow_legacy {
        o.insert("allow_legacy".into(), json!(v));
    }
    if let Some(v) = a.poll_secs {
        o.insert("poll_secs".into(), json!(v));
    }
    let read = o.entry("read").or_insert_with(|| json!({}));
    if let Some(u) = &a.user {
        read["user"] = json!(u);
    }
    for (from, to) in [("password", "password"), ("priv_password", "priv_password")] {
        if let Some(v) = secrets.get(from) {
            read[to] = json!(v);
        }
    }
    if a.no_control {
        o.remove("control");
    } else {
        if let Some(u) = &a.control_user {
            let c = o.entry("control").or_insert_with(|| json!({}));
            c["user"] = json!(u);
        }
        if let Some(c) = o.get_mut("control") {
            for (from, to) in [
                ("control_password", "password"),
                ("control_priv_password", "priv_password"),
            ] {
                if let Some(v) = secrets.get(from) {
                    c[to] = json!(v);
                }
            }
        }
    }
    // SNMP 전용·Redfish 전용 칸을 서로 넣지 않는다.
    if o.get("protocol").and_then(Value::as_str) == Some("snmp") {
        o.remove("fingerprint");
        o.remove("rack_pdu");
    } else {
        for k in ["vendor", "snmp_version", "auth", "allow_legacy"] {
            o.remove(k);
        }
    }
}

/// 보기(`has_password` …)를 PUT 스펙으로: 비밀번호 칸은 비운다(서버가 같은 곳이면 저장된 것을 쓴다).
fn spec_of_view(view: &Value) -> Value {
    let mut spec = view["spec"].clone();
    if let Some(o) = spec.as_object_mut() {
        o.remove("mapped");
        for key in ["read", "control"] {
            if let Some(c) = o.get_mut(key).and_then(Value::as_object_mut) {
                c.remove("has_password");
                c.remove("has_priv_password");
            }
        }
    }
    spec
}

const HEADERS: &[&str] = &[
    "NAME", "PROTOCOL", "ADDRESS", "VENDOR", "READ", "OUTLETS", "CONTROL", "ERROR",
];

fn row(p: &Value) -> Vec<String> {
    let read = match p["status"]["reachable"].as_bool() {
        Some(true) => "ok",
        Some(false) => "failed",
        None => "-",
    };
    let mut protocol = cell(&p["spec"]["protocol"]);
    if p["spec"]["snmp_version"] == "v2c" {
        protocol.push_str(" v2c");
    }
    vec![
        cell(&p["name"]),
        protocol,
        cell(&p["spec"]["address"]),
        p["status"]["vendor"]
            .as_str()
            .unwrap_or_else(|| p["spec"]["vendor"].as_str().unwrap_or("-"))
            .to_string(),
        read.into(),
        p["status"]["outlets"].as_u64().unwrap_or(0).to_string(),
        if p["spec"]["control"].is_object() {
            "on"
        } else {
            "off"
        }
        .into(),
        p["status"]["error"].as_str().unwrap_or("").to_string(),
    ]
}

fn watts(v: &Value) -> String {
    v.as_f64()
        .map_or_else(|| "-".into(), |w| format!("{w:.1} W"))
}

pub(crate) async fn pdu(
    client: &Client,
    cmd: PduCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let path = |p: &str| format!("/pdus/{}", seg(p));
    match cmd {
        PduCmd::List => {
            let list = client.get("/pdus").await?;
            crate::cli::print_list(out, json_out, &list, HEADERS, row)?;
        }
        PduCmd::Show { pdu } => {
            let p = client.get(&path(&pdu)).await?;
            if json_out {
                return Ok(print_json(out, &p)?);
            }
            table(out, HEADERS, &[row(&p)])?;
            let read = &p["spec"]["read"];
            writeln!(
                out,
                "read account: {} (password {})",
                cell(&read["user"]),
                if read["has_password"] == true {
                    "saved"
                } else {
                    "missing"
                }
            )?;
            if let Some(f) = p["spec"]["fingerprint"].as_str() {
                writeln!(out, "fingerprint: {f}")?;
            }
            if let Some(m) = p["status"]["model"].as_str() {
                writeln!(out, "model: {m}")?;
            }
            let mapped: Vec<String> = p["spec"]["mapped"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(node, outlets)| {
                    let o: Vec<String> =
                        outlets.as_array().into_iter().flatten().map(cell).collect();
                    format!("{node} ← {}", o.join("+"))
                })
                .collect();
            if !mapped.is_empty() {
                writeln!(out, "nodes: {}", mapped.join(" · "))?;
            }
        }
        PduCmd::Add(a) => {
            let mut secrets = match &a.secrets_file {
                Some(f) => read_secrets(f)?,
                None => BTreeMap::new(),
            };
            if a.address.is_none() || a.protocol.is_none() {
                bail!("pdu add needs --address and --protocol");
            }
            let mut spec = json!({});
            apply(&a, &mut spec, &BTreeMap::new());
            if spec["protocol"] == "redfish" && a.fingerprint.is_none() {
                let probe = client
                    .post(
                        "/pdus/probe",
                        &json!({ "address": a.address.clone().unwrap_or_default() }),
                    )
                    .await?;
                bail!(
                    "the PDU certificate fingerprint is {}; check it on the PDU and run again with --fingerprint {}",
                    cell(&probe["fingerprint"]),
                    cell(&probe["fingerprint"])
                );
            }
            if a.secrets_file.is_none() {
                prompt_missing(&spec, &mut secrets)?;
            }
            apply(&a, &mut spec, &secrets);
            let created = client
                .post("/pdus", &json!({ "name": a.name, "spec": spec }))
                .await?;
            if json_out {
                return Ok(print_json(out, &created)?);
            }
            writeln!(
                out,
                "pdu {} added; the leader reads it every {} s (check now with `pdu test {}`)",
                a.name,
                created["spec"]["poll_secs"].as_u64().unwrap_or(20),
                a.name
            )?;
            if created["spec"]["allow_legacy"] == true {
                writeln!(
                    out,
                    "warning: legacy SNMP (v2c community or SHA-1) is allowed; the security check warns until you move to SNMPv3 SHA-256"
                )?;
            }
        }
        PduCmd::Set(a) => {
            let secrets = match &a.secrets_file {
                Some(f) => read_secrets(f)?,
                None => BTreeMap::new(),
            };
            let view = client.get(&path(&a.name)).await?;
            let mut spec = spec_of_view(&view);
            apply(&a, &mut spec, &secrets);
            let mut r = client
                .request(Method::PUT, &path(&a.name))
                .json(&json!({ "labels": view["labels"].clone(), "spec": spec }));
            if let Some(revision) = view["revision"].as_u64() {
                r = r.header(reqwest::header::IF_MATCH, revision.to_string());
            }
            let updated = client.send(r).await?;
            if json_out {
                return Ok(print_json(out, &updated)?);
            }
            writeln!(out, "pdu {} saved", a.name)?;
        }
        PduCmd::Test { pdu } => {
            let r = client
                .post(&format!("{}/test", path(&pdu)), &json!({}))
                .await?;
            if json_out {
                return Ok(print_json(out, &r)?);
            }
            let mut head = format!(
                "pdu {pdu}: read from {} ({}",
                cell(&r["tested_from"]),
                cell(&r["vendor"])
            );
            if let Some(m) = r["model"].as_str() {
                head.push_str(&format!(", {m}"));
            }
            head.push(')');
            if r["inlet_w"].is_number() {
                head.push_str(&format!(", input {}", watts(&r["inlet_w"])));
            }
            writeln!(out, "{head}")?;
            if let Some(ok) = r["control_ok"].as_bool() {
                writeln!(
                    out,
                    "control account: {}",
                    if ok { "reads ok" } else { "failed to read" }
                )?;
            }
            let rows: Vec<Vec<String>> = r["outlets"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|o| {
                    vec![
                        cell(&o["id"]),
                        o["name"].as_str().unwrap_or("").to_string(),
                        watts(&o["watts"]),
                        o["energy_wh"]
                            .as_f64()
                            .map_or_else(|| "-".into(), |e| format!("{:.1} kWh", e / 1000.0)),
                        match o["on"].as_bool() {
                            Some(true) => "on",
                            Some(false) => "off",
                            None => "-",
                        }
                        .into(),
                    ]
                })
                .collect();
            table(out, &["OUTLET", "NAME", "POWER", "ENERGY", "STATE"], &rows)?;
        }
        PduCmd::Probe { address } => {
            let r = client
                .post("/pdus/probe", &json!({ "address": address }))
                .await?;
            if json_out {
                return Ok(print_json(out, &r)?);
            }
            writeln!(out, "fingerprint: {}", cell(&r["fingerprint"]))?;
        }
        PduCmd::Remove { pdu } => {
            client.delete(&path(&pdu)).await?;
            writeln!(out, "pdu {pdu} removed")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_api::fake_api;

    #[test]
    fn set_keeps_the_view_without_secrets() {
        let view = json!({ "spec": {
            "address": "10.0.0.5", "protocol": "snmp", "vendor": "apc", "snmp_version": "v3",
            "auth": "sha256", "allow_legacy": false, "poll_secs": 20,
            "read": { "user": "orbi", "has_password": true, "has_priv_password": true },
            "mapped": { "svc01": ["1"] }
        }});
        let mut spec = spec_of_view(&view);
        let args = PduArgs {
            name: "rack1-a".into(),
            poll_secs: Some(30),
            control_user: Some("orbi-rw".into()),
            ..Default::default()
        };
        let secrets = BTreeMap::from([
            ("control_password".to_string(), "cp".to_string()),
            ("control_priv_password".to_string(), "cpp".to_string()),
        ]);
        apply(&args, &mut spec, &secrets);
        assert_eq!(
            spec,
            json!({
                "address": "10.0.0.5", "protocol": "snmp", "vendor": "apc", "snmp_version": "v3",
                "auth": "sha256", "allow_legacy": false, "poll_secs": 30,
                "read": { "user": "orbi" },
                "control": { "user": "orbi-rw", "password": "cp", "priv_password": "cpp" }
            })
        );
    }

    #[test]
    fn reads_secret_files() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("s");
        std::fs::write(&f, "# pdu\npassword=a=b\npriv_password=cd\n").unwrap();
        let s = read_secrets(&f).unwrap();
        assert_eq!(s["password"], "a=b");
        assert_eq!(s["priv_password"], "cd");
        std::fs::write(&f, "token=x\n").unwrap();
        assert!(read_secrets(&f).is_err());
    }

    #[tokio::test]
    async fn add_and_test_print_outlets() {
        let (client, seen) = fake_api(|method, path| match (method, path) {
            ("POST", "/api/v1/pdus") => (
                201,
                json!({ "name": "rack1-a", "spec": { "poll_secs": 20 } }),
            ),
            ("POST", "/api/v1/pdus/rack1-a/test") => (
                200,
                json!({ "tested_from": "svc01", "vendor": "apc", "inlet_w": 420.0, "outlets": [
                    { "id": "1", "name": "svc01-a", "watts": 120.0, "energy_wh": 100000.0, "on": true }
                ]}),
            ),
            _ => (404, json!({ "code": "not_found", "message": path })),
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("s");
        std::fs::write(&f, "password=authpass1\npriv_password=privpass1\n").unwrap();
        let args = PduArgs {
            name: "rack1-a".into(),
            address: Some("10.0.0.5".into()),
            protocol: Some("snmp".into()),
            user: Some("orbi".into()),
            secrets_file: Some(f),
            ..Default::default()
        };
        let mut out = Vec::new();
        pdu(&client, PduCmd::Add(Box::new(args)), false, &mut out)
            .await
            .unwrap();
        assert_eq!(
            seen.lock().unwrap()[0].body,
            json!({ "name": "rack1-a", "spec": {
                "address": "10.0.0.5", "protocol": "snmp",
                "read": { "user": "orbi", "password": "authpass1", "priv_password": "privpass1" }
            }})
        );
        let mut out = Vec::new();
        pdu(
            &client,
            PduCmd::Test {
                pdu: "rack1-a".into(),
            },
            false,
            &mut out,
        )
        .await
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("read from svc01 (apc), input 420.0 W"),
            "{text}"
        );
        assert!(
            text.contains("120.0 W") && text.contains("100.0 kWh"),
            "{text}"
        );
    }
}
