//! CephFS(계획 194)의 노드 쪽 단계: MDS 만들기·빼기, 파일 시스템과 그 풀 만들기, 마운트 키 넣기, RBD 클라이언트 키의 권한을
//! 풀마다로 좁히기. 모두 멱등이다(이미 된 일은 건너뜀).

use std::path::PathBuf;

use orbivisor_types::ceph::{CephFsReport, CephFsTrouble, CephPoolPolicy, fs_client_id};
use orbivisor_types::storage::valid_ceph_name;
use uuid::Uuid;

use super::host::{CephError, CephHost, FSID_FILE, make_dir, path_str, write_file};
use super::json::{PoolLs, parse_fs_ls, parse_fs_status, parse_fs_trouble, parse_pool_ls};
use super::runner::Cmd;

/// MDS 꾸러미(Debian과 RHEL 계열에서 이름이 같다)
pub const MDS_PACKAGE: &str = "ceph-mds";

/// 만들 파일 시스템
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsPlan {
    /// 파일 시스템 이름이자 Orbivisor 스토리지 풀 이름
    pub name: String,
    /// 두 풀의 복제 수(1~3)
    pub size: u8,
    /// OSD가 up인 호스트 수
    pub osd_hosts: u32,
    /// 저장 정책(복제만)
    pub policy: CephPoolPolicy,
}

/// 파일 시스템 `name`의 메타데이터 풀과 데이터 풀 이름
pub fn fs_pools(name: &str) -> (String, String) {
    (format!("{name}-meta"), format!("{name}-data"))
}

/// RBD 클라이언트 키의 권한: 파일 시스템·객체 저장소·mgr의 풀을 뺀 풀마다 `profile rbd pool=…`. 풀을 정하지 않은 `profile rbd`는
/// CephFS와 S3의 풀도 읽고 쓰므로 그것이 있는 클러스터에서는 쓰지 않는다. 용도 표시가 없는 풀과 Orbivisor에 등록된 풀
/// (`registered`)은 넣는다(지금 쓰던 VM이 끊기지 않게). 파일 시스템 `fs`의 두 풀은
/// 용도 표시와 상관없이 뺀다(`fs new` 전에는 표시가 없다). S3의 풀([`rgw::POOLS`](super::rgw::POOLS))도 그렇다. 넣을 풀이 없으면 `osd`·`mgr` 권한도 없다. 권한 글을 깨는 이름의 풀은
/// Orbivisor가 등록하지 않으므로 뺀다.
pub fn rbd_caps(
    pools: &[PoolLs],
    registered: &[String],
    fs: Option<&str>,
) -> Vec<(&'static str, String)> {
    let of_fs = fs.map(fs_pools);
    let kept_out = |name: &str| {
        super::rgw::POOLS.contains(&name)
            || of_fs
                .as_ref()
                .is_some_and(|(meta, data)| name == meta || name == data)
    };
    let mut names: Vec<&str> = pools
        .iter()
        .filter(|p| {
            let used = |app: &str| p.applications.iter().any(|a| a == app);
            !used("cephfs") && (registered.contains(&p.name) || !(used("rgw") || used("mgr")))
        })
        .map(|p| p.name.as_str())
        // 등록했지만 목록에 없는 풀(막 만드는 중)
        .chain(
            registered
                .iter()
                .map(String::as_str)
                .filter(|r| !pools.iter().any(|p| p.name == *r)),
        )
        .filter(|n| valid_ceph_name(n) && !kept_out(n))
        .collect();
    names.sort_unstable();
    names.dedup();
    let mut caps = vec![("mon", "profile rbd".to_string())];
    if !names.is_empty() {
        let each: Vec<String> = names
            .iter()
            .map(|n| format!("profile rbd pool={n}"))
            .collect();
        let each = each.join(", ");
        caps.extend([("osd", each.clone()), ("mgr", each)]);
    }
    caps
}

/// MDS 이름은 디렉터리·유닛 이름이 된다.
fn check_mds_name(name: &str) -> Result<(), CephError> {
    if super::maintenance::valid_ceph_name(name) && !name.starts_with('.') {
        return Ok(());
    }
    Err(CephError::Command(format!(
        "invalid metadata server name {name:?}"
    )))
}

