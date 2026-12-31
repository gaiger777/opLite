//! 랜섬웨어 미끼 파일(계획 203 §3.2). 사용자 데이터 폴더마다 이름순으로 맨 앞과 맨 뒤에 오는 숨은 파일을 하나씩 두고, 호스트가 물을
//! 때마다 바뀌었는지 본다. 스스로 도는 일은 없다.
//!
//! 폴더의 주인은 에이전트보다 권한이 낮다. 그래서 파일은 새로만 만들고, 링크를 따라가지 않으며, 정한 크기만 읽고, 지울 때는 해시가
//! 같은 것만 지운다. 파일의 주인은 폴더의 주인으로 한다. 그래야 그 사용자로 도는 암호화 프로그램이 건드린다.
//!
//! 사용자를 지우거나 폴더가 아직 마운트되지 않아 폴더째 없는 미끼는 건드려진 것이 아니라 잊을 것이다. 네트워크 파일 시스템에는 두지
//! 않는다. 여러 VM이 같은 파일을 보고, 서버가 답하지 않으면 에이전트가 멈춘다.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::parse::Mount;
use crate::policy::sha256_hex;
use crate::proto::CmdError;

/// 파일의 첫 줄. 이 줄로 시작하는 파일은 에이전트가 둔 것이다(기록을 잃어도 다시 찾는다).
const MARKER: &str = "This decoy file was placed by the Orbivisor guest agent.";
const NAMES: [&str; 2] = [".!accounts", ".~records"];
const EXTENSIONS: [&str; 2] = ["docx", "xlsx"];
const SIZE: usize = 8 << 10;
/// 파일을 두는 폴더 수의 한도
const MAX_FOLDERS: usize = 32;
/// 같은 폴더에서 이름을 바꿔 가며 다시 두는 횟수의 한도
const MAX_TRIES: u32 = 8;
const STATE_FILE: &str = "decoys.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Decoy {
    path: PathBuf,
    sha256: String,
    /// 둔 폴더의 파일 시스템([`device`])
    #[serde(default)]
    device: u64,
}

/// 에이전트의 설정 디렉터리에 두는 기록
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct State {
    /// 호스트가 마지막으로 준 번호. 달라지면 건드려진 것을 잊고 새로 둔다(사람이 사건을 닫았다).
    epoch: u64,
    decoys: Vec<Decoy>,
}

/// 미끼 하나의 지금
enum Seen {
    Same,
    Changed,
    Missing,
}

pub struct Canary {
    state_path: PathBuf,
    /// 폴더 찾기의 뿌리(시험에서만 바꾼다)
    root: PathBuf,
}

impl Canary {
    pub fn new(config_dir: &Path) -> Self {
        Self {
            state_path: config_dir.join(STATE_FILE),
            root: PathBuf::from("/"),
        }
    }

    /// `orbivisor-canary {enabled, epoch}` → `{placed, changed, missing}`
    pub fn check(&self, args: &Value) -> Result<Value, CmdError> {
        let enabled = (args["enabled"].as_bool()).ok_or_else(|| CmdError::param("enabled"))?;
        let epoch = args["epoch"].as_u64().unwrap_or(0);
        let old = self.load();
        let mut state = old.clone();
        let mounts = mounts();
        state.decoys.retain(|d| !is_remote(&mounts, &d.path));
        if !enabled {
            state.decoys.iter().for_each(remove);
            if self.state_path.exists() {
                std::fs::remove_file(&self.state_path)
                    .map_err(|e| CmdError::generic(format!("cannot forget the decoys: {e}")))?;
            }
            return Ok(json!({ "placed": 0, "changed": [], "missing": [] }));
        }
        state.decoys.retain_mut(is_here);
        if state.epoch != epoch {
            state.epoch = epoch;
            state.decoys.retain(|d| matches!(look(d), Seen::Same));
        }
        for folder in self.folders(&mounts) {
            place(&folder, &mut state.decoys);
        }
        if state != old {
            self.save(&state)
                .map_err(|e| CmdError::generic(format!("cannot remember the decoys: {e}")))?;
        }
        let (mut changed, mut missing) = (Vec::new(), Vec::new());
        for decoy in &state.decoys {
            let shown = decoy.path.to_string_lossy().into_owned();
            match look(decoy) {
                Seen::Same => {}
                Seen::Changed => changed.push(shown),
                Seen::Missing => missing.push(shown),
            }
        }
        Ok(json!({ "placed": state.decoys.len(), "changed": changed, "missing": missing }))
    }

