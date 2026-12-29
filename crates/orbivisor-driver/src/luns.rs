//! 노드에 보이는 SAN LUN과 그 위의 공유 볼륨 그룹(계획 181).
//!
//! 노드의 로컬 디스크는 목록에 넣지 않는다: 여기 보이는 것만 볼륨 그룹으로 만들 수 있다. 비어 있지 않은 LUN은 언제나 거절하고
//! 지우지 않는다.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use orbivisor_types::san::{LunContent, SanLun, clean_text};
use serde::Deserialize;

use crate::ceph::{BlockDevice, Cmd, CmdOutput, parse_lsblk};
use crate::san::{SanHost, failure};

const LSBLK: &str =
    "NAME,KNAME,TYPE,SIZE,RO,RM,ROTA,MODEL,SERIAL,WWN,FSTYPE,PTTYPE,MOUNTPOINTS,PKNAME";
/// 서명이 없어도 이만큼에 0이 아닌 바이트가 있으면 비어 있지 않다고 본다.
const HEAD_BYTES: u64 = 1 << 20;
/// `vgcreate --shared`는 sanlock 임대 자리를 만드느라 오래 걸릴 수 있다.
const VGCREATE_TIMEOUT: Duration = Duration::from_secs(600);
/// 켠 multipathd가 경로를 묶기를 이만큼 기다린다.
const BUNDLE_WAIT: Duration = Duration::from_secs(30);
/// 답하지 않는 LUN이 많아도 훑어보기는 이만큼에서 그만둔다.
const LIST_TIMEOUT: Duration = Duration::from_secs(120);

/// LUN과 이 노드에서 여는 장치
struct Found {
    lun: SanLun,
    device: String,
    /// 경로가 둘 이상인데 하나로 묶이지 않았다.
    unbundled: bool,
}

#[derive(Deserialize)]
struct PvsReport {
    report: Vec<PvsRows>,
}

#[derive(Deserialize)]
struct PvsRows {
    pv: Vec<PvRow>,
}

#[derive(Deserialize)]
struct PvRow {
    vg_name: String,
    vg_uuid: String,
    vg_lock_type: String,
}

