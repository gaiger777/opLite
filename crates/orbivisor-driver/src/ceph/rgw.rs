//! S3 게이트웨이(RGW, 계획 195)의 노드 쪽 단계: 객체 풀, zone, 게이트웨이 데몬과 그 인증서. 게이트웨이의 키는 용도가 `rgw`인
//! 풀에만 닿는다. VM 디스크와 공유 폴더의 풀은 읽지 못한다.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use orbivisor_types::ceph::CephPoolPolicy;
use orbivisor_types::s3::CephS3;
use serde_json::Value;

use super::host::{
    CephError, CephHost, io_at, make_dir, path_str, read_optional, remove_dir, write_file,
};
use super::json::{PoolLs, parse_pool_ls};
use super::maintenance::valid_ceph_name;
use super::runner::Cmd;

/// 게이트웨이 꾸러미(Debian 이름 — RHEL 계열은 [`rpm_name`](super::rpm_name)이 `ceph-radosgw`로 바꾼다)
pub const RGW_PACKAGE: &str = "radosgw";
/// realm과 zonegroup의 이름. 손으로 만든 기본 zone과 섞이지 않게 따로 둔다.
pub const REALM: &str = "orbivisor";
pub const ZONE: &str = "s3";
/// zone 설정이 들어가는 풀(Ceph가 정한 이름)
pub const ROOT_POOL: &str = ".rgw.root";
/// 객체가 들어가는 풀. 저장 정책은 이 풀에만 듣고 나머지는 늘 복제다.
pub const DATA_POOL: &str = "s3.rgw.buckets.data";
/// 게이트웨이가 쓰는 풀. Orbivisor가 먼저 만들어 두므로 게이트웨이의 키에 풀을 만들 권한이 필요 없다.
pub const POOLS: [&str; 7] = [
    ROOT_POOL,
    "s3.rgw.control",
    "s3.rgw.meta",
    "s3.rgw.log",
    "s3.rgw.buckets.index",
    "s3.rgw.buckets.non-ec",
    DATA_POOL,
];
/// 작은 풀의 PG 수. 기본(32)으로 일곱을 만들면 OSD가 셋인 클러스터에서 OSD마다의 PG 상한에 걸린다. 나중에는 Ceph가 맞춘다.
const SMALL_PGS: &str = "8";
/// 멈추는 데 25초쯤 걸리므로(정상 종료) 유닛을 다루는 명령은 넉넉히 기다린다.
pub(super) const UNIT_TIMEOUT: Duration = Duration::from_secs(120);

/// 게이트웨이의 인증서와 개인 키
const CERT_FILE: &str = "tls.pem";
/// Orbivisor가 게이트웨이마다 적는 설정
const SETTINGS: [&str; 7] = [
    "rgw_dns_name",
    "rgw_frontends",
    "rgw_realm",
    "rgw_zonegroup",
    "rgw_zone",
    "rgw_enable_apis",
    "rgw_run_sync_thread",
];

/// 만들 객체 풀
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S3Plan {
    /// 복제 수(1~3). 이레이저 코딩이면 [`DATA_POOL`] 밖의 풀에 듣는다.
    pub size: u8,
    /// OSD가 up인 호스트 수
    pub osd_hosts: u32,
    pub policy: CephPoolPolicy,
}

/// 이 Ceph에 있는 게이트웨이 설정
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum S3Found {
    Nothing,
    /// Orbivisor가 만든(만들던) zone
    Ours,
    /// 남의 것. 무엇인지 적는다.
    Foreign(String),
}

/// 게이트웨이 `name`(`rgw.node1`)의 Ceph 사용자
fn entity(name: &str) -> String {
    format!("client.{name}")
}

/// 이름은 디렉터리·유닛 이름이 된다.
fn check_name(name: &str) -> Result<(), CephError> {
    if valid_ceph_name(name) && name.starts_with("rgw.") {
        return Ok(());
    }
    Err(CephError::Command(format!("invalid gateway name {name:?}")))
}

/// `radosgw-admin … list`의 답에서 이름들(`realms`나 `zones`)
fn names(out: &[u8], key: &str) -> Result<Vec<String>, CephError> {
    let json: Value = serde_json::from_slice(out)
        .map_err(|e| CephError::Command(format!("cannot read the radosgw-admin output: {e}")))?;
    Ok(json[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n.as_str().map(str::to_string))
        .collect())
}

/// 게이트웨이의 `rgw_frontends`: HTTPS만, TLS 1.2 이상. IPv4만 듣는다: `fe80::…%eth0`에서 온 요청은 주소를 읽지 못해 키의 허용 주소를
/// 지나친다. 인증서 파일이 바뀌면 다시 켜지 않고 읽는다.
fn frontends(cert: &str, port: u16) -> String {
    format!(
        "beast ssl_endpoint=0.0.0.0:{port} ssl_certificate={cert} ssl_private_key={cert} ssl_reload=5 \
         ssl_options=no_sslv2:no_sslv3:no_tlsv1:no_tlsv1_1"
    )
}

impl CephHost {
    pub(super) async fn radosgw_admin(&self, args: &[&str]) -> Result<Vec<u8>, CephError> {
        let cmd = Cmd::new("radosgw-admin", args).timeout(Duration::from_secs(60));
        Ok(self.run_ok(&cmd).await?.stdout)
    }

