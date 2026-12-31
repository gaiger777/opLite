//! Ceph 수명 관리(계획 130-2)의 노드 쪽 단계: mon 노드에서 하는 관리 일([`CephAdminOp`] — admin 키), OSD 노드에서 하는
//! OSD 멈추기·디스크 지우기, mon·mgr 노드에서 하는 데몬 빼기. 모두 멱등이다(이미 된 일은 건너뜀).

use std::time::{SystemTime, UNIX_EPOCH};

use orbivisor_types::ceph::{CephAdminOp, CephAdminReply, DiskState};
use uuid::Uuid;

use super::host::{CephError, CephHost, ZAP_TIMEOUT, path_str};
use super::json::{VolumeOsd, parse_volume_list};
use super::runner::Cmd;

/// Ceph가 "아직 아니다"로 답하는 종료 코드(EBUSY·EAGAIN — `safe-to-destroy`·`ok-to-stop`·`ok-to-rm`)
fn not_yet(status: i32) -> bool {
    status == 16 || status == 11
}

impl CephHost {
    /// mon 노드에서 관리 일 `op`를 한다(admin 키링). 안전 확인이 "아직"이면 `ok: false`와 Ceph의 까닭이다.
    pub async fn admin(&self, op: &CephAdminOp) -> Result<CephAdminReply, CephError> {
        let ok = |detail: String| CephAdminReply {
            ok: true,
            detail,
            ..Default::default()
        };
        match op {
            CephAdminOp::OsdOut { id } => {
                let id = id.to_string();
                self.ceph(&["osd", "out", &id]).await?;
                Ok(ok(String::new()))
            }
            CephAdminOp::OsdSafeToDestroy { id } => {
                self.check(&["osd", "safe-to-destroy", &id.to_string()])
                    .await
            }
            CephAdminOp::OsdDestroy { id } => {
                let id = id.to_string();
                self.ceph(&["osd", "destroy", &id, "--yes-i-really-mean-it"])
                    .await?;
                Ok(ok(String::new()))
            }
            CephAdminOp::OsdPurge { id } => {
                let id = id.to_string();
                self.ceph(&["osd", "purge", &id, "--yes-i-really-mean-it"])
                    .await?;
                Ok(ok(String::new()))
            }
            CephAdminOp::OsdOkToStop { ids } => {
                if ids.is_empty() {
                    return Ok(ok(String::new()));
                }
                let ids: Vec<String> = ids.iter().map(u32::to_string).collect();
                let mut args = vec!["osd", "ok-to-stop"];
                args.extend(ids.iter().map(String::as_str));
                self.check(&args).await
            }
            CephAdminOp::MonOkToStop { name } => {
                if !super::maintenance::valid_ceph_name(name) {
                    return Err(CephError::Command(format!("invalid monitor name {name:?}")));
                }
                self.check(&["mon", "ok-to-stop", name]).await
            }
            CephAdminOp::MdsOkToStop { name } => {
                if !super::maintenance::valid_ceph_name(name) {
                    return Err(CephError::Command(format!(
                        "invalid metadata server name {name:?}"
                    )));
                }
                self.check(&["mds", "ok-to-stop", name]).await
            }
            CephAdminOp::S3Empty => Ok(match self.s3_buckets().await?.len() {
                0 => ok(String::new()),
                n => CephAdminReply {
                    ok: false,
                    detail: format!("there are still {n} S3 buckets; delete them first"),
                    ..Default::default()
                },
            }),
            CephAdminOp::S3UserCreate { uid } => self.create_s3_user(uid).await,
            CephAdminOp::S3UserKey { uid } => self.s3_user_key(uid).await,
            CephAdminOp::S3UserEnable { uid, on } => {
                self.enable_s3_user(uid, *on).await?;
                Ok(ok(String::new()))
            }
            CephAdminOp::S3UserRemove { uid } => {
                self.remove_s3_user(uid).await?;
                Ok(ok(String::new()))
            }
            CephAdminOp::S3BucketQuota {
                bucket,
                bytes,
                objects,
            } => {
                self.set_s3_quota(bucket, *bytes, *objects).await?;
                Ok(ok(String::new()))
            }
            CephAdminOp::S3Buckets => Ok(CephAdminReply {
                ok: true,
                buckets: self.s3_usage().await?,
                ..Default::default()
            }),
        }
    }

