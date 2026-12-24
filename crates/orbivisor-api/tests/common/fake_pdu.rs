//! 프로세스 안의 가짜 스마트 PDU(계획 123): SNMPv3 authPriv(USM — HMAC-SHA-2·AES-128-CFB) 에이전트와 HTTPS Redfish 랙 PDU.
//! SNMP 에이전트는 API의 BER·USM 함수를 써서 답하고(같은 코드로 짜고 푸는 것만 보는 게 아니라 엔진 찾기·키 지역화·
//! 보고·서명 확인 흐름을 본다), 받은 SET을 적는다. 실제 net-snmp와의 상호 운용은 랩(snmpd)에서 본다.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::serve::ListenerExt;
use orbivisor_api::pdu::snmp::{
    self, Oid, Pdu, UsmParams, Value, aes_cfb, aes_iv, auth_len, decode_scoped, decode_v3,
    encode_scoped, encode_v3, localize, oid, password_to_key, sign, verify,
};
use orbivisor_types::pdu::SnmpAuthProtocol;
use serde_json::{Value as Json, json};
use tokio::net::UdpSocket;

pub const ENGINE: &[u8] = b"\x80\x00\x1f\x88\x80fakepdu01";
pub const BOOTS: i64 = 7;

/// SNMP 에이전트
#[derive(Clone)]
pub struct SnmpAgent {
    pub port: u16,
    pub values: Arc<Mutex<BTreeMap<Oid, Value>>>,
    pub sets: Arc<Mutex<Vec<(Oid, Value)>>>,
    /// 받은 메시지 수
    pub requests: Arc<Mutex<usize>>,
}

struct Keys {
    user: Vec<u8>,
    auth: SnmpAuthProtocol,
    auth_key: Vec<u8>,
    priv_key: Vec<u8>,
}

impl SnmpAgent {
    /// `user`·두 비밀번호(SHA-256·AES)만 받는다.
    pub async fn start(user: &str, auth_password: &str, priv_password: &str) -> SnmpAgent {
        let auth = SnmpAuthProtocol::Sha256;
        let keys = Arc::new(Keys {
            user: user.as_bytes().to_vec(),
            auth,
            auth_key: localize(
                auth,
                &password_to_key(auth, auth_password.as_bytes()),
                ENGINE,
            ),
            priv_key: localize(
                auth,
                &password_to_key(auth, priv_password.as_bytes()),
                ENGINE,
            ),
        });
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let agent = SnmpAgent {
            port: socket.local_addr().unwrap().port(),
            values: Arc::default(),
            sets: Arc::default(),
            requests: Arc::default(),
        };
        let a = agent.clone();
        tokio::spawn(async move {
            let mut buf = vec![0u8; 65_536];
            loop {
                let Ok((n, from)) = socket.recv_from(&mut buf).await else {
                    return;
                };
                *a.requests.lock().unwrap() += 1;
                if let Some(reply) = a.answer(&keys, &buf[..n]) {
                    let _ = socket.send_to(&reply, from).await;
                }
            }
        });
        agent
    }

    pub fn set(&self, o: &str, v: Value) {
        self.values.lock().unwrap().insert(oid(o), v);
    }

    fn report(&self, msg_id: i32, usm: UsmParams, which: u32, keys: Option<&Keys>) -> Vec<u8> {
        let pdu = Pdu {
            kind: snmp::REPORT,
            request_id: 0,
            error_status: 0,
            error_index: 0,
            varbinds: vec![(
                oid(&format!("1.3.6.1.6.3.15.1.1.{which}.0")),
                Value::Counter32(1),
            )],
        };
        let scoped = encode_scoped(ENGINE, &pdu);
        match keys {
            // 인증한 보고(시간 창 밖)
            Some(k) => {
                let usm = UsmParams {
                    auth: vec![0; auth_len(k.auth)],
                    privacy: Vec::new(),
                    ..usm
                };
                let mut m = encode_v3(msg_id, 0x01, &usm, &scoped, false);
                let at = decode_v3(&m).unwrap().auth_at;
                sign(&mut m, at, k.auth, &k.auth_key);
                m
            }
            None => encode_v3(msg_id, 0, &usm, &scoped, false),
        }
    }

