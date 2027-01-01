use orbivisor_qemu::QmpError;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum DriverError {
    #[error("VM {0} is not running")]
    NotRunning(Uuid),
    #[error("invalid VM definition: {0}")]
    InvalidSpec(String),
    #[error("QEMU failed to start: {0}")]
    StartFailed(String),
    /// 다른 프로세스가 디스크 이미지의 잠금을 쥐고 있어 QEMU가 시작하지 못했다(죽은 노드의 NFS
    /// 임대가 아직 남음 등). 내용은 QEMU의 stderr다. 잠금이 풀리면 시작할 수 있다.
    #[error("disk image is locked by another process: {0}")]
    ImageLocked(String),
    #[error("volume {0} not found")]
    VolumeNotFound(Uuid),
    #[error("volume {0} already exists")]
    VolumeExists(Uuid),
    #[error("{tool} failed: {stderr}")]
    ToolFailed { tool: &'static str, stderr: String },
    /// NFS 풀이 이 노드에 마운트돼 있지 않다. opld의 풀 새로 고침이 다시 마운트하면 풀린다.
    #[error("storage pool is not mounted at {}", .0.display())]
    PoolNotMounted(std::path::PathBuf),
    /// 풀의 파일시스템 호출이 제한 시간 안에 끝나지 않았다(NFS 서버가 멈춤 등). 서버가 돌아오면 풀린다.
    #[error("storage pool at {} is not responding", .0.display())]
    PoolNotResponding(std::path::PathBuf),
    #[error("timed out waiting for {0}")]
    Timeout(&'static str),
    /// LVM 명령이 실패했다. 내용은 stderr의 첫 줄이다.
    #[error("lvm failed: {0}")]
    Lvm(String),
    /// ZFS 명령이 실패했다. 내용은 stderr의 첫 줄이다.
    #[error("zfs failed: {0}")]
    Zfs(String),
    /// RBD 명령(`rbd`, `ceph`)이 실패했다. 내용은 stderr의 첫 줄이다.
    #[error("rbd failed: {0}")]
    Rbd(String),
    /// 블록 장치 볼륨의 장치 노드가 이 노드에 없다(활성화돼 있지 않거나 노드가 아직 생기지 않았다).
    /// 저장소의 `activate_volume`이 활성화하면 풀린다.
    #[error("volume device node missing: {}", .0.display())]
    VolumeNotActive(std::path::PathBuf),
    /// 살아 있지만 아직 다시 붙지 못해 QMP로 다룰 수 없는 VM. 요청을 보내지 않았으므로
    /// 하이퍼바이저 안에서 돌고 있는 작업은 없다.
    #[error("VM {0} is running but not attached yet")]
    NotAttached(Uuid),
    /// 라이브 마이그레이션이 실패했거나 취소됐다. 내용은 QEMU의 `error-desc` 등이다.
    #[error("migration failed: {0}")]
    Migration(String),
    /// 로컬 디스크 복제 회차가 실패했거나 받는 QEMU를 다루지 못했다.
    #[error("replication failed: {0}")]
    Replication(String),
    /// 저장소 백업의 읽기(플리싱·NBD 내보내기)를 열거나 지키지 못했다(계획 68).
    #[error("backup failed: {0}")]
    Backup(String),
    /// 라이브 복원(계획 68 §11)의 배선·mirror·갈아타기를 하지 못했다.
    #[error("live restore failed: {0}")]
    LiveRestore(String),
    /// 우리가 만드는 브리지가 이 노드에 아직 없다. 네트워크를 만든 직후일 수 있다.
    #[error("bridge {0:?} of the network is not ready on this node yet")]
    BridgeNotReady(String),
    /// VXLAN 네트워크 몇 개를 맞추지 못했다. 내용은 네트워크(VNI)마다의 오류다. 나머지는 맞췄다.
    #[error("VXLAN overlay sync failed: {0}")]
    Overlay(String),
    /// 게스트 에이전트가 답하지 않았거나 오류로 답했다(계획 59). API는 409 `guest_agent_unavailable`로 알린다.
    #[error("guest agent unavailable: {0}")]
    GuestAgent(String),
    /// 에이전트가 얼리기·녹이기(훅 포함)를 하고 있어 답할 수 없다. 멈춘 게스트와 다르다(계획 160).
    #[error("the guest agent is busy freezing or thawing file systems")]
    GuestAgentBusy,
    /// 노드 CPU 탐침(계획 63)이 QEMU에서 모델·플래그를 읽지 못했다.
    #[error("CPU probe failed: {0}")]
    CpuProbe(String),
    /// 파일 복원 도우미 VM(계획 69)을 띄우지 못했거나 도우미가 끝났다. 내용에 까닭(콘솔 로그의 마지막 줄)이 있다.
    #[error("file restore helper: {0}")]
    FileRestore(String),
    /// QEMU에 `usb-redir` 장치가 없다(계획 187 — RPM `qemu-kvm-device-usb-redirect`).
    #[error("the QEMU of the node cannot connect USB devices")]
    UsbUnsupported,
    #[error(transparent)]
    Qmp(#[from] QmpError),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}

impl DriverError {
    /// 같은 요청을 잠시 뒤 다시 시도하면 성공할 수 있는 오류인지.
    /// 영구 오류는 status에 기록하고 사용자에게 알려야 한다.
    pub fn is_transient(&self) -> bool {
        match self {
            DriverError::Qmp(QmpError::Command { .. }) => false,
            // 작업이 오류로 끝났으면 다시 해도 같다. 시간 초과면 작업이 QEMU에 남아 있을 수 있다.
            DriverError::Qmp(QmpError::JobFailed { .. } | QmpError::JobTimeout { .. }) => false,
            // 바이너리나 풀 디렉터리가 없거나, 권한이 없거나, 파일시스템이 기능(hard link 등)을
            // 지원하지 않으면 다시 해도 실패한다.
            DriverError::Io(e) => !matches!(
                e.kind(),
                std::io::ErrorKind::NotFound
                    | std::io::ErrorKind::PermissionDenied
                    | std::io::ErrorKind::InvalidInput
                    | std::io::ErrorKind::Unsupported
            ),
            DriverError::Qmp(_)
            | DriverError::Timeout(_)
            | DriverError::NotAttached(_)
            | DriverError::PoolNotMounted(_)
            | DriverError::PoolNotResponding(_)
            | DriverError::VolumeNotActive(_)
            | DriverError::BridgeNotReady(_)
            | DriverError::ImageLocked(_) => true,
            DriverError::NotRunning(_)
            | DriverError::InvalidSpec(_)
            | DriverError::StartFailed(_)
            | DriverError::VolumeNotFound(_)
            | DriverError::VolumeExists(_)
            | DriverError::ToolFailed { .. }
            | DriverError::Lvm(_)
            | DriverError::Zfs(_)
            | DriverError::Rbd(_)
            | DriverError::Migration(_)
            | DriverError::Replication(_)
            | DriverError::Backup(_)
            | DriverError::LiveRestore(_)
            | DriverError::CpuProbe(_)
            | DriverError::FileRestore(_)
            | DriverError::GuestAgent(_)
            | DriverError::GuestAgentBusy
            | DriverError::UsbUnsupported
            | DriverError::Overlay(_) => false,
        }
    }

    /// 응답을 기다리다 시간이 다 된 오류인지. 요청한 작업(스냅샷 저장 등)이 하이퍼바이저 안에서
    /// 아직 돌고 있을 수 있으므로, 그 결과를 곧바로 되돌리거나 지우면 안 된다.
    pub fn may_be_in_progress(&self) -> bool {
        matches!(
            self,
            DriverError::Qmp(QmpError::JobTimeout { .. }) | DriverError::Timeout(_)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_transient_errors() {
        assert!(DriverError::Timeout("qmp").is_transient());
        assert!(DriverError::NotAttached(Uuid::nil()).is_transient());
        // NFS 풀을 다시 마운트하면 풀린다.
        assert!(DriverError::PoolNotMounted("/var/lib/orbivisor/pools/p".into()).is_transient());
        assert!(DriverError::PoolNotResponding("/var/lib/orbivisor/pools/p".into()).is_transient());
        // 활성화하면 장치 노드가 생긴다.
        assert!(DriverError::VolumeNotActive("/dev/vg0/opl-x".into()).is_transient());
        // 잠금을 쥔 프로세스가 끝나거나 NFS 임대가 끝나면 풀린다.
        assert!(DriverError::ImageLocked("Failed to get \"write\" lock".into()).is_transient());
        assert!(DriverError::Qmp(QmpError::Disconnected).is_transient());
        assert!(DriverError::Io(std::io::Error::other("x")).is_transient());
        // 바이너리나 풀 디렉터리가 없거나 권한이 없으면 다시 해도 실패한다.
        for kind in [
            std::io::ErrorKind::NotFound,
            std::io::ErrorKind::PermissionDenied,
            std::io::ErrorKind::InvalidInput,
            // 하드 링크를 지원하지 않는 파일시스템(exFAT 등)
            std::io::ErrorKind::Unsupported,
        ] {
            assert!(!DriverError::Io(kind.into()).is_transient(), "{kind:?}");
        }

        let cmd = QmpError::Command {
            class: "GenericError".into(),
            desc: "x".into(),
        };
        assert!(!DriverError::Qmp(cmd).is_transient());
        // 스냅샷 작업이 오류로 끝났거나(없는 태그 등) 제한 시간을 넘겼다. 시간 초과면 작업이
        // QEMU에 남아 있을 수 있으므로 같은 요청을 곧바로 다시 보내지 않는다.
        let failed = QmpError::JobFailed {
            id: "j".into(),
            error: "x".into(),
        };
        assert!(!DriverError::Qmp(failed).is_transient());
        let timeout = QmpError::JobTimeout {
            id: "j".into(),
            timeout: std::time::Duration::from_secs(1),
            stage: "x".into(),
        };
        assert!(!DriverError::Qmp(timeout).is_transient());
        assert!(!DriverError::StartFailed("x".into()).is_transient());
        assert!(!DriverError::InvalidSpec("x".into()).is_transient());
        assert!(!DriverError::VolumeNotFound(Uuid::nil()).is_transient());
        assert!(!DriverError::Lvm("Volume group \"vg0\" not found".into()).is_transient());
        assert!(!DriverError::Zfs("dataset does not exist".into()).is_transient());
        assert!(!DriverError::Rbd("rbd: error opening pool 'x'".into()).is_transient());
        assert!(!DriverError::GuestAgent("no answer".into()).is_transient());
        // 마이그레이션 실패는 Task가 되돌린다. 같은 QEMU로 다시 받을 수 없다.
        assert!(!DriverError::Migration("TLS handshake failed".into()).is_transient());
    }

    #[test]
    fn timeouts_may_leave_work_in_progress() {
        let timeout = QmpError::JobTimeout {
            id: "j".into(),
            timeout: std::time::Duration::from_secs(1),
            stage: "x".into(),
        };
        assert!(DriverError::Qmp(timeout).may_be_in_progress());
        assert!(DriverError::Timeout("QMP transaction").may_be_in_progress());
        let failed = QmpError::JobFailed {
            id: "j".into(),
            error: "x".into(),
        };
        assert!(!DriverError::Qmp(failed).may_be_in_progress());
        assert!(!DriverError::NotRunning(Uuid::nil()).may_be_in_progress());
        // 다시 붙지 못한 VM에는 요청을 보내지 않았다.
        assert!(!DriverError::NotAttached(Uuid::nil()).may_be_in_progress());
    }
}
