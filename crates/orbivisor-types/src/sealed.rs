//! 저장된 비밀 잠그기(계획 172): 클러스터 상태에 두는 비밀 칸을 상태 밖의 키([`Kek`] — 노드의 키 고리)로 AES-256-GCM
//! 잠근다. 값은 같은 자리의 글자 `oplsec1:<키 id>:<base64(nonce‖암호문‖태그)>`이고, 붙는 자료에 종류·리소스 id·칸
//! 경로가 들어가 다른 리소스나 칸으로 옮겨 붙이면 풀리지 않는다.

use std::collections::BTreeSet;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::aead;
use serde_json::Value;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::disk_key::{Kek, KekLookup};
use crate::resource::Kind;

const PREFIX: &str = "oplsec1:";
const AAD_PREFIX: &[u8] = b"orbivisor-secret v1";
const NONCE_BYTES: usize = 12;

/// 비밀 칸이 있는 곳
enum Field {
    /// spec 안 어느 깊이든 이 이름의 칸
    Key(&'static str),
    /// `{spec, status}`의 JSON 포인터
    At(&'static str),
    /// 이 자리 맵의 값마다
    Values(&'static str),
}

use Field::{At, Key, Values};

/// 종류별로 잠그는 칸. 해시, 이미 감싼 디스크 키, 잠근 CA 키는 넣지 않는다. VM의 cloud-init `user_data`도 뺐다(설계 §4).
/// 새 비밀 칸을 더하면 여기와 `history::secret_paths`에 함께 넣는다.
fn fields(kind: Kind) -> &'static [Field] {
    match kind {
        Kind::Realm => &[Key("bind_password"), Key("client_secret")],
        Kind::NodeFence | Kind::NodeHardware | Kind::VmwareSource => &[Key("password")],
        Kind::Pdu => &[Key("password"), Key("priv_password")],
        Kind::Remote => &[At("/spec/token")],
        // 웹훅은 URL 자체가 비밀이다(Slack 따위).
        Kind::NotificationTarget => &[
            Key("password"),
            Key("token"),
            Values("/spec/target/headers"),
            At("/spec/target/url"),
        ],
        Kind::BackupStore => &[
            At("/spec/encryption/key"),
            At("/spec/backend/s3/secret_access_key"),
        ],
        Kind::StateBackup => &[At("/spec/key")],
        Kind::StoragePool => &[
            At("/spec/backend/iscsi/chap/secret"),
            At("/spec/backend/iscsi/chap/mutual/secret"),
            At("/spec/backend/nvme/auth/key"),
            At("/spec/backend/nvme/auth/mutual/key"),
        ],
        Kind::AiAssistant => &[At("/spec/api_key"), Values("/spec/mcp_secrets")],
        Kind::KeyProvider => &[At("/spec/kind/kmip/client_key")],
        Kind::AcmeAccount => &[At("/spec/key"), At("/spec/eab/hmac_key")],
        Kind::AcmeDns => &[
            Key("api_token"),
            Key("secret_access_key"),
            Key("secret"),
            Key("api_key"),
        ],
        Kind::Certificate => &[At("/status/shared_key")],
        Kind::TlsCertificate => &[At("/spec/key_pem")],
        Kind::TwoFactor => &[At("/spec/totp/secret")],
        Kind::Cluster => &[At("/spec/shared_key"), At("/spec/ovn_ca/key_pem")],
        // BGP 이웃의 TCP MD5 비밀번호(계획 184·185)
        Kind::Router | Kind::NetworkZone => &[Key("password")],
        Kind::Ceph => &[
            At("/spec/keys/mon"),
            At("/spec/keys/admin"),
            At("/spec/keys/bootstrap_osd"),
            At("/spec/keys/client"),
            At("/spec/keys/client_next"),
            At("/spec/keys/fs/next"),
            // `fs`와 `client_old`·`fs.old`의 칸마다
            Key("key"),
        ],
        // 잠글 비밀이 없는 종류. 새 종류를 더하면 여기서 컴파일이 멈춘다: 비밀 칸이 있는지 보고 고른다.
        Kind::Vm
        | Kind::Volume
        | Kind::Node
        | Kind::Task
        | Kind::User
        | Kind::ApiToken
        | Kind::JoinToken
        | Kind::Network
        | Kind::Snapshot
        | Kind::SecurityGroup
        | Kind::Backup
        | Kind::BackupJob
        | Kind::VmImport
        | Kind::Settings
        | Kind::Session
        | Kind::VipHolder
        | Kind::HaGroup
        | Kind::PlacementRule
        | Kind::HaCheck
        | Kind::AlertRule
        | Kind::Folder
        | Kind::Grant
        | Kind::AccessRole
        | Kind::Group
        | Kind::CpuCatalog
        | Kind::Sdn
        | Kind::FloatingIp
        | Kind::LoadBalancer
        | Kind::NetworkMigration
        | Kind::VmwareMigration
        | Kind::VmwareVm
        | Kind::VmExport
        | Kind::ApplySet
        | Kind::RecoveryPlan
        | Kind::DrRun
        | Kind::VmReplica
        | Kind::RecoveryProof
        | Kind::RecoveryReport
        | Kind::RansomwarePolicy
        | Kind::RansomwareIncident
        | Kind::RemediationPolicy
        | Kind::Remediation
        | Kind::VolumeSnapshot
        | Kind::FlowWatch
        | Kind::PortMirror
        | Kind::FlowSuggestion
        | Kind::NodePower
        | Kind::GpuPool
        | Kind::NodeGroup
        | Kind::NodeTrust
        | Kind::RecoveryCheck
        | Kind::AlertSilence
        | Kind::ClusterUpgrade
        | Kind::Advisories
        | Kind::UpdateBundle
        | Kind::UserPrefs
        | Kind::CaRequest
        | Kind::ScimGroup
        | Kind::SharedFolder
        // 비밀 키는 만들 때 한 번 보이고 저장하지 않는다.
        | Kind::S3Bucket => &[],
    }
}

/// 이 종류에 잠그는 칸이 있는지
pub fn has_secrets(kind: Kind) -> bool {
    !fields(kind).is_empty()
}

/// 이 종류의 비밀이 status에 있는지(나머지는 spec에 있다)
pub fn in_status(kind: Kind) -> bool {
    kind == Kind::Certificate
}

/// 값이 잠근 꼴인지(풀리는지는 모른다)
pub fn is_sealed(value: &str) -> bool {
    parse(value).is_some()
}

/// 비밀 칸들을 `key`로 잠근다. `stored`(지금 저장된 spec·status)의 같은 칸이 같은 키로 잠근 같은 값이면 그 암호문을 그대로
/// 쓴다 — 설정 이력이 앞뒤 값을 견주어 "바뀜"을 정한다. 빈 글자는 그대로 둔다. 받은 값은 늘 평문으로 본다.
pub fn seal(
    kind: Kind,
    id: Uuid,
    spec: &mut Value,
    status: &mut Value,
    key: &Kek,
    stored: Option<(&Value, &Value)>,
) {
    let key_id = key.id();
    for path in paths(kind, spec, status) {
        let Some(slot) = at_mut(spec, status, &path) else {
            continue;
        };
        let Some(plain) = slot.as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let aad = aad(kind, id, &path);
        let kept = stored
            .and_then(|(spec, status)| at(spec, status, &path)?.as_str())
            .filter(|s| {
                parse(s).is_some_and(|(k, sealed)| {
                    k == key_id && open_bytes(key, &aad, sealed).is_some_and(|p| *p == plain)
                })
            });
        let sealed = match kept {
            Some(same) => same.to_string(),
            None => seal_text(key, &key_id, &aad, plain),
        };
        *slot = Value::String(sealed);
    }
}

/// 잠근 칸들을 푼다. 키가 없거나 풀리지 않는 칸은 빈 글자로 바꾸고 거짓을 돌려준다. 잠그지 않은 값은 그대로 둔다.
pub fn open(
    kind: Kind,
    id: Uuid,
    spec: &mut Value,
    status: &mut Value,
    keys: &dyn KekLookup,
) -> bool {
    let mut all = true;
    for path in paths(kind, spec, status) {
        let Some(slot) = at_mut(spec, status, &path) else {
            continue;
        };
        let Some((key_id, sealed)) = slot.as_str().and_then(parse) else {
            continue;
        };
        let plain = keys
            .kek(key_id)
            .and_then(|key| open_bytes(&key, &aad(kind, id, &path), sealed));
        all &= plain.is_some();
        *slot = Value::String(plain.map(|p| p.to_string()).unwrap_or_default());
    }
    all
}

/// 비밀 칸들이 쓰는 키 id. 평문으로 남은 비밀이 있으면 빈 글자가 든다.
pub fn keys_used(kind: Kind, spec: &Value, status: &Value) -> BTreeSet<String> {
    paths(kind, spec, status)
        .iter()
        .filter_map(|p| at(spec, status, p)?.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| parse(s).map_or("", |(id, _)| id).to_string())
        .collect()
}

/// 값이 있는 비밀 칸의 자리(`/spec/…`·`/status/…`). 값은 담지 않는다.
pub fn stored(kind: Kind, spec: &Value, status: &Value) -> Vec<String> {
    paths(kind, spec, status)
        .into_iter()
        .filter(|p| at(spec, status, p).and_then(Value::as_str) != Some(""))
        .collect()
}

/// `stored`에 값이 있는 비밀 칸이 새 값에서 빈 글자가 되는지: 키 없이 읽은 값을 되쓰는 것이다. 칸을 없애는 것은 아니다.
pub fn blanks(kind: Kind, spec: &Value, status: &Value, stored: (&Value, &Value)) -> bool {
    self::stored(kind, stored.0, stored.1)
        .iter()
        .any(|p| at(spec, status, p).and_then(Value::as_str) == Some(""))
}

/// `oplsec1:<키 id>:<base64>`를 키 id와 바이트로
fn parse(value: &str) -> Option<(&str, Vec<u8>)> {
    let (key_id, sealed) = value.strip_prefix(PREFIX)?.split_once(':')?;
    let sealed = STANDARD.decode(sealed).ok()?;
    (key_id.starts_with("kek-") && sealed.len() > NONCE_BYTES + aead::AES_256_GCM.tag_len())
        .then_some((key_id, sealed))
}

fn seal_text(key: &Kek, key_id: &str, aad: &[u8], plain: &str) -> String {
    let mut nonce = [0u8; NONCE_BYTES];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce)
        .expect("system random source");
    let mut buf = Zeroizing::new(plain.as_bytes().to_vec());
    let tag = key
        .aead()
        .seal_in_place_separate_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(aad),
            &mut buf,
        )
        .expect("AES-GCM seal");
    let sealed = [&nonce[..], &buf[..], tag.as_ref()].concat();
    format!("{PREFIX}{key_id}:{}", STANDARD.encode(sealed))
}