    fn answer(&self, keys: &Keys, buf: &[u8]) -> Option<Vec<u8>> {
        let m = decode_v3(buf).ok()?;
        let base = UsmParams {
            engine_id: ENGINE.to_vec(),
            boots: BOOTS,
            time: 1000,
            user: m.usm.user.clone(),
            auth: Vec::new(),
            privacy: Vec::new(),
        };
        if m.usm.engine_id.is_empty() {
            return Some(self.report(m.msg_id, base, 4, None));
        }
        if m.usm.user != keys.user {
            return Some(self.report(m.msg_id, base, 3, None));
        }
        if m.flags & 0x03 != 0x03 {
            return Some(self.report(m.msg_id, base, 1, None));
        }
        if !verify(buf, m.auth_at, keys.auth, &keys.auth_key) {
            return Some(self.report(m.msg_id, base, 5, None));
        }
        if m.usm.boots != BOOTS || (m.usm.time - 1000).abs() > 150 {
            return Some(self.report(m.msg_id, base, 2, Some(keys)));
        }
        let salt: [u8; 8] = m.usm.privacy.as_slice().try_into().ok()?;
        let plain = aes_cfb(
            &keys.priv_key,
            aes_iv(m.usm.boots, m.usm.time, &salt),
            m.data,
            false,
        );
        let (_, req) = decode_scoped(&plain).ok()?;
        let reply = self.handle(req);
        let salt = [3u8, 1, 4, 1, 5, 9, 2, 6];
        let scoped = encode_scoped(ENGINE, &reply);
        let enc = aes_cfb(&keys.priv_key, aes_iv(BOOTS, 1000, &salt), &scoped, true);
        let usm = UsmParams {
            auth: vec![0; auth_len(keys.auth)],
            privacy: salt.to_vec(),
            ..base
        };
        let mut out = encode_v3(m.msg_id, 0x03, &usm, &enc, true);
        let at = decode_v3(&out).unwrap().auth_at;
        sign(&mut out, at, keys.auth, &keys.auth_key);
        Some(out)
    }

    fn handle(&self, req: Pdu) -> Pdu {
        let mut values = self.values.lock().unwrap();
        let next = |values: &BTreeMap<Oid, Value>, after: &Oid| {
            values
                .range::<Oid, _>((std::ops::Bound::Excluded(after), std::ops::Bound::Unbounded))
                .next()
                .map(|(o, v)| (o.clone(), v.clone()))
        };
        let varbinds = match req.kind {
            snmp::GET => req
                .varbinds
                .iter()
                .map(|(o, _)| {
                    (
                        o.clone(),
                        values.get(o).cloned().unwrap_or(Value::NoSuchObject),
                    )
                })
                .collect(),
            snmp::GET_BULK => {
                let reps = usize::try_from(req.error_index).unwrap_or(1);
                let mut cursors: Vec<Oid> = req.varbinds.iter().map(|(o, _)| o.clone()).collect();
                let mut out = Vec::new();
                for _ in 0..reps {
                    for c in &mut cursors {
                        match next(&values, c) {
                            Some((o, v)) => {
                                *c = o.clone();
                                out.push((o, v));
                            }
                            None => out.push((c.clone(), Value::EndOfMibView)),
                        }
                    }
                }
                out
            }
            snmp::SET => {
                for (o, v) in &req.varbinds {
                    self.sets.lock().unwrap().push((o.clone(), v.clone()));
                    values.insert(o.clone(), v.clone());
                }
                req.varbinds.clone()
            }
            _ => Vec::new(),
        };
        Pdu {
            kind: snmp::RESPONSE,
            request_id: req.request_id,
            error_status: 0,
            error_index: 0,
            varbinds,
        }
    }
}

