//! VM 로그(계획 138-2): QEMU 오류 출력과 직렬 콘솔 기록의 이번·지난 실행. 파일은 VM이 켜진 노드의 VM 상태 디렉터리에 있고
//! 경로는 VM id와 아래 고정 이름으로만 정한다(요청은 종류만 고른다).

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 기본으로 읽는 끝 크기(64 KiB)
pub const DEFAULT_TAIL_BYTES: u64 = 64 << 10;
/// 한 번에 읽는 끝 크기의 상한(1 MiB)
pub const MAX_TAIL_BYTES: u64 = 1 << 20;

/// 읽을 로그
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum VmLogKind {
    /// 이번 실행의 QEMU 오류 출력
    Qemu,
    /// 지난 실행의 QEMU 오류 출력
    QemuPrevious,
    /// 이번 실행의 직렬 콘솔 기록
    Serial,
    /// 지난 실행의 직렬 콘솔 기록
    SerialPrevious,
}

impl VmLogKind {
    /// VM 상태 디렉터리 안의 파일 이름
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Qemu => "qemu.log",
            Self::QemuPrevious => "qemu.log.1",
            Self::Serial => "serial.log",
            Self::SerialPrevious => "serial.log.1",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Qemu => "qemu",
            Self::QemuPrevious => "qemu_previous",
            Self::Serial => "serial",
            Self::SerialPrevious => "serial_previous",
        }
    }
}

/// 노드 사이 읽기 요청(`ReadVmLog`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmLogQuery {
    pub vm: Uuid,
    pub kind: VmLogKind,
    /// 끝에서 읽을 바이트(받는 쪽이 [`MAX_TAIL_BYTES`]로 줄인다)
    pub tail_bytes: u64,
}

/// 읽은 끝(가리기 전 글)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmLogTail {
    /// 파일이 있다.
    pub exists: bool,
    /// 끝 글(UTF-8이 아닌 바이트는 바꿈 문자). 앞을 잘랐으면 첫 줄 조각은 뺐다.
    pub text: String,
    /// 파일 전체 크기(바이트)
    pub size: u64,
    /// 앞을 잘랐다.
    pub truncated: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_are_snake_case_and_map_to_fixed_files() {
        for (kind, wire, file) in [
            (VmLogKind::Qemu, "qemu", "qemu.log"),
            (VmLogKind::QemuPrevious, "qemu_previous", "qemu.log.1"),
            (VmLogKind::Serial, "serial", "serial.log"),
            (VmLogKind::SerialPrevious, "serial_previous", "serial.log.1"),
        ] {
            assert_eq!(serde_json::to_value(kind).unwrap(), wire);
            assert_eq!(kind.as_str(), wire);
            assert_eq!(kind.file_name(), file);
        }
        assert!(serde_json::from_value::<VmLogKind>("../etc/passwd".into()).is_err());
    }
}
