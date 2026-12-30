//! 켤 때 VM 디스크를 opld가 열어 QEMU에 물려준다(계획 98-2): QEMU는 `-add-fd`의 fdset으로 열고 경로를 보지 않는다.
//! qcow2 backing은 헤더를 읽어 체인을 찾고 모두 읽기 전용으로 연다(헤더의 상대 이름은 fdset에서 풀리지 않는다).

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};

use orbivisor_qemu::{PassedDisk, PassedFds, PassedImage, PassedTap, RuntimePaths};
use orbivisor_types::runtime::{
    DiskKind, ImageFormat, LiveRestoreDisk, LiveRestoreSource, RuntimeDisk, VmRuntimeSpec,
};
use orbivisor_types::vm::NicModel;

use crate::DriverError;

/// backing 체인의 최대 깊이(연결 복제의 기반 — 보통 하나)
const MAX_CHAIN: usize = 16;
/// qcow2 헤더 확장: backing 형식
const EXT_BACKING_FORMAT: u32 = 0xE279_2ACA;

/// 연 디스크: QEMU에 넘길 모양과 그 fd(자식을 띄울 때까지 쥔다 — `O_CLOEXEC`로 열어 다른 자식에게 새지 않는다).
#[derive(Debug, Default)]
pub(crate) struct OpenedDisks {
    pub passed: Vec<Option<PassedDisk>>,
    /// CD 드라이브(`cd{i}`·`cidata`·`tools`)마다 매체 fd(계획 98-3)
    pub media: Vec<(String, RawFd)>,
    /// 라이브 복원 원본이 옛 qcow2 백업 체인인 디스크마다 그 파일들의 fd(계획 98-3)
    pub live_chains: Vec<Option<Vec<RawFd>>>,
    /// tap NIC마다 opld가 연 tap 큐와 vhost-net의 fd(계획 98-4·139-1)
    pub taps: Vec<Option<PassedTap>>,
    /// 직렬 콘솔 기록 파일의 fd(계획 138-2, virt VM만)
    pub serial_log: Option<RawFd>,
    /// 공유 폴더마다 virtiofsd에 이은 연결(계획 194 2부)
    pub shares: Vec<RawFd>,
    fds: Vec<OwnedFd>,
    /// 이 VM만 쓰는 fd(읽고 쓰는 디스크 — 계획 98-6 라벨). 나머지(backing·매체·읽기 전용 디스크)는 여러 VM이 읽는다.
    private: Vec<RawFd>,
    /// 파일이 아니라 장치·소켓인 fd(tap 큐·vhost-net·공유 폴더 — 라벨을 붙이지 않는다)
    devices: Vec<RawFd>,
}