/// APC rPDU2 콘센트 표를 채운다: 콘센트 `n` → (W, 0.1 kWh, 켜짐). 제어 표의 행은 콘센트 번호 + 100이다.
pub fn fill_apc(agent: &SnmpAgent, outlets: &[(u32, i64, i64, bool)]) {
    agent.set(
        "1.3.6.1.2.1.1.1.0",
        Value::Str(b"APC Web/SNMP Management Card (AP8858)".to_vec()),
    );
    agent.set(
        "1.3.6.1.2.1.1.2.0",
        Value::Oid(oid("1.3.6.1.4.1.318.1.3.4.6")),
    );
    for (n, w, e, on) in outlets {
        let m = "1.3.6.1.4.1.318.1.1.26.9.4.3.1";
        agent.set(
            &format!("{m}.3.{n}"),
            Value::Str(format!("outlet {n}").into_bytes()),
        );
        agent.set(&format!("{m}.4.{n}"), Value::Int(i64::from(*n)));
        agent.set(&format!("{m}.7.{n}"), Value::Int(*w));
        agent.set(&format!("{m}.11.{n}"), Value::Int(*e));
        let row = n + 100;
        let s = "1.3.6.1.4.1.318.1.1.26.9.2.3.1";
        agent.set(&format!("{s}.4.{row}"), Value::Int(i64::from(*n)));
        agent.set(&format!("{s}.5.{row}"), Value::Int(if *on { 2 } else { 1 }));
        let c = "1.3.6.1.4.1.318.1.1.26.9.2.4.1";
        agent.set(&format!("{c}.4.{row}"), Value::Int(i64::from(*n)));
        agent.set(&format!("{c}.5.{row}"), Value::Int(2));
    }
    agent.set("1.3.6.1.4.1.318.1.1.26.4.3.1.5.1", Value::Int(42));
}

/// 콘센트 id → (W, kWh, 켜짐)
pub type RedfishOutlets = BTreeMap<String, (f64, f64, bool)>;

/// 가짜 Redfish 랙 PDU
#[derive(Clone, Default)]
pub struct RedfishPdu {
    pub outlets: Arc<Mutex<RedfishOutlets>>,
    /// 받은 PowerControl (콘센트, 본문)
    pub actions: Arc<Mutex<Vec<(String, Json)>>>,
    /// 받은 Authorization
    pub auth_ok: Arc<Mutex<usize>>,
    /// 콘센트가 켜짐 상태(`PowerState`)를 알리지 않는다
    pub hide_state: Arc<Mutex<bool>>,
    /// PowerControl을 받고 이만큼 기다렸다가 한다
    pub delay: Arc<Mutex<std::time::Duration>>,
}

fn authorized(headers: &axum::http::HeaderMap) -> bool {
    use base64::Engine;
    let want = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode("pdu-ro:secret-ro")
    );
    let want_rw = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode("pdu-rw:secret-rw")
    );
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == want || v == want_rw)
}