    fn load(&self) -> State {
        let raw = std::fs::read(&self.state_path).unwrap_or_default();
        serde_json::from_slice(&raw).unwrap_or_default()
    }

    fn save(&self, state: &State) -> std::io::Result<()> {
        if let Some(dir) = self.state_path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.state_path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec(state)?)?;
        std::fs::rename(&tmp, &self.state_path)
    }

    #[cfg(unix)]
    fn folders(&self, mounts: &[Mount]) -> Vec<PathBuf> {
        let mut home = self.root.join("home");
        // ostree 배포판의 `/home`은 `var/home`을 가리키는 링크다.
        if !is_remote(mounts, &home)
            && let Ok(to) = std::fs::read_link(&home)
        {
            home = self.root.join(to);
        }
        let mut out = match is_remote(mounts, &home) {
            true => Vec::new(),
            false => subfolders(&home),
        };
        out.push(self.root.join("srv"));
        // 링크인 폴더에는 두지 않는다(다른 곳을 가리킬 수 있다).
        out.retain(|p| !is_remote(mounts, p) && device(p).is_some());
        out.truncate(MAX_FOLDERS);
        out
    }

    #[cfg(windows)]
    fn folders(&self, _mounts: &[Mount]) -> Vec<PathBuf> {
        let users = match self.root == Path::new("/") {
            true => PathBuf::from(r"C:\Users"),
            false => self.root.join("Users"),
        };
        let mut out: Vec<PathBuf> = subfolders(&users)
            .into_iter()
            .flat_map(|user| ["Documents", "Desktop"].map(|f| user.join(f)))
            .collect();
        out.retain(|p| device(p).is_some());
        out.truncate(MAX_FOLDERS);
        out
    }
}

/// 마운트된 파일 시스템들. Linux가 아니면 비어 있다.
fn mounts() -> Vec<Mount> {
    let text = match cfg!(target_os = "linux") {
        true => std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default(),
        false => String::new(),
    };
    crate::parse::mountinfo(&text)
}

/// 경로가 네트워크 파일 시스템에 있는가. 경로를 열지 않고 마운트 목록으로만 본다.
fn is_remote(mounts: &[Mount], path: &Path) -> bool {
    let over = mounts.iter().filter(|m| path.starts_with(&m.mountpoint));
    // 같은 곳에 겹쳐 마운트했으면 나중 것이 보인다.
    over.max_by_key(|m| Path::new(&m.mountpoint).components().count())
        .is_some_and(Mount::is_remote)
}

/// 폴더가 놓인 파일 시스템의 번호. 폴더가 없거나 링크면 None이다.
fn device(folder: &Path) -> Option<u64> {
    let m = std::fs::symlink_metadata(folder)
        .ok()
        .filter(|m| m.is_dir())?;
    #[cfg(unix)]
    return Some(std::os::unix::fs::MetadataExt::dev(&m));
    #[cfg(windows)]
    return Some(u64::from(m.file_type().is_symlink()));
}

/// 미끼를 둔 폴더가 그대로 있는가. 폴더째 없거나, 미끼가 없는데 폴더가 다른 파일 시스템이면(마운트 전이거나 푼 뒤) 아니다.
fn is_here(decoy: &mut Decoy) -> bool {
    let Some(now) = decoy.path.parent().and_then(device) else {
        return false;
    };
    // 번호는 다시 켜면 바뀔 수 있다.
    if decoy.device != now && matches!(look(decoy), Seen::Missing) {
        return false;
    }
    decoy.device = now;
    true
}