    async fn pool_details(&self) -> Result<Vec<PoolLs>, CephError> {
        parse_pool_ls(&self.ceph_json(&["osd", "pool", "ls", "detail"]).await?)
            .map_err(CephError::Command)
    }

    /// 이 Ceph에 이미 있는 게이트웨이 설정. 아무것도 바꾸지 않는다. `radosgw-admin`은 [`ROOT_POOL`]이 없으면 그것을 만들어
    /// 버리므로 있을 때만 부른다.
    pub async fn check_s3(&self) -> Result<S3Found, CephError> {
        let pools = self.pool_details().await?;
        let ours = |p: &&PoolLs| POOLS.contains(&p.name.as_str());
        if let Some(p) = pools
            .iter()
            .filter(ours)
            .find(|p| p.applications.iter().any(|a| a != "rgw"))
        {
            return Ok(S3Found::Foreign(format!(
                "Ceph pool {} is used for {}",
                p.name,
                p.applications.join(", ")
            )));
        }
        if !pools.iter().any(|p| p.name == ROOT_POOL) {
            return Ok(match pools.iter().find(ours) {
                Some(p) => S3Found::Foreign(format!("Ceph pool {} already exists", p.name)),
                None => S3Found::Nothing,
            });
        }
        let realms = names(&self.radosgw_admin(&["realm", "list"]).await?, "realms")?;
        if let Some(other) = realms.iter().find(|r| *r != REALM) {
            return Ok(S3Found::Foreign(format!("gateway realm {other}")));
        }
        let zones = names(&self.radosgw_admin(&["zone", "list"]).await?, "zones")?;
        if let Some(other) = zones.iter().find(|z| *z != ZONE) {
            return Ok(S3Found::Foreign(format!("gateway zone {other}")));
        }
        Ok(S3Found::Ours)
    }

    /// 객체 풀들을 만들고 PG가 active가 될 때까지 기다린다. 있는 풀은 다시 만들지 않는다(앞 Task가 멈춘 데서 잇는다).
    pub async fn create_s3_pools(&self, plan: &S3Plan) -> Result<(), CephError> {
        let before = self.pool_details().await?;
        if plan.size == 1 {
            self.ceph(&["config", "set", "global", "mon_allow_pool_size_one", "true"])
                .await?;
        }
        let policy = &plan.policy;
        let class = policy.device_class.as_deref();
        for pool in POOLS {
            let ec = policy.ec.filter(|_| pool == DATA_POOL);
            let made = before.iter().find(|p| p.name == pool);
            // 앞의 켜기가 만든 풀의 저장 방식은 바꿀 수 없다. 이레이저 코딩으로 만든 풀은 그대로 쓴다.
            let coded = made.is_some_and(|p| p.erasure_code_profile.is_some());
            if made.is_some() && ec.is_some() && !coded {
                return Err(CephError::Command(format!(
                    "pool {pool} was already made as a replicated pool by an earlier attempt; enable S3 again without erasure coding"
                )));
            }
            if made.is_none() {
                let profile = match ec {
                    Some(ec) => Some(
                        self.set_ec_profile(ec.k, ec.m, class, policy.failure_domain)
                            .await?,
                    ),
                    None => None,
                };
                let mut args = vec!["osd", "pool", "create", pool];
                match &profile {
                    Some(profile) => args.extend(["erasure", profile.as_str()]),
                    None if pool != DATA_POOL => args.push(SMALL_PGS),
                    None => {}
                }
                if pool.starts_with('.') {
                    args.push("--yes-i-really-mean-it");
                }
                self.ceph(&args).await?;
                // Ceph는 점으로 시작하는 이름을 거절하면서도 종료 코드 0을 낸다. 만들었는지 직접 본다.
                if !self.pool_details().await?.iter().any(|p| p.name == pool) {
                    return Err(CephError::Command(format!(
                        "Ceph did not create pool {pool}"
                    )));
                }
            }
            self.ceph(&["osd", "pool", "application", "enable", pool, "rgw"])
                .await?;
            if ec.is_none() && !coded {
                self.set_pool_size(pool, plan.size).await?;
                self.apply_replicated_rule(pool, class, policy.failure_domain)
                    .await?;
            }
        }
        self.ceph(&["osd", "pool", "set", DATA_POOL, "bulk", "true"])
            .await?;
        self.fit_mgr_pool(plan.osd_hosts, plan.size == 1).await?;
        for pool in POOLS {
            self.wait_pool_active(pool).await?;
        }
        Ok(())
    }

    /// realm·zonegroup·zone을 만든다. 풀이 먼저 있어야 한다. 있는 것은 그대로 둔다.
    pub async fn create_s3_zone(&self) -> Result<(), CephError> {
        let have = |out: Vec<u8>, key: &'static str| names(&out, key);
        let realm = format!("--rgw-realm={REALM}");
        let group = format!("--rgw-zonegroup={REALM}");
        let zone = format!("--rgw-zone={ZONE}");
        if have(self.radosgw_admin(&["realm", "list"]).await?, "realms")?.is_empty() {
            self.radosgw_admin(&["realm", "create", &realm, "--default"])
                .await?;
        }
        if have(
            self.radosgw_admin(&["zonegroup", "list"]).await?,
            "zonegroups",
        )?
        .is_empty()
        {
            self.radosgw_admin(&["zonegroup", "create", &group, "--master", "--default"])
                .await?;
        }
        if have(self.radosgw_admin(&["zone", "list"]).await?, "zones")?.is_empty() {
            self.radosgw_admin(&["zone", "create", &group, &zone, "--master", "--default"])
                .await?;
        }
        self.radosgw_admin(&["period", "update", "--commit"])
            .await
            .map(drop)
    }

