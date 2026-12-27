//! 앞 판 확인(계획 179)에 넣을 이 노드의 기록: 설정 파일의 글과, 앞 판의 데몬이 다시 읽어야 하는 로컬 파일들.

use std::path::{Path, PathBuf};

use orbivisor_cluster::twonode::{PROMOTE_FILE, PROMOTED_FILE};
use orbivisor_types::state_check::{CheckItem, LocalFile};
use serde_json::Value;

pub struct LocalRecords {
    pub config: PathBuf,
    pub data_dir: PathBuf,
    pub run_dir: PathBuf,
    pub cluster_dir: PathBuf,
    pub replica_dir: PathBuf,
    pub migration_disks: PathBuf,
}

impl orbivisor_api::LocalState for LocalRecords {
    fn items(&self) -> Result<Vec<CheckItem>, String> {
        let text = std::fs::read_to_string(&self.config)
            .map_err(|e| format!("cannot read {}: {e}", self.config.display()))?;
        let mut items = vec![CheckItem::Config { text }];
        let mut files = orbivisor_driver::local_records(&self.run_dir, &self.data_dir)
            .map_err(|e| format!("cannot list the records of the running VMs: {e}"))?;
        let one = |file, dir: &Path, name: &str| (file, name.to_string(), dir.join(name));
        files.extend([
            one(LocalFile::Promote, &self.cluster_dir, PROMOTE_FILE),
            one(LocalFile::Promoted, &self.cluster_dir, PROMOTED_FILE),
            one(
                LocalFile::MeteringOpen,
                &self.data_dir.join("metering"),
                crate::metering::collector::CHECKPOINT_FILE,
            ),
            one(
                LocalFile::Lockdown,
                &self.data_dir,
                crate::lockdown::STATE_FILE,
            ),
        ]);
        for (file, dir) in [
            (LocalFile::Replica, &self.replica_dir),
            (LocalFile::MigrationDisks, &self.migration_disks),
        ] {
            let found =
                json_files(dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
            for path in found {
                let id = path.file_stem().unwrap_or_default().to_string_lossy();
                files.push((file, id.into_owned(), path));
            }
        }
        for (file, owner, path) in files {
            let body = match std::fs::read(&path) {
                // JSON이 아니면 지금 판도 앞 판도 읽지 못한다: `null`로 물어 보고, 지금 판도 못 읽는 것은 답에서 빠진다.
                Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or(Value::Null),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
            };
            items.push(CheckItem::File { file, owner, body });
        }
        Ok(items)
    }
}

/// `dir` 바로 아래의 `*.json`. 폴더가 없으면 없다.
fn json_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut out = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "json") {
            out.push(path);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use orbivisor_api::LocalState;

    use super::*;

    /// [`LocalFile`]마다 진짜 자리에 하나씩 두면 하나씩 나온다: 종류를 더하고 여기에 자리를 적지 않으면 실패한다.
    #[test]
    fn local_items_cover_every_known_file() {
        let dir = tempfile::tempdir().unwrap();
        let at = |p: &str| dir.path().join(p);
        let vm = "0193a000-0000-7000-8000-000000000001";
        let ct = "0193a000-0000-7000-8000-000000000002";
        let places = [
            (LocalFile::FtSeat, format!("data/vm/{vm}/ft/seat.json")),
            (LocalFile::Container, format!("run/ct/{ct}/container.json")),
            (
                LocalFile::LiveRestore,
                format!("data/vm/{vm}/live-restore.json"),
            ),
            (LocalFile::Replica, format!("data/replicas/{vm}.json")),
            (LocalFile::Promote, "cluster/promote.json".into()),
            (LocalFile::Promoted, "cluster/promoted.json".into()),
            (LocalFile::MeteringOpen, "data/metering/open.json".into()),
            (LocalFile::Hardware, format!("run/vm/{vm}/hardware.json")),
            (LocalFile::Hardware, format!("run/ct/{ct}/hardware.json")),
            (
                LocalFile::Confidential,
                format!("run/vm/{vm}/confidential.json"),
            ),
            (LocalFile::DiskMove, format!("data/vm/{vm}/disk-move.json")),
            (LocalFile::Pinning, format!("run/vm/{vm}/pinning.json")),
            (LocalFile::Pinning, format!("run/ct/{ct}/pinning.json")),
            (LocalFile::Lockdown, "data/lockdown.json".into()),
            (
                LocalFile::MigrationDisks,
                format!("data/migration-disks/{vm}.json"),
            ),
            (LocalFile::ContainerEnded, format!("run/ct/{ct}/ended.json")),
        ];
        let records = LocalRecords {
            config: at("orbivisord.toml"),
            data_dir: at("data"),
            run_dir: at("run"),
            cluster_dir: at("cluster"),
            replica_dir: at("data/replicas"),
            migration_disks: at("data/migration-disks"),
        };
        assert!(records.items().unwrap_err().contains("orbivisord.toml"));
        std::fs::write(at("orbivisord.toml"), "name = \"n\"").unwrap();
        assert_eq!(records.items().unwrap().len(), 1);
        for (_, p) in &places {
            std::fs::create_dir_all(at(p).parent().unwrap()).unwrap();
            std::fs::write(at(p), format!("\"{p}\"")).unwrap();
        }
        std::fs::write(at("run/vm/junk"), "not a directory").unwrap();
        std::fs::write(at("data/metering/open.json"), "{junk").unwrap();
        let mut found = BTreeMap::new();
        for item in records.items().unwrap() {
            if let CheckItem::File { file, owner, body } = item {
                *found.entry(file).or_insert(0) += 1;
                if file == LocalFile::MeteringOpen {
                    assert_eq!(body, Value::Null);
                } else {
                    assert!(body.as_str().unwrap().contains(&owner), "{owner}: {body}");
                }
            }
        }
        for file in LocalFile::ALL {
            let want = places.iter().filter(|(f, _)| *f == file).count();
            assert!(want > 0, "{file:?}");
            assert_eq!(found.get(&file).copied(), Some(want), "{file:?}");
        }
    }
}