impl RedfishPdu {
    /// HTTPS(`https://127.0.0.1:포트`)로 띄운다. 인증서는 `cluster`의 CA가 서명한 것(지문 고정만 본다).
    pub async fn start(env: &super::Env) -> (RedfishPdu, String, tokio::task::JoinHandle<()>) {
        use axum::extract::{Path, State};
        use axum::http::{HeaderMap, StatusCode};
        use axum::routing::{get, post};

        let pdu = RedfishPdu::default();
        let app = axum::Router::new()
            .route(
                "/redfish/v1/PowerEquipment/RackPDUs",
                get(|h: HeaderMap| async move {
                    if !authorized(&h) {
                        return unauthorized();
                    }
                    (
                        StatusCode::OK,
                        axum::Json(json!({ "Members": [
                            { "@odata.id": "/redfish/v1/PowerEquipment/RackPDUs/1" }
                        ]})),
                    )
                }),
            )
            .route(
                "/redfish/v1/PowerEquipment/RackPDUs/1",
                get(|h: HeaderMap| async move {
                    if !authorized(&h) {
                        return unauthorized();
                    }
                    (
                        StatusCode::OK,
                        axum::Json(json!({ "Id": "1", "Model": "FakeRack 3000" })),
                    )
                }),
            )
            .route(
                "/redfish/v1/PowerEquipment/RackPDUs/1/Outlets",
                get(|State(p): State<RedfishPdu>, h: HeaderMap| async move {
                    if !authorized(&h) {
                        return unauthorized();
                    }
                    let hide = *p.hide_state.lock().unwrap();
                    let mut members: Vec<Json> = p
                        .outlets
                        .lock()
                        .unwrap()
                        .iter()
                        .map(|(id, (w, e, on))| outlet_json(id, *w, *e, *on))
                        .collect();
                    if hide {
                        for m in &mut members {
                            m.as_object_mut().unwrap().remove("PowerState");
                        }
                    }
                    (StatusCode::OK, axum::Json(json!({ "Members": members })))
                }),
            )
            .route(
                "/redfish/v1/PowerEquipment/RackPDUs/1/Outlets/{id}",
                get(
                    |State(p): State<RedfishPdu>, Path(id): Path<String>, h: HeaderMap| async move {
                        if !authorized(&h) {
                            return unauthorized();
                        }
                        match p.outlets.lock().unwrap().get(&id) {
                            Some((w, e, on)) => {
                                (StatusCode::OK, axum::Json(outlet_json(&id, *w, *e, *on)))
                            }
                            None => (StatusCode::NOT_FOUND, axum::Json(json!({}))),
                        }
                    },
                ),
            )
            .route(
                "/redfish/v1/PowerEquipment/RackPDUs/1/Outlets/{id}/Actions/Outlet.PowerControl",
                post(
                    |State(p): State<RedfishPdu>,
                     Path(id): Path<String>,
                     h: HeaderMap,
                     axum::Json(body): axum::Json<Json>| async move {
                        if !authorized(&h) {
                            return unauthorized();
                        }
                        let delay = *p.delay.lock().unwrap();
                        tokio::time::sleep(delay).await;
                        let on = body["PowerState"] == "On";
                        if let Some(o) = p.outlets.lock().unwrap().get_mut(&id) {
                            o.2 = on;
                            if !on {
                                o.0 = 0.0;
                            }
                        }
                        p.actions.lock().unwrap().push((id, body));
                        (StatusCode::NO_CONTENT, axum::Json(json!({})))
                    },
                ),
            )
            .with_state(pdu.clone());
        let ca = {
            let info = env
                .cluster
                .list::<orbivisor_types::cluster::ClusterSpec>()
                .unwrap()
                .1
                .remove(0);
            orbivisor_peer::pki::ClusterCa {
                cert_pem: info.spec.ca_cert_pem,
                key_pem: info.spec.ca_key_pem,
            }
        };
        let (key_pem, csr) = orbivisor_peer::pki::node_key_and_csr().unwrap();
        let tls = orbivisor_peer::pki::NodeTls {
            cert_pem: ca.sign_node(&csr, env.node, &["pdu-x".into()]).unwrap(),
            ca_pem: ca.cert_pem,
            key_pem,
        };
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = tcp.local_addr().unwrap().to_string();
        let config = orbivisor_peer::tls::api_server_config(&tls).unwrap();
        let listener = orbivisor_peer::tls::TlsListener::new(tcp, config)
            .unwrap()
            .tap_io(|_| {});
        let task = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await;
        });
        (pdu, address, task)
    }
}

fn unauthorized() -> (axum::http::StatusCode, axum::Json<Json>) {
    (axum::http::StatusCode::UNAUTHORIZED, axum::Json(json!({})))
}

fn outlet_json(id: &str, w: f64, e: f64, on: bool) -> Json {
    json!({
        "Id": id, "Name": format!("Outlet {id}"),
        "PowerState": if on { "On" } else { "Off" },
        "PowerWatts": { "Reading": w },
        "EnergykWh": { "Reading": e }
    })
}
