//! 되돌리기 막기(계획 79 §2, 리뷰 1 I2): 데이터 디렉터리에 이 빌드의 데이터 형식 번호([`DATA_FORMAT`])를 적어 두고
//! (`{data_dir}/data-format`), 켤 때 거기 적힌 번호가 이 빌드의 것보다 크면 — 더 새 판이 쓴 디렉터리를 앞 판으로 연 것이다 —
//! 분명한 오류로 멈춘다. 새 판의 자료(설정의 새 칸 따위)를 앞 판은 풀지 못해 조용히 반쯤 깨진 채 돌기 때문이다(계획 79-5
//! 시험에서 계획 78 판이 79 판의 설정을 풀지 못하고 API 인증서를 내지 못했다).
//!
//! 번호는 기능 목록(`FEATURES`)과 따로다: 기능을 더하거나 빼도 그대로이고, 앞 판이 풀지 못하는 자료를 쓰게 될 때만 하나
//! 올린다. 그래서 가지 빌드(기능 이름 하나 더)를 깔았다가 main 빌드로 돌아가도 형식이 같으면 켜진다. 번호가 없는 디렉터리
//! (이 파일 전의 판 — 계획 78 이하·리뷰 1 전의 계획 79 빌드가 쓴 것)는 확인 없이 적는다. 리뷰 1 전의 빌드가 적은 기능 목록
//! 파일(`features`)은 보지 않고 지운다.

use std::io::Write;
use std::path::Path;

use anyhow::Context;

/// 이 빌드의 데이터 형식. 앞 판이 풀지 못하는 자료를 쓰게 되는 변경에서만 올린다(기능 추가만으로는 올리지 않는다).
/// 1: 계획 79(검사를 처음 둔 판).
pub const DATA_FORMAT: u32 = 1;

/// 데이터 형식 파일 이름
const FILE: &str = "data-format";
/// 리뷰 1 전의 계획 79 빌드가 적던 기능 목록(지운다)
const LEGACY_FILE: &str = "features";

/// `dir`의 데이터 형식이 이 빌드보다 새로우면 거절하고, 아니면 이 빌드의 형식을 적는다.
pub fn check_and_record(dir: &Path) -> anyhow::Result<()> {
    check_and_record_as(dir, DATA_FORMAT)
}

fn check_and_record_as(dir: &Path, mine: u32) -> anyhow::Result<()> {
    let path = dir.join(FILE);
    let found = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text.trim().parse::<u32>().with_context(|| {
            format!(
                "{} is not a data format number ({:?}); delete it to start anyway",
                path.display(),
                text.trim()
            )
        })?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    if let Some(found) = found
        && found > mine
    {
        anyhow::bail!(
            "{} was last used by a newer orbivisord (data format {found}, this build reads up to {mine}); \
             downgrading is not supported — install that version or a newer one again. To start this build \
             anyway, knowing that data written by the newer version may be misread, delete {}",
            dir.display(),
            path.display()
        );
    }
    let legacy = dir.join(LEGACY_FILE);
    if legacy.exists() {
        std::fs::remove_file(&legacy)
            .with_context(|| format!("cannot remove {}", legacy.display()))?;
    }
    if found == Some(mine) {
        return Ok(());
    }
    let tmp = dir.join(format!("{FILE}.tmp"));
    let write = || -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp)?;
        writeln!(file, "{mine}")?;
        file.sync_all()?;
        std::fs::rename(&tmp, &path)?;
        // 이름 바꾸기도 디스크에 쓴다(정전 뒤 빈 파일·옛 번호가 남지 않게).
        std::fs::File::open(dir)?.sync_all()
    };
    write().with_context(|| format!("cannot write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_this_build_and_refuses_a_newer_one() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        // 처음(또는 이 파일 전의 판이 쓴 디렉터리)에는 적기만 한다.
        check_and_record(dir.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("{DATA_FORMAT}\n")
        );
        check_and_record(dir.path()).unwrap();

        // 앞 판이 적은 더 작은 번호는 받고 이 빌드의 것으로 바꾼다.
        check_and_record_as(dir.path(), DATA_FORMAT + 1).unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("{}\n", DATA_FORMAT + 1)
        );

        // 더 새 판이 적은 번호는 거절하고 그대로 둔다. 오류 글이 빠져나갈 길을 말한다.
        let err = check_and_record(dir.path()).unwrap_err().to_string();
        assert!(
            err.contains(&format!(
                "was last used by a newer orbivisord (data format {}, this build reads up to {DATA_FORMAT}); \
                 downgrading is not supported",
                DATA_FORMAT + 1
            )) && err.contains(&format!("delete {}", file.display())),
            "{err}"
        );
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("{}\n", DATA_FORMAT + 1)
        );
        // 지우면 켜진다.
        std::fs::remove_file(&file).unwrap();
        check_and_record(dir.path()).unwrap();

        // 알 수 없는 내용은 거절한다(지우는 길을 말한다).
        std::fs::write(&file, "garbage\n").unwrap();
        let err = format!("{:#}", check_and_record(dir.path()).unwrap_err());
        assert!(err.contains("is not a data format number"), "{err}");
    }

    /// 실험실은 계획 78(main)+SDN 빌드에서, 또는 리뷰 1 전의 계획 79 빌드에서 이 판으로 올라온다: 형식 파일이 없고 기능 목록
    /// 파일(이 빌드가 모르는 기능 이름 — 가지 빌드가 적었을 수 있다)이 있어도 켜진다. 기능 목록 파일은 지운다.
    #[test]
    fn an_older_directory_starts_even_with_the_legacy_feature_list() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(LEGACY_FILE),
            "node-drain\nalert-safety\nfrom-a-branch-build\n",
        )
        .unwrap();
        check_and_record(dir.path()).unwrap();
        assert!(!dir.path().join(LEGACY_FILE).exists());
        assert_eq!(
            std::fs::read_to_string(dir.path().join(FILE)).unwrap(),
            format!("{DATA_FORMAT}\n")
        );
        // 데이터 디렉터리가 빈 새 노드(계획 78 판의 디렉터리도 이 파일이 없다)
        let empty = tempfile::tempdir().unwrap();
        check_and_record(empty.path()).unwrap();
    }
}
