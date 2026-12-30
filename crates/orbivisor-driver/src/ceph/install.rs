//! RHEL 계열(Rocky·Alma) 노드의 Ceph 꾸러미 설치(dnf)와 firewalld 열기(계획 130-1). el10 aarch64·x86_64의 Ceph는
//! CentOS Storage SIG(`centos-release-ceph-squid`, Rocky·Alma extras)에 있고 그 의존성(tcmalloc·liboath·thrift·arrow)은
//! EPEL에 있다. download.ceph.com은 el9까지다.

use std::net::IpAddr;

use super::host::{CephError, CephHost, path_str, write_file};
use super::runner::Cmd;

/// RHEL 계열에서 Ceph 꾸러미가 빠졌을 때 먼저 까는 저장소 꾸러미의 기본(Rocky·Alma extras에 있다)
pub const RHEL_REPO_PACKAGES: &[&str] = &["epel-release", "centos-release-ceph-squid"];
/// `[ceph] repo_url`로 Orbivisor가 쓰는 저장소 파일 이름
pub const REPO_FILE: &str = "orbivisor-ceph.repo";
/// 데몬 노드에서 여는 firewalld 서비스: mon(3300·6789/tcp)
pub const FIREWALL_MON: &str = "ceph-mon";
/// 데몬 노드에서 여는 firewalld 서비스: mgr·OSD(6800-7300/tcp)
pub const FIREWALL_DAEMONS: &str = "ceph";

/// Debian 꾸러미 이름(`[ceph] packages`)을 RHEL 계열 이름으로: QEMU의 rbd 블록 드라이버는 `qemu-block-extra` 대신
/// `qemu-kvm-block-rbd`, S3 게이트웨이는 `ceph-radosgw`다. 나머지(ceph-mon·ceph-volume·ceph-common·lvm2 …)는 이름이 같다.
pub fn rpm_name(package: &str) -> &str {
    match package {
        "qemu-block-extra" => "qemu-kvm-block-rbd",
        super::rgw::RGW_PACKAGE => "ceph-radosgw",
        p => p,
    }
}

/// `[ceph] repo_url`의 저장소 파일(`gpgcheck=1` — 서명 키 없는 저장소는 쓰지 않는다)
pub fn render_repo(url: &str, gpgkey: &str) -> String {
    format!(
        "# managed by orbivisord; edits are overwritten\n[orbivisor-ceph]\nname=Ceph for Orbivisor\n\
         baseurl={url}\nenabled=1\ngpgcheck=1\nsslverify=1\ngpgkey={gpgkey}\n"
    )
}

/// `[ceph] repo_url`·`repo_gpgkey`가 쓸 만한지: 주소는 `https://`, 키는 `https://`나 `file:///`이고 줄바꿈·빈칸이 없다.
/// 키 없는 주소와 사용자 정보(`user:pass@`)가 든 주소는 받지 않는다(저장소 파일은 누구나 읽고 오류에 주소가 보인다).
pub fn check_repo(url: Option<&str>, gpgkey: Option<&str>) -> Result<(), String> {
    let clean = |s: &str| !s.is_empty() && !s.chars().any(|c| c.is_whitespace() || c.is_control());
    match (url, gpgkey) {
        (None, None) => Ok(()),
        (None, Some(_)) => Err("ceph.repo_gpgkey needs ceph.repo_url".into()),
        (Some(_), None) => Err(
            "ceph.repo_url needs ceph.repo_gpgkey (packages are always signature-checked)".into(),
        ),
        (Some(u), Some(k)) => {
            if !(u.starts_with("https://") && clean(u)) {
                return Err(format!("ceph.repo_url must be an https:// URL (got {u:?})"));
            }
            let authority = u["https://".len()..].split('/').next().unwrap_or_default();
            if authority.contains('@') {
                return Err(
                    "ceph.repo_url must not carry a user name or password; use a mirror that \
                     needs no login"
                        .into(),
                );
            }
            if !((k.starts_with("https://") || k.starts_with("file:///")) && clean(k)) {
                return Err(format!(
                    "ceph.repo_gpgkey must be an https:// or file:/// URL (got {k:?})"
                ));
            }
            Ok(())
        }
    }
}

