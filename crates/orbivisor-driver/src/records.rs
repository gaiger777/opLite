//! 앞 판 확인(계획 179): 드라이버가 VM·컨테이너마다 남기는 기록의 자리.

use std::path::{Path, PathBuf};

use orbivisor_types::state_check::LocalFile;

use crate::container::{ended, unit::LAUNCH_FILE};
use crate::qemu::{CVM_FILE, HARDWARE_FILE, PINNING_FILE, disk_move, ft, live_restore};

/// 기록마다 종류·VM id·파일. 있을 수 있는 자리를 모두 주므로 없는 파일은 부르는 쪽이 건너뛴다.
pub fn local_records(
    run_dir: &Path,
    state_dir: &Path,
) -> std::io::Result<Vec<(LocalFile, String, PathBuf)>> {
    let places: [(PathBuf, &[(LocalFile, &str)]); 3] = [
        (
            run_dir.join("vm"),
            &[
                (LocalFile::Hardware, HARDWARE_FILE),
                (LocalFile::Confidential, CVM_FILE),
                (LocalFile::Pinning, PINNING_FILE),
            ],
        ),
        (
            run_dir.join("ct"),
            &[
                (LocalFile::Container, LAUNCH_FILE),
                (LocalFile::ContainerEnded, ended::FILE),
                (LocalFile::Hardware, HARDWARE_FILE),
                (LocalFile::Pinning, PINNING_FILE),
            ],
        ),
        (
            state_dir.join("vm"),
            &[
                (LocalFile::LiveRestore, live_restore::LIVE_RESTORE_FILE),
                (LocalFile::DiskMove, disk_move::DISK_MOVE_FILE),
                (LocalFile::FtSeat, ft::SEAT_PATH),
            ],
        ),
    ];
    let mut out = Vec::new();
    for (root, files) in places {
        let entries = match std::fs::read_dir(&root) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            entries => entries?,
        };
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let id = entry.file_name().to_string_lossy().into_owned();
            for (file, name) in files {
                out.push((*file, id.clone(), entry.path().join(name)));
            }
        }
    }
    Ok(out)
}