fn open_bytes(key: &Kek, aad: &[u8], sealed: Vec<u8>) -> Option<Zeroizing<String>> {
    let (nonce, body) = sealed.split_at_checked(NONCE_BYTES)?;
    let mut buf = Zeroizing::new(body.to_vec());
    let plain = key
        .aead()
        .open_in_place(
            aead::Nonce::try_assume_unique_for_key(nonce).ok()?,
            aead::Aad::from(aad),
            &mut buf,
        )
        .ok()?;
    std::str::from_utf8(plain)
        .ok()
        .map(|s| Zeroizing::new(s.to_string()))
}

fn aad(kind: Kind, id: Uuid, path: &str) -> Vec<u8> {
    let mut out = AAD_PREFIX.to_vec();
    for part in [kind.as_str().as_bytes(), id.as_bytes(), path.as_bytes()] {
        out.extend((part.len() as u32).to_be_bytes());
        out.extend(part);
    }
    out
}

/// 이 값에 있는 비밀 칸들의 포인터(`/spec/…`·`/status/…`)
fn paths(kind: Kind, spec: &Value, status: &Value) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for field in fields(kind) {
        match field {
            Key(name) => find(spec, "/spec", name, &mut out),
            At(path) => {
                out.insert(path.to_string());
            }
            Values(path) => {
                if let Some(map) = at(spec, status, path).and_then(Value::as_object) {
                    out.extend(map.keys().map(|k| format!("{path}/{}", escape(k))));
                }
            }
        }
    }
    out.retain(|p| at(spec, status, p).is_some_and(Value::is_string));
    out
}