    /// 안전 확인 명령(`safe-to-destroy`·`ok-to-stop`·`ok-to-rm`): 종료 0이면 `ok`, EBUSY·EAGAIN이면 `ok: false`와 stderr의
    /// 첫 줄(`Error EBUSY: ` 머리는 뗀다), 그 밖은 오류다.
    pub async fn check(&self, args: &[&str]) -> Result<CephAdminReply, CephError> {
        let mut all = vec!["--connect-timeout", "10"];
        all.extend(args);
        let out = self.exec(&Cmd::new("ceph", &all)).await?;
        let first = |b: &[u8]| {
            String::from_utf8_lossy(b)
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or_default()
                .to_string()
        };
        if out.success() {
            return Ok(CephAdminReply {
                ok: true,
                detail: first(&out.stdout),
                ..Default::default()
            });
        }
        let err = first(&out.stderr);
        if not_yet(out.status) {
            let detail = err
                .split_once(": ")
                .filter(|(head, _)| head.starts_with("Error E"))
                .map_or(err.as_str(), |(_, rest)| rest)
                .to_string();
            return Ok(CephAdminReply {
                ok: false,
                detail,
                ..Default::default()
            });
        }
        Err(CephError::Command(format!(
            "ceph {}: {}",
            args.join(" "),
            if err.is_empty() {
                format!("exit status {}", out.status)
            } else {
                err
            }
        )))
    }

    /// 이 노드에 있는 이 클러스터의 OSD `id`(`ceph-volume lvm list`). 없으면 None
    pub async fn local_osd(&self, id: u32, fsid: Uuid) -> Result<Option<VolumeOsd>, CephError> {
        let Some(out) = self
            .run_optional(&self.volume(&["lvm", "list", "--format", "json"]))
            .await?
        else {
            return Ok(None);
        };
        Ok(parse_volume_list(&out.stdout)
            .map_err(CephError::Command)?
            .into_iter()
            .find(|o| o.id == id && o.cluster_fsid == fsid.to_string()))
    }

    /// OSD `id`의 유닛을 멈추고 부팅 때 켜지지 않게 한다(이미 멈췄으면 그대로).
    pub async fn stop_osd(&self, id: u32) -> Result<(), CephError> {
        self.run_ok(&Cmd::new(
            "systemctl",
            &["disable", "--now", &format!("ceph-osd@{id}")],
        ))
        .await
        .map(drop)
    }

    /// OSD `id`의 LV·VG를 지우고 그 디스크의 서명을 지운다(`ceph-volume lvm zap --destroy --osd-id ID --osd-fsid FSID`) —
    /// 그 OSD의 장치만 건드린다. 이 노드에 그 OSD의 LV가 없으면(이미 지움, 디스크를 뺌) 아무것도 하지 않고 false다.
    pub async fn zap_osd(&self, id: u32, fsid: Uuid) -> Result<bool, CephError> {
        let Some(osd) = self.local_osd(id, fsid).await? else {
            return Ok(false);
        };
        let id = id.to_string();
        self.run_ok(
            &self
                .volume(&[
                    "lvm",
                    "zap",
                    "--destroy",
                    "--osd-id",
                    &id,
                    "--osd-fsid",
                    &osd.fsid,
                ])
                .timeout(ZAP_TIMEOUT),
        )
        .await?;
        Ok(true)
    }

    /// 이 노드의 mon `name`을 뺀다(Ceph의 monmap에서는 부르는 쪽이 먼저 뺀다): 유닛을 멈추고 끄고, 저장소를
    /// `{dir}.removed-{초}`로 옮긴다(지우지 않는다 — 사람이 확인하고 지운다). 저장소가 없으면 유닛만 멈춘다.
    pub async fn remove_monitor(&self, name: &str) -> Result<(), CephError> {
        self.run_ok(&Cmd::new(
            "systemctl",
            &["disable", "--now", &format!("ceph-mon@{name}")],
        ))
        .await?;
        self.retire_dir(&self.paths.var_lib_ceph.join(format!("mon/ceph-{name}")))
    }

    /// 이 노드의 mgr `name`을 뺀다: 유닛을 멈추고 끄고, 디렉터리를 `{dir}.removed-{초}`로 옮긴다. 키(`ceph auth del`)는
    /// 부르는 쪽이 지운다.
    pub async fn remove_manager(&self, name: &str) -> Result<(), CephError> {
        self.run_ok(&Cmd::new(
            "systemctl",
            &["disable", "--now", &format!("ceph-mgr@{name}")],
        ))
        .await?;
        self.retire_dir(&self.paths.var_lib_ceph.join(format!("mgr/ceph-{name}")))
    }