impl CephHost {
    /// RHEL 계열: `packages`(Debian 이름 — [`rpm_name`]으로 바꿈) 가운데 깔리지 않은 것만 `dnf install`한다. 빠진 것이
    /// 있으면 먼저 저장소를 갖춘다([`ensure_repo`](Self::ensure_repo)).
    pub(super) async fn dnf_install(&self, packages: &[String]) -> Result<(), CephError> {
        let wanted: Vec<String> = packages.iter().map(|p| rpm_name(p).to_string()).collect();
        let missing = self.rpm_missing(&wanted).await?;
        if missing.is_empty() {
            return Ok(());
        }
        self.ensure_repo().await?;
        let mut args = vec!["-y".to_string(), "-q".into(), "install".into()];
        args.extend(missing);
        self.run_ok(&Cmd::new("dnf", &args).timeout(self.options.install_timeout))
            .await?;
        Ok(())
    }

    /// `rpm -q`가 깔렸다고 보이지 않는 꾸러미(차례 그대로)
    async fn rpm_missing(&self, packages: &[String]) -> Result<Vec<String>, CephError> {
        if packages.is_empty() {
            return Ok(Vec::new());
        }
        let mut args = vec!["-q".to_string(), "--qf".into(), "%{NAME}\n".into()];
        args.extend(packages.iter().cloned());
        // 깔리지 않은 것이 있으면 종료 1이고 그 줄은 "package X is not installed"다.
        let out = self.exec(&Cmd::new("rpm", &args)).await?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        let installed: Vec<&str> = stdout.lines().map(str::trim).collect();
        Ok(packages
            .iter()
            .filter(|p| !installed.contains(&p.as_str()))
            .cloned()
            .collect())
    }

    /// Ceph 저장소를 갖춘다: `repo_url`이 있으면 저장소 파일을 쓰고, 없으면 빠진 저장소 꾸러미(`repo_packages`)를 깐다.
    async fn ensure_repo(&self) -> Result<(), CephError> {
        if let Some(url) = &self.options.repo_url {
            let gpgkey = self.options.repo_gpgkey.as_deref().unwrap_or_default();
            check_repo(Some(url), Some(gpgkey)).map_err(CephError::Unsupported)?;
            write_file(
                &self.paths.yum_repos.join(REPO_FILE),
                render_repo(url, gpgkey).as_bytes(),
                0o644,
            )?;
            return Ok(());
        }
        let missing = self.rpm_missing(&self.options.repo_packages).await?;
        if missing.is_empty() {
            return Ok(());
        }
        let mut args = vec!["-y".to_string(), "-q".into(), "install".into()];
        args.extend(missing);
        self.run_ok(&Cmd::new("dnf", &args).timeout(self.options.install_timeout))
            .await
            .map_err(|e| {
                CephError::Command(format!(
                    "cannot add the Ceph repository ({}): {e}; set [ceph] repo_url and repo_gpgkey, \
                     or add a Ceph repository by hand",
                    self.options.repo_packages.join(" ")
                ))
            })?;
        Ok(())
    }

    /// firewalld가 돌면 `addr`(이 노드의 Ceph public 망 주소)가 있는 인터페이스의 영역(인터페이스에 영역이 없으면 그것이 쓰는 기본
    /// 영역)에 서비스
    /// `services`(`ceph-mon`·`ceph`, 포트는 `443/tcp` 꼴)를 영구로, 그리고 지금 연다. 이미 열려 있거나 firewalld가 없거나 돌지 않거나 영역이
    /// 모두 받으면(`trusted`·`ACCEPT`) 아무것도 하지 않는다. 그 주소의 인터페이스가 없으면 엉뚱한(바깥) 영역을 열지 않도록
    /// 아무것도 하지 않는다. 연 서비스를 돌려준다. 다른 규칙은 건드리지 않는다.
    pub async fn open_firewall(
        &self,
        services: &[&str],
        addr: IpAddr,
    ) -> Result<Vec<String>, CephError> {
        let zone = self.open_zone(services, addr).await?;
        Ok(zone.map(|(_, opened)| opened).unwrap_or_default())
    }

    async fn firewall_running(&self) -> bool {
        self.runner
            .run(&Cmd::new("firewall-cmd", &["--state"]))
            .await
            .is_ok_and(|o| o.success() && String::from_utf8_lossy(&o.stdout).trim() == "running")
    }

