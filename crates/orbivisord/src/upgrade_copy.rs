//! 업그레이드 전 저장소 사본(계획 143-1). orbivisord는 `cluster.redb`를 열기 전에 cluster 디렉터리의 `last-version`(마지막으로
//! 저장소를 연 orbivisord 판)을 읽어, 지금 판과 다르면 `cluster.redb.before-upgrade-<옛판>-<unix초>`로 복사(0600, fsync)한 뒤
//! 연다. apt·rpm·손 설치 어느 길로 올려도 잡힌다. 사본은 최근 [`KEEP`]개만 둔다. 복사가 실패하면 열지 않는다 — 사본 없이 새 판으로
//! 여는 것이 더 위험하다(`--skip-upgrade-copy`로 건너뛴다).

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::Context;
use orbivisor_cluster::DB_FILE;

/// 마지막으로 저장소를 연 orbivisord 판을 적는 파일(cluster 디렉터리)
pub const LAST_VERSION_FILE: &str = "last-version";
/// 사본 이름의 앞(`cluster.redb.before-upgrade-<옛판>-<unix초>`)
const COPY_PREFIX: &str = "cluster.redb.before-upgrade-";
/// 남겨 두는 사본 수
const KEEP: usize = 2;

/// 저장소를 열기 전에 부른다. `last-version`이 있고 `version`과 다르면 사본을 만들고 그 경로를 돌려준다. 저장소나
/// `last-version`이 없으면(처음 켬, 이 기능 전의 판) 아무것도 하지 않는다. 사본을 만들지 못하면 `Err` — 부른 쪽은 열지 않는다.
pub fn before_open(
    cluster_dir: &Path,
    version: &str,
    skip: bool,
) -> anyhow::Result<Option<PathBuf>> {
    let db = cluster_dir.join(DB_FILE);
    if !db.exists() {
        return Ok(None);
    }
    let marker = cluster_dir.join(LAST_VERSION_FILE);
    let last = match fs::read_to_string(&marker) {
        Ok(text) => text.trim().to_owned(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", marker.display())),
    };
    if last.is_empty() || last == version {
        return Ok(None);
    }
    // 이 업그레이드의 사본이 이미 있다: 새 판이 저장소를 열다 죽어 다시 떴다. 또 만들면 새 판이 건드린 저장소가 최근 사본을
    // 채워 업그레이드 전의 것을 밀어낸다.
    if copied_since(cluster_dir, &last, &marker)
        .with_context(|| format!("cannot look for copies in {}", cluster_dir.display()))?
    {
        return Ok(None);
    }
    if skip {
        tracing::warn!(
            from = %last,
            to = version,
            "--skip-upgrade-copy: opening the cluster store without a copy taken before the upgrade"
        );
        return Ok(None);
    }
    let copy = copy_store(&db, cluster_dir, &last).with_context(|| {
        format!(
            "cannot copy {} before opening it with orbivisord {version} (it was last opened by {last}); \
             not opening it — free disk space, or start with --skip-upgrade-copy to open it without a copy",
            db.display()
        )
    })?;
    if let Err(e) = prune(cluster_dir) {
        tracing::warn!(error = %e, "cannot remove older copies taken before upgrades");
    }
    tracing::info!(copy = %copy.display(), from = %last, to = version, "copied the cluster store before the upgrade");
    Ok(Some(copy))
}

/// 저장소를 연 뒤 부른다. `cluster.redb`를 0600으로 두고 `last-version`에 `version`을 쓴다(0600).
pub fn mark_opened(cluster_dir: &Path, version: &str) -> io::Result<()> {
    let db = cluster_dir.join(DB_FILE);
    if db.exists() {
        fs::set_permissions(&db, fs::Permissions::from_mode(0o600))?;
    }
    let marker = cluster_dir.join(LAST_VERSION_FILE);
    let tmp = cluster_dir.join(format!("{LAST_VERSION_FILE}.tmp"));
    write_private(&tmp, |f| {
        io::Write::write_all(f, format!("{version}\n").as_bytes())
    })?;
    fs::rename(&tmp, &marker)
}

/// 파일 이름에 넣을 판: 낯선 글자(`/` 등)는 `_`로 바꾼다.
fn name_part(version: &str) -> String {
    version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._+-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// 옛 판 `last`가 마지막으로 저장소를 연 때(`marker`를 쓴 때) 뒤에 만든 그 판의 사본이 있는지
fn copied_since(cluster_dir: &Path, last: &str, marker: &Path) -> io::Result<bool> {
    let opened = fs::metadata(marker)?
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let prefix = format!("{COPY_PREFIX}{}-", name_part(last));
    for entry in fs::read_dir(cluster_dir)? {
        let name = entry?.file_name();
        let at = name
            .to_str()
            .and_then(|n| n.strip_prefix(&prefix)?.parse::<u64>().ok());
        if at.is_some_and(|at| at >= opened) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `db`를 옆 임시 파일에 0600으로 베끼고 `sync_all` 뒤 사본 이름으로 바꾼다.
fn copy_store(db: &Path, cluster_dir: &Path, last: &str) -> io::Result<PathBuf> {
    let old = name_part(last);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = cluster_dir.join(format!("{COPY_PREFIX}{old}-{now}"));
    let tmp = cluster_dir.join(format!("{COPY_PREFIX}{old}-{now}.tmp"));
    let written = write_private(&tmp, |f| io::copy(&mut File::open(db)?, f).map(|_| ()))
        .and_then(|()| fs::rename(&tmp, &path))
        .and_then(|()| File::open(cluster_dir)?.sync_all());
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(path)
}

/// 0600 파일을 새로 만들어 `fill`로 채우고 디스크에 내린다.
fn write_private(path: &Path, fill: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    // 이미 있던 파일이면 `mode`가 쓰이지 않는다.
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    fill(&mut file)?;
    file.sync_all()
}

/// 사본을 만든 시각(이름 끝의 unix초)으로 늘어놓아 최근 [`KEEP`]개만 남긴다.
fn prune(cluster_dir: &Path) -> io::Result<()> {
    let mut copies = Vec::new();
    for entry in fs::read_dir(cluster_dir)? {
        let name = entry?.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(rest) = name.strip_prefix(COPY_PREFIX) else {
            continue;
        };
        let Some(at) = rest
            .rsplit_once('-')
            .and_then(|(_, s)| s.parse::<u64>().ok())
        else {
            continue;
        };
        copies.push((at, name.to_owned()));
    }
    copies.sort_unstable_by(|a, b| b.cmp(a));
    for (_, name) in copies.into_iter().skip(KEEP) {
        fs::remove_file(cluster_dir.join(name))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn copies(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with(COPY_PREFIX))
            .collect();
        names.sort();
        names
    }

    fn store(last: Option<&str>) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(DB_FILE), b"cluster store bytes").unwrap();
        if let Some(v) = last {
            fs::write(dir.path().join(LAST_VERSION_FILE), format!("{v}\n")).unwrap();
        }
        dir
    }

    #[test]
    fn copies_when_version_changes() {
        let dir = store(Some("1.0.0"));
        let copy = before_open(dir.path(), "1.1.0", false).unwrap().unwrap();
        let name = copy.file_name().unwrap().to_str().unwrap();
        assert!(
            name.starts_with("cluster.redb.before-upgrade-1.0.0-"),
            "{name}"
        );
        assert_eq!(mode(&copy), 0o600);
        assert_eq!(fs::read(&copy).unwrap(), b"cluster store bytes");
        assert_eq!(copies(dir.path()).len(), 1, "no temporary file left");
    }

    #[test]
    fn no_copy_when_same_or_first_start() {
        let dir = store(None);
        assert_eq!(before_open(dir.path(), "1.1.0", false).unwrap(), None);
        let dir = store(Some("1.1.0"));
        assert_eq!(before_open(dir.path(), "1.1.0", false).unwrap(), None);
        assert!(copies(dir.path()).is_empty());
        // 저장소가 없으면(처음 init·join) 판이 달라도 아무것도 하지 않는다.
        let empty = tempfile::tempdir().unwrap();
        fs::write(empty.path().join(LAST_VERSION_FILE), "1.0.0").unwrap();
        assert_eq!(before_open(empty.path(), "1.1.0", false).unwrap(), None);
    }

    #[test]
    fn keeps_two_newest() {
        let dir = store(Some("1.0.0"));
        let oldest = format!("{COPY_PREFIX}0.8.0-100");
        let older = format!("{COPY_PREFIX}0.9.0-200");
        fs::write(dir.path().join(&oldest), b"a").unwrap();
        fs::write(dir.path().join(&older), b"b").unwrap();
        let copy = before_open(dir.path(), "1.1.0", false).unwrap().unwrap();
        let left = copies(dir.path());
        assert_eq!(left.len(), 2, "{left:?}");
        assert!(!left.contains(&oldest));
        assert!(left.contains(&older));
        assert!(left.contains(&copy.file_name().unwrap().to_str().unwrap().to_owned()));
    }

    /// 새 판이 저장소를 연 뒤 `mark_opened` 전에 죽어 다시 뜨기를 되풀이해도, 새 판이 건드리기 전의 사본이 남는다.
    #[test]
    fn restarts_keep_the_copy_taken_before_the_upgrade() {
        let dir = store(Some("1.0.0"));
        let copy = before_open(dir.path(), "1.1.0", false).unwrap().unwrap();
        fs::write(dir.path().join(DB_FILE), b"changed by 1.1.0").unwrap();
        for _ in 0..3 {
            assert_eq!(before_open(dir.path(), "1.1.0", false).unwrap(), None);
        }
        assert_eq!(copies(dir.path()).len(), 1);
        assert_eq!(fs::read(&copy).unwrap(), b"cluster store bytes");
        // 옛 판이 다시 연 뒤(되돌림)의 업그레이드는 새 사본을 만든다.
        mark_opened(dir.path(), "1.0.0").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        File::open(dir.path().join(LAST_VERSION_FILE))
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert!(before_open(dir.path(), "1.1.0", false).unwrap().is_some());
    }

    #[test]
    fn refuses_when_copy_fails() {
        // root는 읽기 전용 디렉터리에도 쓸 수 있어 이 실패를 흉내 낼 수 없다.
        if rustix::process::geteuid().is_root() {
            return;
        }
        let dir = store(Some("1.0.0"));
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500)).unwrap();
        let result = before_open(dir.path(), "1.1.0", false);
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let err = format!("{:#}", result.unwrap_err());
        assert!(err.contains("--skip-upgrade-copy"), "{err}");
        assert!(copies(dir.path()).is_empty());
    }

    #[test]
    fn skip_flag_skips() {
        let dir = store(Some("1.0.0"));
        assert_eq!(before_open(dir.path(), "1.1.0", true).unwrap(), None);
        assert!(copies(dir.path()).is_empty());
    }

    #[test]
    fn mark_opened_writes_version_private() {
        let dir = store(None);
        let db = dir.path().join(DB_FILE);
        fs::set_permissions(&db, fs::Permissions::from_mode(0o644)).unwrap();
        mark_opened(dir.path(), "1.1.0").unwrap();
        let marker = dir.path().join(LAST_VERSION_FILE);
        assert_eq!(fs::read_to_string(&marker).unwrap().trim(), "1.1.0");
        assert_eq!(mode(&marker), 0o600);
        assert_eq!(mode(&db), 0o600);
        // 다음에 같은 판으로 켜면 사본이 없다.
        assert_eq!(before_open(dir.path(), "1.1.0", false).unwrap(), None);
    }
}
