//! Orbivisor 클라이언트 키 교체(계획 131-3). 한 Ceph 이름에는 키가 하나라 세대마다 새 이름을 쓴다(`client.orbivisor` →
//! `client.orbivisor-1` → …). 새 키는 0600 임시 파일로 넣어(`ceph auth import -i`) 명령 줄·로그에 키가 없다. 옛 이름은 그 이름으로
//! 붙은 mon 세션이 없을 때만 지운다.

use orbivisor_types::ceph::client_id;
use serde::Deserialize;

use super::conf::render_keyring;
use super::host::{CLIENT_CAPS, CephError, CephHost, path_str, write_file};

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SessionJson {
    entity_name: String,
    addrs: serde_json::Value,
    socket_addr: serde_json::Value,
}

/// `ceph tell mon.X sessions --format json`에서 `entity`(예: `client.orbivisor`)로 붙은 세션의 주소들
pub fn parse_sessions(out: &[u8], entity: &str) -> Result<Vec<String>, String> {
    let sessions: Vec<SessionJson> = serde_json::from_slice(out)
        .map_err(|e| format!("cannot parse ceph tell mon sessions: {e}"))?;
    Ok(sessions
        .into_iter()
        .filter(|s| s.entity_name == entity)
        .map(|s| {
            // 판마다 모양이 다르다: `socket_addr`(문자열 또는 {addr}), `addrs`({addrvec:[{addr}]})
            let addr = s
                .socket_addr
                .as_str()
                .or_else(|| s.socket_addr.get("addr").and_then(|a| a.as_str()))
                .or_else(|| {
                    s.addrs
                        .get("addrvec")
                        .and_then(|v| v.get(0))
                        .and_then(|a| a.get("addr"))
                        .and_then(|a| a.as_str())
                });
            addr.unwrap_or("?").to_string()
        })
        .collect())
}

impl CephHost {
    /// 세대 `generation`의 클라이언트 이름과 `key`를 Ceph auth DB에 넣는다. 다시 넣어도 같다. 권한은 모든 풀의 `profile rbd`이고,
    /// 파일 시스템이 있는 클러스터면(`registered` — 등록된 RBD 풀) 풀마다 준다([`rbd_caps`](super::fs::rbd_caps)).
    pub async fn import_client_key(
        &self,
        generation: u32,
        key: &str,
        registered: Option<&[String]>,
    ) -> Result<(), CephError> {
        let entity = format!("client.{}", client_id(generation));
        let Some(registered) = registered else {
            return self.import_key(&entity, key, CLIENT_CAPS).await;
        };
        let caps = self.rbd_client_caps(registered).await?;
        let caps: Vec<(&str, &str)> = caps.iter().map(|(k, v)| (*k, v.as_str())).collect();
        self.import_key(&entity, key, &caps).await
    }

    /// 이름 `entity`의 키와 권한을 0600 임시 키링으로 넣는다(명령 줄에 키가 없다).
    pub(super) async fn import_key(
        &self,
        entity: &str,
        key: &str,
        caps: &[(&str, &str)],
    ) -> Result<(), CephError> {
        let text = render_keyring(&[(entity, key, caps)]);
        let path = self.paths().var_lib_ceph.join("tmp/opl-client-key.keyring");
        write_file(&path, text.as_bytes(), 0o600)?;
        let result = self
            .ceph(&["auth", "import", "-i", &path_str(&path)])
            .await
            .map(|_| ());
        if let Err(e) = std::fs::remove_file(&path) {
            tracing::warn!(error = %e, "cannot remove the temporary client keyring");
        }
        result
    }

    /// mon `mon`에 이름 `entity`로 붙은 세션의 주소들
    pub async fn client_sessions(&self, mon: &str, entity: &str) -> Result<Vec<String>, CephError> {
        let target = format!("mon.{mon}");
        let out = self.ceph_json(&["tell", &target, "sessions"]).await?;
        parse_sessions(&out, entity).map_err(CephError::Command)
    }

    /// 세대 `generation`의 클라이언트 이름을 지운다(없으면 Ceph가 그대로 성공한다).
    pub async fn delete_client(&self, generation: u32) -> Result<(), CephError> {
        let entity = format!("client.{}", client_id(generation));
        self.ceph(&["auth", "del", &entity]).await.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::host::{CephOptions, CephPaths};
    use super::super::runner::{Cmd, CmdOutput, CommandRunner};
    use super::*;

    #[test]
    fn finds_sessions_of_one_entity() {
        let out = br#"[
            {"name":"client.4123","entity_name":"client.orbivisor","addrs":{"addrvec":[{"type":"v2","addr":"10.0.0.5:0","nonce":1}]}},
            {"name":"client.4124","entity_name":"client.orbivisor-1","socket_addr":{"type":"any","addr":"10.0.0.6:0","nonce":2}},
            {"name":"mgr.4100","entity_name":"mgr.node1","socket_addr":"10.0.0.1:0/3"}
        ]"#;
        assert_eq!(
            parse_sessions(out, "client.orbivisor").unwrap(),
            ["10.0.0.5:0"]
        );
        assert_eq!(
            parse_sessions(out, "client.orbivisor-1").unwrap(),
            ["10.0.0.6:0"]
        );
        assert!(
            parse_sessions(out, "client.orbivisor-2")
                .unwrap()
                .is_empty()
        );
        assert!(parse_sessions(b"nope", "client.orbivisor").is_err());
    }

    /// `auth import`를 부를 때 키링 파일의 내용·권한을 적어 둔다.
    struct Peek {
        file: std::path::PathBuf,
        seen: std::sync::Mutex<Vec<(String, u32, String)>>,
    }

    #[async_trait::async_trait]
    impl CommandRunner for Peek {
        async fn run(&self, cmd: &Cmd) -> Result<CmdOutput, crate::DriverError> {
            use std::os::unix::fs::PermissionsExt;
            let text = std::fs::read_to_string(&self.file).unwrap_or_default();
            let mode = std::fs::metadata(&self.file).map_or(0, |m| m.permissions().mode() & 0o777);
            self.seen.lock().unwrap().push((cmd.line(), mode, text));
            Ok(CmdOutput::default())
        }
    }

    /// 키는 0600 임시 파일로만 가고(명령 줄에 없음) 넣은 뒤 지운다.
    #[tokio::test]
    async fn imports_a_key_from_a_private_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tmp/opl-client-key.keyring");
        let peek = Arc::new(Peek {
            file: file.clone(),
            seen: Default::default(),
        });
        let paths = CephPaths {
            var_lib_ceph: dir.path().to_path_buf(),
            ..CephPaths::default()
        };
        let host = CephHost::new(peek.clone(), paths, CephOptions::default());
        host.import_client_key(2, "SECRET", None).await.unwrap();
        assert!(!file.exists());
        host.delete_client(0).await.unwrap();
        let seen = peek.seen.lock().unwrap().clone();
        let (line, mode, text) = &seen[0];
        assert_eq!(
            line,
            &format!(
                "ceph --connect-timeout 10 auth import -i {}",
                file.display()
            )
        );
        assert_eq!(*mode, 0o600);
        assert!(
            text.contains("[client.orbivisor-2]\n\tkey = SECRET\n"),
            "{text}"
        );
        assert!(text.contains("caps osd = \"profile rbd\""), "{text}");
        assert_eq!(
            seen[1].0,
            "ceph --connect-timeout 10 auth del client.orbivisor"
        );
    }
}