    /// [`open_firewall`](Self::open_firewall)과 같고, 영역의 이름과 새로 연 것을 돌려준다. 열 것이 없는 영역이면 None
    pub async fn open_zone(
        &self,
        services: &[&str],
        addr: IpAddr,
    ) -> Result<Option<(String, Vec<String>)>, CephError> {
        if !self.firewall_running().await {
            return Ok(None);
        }
        let Some(zone) = self.firewall_zone(addr).await? else {
            return Ok(None);
        };
        let zone_arg = format!("--zone={zone}");
        let target = self
            .exec(&Cmd::new(
                "firewall-cmd",
                &["--permanent", zone_arg.as_str(), "--get-target"],
            ))
            .await?;
        if zone == "trusted" || String::from_utf8_lossy(&target.stdout).trim() == "ACCEPT" {
            return Ok(None);
        }
        let mut opened = Vec::new();
        for service in services {
            let kind = if service.contains('/') {
                "port"
            } else {
                "service"
            };
            let query = format!("--query-{kind}={service}");
            let add = format!("--add-{kind}={service}");
            let permanent = self
                .exec(&Cmd::new(
                    "firewall-cmd",
                    &["--permanent", zone_arg.as_str(), query.as_str()],
                ))
                .await?
                .success();
            let now = self
                .exec(&Cmd::new(
                    "firewall-cmd",
                    &[zone_arg.as_str(), query.as_str()],
                ))
                .await?
                .success();
            if !permanent {
                self.run_ok(&Cmd::new(
                    "firewall-cmd",
                    &["--permanent", zone_arg.as_str(), add.as_str()],
                ))
                .await?;
            }
            if !now {
                self.run_ok(&Cmd::new(
                    "firewall-cmd",
                    &[zone_arg.as_str(), add.as_str()],
                ))
                .await?;
            }
            if !permanent || !now {
                opened.push(service.to_string());
            }
        }
        Ok(Some((zone, opened)))
    }

    /// [`open_zone`](Self::open_zone)이 영역 `zone`에 연 포트(`443/tcp`)를 닫는다. 이미 닫혔거나 없어진 영역이면 그대로 둔다.
    pub async fn close_port(&self, zone: &str, port: &str) -> Result<(), CephError> {
        if !self.firewall_running().await {
            return Ok(());
        }
        let (zone, remove) = (format!("--zone={zone}"), format!("--remove-port={port}"));
        for args in [
            &["--permanent", zone.as_str(), remove.as_str()][..],
            &[zone.as_str(), remove.as_str()],
        ] {
            let out = self.exec(&Cmd::new("firewall-cmd", args)).await?;
            let why = String::from_utf8_lossy(&out.stderr);
            if !out.success() && !why.contains("INVALID_ZONE") {
                return Err(CephError::Command(format!(
                    "cannot close {port} in firewalld: {}",
                    why.trim()
                )));
            }
        }
        Ok(())
    }

    /// 이 노드의 인터페이스마다의 IPv4 주소
    pub async fn addresses(&self) -> Result<Vec<(String, crate::vip::VipAddress)>, CephError> {
        let out = self
            .run_ok(&Cmd::new("ip", crate::vip::LIST_ADDRESSES))
            .await?;
        Ok(crate::vip::parse_addresses(&String::from_utf8_lossy(
            &out.stdout,
        )))
    }

    /// `addr`가 있는 인터페이스의 firewalld 영역(영역이 없는 인터페이스는 기본 영역). 그런 인터페이스가 없으면 None
    async fn firewall_zone(&self, addr: IpAddr) -> Result<Option<String>, CephError> {
        let addrs = self.exec(&Cmd::new("ip", &["-o", "addr", "show"])).await?;
        let Some(iface) =
            crate::ovn::host::interface_of(&String::from_utf8_lossy(&addrs.stdout), addr)
        else {
            return Ok(None);
        };
        let arg = format!("--get-zone-of-interface={iface}");
        let out = self
            .exec(&Cmd::new("firewall-cmd", &[arg.as_str()]))
            .await?;
        let zone = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if out.success() && !zone.is_empty() {
            return Ok(Some(zone));
        }
        let out = self
            .run_ok(&Cmd::new("firewall-cmd", &["--get-default-zone"]))
            .await?;
        let zone = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if zone.is_empty() {
            return Err(CephError::Command(
                "firewall-cmd --get-default-zone printed nothing".into(),
            ));
        }
        Ok(Some(zone))
    }