/// 바로 아래 폴더들(이름순)
fn subfolders(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = (std::fs::read_dir(dir).into_iter().flatten().flatten())
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

/// 폴더에 없는 미끼를 둔다. 둘 수 없는 폴더(읽기 전용, 가득 참)는 건너뛰고 다음에 다시 본다.
fn place(folder: &Path, decoys: &mut Vec<Decoy>) {
    let device = device(folder).unwrap_or_default();
    let decoy = |path, sha256| Decoy {
        path,
        sha256,
        device,
    };
    for (name, extension) in NAMES.iter().zip(EXTENSIONS) {
        let ours = |d: &Decoy| {
            let file = d.path.file_name().and_then(|n| n.to_str());
            d.path.parent() == Some(folder) && file.is_some_and(|n| n.starts_with(name))
        };
        if decoys.iter().any(ours) {
            continue;
        }
        for n in 0..MAX_TRIES {
            let suffix = match n {
                0 => String::new(),
                n => format!("-{n}"),
            };
            let path = folder.join(format!("{name}{suffix}.{extension}"));
            match create(&path) {
                Ok(sha256) => {
                    decoys.push(decoy(path, sha256));
                    break;
                }
                // 기록을 잃은 우리 파일이면 다시 쓰고, 남의 것이거나 건드려진 것이면 다른 이름으로 둔다.
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if let Ok(content) = read(&path)
                        && content.starts_with(MARKER.as_bytes())
                        && content.len() == SIZE
                    {
                        let sha256 = sha256_hex(&content);
                        decoys.push(decoy(path, sha256));
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    }
}

/// 새 미끼를 만들고 내용의 해시를 돌려준다. 이미 있으면(링크라도) `AlreadyExists`다.
fn create(path: &Path) -> std::io::Result<String> {
    let mut content = format!(
        "{MARKER}\nNobody uses it. If it changes or disappears, the cluster treats this virtual \
         machine as attacked by ransomware.\nPlease leave it alone. To remove it, turn off decoy \
         files in the ransomware policy.\n\n"
    )
    .into_bytes();
    // 문서처럼 눌리는 글로 채운다.
    let mut row = 0u32;
    while content.len() < SIZE {
        row += 1;
        content.extend(format!("{row:05};account;{};open\n", row * 7919 % 10_007).bytes());
    }
    content.truncate(SIZE);
    let mut file = open_new(path)?;
    if let Err(e) = settle(&file, path).and_then(|()| file.write_all(&content)) {
        discard(&file, path);
        return Err(e);
    }
    Ok(sha256_hex(&content))
}

#[cfg(unix)]
fn open_new(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(windows)]
fn open_new(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Foundation::GENERIC_WRITE;
    use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_ATTRIBUTE_HIDDEN};
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .access_mode(GENERIC_WRITE | DELETE)
        .attributes(FILE_ATTRIBUTE_HIDDEN)
        .open(path)
}

/// 새 파일을 폴더의 주인에게 준다.
#[cfg(unix)]
fn settle(file: &std::fs::File, path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let Some(folder) = path.parent() else {
        return Ok(());
    };
    let (owner, mine) = (std::fs::metadata(folder)?, file.metadata()?);
    if (owner.uid(), owner.gid()) == (mine.uid(), mine.gid()) {
        return Ok(());
    }
    std::os::unix::fs::fchown(file, Some(owner.uid()), Some(owner.gid()))
}

/// 새 파일이 정말 그 자리에 있는지 본다. 폴더의 주인은 만드는 사이에 자기 폴더를 다른 곳을 가리키는 접합점(junction)으로 바꿀 수
/// 있다. 권한은 폴더에서 물려받는다.
#[cfg(windows)]
fn settle(file: &std::fs::File, path: &Path) -> std::io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
    let mut name = [0u16; 1024];
    // SAFETY: 열려 있는 파일의 핸들과 버퍼의 크기를 준다.
    let len = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            name.as_mut_ptr(),
            name.len() as u32,
            0,
        )
    };
    let real = name.get(..len as usize).map(String::from_utf16_lossy);
    let want = path.to_string_lossy();
    match real.is_some_and(|r| r.trim_start_matches(r"\\?\").eq_ignore_ascii_case(&want)) {
        true => Ok(()),
        false => Err(std::io::Error::other("the folder leads somewhere else")),
    }
}

/// 열어 둔 파일을 지운다.
#[cfg(unix)]
fn discard(_file: &std::fs::File, path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// 열어 둔 바로 그 파일을 지운다. 경로로 지우면 폴더가 그사이 다른 곳을 가리킬 수 있다.
#[cfg(windows)]
fn discard(file: &std::fs::File, _path: &Path) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
    };
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: 열려 있는 파일의 핸들과 정보의 크기를 준다. 실패하면 파일이 남을 뿐이다.
    unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&raw const info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        );
    }
}

/// 링크를 따라가지 않고 [`SIZE`]보다 한 바이트만 더 읽는다. 보통 파일이 아니면 오류다.
fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    content(&open_existing(path)?)
}

fn content(file: &std::fs::File) -> std::io::Result<Vec<u8>> {
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let mut content = Vec::with_capacity(SIZE + 1);
    file.take(SIZE as u64 + 1).read_to_end(&mut content)?;
    Ok(content)
}