    fn rgw_dir(&self, name: &str) -> PathBuf {
        self.paths.var_lib_ceph.join(format!("radosgw/ceph-{name}"))
    }

    /// 게이트웨이의 인증서와 개인 키를 한 파일로 쓴다(바뀌었으면 참). 게이트웨이가 알아서 다시 읽는다. 아무 때나 읽으므로 주인까지
    /// 맞춘 새 파일을 만들어 한 번에 바꾼다.
    pub async fn write_rgw_cert(
        &self,
        name: &str,
        chain_pem: &str,
        key_pem: &str,
    ) -> Result<bool, CephError> {
        check_name(name)?;
        let dir = self.rgw_dir(name);
        make_dir(&dir, 0o700)?;
        let (file, next) = (dir.join(CERT_FILE), dir.join("tls.pem.next"));
        let text = format!("{}\n{}\n", chain_pem.trim_end(), key_pem.trim_end());
        if read_optional(&file)?.as_deref() == Some(text.as_str()) {
            return Ok(false);
        }
        write_file(&next, text.as_bytes(), 0o600)?;
        self.chown(&next, false).await?;
        std::fs::rename(&next, &file).map_err(|e| io_at(&file, e))?;
        Ok(true)
    }

    /// 게이트웨이 `name`이 내보이는 인증서(PEM). 같은 파일의 개인 키는 돌려주지 않는다.
    pub fn rgw_cert(&self, name: &str) -> Result<String, CephError> {
        const END: &str = "-----END CERTIFICATE-----";
        check_name(name)?;
        let text = read_optional(&self.rgw_dir(name).join(CERT_FILE))?.unwrap_or_default();
        let cert = text.find("-----BEGIN CERTIFICATE-----").and_then(|start| {
            let end = start + text[start..].find(END)? + END.len();
            Some(text[start..end].to_string())
        });
        cert.ok_or_else(|| {
            CephError::Command("the S3 gateway on this node has no certificate yet".into())
        })
    }