    /// 저장소 파일 경로(시험용)
    pub fn repo_file(&self) -> String {
        path_str(&self.paths.yum_repos.join(REPO_FILE))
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
    use crate::distro::Distro;

    const VERSION: &str =
        "ceph version 19.2.7 (5b6c6b7f0bb7a0d4b1a8d9b5f0e9b4b9c1a2b3c4) squid (stable)\n";

    struct Env {
        _dir: tempfile::TempDir,
        root: PathBuf,
        fake: Arc<FakeRunner>,
        host: CephHost,
    }

    fn env(change: impl FnOnce(&mut CephOptions)) -> Env {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let paths = CephPaths {
            etc_ceph: root.join("etc/ceph"),
            var_lib_ceph: root.join("var/lib/ceph"),
            client_dir: root.join("etc/orbivisor/ceph"),
            by_id: root.join("dev/disk/by-id"),
            yum_repos: root.join("etc/yum.repos.d"),
        };
        let mut options = CephOptions {
            any_os: true,
            distro: Distro::Rhel,
            install_timeout: Duration::from_secs(99),
            ..CephOptions::default()
        };
        change(&mut options);
        let fake = Arc::new(FakeRunner::new());
        let host = CephHost::new(fake.clone(), paths, options);
        Env {
            _dir: dir,
            root,
            fake,
            host,
        }
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// 다 깔려 있으면 dnf를 부르지 않는다. Debian 이름은 RHEL 이름으로 묻는다.
    #[tokio::test]
    async fn rhel_skips_dnf_when_everything_is_installed() {
        let e = env(|_| {});
        e.fake
            .reply("rpm -q", CmdOutput::ok("ceph-common\nqemu-kvm-block-rbd\n"));
        e.fake.reply("ceph --version", CmdOutput::ok(VERSION));
        let v = e
            .host
            .ensure_packages(&strings(&["ceph-common", "qemu-block-extra"]))
            .await
            .unwrap();
        assert_eq!(v.release(), "19.2.7 squid");
        assert_eq!(
            e.fake.calls(),
            [
                "rpm -q --qf %{NAME}\n ceph-common qemu-kvm-block-rbd",
                "ceph --version"
            ]
        );
    }

    /// 빠진 것이 있으면 빠진 저장소 꾸러미(EPEL·Storage SIG)부터 깔고 빠진 Ceph 꾸러미만 깐다(설치 한도).
    #[tokio::test]
    async fn rhel_adds_the_repository_then_installs_the_missing_packages() {
        let e = env(|_| {});
        e.fake.reply_seq(
            "rpm -q --qf %{NAME}\n ceph-mon",
            vec![CmdOutput {
                status: 1,
                stdout: b"package ceph-mon is not installed\nlvm2\npackage ceph-volume is not installed\n"
                    .to_vec(),
                stderr: Vec::new(),
            }],
        );
        e.fake.reply(
            "rpm -q --qf %{NAME}\n epel-release",
            CmdOutput {
                status: 1,
                stdout: b"epel-release\npackage centos-release-ceph-squid is not installed\n"
                    .to_vec(),
                stderr: Vec::new(),
            },
        );
        e.fake.reply("ceph --version", CmdOutput::ok(VERSION));
        e.host
            .ensure_packages(&strings(&["ceph-mon", "lvm2", "ceph-volume"]))
            .await
            .unwrap();
        assert_eq!(
            e.fake.calls(),
            [
                "rpm -q --qf %{NAME}\n ceph-mon lvm2 ceph-volume",
                "rpm -q --qf %{NAME}\n epel-release centos-release-ceph-squid",
                "dnf -y -q install centos-release-ceph-squid",
                "dnf -y -q install ceph-mon ceph-volume",
                "ceph --version",
            ]
        );
        for cmd in e.fake.commands().iter().filter(|c| c.program == "dnf") {
            assert_eq!(cmd.timeout, Duration::from_secs(99));
        }
    }

    /// `repo_url`이면 저장소 꾸러미 대신 `gpgcheck=1` 저장소 파일을 쓴다. 저장소 꾸러미를 깔지 못하면 그 이유와 고칠 길.
    #[tokio::test]
    async fn rhel_repository_file_and_repository_failures() {
        let e = env(|o| {
            o.repo_url = Some("https://download.ceph.com/rpm-squid/el9/$basearch".into());
            o.repo_gpgkey = Some("https://download.ceph.com/keys/release.asc".into());
        });
        e.fake.reply(
            "rpm -q",
            CmdOutput {
                status: 1,
                stdout: b"package ceph-common is not installed\n".to_vec(),
                stderr: Vec::new(),
            },
        );
        e.fake.reply("ceph --version", CmdOutput::ok(VERSION));
        e.host
            .ensure_packages(&strings(&["ceph-common"]))
            .await
            .unwrap();
        let text =
            std::fs::read_to_string(e.root.join("etc/yum.repos.d/orbivisor-ceph.repo")).unwrap();
        assert!(text.contains("baseurl=https://download.ceph.com/rpm-squid/el9/$basearch\n"));
        assert!(text.contains(
            "gpgcheck=1\nsslverify=1\ngpgkey=https://download.ceph.com/keys/release.asc\n"
        ));
        assert_eq!(
            e.host.repo_file(),
            e.root
                .join("etc/yum.repos.d/orbivisor-ceph.repo")
                .to_string_lossy()
        );
        assert_eq!(
            e.fake.calls(),
            [
                "rpm -q --qf %{NAME}\n ceph-common",
                "dnf -y -q install ceph-common",
                "ceph --version",
            ]
        );

        let e = env(|_| {});
        e.fake.reply(
            "rpm -q",
            CmdOutput {
                status: 1,
                stdout: b"package x is not installed\n".to_vec(),
                stderr: Vec::new(),
            },
        );
        e.fake.reply(
            "dnf -y -q install epel-release",
            CmdOutput::fail(1, "Error: Unable to find a match: epel-release\n"),
        );
        let err = e
            .host
            .ensure_packages(&strings(&["ceph-common"]))
            .await
            .unwrap_err();
        assert!(
            err.to_string().starts_with(
                "cannot add the Ceph repository (epel-release centos-release-ceph-squid): dnf -y -q \
                 install epel-release centos-release-ceph-squid failed: Error: Unable to find a match"
            ),
            "{err}"
        );
    }

    /// Debian도 RHEL도 아닌 배포판은 명령 없이 거절한다.
    #[tokio::test]
    async fn other_distributions_are_refused() {
        let e = env(|o| o.distro = Distro::Other("arch".into()));
        let err = e
            .host
            .ensure_packages(&strings(&["ceph-common"]))
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "Ceph setup supports Debian/Ubuntu and the RHEL family (Rocky, Alma) only; this node \
             runs arch"
        );
        assert!(e.fake.calls().is_empty());
    }

    #[test]
    fn repository_settings_are_checked() {
        assert!(check_repo(None, None).is_ok());
        assert!(
            check_repo(
                Some("https://mirror.example/ceph/el10/$basearch"),
                Some("file:///etc/pki/rpm-gpg/RPM-GPG-KEY-ceph")
            )
            .is_ok()
        );
        for (url, key, want) in [
            (Some("https://x"), None, "needs ceph.repo_gpgkey"),
            (None, Some("https://k"), "needs ceph.repo_url"),
            (
                Some("http://x"),
                Some("https://k"),
                "must be an https:// URL",
            ),
            (
                Some("https://x y"),
                Some("https://k"),
                "must be an https:// URL",
            ),
            (Some("https://x"), Some("http://k"), "repo_gpgkey must be"),
            (
                Some("https://user:secret@mirror/ceph"),
                Some("https://k"),
                "must not carry a user name",
            ),
            (
                Some("https://x\nexclude=*"),
                Some("https://k"),
                "must be an https:// URL",
            ),
        ] {
            let err = check_repo(url, key).unwrap_err();
            assert!(err.contains(want), "{url:?} {key:?}: {err}");
        }
        assert_eq!(rpm_name("qemu-block-extra"), "qemu-kvm-block-rbd");
        assert_eq!(rpm_name("ceph-volume"), "ceph-volume");
    }

    /// firewalld가 돌면 public 망 주소의 인터페이스 영역에 빠진 서비스만 영구·지금 둘 다 연다. 없거나 꺼져 있거나 trusted
    /// 영역이면 아무것도 하지 않는다.
    #[tokio::test]
    async fn opens_ceph_services_in_firewalld() {
        let e = env(|_| {});
        e.fake
            .reply("firewall-cmd --state", CmdOutput::ok("running\n"));
        e.fake.reply(
            "ip -o addr show",
            CmdOutput::ok(
                "1: lo    inet 127.0.0.1/8 scope host lo\n\
                 3: vmbr0    inet 192.168.0.181/24 brd 192.168.0.255 scope global vmbr0\n",
            ),
        );
        e.fake.reply(
            "firewall-cmd --get-zone-of-interface=vmbr0",
            CmdOutput::ok("public\n"),
        );
        e.fake.reply(
            "firewall-cmd --permanent --zone=public --get-target",
            CmdOutput::ok("default\n"),
        );
        // ceph-mon은 영구로만 열려 있고, ceph는 어디에도 없다.
        e.fake.reply(
            "firewall-cmd --permanent --zone=public --query-service=ceph-mon",
            CmdOutput::ok("yes\n"),
        );
        e.fake.reply(
            "firewall-cmd --zone=public --query-service",
            CmdOutput::fail(1, ""),
        );
        e.fake.reply(
            "firewall-cmd --permanent --zone=public --query-service=ceph",
            CmdOutput::fail(1, ""),
        );
        let opened = e
            .host
            .open_firewall(
                &[FIREWALL_MON, FIREWALL_DAEMONS],
                "192.168.0.181".parse().unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(opened, ["ceph-mon", "ceph"]);
        let adds: Vec<String> = e
            .fake
            .calls()
            .into_iter()
            .filter(|c| c.contains("--add-service"))
            .collect();
        assert_eq!(
            adds,
            [
                "firewall-cmd --zone=public --add-service=ceph-mon",
                "firewall-cmd --permanent --zone=public --add-service=ceph",
                "firewall-cmd --zone=public --add-service=ceph",
            ]
        );

        // 포트도 연다(S3 게이트웨이, 계획 195).
        e.fake.reply(
            "firewall-cmd --permanent --zone=public --query-port",
            CmdOutput::fail(1, ""),
        );
        e.fake.reply(
            "firewall-cmd --zone=public --query-port",
            CmdOutput::fail(1, ""),
        );
        let addr = "192.168.0.181".parse().unwrap();
        assert_eq!(
            e.host.open_firewall(&["443/tcp"], addr).await.unwrap(),
            ["443/tcp"]
        );
        let calls = e.fake.calls();
        assert_eq!(
            calls[calls.len() - 2..],
            [
                "firewall-cmd --permanent --zone=public --add-port=443/tcp",
                "firewall-cmd --zone=public --add-port=443/tcp",
            ]
        );
        // 연 것을 닫는다. 그사이 없어진 영역은 닫을 것이 없다.
        let zone = e.host.open_zone(&["443/tcp"], addr).await.unwrap();
        assert_eq!(zone, Some(("public".into(), vec!["443/tcp".into()])));
        e.host.close_port("public", "443/tcp").await.unwrap();
        let calls = e.fake.calls();
        assert_eq!(
            calls[calls.len() - 2..],
            [
                "firewall-cmd --permanent --zone=public --remove-port=443/tcp",
                "firewall-cmd --zone=public --remove-port=443/tcp",
            ]
        );
        let gone = CmdOutput::fail(112, "Error: INVALID_ZONE: old");
        e.fake
            .reply("firewall-cmd --permanent --zone=old", gone.clone());
        e.fake.reply("firewall-cmd --zone=old", gone);
        e.host.close_port("old", "443/tcp").await.unwrap();
        let busy = CmdOutput::fail(1, "Error: ALREADY_LOCKED");
        e.fake.reply("firewall-cmd --zone=busy", busy);
        let err = e.host.close_port("busy", "443/tcp").await.unwrap_err();
        assert!(err.to_string().contains("ALREADY_LOCKED"), "{err}");

        // 꺼진 firewalld·trusted 영역
        let e = env(|_| {});
        e.fake
            .reply("firewall-cmd --state", CmdOutput::fail(252, "not running"));
        let addr = "10.0.0.1".parse().unwrap();
        assert!(
            e.host
                .open_firewall(&[FIREWALL_MON], addr)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(e.fake.calls(), ["firewall-cmd --state"]);
        let e = env(|_| {});
        e.fake
            .reply("firewall-cmd --state", CmdOutput::ok("running\n"));
        // 그 주소의 인터페이스가 없으면 아무 영역도 열지 않는다.
        assert!(
            e.host
                .open_firewall(&[FIREWALL_MON], addr)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(!e.fake.calls().iter().any(|c| c.contains("zone")));
        e.fake.reply(
            "ip -o addr show",
            CmdOutput::ok("2: eth1    inet 10.0.0.1/24 brd 10.0.0.255 scope global eth1\n"),
        );
        e.fake.reply(
            "firewall-cmd --get-default-zone",
            CmdOutput::ok("trusted\n"),
        );
        assert!(
            e.host
                .open_firewall(&[FIREWALL_MON], addr)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(!e.fake.calls().iter().any(|c| c.contains("--add-service")));
    }
}
