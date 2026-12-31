//! Ceph 유지보수 연동과 차례 재시작(계획 130-3)의 노드 쪽 단계: 호스트 단위 `noout`(mon 노드의 admin 키), 이 노드 데몬의
//! 재시작과 꾸러미 올리기, PG가 모두 active+clean이 될 때까지 기다리기.

use super::host::{CephError, CephHost};
use super::install::rpm_name;
use super::json::{CephVersion, parse_monmap, parse_status, parse_version, parse_volume_list};
use super::runner::Cmd;
use crate::distro::Distro;
use orbivisor_types::ceph::{CephDaemon, CephHealth};
use uuid::Uuid;

/// CRUSH 호스트·mon 이름으로 받는 글자(Ceph 이름과 노드 이름 규칙 — 명령 인자로만 쓰지만 이상한 이름은 거절한다)
pub fn valid_ceph_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

impl CephHost {
    /// CRUSH 호스트 `host`의 OSD들에 `noout`을 걸거나(`on`) 푼다(`ceph osd set-group`·`unset-group noout HOST`).
    /// 이미 그렇게 되어 있어도 Ceph가 성공으로 답한다.
    pub async fn noout_group(&self, host: &str, on: bool) -> Result<(), CephError> {
        if !valid_ceph_name(host) {
            return Err(CephError::Command(format!(
                "invalid CRUSH host name {host:?}"
            )));
        }
        let verb = if on { "set-group" } else { "unset-group" };
        self.ceph(&["osd", verb, "noout", host]).await.map(drop)
    }

    /// `ceph status`의 (모든 PG 수, active+clean인 PG 수 — 스크럽 중인 것도)와 health
    pub async fn pg_clean(&self) -> Result<(u64, u64, CephHealth), CephError> {
        let out = self.ceph_json(&["status"]).await?;
        let s = parse_status(&out).map_err(CephError::Command)?;
        let clean = s
            .pgs
            .states
            .iter()
            // `active+clean+scrubbing` 같은 것도 깨끗하다.
            .filter(|(state, _)| state == "active+clean" || state.starts_with("active+clean+"))
            .map(|(_, n)| n)
            .sum();
        Ok((s.pgs.total, clean, s.health))
    }

    /// monmap의 mon이 모두 정족수에 들었는지(`ceph quorum_status`)
    pub async fn quorum_complete(&self) -> Result<bool, CephError> {
        let out = self.ceph_json(&["quorum_status"]).await?;
        let mons = parse_monmap(&out).map_err(CephError::Command)?;
        Ok(!mons.is_empty() && mons.iter().all(|m| m.in_quorum))
    }

    /// 이 노드에 있는 이 클러스터의 OSD id(`ceph-volume lvm list`, 차례대로)
    pub async fn local_osd_ids(&self, fsid: Uuid) -> Result<Vec<u32>, CephError> {
        let Some(out) = self
            .run_optional(&self.volume(&["lvm", "list", "--format", "json"]))
            .await?
        else {
            return Ok(Vec::new());
        };
        let mut ids: Vec<u32> = parse_volume_list(&out.stdout)
            .map_err(CephError::Command)?
            .into_iter()
            .filter(|o| o.cluster_fsid == fsid.to_string())
            .map(|o| o.id)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        Ok(ids)
    }

    /// 데몬 유닛 하나를 다시 켜고 active가 될 때까지 기다린다. OSD는 Ceph에서 up이 될 때까지 기다린다.
    pub async fn restart_daemon(&self, daemon: CephDaemon, name: &str) -> Result<(), CephError> {
        let unit = match daemon {
            CephDaemon::Mon => format!("ceph-mon@{name}"),
            CephDaemon::Mgr => format!("ceph-mgr@{name}"),
            CephDaemon::Osd => format!("ceph-osd@{name}"),
            CephDaemon::Mds => format!("ceph-mds@{name}"),
            CephDaemon::Rgw => format!("ceph-radosgw@{name}"),
        };
        let mut restart = Cmd::new("systemctl", &["restart", &unit]);
        if daemon == CephDaemon::Rgw {
            // 받은 요청을 마치느라 늦게 멈춘다.
            restart = restart.timeout(super::rgw::UNIT_TIMEOUT);
        }
        self.run_ok(&restart).await?;
        match daemon {
            CephDaemon::Osd => {
                let id: u32 = name
                    .parse()
                    .map_err(|_| CephError::Command(format!("invalid OSD id {name:?}")))?;
                self.wait_osd(id).await
            }
            _ => {
                self.wait_unit(
                    &unit,
                    "the daemon to become active",
                    self.options.wait_limit,
                )
                .await
            }
        }
    }