#[cfg(unix)]
fn open_existing(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

#[cfg(windows)]
fn open_existing(path: &Path) -> std::io::Result<std::fs::File> {
    use windows_sys::Win32::Foundation::GENERIC_READ;
    open_with(path, GENERIC_READ)
}

#[cfg(windows)]
fn open_with(path: &Path, access: u32) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
    std::fs::OpenOptions::new()
        .access_mode(access)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

/// 읽고 지울 수 있게 연다.
#[cfg(unix)]
fn open_to_discard(path: &Path) -> std::io::Result<std::fs::File> {
    open_existing(path)
}

#[cfg(windows)]
fn open_to_discard(path: &Path) -> std::io::Result<std::fs::File> {
    use windows_sys::Win32::Foundation::GENERIC_READ;
    use windows_sys::Win32::Storage::FileSystem::DELETE;
    open_with(path, GENERIC_READ | DELETE)
}

fn look(decoy: &Decoy) -> Seen {
    match read(&decoy.path) {
        Ok(content) if sha256_hex(&content) == decoy.sha256 => Seen::Same,
        Ok(_) => Seen::Changed,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match renamed(&decoy.path) {
            true => Seen::Changed,
            false => Seen::Missing,
        },
        // 링크로 바뀌었거나 읽을 수 없게 됐다.
        Err(_) => Seen::Changed,
    }
}

/// 이름 뒤에 무언가를 붙인 파일이 있는가(암호화한 뒤 확장자를 더하는 것이 흔하다)
fn renamed(path: &Path) -> bool {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
    else {
        return false;
    };
    (std::fs::read_dir(folder).into_iter().flatten().flatten()).any(|e| {
        let other = e.file_name();
        let other = other.to_string_lossy();
        other.len() > name.len() && other.starts_with(name)
    })
}

/// 우리가 둔 그대로일 때만 지운다.
fn remove(decoy: &Decoy) {
    if let Ok(file) = open_to_discard(&decoy.path)
        && content(&file).is_ok_and(|c| sha256_hex(&c) == decoy.sha256)
    {
        discard(&file, &decoy.path);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    struct Guest {
        dir: tempfile::TempDir,
        canary: Canary,
    }

    impl Guest {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            for folder in ["home/ann", "home/bob", "srv"] {
                std::fs::create_dir_all(dir.path().join(folder)).unwrap();
            }
            let canary = Canary {
                state_path: dir.path().join("etc").join(STATE_FILE),
                root: dir.path().to_path_buf(),
            };
            Self { dir, canary }
        }

        fn check(&self, enabled: bool, epoch: u64) -> (u64, Vec<String>, Vec<String>) {
            let args = json!({ "enabled": enabled, "epoch": epoch });
            let got = self.canary.check(&args).unwrap();
            let root = format!("{}/", self.dir.path().display());
            let paths = |key: &str| {
                let list = got[key].as_array().unwrap();
                (list.iter())
                    .map(|p| p.as_str().unwrap().replace(&root, ""))
                    .collect()
            };
            (
                got["placed"].as_u64().unwrap(),
                paths("changed"),
                paths("missing"),
            )
        }

        fn path(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }

        fn files(&self) -> usize {
            ["home/ann", "home/bob", "srv"]
                .map(|f| subfolders(&self.path(f)).len())
                .iter()
                .sum()
        }
    }

    #[test]
    fn touched_decoys_are_reported_until_a_new_epoch() {
        let g = Guest::new();
        let quiet = (6, Vec::new(), Vec::new());
        assert_eq!(g.check(true, 0), quiet);
        assert_eq!(g.check(true, 0), quiet, "nothing is placed twice");
        assert_eq!(g.files(), 6);
        std::fs::write(g.path("home/ann/.!accounts.docx"), b"encrypted").unwrap();
        let bob = g.path("home/bob/.!accounts.docx");
        std::fs::rename(&bob, g.path("home/bob/.!accounts.docx.locked")).unwrap();
        std::fs::remove_file(g.path("srv/.~records.xlsx")).unwrap();
        let touched = (
            6,
            vec![
                "home/ann/.!accounts.docx".to_string(),
                "home/bob/.!accounts.docx".to_string(),
            ],
            vec!["srv/.~records.xlsx".to_string()],
        );
        assert_eq!(g.check(true, 0), touched);
        assert_eq!(
            g.check(true, 0),
            touched,
            "not repaired behind the operator's back"
        );
        // 사건을 닫았다: 건드려진 파일은 두고 새로 둔다.
        assert_eq!(g.check(true, 7), quiet);
        assert!(g.path("home/ann/.!accounts-1.docx").exists());
        assert_eq!(
            std::fs::read(g.path("home/ann/.!accounts.docx")).unwrap(),
            b"encrypted"
        );
        assert!(g.path("srv/.~records.xlsx").exists());
        // 새 사용자
        std::fs::create_dir(g.path("home/carl")).unwrap();
        assert_eq!(g.check(true, 7).0, 8);
    }

    #[test]
    fn turning_decoys_off_removes_only_untouched_ones() {
        let g = Guest::new();
        g.check(true, 0);
        std::fs::write(g.path("srv/.~records.xlsx"), b"someone wrote here").unwrap();
        std::fs::write(g.path("home/ann/report.txt"), b"mine").unwrap();
        assert_eq!(g.check(false, 0), (0, vec![], vec![]));
        assert_eq!(g.files(), 2);
        assert!(!g.path("etc/decoys.json").exists());
        assert_eq!(g.check(false, 0), (0, vec![], vec![]));
        // 기록을 잃어도 있는 미끼를 다시 찾아 두 번 두지 않는다.
        g.check(true, 0);
        std::fs::remove_file(g.path("etc/decoys.json")).unwrap();
        let before = g.files();
        g.check(true, 0);
        assert_eq!(g.files(), before);
    }

    /// 사용자를 지우거나 폴더가 아직 마운트되지 않은 것은 공격이 아니다.
    #[test]
    fn decoys_gone_with_their_folder_are_forgotten() {
        let g = Guest::new();
        g.check(true, 0);
        std::fs::remove_dir_all(g.path("home/ann")).unwrap();
        assert_eq!(g.check(true, 0), (4, vec![], vec![]));
        // `/srv`에 다른 파일 시스템이 보인다.
        let mut state = g.canary.load();
        (state.decoys.iter_mut()).for_each(|d| d.device += 1);
        g.canary.save(&state).unwrap();
        for name in [".!accounts.docx", ".~records.xlsx"] {
            std::fs::remove_file(g.path("srv").join(name)).unwrap();
        }
        assert_eq!(g.check(true, 0), (4, vec![], vec![]));
        assert!(g.path("srv/.!accounts.docx").exists());
        // 번호만 바뀐 폴더에서는 그 뒤에 지운 것을 본다.
        std::fs::remove_file(g.path("home/bob/.!accounts.docx")).unwrap();
        assert_eq!(g.check(true, 0).2, ["home/bob/.!accounts.docx"]);
    }

    #[test]
    fn network_file_systems_are_left_alone() {
        let mounts = crate::parse::mountinfo(
            "1 0 253:0 / / rw - xfs /dev/vda1 rw\n\
             2 1 0:40 / /home rw - nfs4 nas:/home rw\n\
             3 1 0:41 / /srv rw - autofs systemd-1 rw\n\
             4 1 253:1 / /srv rw - ext4 /dev/vdb1 rw\n\
             5 1 0:42 / /srv/www rw - fuse.sshfs web:/ rw\n",
        );
        let remote = |p: &str| is_remote(&mounts, Path::new(p));
        assert!(remote("/home") && remote("/home/ann/x") && remote("/srv/www/x"));
        assert!(!remote("/srv/x") && !remote("/homes") && !remote("/etc"));
        assert!(!is_remote(&[], Path::new("/home")));
    }

    /// 폴더의 주인이 심은 링크나 파이프로 에이전트가 다른 파일을 쓰거나 읽거나 멈추지 않는다.
    #[test]
    fn links_and_pipes_planted_by_the_folder_owner_are_not_followed() {
        let g = Guest::new();
        let secret = g.path("secret");
        std::fs::write(&secret, b"root only").unwrap();
        std::os::unix::fs::symlink(&secret, g.path("home/ann/.!accounts.docx")).unwrap();
        std::os::unix::fs::symlink(g.path("made"), g.path("home/bob/.!accounts.docx")).unwrap();
        std::os::unix::fs::symlink("/", g.path("home/dan")).unwrap();
        assert_eq!(g.check(true, 0), (6, vec![], vec![]));
        assert_eq!(std::fs::read(&secret).unwrap(), b"root only");
        assert!(!g.path("made").exists());
        let decoy = g.path("srv/.!accounts.docx");
        std::fs::remove_file(&decoy).unwrap();
        let pipe = std::ffi::CString::new(decoy.to_str().unwrap()).unwrap();
        // SAFETY: 끝에 0이 있는 경로를 준다.
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        assert_eq!(g.check(true, 0).1, ["srv/.!accounts.docx"]);
        g.check(false, 0);
        assert!(decoy.exists());
    }
}
