//! 공유 폴더(계획 194 2부)의 Ceph 쪽: 폴더마다 파일 시스템의 subvolume 하나(묶음 `orbivisor`, 이름은 공유 폴더 id). 크기 제한과
//! 스냅샷은 관리자 키로만 바뀐다. 모두 멱등이다.

use serde::Deserialize;
use uuid::Uuid;

use super::host::{CephError, CephHost};

/// subvolume 묶음
const GROUP: &str = "orbivisor";
/// 폴더의 주인: 게스트의 root가 옮겨지는 번호(virtiofsd의 사용자 이름공간)
/// 공유 저장소의 파일에 남으므로 바꿀 수 없다. 배포판이 일반 사용자의 subuid(100000~600100000)나 systemd 컨테이너
/// (524288~1878982655)에 주는 범위 밖이다: 겹치면 노드의 그 사용자가 공유 파일의 주인이 될 수 있다.
pub const SHARE_UID: u32 = 2_000_000_000;

/// subvolume 하나(`ceph fs subvolume info`)
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SubvolumeInfo {
    /// 파일 시스템 안의 경로
    pub path: String,
    pub bytes_used: u64,
}

/// 없는 것을 지웠을 때의 답인지
fn missing(e: &CephError) -> bool {
    matches!(e, CephError::Command(m) if m.contains("ENOENT"))
}

/// 스냅샷 이름은 폴더 이름이 된다(`.snap/<이름>`).
fn check_snapshot(name: &str) -> Result<(), CephError> {
    orbivisor_types::resource::validate_name(name)
        .map_err(|e| CephError::Command(format!("invalid snapshot name {name:?}: {e}")))
}

impl CephHost {
    async fn subvolume(
        &self,
        verb: &[&str],
        fs: &str,
        rest: &[&str],
    ) -> Result<Vec<u8>, CephError> {
        let mut args = vec!["fs", "subvolume"];
        args.extend(verb);
        args.push(fs);
        args.extend(rest);
        args.extend(["--group_name", GROUP]);
        self.ceph(&args).await
    }

    /// 공유 폴더 `id`를 파일 시스템 `fs`에 만들고 그 경로를 돌려준다. `quota`가 없으면 제한이 없다.
    pub async fn create_subvolume(
        &self,
        fs: &str,
        id: Uuid,
        quota: Option<u64>,
    ) -> Result<SubvolumeInfo, CephError> {
        self.ceph(&["fs", "subvolumegroup", "create", fs, GROUP])
            .await?;
        let (id, uid) = (id.to_string(), SHARE_UID.to_string());
        let size = quota.map(|q| q.to_string());
        let mut rest = vec![id.as_str(), "--uid", &uid, "--gid", &uid, "--mode", "0755"];
        if let Some(size) = &size {
            rest.extend(["--size", size]);
        }
        self.subvolume(&["create"], fs, &rest).await?;
        self.subvolume_info(fs, &id).await
    }

    async fn subvolume_info(&self, fs: &str, id: &str) -> Result<SubvolumeInfo, CephError> {
        let out = self
            .subvolume(&["info"], fs, &[id, "--format", "json"])
            .await?;
        serde_json::from_slice(&out)
            .map_err(|e| CephError::Command(format!("cannot read ceph fs subvolume info: {e}")))
    }

    /// 공유 폴더 `id`가 쓰는 크기
    pub async fn subvolume_used(&self, fs: &str, id: Uuid) -> Result<u64, CephError> {
        Ok(self.subvolume_info(fs, &id.to_string()).await?.bytes_used)
    }

    /// 크기 제한을 바꾼다. 없으면 제한을 푼다. 쓰는 크기보다 작게도 된다(새 쓰기만 막힌다).
    pub async fn resize_subvolume(
        &self,
        fs: &str,
        id: Uuid,
        quota: Option<u64>,
    ) -> Result<(), CephError> {
        let size = quota.map_or("inf".to_string(), |q| q.to_string());
        self.subvolume(&["resize"], fs, &[&id.to_string(), &size])
            .await
            .map(drop)
    }

    /// 공유 폴더 `id`를 지운다. 파일은 Ceph가 뒤에서 지운다. 스냅샷이 남아 있으면 실패한다.
    pub async fn remove_subvolume(&self, fs: &str, id: Uuid) -> Result<(), CephError> {
        match self.subvolume(&["rm"], fs, &[&id.to_string()]).await {
            Err(e) if missing(&e) => Ok(()),
            r => r.map(drop),
        }
    }

    /// 공유 폴더 `id`의 스냅샷 이름들. 공유 폴더가 없으면 비어 있다.
    pub async fn subvolume_snapshots(&self, fs: &str, id: Uuid) -> Result<Vec<String>, CephError> {
        #[derive(Deserialize)]
        struct Named {
            name: String,
        }
        let id = id.to_string();
        let args = [id.as_str(), "--format", "json"];
        let out = match self.subvolume(&["snapshot", "ls"], fs, &args).await {
            Err(e) if missing(&e) => return Ok(Vec::new()),
            r => r?,
        };
        let list: Vec<Named> = serde_json::from_slice(&out).map_err(|e| {
            CephError::Command(format!("cannot read ceph fs subvolume snapshot ls: {e}"))
        })?;
        Ok(list.into_iter().map(|s| s.name).collect())
    }