    /// 깔린 Ceph 꾸러미(`packages` 가운데 `ceph`로 시작하는 것과 S3 게이트웨이)를 저장소의 새 판으로 올린다(Debian·Ubuntu는 `apt-get install --only-upgrade`,
    /// RHEL 계열은 `dnf upgrade`). 올린 뒤의 판(`ceph --version`)을 돌려준다. 데몬은 다시 켜지 않는다.
    pub async fn upgrade_packages(&self, packages: &[String]) -> Result<CephVersion, CephError> {
        // Ceph 꾸러미만 올린다(librados·librbd는 의존성으로 따라온다). QEMU·LVM은 이 일로 올리지 않는다.
        let packages: Vec<String> = packages
            .iter()
            .filter(|p| p.starts_with("ceph") || *p == super::rgw::RGW_PACKAGE)
            .cloned()
            .collect();
        // 이름이 없으면 `dnf upgrade`가 호스트 전체를 올린다 — 하지 않는다.
        if packages.is_empty() {
            return Err(CephError::Command(
                "no Ceph package is listed in [ceph] packages; nothing to upgrade".into(),
            ));
        }
        let packages = packages.as_slice();
        match &self.options.distro {
            Distro::Debian => {
                let apt = |args: Vec<String>| {
                    Cmd::new("apt-get", &args)
                        .env("DEBIAN_FRONTEND", "noninteractive")
                        .timeout(self.options.install_timeout)
                };
                self.run_ok(&apt(vec!["update".into(), "-q".into()]))
                    .await?;
                let mut args: Vec<String> = ["install", "-y", "-q", "--only-upgrade"]
                    .iter()
                    .map(|a| a.to_string())
                    .collect();
                args.extend(packages.iter().cloned());
                self.run_ok(&apt(args)).await?;
            }
            Distro::Rhel => {
                let mut args = vec!["-y".to_string(), "-q".into(), "upgrade".into()];
                args.extend(packages.iter().map(|p| rpm_name(p).to_string()));
                self.run_ok(&Cmd::new("dnf", &args).timeout(self.options.install_timeout))
                    .await?;
            }
            other => {
                return Err(CephError::Unsupported(format!(
                    "upgrading Ceph supports Debian/Ubuntu and the RHEL family only; this node runs {}",
                    other.name()
                )));
            }
        }
        self.ceph_version().await
    }

    /// 깔린 Ceph의 판(`ceph --version`)
    pub async fn ceph_version(&self) -> Result<CephVersion, CephError> {
        let out = self.run_ok(&Cmd::new("ceph", &["--version"])).await?;
        let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
        parse_version(&line).ok_or_else(|| {
            CephError::Command(format!("cannot tell the Ceph version from {line:?}"))
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;
    use crate::ceph::host::{CephOptions, CephPaths};
    use crate::ceph::runner::{CmdOutput, FakeRunner};

    const STATUS: &[u8] = include_bytes!("fixtures/status-warn.json");

    fn env(distro: Distro) -> (tempfile::TempDir, Arc<FakeRunner>, CephHost) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paths = CephPaths {
            etc_ceph: root.join("etc/ceph"),
            var_lib_ceph: root.join("var/lib/ceph"),
            client_dir: root.join("etc/orbivisor/ceph"),
            by_id: root.join("dev/disk/by-id"),
            yum_repos: root.join("etc/yum.repos.d"),
        };
        let options = CephOptions {
            any_os: true,
            distro,
            wait_step: Duration::from_millis(1),
            ..CephOptions::default()
        };
        let fake = Arc::new(FakeRunner::new());
        let host = CephHost::new(fake.clone(), paths, options);
        (dir, fake, host)
    }

    #[test]
    fn ceph_names() {
        for ok in ["node1", "ms-kim-vm-1", "a.b_c"] {
            assert!(valid_ceph_name(ok), "{ok}");
        }
        for bad in ["", "-rf", "a b", "a;b", "x\n", &"a".repeat(254)] {
            assert!(!valid_ceph_name(bad), "{bad:?}");
        }
    }

    /// noout은 CRUSH 호스트 단위로 걸고 푼다. 이상한 이름은 명령 없이 거절한다.
    #[tokio::test]
    async fn noout_by_host() {
        let (_d, fake, host) = env(Distro::Debian);
        host.noout_group("ms-kim-vm-1", true).await.unwrap();
        host.noout_group("ms-kim-vm-1", false).await.unwrap();
        assert!(host.noout_group("--all", true).await.is_err());
        assert_eq!(
            fake.calls(),
            [
                "ceph --connect-timeout 10 osd set-group noout ms-kim-vm-1",
                "ceph --connect-timeout 10 osd unset-group noout ms-kim-vm-1",
            ]
        );
    }

    /// PG 수와 active+clean인 수, health
    #[tokio::test]
    async fn counts_clean_placement_groups() {
        let (_d, fake, host) = env(Distro::Debian);
        fake.reply("ceph --connect-timeout 10 status", CmdOutput::ok(STATUS));
        let (total, clean, health) = host.pg_clean().await.unwrap();
        assert!(clean <= total && total > 0, "{total} {clean}");
        assert_eq!(health.status, "HEALTH_WARN");
    }

    /// 꾸러미 올리기: Ceph 꾸러미만. RHEL은 `dnf upgrade`, Debian은 `apt-get install --only-upgrade`
    #[tokio::test]
    async fn upgrades_packages() {
        let (_d, fake, host) = env(Distro::Rhel);
        fake.reply(
            "ceph --version",
            CmdOutput::ok("ceph version 19.2.7 (0000) squid (stable)\n"),
        );
        let packages = vec!["ceph-mon".to_string(), "qemu-block-extra".into()];
        let v = host.upgrade_packages(&packages).await.unwrap();
        assert_eq!(v.release(), "19.2.7 squid");
        assert_eq!(fake.calls()[0], "dnf -y -q upgrade ceph-mon");
        let (_d, fake, host) = env(Distro::Debian);
        fake.reply(
            "ceph --version",
            CmdOutput::ok("ceph version 19.2.7 (0000) squid (stable)\n"),
        );
        // Debian의 S3 게이트웨이 꾸러미는 이름이 `ceph`로 시작하지 않는다(계획 195).
        let packages = [packages, vec!["radosgw".into()]].concat();
        host.upgrade_packages(&packages).await.unwrap();
        assert_eq!(
            fake.calls()[1],
            "apt-get install -y -q --only-upgrade ceph-mon radosgw"
        );
    }
}