impl CephHost {
    /// 지금 있는 풀로 셈한 [`rbd_caps`]
    pub async fn rbd_client_caps(
        &self,
        registered: &[String],
        fs: Option<&str>,
    ) -> Result<Vec<(&'static str, String)>, CephError> {
        let pools = parse_pool_ls(&self.ceph_json(&["osd", "pool", "ls", "detail"]).await?)
            .map_err(CephError::Command)?;
        Ok(rbd_caps(&pools, registered, fs))
    }

    /// RBD 클라이언트들(`client.orbivisor`…)의 권한을 `caps`([`rbd_caps`])로 바꾼다. 이미 붙은 연결은 붙을 때의 권한을 계속 쥔다.
    pub async fn narrow_rbd_clients(
        &self,
        entities: &[String],
        caps: &[(&'static str, String)],
    ) -> Result<(), CephError> {
        for entity in entities {
            let mut args = vec!["auth", "caps", entity.as_str()];
            args.extend(caps.iter().flat_map(|(k, v)| [*k, v.as_str()]));
            self.ceph(&args).await?;
        }
        Ok(())
    }

    /// RBD 클라이언트들의 권한을 모든 풀의 `profile rbd`로 되돌린다(파일 시스템도 S3도 없는 클러스터).
    pub async fn widen_rbd_clients(&self, entities: &[String]) -> Result<(), CephError> {
        let caps: Vec<_> = super::host::CLIENT_CAPS
            .iter()
            .map(|(k, v)| (*k, v.to_string()))
            .collect();
        self.narrow_rbd_clients(entities, &caps).await
    }

    fn mds_dir(&self, name: &str) -> PathBuf {
        self.paths.var_lib_ceph.join(format!("mds/ceph-{name}"))
    }

    /// 이 노드에 MDS `name`을 만들고 켠다(키링이 이미 있으면 다시 만들지 않는다). 유닛이 active가 될 때까지 기다린다.
    pub async fn create_mds(&self, name: &str, fsid: Uuid) -> Result<(), CephError> {
        check_mds_name(name)?;
        let dir = self.mds_dir(name);
        let keyring = dir.join("keyring");
        if !keyring.exists() {
            make_dir(&dir, 0o750)?;
            write_file(&dir.join(FSID_FILE), format!("{fsid}\n").as_bytes(), 0o644)?;
            self.ceph(&[
                "auth",
                "get-or-create",
                &format!("mds.{name}"),
                "mon",
                "profile mds",
                "mgr",
                "profile mds",
                "mds",
                "allow *",
                "osd",
                "allow *",
                "-o",
                &path_str(&keyring),
            ])
            .await?;
        }
        // 키링을 만든 뒤 chown 전에 멈췄으면 MDS가 키링을 읽지 못하므로 늘 맞춘다.
        self.chown(&dir, true).await?;
        self.run_ok(&Cmd::new("systemctl", &["enable", "ceph-mds.target"]))
            .await?;
        let unit = format!("ceph-mds@{name}");
        self.run_ok(&Cmd::new("systemctl", &["enable", "--now", &unit]))
            .await?;
        self.wait_unit(
            &unit,
            "the metadata server unit to become active",
            self.options.wait_limit,
        )
        .await
    }

    /// 이 노드의 MDS `name`을 뺀다: 유닛을 멈추고 끄고, 디렉터리를 `{dir}.removed-{초}`로 옮기고, 키를 지운다.
    pub async fn remove_mds(&self, name: &str) -> Result<(), CephError> {
        check_mds_name(name)?;
        self.run_ok(&Cmd::new(
            "systemctl",
            &["disable", "--now", &format!("ceph-mds@{name}")],
        ))
        .await?;
        self.retire_dir(&self.mds_dir(name))?;
        // 없는 키를 지우는 것은 Ceph가 성공으로 답한다.
        self.ceph(&["auth", "del", &format!("mds.{name}")])
            .await
            .map(drop)
    }

    /// 파일 시스템 `name`을 만들 수 있는지: 다르게 만든 같은 이름의 파일 시스템이나 남의 풀이 있으면 실패한다. (이미 만들었는지, 지금
    /// 있는 풀)을 돌려준다. 아무것도 바꾸지 않는다.
    pub async fn check_fs(&self, name: &str) -> Result<(bool, Vec<PoolLs>), CephError> {
        let (meta, data) = fs_pools(name);
        let found = parse_fs_ls(&self.ceph_json(&["fs", "ls"]).await?)
            .map_err(CephError::Command)?
            .into_iter()
            .find(|f| f.name == name);
        if let Some(f) = &found
            && (f.metadata_pool != meta || f.data_pools != [data.as_str()])
        {
            return Err(CephError::Command(format!(
                "Ceph file system {name} already exists on other pools ({}, {}); Orbivisor does not \
                 change it — choose another name",
                f.metadata_pool,
                f.data_pools.join(", ")
            )));
        }
        let made = found.is_some();
        let pools = parse_pool_ls(&self.ceph_json(&["osd", "pool", "ls", "detail"]).await?)
            .map_err(CephError::Command)?;
        // 용도가 없는 풀은 앞 Task가 `fs new` 전에 멈춘 것으로 본다(`fs new`가 빈 풀인지 확인한다).
        for pool in [&meta, &data] {
            if let Some(p) = pools.iter().find(|p| p.name == *pool)
                && !p.applications.is_empty()
                && !made
            {
                return Err(CephError::Command(format!(
                    "Ceph pool {pool} already exists for {}; Orbivisor does not change it — choose \
                     another name",
                    p.applications.join(", ")
                )));
            }
        }
        Ok((made, pools))
    }

    /// 파일 시스템과 두 풀을 만들고 active MDS가 생길 때까지 기다린다. 앞 Task가 만들다 멈춘 것은 이어서 한다. 남의 풀이나 다르게
    /// 만든 같은 이름의 파일 시스템은 바꾸지 않고 실패한다([`check_fs`](Self::check_fs)).
    pub async fn create_fs(&self, plan: &FsPlan) -> Result<(), CephError> {
        let (name, (meta, data)) = (plan.name.as_str(), fs_pools(&plan.name));
        let (made, pools) = self.check_fs(name).await?;
        // 이미 만든 파일 시스템을 다시 등록할 때는 쓰던 풀의 복제 수와 규칙을 바꾸지 않는다.
        if made {
            return self.wait_mds(name, 1).await;
        }
        if plan.size == 1 {
            self.ceph(&["config", "set", "global", "mon_allow_pool_size_one", "true"])
                .await?;
        }
        let policy = &plan.policy;
        for pool in [meta.as_str(), data.as_str()] {
            if !pools.iter().any(|p| p.name == pool) {
                self.ceph(&["osd", "pool", "create", pool]).await?;
            }
            self.set_pool_size(pool, plan.size).await?;
            self.apply_replicated_rule(pool, policy.device_class.as_deref(), policy.failure_domain)
                .await?;
        }
        self.ceph(&["osd", "pool", "set", &data, "bulk", "true"])
            .await?;
        self.fit_mgr_pool(plan.osd_hosts, plan.size == 1).await?;
        for pool in [&meta, &data] {
            self.wait_pool_active(pool).await?;
        }
        self.ceph(&["fs", "new", name, &meta, &data]).await?;
        self.wait_mds(name, 1).await
    }

    /// 파일 시스템 `fs`에 active MDS가 있고 그것과 standby를 더해 `count` 이상이 될 때까지 기다린다.
    pub async fn wait_mds(&self, fs: &str, count: usize) -> Result<(), CephError> {
        self.wait_for(
            "a metadata server to become active",
            self.options.wait_limit,
            move || async move {
                self.fs_status(fs).await.is_ok_and(|s| {
                    s.is_some_and(|s| s.active.is_some() && s.standby.len() + 1 >= count)
                })
            },
        )
        .await
    }

    /// 파일 시스템 `fs`의 MDS가 모자란 까닭(`ceph fs dump`)
    pub async fn fs_trouble(&self, fs: &str) -> Result<Option<CephFsTrouble>, CephError> {
        let out = self.ceph_read(&["fs", "dump"]).await?;
        parse_fs_trouble(&out, fs).map_err(CephError::Command)
    }

    /// 파일 시스템 `fs`의 상태(`ceph fs status`). 그런 파일 시스템이 없으면 None
    pub async fn fs_status(&self, fs: &str) -> Result<Option<CephFsReport>, CephError> {
        let out = self.ceph_read(&["fs", "status", fs]).await?;
        parse_fs_status(&out).map_err(CephError::Command)
    }

    /// 세대 `generation`의 마운트 키를 Ceph auth DB에 넣는다: 파일 시스템 `fs`의 읽기·쓰기만(스냅샷 `s`와 제한·배치 `p`는 없다).
    pub async fn import_fs_key(
        &self,
        generation: u32,
        fs: &str,
        key: &str,
    ) -> Result<(), CephError> {
        let entity = format!("client.{}", fs_client_id(generation));
        let (rw, r) = (
            format!("allow rw fsname={fs}"),
            format!("allow r fsname={fs}"),
        );
        let osd = format!("allow rw tag cephfs data={fs}");
        let caps = [("mds", rw.as_str()), ("mon", &r), ("osd", &osd)];
        self.import_key(&entity, key, &caps).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::host::{CephOptions, CephPaths};
    use super::super::runner::{CmdOutput, FakeRunner};
    use super::*;

    const POOLS: &[u8] = include_bytes!("fixtures/pool-ls-fs.json");
    const STATUS: &[u8] = include_bytes!("fixtures/fs-status.json");
    const FS_LS: &str = r#"[{"name":"files","metadata_pool":"files-meta","metadata_pool_id":2,"data_pool_ids":[3],"data_pools":["files-data"]}]"#;
    const C: &str = "ceph --connect-timeout 10 ";

    struct Env {
        _dir: tempfile::TempDir,
        fake: Arc<FakeRunner>,
        host: CephHost,
        root: std::path::PathBuf,
    }

    fn env() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let fake = Arc::new(FakeRunner::new());
        let paths = CephPaths {
            var_lib_ceph: root.clone(),
            ..CephPaths::default()
        };
        let options = CephOptions {
            wait_step: std::time::Duration::from_millis(1),
            wait_limit: std::time::Duration::from_millis(50),
            ..CephOptions::default()
        };
        let host = CephHost::new(fake.clone(), paths, options);
        Env {
            _dir: dir,
            fake,
            host,
            root,
        }
    }

    impl Env {
        /// 부른 명령 줄(ceph 머리말 없이)
        fn calls(&self) -> Vec<String> {
            self.fake
                .calls()
                .into_iter()
                .map(|l| l.strip_prefix(C).map_or(l.clone(), str::to_string))
                .collect()
        }

        fn reply(&self, args: &str, out: &str) {
            self.fake.reply(&format!("{C}{args}"), CmdOutput::ok(out));
        }

        /// 풀도 파일 시스템도 아직 없고, 만들면 다 되는 클러스터
        fn fresh(&self) {
            self.reply("fs ls", "[]");
            self.reply(
                "osd pool ls detail",
                r#"[{"pool_name":".mgr","size":3,"application_metadata":{"mgr":{}}}]"#,
            );
            self.reply(
                "pg ls-by-pool",
                r#"{"pg_ready":true,"pg_stats":[{"pgid":"2.0","state":"active+clean"}]}"#,
            );
            self.reply("fs status", std::str::from_utf8(STATUS).unwrap());
        }
    }

    fn plan() -> FsPlan {
        FsPlan {
            name: "files".into(),
            size: 2,
            osd_hosts: 2,
            policy: Default::default(),
        }
    }

    #[test]
    fn rbd_caps_name_every_pool_but_the_file_system_ones() {
        let pools = parse_pool_ls(POOLS).unwrap();
        let caps = rbd_caps(&pools, &["byhand".into(), "vms".into()], Some("files"));
        let osd = "profile rbd pool=byhand, profile rbd pool=vms, profile rbd pool=vms2";
        assert_eq!(
            caps,
            [
                ("mon", "profile rbd".to_string()),
                ("osd", osd.to_string()),
                ("mgr", osd.to_string()),
            ]
        );
        // 등록했어도 파일 시스템의 풀은 넣지 않는다. 용도 표시가 없는 풀은 넣고, 권한 글을 깨는 이름은 뺀다.
        let mut pools = pools;
        for (name, app) in [
            ("bare", None),
            ("o", Some("rgw")),
            ("a, allow *", None),
            // `fs new` 전에는 새 파일 시스템의 풀에 표시가 없다.
            ("files-meta", None),
            ("files-data", None),
            // S3를 켜는 도중에는 그 풀에도 표시가 없다.
            (".rgw.root", None),
            ("s3.rgw.buckets.data", None),
        ] {
            let mut p = pools[0].clone();
            p.name = name.into();
            p.applications = app.map(str::to_string).into_iter().collect();
            pools.push(p);
        }
        let registered = ["fs-data".into(), "files-data".into(), "s3.rgw.meta".into()];
        let caps = rbd_caps(&pools, &registered, Some("files"));
        assert_eq!(
            caps[1].1,
            "profile rbd pool=bare, profile rbd pool=vms, profile rbd pool=vms2"
        );
        // 넣을 풀이 없으면 넓은 권한으로 되돌아가지 않는다.
        assert_eq!(
            rbd_caps(&[], &[], Some("files")),
            [("mon", "profile rbd".to_string())]
        );
    }

    /// 파일 시스템 없이 S3만 있어도 게이트웨이의 풀은 넣지 않는다(계획 195).
    #[test]
    fn rbd_caps_without_a_file_system_leave_s3_out() {
        let pool = |name: &str, app: &str| {
            let mut p = parse_pool_ls(POOLS).unwrap().swap_remove(0);
            p.name = name.into();
            p.applications = vec![app.into()];
            p
        };
        let pools = [
            pool("vms", "rbd"),
            pool("files-data", "rbd"),
            pool("s3.rgw.log", "rgw"),
        ];
        let caps = rbd_caps(&pools, &[], None);
        assert_eq!(
            caps[1].1,
            "profile rbd pool=files-data, profile rbd pool=vms"
        );
    }

    #[tokio::test]
    async fn narrowing_changes_every_client_and_reports_a_failure() {
        let e = env();
        e.reply("osd pool ls detail", std::str::from_utf8(POOLS).unwrap());
        let clients = ["client.orbivisor-1".to_string(), "client.orbivisor".into()];
        let narrow = e.host.rbd_client_caps(&[], Some("files")).await.unwrap();
        e.host.narrow_rbd_clients(&clients, &narrow).await.unwrap();
        let caps = "mon profile rbd osd profile rbd pool=vms, profile rbd pool=vms2 \
                    mgr profile rbd pool=vms, profile rbd pool=vms2";
        assert_eq!(
            e.calls(),
            [
                "osd pool ls detail --format json".to_string(),
                format!("auth caps client.orbivisor-1 {caps}"),
                format!("auth caps client.orbivisor {caps}"),
            ]
        );
        e.fake.reply(
            &format!("{C}auth caps"),
            CmdOutput::fail(13, "Error EACCES: access denied"),
        );
        let err = e.host.narrow_rbd_clients(&clients, &narrow).await;
        let err = err.unwrap_err();
        assert!(err.to_string().contains("EACCES"), "{err}");
    }

    #[tokio::test]
    async fn creates_and_removes_an_mds() {
        let e = env();
        e.host.create_mds("node1", Uuid::nil()).await.unwrap();
        let dir = e.root.join("mds/ceph-node1");
        assert_eq!(
            e.calls(),
            [
                format!(
                    "auth get-or-create mds.node1 mon profile mds mgr profile mds mds allow * osd allow * -o {}",
                    dir.join("keyring").display()
                ),
                format!("chown -R ceph:ceph {}", dir.display()),
                "systemctl enable ceph-mds.target".into(),
                "systemctl enable --now ceph-mds@node1".into(),
                "systemctl is-active ceph-mds@node1".into(),
            ]
        );
        assert!(dir.exists());
        let before = e.calls().len();
        e.host.remove_mds("node1").await.unwrap();
        assert_eq!(
            e.calls()[before..],
            [
                "systemctl disable --now ceph-mds@node1",
                "auth del mds.node1"
            ]
        );
        assert!(!dir.exists());
        // 이상한 이름은 명령으로 가지 않는다.
        assert!(e.host.create_mds("../x", Uuid::nil()).await.is_err());
        assert!(e.host.remove_mds("../x").await.is_err());
        assert_eq!(e.calls().len(), before + 2);
    }

    #[tokio::test]
    async fn creates_a_file_system() {
        let e = env();
        e.fresh();
        e.host.create_fs(&plan()).await.unwrap();
        assert_eq!(
            e.calls(),
            [
                "fs ls --format json",
                "osd pool ls detail --format json",
                "osd pool create files-meta",
                "osd pool set files-meta size 2",
                "osd pool create files-data",
                "osd pool set files-data size 2",
                "osd pool set files-data bulk true",
                "osd pool ls detail --format json",
                "osd pool set .mgr size 2",
                "pg ls-by-pool files-meta --format json",
                "pg ls-by-pool files-data --format json",
                "fs new files files-meta files-data",
                "fs status files --format json",
            ]
        );
    }

    /// 앞 Task가 `fs new` 앞이나 뒤에서 멈췄으면 있는 것을 다시 만들지 않는다.
    #[tokio::test]
    async fn creating_a_file_system_resumes() {
        let made = |app: &str| {
            format!(
                r#"[{{"pool_name":".mgr","size":2,"application_metadata":{{"mgr":{{}}}}}},
                {{"pool_name":"files-meta","size":2,"application_metadata":{app}}},
                {{"pool_name":"files-data","size":2,"application_metadata":{app}}}]"#
            )
        };
        let count = |e: &Env, p: &str| e.calls().iter().filter(|c| c.starts_with(p)).count();
        let e = env();
        e.fresh();
        e.reply("osd pool ls detail", &made("{}"));
        e.host.create_fs(&plan()).await.unwrap();
        assert_eq!(count(&e, "osd pool create"), 0);
        assert_eq!(count(&e, "fs new files"), 1);
        let e = env();
        e.fresh();
        e.reply("fs ls", FS_LS);
        e.reply(
            "osd pool ls detail",
            &made(r#"{"cephfs":{"data":"files"}}"#),
        );
        e.host.create_fs(&plan()).await.unwrap();
        assert_eq!(count(&e, "osd pool create"), 0);
        assert_eq!(count(&e, "fs new"), 0);
        // 쓰던 풀의 복제 수와 규칙은 바꾸지 않는다.
        assert_eq!(count(&e, "osd pool set"), 0);
    }

    /// 남의 풀과 다르게 만든 같은 이름의 파일 시스템은 건드리지 않는다. active MDS가 없으면 실패한다.
    #[tokio::test]
    async fn does_not_take_over_other_pools_or_file_systems() {
        let e = env();
        e.fresh();
        e.reply(
            "osd pool ls detail",
            r#"[{"pool_name":"files-data","size":3,"application_metadata":{"rbd":{}}}]"#,
        );
        let err = e.host.create_fs(&plan()).await.unwrap_err().to_string();
        assert!(err.contains("files-data already exists for rbd"), "{err}");
        assert_eq!(e.calls().len(), 2, "{:?}", e.calls());
        let e = env();
        e.fresh();
        e.reply(
            "fs ls",
            r#"[{"name":"files","metadata_pool":"m","data_pools":["d"]}]"#,
        );
        let err = e.host.create_fs(&plan()).await.unwrap_err().to_string();
        assert!(err.contains("file system files already exists"), "{err}");
        assert_eq!(e.calls().len(), 1, "{:?}", e.calls());
        let e = env();
        e.fresh();
        e.reply(
            "fs status",
            r#"{"clients":[],"mdsmap":[{"rank":0,"state":"failed"}],"pools":[]}"#,
        );
        let err = e.host.create_fs(&plan()).await.unwrap_err().to_string();
        assert!(err.contains("metadata server"), "{err}");
    }

    /// 마운트 키는 0600 임시 파일로만 가고, 권한에 스냅샷(`s`)과 제한·배치(`p`)가 없다.
    #[tokio::test]
    async fn the_mount_key_cannot_make_snapshots() {
        struct Peek(
            std::path::PathBuf,
            Arc<std::sync::Mutex<Vec<(String, String)>>>,
        );
        #[async_trait::async_trait]
        impl super::super::runner::CommandRunner for Peek {
            async fn run(&self, cmd: &Cmd) -> Result<CmdOutput, crate::DriverError> {
                let text = std::fs::read_to_string(&self.0).unwrap_or_default();
                self.1.lock().unwrap().push((cmd.line(), text));
                Ok(CmdOutput::default())
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tmp/opl-client-key.keyring");
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let paths = CephPaths {
            var_lib_ceph: dir.path().to_path_buf(),
            ..CephPaths::default()
        };
        let runner = Arc::new(Peek(file.clone(), seen.clone()));
        let host = CephHost::new(runner, paths, CephOptions::default());
        host.import_fs_key(2, "files", "SECRET").await.unwrap();
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert!(!seen[0].0.contains("SECRET"), "{}", seen[0].0);
        assert_eq!(
            seen[0].1,
            "[client.orbivisor-fs-2]\n\tkey = SECRET\n\tcaps mds = \"allow rw fsname=files\"\n\
             \tcaps mon = \"allow r fsname=files\"\n\tcaps osd = \"allow rw tag cephfs data=files\"\n"
        );
        assert!(!file.exists());
    }
}