impl OpenedDisks {
    /// 명령줄에 넘길 모양
    pub fn passed_fds(&self) -> PassedFds<'_> {
        PassedFds {
            disks: &self.passed,
            media: &self.media,
            live_chains: &self.live_chains,
            taps: &self.taps,
            secrets: None,
            serial_log: self.serial_log,
            shares: &self.shares,
        }
    }

    /// 공유 폴더의 virtiofsd에 이은 연결(계획 194 2부)을 자식을 띄울 때까지 쥐고 넘긴다. 명령줄의 차례대로 부른다.
    pub fn keep_share(&mut self, socket: OwnedFd) {
        let fd = keep(&mut self.fds, socket);
        self.devices.push(fd);
        self.shares.push(fd);
    }

    /// 직렬 콘솔 기록 파일(계획 138-2)을 자식을 띄울 때까지 쥐고 넘긴다. 이 VM만 쓰는 파일이다(범주 라벨).
    pub fn keep_serial_log(&mut self, file: File) {
        let fd = keep(&mut self.fds, file.into());
        self.private.push(fd);
        self.serial_log = Some(fd);
    }

    /// NIC `nics`의 tap을 큐마다 연다(`net`이 tap을 만든 뒤 — 계획 98-4·139-1). 사용자 NIC와 여는 법이 없는 `net`(시험의
    /// 가짜)은 None이다. `vhost`(가속이 KVM)면 tap을 연 virtio NIC에 큐마다 vhost-net fd도 연다(못 열면 그 NIC는 vhost 없이).
    pub fn open_taps(
        &mut self,
        net: Option<&dyn crate::HostNet>,
        nics: &[orbivisor_types::runtime::RuntimeNic],
        vhost: bool,
    ) -> Result<(), DriverError> {
        for nic in nics {
            let tap = match (&nic.backend, net) {
                (orbivisor_types::runtime::NicBackend::Tap { ifname, .. }, Some(net)) => {
                    let fds = net.open_tap(ifname, nic.queues)?;
                    let vhostfds = if vhost && !fds.is_empty() && nic.model == NicModel::Virtio {
                        crate::net::open_vhosts(net, fds.len(), ifname)
                    } else {
                        Vec::new()
                    };
                    let mut keep_device = |fd| {
                        let fd = keep(&mut self.fds, fd);
                        self.devices.push(fd);
                        fd
                    };
                    let fds: Vec<RawFd> = fds.into_iter().map(&mut keep_device).collect();
                    let vhostfds = vhostfds.into_iter().map(&mut keep_device).collect();
                    (!fds.is_empty()).then_some(PassedTap { fds, vhostfds })
                }
                _ => None,
            };
            self.taps.push(tap);
        }
        Ok(())
    }

    /// 넘길 파일에 SELinux 문맥을 붙인다(계획 98-6): 이 VM만 쓰는 디스크는 범주 `c`, 나머지는 범주 없는 공유 문맥. tap과
    /// vhost-net은 파일이 아니라 장치(`/dev/net/tun`·`/dev/vhost-net`)이므로 두지 않는다.
    pub fn label(&self, c: crate::selinux::Categories) -> std::io::Result<()> {
        let private = crate::selinux::private(c);
        for fd in &self.fds {
            let raw = fd.as_raw_fd();
            if self.devices.contains(&raw) {
                continue;
            }
            let ctx = if self.private.contains(&raw) {
                private.as_str()
            } else {
                crate::selinux::SHARED
            };
            crate::selinux::set_fd(fd.as_fd(), ctx)?;
        }
        Ok(())
    }

    /// 자식에서 `FD_CLOEXEC`를 풀 fd들
    pub fn raw(&self) -> Vec<RawFd> {
        self.fds.iter().map(AsRawFd::as_raw_fd).collect()
    }

    /// `cmd`가 띄울 자식에 fd를 물려준다(fork 뒤 `FD_CLOEXEC`만 푼다 — 번호는 그대로다).
    pub fn inherit(&self, cmd: &mut tokio::process::Command) {
        let fds = self.raw();
        if fds.is_empty() {
            return;
        }
        // SAFETY: fcntl(F_SETFD) 시스템 호출만 부른다 — fork 뒤에 불러도 되는 것이다. fd는 자식을 띄울 때까지 열려 있다.
        unsafe {
            cmd.pre_exec(move || {
                for fd in &fds {
                    rustix::io::fcntl_setfd(
                        BorrowedFd::borrow_raw(*fd),
                        rustix::io::FdFlags::empty(),
                    )?;
                }
                Ok(())
            });
        }
    }
}

/// 켤 VM `vm`이 경로로 열던 것을 모두 연다: 디스크([`open_disks`]), 매체를 넣은 CD 드라이브(cmdline과 같은 차례 —
/// 씨앗 `cidata`는 cloud-init이 있을 때, 도구 CD는 `tools_cd`일 때), 라이브 복원(`live`)의 옛 qcow2 백업 체인.
pub(crate) fn open_launch(
    vm: &VmRuntimeSpec,
    paths: &RuntimePaths,
    live: &[LiveRestoreDisk],
) -> Result<OpenedDisks, DriverError> {
    let mut out = open_disks(&vm.disks)?;
    let cds = vm
        .cdroms
        .iter()
        .enumerate()
        .filter_map(|(i, cd)| Some((format!("cd{i}"), cd.medium.as_ref()?.path.as_path())));
    let seed = vm
        .cloud_init
        .as_ref()
        .map(|_| ("cidata".to_string(), paths.cidata.as_path()));
    let tools = vm
        .tools_iso
        .as_deref()
        .filter(|_| vm.tools_cd)
        .map(|p| ("tools".to_string(), p));
    for (name, path) in cds.chain(seed).chain(tools) {
        let file = File::open(path).map_err(|e| cannot_open(path, e))?;
        let fd = keep(&mut out.fds, file.into());
        out.media.push((name, fd));
    }
    for lr in live {
        let chain = match &lr.source {
            LiveRestoreSource::Qcow2 { chain } if !lr.pivoted => chain,
            _ => {
                out.live_chains.push(None);
                continue;
            }
        };
        let mut fds = Vec::with_capacity(chain.len());
        for path in chain {
            let file = File::open(path).map_err(|e| cannot_open(path, e))?;
            fds.push(keep(&mut out.fds, file.into()));
        }
        out.live_chains.push(Some(fds));
    }
    Ok(out)
}

