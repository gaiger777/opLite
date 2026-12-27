//! 컨테이너가 끝난 까닭. 커널은 이름공간의 첫 프로세스를 끝낸 신호로 알려 준다: 안에서 다시 켜면 `SIGHUP`, 끄면 `SIGINT`.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// 지킴이가 상태 디렉터리에 남기는 파일
pub(crate) const FILE: &str = "ended.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "how")]
pub enum Ended {
    /// 안에서 껐거나 끄라는 신호를 따랐다.
    Halt,
    /// 안에서 다시 켰다.
    Reboot,
    /// 죽었다.
    Died { signal: Option<i32> },
}

impl Ended {
    /// 첫 프로세스가 `signal`로 죽었거나(있으면) `code`로 끝났다.
    pub fn of(signal: Option<i32>, code: Option<i32>) -> Self {
        match (signal, code) {
            (Some(libc::SIGHUP), _) => Self::Reboot,
            (Some(libc::SIGINT), _) | (None, Some(0)) => Self::Halt,
            _ => Self::Died { signal },
        }
    }

    pub fn write(self, dir: &Path) -> std::io::Result<()> {
        // 반쯤 쓴 파일을 데몬이 읽지 않게 새 이름으로 쓴 뒤 바꾼다.
        let tmp = dir.join(".ended.tmp");
        std::fs::write(&tmp, serde_json::to_vec(&self)?)?;
        std::fs::rename(&tmp, dir.join(FILE))
    }

    /// 지킴이가 남긴 까닭. 없으면(지킴이까지 죽었거나 아직 돈다) None.
    pub fn read(dir: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(dir.join(FILE)).ok()?).ok()
    }

    pub fn clear(dir: &Path) -> std::io::Result<()> {
        match std::fs::remove_file(dir.join(FILE)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_signal_tells_why_it_ended() {
        assert_eq!(Ended::of(Some(libc::SIGINT), None), Ended::Halt);
        assert_eq!(Ended::of(Some(libc::SIGHUP), None), Ended::Reboot);
        for signal in [libc::SIGKILL, libc::SIGSEGV, libc::SIGTERM] {
            let died = Ended::Died {
                signal: Some(signal),
            };
            assert_eq!(Ended::of(Some(signal), None), died);
        }
        // `systemctl exit`은 신호 없이 끝난다.
        assert_eq!(Ended::of(None, Some(0)), Ended::Halt);
        assert_eq!(Ended::of(None, Some(1)), Ended::Died { signal: None });
    }

    #[test]
    fn the_reason_is_kept_in_the_state_directory() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Ended::read(dir.path()), None);
        for ended in [Ended::Halt, Ended::Died { signal: Some(9) }] {
            ended.write(dir.path()).unwrap();
            assert_eq!(Ended::read(dir.path()), Some(ended));
        }
        Ended::clear(dir.path()).unwrap();
        Ended::clear(dir.path()).unwrap();
        assert_eq!(Ended::read(dir.path()), None);
    }
}
