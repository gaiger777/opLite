//! 노드에 보이는 SAN LUN과 그 위의 공유 볼륨 그룹(계획 181).
//!
//! 노드의 로컬 디스크는 목록에 넣지 않는다: 여기 보이는 것만 볼륨 그룹으로 만들 수 있다. 비어 있지 않은 LUN은 언제나 거절하고
//! 지우지 않는다.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::{StreamExt, stream};
use orbivisor_types::san::{LunContent, SanLun, SanLunSize, SanVgStep, clean_text};
use serde::Deserialize;

use crate::ceph::{BlockDevice, Cmd, CmdOutput, parse_lsblk};
use crate::san::{SanHost, failure};

const LSBLK: &str =
    "NAME,KNAME,TYPE,SIZE,RO,RM,ROTA,MODEL,SERIAL,WWN,FSTYPE,PTTYPE,MOUNTPOINTS,PKNAME";
/// 서명이 없어도 앞의 이만큼에 0이 아닌 바이트가 있으면 비어 있지 않다고 본다.
const HEAD_BYTES: u64 = 1 << 20;
/// 그 뒤는 맨 끝까지 고르게 나눈 이만큼의 자리를 [`SAMPLE_BYTES`]씩 읽는다: 큰 LUN을 다 읽으면 몇 시간이 걸린다.
const SAMPLES: u64 = 256;
const SAMPLE_BYTES: u64 = 64 << 10;
/// `vgcreate --shared`가 표지 뒤에 만드는 sanlock 임대 LV(`lvmlock`)는 기본 256 MiB이고, 4K 섹터면 더 크다.
const LEASE_BYTES: u64 = 1 << 30;
/// `vgcreate --shared`는 sanlock 임대 자리를 만드느라 오래 걸릴 수 있다.
const VGCREATE_TIMEOUT: Duration = Duration::from_secs(600);
/// 켠 multipathd가 경로를 묶기를 이만큼 기다린다.
const BUNDLE_WAIT: Duration = Duration::from_secs(30);
/// 한꺼번에 읽는 LUN 수: 느린 배열의 빈 LUN 하나를 보는 데 몇 초가 걸린다.
const READ_AT_ONCE: usize = 8;
/// 답하지 않는 LUN이 많아도 훑어보기는 이만큼에서 그만둔다.
const LIST_TIMEOUT: Duration = Duration::from_secs(120);

/// LVM이 장치 목록을 이 파일로 정하는 노드에만 있다. 없으면 LVM은 모든 장치를 보고, 그때 만들면 다른 볼륨 그룹이 가려진다.
const DEVICES_FILE: &str = "etc/lvm/devices/system.devices";

/// LUN 위 PV의 UUID와 차지한 크기, 볼륨 그룹의 할당 단위
#[derive(Debug, Clone, Default)]
struct Pv {
    uuid: String,
    used: u64,
    extent: u64,
}

impl Pv {
    /// 장치가 `size`일 때 PV가 더 쓸 수 있는 크기
    fn growable(&self, size: u64) -> u64 {
        let units = size
            .saturating_sub(self.used)
            .checked_div(self.extent)
            .unwrap_or(0);
        units * self.extent
    }
}

/// LUN과 이 노드에서 여는 장치
struct Found {
    lun: SanLun,
    pv: Pv,
    device: String,
    /// 경로마다의 디스크(`sdb`). 커널 다중 경로 NVMe는 하나다.
    disks: Vec<String>,
    /// 경로가 둘 이상인데 하나로 묶이지 않았다.
    unbundled: bool,
    /// 담긴 것을 읽지 못했다.
    unread: bool,
}

impl Found {
    fn holds(&self, vg_uuid: &str) -> bool {
        matches!(&self.lun.content, LunContent::SharedVg { uuid, .. } if uuid == vg_uuid)
    }

    /// 경로가 묶이지 않았으면 오류
    fn check_bundled(&self) -> Result<(), String> {
        if self.unbundled {
            return Err(format!(
                "LUN {} has {} paths but multipathd did not combine them; see `multipath -v3` on the node",
                self.lun.wwid, self.lun.paths
            ));
        }
        Ok(())
    }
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
    #[serde(default)]
    pv_uuid: String,
    vg_name: String,
    vg_uuid: String,
    vg_lock_type: String,
    #[serde(default)]
    pv_size: String,
    #[serde(default)]
    pe_start: String,
    #[serde(default)]
    vg_extent_size: String,
}

const UNSIGNED: &str = "data without a known signature";

fn not_empty(wwid: &str, what: &str) -> String {
    format!("LUN {wwid} is not empty ({what}); Orbivisor does not erase LUNs")
}

fn read_trim(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// LUN의 이름에서 견줄 것: LVM은 공백과 기호를 `_`로 바꿔 적는다.
fn plain(name: &str) -> String {
    let name = name.chars().filter(char::is_ascii_alphanumeric);
    name.collect::<String>().to_ascii_lowercase()
}

/// NVMe 장치의 전송 방식. 다중 경로면 `device`가 서브시스템이라 그 아래 컨트롤러들이 안다.
fn transports(device: &Path) -> Vec<String> {
    let mut found: Vec<String> = read_trim(&device.join("transport")).into_iter().collect();
    for entry in std::fs::read_dir(device).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with("nvme") {
            found.extend(read_trim(&entry.path().join("transport")));
        }
    }
    found
}