    /// 이 노드의 OSD `id`가 이미 `device`(경로나 by-id)에 있는지(디스크 바꾸기를 다시 부를 때 새 OSD를 다시 빼지 않게)
    pub async fn osd_on_device(
        &self,
        id: u32,
        fsid: Uuid,
        device: &str,
    ) -> Result<bool, CephError> {
        let path = self.resolve_device(device)?;
        Ok(self
            .local_osd(id, fsid)
            .await?
            .is_some_and(|o| o.devices.contains(&path)))
    }

    /// 새 OSD 디스크 `device`가 지금 쓸 수 있는지(디스크 바꾸기가 옛 OSD를 빼기 전에 — 사이에 디스크가 쓰이게 됐으면 옛
    /// OSD를 건드리지 않고 실패한다). 규칙은 OSD 만들기와 같다.
    pub async fn check_osd_disk(
        &self,
        device: &str,
        wipe: bool,
        fsid: Uuid,
        pool_vgs: &[(String, String)],
    ) -> Result<(), CephError> {
        let disks = self.disks(pool_vgs, Some(fsid)).await?;
        let path = self.resolve_device(device)?;
        let disk = disks
            .iter()
            .find(|d| d.path == path || d.by_id.as_deref() == Some(device))
            .ok_or_else(|| CephError::Command(format!("{device} is not a disk on this node")))?;
        match &disk.state {
            DiskState::InUse { reason } => Err(CephError::Command(format!(
                "{} cannot hold an OSD: {reason}",
                disk.path
            ))),
            DiskState::Wipeable { reasons } if !wipe => Err(CephError::Command(format!(
                "{} is not empty ({}); pass wipe to erase it",
                disk.path,
                reasons.join(", ")
            ))),
            _ => Ok(()),
        }
    }

    /// 이 노드에 이 클러스터의 OSD가 하나라도 있는지(`ceph-volume lvm list`)
    pub async fn has_local_osds(&self, fsid: Uuid) -> Result<bool, CephError> {
        let Some(out) = self
            .run_optional(&self.volume(&["lvm", "list", "--format", "json"]))
            .await?
        else {
            return Ok(false);
        };
        Ok(parse_volume_list(&out.stdout)
            .map_err(CephError::Command)?
            .iter()
            .any(|o| o.cluster_fsid == fsid.to_string()))
    }