    pub async fn snapshot_subvolume(
        &self,
        fs: &str,
        id: Uuid,
        name: &str,
    ) -> Result<(), CephError> {
        check_snapshot(name)?;
        self.subvolume(&["snapshot", "create"], fs, &[&id.to_string(), name])
            .await
            .map(drop)
    }

    pub async fn remove_subvolume_snapshot(
        &self,
        fs: &str,
        id: Uuid,
        name: &str,
    ) -> Result<(), CephError> {
        check_snapshot(name)?;
        match self
            .subvolume(&["snapshot", "rm"], fs, &[&id.to_string(), name])
            .await
        {
            Err(e) if missing(&e) => Ok(()),
            r => r.map(drop),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::host::{CephOptions, CephPaths};
    use super::super::runner::{CmdOutput, FakeRunner};
    use super::*;

    const INFO: &[u8] = include_bytes!("fixtures/subvolume-info.json");
    const C: &str = "ceph --connect-timeout 10 fs ";
    const ID: Uuid = Uuid::from_u128(7);

    fn env() -> (Arc<FakeRunner>, CephHost) {
        let fake = Arc::new(FakeRunner::new());
        let host = CephHost::new(fake.clone(), CephPaths::default(), CephOptions::default());
        (fake, host)
    }

    fn calls(fake: &FakeRunner) -> Vec<String> {
        fake.calls()
            .into_iter()
            .map(|l| l.strip_prefix(C).unwrap_or(&l).to_string())
            .collect()
    }

    fn failed(text: &str) -> CmdOutput {
        CmdOutput {
            status: 2,
            stdout: Vec::new(),
            stderr: text.into(),
        }
    }

    #[tokio::test]
    async fn a_folder_is_a_subvolume_owned_by_the_guest_root() {
        let (fake, host) = env();
        fake.reply(&format!("{C}subvolume info"), CmdOutput::ok(INFO));
        let got = host
            .create_subvolume("files", ID, Some(67_108_864))
            .await
            .unwrap();
        assert_eq!(
            got.path,
            "/volumes/orbivisor/s1/74c10dce-687d-4b6b-8583-ffbda3861b3d"
        );
        assert_eq!(
            calls(&fake),
            [
                "subvolumegroup create files orbivisor".to_string(),
                format!(
                    "subvolume create files {ID} --uid 2000000000 --gid 2000000000 --mode 0755 --size \
                     67108864 --group_name orbivisor"
                ),
                format!("subvolume info files {ID} --format json --group_name orbivisor"),
            ]
        );
    }

    #[tokio::test]
    async fn limits_and_snapshots_change_by_name() {
        let (fake, host) = env();
        host.resize_subvolume("files", ID, Some(1 << 30))
            .await
            .unwrap();
        host.resize_subvolume("files", ID, None).await.unwrap();
        host.snapshot_subvolume("files", ID, "a1").await.unwrap();
        assert_eq!(
            calls(&fake),
            [
                format!("subvolume resize files {ID} 1073741824 --group_name orbivisor"),
                format!("subvolume resize files {ID} inf --group_name orbivisor"),
                format!("subvolume snapshot create files {ID} a1 --group_name orbivisor"),
            ]
        );
        // 폴더 밖을 가리킬 수 있는 이름은 명령을 부르기 전에 막는다.
        for bad in ["", "..", "a/b", "--force"] {
            assert!(host.snapshot_subvolume("files", ID, bad).await.is_err());
            assert!(
                host.remove_subvolume_snapshot("files", ID, bad)
                    .await
                    .is_err()
            );
        }
        assert_eq!(calls(&fake).len(), 3);
    }

    #[tokio::test]
    async fn snapshots_are_listed_by_name() {
        let (fake, host) = env();
        let ls = format!("{C}subvolume snapshot ls");
        fake.reply(
            &ls,
            CmdOutput::ok("[\n    {\n        \"name\": \"a1\"\n    }\n]\n"),
        );
        assert_eq!(host.subvolume_snapshots("files", ID).await.unwrap(), ["a1"]);
        fake.reply(&ls, failed("Error ENOENT: subvolume 's1' does not exist"));
        assert!(
            host.subvolume_snapshots("files", ID)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn deleting_again_is_fine_but_snapshots_hold_the_folder() {
        let (fake, host) = env();
        let rm = format!("{C}subvolume rm");
        fake.reply(&rm, failed("Error ENOENT: subvolume 's1' does not exist"));
        host.remove_subvolume("files", ID).await.unwrap();
        fake.reply(
            &format!("{C}subvolume snapshot rm"),
            failed("Error ENOENT: snapshot 'b'a1'' does not exist"),
        );
        host.remove_subvolume_snapshot("files", ID, "a1")
            .await
            .unwrap();
        fake.reply(&rm, failed("Error ENOTEMPTY: subvolume 's1' has snapshots"));
        let e = host.remove_subvolume("files", ID).await.unwrap_err();
        assert!(e.to_string().contains("has snapshots"), "{e}");
    }
}
