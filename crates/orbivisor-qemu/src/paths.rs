use std::path::{Path, PathBuf};

use thiserror::Error;
use uuid::Uuid;

/// macOS의 sun_path 한도(104바이트)에서 NUL 종단 1바이트를 뺀 값. Linux(108)보다 작아 이쪽에 맞춘다.
pub const MAX_SOCKET_PATH: usize = 103;

/// VM 하나의 런타임 파일 위치: `{run_dir}/vm/{uuid}/...`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimePaths {
    pub dir: PathBuf,
    pub qmp_socket: PathBuf,
    pub vnc_socket: PathBuf,
    /// 강한 격리 컨테이너의 직렬 포트(계획 176). 그 컨테이너만 QEMU가 만든다.
    pub serial_socket: PathBuf,
    /// 게스트 에이전트(QGA) 채널. `guest_agent`인 VM만 QEMU가 만든다.
    pub qga_socket: PathBuf,
    /// Orbivisor 게스트 에이전트 채널(계획 96, `io.orbivisor.agent.0`). 그 포트를 단 VM만 QEMU가 만든다.
    pub agent_socket: PathBuf,
    /// 부하 분산 프록시(계획 178-2)의 에이전트 포트
    pub proxy_socket: PathBuf,
    /// swtpm 제어 채널(계획 59). `tpm`인 VM만 swtpm이 만든다.
    pub tpm_socket: PathBuf,
    /// swtpm의 pid 파일
    pub tpm_pidfile: PathBuf,
    pub pidfile: PathBuf,
    pub uefi_vars: PathBuf,
    /// cloud-init NoCloud 씨앗 ISO(계획 57). `cloud_init`이 있는 VM만 드라이버가 쓴다.
    pub cidata: PathBuf,
}

#[derive(Debug, Error, PartialEq, Eq)]
#[error("socket path {path:?} is {len} bytes; the limit is {MAX_SOCKET_PATH}")]
pub struct PathError {
    pub path: PathBuf,
    pub len: usize,
}

impl RuntimePaths {
    pub fn new(run_dir: &Path, id: Uuid) -> Result<Self, PathError> {
        let dir = run_dir.join("vm").join(id.to_string());
        let paths = Self {
            qmp_socket: dir.join("qmp.sock"),
            vnc_socket: dir.join("vnc.sock"),
            serial_socket: dir.join("tty.sock"),
            qga_socket: dir.join("qga.sock"),
            agent_socket: dir.join("oga.sock"),
            proxy_socket: dir.join("lbp.sock"),
            tpm_socket: dir.join("tpm.sock"),
            tpm_pidfile: dir.join("swtpm.pid"),
            pidfile: dir.join("qemu.pid"),
            uefi_vars: dir.join("uefi-vars.fd"),
            cidata: dir.join("cidata.iso"),
            dir,
        };
        for sock in [
            &paths.qmp_socket,
            &paths.vnc_socket,
            &paths.serial_socket,
            &paths.qga_socket,
            &paths.agent_socket,
            &paths.proxy_socket,
            &paths.tpm_socket,
        ] {
            let len = sock.as_os_str().len();
            if len > MAX_SOCKET_PATH {
                return Err(PathError {
                    path: sock.clone(),
                    len,
                });
            }
        }
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lays_out_files_under_vm_dir() {
        let id = Uuid::nil();
        let p = RuntimePaths::new(Path::new("/run/orbivisor"), id).unwrap();
        let dir = "/run/orbivisor/vm/00000000-0000-0000-0000-000000000000";
        assert_eq!(p.dir, Path::new(dir));
        assert_eq!(p.qmp_socket, Path::new(dir).join("qmp.sock"));
        assert_eq!(p.vnc_socket, Path::new(dir).join("vnc.sock"));
        assert_eq!(p.qga_socket, Path::new(dir).join("qga.sock"));
        assert_eq!(p.agent_socket, Path::new(dir).join("oga.sock"));
        assert_eq!(p.tpm_socket, Path::new(dir).join("tpm.sock"));
        assert_eq!(p.tpm_pidfile, Path::new(dir).join("swtpm.pid"));
        assert_eq!(p.pidfile, Path::new(dir).join("qemu.pid"));
        assert_eq!(p.uefi_vars, Path::new(dir).join("uefi-vars.fd"));
        assert_eq!(p.cidata, Path::new(dir).join("cidata.iso"));
    }

    #[test]
    fn rejects_socket_paths_over_the_limit() {
        let long = Path::new("/").join("x".repeat(60));
        let err = RuntimePaths::new(&long, Uuid::nil()).unwrap_err();
        assert!(err.len > MAX_SOCKET_PATH);
    }

    /// 소켓 이름 가운데 가장 긴 것도 검사한다: `qga.sock`까지 들어가는 길이만 받는다.
    #[test]
    fn checks_every_socket_path() {
        // `{run}/vm/{uuid}/` 뒤에 소켓 이름(8바이트)이 붙는다.
        let fixed = "/vm/".len() + 36 + "/qga.sock".len();
        let fits = Path::new("/").join("x".repeat(MAX_SOCKET_PATH - fixed - 1));
        let p = RuntimePaths::new(&fits, Uuid::nil()).unwrap();
        assert_eq!(p.qga_socket.as_os_str().len(), MAX_SOCKET_PATH);
        assert_eq!(p.tpm_socket.as_os_str().len(), MAX_SOCKET_PATH);
        let over = Path::new("/").join("x".repeat(MAX_SOCKET_PATH - fixed));
        let err = RuntimePaths::new(&over, Uuid::nil()).unwrap_err();
        assert_eq!(err.len, MAX_SOCKET_PATH + 1);
    }
}