fn find(value: &Value, path: &str, name: &str, out: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let path = format!("{path}/{}", escape(k));
                if k == name && v.is_string() {
                    out.insert(path);
                } else {
                    find(v, &path, name, out);
                }
            }
        }
        Value::Array(items) => {
            for (i, v) in items.iter().enumerate() {
                find(v, &format!("{path}/{i}"), name, out);
            }
        }
        _ => {}
    }
}

fn escape(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

fn at<'a>(spec: &'a Value, status: &'a Value, path: &str) -> Option<&'a Value> {
    match path.strip_prefix("/spec") {
        Some(rest) => spec.pointer(rest),
        None => status.pointer(path.strip_prefix("/status")?),
    }
}

fn at_mut<'a>(spec: &'a mut Value, status: &'a mut Value, path: &str) -> Option<&'a mut Value> {
    match path.strip_prefix("/spec") {
        Some(rest) => spec.pointer_mut(rest),
        None => status.pointer_mut(path.strip_prefix("/status")?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Ring(Vec<Kek>);

    impl KekLookup for Ring {
        fn kek(&self, id: &str) -> Option<Kek> {
            self.0.iter().find(|k| k.id() == id).cloned()
        }
    }

    /// 종류마다 비밀 칸에 `MARK…`를 넣은 spec·status
    fn samples() -> Vec<(Kind, Value, Value)> {
        let spec = |kind, spec| (kind, spec, json!({}));
        vec![
            spec(
                Kind::Realm,
                json!({ "backend": { "kind": "ldap", "url": "ldap://d", "bind_password": "MARK" } }),
            ),
            spec(
                Kind::Realm,
                json!({ "backend": { "kind": "oidc", "client_secret": "MARK" } }),
            ),
            spec(
                Kind::NodeFence,
                json!({ "method": { "kind": "ipmi", "user": "u", "password": "MARK" } }),
            ),
            spec(
                Kind::NodeHardware,
                json!({ "bmc": { "user": "u", "password": "MARK" } }),
            ),
            spec(
                Kind::VmwareSource,
                json!({ "host": "h", "password": "MARK" }),
            ),
            spec(
                Kind::Pdu,
                json!({ "read": { "password": "MARK1", "priv_password": "MARK2" }, "write": { "password": "MARK3" } }),
            ),
            spec(Kind::Remote, json!({ "url": "https://r", "token": "MARK" })),
            spec(
                Kind::Router,
                json!({ "bgp": { "asn": 65010, "neighbors": [
                    { "address": "172.24.4.1", "asn": 65000, "password": "MARK1" },
                    { "address": "172.24.4.2", "asn": 65000, "password": "MARK2" }] } }),
            ),
            spec(
                Kind::NetworkZone,
                json!({ "backing": { "kind": "evpn" }, "evpn": { "asn": 65010, "neighbors": [
                    { "address": "10.0.0.3", "asn": 65000, "password": "MARK" }], "vteps": ["10.0.0.3"] } }),
            ),
            spec(
                Kind::NotificationTarget,
                json!({ "target": { "kind": "webhook", "url": "https://h/MARK1",
                "headers": { "a/b~c": "MARK2", "token": "MARK3" }, "token": "MARK4" } }),
            ),
            spec(
                Kind::NotificationTarget,
                json!({ "target": { "kind": "smtp", "host": "mx", "password": "MARK" } }),
            ),
            spec(
                Kind::BackupStore,
                json!({ "backend": { "s3": { "bucket": "b", "secret_access_key": "MARK1" } },
                "encryption": { "key": "MARK2" } }),
            ),
            spec(Kind::StateBackup, json!({ "keep": 3, "key": "MARK" })),
            spec(
                Kind::StoragePool,
                json!({ "backend": { "kind": "iscsi", "iscsi": { "chap":
                { "user": "u", "secret": "MARK1", "mutual": { "user": "m", "secret": "MARK2" } } } } }),
            ),
            spec(
                Kind::AiAssistant,
                json!({ "api_key": "MARK1", "mcp_secrets": { "one": "MARK2" } }),
            ),
            spec(
                Kind::KeyProvider,
                json!({ "kind": { "kmip": { "client_key": "MARK" } }, "kek_id": "k" }),
            ),
            spec(
                Kind::AcmeAccount,
                json!({ "key": "MARK1", "eab": { "kid": "k", "hmac_key": "MARK2" } }),
            ),
            spec(
                Kind::AcmeDns,
                json!({ "provider": { "kind": "cloudflare", "api_token": "MARK" } }),
            ),
            spec(
                Kind::AcmeDns,
                json!({ "provider": { "kind": "route53", "secret_access_key": "MARK" } }),
            ),
            spec(
                Kind::AcmeDns,
                json!({ "provider": { "kind": "rfc2136", "secret": "MARK" } }),
            ),
            spec(
                Kind::AcmeDns,
                json!({ "provider": { "kind": "power_dns", "api_key": "MARK" } }),
            ),
            (
                Kind::Certificate,
                json!({ "names": ["a.b"] }),
                json!({ "shared_key": "MARK", "failures": 1 }),
            ),
            spec(
                Kind::TlsCertificate,
                json!({ "chain_pem": "C", "key_pem": "MARK" }),
            ),
            spec(
                Kind::TwoFactor,
                json!({ "totp": { "secret": "MARK", "confirmed": true } }),
            ),
            spec(
                Kind::Ceph,
                json!({ "fsid": "f", "keys": { "mon": "MARK1", "admin": "MARK2", "bootstrap_osd": "MARK3",
                "client": "MARK4", "client_next": "MARK5",
                "client_old": [{ "generation": 0, "key": "MARK6", "retired_at": 1 }],
                "fs": { "key": "MARK7", "next": "MARK8",
                "old": [{ "generation": 0, "key": "MARK9", "retired_at": 1 }] } } }),
            ),
            spec(
                Kind::Cluster,
                json!({ "ca_cert_pem": "C", "shared_key": "MARK1",
                "ovn_ca": { "cert_pem": "C", "key_pem": "MARK2" } }),
            ),
        ]
    }

    #[test]
    fn every_secret_is_sealed_and_opens_again() {
        let key = Kek::generate();
        let id = Uuid::from_u128(7);
        for (kind, spec, status) in samples() {
            assert!(has_secrets(kind));
            assert_eq!(in_status(kind), status.to_string().contains("MARK"));
            assert_eq!(
                keys_used(kind, &spec, &status),
                BTreeSet::from([String::new()])
            );
            let (mut s, mut t) = (spec.clone(), status.clone());
            seal(kind, id, &mut s, &mut t, &key, None);
            assert!(!format!("{s}{t}").contains("MARK"), "{kind:?}: {s} {t}");
            assert_eq!(keys_used(kind, &s, &t), BTreeSet::from([key.id()]));
            assert!(open(kind, id, &mut s, &mut t, &Ring(vec![key.clone()])));
            assert_eq!((s, t), (spec, status), "{kind:?}");
        }
    }

    #[test]
    fn a_kind_without_secrets_is_left_alone() {
        let spec = json!({ "password": "p" });
        let (mut s, mut t) = (spec.clone(), json!({}));
        seal(
            Kind::Network,
            Uuid::nil(),
            &mut s,
            &mut t,
            &Kek::generate(),
            None,
        );
        assert_eq!(s, spec);
    }

    fn sealed_token(key: &Kek, id: Uuid, token: &str) -> Value {
        let mut spec = json!({ "token": token });
        seal(Kind::Remote, id, &mut spec, &mut json!({}), key, None);
        spec
    }

    #[test]
    fn a_value_moved_elsewhere_or_changed_does_not_open() {
        let key = Kek::generate();
        let id = Uuid::from_u128(1);
        let sealed = sealed_token(&key, id, "MARK");
        let ring = Ring(vec![key.clone()]);
        let try_open = |kind, id, mut spec: Value, ring: &Ring| {
            let ok = open(kind, id, &mut spec, &mut json!({}), ring);
            (ok, spec)
        };
        assert_eq!(
            try_open(Kind::Remote, id, sealed.clone(), &ring),
            (true, json!({ "token": "MARK" }))
        );
        let empty = (false, json!({ "token": "" }));
        // 다른 리소스, 다른 키, 키 없음
        assert_eq!(
            try_open(Kind::Remote, Uuid::from_u128(2), sealed.clone(), &ring),
            empty
        );
        assert_eq!(
            try_open(
                Kind::Remote,
                id,
                sealed.clone(),
                &Ring(vec![Kek::generate()])
            ),
            empty
        );
        assert_eq!(
            try_open(Kind::Remote, id, sealed.clone(), &Ring(vec![])),
            empty
        );
        // 다른 종류의 같은 이름, 같은 리소스의 다른 칸
        let text = sealed["token"].as_str().unwrap();
        assert!(!try_open(Kind::NotificationTarget, id, sealed.clone(), &ring).0);
        let mut pdu = json!({ "read": { "password": "a", "priv_password": "b" } });
        seal(Kind::Pdu, id, &mut pdu, &mut json!({}), &key, None);
        pdu["read"]["priv_password"] = pdu["read"]["password"].clone();
        let (ok, pdu) = try_open(Kind::Pdu, id, pdu, &ring);
        assert!(!ok);
        assert_eq!(
            pdu,
            json!({ "read": { "password": "a", "priv_password": "" } })
        );
        // 한 바이트 바꿈
        let (head, body) = text.rsplit_once(':').unwrap();
        let mut bytes = STANDARD.decode(body).unwrap();
        bytes[NONCE_BYTES] ^= 1;
        let bad = json!({ "token": format!("{head}:{}", STANDARD.encode(bytes)) });
        assert_eq!(try_open(Kind::Remote, id, bad, &ring), empty);
    }

    #[test]
    fn an_unchanged_secret_keeps_its_ciphertext() {
        let key = Kek::generate();
        let id = Uuid::from_u128(1);
        let stored = sealed_token(&key, id, "MARK");
        let again = |key: &Kek, token: &str| {
            let mut spec = json!({ "token": token });
            seal(
                Kind::Remote,
                id,
                &mut spec,
                &mut json!({}),
                key,
                Some((&stored, &json!({}))),
            );
            spec
        };
        assert_eq!(again(&key, "MARK"), stored);
        assert_ne!(again(&key, "OTHER"), stored);
        // 키를 바꾸면 같은 값도 새 키로 잠근다.
        let next = Kek::generate();
        assert_eq!(
            keys_used(Kind::Remote, &again(&next, "MARK"), &json!({})),
            BTreeSet::from([next.id()])
        );
    }

    #[test]
    fn what_a_user_types_is_plain_text() {
        let key = Kek::generate();
        let id = Uuid::from_u128(1);
        // 남이 본 암호문을 비밀번호로 넣어도 풀린 값이 되지 않는다.
        let stolen = sealed_token(&key, id, "MARK")["token"]
            .as_str()
            .unwrap()
            .to_string();
        for typed in ["oplsec1:", "oplsec1:x:y", &stolen] {
            let mut spec = sealed_token(&key, id, typed);
            assert!(is_sealed(spec["token"].as_str().unwrap()));
            assert!(open(
                Kind::Remote,
                id,
                &mut spec,
                &mut json!({}),
                &Ring(vec![key.clone()])
            ));
            assert_eq!(spec["token"], *typed);
        }
        // 잠그지 않은 클러스터의 꼴이 틀린 값은 그대로 읽힌다.
        let mut spec = json!({ "token": "oplsec1:x:y" });
        assert!(open(
            Kind::Remote,
            id,
            &mut spec,
            &mut json!({}),
            &Ring(vec![])
        ));
        assert_eq!(spec["token"], "oplsec1:x:y");
    }

    #[test]
    fn missing_and_empty_secrets_stay() {
        let mut spec = json!({ "read": { "password": null, "priv_password": "" }, "write": {} });
        let before = spec.clone();
        seal(
            Kind::Pdu,
            Uuid::nil(),
            &mut spec,
            &mut json!({}),
            &Kek::generate(),
            None,
        );
        assert_eq!(spec, before);
        assert!(keys_used(Kind::Pdu, &spec, &json!({})).is_empty());
    }
}