/// 파일·블록 디스크를 모두 연다([`open_disk`]). RBD는 넘기지 않는다. 체인을 fd로 나타낼 수 없는 qcow2(json·프로토콜
/// backing, 외부 데이터 파일)는 넘기지 않고 경로로 둔다(경고).
pub(crate) fn open_disks(disks: &[RuntimeDisk]) -> Result<OpenedDisks, DriverError> {
    let mut out = OpenedDisks::default();
    for disk in disks {
        let pass = open_disk(disk)?.map(|opened| {
            let fd = keep(&mut out.fds, opened.file);
            // 공유 디스크(계획 121)는 여러 VM이 열므로 범주 없는 라벨이다.
            if !disk.read_only && !disk.shared {
                out.private.push(fd);
            }
            let backing = opened
                .backing
                .into_iter()
                .map(|(file, format)| PassedImage {
                    fd: keep(&mut out.fds, file),
                    format,
                })
                .collect();
            PassedDisk { fd, backing }
        });
        out.passed.push(pass);
    }
    Ok(out)
}

/// 연 디스크 하나와 그 qcow2 backing 체인(위에서부터, 읽기 전용)
#[derive(Debug)]
pub(crate) struct OpenedDisk {
    pub file: OwnedFd,
    pub backing: Vec<(OwnedFd, ImageFormat)>,
}

/// 파일·블록 디스크 하나를 연다(읽기 전용 디스크는 읽기만). RBD이거나 체인을 fd로 나타낼 수 없으면 None(경로로 둔다).
pub(crate) fn open_disk(disk: &RuntimeDisk) -> Result<Option<OpenedDisk>, DriverError> {
    let chain = match (disk.kind, disk.format) {
        (DiskKind::Rbd, _) => return Ok(None),
        (DiskKind::File, ImageFormat::Qcow2) => match backing_chain(&disk.path) {
            Ok(Some(chain)) => chain,
            Ok(None) => return Ok(None),
            Err(e) => return Err(cannot_open(&disk.path, e)),
        },
        _ => Vec::new(),
    };
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(!disk.read_only);
    // 공유 디스크(계획 121)는 QEMU가 `cache.direct=on`으로 연다 — fdset의 fd도 O_DIRECT여야 QEMU가 받는다(리눅스).
    #[cfg(target_os = "linux")]
    if disk.shared {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_DIRECT);
    }
    let file = options
        .open(&disk.path)
        .map_err(|e| cannot_open(&disk.path, e))?;
    let mut backing = Vec::with_capacity(chain.len());
    for (path, format) in chain {
        let file = File::open(&path).map_err(|e| cannot_open(&path, e))?;
        backing.push((file.into(), format));
    }
    Ok(Some(OpenedDisk {
        file: file.into(),
        backing,
    }))
}

fn keep(fds: &mut Vec<OwnedFd>, fd: OwnedFd) -> RawFd {
    let raw = fd.as_raw_fd();
    fds.push(fd);
    raw
}

/// QEMU가 열지 못했을 때와 같은 시작 실패
fn cannot_open(path: &Path, e: std::io::Error) -> DriverError {
    DriverError::StartFailed(format!("could not open {}: {e}", path.display()))
}

