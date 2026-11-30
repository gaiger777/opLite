//! 되돌리기 막기(계획 79 §2): 데이터 디렉터리에 이 빌드가 아는 기능([`FEATURES`])을 적어 두고(`{data_dir}/features`, 한 줄에
//! 하나), 켤 때 거기 적힌 기능 가운데 이 빌드가 모르는 것이 있으면 — 더 새 판이 쓴 디렉터리를 앞 판으로 연 것이다 — 분명한
//! 오류로 멈춘다. 새 판의 자료(설정의 새 칸 따위)를 앞 판은 풀지 못해 조용히 반쯤 깨진 채 돌기 때문이다(계획 79-5 시험에서
//! 계획 78 판이 79 판의 설정을 풀지 못하고 API 인증서를 내지 못했다). 기능 이름은 더하기만 하므로(섞인 판 막기가 이름에 기댄다)
//! 판을 올릴 때는 늘 통과한다. 이 파일 전의 디렉터리는 확인 없이 적는다.

use std::path::Path;

use anyhow::Context;
use orbivisor_types::node::FEATURES;

/// 기능 목록 파일 이름
const FILE: &str = "features";

/// `dir`에 적힌 기능을 이 빌드가 모두 아는지 보고, 이 빌드의 기능을 적는다.
pub fn check_and_record(dir: &Path) -> anyhow::Result<()> {
    let path = dir.join(FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let unknown: Vec<&str> = text
                .lines()
                .map(str::trim)
                .filter(|f| !f.is_empty() && !FEATURES.contains(f))
                .collect();
            if !unknown.is_empty() {
                anyhow::bail!(
                    "{} was last used by a newer orbivisord (it knows {}); downgrading is not supported — \
                     install that version or a newer one again",
                    dir.display(),
                    unknown.join(", ")
                );
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
    let tmp = dir.join(format!("{FILE}.tmp"));
    let mut text = FEATURES.join("\n");
    text.push('\n');
    std::fs::write(&tmp, text).with_context(|| format!("cannot write {}", tmp.display()))?;
    std::fs::rename(&tmp, &path).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_this_build_and_refuses_a_newer_one() {
        let dir = tempfile::tempdir().unwrap();
        // 처음(또는 이 파일 전의 판이 쓴 디렉터리)에는 적기만 한다.
        check_and_record(dir.path()).unwrap();
        let text = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert_eq!(text.lines().collect::<Vec<_>>(), FEATURES);
        check_and_record(dir.path()).unwrap();

        // 앞 판이 쓴 목록(기능이 더 적다)은 받고 이 빌드의 것으로 바꾼다.
        std::fs::write(dir.path().join(FILE), "node-drain\nmetrics\n").unwrap();
        check_and_record(dir.path()).unwrap();
        let text = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert_eq!(text.lines().count(), FEATURES.len());

        // 더 새 판이 쓴 목록은 거절하고 그대로 둔다.
        let newer = format!("{text}from-the-future\n");
        std::fs::write(dir.path().join(FILE), &newer).unwrap();
        let err = check_and_record(dir.path()).unwrap_err().to_string();
        assert!(err.contains("was last used by a newer orbivisord (it knows from-the-future); downgrading is not supported"), "{err}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join(FILE)).unwrap(),
            newer
        );
    }
}