    /// admin 키링을 지운다(mon·mgr을 모두 뺀 노드 — admin 키는 mon·mgr 노드에만 둔다). 없으면 그대로
    pub fn remove_admin_keyring(&self) -> Result<(), CephError> {
        let path = self.paths.etc_ceph.join("ceph.client.admin.keyring");
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(CephError::Io(
                std::io::Error::new(e.kind(), format!("{}: {e}", path.display())),
            )),
            _ => Ok(()),
        }
    }

    pub(super) fn retire_dir(&self, dir: &std::path::Path) -> Result<(), CephError> {
        if !dir.exists() {
            return Ok(());
        }
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let to = format!("{}.removed-{secs}", path_str(dir));
        std::fs::rename(dir, &to).map_err(|e| {
            CephError::Io(std::io::Error::new(
                e.kind(),
                format!("{} -> {to}: {e}", dir.display()),
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;
    use crate::ceph::host::{CephOptions, CephPaths};
    use crate::ceph::runner::{CmdOutput, FakeRunner};

    const FSID: &str = "18796e2f-112c-44cf-9d48-09f825f0a14b";

    fn env() -> (tempfile::TempDir, PathBuf, Arc<FakeRunner>, CephHost) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let paths = CephPaths {
            etc_ceph: root.join("etc/ceph"),
            var_lib_ceph: root.join("var/lib/ceph"),
            client_dir: root.join("etc/orbivisor/ceph"),
            by_id: root.join("dev/disk/by-id"),
            yum_repos: root.join("etc/yum.repos.d"),
        };
        let options = CephOptions {
            any_os: true,
            wait_step: Duration::from_millis(1),
            ..CephOptions::default()
        };
        let fake = Arc::new(FakeRunner::new());
        let host = CephHost::new(fake.clone(), paths, options);
        (dir, root, fake, host)
    }

    /// 관리 일은 정해 둔 명령 하나씩이다. 안전 확인의 EBUSY는 `ok: false`와 까닭, 다른 실패는 오류다.
    #[tokio::test]
    async fn admin_operations_run_fixed_commands() {
        let (_d, _r, fake, host) = env();
        fake.reply(
            "ceph --connect-timeout 10 osd safe-to-destroy 3",
            CmdOutput {
                status: 16,
                stdout: Vec::new(),
                stderr: b"Error EBUSY: OSD(s) 3 have 12 pgs currently mapped to them. \n".to_vec(),
            },
        );
        for op in [
            CephAdminOp::OsdOut { id: 3 },
            CephAdminOp::OsdDestroy { id: 3 },
            CephAdminOp::OsdPurge { id: 3 },
        ] {
            assert!(host.admin(&op).await.unwrap().ok);
        }
        let r = host
            .admin(&CephAdminOp::OsdSafeToDestroy { id: 3 })
            .await
            .unwrap();
        assert_eq!(
            r,
            CephAdminReply {
                ok: false,
                detail: "OSD(s) 3 have 12 pgs currently mapped to them.".into(),
                ..Default::default()
            }
        );
        assert_eq!(
            fake.calls(),
            [
                "ceph --connect-timeout 10 osd out 3",
                "ceph --connect-timeout 10 osd destroy 3 --yes-i-really-mean-it",
                "ceph --connect-timeout 10 osd purge 3 --yes-i-really-mean-it",
                "ceph --connect-timeout 10 osd safe-to-destroy 3",
            ]
        );
        fake.reply(
            "ceph --connect-timeout 10 osd safe-to-destroy 3",
            CmdOutput::ok("OSD(s) 3 are safe to destroy without reducing data durability.\n"),
        );
        let r = host
            .admin(&CephAdminOp::OsdSafeToDestroy { id: 3 })
            .await
            .unwrap();
        assert!(r.ok && r.detail.starts_with("OSD(s) 3 are safe"), "{r:?}");
        fake.reply(
            "ceph --connect-timeout 10 osd purge",
            CmdOutput::fail(2, "Error ENOENT: osd.9 does not exist\n"),
        );
        let err = host
            .admin(&CephAdminOp::OsdPurge { id: 9 })
            .await
            .unwrap_err();
        assert!(err.to_string().contains("osd.9 does not exist"), "{err}");
        fake.reply(
            "ceph --connect-timeout 10 mon ok-to-rm",
            CmdOutput::fail(1, "Error EPERM: nope\n"),
        );
        assert!(host.check(&["mon", "ok-to-rm", "a"]).await.is_err());
    }

    /// OSD 지우기는 그 OSD의 id·fsid로만 한다. 이 노드에 그 OSD의 LV가 없으면 건너뛴다.
    #[tokio::test]
    async fn zaps_only_the_removed_osd() {
        let (_d, _r, fake, host) = env();
        let fsid: Uuid = FSID.parse().unwrap();
        fake.reply(
            "ceph-volume lvm list",
            CmdOutput::ok(format!(
                r#"{{"3":[{{"type":"block","devices":["/dev/sdb"],"tags":{{"ceph.osd_fsid":"aaaa","ceph.cluster_fsid":"{FSID}"}}}}]}}"#
            )),
        );
        assert!(host.zap_osd(3, fsid).await.unwrap());
        assert!(!host.zap_osd(4, fsid).await.unwrap());
        assert_eq!(
            fake.calls()
                .into_iter()
                .filter(|c| c.contains("zap"))
                .collect::<Vec<_>>(),
            ["ceph-volume lvm zap --destroy --osd-id 3 --osd-fsid aaaa"]
        );
        host.stop_osd(3).await.unwrap();
        assert_eq!(
            fake.calls().last().unwrap(),
            "systemctl disable --now ceph-osd@3"
        );
    }

    /// mon·mgr 빼기는 유닛을 멈추고 디렉터리를 지우지 않고 옮긴다(없으면 유닛만).
    #[tokio::test]
    async fn removes_monitor_and_manager_daemons() {
        let (_d, root, fake, host) = env();
        let mon = root.join("var/lib/ceph/mon/ceph-node2");
        std::fs::create_dir_all(&mon).unwrap();
        std::fs::write(mon.join("keyring"), "k").unwrap();
        host.remove_monitor("node2").await.unwrap();
        assert!(!mon.exists());
        let moved: Vec<String> = std::fs::read_dir(root.join("var/lib/ceph/mon"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(moved.len(), 1);
        assert!(moved[0].starts_with("ceph-node2.removed-"), "{moved:?}");
        host.remove_manager("node2").await.unwrap();
        assert_eq!(
            fake.calls(),
            [
                "systemctl disable --now ceph-mon@node2",
                "systemctl disable --now ceph-mgr@node2",
            ]
        );
    }
}