fn read_trim(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// 장치 `name`(`sda`, `nvme0n1`)이 SAN으로 보이는 LUN이면 그 WWID. 로컬 디스크면 없다.
fn san_wwid(root: &Path, name: &str) -> Option<String> {
    let block = root.join("sys/class/block").join(name);
    let device = block.join("device");
    if name.starts_with("nvme") {
        // 다중 경로면 `device`가 서브시스템이라 그 아래 컨트롤러들이 전송 방식을 안다.
        let mut transports: Vec<String> =
            read_trim(&device.join("transport")).into_iter().collect();
        for entry in std::fs::read_dir(&device).ok()?.flatten() {
            if entry.file_name().to_string_lossy().starts_with("nvme") {
                transports.extend(read_trim(&entry.path().join("transport")));
            }
        }
        let remote = |t: &String| matches!(t.as_str(), "tcp" | "rdma" | "fc");
        if transports.is_empty() || !transports.iter().all(remote) {
            return None;
        }
        return read_trim(&block.join("wwid")).map(|w| clean_text(&w));
    }
    // `…/host3/session1/target3:0:0/3:0:0:0`(iSCSI), `…/host1/rport-1:0-0/…`(FC)
    let path = std::fs::canonicalize(&device).ok()?;
    let remote = path.components().any(|c| {
        let c = c.as_os_str().to_string_lossy();
        c.starts_with("session") || c.starts_with("rport-")
    });
    if !remote {
        return None;
    }
    read_trim(&device.join("wwid")).map(|w| clean_text(&w))
}

/// 장치의 맨 앞이 모두 0인지
fn head_is_zero(path: &Path) -> std::io::Result<bool> {
    let mut head = Vec::new();
    std::fs::File::open(path)?
        .take(HEAD_BYTES)
        .read_to_end(&mut head)?;
    Ok(head.iter().all(|b| *b == 0))
}

impl SanHost {
    async fn luns_with(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
    ) -> Result<CmdOutput, String> {
        self.runner()
            .run(&Cmd::new(program, args).timeout(timeout))
            .await
            .map_err(|e| e.to_string())
    }

    /// 장치에 담긴 것. 읽지 못하면 비어 있다고 하지 않는다.
    async fn content(&self, device: &str) -> LunContent {
        match self.read_content(device).await {
            Ok(content) => content,
            Err(e) => LunContent::Other {
                what: clean_text(&format!("cannot read it: {e}")),
            },
        }
    }

    async fn read_content(&self, device: &str) -> Result<LunContent, String> {
        let short = Duration::from_secs(20);
        // 다른 호스트가 쓴 것이 이 노드의 페이지 캐시에 가려지지 않게 비우고 읽는다.
        let out = self
            .luns_with("blockdev", &["--flushbufs", device], short)
            .await?;
        if !out.success() {
            return Err(failure("blockdev", &out));
        }
        // udev의 기억(lsblk)이 아니라 장치를 지금 읽는다.
        let args = ["--no-act", "--noheadings", "--output", "TYPE", device];
        let out = self.luns_with("wipefs", &args, short).await?;
        if !out.success() {
            return Err(failure("wipefs", &out));
        }
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let kinds: BTreeSet<&str> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if kinds.contains("LVM2_member") {
            // 장치 파일에 아직 없는 LUN도 보도록 장치를 바로 가리킨다.
            let columns = "vg_name,vg_uuid,vg_lock_type";
            let args = [
                "--devices",
                device,
                "--reportformat",
                "json",
                "-o",
                columns,
                device,
            ];
            let out = self.luns_with("pvs", &args, short).await?;
            if !out.success() {
                return Err(failure("pvs", &out));
            }
            let report: PvsReport = serde_json::from_slice(&out.stdout)
                .map_err(|e| format!("unexpected pvs output: {e}"))?;
            let pv = report.report.into_iter().flat_map(|r| r.pv).next();
            return Ok(match pv {
                Some(pv) if matches!(pv.vg_lock_type.as_str(), "sanlock" | "dlm") => {
                    LunContent::SharedVg {
                        name: clean_text(&pv.vg_name),
                        uuid: clean_text(&pv.vg_uuid),
                    }
                }
                Some(pv) if !pv.vg_name.is_empty() => LunContent::Other {
                    what: clean_text(&format!("volume group {} (not shared)", pv.vg_name)),
                },
                _ => LunContent::Other {
                    what: "LVM physical volume".into(),
                },
            });
        }
        if !kinds.is_empty() {
            return Ok(LunContent::Other {
                what: clean_text(&kinds.into_iter().collect::<Vec<_>>().join(", ")),
            });
        }
        let path = self.path(device);
        let zero = tokio::task::spawn_blocking(move || head_is_zero(&path));
        match tokio::time::timeout(short, zero).await {
            Ok(Ok(Ok(true))) => Ok(LunContent::Empty),
            Ok(Ok(Ok(false))) => Ok(LunContent::Other {
                what: "data without a known signature".into(),
            }),
            Ok(Ok(Err(e))) => Err(e.to_string()),
            Ok(Err(e)) => Err(e.to_string()),
            Err(_) => Err("it does not answer".into()),
        }
    }

    /// `only`가 있으면 그 WWID만 읽는다.
    async fn find_luns(&self, only: Option<&str>) -> Result<Vec<Found>, String> {
        let args = ["--json", "--bytes", "--paths", "--output", LSBLK];
        let out = self
            .luns_with("lsblk", &args, Duration::from_secs(20))
            .await?;
        if !out.success() {
            return Err(failure("lsblk", &out));
        }
        let mut by_wwid: BTreeMap<String, Vec<BlockDevice>> = BTreeMap::new();
        for disk in parse_lsblk(&out.stdout)?.blockdevices {
            let name = disk.name.strip_prefix("/dev/").unwrap_or(&disk.name);
            if disk.kind == "disk"
                && let Some(wwid) = san_wwid(self.root(), name)
                && only.is_none_or(|o| o == wwid)
            {
                by_wwid.entry(wwid).or_default().push(disk);
            }
        }
        let mut found = Vec::new();
        for (wwid, disks) in by_wwid {
            let mapped = disks
                .iter()
                .flat_map(|d| &d.children)
                .find(|c| c.kind == "mpath")
                .map(|c| c.name.clone());
            let first = &disks[0];
            let device = mapped.clone().unwrap_or_else(|| first.name.clone());
            let native = first.name.strip_prefix("/dev/").unwrap_or(&first.name);
            // 커널 다중 경로 NVMe는 장치 하나에 경로가 여럿이다.
            let paths = if disks.len() > 1 {
                disks.len()
            } else {
                let net = crate::NetFs::under(self.root());
                crate::pv_paths(&net, &format!("/dev/{native}")).total
            };
            found.push(Found {
                lun: SanLun {
                    wwid,
                    size_bytes: first.size,
                    product: first.model.as_deref().map(clean_text),
                    paths: u32::try_from(paths).unwrap_or(u32::MAX),
                    content: self.content(&device).await,
                },
                unbundled: disks.len() > 1 && mapped.is_none(),
                device,
            });
        }
        Ok(found)
    }

    /// 이 노드에 보이는 SAN LUN(WWID 순)
    pub async fn luns(&self) -> Result<Vec<SanLun>, String> {
        let found = tokio::time::timeout(LIST_TIMEOUT, self.find_luns(None))
            .await
            .map_err(|_| "reading the LUNs takes too long; some do not answer".to_string())??;
        Ok(found.into_iter().map(|f| f.lun).collect())
    }

    /// 배열에 나중에 더한 LUN이 보이게 iSCSI 세션과 FC 포트를 다시 읽는다. 세션이 없거나 실패해도 있는 LUN은 보이므로 넘어간다.
    /// FC에서 알릴 것이 있으면 돌려준다.
    pub async fn rescan(&self) -> Option<String> {
        let args = ["-m", "session", "--rescan"];
        if let Err(error) = self
            .luns_with("iscsiadm", &args, Duration::from_secs(20))
            .await
        {
            tracing::debug!(%error, "iscsi rescan failed");
        }
        let said = crate::fc::rescan(self.root()).await;
        // 새 장치의 이름과 다중 경로가 정해진 뒤에 목록을 읽는다.
        let args = ["settle", "--timeout=10"];
        let _ = self
            .luns_with("udevadm", &args, Duration::from_secs(15))
            .await;
        said
    }

    /// 비어 있는 LUN `wwid`에 공유 볼륨 그룹 `vg`를 만든다. 이미 무엇이든 담겨 있으면(이름이 같은 볼륨 그룹도 남의 것일 수
    /// 있다) 거절한다.
    pub async fn create_vg(&self, wwid: &str, vg: &str) -> Result<(), String> {
        self.create_vg_within(wwid, vg, BUNDLE_WAIT).await
    }

    async fn find_lun(&self, wwid: &str) -> Result<Found, String> {
        self.find_luns(Some(wwid))
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| format!("LUN {wwid} is not visible on this node"))
    }

    async fn create_vg_within(&self, wwid: &str, vg: &str, wait: Duration) -> Result<(), String> {
        self.check_locking().await?;
        let mut found = self.find_lun(wwid).await?;
        if found.unbundled && found.lun.content == LunContent::Empty {
            self.ensure_multipath().await?;
            for _ in 0..30 {
                tokio::time::sleep(wait / 30).await;
                found = self.find_lun(wwid).await?;
                if !found.unbundled {
                    break;
                }
            }
        }
        match &found.lun.content {
            LunContent::Empty => {}
            LunContent::SharedVg { name, .. } => {
                return Err(format!(
                    "LUN {wwid} already holds the shared volume group {name}; if it is yours, make a storage pool on it as it is"
                ));
            }
            LunContent::Other { what } => {
                return Err(format!(
                    "LUN {wwid} is not empty ({what}); Orbivisor does not erase LUNs"
                ));
            }
        }
        if found.unbundled {
            return Err(format!(
                "LUN {wwid} has {} paths but multipathd did not combine them; see `multipath -v3` on the node",
                found.lun.paths
            ));
        }
        // `--yes`를 주지 않는다: 그 사이 다른 호스트가 쓴 서명을 보면 vgcreate가 묻고, 입력이 없어 그만둔다.
        let args = ["--shared", "--lock-type", "sanlock", vg, &found.device];
        let out = self.luns_with("vgcreate", &args, VGCREATE_TIMEOUT).await?;
        if out.success() {
            Ok(())
        } else {
            Err(failure("vgcreate", &out))
        }
    }

    /// 이름이 `vg`인 공유 볼륨 그룹의 LUN을 이 노드의 LVM 장치 파일에 넣는다. `uuid`(다른 노드가 알린 것)를 알면 그것이 맞을 때만,
    /// 모르면 그런 볼륨 그룹이 하나뿐일 때만 한다. 넣었는지를 돌려준다.
    pub async fn import_vg(&self, vg: &str, uuid: Option<&str>) -> Result<bool, String> {
        let uuids: BTreeSet<String> = self
            .luns()
            .await?
            .into_iter()
            .filter_map(|l| match l.content {
                LunContent::SharedVg { name, uuid } if name == vg => Some(uuid),
                _ => None,
            })
            .collect();
        match (uuids.len(), uuids.first()) {
            (0, _) | (_, None) => return Ok(false),
            (1, Some(seen)) if uuid.is_none_or(|u| u == seen) => {}
            (1, Some(_)) => {
                return Err(format!(
                    "the volume group {vg} on this node is not the one the other nodes use"
                ));
            }
            _ => {
                return Err(format!(
                    "this node sees {} different volume groups named {vg}",
                    uuids.len()
                ));
            }
        }
        let out = self
            .luns_with("vgimportdevices", &[vg], Duration::from_secs(60))
            .await?;
        if out.success() {
            Ok(true)
        } else {
            Err(failure("vgimportdevices", &out))
        }
    }

    /// 뿌리 아래의 절대 경로 `path`
    fn path(&self, path: &str) -> PathBuf {
        self.root().join(path.trim_start_matches('/'))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::ceph::FakeRunner;

    struct Host {
        dir: tempfile::TempDir,
        runner: Arc<FakeRunner>,
        san: SanHost,
    }

    /// iSCSI LUN 둘(`naa.aa`는 경로 둘과 mpath, `naa.bb`는 경로 하나), NVMe/TCP 하나, 로컬 SATA·NVMe 디스크
    fn host() -> Host {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        for (name, at, wwid) in [
            (
                "sda",
                "sys/devices/pci0/ata1/host0/target0:0:0/0:0:0:0",
                "naa.local",
            ),
            (
                "sdb",
                "sys/devices/platform/host3/session1/target3:0:0/3:0:0:0",
                "naa.aa",
            ),
            (
                "sdc",
                "sys/devices/platform/host4/session2/target4:0:0/4:0:0:0",
                "naa.aa",
            ),
            (
                "sdd",
                "sys/devices/platform/host3/session1/target3:0:0/3:0:0:1",
                "naa.bb",
            ),
        ] {
            write(&format!("{at}/wwid"), &format!("{wwid}\n"));
            let block = root.join("sys/class/block").join(name);
            std::fs::create_dir_all(&block).unwrap();
            std::os::unix::fs::symlink(root.join(at), block.join("device")).unwrap();
        }
        write("sys/class/block/nvme0n1/wwid", "eui.local\n");
        write("sys/class/block/nvme0n1/device/transport", "pcie\n");
        write("sys/class/block/nvme1n1/wwid", "uuid.cc\n");
        write("sys/class/block/nvme1n1/device/subsysnqn", "nqn.x:y\n");
        for c in ["nvme1", "nvme2"] {
            let at = format!("sys/class/block/nvme1n1/device/{c}");
            write(&format!("{at}/transport"), "tcp\n");
            write(&format!("{at}/state"), "live\n");
        }
        for dev in ["mapper/mpatha", "sdd", "nvme1n1"] {
            write(&format!("dev/{dev}"), "\0\0\0\0");
        }
        let runner = Arc::new(FakeRunner::new());
        let mpath = r#""children":[{"name":"/dev/mapper/mpatha","type":"mpath","size":10}]"#;
        let disk = |name: &str, rest: &str| {
            format!(
                r#"{{"name":"/dev/{name}","type":"disk","size":10,"model":"disk {name} "{rest}}}"#
            )
        };
        let disks = [
            disk("sda", ""),
            disk("sdb", &format!(",{mpath}")),
            disk("sdc", &format!(",{mpath}")),
            disk("sdd", ""),
            disk("nvme0n1", ""),
            disk("nvme1n1", ""),
        ];
        runner.reply(
            "lsblk",
            CmdOutput::ok(format!(r#"{{"blockdevices":[{}]}}"#, disks.join(","))),
        );
        runner.reply(
            "lvmconfig --typeconfig full global/use_lvmlockd",
            CmdOutput::ok("use_lvmlockd=1\n"),
        );
        let san = SanHost::new(runner.clone(), root);
        Host { dir, runner, san }
    }

    fn pvs(name: &str, uuid: &str, lock: &str) -> CmdOutput {
        CmdOutput::ok(format!(
            r#"{{"report":[{{"pv":[{{"vg_name":"{name}","vg_uuid":"{uuid}","vg_lock_type":"{lock}"}}]}}]}}"#
        ))
    }

    fn holds(h: &Host, device: &str, signature: &str) {
        let line = format!("wipefs --no-act --noheadings --output TYPE {device}");
        h.runner
            .reply(&line, CmdOutput::ok(format!("{signature}\n")));
    }

    fn created(h: &Host) -> bool {
        h.runner.calls().iter().any(|c| c.starts_with("vgcreate"))
    }

    #[tokio::test]
    async fn only_san_luns_are_listed_once_each() {
        let h = host();
        let luns = h.san.luns().await.unwrap();
        let got: Vec<_> = luns.iter().map(|l| (&*l.wwid, l.paths)).collect();
        assert_eq!(got, [("naa.aa", 2), ("naa.bb", 1), ("uuid.cc", 2)]);
        assert!(
            luns.iter().all(|l| l.content == LunContent::Empty),
            "{luns:?}"
        );
        assert_eq!(luns[0].product.as_deref(), Some("disk sdb"));
    }

    #[tokio::test]
    async fn a_vg_is_made_only_on_an_empty_lun() {
        let h = host();
        // 서명
        holds(&h, "/dev/sdd", "xfs");
        let error = h.san.create_vg("naa.bb", "san").await.unwrap_err();
        assert!(error.contains("not empty (xfs)"), "{error}");
        // 서명 없는 자료
        holds(&h, "/dev/sdd", "");
        std::fs::write(h.dir.path().join("dev/sdd"), "raw data").unwrap();
        let error = h.san.create_vg("naa.bb", "san").await.unwrap_err();
        assert!(error.contains("without a known signature"), "{error}");
        // 읽지 못함
        std::fs::remove_file(h.dir.path().join("dev/sdd")).unwrap();
        let error = h.san.create_vg("naa.bb", "san").await.unwrap_err();
        assert!(error.contains("cannot read it"), "{error}");
        // 로컬 디스크와 없는 LUN
        for wwid in ["naa.local", "eui.local", "naa.zz"] {
            let error = h.san.create_vg(wwid, "san").await.unwrap_err();
            assert!(error.contains("not visible"), "{error}");
        }
        assert!(!created(&h));
        // 다중 경로 장치에 만들고, 지우고 만들라고 하지 않는다.
        h.san.create_vg("naa.aa", "san").await.unwrap();
        let calls = h.runner.calls();
        assert_eq!(
            calls.last().unwrap(),
            "vgcreate --shared --lock-type sanlock san /dev/mapper/mpatha"
        );
        // 고른 LUN만, 캐시를 비우고 읽는다.
        let read = |c: &&String| c.starts_with("blockdev") || c.starts_with("wipefs");
        let last: Vec<_> = calls.iter().rev().filter(read).take(2).collect();
        assert!(last[1].starts_with("blockdev --flushbufs /dev/mapper/mpatha"));
        assert!(!calls.iter().any(|c| c.ends_with("/dev/nvme1n1")));
    }

    #[tokio::test]
    async fn an_existing_vg_is_never_taken_as_made() {
        let h = host();
        holds(&h, "/dev/sdd", "LVM2_member");
        h.runner.reply("pvs", pvs("san", "u1", "sanlock"));
        for name in ["san", "other"] {
            let error = h.san.create_vg("naa.bb", name).await.unwrap_err();
            assert!(error.contains("already holds"), "{error}");
        }
        // 공유가 아닌 볼륨 그룹(어느 호스트의 로컬 VG일 수 있다)
        h.runner.reply("pvs", pvs("san", "u1", ""));
        let error = h.san.create_vg("naa.bb", "san").await.unwrap_err();
        assert!(error.contains("not shared"), "{error}");
        assert!(!created(&h));
    }

    #[tokio::test]
    async fn paths_that_are_not_bundled_are_refused() {
        let h = host();
        let list = |rest: &str| {
            let disk = |n: &str| format!(r#"{{"name":"/dev/{n}","type":"disk","size":10{rest}}}"#);
            CmdOutput::ok(format!(
                r#"{{"blockdevices":[{},{}]}}"#,
                disk("sdb"),
                disk("sdc")
            ))
        };
        h.runner.reply("lsblk", list(""));
        std::fs::write(h.dir.path().join("dev/sdb"), "\0").unwrap();
        let wait = Duration::from_millis(300);
        let make = || h.san.create_vg_within("naa.aa", "san", wait);
        let error = make().await.unwrap_err();
        assert!(error.contains("did not combine"), "{error}");
        // 관리자가 끈 multipathd는 켜지 않는다.
        h.runner.reply(
            "systemctl is-active --quiet multipathd",
            CmdOutput::fail(3, ""),
        );
        let conf = h.dir.path().join("etc/multipath.conf");
        std::fs::create_dir_all(conf.parent().unwrap()).unwrap();
        std::fs::write(&conf, "mine").unwrap();
        let error = make().await.unwrap_err();
        assert!(error.contains("is not running"), "{error}");
        assert!(!created(&h));
        // 켜면 묶인 장치가 나타나기를 기다렸다가 그 위에 만든다.
        std::fs::remove_file(&conf).unwrap();
        let mapped = r#","children":[{"name":"/dev/mapper/mpatha","type":"mpath","size":10}]"#;
        h.runner
            .reply_seq("lsblk", vec![list(""), list(""), list(mapped)]);
        make().await.unwrap();
        let calls = h.runner.calls();
        assert!(calls.contains(&"systemctl enable --now multipathd.service".to_string()));
        assert!(calls.last().unwrap().ends_with("/dev/mapper/mpatha"));
    }

    #[tokio::test]
    async fn an_unprepared_node_makes_nothing() {
        let h = host();
        h.runner
            .reply("systemctl is-active", CmdOutput::fail(3, ""));
        assert!(h.san.create_vg("naa.aa", "san").await.is_err());
        assert!(!created(&h));
    }

    #[tokio::test]
    async fn a_vg_is_imported_only_when_it_is_the_same_one() {
        let h = host();
        assert_eq!(h.san.import_vg("san", None).await, Ok(false));
        holds(&h, "/dev/sdd", "LVM2_member");
        h.runner.reply("pvs", pvs("san", "u1", "sanlock"));
        let error = h.san.import_vg("san", Some("u2")).await.unwrap_err();
        assert!(error.contains("not the one"), "{error}");
        holds(&h, "/dev/nvme1n1", "LVM2_member");
        h.runner
            .reply("pvs --devices /dev/nvme1n1", pvs("san", "u2", "sanlock"));
        h.runner
            .reply("pvs --devices /dev/sdd", pvs("san", "u1", "sanlock"));
        let imported = |h: &Host| h.runner.calls().iter().any(|c| c == "vgimportdevices san");
        assert!(!imported(&h));
    }

    #[tokio::test]
    async fn the_known_vg_is_imported() {
        let h = host();
        holds(&h, "/dev/sdd", "LVM2_member");
        h.runner.reply("pvs", pvs("san", "u1", "sanlock"));
        assert_eq!(h.san.import_vg("san", Some("u1")).await, Ok(true));
        assert_eq!(h.runner.calls().last().unwrap(), "vgimportdevices san");
    }
}