    /// 게이트웨이 `name`의 설정. 다시 켜야 듣는다.
    fn rgw_settings(&self, name: &str, s3: &CephS3) -> [(&'static str, String); 7] {
        let cert = path_str(&self.rgw_dir(name).join(CERT_FILE));
        [
            ("rgw_dns_name", s3.host.clone()),
            ("rgw_frontends", frontends(&cert, s3.port)),
            ("rgw_realm", REALM.into()),
            ("rgw_zonegroup", REALM.into()),
            ("rgw_zone", ZONE.into()),
            // 외부로는 S3만. 관리 API(`/admin`)와 Swift를 끈다.
            ("rgw_enable_apis", "s3".into()),
            // 다른 사이트로 복제하지 않는다.
            ("rgw_run_sync_thread", "false".into()),
        ]
    }

    /// 이 노드에 게이트웨이 `name`을 만든 적이 있는지. 만들다 끊기면 빈 키링이 남을 수 있다.
    pub fn has_rgw(&self, name: &str) -> bool {
        let keyring = std::fs::metadata(self.rgw_dir(name).join("keyring"));
        keyring.is_ok_and(|m| m.len() > 0)
    }

    /// 이 노드의 무엇이든 TCP `port`를 듣고 있는지
    pub async fn port_taken(&self, port: u16) -> Result<bool, CephError> {
        let filter = format!("sport = :{port}");
        let out = self.run_ok(&Cmd::new("ss", &["-Hltn", &filter])).await?;
        Ok(!out.stdout.trim_ascii().is_empty())
    }

    /// 도는 게이트웨이 `name`의 설정이 `s3`과 다른지(손으로 바꾼 것 포함). 그러면 [`stop_rgw`](Self::stop_rgw) 뒤에
    /// [`create_rgw`](Self::create_rgw)를 부른다: 멈춘 뒤에 설정을 적으므로 도중에 끊겨도 다시 하면 이어진다.
    pub async fn rgw_changed(&self, name: &str, s3: &CephS3) -> Result<bool, CephError> {
        check_name(name)?;
        let unit = format!("ceph-radosgw@{name}");
        let active = Cmd::new("systemctl", &["is-active", &unit]);
        if !self.has_rgw(name) || !self.exec(&active).await?.success() {
            return Ok(false);
        }
        for (key, value) in &self.rgw_settings(name, s3) {
            let now = self.ceph(&["config", "get", &entity(name), key]).await?;
            if String::from_utf8_lossy(&now).trim() != value {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// 이 노드의 게이트웨이 `name`을 멈춘다. 받은 요청을 마치느라 25초쯤 걸린다.
    pub async fn stop_rgw(&self, name: &str) -> Result<(), CephError> {
        check_name(name)?;
        let unit = format!("ceph-radosgw@{name}");
        self.run_ok(&Cmd::new("systemctl", &["stop", &unit]).timeout(UNIT_TIMEOUT))
            .await
            .map(drop)
    }

    /// 이 노드에 게이트웨이 `name`을 만들고 켠다. 인증서([`write_rgw_cert`](Self::write_rgw_cert))가 먼저 있어야 한다.
    pub async fn create_rgw(&self, name: &str, s3: &CephS3) -> Result<(), CephError> {
        check_name(name)?;
        let dir = self.rgw_dir(name);
        if !dir.join(CERT_FILE).exists() {
            return Err(CephError::Command(format!(
                "the gateway {name} has no certificate yet"
            )));
        }
        let who = entity(name);
        for (key, value) in self.rgw_settings(name, s3) {
            self.ceph(&["config", "set", &who, key, &value]).await?;
        }
        let keyring = dir.join("keyring");
        if !self.has_rgw(name) {
            self.ceph(&[
                "auth",
                "get-or-create",
                &who,
                "mon",
                "allow r",
                "osd",
                "allow rwx tag rgw *=*",
                "-o",
                &path_str(&keyring),
            ])
            .await?;
        }
        if keyring.exists() {
            let private = std::fs::Permissions::from_mode(0o600);
            std::fs::set_permissions(&keyring, private).map_err(|e| io_at(&keyring, e))?;
        }
        // 키링을 만든 뒤 chown 전에 멈췄으면 게이트웨이가 키링을 읽지 못하므로 늘 맞춘다.
        self.chown(&dir, true).await?;
        self.run_ok(&Cmd::new("systemctl", &["enable", "ceph-radosgw.target"]))
            .await?;
        let unit = format!("ceph-radosgw@{name}");
        self.run_ok(&Cmd::new("systemctl", &["enable", "--now", &unit]))
            .await?;
        self.wait_unit(
            &unit,
            "the gateway unit to become active",
            self.options.wait_limit,
        )
        .await
    }

    /// 이 노드의 게이트웨이 `name`을 뺀다: 유닛을 멈추고 끄고, 디렉터리(키링과 인증서)와 설정과 키를 지운다.
    pub async fn remove_rgw(&self, name: &str) -> Result<(), CephError> {
        check_name(name)?;
        let unit = format!("ceph-radosgw@{name}");
        let known = Cmd::new("systemctl", &["cat", "ceph-radosgw@.service"]);
        if self.exec(&known).await?.success() {
            self.run_ok(&Cmd::new("systemctl", &["disable", "--now", &unit]).timeout(UNIT_TIMEOUT))
                .await?;
        } else if !self.has_rgw(name) {
            // 꾸러미를 받지 못해 만든 적이 없다. 멈출 유닛도 지울 키도 없고, `ceph` 명령이 없을 수도 있다.
            return remove_dir(&self.rgw_dir(name));
        }
        remove_dir(&self.rgw_dir(name))?;
        // 없는 키와 없는 설정을 지우는 것은 Ceph가 성공으로 답한다.
        self.ceph(&["auth", "del", &entity(name)]).await?;
        for key in SETTINGS {
            self.ceph(&["config", "rm", &entity(name), key]).await?;
        }
        Ok(())
    }

    /// 버킷의 이름들. zone이 없으면 비어 있다. 남의 realm이나 zone이 끼었으면 목록이 우리 것인지 알 수 없으므로 실패한다.
    pub async fn s3_buckets(&self) -> Result<Vec<String>, CephError> {
        match self.check_s3().await? {
            S3Found::Ours => {}
            S3Found::Nothing => return Ok(Vec::new()),
            S3Found::Foreign(what) => {
                return Err(CephError::Command(format!(
                    "cannot tell which S3 buckets exist: {what} was not made by Orbivisor; remove it first"
                )));
            }
        }
        let out = self.radosgw_admin(&["bucket", "list"]).await?;
        serde_json::from_slice(&out)
            .map_err(|e| CephError::Command(format!("cannot read the bucket list: {e}")))
    }

    /// 객체 풀들을 지운다. zone의 설정도 [`ROOT_POOL`]과 함께 없어진다. 버킷이 있거나 남의 설정이면 아무것도 지우지 않는다.
    pub async fn delete_s3(&self) -> Result<(), CephError> {
        match self.check_s3().await? {
            S3Found::Foreign(what) => {
                return Err(CephError::Command(format!(
                    "{what} was not made by Orbivisor; it is left as it is"
                )));
            }
            S3Found::Nothing => return Ok(()),
            S3Found::Ours => {}
        }
        let buckets = self.s3_buckets().await?;
        if !buckets.is_empty() {
            return Err(CephError::Command(format!(
                "there are still {} buckets; delete them first",
                buckets.len()
            )));
        }
        // 관리자가 이미 열어 둔 것이면 끝난 뒤에도 그대로 둔다.
        let allow = "mon_allow_pool_delete";
        let open = self.ceph(&["config", "get", "mon", allow]).await?;
        let open = String::from_utf8_lossy(&open).trim() == "true";
        if !open {
            self.ceph(&["config", "set", "mon", allow, "true"]).await?;
        }
        let mut result = Ok(());
        // 뿌리 풀을 맨 뒤에 지운다. 도중에 멈춰도 다음에 이 zone을 알아본다.
        for pool in POOLS.iter().rev() {
            result = self
                .ceph(&[
                    "osd",
                    "pool",
                    "delete",
                    pool,
                    pool,
                    "--yes-i-really-really-mean-it",
                ])
                .await
                .map(drop);
            if result.is_err() {
                break;
            }
        }
        // 풀 지우기를 다시 막는다(지우지 못했어도).
        if !open {
            self.ceph(&["config", "rm", "mon", allow]).await?;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use orbivisor_types::ceph::CephAdminOp;

    use super::super::host::{CephOptions, CephPaths};
    use super::super::runner::{CmdOutput, FakeRunner};
    use super::*;

    const C: &str = "ceph --connect-timeout 10 ";

    struct Env {
        dir: tempfile::TempDir,
        fake: Arc<FakeRunner>,
        host: CephHost,
    }

    fn env() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeRunner::new());
        let paths = CephPaths {
            var_lib_ceph: dir.path().to_path_buf(),
            ..CephPaths::default()
        };
        let options = CephOptions {
            wait_step: Duration::from_millis(1),
            wait_limit: Duration::from_millis(50),
            ..CephOptions::default()
        };
        let host = CephHost::new(fake.clone(), paths, options);
        Env { dir, fake, host }
    }

    /// `osd pool ls detail`의 답: (이름, 용도)
    fn pools(list: &[(&str, &str)]) -> String {
        let list: Vec<Value> = list
            .iter()
            .map(|(name, app)| {
                let apps: serde_json::Map<String, Value> = Some(app)
                    .filter(|a| !a.is_empty())
                    .map(|a| (a.to_string(), serde_json::json!({})))
                    .into_iter()
                    .collect();
                serde_json::json!({ "pool_name": name, "size": 2, "application_metadata": apps })
            })
            .collect();
        serde_json::to_string(&list).unwrap()
    }

    impl Env {
        fn calls(&self) -> Vec<String> {
            self.fake
                .calls()
                .into_iter()
                .map(|l| l.strip_prefix(C).map_or(l.clone(), str::to_string))
                .collect()
        }

        fn ceph(&self, args: &str, out: &str) {
            self.fake.reply(&format!("{C}{args}"), CmdOutput::ok(out));
        }

        fn admin(&self, args: &str, out: &str) {
            self.fake
                .reply(&format!("radosgw-admin {args}"), CmdOutput::ok(out));
        }

        /// 이 zone이 있는 클러스터
        fn made(&self) {
            let list: Vec<(&str, &str)> = POOLS.iter().map(|p| (*p, "rgw")).collect();
            self.ceph("osd pool ls detail", &pools(&list));
            self.admin("realm list", r#"{"realms":["orbivisor"]}"#);
            self.admin("zone list", r#"{"zones":["s3"]}"#);
        }

        fn changes(&self) -> Vec<String> {
            let reads = [" ls", " list", "pg ls-by-pool", "config get"];
            let mut calls = self.calls();
            calls.retain(|c| !reads.iter().any(|r| c.contains(r)));
            calls
        }
    }

    fn plan() -> S3Plan {
        S3Plan {
            size: 2,
            osd_hosts: 2,
            policy: CephPoolPolicy::default(),
        }
    }

    fn s3() -> CephS3 {
        CephS3 {
            host: "s3.example.com".into(),
            addresses: vec!["10.0.0.50/24".into()],
            port: 443,
            certificate: None,
        }
    }

    #[tokio::test]
    async fn a_foreign_gateway_is_recognized() {
        // 게이트웨이가 없는 클러스터에서는 `radosgw-admin`을 부르지 않는다(부르면 뿌리 풀이 생긴다).
        let e = env();
        e.ceph("osd pool ls detail", &pools(&[("vms", "rbd")]));
        assert_eq!(e.host.check_s3().await.unwrap(), S3Found::Nothing);
        assert_eq!(e.calls(), ["osd pool ls detail --format json"]);
        e.made();
        assert_eq!(e.host.check_s3().await.unwrap(), S3Found::Ours);
        // 풀만 만들고 멈췄다.
        e.admin("realm list", r#"{"realms":[]}"#);
        e.admin("zone list", r#"{"zones":[]}"#);
        assert_eq!(e.host.check_s3().await.unwrap(), S3Found::Ours);

        let foreign = |found: S3Found| match found {
            S3Found::Foreign(what) => what,
            other => panic!("{other:?}"),
        };
        e.admin("zone list", r#"{"zones":["default"]}"#);
        let what = foreign(e.host.check_s3().await.unwrap());
        assert_eq!(what, "gateway zone default");
        e.admin("realm list", r#"{"realms":["orbivisor","gold"]}"#);
        let what = foreign(e.host.check_s3().await.unwrap());
        assert_eq!(what, "gateway realm gold");
        // 뿌리 풀을 먼저 만들므로 그것 없이 있는 풀은 우리 것이 아니다.
        e.ceph("osd pool ls detail", &pools(&[("s3.rgw.log", "rgw")]));
        let what = foreign(e.host.check_s3().await.unwrap());
        assert_eq!(what, "Ceph pool s3.rgw.log already exists");
        let mixed = pools(&[(ROOT_POOL, "rgw"), ("s3.rgw.meta", "rbd")]);
        e.ceph("osd pool ls detail", &mixed);
        let what = foreign(e.host.check_s3().await.unwrap());
        assert_eq!(what, "Ceph pool s3.rgw.meta is used for rbd");
        assert!(e.changes().is_empty(), "{:?}", e.changes());
    }

    /// 풀이 하나씩 늘어나는 클러스터의 답
    fn growing(e: &Env) {
        let detail = format!("{C}osd pool ls detail");
        let mut outs = vec![CmdOutput::ok(pools(&[(".mgr", "mgr")]))];
        for i in 1..=POOLS.len() {
            let list: Vec<(&str, &str)> = POOLS[..i].iter().map(|p| (*p, "")).collect();
            outs.push(CmdOutput::ok(pools(&list)));
        }
        e.fake.reply_seq(&detail, outs);
        e.ceph(
            "pg ls-by-pool",
            r#"{"pg_ready":true,"pg_stats":[{"pgid":"2.0","state":"active+clean"}]}"#,
        );
    }

    #[tokio::test]
    async fn dotted_pools_are_confirmed_after_creating() {
        let e = env();
        growing(&e);
        e.host.create_s3_pools(&plan()).await.unwrap();
        let changes = e.changes();
        assert_eq!(
            changes[..6],
            [
                "osd pool create .rgw.root 8 --yes-i-really-mean-it",
                "osd pool application enable .rgw.root rgw",
                "osd pool set .rgw.root size 2",
                "osd pool create s3.rgw.control 8",
                "osd pool application enable s3.rgw.control rgw",
                "osd pool set s3.rgw.control size 2",
            ]
        );
        assert!(changes.contains(&"osd pool create s3.rgw.buckets.data".to_string()));
        assert!(changes.contains(&"osd pool set s3.rgw.buckets.data bulk true".to_string()));

        // Ceph는 거절하면서도 성공으로 끝난다.
        let e = env();
        e.ceph("osd pool ls detail", &pools(&[(".mgr", "mgr")]));
        let err = e.host.create_s3_pools(&plan()).await.unwrap_err();
        assert_eq!(err.to_string(), "Ceph did not create pool .rgw.root");
        assert_eq!(e.changes().len(), 1);
    }

    /// 이레이저 코딩은 객체가 들어가는 풀에만 듣는다. 색인은 복제 풀에만 둘 수 있다.
    #[tokio::test]
    async fn only_the_object_pool_is_erasure_coded() {
        let e = env();
        growing(&e);
        let mut plan = plan();
        plan.policy.ec = Some(orbivisor_types::ceph::CephEc { k: 2, m: 1 });
        e.host.create_s3_pools(&plan).await.unwrap();
        let changes = e.changes();
        let ec: Vec<&String> = changes.iter().filter(|c| c.contains(" erasure ")).collect();
        assert_eq!(ec.len(), 1, "{changes:?}");
        assert!(ec[0].starts_with("osd pool create s3.rgw.buckets.data erasure "));
        let sized = |p: &str| changes.contains(&format!("osd pool set {p} size 2"));
        assert!(sized("s3.rgw.buckets.index") && !sized(DATA_POOL));
    }

    /// 앞의 켜기가 만든 객체 풀의 저장 방식은 그대로 둔다. 바꿀 수 없는 것을 청하면 알린다.
    #[tokio::test]
    async fn an_object_pool_made_earlier_keeps_its_kind() {
        let made = |profile: &str| {
            let list: Vec<String> = POOLS
                .iter()
                .map(|p| match *p == DATA_POOL && !profile.is_empty() {
                    true => format!(r#"{{"pool_name":"{p}","erasure_code_profile":"{profile}"}}"#),
                    false => format!(r#"{{"pool_name":"{p}"}}"#),
                })
                .collect();
            format!("[{}]", list.join(","))
        };
        let e = env();
        e.ceph("osd pool ls detail", &made("opl-ec-2-1-host"));
        e.ceph(
            "pg ls-by-pool",
            r#"{"pg_ready":true,"pg_stats":[{"pgid":"2.0","state":"active+clean"}]}"#,
        );
        e.host.create_s3_pools(&plan()).await.unwrap();
        let changes = e.changes();
        assert!(!changes.contains(&format!("osd pool set {DATA_POOL} size 2")));
        assert!(changes.contains(&"osd pool set s3.rgw.control size 2".to_string()));

        let e = env();
        e.ceph("osd pool ls detail", &made(""));
        let mut plan = plan();
        plan.policy.ec = Some(orbivisor_types::ceph::CephEc { k: 2, m: 1 });
        let err = e.host.create_s3_pools(&plan).await.unwrap_err();
        assert!(err.to_string().contains("without erasure coding"), "{err}");
    }

    #[tokio::test]
    async fn making_the_zone_again_only_commits() {
        let e = env();
        e.admin("realm list", r#"{"realms":[]}"#);
        e.admin("zonegroup list", r#"{"zonegroups":[]}"#);
        e.admin("zone list", r#"{"zones":[]}"#);
        e.host.create_s3_zone().await.unwrap();
        assert_eq!(
            e.changes(),
            [
                "radosgw-admin realm create --rgw-realm=orbivisor --default",
                "radosgw-admin zonegroup create --rgw-zonegroup=orbivisor --master --default",
                "radosgw-admin zone create --rgw-zonegroup=orbivisor --rgw-zone=s3 --master --default",
                "radosgw-admin period update --commit",
            ]
        );
        let e = env();
        e.made();
        e.admin("zonegroup list", r#"{"zonegroups":["orbivisor"]}"#);
        e.host.create_s3_zone().await.unwrap();
        assert_eq!(e.changes(), ["radosgw-admin period update --commit"]);
    }

    #[tokio::test]
    async fn the_gateway_key_reaches_only_rgw_pools() {
        let e = env();
        let name = "rgw.node1";
        // 인증서 없이는 켜지 않는다.
        let err = e.host.create_rgw(name, &s3()).await.unwrap_err();
        assert!(err.to_string().contains("no certificate"), "{err}");
        assert!(e.calls().is_empty());

        e.host.write_rgw_cert(name, "CERT", "KEY").await.unwrap();
        e.host.create_rgw(name, &s3()).await.unwrap();
        let calls = e.calls();
        let dir = e.dir.path().join("radosgw/ceph-rgw.node1");
        let cert = dir.join("tls.pem");
        let (cert, keyring) = (cert.display(), dir.join("keyring"));
        let has = |line: String| assert!(calls.contains(&line), "{line}\n{calls:#?}");
        has(format!(
            "auth get-or-create client.rgw.node1 mon allow r osd allow rwx tag rgw *=* -o {}",
            keyring.display()
        ));
        has("config set client.rgw.node1 rgw_enable_apis s3".into());
        has("config set client.rgw.node1 rgw_dns_name s3.example.com".into());
        has("config set client.rgw.node1 rgw_run_sync_thread false".into());
        has(format!(
            "config set client.rgw.node1 rgw_frontends beast ssl_endpoint=0.0.0.0:443 ssl_certificate={cert} \
             ssl_private_key={cert} ssl_reload=5 \
             ssl_options=no_sslv2:no_sslv3:no_tlsv1:no_tlsv1_1"
        ));
        assert_eq!(
            calls[calls.len() - 2..],
            [
                "systemctl enable --now ceph-radosgw@rgw.node1",
                "systemctl is-active ceph-radosgw@rgw.node1",
            ]
        );
        for bad in ["../x", "node1", "rgw.a/b", "rgw.a b"] {
            assert!(e.host.create_rgw(bad, &s3()).await.is_err(), "{bad}");
            assert!(e.host.remove_rgw(bad).await.is_err(), "{bad}");
            let cert = e.host.write_rgw_cert(bad, "C", "K").await;
            assert!(cert.is_err(), "{bad}");
        }
        assert_eq!(e.calls().len(), calls.len());

        let set = |key: &str| format!("config set client.rgw.node1 {key} ");
        for key in SETTINGS {
            assert_eq!(calls.iter().filter(|c| c.starts_with(&set(key))).count(), 1);
        }

        e.host.remove_rgw(name).await.unwrap();
        assert!(!dir.exists(), "the private key stays on disk");
        let calls = e.calls();
        assert!(calls.contains(&"systemctl disable --now ceph-radosgw@rgw.node1".to_string()));
        assert!(calls.contains(&"auth del client.rgw.node1".to_string()));
        assert!(calls.contains(&"config rm client.rgw.node1 rgw_frontends".to_string()));
    }

    #[tokio::test]
    async fn the_certificate_file_is_private_and_written_once() {
        let e = env();
        let write = |cert: &'static str| e.host.write_rgw_cert("rgw.node1", cert, "KEY\n");
        assert!(write("CERT\n").await.unwrap());
        let dir = e.dir.path().join("radosgw/ceph-rgw.node1");
        let file = dir.join("tls.pem");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "CERT\nKEY\n");
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode();
        assert_eq!((mode(&file) & 0o777, mode(&dir) & 0o777), (0o600, 0o700));
        // 같은 인증서면 파일도 주인도 건드리지 않는다.
        let calls = e.calls().len();
        assert!(!write("CERT").await.unwrap());
        assert_eq!(e.calls().len(), calls);
        assert!(write("NEW").await.unwrap());
        assert!(!e.calls().iter().any(|c| c.contains("KEY")));
        // 주인을 맞추지 못하면 쓰던 것을 그대로 둔다: root의 파일로 바뀌면 게이트웨이가 읽지 못한다.
        e.fake.reply("chown", CmdOutput::fail(1, "chown: no"));
        assert!(write("LATER").await.is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "NEW\nKEY\n");
    }

    #[tokio::test]
    async fn only_a_running_gateway_with_old_settings_is_stopped() {
        let e = env();
        let name = "rgw.node1";
        // 만든 적이 없으면 묻지도 않는다.
        assert!(!e.host.rgw_changed(name, &s3()).await.unwrap());
        assert!(e.calls().is_empty());
        e.host.write_rgw_cert(name, "CERT", "KEY").await.unwrap();
        let dir = e.dir.path().join("radosgw/ceph-rgw.node1");
        std::fs::write(dir.join("keyring"), "x").unwrap();
        let cert = path_str(&dir.join("tls.pem"));
        e.ceph(
            "config get client.rgw.node1 rgw_dns_name",
            "s3.example.com\n",
        );
        let front = frontends(&cert, 443) + "\n";
        e.ceph("config get client.rgw.node1 rgw_frontends", &front);
        for (key, value) in e.host.rgw_settings(name, &s3()).iter().skip(2) {
            e.ceph(&format!("config get client.rgw.node1 {key}"), value);
        }
        assert!(!e.host.rgw_changed(name, &s3()).await.unwrap());
        // 손으로 관리 API를 켜 두었으면 설정만 고쳐서는 도는 게이트웨이가 계속 연다.
        let apis = "config get client.rgw.node1 rgw_enable_apis";
        e.ceph(apis, "s3, admin\n");
        assert!(e.host.rgw_changed(name, &s3()).await.unwrap());
        e.ceph(apis, "s3\n");
        let mut moved = s3();
        moved.port = 8443;
        assert!(e.host.rgw_changed(name, &moved).await.unwrap());
        let mut renamed = s3();
        renamed.host = "s4.example.com".into();
        assert!(e.host.rgw_changed(name, &renamed).await.unwrap());
        // 이미 멈춰 있으면 그대로 켜면 된다.
        e.fake
            .reply("systemctl is-active", CmdOutput::fail(3, "inactive"));
        assert!(!e.host.rgw_changed(name, &moved).await.unwrap());
        e.host.stop_rgw(name).await.unwrap();
        assert_eq!(
            e.calls().pop().unwrap(),
            "systemctl stop ceph-radosgw@rgw.node1"
        );
    }

    /// 꾸러미를 받지 못한 노드에는 유닛도 `ceph` 명령도 없다. 그래도 뺄 수 있어야 한다.
    #[tokio::test]
    async fn a_gateway_that_was_never_made_is_removed_without_ceph() {
        let e = env();
        let name = "rgw.node1";
        let none = CmdOutput::fail(1, "No files found for ceph-radosgw@.service.");
        e.fake.reply("systemctl cat ceph-radosgw@.service", none);
        e.fake
            .reply("ceph", CmdOutput::fail(127, "command not found"));
        e.host.write_rgw_cert(name, "CERT", "KEY").await.unwrap();
        let dir = e.dir.path().join("radosgw/ceph-rgw.node1");
        // 만들다 끊겨 남은 빈 키링은 만든 것이 아니다.
        std::fs::write(dir.join("keyring"), "").unwrap();
        assert!(!e.host.has_rgw(name));
        e.host.remove_rgw(name).await.unwrap();
        assert!(!dir.exists(), "the private key stays on disk");
        // 만든 것이면 꾸러미가 없어졌어도 Ceph의 키를 지워야 끝난다.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("keyring"), "k").unwrap();
        assert!(e.host.remove_rgw(name).await.is_err());
        assert!(!e.calls().iter().any(|c| c.contains("disable")));
    }

    #[tokio::test]
    async fn a_port_with_a_listener_is_taken() {
        let e = env();
        assert!(!e.host.port_taken(443).await.unwrap());
        assert_eq!(e.calls(), ["ss -Hltn sport = :443"]);
        let line = "LISTEN 0 511 *:443 *:*\n";
        e.fake.reply("ss -Hltn sport = :443", CmdOutput::ok(line));
        assert!(e.host.port_taken(443).await.unwrap());
        assert!(!e.host.port_taken(8443).await.unwrap());
    }

    /// 끄기 전의 확인: 버킷이 있으면 수와 할 일을 말하고 아무것도 바꾸지 않는다. 이름은 싣지 않는다.
    #[tokio::test]
    async fn the_empty_check_counts_buckets_and_changes_nothing() {
        let e = env();
        e.made();
        e.admin("bucket list", r#"["backup","logs"]"#);
        let r = e.host.admin(&CephAdminOp::S3Empty).await.unwrap();
        assert!(!r.ok);
        assert_eq!(r.detail, "there are still 2 S3 buckets; delete them first");
        e.admin("bucket list", "[]");
        assert!(e.host.admin(&CephAdminOp::S3Empty).await.unwrap().ok);
        assert!(e.changes().is_empty());

        // 목록을 읽지 못하면 비었다고 하지 않는다.
        e.fake
            .reply("radosgw-admin bucket list", CmdOutput::fail(1, "timed out"));
        assert!(e.host.admin(&CephAdminOp::S3Empty).await.is_err());
        // 남의 zone이 끼었을 때도 그렇다: 게이트웨이를 모두 뺀 뒤에야 지우기가 거절된다.
        e.admin("bucket list", "[]");
        e.admin("zone list", r#"{"zones":["s3","default"]}"#);
        let err = e.host.admin(&CephAdminOp::S3Empty).await.unwrap_err();
        assert!(err.to_string().contains("not made by Orbivisor"), "{err}");
    }

    #[tokio::test]
    async fn deleting_stops_at_buckets_and_foreign_zones() {
        let e = env();
        e.made();
        e.admin("bucket list", r#"["backup"]"#);
        let err = e.host.delete_s3().await.unwrap_err();
        assert!(err.to_string().contains("1 buckets"), "{err}");
        assert!(e.changes().is_empty());

        e.admin("bucket list", "[]");
        e.host.delete_s3().await.unwrap();
        let changes = e.changes();
        assert_eq!(changes.len(), POOLS.len() + 2, "{changes:?}");
        assert_eq!(changes[0], "config set mon mon_allow_pool_delete true");
        // 뿌리 풀은 맨 뒤이고, 풀 지우기는 다시 막힌다.
        assert!(changes[POOLS.len()].starts_with("osd pool delete .rgw.root .rgw.root "));
        assert_eq!(
            changes[POOLS.len() + 1],
            "config rm mon mon_allow_pool_delete"
        );

        // 관리자가 열어 둔 풀 지우기는 닫지 않는다.
        let e = env();
        e.made();
        e.admin("bucket list", "[]");
        e.ceph("config get mon mon_allow_pool_delete", "true\n");
        e.host.delete_s3().await.unwrap();
        assert_eq!(e.changes().len(), POOLS.len());

        // 지우다 실패해도 풀 지우기를 다시 막는다.
        let e = env();
        e.made();
        e.admin("bucket list", "[]");
        e.fake.reply(
            &format!("{C}osd pool delete"),
            CmdOutput::fail(1, "Error EPERM: busy"),
        );
        assert!(e.host.delete_s3().await.is_err());
        let last = e.changes().pop().unwrap();
        assert_eq!(last, "config rm mon mon_allow_pool_delete");

        let e = env();
        e.made();
        e.admin("zone list", r#"{"zones":["default"]}"#);
        assert!(e.host.delete_s3().await.is_err());
        assert!(e.changes().is_empty());
    }
}