/// 장치 `name`(`sda`, `nvme0n1`)이 SAN으로 보이는 LUN이면 그 WWID. 로컬 디스크면 없다.
pub(crate) fn san_wwid(root: &Path, name: &str) -> Option<String> {
    let block = root.join("sys/class/block").join(name);
    let device = block.join("device");
    if name.starts_with("nvme") {
        let transports = transports(&device);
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

/// 장치 `name`에 FC 경로가 있는지: 커널이 부팅할 때 스스로 붙는다.
fn on_fc(root: &Path, name: &str) -> bool {
    let device = root.join("sys/class/block").join(name).join("device");
    if name.starts_with("nvme") {
        return transports(&device).iter().any(|t| t == "fc");
    }
    std::fs::canonicalize(device).is_ok_and(|path| {
        path.components()
            .any(|c| c.as_os_str().to_string_lossy().starts_with("rport-"))
    })
}

/// 장치 `name`이 iSCSI나 NVMe LUN이면 그 타깃(IQN이나 NQN)
fn san_target(root: &Path, name: &str) -> Option<String> {
    let device = root.join("sys/class/block").join(name).join("device");
    if name.starts_with("nvme") {
        return read_trim(&device.join("subsysnqn"));
    }
    let real = std::fs::canonicalize(device).ok()?;
    let session = real
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .find(|c| c.starts_with("session"))?;
    let sessions = root.join("sys/class/iscsi_session");
    read_trim(&sessions.join(session).join("targetname"))
}

/// 장치의 앞 `head`만큼과 맨 끝까지 고르게 나눈 자리가 모두 0인지. 16 MiB까지는 빠짐없이 읽는다.
fn looks_empty(path: &Path, head: u64) -> std::io::Result<bool> {
    let mut file = std::fs::File::open(path)?;
    let last = file.seek(SeekFrom::End(0))?.saturating_sub(SAMPLE_BYTES);
    let heads = (0..head / HEAD_BYTES).map(|i| (i * HEAD_BYTES, HEAD_BYTES));
    let samples = (0..SAMPLES).map(|i| (last - last / SAMPLES * i, SAMPLE_BYTES));
    let (mut data, zeros) = (Vec::new(), vec![0; HEAD_BYTES as usize]);
    for (at, length) in heads.chain(samples) {
        data.clear();
        file.seek(SeekFrom::Start(at))?;
        (&file).take(length).read_to_end(&mut data)?;
        if data != zeros[..data.len()] {
            return Ok(false);
        }
    }
    Ok(true)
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

    /// 장치에 담긴 것. 공유 볼륨 그룹이면 그 PV를 `pv`에 적는다.
    async fn read_content(&self, device: &str, pv: &mut Pv) -> Result<LunContent, String> {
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
            let columns = "pv_uuid,vg_name,vg_uuid,vg_lock_type,pv_size,pe_start,vg_extent_size";
            let args = [
                "--devices",
                device,
                "--reportformat",
                "json",
                "--units",
                "b",
                "--nosuffix",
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
            let row = report.report.into_iter().flat_map(|r| r.pv).next();
            return Ok(match row {
                Some(row) if matches!(row.vg_lock_type.as_str(), "sanlock" | "dlm") => {
                    pv.uuid = row.pv_uuid.replace('-', "");
                    let bytes = |text: &str| text.trim().parse::<u64>().ok();
                    if let (Some(size), Some(start), Some(extent)) = (
                        bytes(&row.pv_size),
                        bytes(&row.pe_start),
                        bytes(&row.vg_extent_size),
                    ) {
                        (pv.used, pv.extent) = (start.saturating_add(size), extent);
                    }
                    LunContent::SharedVg {
                        name: clean_text(&row.vg_name),
                        uuid: clean_text(&row.vg_uuid),
                    }
                }
                Some(row) if !row.vg_name.is_empty() => LunContent::Other {
                    what: clean_text(&format!("volume group {} (not shared)", row.vg_name)),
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
        Ok(if self.is_empty(device, HEAD_BYTES, short).await? {
            LunContent::Empty
        } else {
            LunContent::Other {
                what: UNSIGNED.into(),
            }
        })
    }

    async fn is_empty(&self, device: &str, head: u64, wait: Duration) -> Result<bool, String> {
        let path = self.path(device);
        let read = tokio::task::spawn_blocking(move || looks_empty(&path, head));
        let read = tokio::time::timeout(wait, read).await;
        read.map_err(|_| "it does not answer")?
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())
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
        let reads = by_wwid.into_iter().map(|(w, d)| self.read_lun(w, d));
        Ok(stream::iter(reads).buffered(READ_AT_ONCE).collect().await)
    }

    /// 디스크 `disks`(경로마다 하나)로 보이는 LUN `wwid`
    async fn read_lun(&self, wwid: String, disks: Vec<BlockDevice>) -> Found {
        let mapped = disks
            .iter()
            .flat_map(|d| &d.children)
            .find(|c| c.kind == "mpath")
            .map(|c| c.name.clone());
        let first = &disks[0];
        let native = first.name.strip_prefix("/dev/").unwrap_or(&first.name);
        // 커널 다중 경로 NVMe는 장치 하나에 경로가 여럿이다.
        let paths = if disks.len() > 1 {
            disks.len()
        } else {
            let net = crate::NetFs::under(self.root());
            crate::pv_paths(&net, &format!("/dev/{native}")).total
        };
        // 대기 중인 컨트롤러로 가는 경로는 읽지 못한다: 묶이지 않았으면 읽히는 경로를 쓴다.
        let devices: Vec<&str> = match &mapped {
            Some(mapped) => vec![mapped],
            None => disks.iter().map(|d| &*d.name).collect(),
        };
        let mut pv = Pv::default();
        let (mut device, mut read) = (devices[0], Err(String::new()));
        for candidate in devices {
            let content = self.read_content(candidate, &mut pv).await;
            if read.is_err() && (content.is_ok() || candidate == device) {
                (device, read) = (candidate, content);
            }
            if read.is_ok() {
                break;
            }
        }
        let device = device.to_string();
        let short = |d: &BlockDevice| d.name.trim_start_matches("/dev/").to_string();
        let names: Vec<String> = disks.iter().map(short).collect();
        let unread = read.is_err();
        // 읽지 못하면 비어 있다고 하지 않는다.
        let content = read.unwrap_or_else(|e| LunContent::Other {
            what: clean_text(&format!("cannot read it: {e}")),
        });
        Found {
            lun: SanLun {
                wwid,
                size_bytes: first.size,
                product: first.model.as_deref().map(clean_text),
                paths: u32::try_from(paths).unwrap_or(u32::MAX),
                fc: names.iter().any(|d| on_fc(self.root(), d)),
                growable_bytes: pv.growable(first.size),
                content,
            },
            pv,
            unbundled: disks.len() > 1 && mapped.is_none(),
            unread,
            disks: names,
            device,
        }
    }

    /// 이 노드에 보이는 SAN LUN(WWID 순)
    pub async fn luns(&self) -> Result<Vec<SanLun>, String> {
        Ok(self.all_luns().await?.into_iter().map(|f| f.lun).collect())
    }

    async fn all_luns(&self) -> Result<Vec<Found>, String> {
        tokio::time::timeout(LIST_TIMEOUT, self.find_luns(None))
            .await
            .map_err(|_| "reading the LUNs takes too long; some do not answer".to_string())?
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
        let found = self.empty_lun(wwid, wait).await?;
        // `--yes`를 주지 않는다: 그 사이 다른 호스트가 쓴 서명을 보면 vgcreate가 묻고, 입력이 없어 그만둔다.
        let args = ["--shared", "--lock-type", "sanlock", vg, &found.device];
        // 실패하면 이만큼을 0으로 되돌리므로, 자료가 없는지 미리 빠짐없이 읽는다.
        let wrote = HEAD_BYTES + LEASE_BYTES;
        if !self
            .is_empty(&found.device, wrote, VGCREATE_TIMEOUT)
            .await?
        {
            return Err(not_empty(wwid, UNSIGNED));
        }
        self.claim("vgcreate", &args, &found.device, wrote).await
    }

    /// 비었다고 확인한 `device`를 볼륨 그룹에 넣는 LVM 명령. LVM은 장치에 표지부터 쓰므로 실패하면 그것을 지우고, 명령이 쓰는 자리인 앞의
    /// `wrote`만큼을 비어 있던 대로 되돌린다: 남으면 다시 할 때 비어 있지 않다고 거절한다. 볼륨 그룹에 든 장치와 LVM의 것이 아닌 장치는
    /// `pvremove`가 거절한다.
    async fn claim(
        &self,
        program: &str,
        args: &[&str],
        device: &str,
        wrote: u64,
    ) -> Result<(), String> {
        let done = self.change(program, args, VGCREATE_TIMEOUT).await;
        let short = Duration::from_secs(60);
        if done.is_err() && self.change("pvremove", &[device], short).await.is_ok() {
            let length = wrote.to_string();
            let args = ["--zeroout", "--length", &length, device];
            if let Err(error) = self.change("blkdiscard", &args, VGCREATE_TIMEOUT).await {
                tracing::warn!(%device, %error, "cannot clear the LVM label of a failed command");
            }
        }
        done
    }

    async fn change(&self, program: &str, args: &[&str], timeout: Duration) -> Result<(), String> {
        let out = self.luns_with(program, args, timeout).await?;
        if out.success() {
            Ok(())
        } else {
            Err(failure(program, &out))
        }
    }

    /// 경로가 하나로 묶여 읽히는 LUN `wwid`. `wait`가 지나도 아니면 마지막에 본 그대로다. 막 묶이는 동안에는 장치 이름이 아직 없어 읽지
    /// 못할 수 있다.
    async fn bundled(&self, wwid: &str, wait: Duration) -> Result<Found, String> {
        let mut found = Err(String::new());
        for _ in 0..30 {
            tokio::time::sleep(wait / 30).await;
            found = self.find_lun(wwid).await;
            if matches!(&found, Ok(f) if !f.unbundled && !f.unread) {
                break;
            }
        }
        found
    }

    /// 비어 있는 LUN `wwid`. 경로가 묶이지 않았으면 multipathd를 켜고 `wait`까지 기다린다.
    async fn empty_lun(&self, wwid: &str, wait: Duration) -> Result<Found, String> {
        let mut found = self.find_lun(wwid).await?;
        if found.unbundled && (found.unread || found.lun.content == LunContent::Empty) {
            self.ensure_multipath().await?;
            found = self.bundled(wwid, wait).await?;
        }
        match &found.lun.content {
            LunContent::Empty => {}
            LunContent::SharedVg { name, .. } => {
                return Err(format!(
                    "LUN {wwid} already holds the shared volume group {name}; if it is yours, make a storage pool on it as it is"
                ));
            }
            LunContent::Other { what } => {
                return Err(not_empty(wwid, what));
            }
        }
        found.check_bundled()?;
        Ok(found)
    }

    /// 풀은 타깃 `target`에만 스스로 붙는다: 다른 타깃의 LUN은 노드를 재부팅하면 보이지 않는다. iSCSI 세션이 둘 이상인데 경로가 하나인
    /// LUN이 있으면 풀이 준비되지 않는다.
    fn check_target(&self, found: &Found, target: &str) -> Result<(), String> {
        let wwid = &found.lun.wwid;
        let same = |d: &&String| san_target(self.root(), d).as_deref() == Some(target);
        let paths = found.disks.iter().filter(same).count();
        if paths == 0 {
            return Err(format!(
                "LUN {wwid} is not on {target}, the only target this pool connects to"
            ));
        }
        let net = crate::NetFs::under(self.root());
        let sessions = crate::iscsi_sessions(&net, target);
        if sessions > 1 && paths < 2 {
            return Err(format!(
                "LUN {wwid} has one path but the pool has {sessions} iSCSI sessions; present it on every portal"
            ));
        }
        Ok(())
    }

    /// 접속 정보가 없는 풀에 넣을 LUN은 FC이거나, 관리자가 스스로 붙게 해 둔 볼륨 그룹 `uuid`의 타깃에 있어야 한다: 훑어보기만 한
    /// 타깃의 LUN은 노드를 재부팅하면 보이지 않는다.
    async fn check_reachable(&self, found: &Found, uuid: &str) -> Result<(), String> {
        if found.lun.fc {
            return Ok(());
        }
        let targets = |l: &Found| -> BTreeSet<String> {
            let disks = l.disks.iter();
            disks.filter_map(|d| san_target(self.root(), d)).collect()
        };
        let on = targets(found);
        let luns = self.all_luns().await?;
        let (mine, unsure) = self.vg_luns(uuid, &luns);
        // FC LUN에 섞인 iSCSI 경로는 훑어보기가 남긴 것일 수 있다.
        let mut network = mine.iter().filter(|l| !l.lun.fc);
        if network.any(|l| !targets(l).is_disjoint(&on)) {
            return Ok(());
        }
        Err(unsure.unwrap_or_else(|| {
            format!(
                "LUN {} is on {}, which this pool does not connect to; it would disappear when the node restarts",
                found.lun.wwid,
                clean_text(&Vec::from_iter(on).join(", "))
            )
        }))
    }

    /// 볼륨 그룹을 늘리기 전에 이 노드가 할 일(계획 189). LUN에는 아무것도 쓰지 않는다.
    pub async fn vg_step(&self, step: &SanVgStep) -> Result<Vec<SanLunSize>, String> {
        self.rescan().await;
        let mut sizes = Vec::new();
        match step {
            SanVgStep::Resize { uuid } => {
                let found = self.all_luns().await?;
                let (mine, unsure) = self.vg_luns(uuid, &found);
                // LUN 하나를 재지 못해도 나머지의 크기는 다시 읽는다.
                let mut read = Vec::new();
                for lun in mine {
                    if let Some(map) = lun.device.strip_prefix("/dev/mapper/") {
                        // 답은 믿지 않고 아래에서 크기를 잰다.
                        let args = ["resize", "map", map];
                        let short = Duration::from_secs(30);
                        let _ = self.luns_with("multipathd", &args, short).await;
                    }
                    read.push(self.measure(lun).await);
                }
                read.extend(unsure.map(Err));
                sizes = read.into_iter().collect::<Result<_, _>>()?;
            }
            SanVgStep::Offer { wwid, uuid, target } => {
                self.check_lvmlockd().await?;
                let found = self.empty_lun(wwid, BUNDLE_WAIT).await?;
                match target {
                    Some(target) => self.check_target(&found, target)?,
                    None => self.check_reachable(&found, uuid).await?,
                }
                if self.root().join(DEVICES_FILE).exists() {
                    self.register(&found.device).await?;
                }
                sizes.push(self.measure(&found).await?);
            }
        }
        Ok(sizes)
    }

    /// 보이는 LUN `all` 가운데 볼륨 그룹 `uuid`의 것. LVM이 아는 LUN의 스냅샷은 뺀다. 어느 것이 원본인지 LVM도 모르면 그 까닭도
    /// 준다.
    fn vg_luns<'a>(&self, uuid: &str, all: &'a [Found]) -> (Vec<&'a Found>, Option<String>) {
        let (mut mine, mut unsure) = (Vec::new(), None);
        for lun in all.iter().filter(|l| l.holds(uuid)) {
            match self.check_original(lun, all) {
                Ok(()) => mine.push(lun),
                Err(copy) if self.known_ids(&lun.pv.uuid).is_empty() => unsure = Some(copy),
                Err(_) => {}
            }
        }
        (mine, unsure)
    }

    /// 이 노드의 LVM이 PV `pv`의 장치로 적어 둔 이름([`plain`] 꼴)
    fn known_ids(&self, pv: &str) -> Vec<String> {
        let file = std::fs::read_to_string(self.root().join(DEVICES_FILE)).unwrap_or_default();
        let field = |line: &str, key: &str| -> Option<String> {
            let mut words = line.split_whitespace();
            words.find_map(|w| Some(w.strip_prefix(key)?.strip_prefix('=')?.to_string()))
        };
        let ids = file
            .lines()
            .filter(|l| field(l, "PVID").as_deref() == Some(pv));
        let ids = ids.filter(|l| field(l, "IDTYPE").is_some_and(|t| t != "devname"));
        ids.filter_map(|l| Some(plain(&field(l, "IDNAME")?)))
            .collect()
    }

    /// LUN `found`의 PV를 이 노드의 LVM이 다른 장치로 알고 있으면 오류다. 스냅샷과 복제본은 PV와 볼륨 그룹의 UUID까지 같아, 원본이
    /// 보이지 않을 때 넣으면 이 노드만 다른 디스크를 쓴다.
    fn check_original(&self, found: &Found, others: &[Found]) -> Result<(), String> {
        let (wwid, pv) = (&found.lun.wwid, &found.pv.uuid);
        // `naa.600…`은 장치 파일에 `naa.600…`이나 `mpath-3600…`으로 적힌다.
        let mine = plain(wwid.split_once('.').map_or(wwid, |(_, id)| id));
        let ids = self.known_ids(pv);
        let copy = if ids.is_empty() {
            others
                .iter()
                .any(|o| o.lun.wwid != *wwid && o.pv.uuid == *pv)
        } else {
            !ids.iter().any(|name| name.ends_with(&mine))
        };
        if copy && !pv.is_empty() {
            return Err(format!(
                "LUN {wwid} is a copy of another LUN of its volume group (a snapshot or clone?); unmap the copy from this node. If it replaced the original, run `lvmdevices --delpvid {pv}` first"
            ));
        }
        Ok(())
    }

    /// 이 노드의 LVM 장치 파일에 `device`를 넣는다. 이미 있으면 그대로다.
    async fn register(&self, device: &str) -> Result<(), String> {
        let args = ["--adddev", device];
        self.change("lvmdevices", &args, Duration::from_secs(60))
            .await
    }

    /// 여는 장치의 크기. 묶인 장치가 경로의 새 크기를 받지 못했으면 옛 크기가 나온다.
    async fn measure(&self, found: &Found) -> Result<SanLunSize, String> {
        let args = ["--getsize64", &found.device];
        let out = self
            .luns_with("blockdev", &args, Duration::from_secs(20))
            .await?;
        if !out.success() {
            return Err(failure("blockdev", &out));
        }
        let text = String::from_utf8_lossy(&out.stdout);
        Ok(SanLunSize {
            wwid: found.lun.wwid.clone(),
            size_bytes: text
                .trim()
                .parse()
                .map_err(|_| format!("unexpected blockdev output {text:?}"))?,
        })
    }

    /// 볼륨 그룹 `uuid`의 LUN `sizes`(모든 노드가 본 크기)에서 커진 것만큼 PV를 늘리고 늘린 크기를 돌려준다. `pvresize`는 장치가
    /// 작아졌으면 묻지 않고 줄이므로 커진 것에만 부른다.
    pub async fn grow_vg(&self, uuid: &str, sizes: &[SanLunSize]) -> Result<u64, String> {
        self.check_lvmlockd().await?;
        let mut bigger = Vec::new();
        for size in sizes {
            let found = self.find_lun(&size.wwid).await?;
            found.check_bundled()?;
            if !found.holds(uuid) || self.measure(&found).await? != *size {
                return Err(format!(
                    "LUN {} changed in the meantime; try again",
                    size.wwid
                ));
            }
            let more = found.pv.growable(size.size_bytes);
            if more > 0 {
                bigger.push((found.device, more));
            }
        }
        let mut grown = 0;
        for (device, more) in bigger {
            self.change("pvresize", &[&device], Duration::from_secs(60))
                .await?;
            grown += more;
        }
        Ok(grown)
    }

    /// LUN `wwid`가 이미 볼륨 그룹 `uuid`의 것인지
    pub async fn in_vg(&self, wwid: &str, uuid: &str) -> Result<bool, String> {
        Ok(self.find_lun(wwid).await?.holds(uuid))
    }

    /// 비어 있는 LUN `lun`(모든 노드가 본 크기)을 이름이 `vg`이고 UUID가 `uuid`인 볼륨 그룹에 더한다.
    pub async fn extend_vg(&self, vg: &str, uuid: &str, lun: &SanLunSize) -> Result<(), String> {
        self.check_lvmlockd().await?;
        let args = ["--noheadings", "-o", "vg_uuid", vg];
        let out = self
            .luns_with("vgs", &args, Duration::from_secs(20))
            .await?;
        if !out.success() {
            return Err(failure("vgs", &out));
        }
        if String::from_utf8_lossy(&out.stdout).trim() != uuid {
            return Err(format!(
                "the volume group {vg} on this node is not the one the pool uses"
            ));
        }
        let found = self.empty_lun(&lun.wwid, BUNDLE_WAIT).await?;
        if self.measure(&found).await? != *lun {
            return Err(format!(
                "LUN {} changed in the meantime; try again",
                lun.wwid
            ));
        }
        // vgcreate처럼 `--yes`를 주지 않는다.
        let args = [vg, &*found.device];
        self.claim("vgextend", &args, &found.device, HEAD_BYTES)
            .await
    }

    /// 이름이 `vg`인 공유 볼륨 그룹의 LUN을 이 노드의 LVM 장치 파일에 넣는다. `uuid`(다른 노드가 알린 것)를 알면 그것이 맞을 때만,
    /// 모르면 그런 볼륨 그룹이 하나뿐일 때만 한다. 경로가 묶이지 않은 LUN이면 먼저 multipathd를 켜고 기다린다: 넣은 뒤에는 볼륨 그룹이 경로
    /// 하나를 쥐어 묶지 못한다. 넣었는지를 돌려준다. `vgimportdevices`는 LUN이 하나라도 보이지 않으면 아무것도 넣지 않으므로 하나씩 넣는다.
    pub async fn import_vg(&self, vg: &str, uuid: Option<&str>) -> Result<bool, String> {
        if !self.root().join(DEVICES_FILE).exists() {
            return Ok(false);
        }
        let mut found = self.all_luns().await?;
        found.retain(|f| matches!(&f.lun.content, LunContent::SharedVg { name, .. } if name == vg));
        let uuids: BTreeSet<&str> = found
            .iter()
            .filter_map(|f| match &f.lun.content {
                LunContent::SharedVg { uuid, .. } => Some(uuid.as_str()),
                _ => None,
            })
            .collect();
        match (uuids.len(), uuids.first()) {
            (0, _) | (_, None) => return Ok(false),
            (1, Some(seen)) if uuid.is_none_or(|u| u == *seen) => {}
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
        // 복제본이나 실패한 LUN 하나 때문에 나머지 LUN까지 막지 않는다.
        let mut errors = Vec::new();
        for lun in &found {
            if let Err(copy) = self.check_original(lun, &found) {
                errors.push(copy);
                continue;
            }
            let mut device = lun.device.clone();
            if lun.unbundled {
                // 이미 쓰는 LUN(다른 LUN이 빠져서 불렸다)
                if crate::fc::held(self.root(), &lun.disks) {
                    continue;
                }
                // 켤 수 없어도 경로 하나로는 쓸 수 있다. 까닭은 풀 확인이 알린다.
                if self.ensure_multipath().await.is_ok()
                    && let Ok(now) = self.bundled(&lun.lun.wwid, BUNDLE_WAIT).await
                {
                    device = now.device;
                }
            }
            errors.extend(self.register(&device).await.err());
        }
        if errors.is_empty() {
            Ok(true)
        } else {
            Err(errors.join("; "))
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
        write(DEVICES_FILE, "");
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
        assert!(luns.iter().all(|l| !l.fc));
        for c in ["nvme1", "nvme2"] {
            let at = format!("sys/class/block/nvme1n1/device/{c}/transport");
            std::fs::write(h.dir.path().join(at), "fc\n").unwrap();
        }
        let fc: Vec<_> = h.san.luns().await.unwrap().iter().map(|l| l.fc).collect();
        assert_eq!(fc, [false, false, true]);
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
        // 앞이 비어 있는 자료: 작은 LUN은 모두 읽고, 큰 LUN은 고르게 나눈 자리와 맨 끝을 읽는다.
        const MIB: usize = 1 << 20;
        for (size, at, len) in [
            (2 * MIB, MIB, 1),
            (1024 * MIB, 700 * MIB, 8 * MIB),
            (1024 * MIB, 1024 * MIB - 1, 1),
        ] {
            let lun = std::fs::File::create(h.dir.path().join("dev/sdd")).unwrap();
            lun.set_len(size as u64).unwrap();
            std::os::unix::fs::FileExt::write_all_at(&lun, &vec![1; len], at as u64).unwrap();
            let error = h.san.create_vg("naa.bb", "san").await.unwrap_err();
            assert!(error.contains("without a known signature"), "{error}");
        }
        // 고르게 나눈 자리 사이의 자료도, 실패하면 지울 자리에 있으면 만들기 전에 알아본다.
        let lun = std::fs::File::create(h.dir.path().join("dev/sdd")).unwrap();
        lun.set_len(1 << 40).unwrap();
        std::os::unix::fs::FileExt::write_all_at(&lun, &[1], 512 << 20).unwrap();
        let seen = h.san.find_lun("naa.bb").await.unwrap();
        assert_eq!(seen.lun.content, LunContent::Empty);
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

    /// `naa.aa`의 두 경로. `mapped`이면 하나로 묶였다.
    fn paths_of_aa(mapped: bool) -> CmdOutput {
        let child = r#","children":[{"name":"/dev/mapper/mpatha","type":"mpath","size":10}]"#;
        let rest = if mapped { child } else { "" };
        let disk = |n: &str| format!(r#"{{"name":"/dev/{n}","type":"disk","size":10{rest}}}"#);
        let disks = [disk("sdb"), disk("sdc")].join(",");
        CmdOutput::ok(format!(r#"{{"blockdevices":[{disks}]}}"#))
    }

    /// 대기 중인 컨트롤러로 가는 첫 경로(`sdb`)는 읽지 못한다.
    #[tokio::test]
    async fn a_lun_is_read_through_the_path_that_answers() {
        let h = host();
        h.runner.reply("lsblk", paths_of_aa(false));
        let luns = h.san.luns().await.unwrap();
        let unread =
            matches!(&luns[0].content, LunContent::Other { what } if what.contains("cannot read"));
        assert!(unread, "{luns:?}");
        std::fs::write(h.dir.path().join("dev/sdc"), "\0").unwrap();
        assert_eq!(h.san.luns().await.unwrap()[0].content, LunContent::Empty);
    }

    /// 묶인 장치는 이름이 생기기 조금 앞에 목록에 나타난다.
    #[tokio::test]
    async fn a_device_that_was_just_combined_is_read_again() {
        let h = host();
        let mapped = h.dir.path().join("dev/mapper/mpatha");
        std::fs::remove_file(&mapped).unwrap();
        h.runner
            .reply_seq("lsblk", vec![paths_of_aa(false), paths_of_aa(true)]);
        let appear = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            std::fs::write(&mapped, "\0").unwrap();
        };
        let wait = Duration::from_secs(3);
        let (made, ()) = tokio::join!(h.san.create_vg_within("naa.aa", "san", wait), appear);
        made.unwrap();
        assert!(created(&h));
    }

    /// 등록한 뒤에는 볼륨 그룹이 경로 하나를 쥐어 묶지 못한다.
    #[tokio::test]
    async fn loose_paths_are_combined_before_the_vg_is_imported() {
        let h = host();
        h.runner
            .reply_seq("lsblk", vec![paths_of_aa(false), paths_of_aa(true)]);
        h.runner.reply(
            "systemctl is-active --quiet multipathd",
            CmdOutput::fail(3, ""),
        );
        std::fs::write(h.dir.path().join("dev/sdb"), "\0").unwrap();
        for device in ["/dev/sdb", "/dev/mapper/mpatha"] {
            holds(&h, device, "LVM2_member");
        }
        h.runner.reply("pvs", pvs("san", "u1", "sanlock"));
        let _ = h.san.import_vg("san", Some("u1")).await;
        let calls = h.runner.calls();
        let at = |line: &str| calls.iter().position(|c| c.starts_with(line));
        let on = at("systemctl enable --now multipathd").unwrap();
        let read = at("wipefs --no-act --noheadings --output TYPE /dev/mapper/mpatha").unwrap();
        let import = at("lvmdevices --adddev /dev/mapper/mpatha").unwrap();
        assert!(on < read && read < import, "{calls:?}");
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
        assert!(ran(&h, "lvmdevices").is_empty());
    }

    const MIB: u64 = 1 << 20;

    /// `naa.aa`(묶인 장치)에 100 MiB짜리 PV가 있는 볼륨 그룹 `u1`이 있고 장치는 `size`다.
    fn grown(h: &Host, size: u64) {
        holds(h, "/dev/mapper/mpatha", "LVM2_member");
        let row = format!(
            r#""vg_name":"san","vg_uuid":"u1","vg_lock_type":"sanlock","pv_size":"{}","pe_start":"{MIB}","vg_extent_size":"{}""#,
            100 * MIB,
            4 * MIB
        );
        let out = format!(r#"{{"report":[{{"pv":[{{{row}}}]}}]}}"#);
        h.runner.reply("pvs", CmdOutput::ok(out));
        h.runner
            .reply("blockdev --getsize64", CmdOutput::ok(format!("{size}\n")));
    }

    fn ran(h: &Host, program: &str) -> Vec<String> {
        let mut calls = h.runner.calls();
        calls.retain(|c| c.starts_with(program));
        calls
    }

    #[tokio::test]
    async fn a_pv_only_ever_grows() {
        let h = host();
        let resize = SanVgStep::Resize { uuid: "u1".into() };
        grown(&h, 200 * MIB);
        let sizes = h.san.vg_step(&resize).await.unwrap();
        let seen = |size_bytes| {
            vec![SanLunSize {
                wwid: "naa.aa".into(),
                size_bytes,
            }]
        };
        assert_eq!(sizes, seen(200 * MIB));
        assert_eq!(ran(&h, "multipathd"), ["multipathd resize map mpatha"]);
        // 99 MiB 가운데 할당 단위(4 MiB)만큼
        assert_eq!(h.san.grow_vg("u1", &sizes).await, Ok(96 * MIB));
        assert_eq!(ran(&h, "pvresize"), ["pvresize /dev/mapper/mpatha"]);
        // 그대로이거나 작아진 LUN에는 부르지 않는다.
        for size in [101 * MIB, 50 * MIB] {
            grown(&h, size);
            assert_eq!(h.san.grow_vg("u1", &seen(size)).await, Ok(0));
        }
        // 다른 볼륨 그룹이거나 그 사이 크기가 바뀜
        for (uuid, size) in [("u2", 50 * MIB), ("u1", 300 * MIB)] {
            let error = h.san.grow_vg(uuid, &seen(size)).await.unwrap_err();
            assert!(error.contains("changed"), "{error}");
        }
        assert_eq!(ran(&h, "pvresize").len(), 1);
        let other = SanVgStep::Resize { uuid: "u2".into() };
        assert_eq!(h.san.vg_step(&other).await, Ok(vec![]));
    }

    #[tokio::test]
    async fn only_an_empty_lun_joins_a_vg() {
        let h = host();
        sessions(&h, &[1]);
        let offer = SanVgStep::Offer {
            wwid: "naa.bb".into(),
            uuid: "u1".into(),
            target: Some("iqn.a".into()),
        };
        h.runner
            .reply("blockdev --getsize64", CmdOutput::ok("10\n"));
        h.runner.reply("vgs", CmdOutput::ok("  u1\n"));
        let lun = h.san.vg_step(&offer).await.unwrap().remove(0);
        assert_eq!(ran(&h, "lvmdevices"), ["lvmdevices --adddev /dev/sdd"]);
        let error = h.san.extend_vg("san", "u2", &lun).await.unwrap_err();
        assert!(error.contains("not the one"), "{error}");
        h.san.extend_vg("san", "u1", &lun).await.unwrap();
        assert_eq!(ran(&h, "vgextend"), ["vgextend san /dev/sdd"]);
        // 장치 파일을 쓰지 않는 노드에 만들지 않는다: 다른 볼륨 그룹이 가려진다.
        std::fs::remove_file(h.dir.path().join(DEVICES_FILE)).unwrap();
        h.san.vg_step(&offer).await.unwrap();
        assert_eq!(ran(&h, "lvmdevices").len(), 1);
        holds(&h, "/dev/sdd", "xfs");
        assert!(h.san.vg_step(&offer).await.is_err());
        assert!(h.san.extend_vg("san", "u1", &lun).await.is_err());
        assert_eq!(ran(&h, "vgextend").len(), 1);
    }

    #[tokio::test]
    async fn the_known_vg_is_imported() {
        let h = host();
        holds(&h, "/dev/sdd", "LVM2_member");
        h.runner.reply("pvs", pvs("san", "u1", "sanlock"));
        assert_eq!(h.san.import_vg("san", Some("u1")).await, Ok(true));
        assert_eq!(ran(&h, "lvmdevices"), ["lvmdevices --adddev /dev/sdd"]);
        // LUN 하나를 넣지 못해도 나머지는 넣는다.
        holds(&h, "/dev/mapper/mpatha", "LVM2_member");
        let gone = CmdOutput::fail(5, "device not found");
        h.runner
            .reply("lvmdevices --adddev /dev/mapper/mpatha", gone);
        let error = h.san.import_vg("san", Some("u1")).await.unwrap_err();
        assert!(error.contains("device not found"), "{error}");
        assert_eq!(
            ran(&h, "lvmdevices")[1..],
            [
                "lvmdevices --adddev /dev/mapper/mpatha",
                "lvmdevices --adddev /dev/sdd"
            ]
        );
        // 크기를 재지 못한 LUN이 있어도 나머지를 다시 읽는다.
        h.runner.reply(
            "blockdev --getsize64 /dev/mapper/mpatha",
            CmdOutput::fail(1, "no such device"),
        );
        h.runner
            .reply("blockdev --getsize64", CmdOutput::ok("10\n"));
        let resize = SanVgStep::Resize { uuid: "u1".into() };
        assert!(h.san.vg_step(&resize).await.is_err());
        assert_eq!(ran(&h, "blockdev --getsize64").len(), 2);
    }

    /// 스냅샷은 PV와 볼륨 그룹의 UUID까지 같다: 원본이 보이지 않아도 그 자리에 넣지 않는다.
    #[tokio::test]
    async fn a_copy_of_a_lun_is_not_taken_for_it() {
        let h = host();
        let row = r#""pv_uuid":"p-1","vg_name":"san","vg_uuid":"u1","vg_lock_type":"sanlock""#;
        let out = format!(r#"{{"report":[{{"pv":[{{{row}}}]}}]}}"#);
        h.runner.reply("pvs", CmdOutput::ok(out));
        holds(&h, "/dev/sdd", "LVM2_member");
        let listed = |id: &str| {
            let line = format!("IDTYPE=x IDNAME={id} DEVNAME=/dev/x PVID=p1 PART=0\n");
            std::fs::write(h.dir.path().join(DEVICES_FILE), line).unwrap();
        };
        let import = || h.san.import_vg("san", Some("u1"));
        listed("mpath-3aa");
        let error = import().await.unwrap_err();
        assert!(error.contains("LUN naa.bb is a copy"), "{error}");
        // 원본과 함께 보이면 LVM이 아는 것만 넣고 잰다.
        holds(&h, "/dev/mapper/mpatha", "LVM2_member");
        assert!(import().await.is_err());
        assert_eq!(
            ran(&h, "lvmdevices"),
            ["lvmdevices --adddev /dev/mapper/mpatha"]
        );
        h.runner
            .reply("blockdev --getsize64", CmdOutput::ok("10\n"));
        let resize = SanVgStep::Resize { uuid: "u1".into() };
        let sizes = h.san.vg_step(&resize).await.unwrap();
        let wwids: Vec<_> = sizes.iter().map(|s| &*s.wwid).collect();
        assert_eq!(wwids, ["naa.aa"]);
        // 아직 아무것도 모르면 어느 것이 원본인지 알 수 없다: 커진 LUN이 없다고 하지 않는다.
        for file in ["", "IDTYPE=devname IDNAME=/dev/sdd PVID=p1\n"] {
            std::fs::write(h.dir.path().join(DEVICES_FILE), file).unwrap();
            assert!(import().await.is_err());
            let error = h.san.vg_step(&resize).await.unwrap_err();
            assert!(error.contains("is a copy"), "{error}");
        }
        assert_eq!(ran(&h, "lvmdevices").len(), 1);
        // 다중 경로가 켜지기 전에 적은 이름도 같은 LUN이다.
        holds(&h, "/dev/mapper/mpatha", "");
        listed("naa.bb");
        assert_eq!(import().await, Ok(true));
        // 이름이 다른 LUN의 이름으로 시작한다.
        let wwid = "sys/devices/platform/host3/session1/target3:0:0/3:0:0:1/wwid";
        std::fs::write(h.dir.path().join(wwid), "t10.LIO-ORG vol1\n").unwrap();
        listed("t10.LIO-ORG_vol10");
        assert!(import().await.is_err());
        listed("mpath-1LIO-ORG_vol1");
        assert_eq!(import().await, Ok(true));
    }

    /// 타깃 `iqn.a`의 iSCSI 세션 `numbers`
    fn sessions(h: &Host, numbers: &[u32]) {
        for n in numbers {
            let at = format!("sys/class/iscsi_session/session{n}");
            let at = h.dir.path().join(at);
            std::fs::create_dir_all(&at).unwrap();
            std::fs::write(at.join("targetname"), "iqn.a").unwrap();
            std::fs::write(at.join("state"), "LOGGED_IN\n").unwrap();
        }
    }

    /// 접속 정보가 없는 풀은 스스로 붙지 않는다: 훑어보기만 한 타깃의 LUN은 재부팅하면 사라진다.
    #[tokio::test]
    async fn a_pool_without_a_connection_takes_no_lun_that_would_disappear() {
        let h = host();
        sessions(&h, &[1, 2]);
        h.runner
            .reply("blockdev --getsize64", CmdOutput::ok("10\n"));
        let offer = SanVgStep::Offer {
            wwid: "naa.bb".into(),
            uuid: "u1".into(),
            target: None,
        };
        let error = h.san.vg_step(&offer).await.unwrap_err();
        assert!(error.contains("is on iqn.a, which"), "{error}");
        assert!(ran(&h, "lvmdevices").is_empty());
        // 볼륨 그룹이 이미 그 타깃에 있다(관리자가 스스로 붙게 했다).
        holds(&h, "/dev/mapper/mpatha", "LVM2_member");
        h.runner.reply("pvs", pvs("san", "u1", "sanlock"));
        assert!(h.san.vg_step(&offer).await.is_ok());
        // 그 타깃에 보이는 것이 다른 타깃에 있는 LUN의 스냅샷이다.
        let row = r#""pv_uuid":"p-1","vg_name":"san","vg_uuid":"u1","vg_lock_type":"sanlock""#;
        let out = format!(r#"{{"report":[{{"pv":[{{{row}}}]}}]}}"#);
        h.runner.reply("pvs", CmdOutput::ok(out));
        holds(&h, "/dev/nvme1n1", "LVM2_member");
        let error = h.san.vg_step(&offer).await.unwrap_err();
        assert!(error.contains("is a copy"), "{error}");
        for (original, ok) in [("uuid.cc", false), ("mpath-3aa", true)] {
            let line = format!("IDTYPE=x IDNAME={original} PVID=p1\n");
            std::fs::write(h.dir.path().join(DEVICES_FILE), line).unwrap();
            let got = h.san.vg_step(&offer).await;
            assert_eq!(got.is_ok(), ok, "{original}: {got:?}");
        }
    }

    /// FC는 커널이 붙인다. 훑어보기가 남긴 iSCSI 경로가 섞여도 FC LUN이다.
    #[tokio::test]
    async fn an_fc_pool_takes_every_fc_lun_and_no_other() {
        let h = host();
        sessions(&h, &[1, 2]);
        let root = h.dir.path();
        for (n, name, wwid) in [(5, "sde", "naa.aa"), (6, "sdf", "naa.bb")] {
            let at = format!("sys/devices/pci0/host{n}/rport-{n}:0-0/target{n}:0:0/{n}:0:0:0");
            let (at, block) = (root.join(at), root.join("sys/class/block").join(name));
            for dir in [&at, &block] {
                std::fs::create_dir_all(dir).unwrap();
            }
            std::fs::write(at.join("wwid"), wwid).unwrap();
            std::os::unix::fs::symlink(at, block.join("device")).unwrap();
        }
        std::fs::write(root.join("dev/mapper/mpathb"), "\0").unwrap();
        let list = |disks: &[(&str, &str)]| {
            let disk = |(name, map): &(&str, &str)| {
                let map = format!(r#"{{"name":"/dev/mapper/{map}","type":"mpath","size":10}}"#);
                format!(r#"{{"name":"/dev/{name}","type":"disk","size":10,"children":[{map}]}}"#)
            };
            let disks: Vec<_> = disks.iter().map(disk).collect();
            let list = format!(r#"{{"blockdevices":[{}]}}"#, disks.join(","));
            h.runner.reply("lsblk", CmdOutput::ok(list));
        };
        h.runner
            .reply("blockdev --getsize64", CmdOutput::ok("10\n"));
        holds(&h, "/dev/mapper/mpatha", "LVM2_member");
        h.runner.reply("pvs", pvs("san", "u1", "sanlock"));
        let offer = SanVgStep::Offer {
            wwid: "naa.bb".into(),
            uuid: "u1".into(),
            target: None,
        };
        let vg = [("sdb", "mpatha"), ("sde", "mpatha")];
        list(&[vg[0], vg[1], ("sdd", "mpathb")]);
        let error = h.san.vg_step(&offer).await.unwrap_err();
        assert!(error.contains("is on iqn.a, which"), "{error}");
        list(&[vg[0], vg[1], ("sdd", "mpathb"), ("sdf", "mpathb")]);
        assert!(h.san.vg_step(&offer).await.is_ok());
        // 커널 다중 경로 NVMe
        assert!(!on_fc(root, "nvme1n1"));
        let one = "sys/class/block/nvme1n1/device/nvme2/transport";
        std::fs::write(root.join(one), "fc\n").unwrap();
        assert!(on_fc(root, "nvme1n1"));
    }

    /// 꺼진 데몬 `units`만 없는 노드
    fn without(h: &Host, units: &[&str]) {
        for unit in units {
            let line = format!("systemctl is-active --quiet {unit}.service");
            h.runner.reply(&line, CmdOutput::fail(3, ""));
        }
    }

    /// dlm 볼륨 그룹에는 sanlock과 wdmd가 없다. 크기만 다시 읽는 노드는 잠금을 준비하지 않았어도 된다.
    #[tokio::test]
    async fn only_the_daemons_in_use_are_needed() {
        let h = host();
        without(&h, &["wdmd", "sanlock"]);
        grown(&h, 200 * MIB);
        let resize = SanVgStep::Resize { uuid: "u1".into() };
        let sizes = h.san.vg_step(&resize).await.unwrap();
        assert_eq!(h.san.grow_vg("u1", &sizes).await, Ok(96 * MIB));
        without(&h, &["lvmlockd"]);
        assert_eq!(h.san.vg_step(&resize).await.unwrap(), sizes);
        let error = h.san.grow_vg("u1", &sizes).await.unwrap_err();
        assert!(error.contains("lvmlockd"), "{error}");
    }

    #[tokio::test]
    async fn a_lun_must_be_on_the_target_of_the_pool() {
        let h = host();
        sessions(&h, &[1, 2]);
        h.runner
            .reply("blockdev --getsize64", CmdOutput::ok("10\n"));
        let offer = |wwid: &str, target: &str| SanVgStep::Offer {
            wwid: wwid.into(),
            uuid: "u1".into(),
            target: Some(target.into()),
        };
        for (wwid, target, error) in [
            ("naa.aa", "iqn.a", None),
            ("uuid.cc", "nqn.x:y", None),
            ("naa.aa", "iqn.b", Some("is not on iqn.b")),
            ("uuid.cc", "iqn.a", Some("is not on iqn.a")),
            // 포털 하나로만 보인다.
            ("naa.bb", "iqn.a", Some("has one path")),
        ] {
            let got = h.san.vg_step(&offer(wwid, target)).await;
            match error {
                None => assert!(got.is_ok(), "{got:?}"),
                Some(why) => assert!(got.clone().unwrap_err().contains(why), "{got:?}"),
            }
        }
        assert_eq!(ran(&h, "lvmdevices").len(), 2);
    }

    /// LVM은 표지부터 쓴다: 실패하면 비어 있던 대로 되돌린다.
    #[tokio::test]
    async fn a_failed_extension_leaves_the_lun_empty() {
        let h = host();
        h.runner
            .reply("blockdev --getsize64", CmdOutput::ok("10\n"));
        h.runner.reply("vgs", CmdOutput::ok("  u1\n"));
        let lun = SanLunSize {
            wwid: "naa.bb".into(),
            size_bytes: 10,
        };
        let why = "VG san lock failed: held by other host.";
        h.runner.reply("vgextend", CmdOutput::fail(5, why));
        // 볼륨 그룹에 들어갔거나 표지가 없다.
        h.runner.reply("pvremove", CmdOutput::fail(5, "used by VG"));
        let error = h.san.extend_vg("san", "u1", &lun).await.unwrap_err();
        assert!(error.contains("held by other host"), "{error}");
        assert!(ran(&h, "blkdiscard").is_empty());
        h.runner.reply("pvremove", CmdOutput::ok(""));
        let error = h.san.extend_vg("san", "u1", &lun).await.unwrap_err();
        assert!(error.contains("held by other host"), "{error}");
        let cleared = ["blkdiscard --zeroout --length 1048576 /dev/sdd"];
        assert_eq!(ran(&h, "blkdiscard"), cleared);
        // 만들기는 표지 뒤에 sanlock 임대도 쓴다.
        h.runner.reply("vgcreate", CmdOutput::fail(5, why));
        assert!(h.san.create_vg("naa.bb", "new").await.is_err());
        let cleared = "blkdiscard --zeroout --length 1074790400 /dev/sdd";
        assert_eq!(ran(&h, "blkdiscard").last().unwrap(), cleared);
    }

    /// 묶이지 않은 LUN이 있으면 까닭을 바로 알리고, 다른 LUN도 늘리지 않는다.
    #[tokio::test]
    async fn nothing_grows_while_a_lun_has_loose_paths() {
        let h = host();
        let disk = |n: &str| format!(r#"{{"name":"/dev/{n}","type":"disk","size":10}}"#);
        let disks = [disk("sdd"), disk("sdb"), disk("sdc")].join(",");
        let list = format!(r#"{{"blockdevices":[{disks}]}}"#);
        h.runner.reply("lsblk", CmdOutput::ok(list));
        grown(&h, 200 * MIB);
        for device in ["/dev/sdb", "/dev/sdd"] {
            holds(&h, device, "LVM2_member");
        }
        let size = |wwid: &str| SanLunSize {
            wwid: wwid.into(),
            size_bytes: 200 * MIB,
        };
        let sizes = [size("naa.bb"), size("naa.aa")];
        let error = h.san.grow_vg("u1", &sizes).await.unwrap_err();
        assert!(error.contains("did not combine"), "{error}");
        assert!(ran(&h, "pvresize").is_empty());
        assert!(h.san.grow_vg("u1", &sizes[..1]).await.is_ok());
    }
}