/// qcow2 `top`의 backing 체인(위에서부터 경로·형식). fd로 나타낼 수 없으면 None.
fn backing_chain(top: &Path) -> std::io::Result<Option<Vec<(PathBuf, ImageFormat)>>> {
    let mut chain = Vec::new();
    let mut image = top.to_path_buf();
    loop {
        let Some(header) = qcow2_backing(&mut File::open(&image)?)? else {
            return Ok(Some(chain));
        };
        let Backing::File { name, format } = header else {
            tracing::warn!(image = %image.display(), "qcow2 image cannot be passed as a descriptor; QEMU opens it by path");
            return Ok(None);
        };
        if chain.len() == MAX_CHAIN || name.contains(':') {
            // json:·프로토콜(nbd: 등) 이름
            tracing::warn!(image = %image.display(), backing = %name, "qcow2 backing cannot be passed as a descriptor; QEMU opens it by path");
            return Ok(None);
        }
        // 상대 이름은 그 이미지의 디렉터리에서 푼다(QEMU와 같다).
        let path = match image.parent() {
            Some(dir) => dir.join(&name),
            None => PathBuf::from(&name),
        };
        let format = match format {
            Some(f) => f,
            None => probe(&path)?,
        };
        chain.push((path.clone(), format));
        if format == ImageFormat::Raw {
            return Ok(Some(chain));
        }
        image = path;
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Backing {
    File {
        name: String,
        format: Option<ImageFormat>,
    },
    /// 외부 데이터 파일이나 모르는 backing 형식
    Unsupported,
}

/// qcow2 헤더의 backing(없으면 None). 헤더는 빅엔디언이다.
fn qcow2_backing(f: &mut File) -> std::io::Result<Option<Backing>> {
    let mut h = [0u8; 104];
    let n = read_up_to(f, &mut h)?;
    if n < 72 || !h.starts_with(b"QFI\xfb") {
        return Err(std::io::Error::other("not a qcow2 image"));
    }
    let be32 = |at: usize| u32::from_be_bytes(h[at..at + 4].try_into().unwrap());
    let be64 = |at: usize| u64::from_be_bytes(h[at..at + 8].try_into().unwrap());
    let version = be32(4);
    let (offset, size) = (be64(8), be32(16) as usize);
    if offset == 0 {
        return Ok(None);
    }
    // incompatible_features bit 2: 외부 데이터 파일
    if version >= 3 && n >= 104 && be64(72) & 4 != 0 {
        return Ok(Some(Backing::Unsupported));
    }
    if size == 0 || size > 1023 {
        return Err(std::io::Error::other("bad qcow2 backing file name"));
    }
    let mut name = vec![0u8; size];
    f.seek(SeekFrom::Start(offset))?;
    f.read_exact(&mut name)?;
    let name = String::from_utf8(name).map_err(std::io::Error::other)?;
    // 헤더 확장은 헤더 끝(v2는 72, v3는 header_length)부터 backing 이름 앞까지다.
    let mut at = if version >= 3 && n >= 104 {
        be32(100) as u64
    } else {
        72
    };
    let mut format = None;
    while at + 8 <= offset {
        let mut ext = [0u8; 8];
        f.seek(SeekFrom::Start(at))?;
        f.read_exact(&mut ext)?;
        let kind = u32::from_be_bytes(ext[..4].try_into().unwrap());
        let len = u32::from_be_bytes(ext[4..].try_into().unwrap()) as u64;
        if kind == 0 {
            break;
        }
        if kind == EXT_BACKING_FORMAT {
            let mut data = vec![0u8; len.min(32) as usize];
            f.read_exact(&mut data)?;
            format = match data.as_slice() {
                b"qcow2" => Some(ImageFormat::Qcow2),
                b"raw" => Some(ImageFormat::Raw),
                _ => return Ok(Some(Backing::Unsupported)),
            };
        }
        at += 8 + len.div_ceil(8) * 8;
    }
    Ok(Some(Backing::File { name, format }))
}

/// backing 형식이 헤더에 없으면 QEMU처럼 내용으로 고른다(qcow2 매직이 아니면 raw).
fn probe(path: &Path) -> std::io::Result<ImageFormat> {
    let mut magic = [0u8; 4];
    let n = read_up_to(&mut File::open(path)?, &mut magic)?;
    Ok(if n == 4 && &magic == b"QFI\xfb" {
        ImageFormat::Qcow2
    } else {
        ImageFormat::Raw
    })
}

fn read_up_to(f: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// qcow2 v3 헤더(104바이트) + 확장 + backing 이름
    fn qcow2(
        dir: &Path,
        name: &str,
        backing: Option<(&str, Option<&str>)>,
        data_file: bool,
    ) -> PathBuf {
        let mut h = vec![0u8; 104];
        h[..4].copy_from_slice(b"QFI\xfb");
        h[4..8].copy_from_slice(&3u32.to_be_bytes());
        h[100..104].copy_from_slice(&104u32.to_be_bytes());
        if data_file {
            h[72..80].copy_from_slice(&4u64.to_be_bytes());
        }
        if let Some((file, format)) = backing {
            if let Some(fmt) = format {
                h.extend(EXT_BACKING_FORMAT.to_be_bytes());
                h.extend((fmt.len() as u32).to_be_bytes());
                h.extend(fmt.as_bytes());
                h.resize(h.len().div_ceil(8) * 8, 0);
            }
            h.extend([0u8; 8]);
            let offset = h.len() as u64;
            h.extend(file.as_bytes());
            h[8..16].copy_from_slice(&offset.to_be_bytes());
            h[16..20].copy_from_slice(&(file.len() as u32).to_be_bytes());
        }
        let path = dir.join(name);
        std::fs::write(&path, h).unwrap();
        path
    }

    fn disk(path: PathBuf, format: ImageFormat, read_only: bool) -> RuntimeDisk {
        RuntimeDisk {
            shared: false,
            secrets: Default::default(),
            path,
            kind: DiskKind::File,
            rbd: None,
            format,
            bus: orbivisor_types::vm::DiskBus::VirtioBlk,
            boot_order: None,
            serial: None,
            wwn: None,
            read_only,
            discard: false,
        }
    }

    /// 연결 복제: 상대 이름을 이미지 디렉터리에서 풀고, 헤더의 형식(없으면 내용)으로 체인을 끝까지 따라간다.
    #[test]
    fn the_chain_follows_relative_names_and_formats() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("base.raw"), b"raw data").unwrap();
        qcow2(dir.path(), "mid.qcow2", Some(("base.raw", None)), false);
        let top = qcow2(
            dir.path(),
            "top.qcow2",
            Some(("mid.qcow2", Some("qcow2"))),
            false,
        );
        assert_eq!(
            backing_chain(&top).unwrap().unwrap(),
            [
                (dir.path().join("mid.qcow2"), ImageFormat::Qcow2),
                (dir.path().join("base.raw"), ImageFormat::Raw),
            ]
        );
        let alone = qcow2(dir.path(), "alone.qcow2", None, false);
        assert_eq!(backing_chain(&alone).unwrap().unwrap(), []);
    }

    /// json·프로토콜 backing, 외부 데이터 파일, 모르는 형식은 fd로 넘기지 않는다(QEMU가 경로로 연다).
    #[test]
    fn chains_a_descriptor_cannot_express_fall_back_to_paths() {
        let dir = tempfile::tempdir().unwrap();
        let json = qcow2(
            dir.path(),
            "j.qcow2",
            Some(("json:{\"driver\":\"raw\"}", None)),
            false,
        );
        assert_eq!(backing_chain(&json).unwrap(), None);
        let data = qcow2(dir.path(), "d.qcow2", Some(("x.raw", Some("raw"))), true);
        assert_eq!(backing_chain(&data).unwrap(), None);
        let vmdk = qcow2(dir.path(), "v.qcow2", Some(("x.vmdk", Some("vmdk"))), false);
        assert_eq!(backing_chain(&vmdk).unwrap(), None);
        // 넘기지 않은 디스크는 None, 다른 디스크는 그대로 넘긴다.
        let raw = dir.path().join("r.raw");
        std::fs::write(&raw, b"x").unwrap();
        let opened = open_disks(&[
            disk(json, ImageFormat::Qcow2, false),
            disk(raw, ImageFormat::Raw, false),
        ])
        .unwrap();
        assert_eq!(opened.passed[0], None);
        assert!(opened.passed[1].as_ref().unwrap().backing.is_empty());
        assert_eq!(opened.raw().len(), 1);
    }

    /// 디스크는 읽기 전용 디스크만 읽기로, backing은 모두 읽기로 연다. 없는 파일은 시작 실패다.
    #[test]
    fn disks_open_with_their_access_and_missing_files_fail_the_start() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("base.raw"), b"raw data").unwrap();
        let top = qcow2(
            dir.path(),
            "top.qcow2",
            Some(("base.raw", Some("raw"))),
            false,
        );
        let ro = dir.path().join("ro.raw");
        std::fs::write(&ro, b"x").unwrap();
        let opened = open_disks(&[
            disk(top, ImageFormat::Qcow2, false),
            disk(ro, ImageFormat::Raw, true),
        ])
        .unwrap();
        let mode = |fd: RawFd| {
            let fd = unsafe { BorrowedFd::borrow_raw(fd) };
            rustix::fs::fcntl_getfl(fd).unwrap() & rustix::fs::OFlags::RWMODE
        };
        let top = opened.passed[0].as_ref().unwrap();
        assert_eq!(mode(top.fd), rustix::fs::OFlags::RDWR);
        assert_eq!(top.backing.len(), 1);
        assert_eq!(top.backing[0].format, ImageFormat::Raw);
        assert_eq!(mode(top.backing[0].fd), rustix::fs::OFlags::RDONLY);
        assert_eq!(
            mode(opened.passed[1].as_ref().unwrap().fd),
            rustix::fs::OFlags::RDONLY
        );
        let missing = disk(dir.path().join("gone.raw"), ImageFormat::Raw, false);
        assert!(matches!(
            open_disks(&[missing]).unwrap_err(),
            DriverError::StartFailed(m) if m.contains("gone.raw")
        ));
    }
}
