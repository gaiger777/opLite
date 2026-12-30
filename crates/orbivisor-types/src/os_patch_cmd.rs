//! OS 패치(계획 199)의 명령 줄: 호스트(orbivisor-api)와 게스트 에이전트가 같은 것을 쓴다. 에이전트는 orbivisor-types에 기대지 않으므로
//! (게스트에 들어가는 바이너리를 작게) 이 파일을 `#[path]`로 그대로 넣는다. 그래서 여기서는 std만 쓴다.
//!
//! 패치 파일은 ISO 하나다. `orbivisor-patch-iso.sh`가 만든 것(맨 위에 `orbivisor-patch`)과 배포판의 설치 DVD(dnf만, `.treeinfo`)를 안다.
//! 어느 쪽이든 패키지는 배포판의 키로 확인한다: dnf는 패키지마다의 서명, apt는 저장소의 서명된 목록(`InRelease`)이다.

use std::path::{Path, PathBuf};

/// `/etc/os-release`에서 읽은 OS
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsName {
    /// `ID`(`rocky`·`debian`)
    pub id: String,
    /// `VERSION_ID`의 첫 수(`10`). Ubuntu는 `24`
    pub major: String,
    /// `x86_64`·`aarch64`
    pub arch: String,
}

impl OsName {
    /// `os-release`의 글. 이름이 이상하면(파일 이름과 스크립트에 들어간다) None
    pub fn parse(os_release: &str, arch: &str) -> Option<Self> {
        let value = |key: &str| {
            let line = os_release.lines().find_map(|l| l.strip_prefix(key))?;
            Some(line.trim().trim_matches('"').to_string())
        };
        let os = Self {
            id: value("ID=")?,
            major: value("VERSION_ID=")?.split('.').next()?.to_string(),
            arch: arch.to_string(),
        };
        os.plain().then_some(os)
    }

    /// [`Self::slug`]을 되돌린다.
    pub fn from_slug(slug: &str) -> Option<Self> {
        let (rest, arch) = slug.rsplit_once('-')?;
        let (id, major) = rest.rsplit_once('-')?;
        let os = Self {
            id: id.into(),
            major: major.into(),
            arch: arch.into(),
        };
        os.plain().then_some(os)
    }

    /// 셸 스크립트와 파일 이름에 그대로 써도 되는 글자뿐인지
    fn plain(&self) -> bool {
        [&self.id, &self.major, &self.arch].iter().all(|s| {
            !s.is_empty()
                && s.len() <= 32
                && !s.starts_with('-')
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        })
    }

    /// `rocky-10-aarch64`
    pub fn slug(&self) -> String {
        format!("{}-{}-{}", self.id, self.major, self.arch)
    }
}

/// apt 저장소의 한 줄: 폴더, 배포(`trixie-security`), 구성(`main`)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AptRepo {
    pub dir: PathBuf,
    pub release: String,
    pub component: String,
}

/// 패치 파일 안의 저장소
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Repos {
    Dnf(Vec<PathBuf>),
    Apt(Vec<AptRepo>),
}

fn word(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && !s.starts_with(['-', '.'])
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// `root`에 마운트한 패치 파일에서 이 OS의 저장소를 찾는다. 다른 OS의 것이거나 패치 파일이 아니면 까닭
pub fn find_repos(root: &Path, os: &OsName) -> Result<Repos, String> {
    let read = |name: &str| read_inside(root, name);
    if let Some(marker) = read("orbivisor-patch") {
        let line = (marker.lines().find_map(|l| l.strip_prefix("os "))).unwrap_or("?");
        if line != format!("{} {} {}", os.id, os.major, os.arch) {
            return Err(format!(
                "this patch file is for {}, not {} {} {}",
                shown(line),
                os.id,
                os.major,
                os.arch
            ));
        }
        let repos = root.join("repos");
        if let Some(sources) = read("repos/apt-sources") {
            let list: Vec<AptRepo> = (sources.lines())
                .filter_map(|l| {
                    let mut w = l.split_whitespace();
                    let (n, release, component) = (w.next()?, w.next()?, w.next()?);
                    (n.parse::<u16>().is_ok() && word(release) && word(component)).then(|| {
                        AptRepo {
                            dir: repos.join(n),
                            release: release.into(),
                            component: component.into(),
                        }
                    })
                })
                .take(64)
                .collect();
            return if list.is_empty() {
                Err("this patch file has no package repository".into())
            } else {
                Ok(Repos::Apt(list))
            };
        }
        return dnf_dirs(&repos);
    }
    if let Some(tree) = read(".treeinfo") {
        let value = |key: &str| {
            tree.lines().find_map(|l| {
                let (k, v) = l.split_once('=')?;
                (k.trim() == key).then(|| v.trim().to_string())
            })
        };
        let (version, arch) = (
            value("version").unwrap_or_default(),
            value("arch").unwrap_or_default(),
        );
        if version.split('.').next() != Some(&os.major) || arch != os.arch {
            return Err(format!(
                "this installation image is for version {} ({}), not {} {} ({})",
                shown(&version),
                shown(&arch),
                os.id,
                os.major,
                os.arch
            ));
        }
        return dnf_dirs(root);
    }
    Err("this image is neither a patch file nor an installation DVD with packages".into())
}

/// 오류 글에 넣는 ISO의 값: 짧게, 제어 문자 없이
fn shown(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(80).collect()
}

/// 패치 파일을 만든 시각(`2026-12-31T04:00:00Z`). 설치 DVD면 None
pub fn made_at(root: &Path) -> Option<String> {
    let marker = read_inside(root, "orbivisor-patch")?;
    let made = marker.lines().find_map(|l| l.strip_prefix("made "))?;
    let plain = |b: u8| b.is_ascii_digit() || b"-:TZ".contains(&b);
    (made.len() == 20 && made.bytes().all(plain)).then(|| made.to_string())
}

/// 패치 파일 안의 작은 글 파일. ISO 안의 심볼릭 링크가 밖(호스트의 파일)을 가리키면 읽지 않는다.
fn read_inside(root: &Path, name: &str) -> Option<String> {
    let path = root.join(name).canonicalize().ok()?;
    if !path.starts_with(root.canonicalize().ok()?) || !path.is_file() {
        return None;
    }
    let mut text = String::new();
    let file = std::fs::File::open(path).ok()?;
    std::io::Read::read_to_string(&mut std::io::Read::take(file, 1 << 20), &mut text).ok()?;
    Some(text)
}

/// 패치 파일의 폴더에서 보는 항목 수. 진짜 파일에는 저장소가 몇 개뿐이다.
const MAX_ENTRIES: usize = 256;

/// `repodata/repomd.xml`이 있는 바로 아래 폴더들(이름 순)
fn dnf_dirs(root: &Path) -> Result<Repos, String> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root)
        .map_err(|e| format!("cannot read the patch file: {e}"))?
        .take(MAX_ENTRIES)
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(word)
                && read_inside(p, "repodata/repomd.xml").is_some()
        })
        .collect();
    dirs.sort();
    dirs.truncate(16);
    if dirs.is_empty() {
        return Err("this patch file has no package repository".into());
    }
    Ok(Repos::Dnf(dirs))
}

/// 이 저장소들에 보안 공지가 들었는지. 설치 DVD에는 없다: 취약점 수를 알 수 없고 "보안 패치만"을 고를 수 없다.
pub fn has_advisories(dirs: &[PathBuf]) -> bool {
    dirs.iter().any(|d| {
        read_inside(d, "repodata/repomd.xml").is_some_and(|t| t.contains("type=\"updateinfo\""))
    })
}

/// 어느 저장소든 패키지의 서명을 확인한다. 저장소의 설정이 꺼 두었어도 켠다.
pub const DNF_VERIFY: &[&str] = &[
    "--setopt=gpgcheck=1",
    "--setopt=*.gpgcheck=1",
    "--setopt=localpkg_gpgcheck=1",
];

/// dnf가 노드의 저장소 대신 `dirs`만 쓰게 하는 인자. `keys`는 배포판이 이미 디스크에 둔 키 파일이다(`/etc/pki/rpm-gpg`).
pub fn dnf_source_args(dirs: &[PathBuf], keys: &[PathBuf]) -> Vec<String> {
    let mut args = vec!["--disablerepo=*".to_string()];
    for (n, dir) in dirs.iter().enumerate() {
        args.push(format!(
            "--repofrompath=orbivisor-patch-{n},file://{}",
            dir.display()
        ));
    }
    if !keys.is_empty() {
        let keys: Vec<String> = (keys.iter())
            .map(|k| format!("file://{}", k.display()))
            .collect();
        args.push(format!(
            "--setopt=orbivisor-patch-*.gpgkey={}",
            keys.join(" ")
        ));
    }
    args
}

/// 보안 공지 목록. 저장소의 목록을 새로 받는다. 닿지 못한 저장소를 말없이 건너뛰면(`skip_if_unavailable`) 공지가 없는 것처럼 보이므로 켜지
/// 못하게 한다.
pub const DNF_LIST: &[&str] = &[
    "-q",
    "--setopt=skip_if_unavailable=0",
    "--setopt=*.skip_if_unavailable=0",
    "--refresh",
    "updateinfo",
    "list",
    "--security",
];
/// 설치한 것까지 모든 공지. 비어 있으면 저장소에 공지 정보가 없는 것이다([`dnf_without_advisories`]).
pub const DNF_ANY: &[&str] = &["-q", "-C", "updateinfo", "list", "--all"];
/// 보안 공지의 자세한 글. 방금 받은 목록을 다시 쓴다.
pub const DNF_INFO: &[&str] = &["-q", "-C", "updateinfo", "info", "--security"];
/// 올릴 수 있는 모든 패키지의 이름
pub const DNF_UPGRADES: &[&str] = &[
    "-q",
    "-C",
    "repoquery",
    "--upgrades",
    "--latest-limit=1",
    "--qf",
    "%{name}\n",
];
pub const DNF_NEEDS_RESTARTING: &[&str] = &["-q", "-C", "needs-restarting", "-r"];
/// 설치한 커널들. 나중에 설치한 것부터(`kernel-core`·`kernel-64k-core`·`kernel-uek-core`)
pub const RPM_KERNELS: &[&str] = &["-qa", "--last", "kernel*-core"];
pub const RPM_NAMES: &[&str] = &["-qa", "--qf", "%{NAME}\n"];
pub const DPKG_NAMES: &[&str] = &["-W", "-f", "${Package}\n"];
/// 다른 패키지 작업(자동 업데이트)이 끝나기를 기다리는 시간(초)
const APT_LOCK: &str = "DPkg::Lock::Timeout=600";
/// 목록을 새로 받는다. apt는 저장소에 닿지 못해도 옛 목록으로 성공한다: 하나라도 못 받으면 실패로 끝내게 한다.
pub const APT_UPDATE: &[&str] = &[
    "update",
    "-q",
    "-o",
    APT_LOCK,
    "-o",
    "APT::Update::Error-Mode=any",
];
/// 올릴 것을 보기만 한다. [`apt_updates`]가 읽는다.
pub const APT_SIMULATE: &[&str] = &["-s", "-q", "-o", APT_LOCK, "dist-upgrade"];

/// 올릴 패키지는 있는데 보안 공지가 없으면 [`DNF_ANY`]를 물어볼 때다.
pub fn dnf_without_advisories(list: &str, upgrades: &str) -> bool {
    list.trim().is_empty() && !upgrades.trim().is_empty()
}

/// 패치를 설치하는 dnf 인자. 어느 저장소든 서명을 확인하고 Orbivisor 자신은 뺀다(업데이트 파일의 몫).
pub fn dnf_upgrade_args(security: bool) -> Vec<&'static str> {
    let mut args = vec!["-y"];
    args.extend(DNF_VERIFY);
    args.extend(["--exclude=orbivisor*", "upgrade"]);
    if security {
        args.push("--security");
    }
    args
}

/// `apt-get -s dist-upgrade`가 올리겠다고 한 패키지
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AptUpdate<'a> {
    pub name: &'a str,
    pub version: &'a str,
    /// 보안 저장소에서 온다.
    pub security: bool,
}

/// `Inst libssl3 [3.0.1] (3.0.2 Debian-Security:13/stable-security [amd64])`, `(… Ubuntu:24.04/noble-security [amd64])`
pub fn apt_updates(simulated: &str) -> Vec<AptUpdate<'_>> {
    let update = |line| {
        let (name, rest) = str::strip_prefix(line, "Inst ")?.split_once(' ')?;
        let mut words = rest.split_once('(')?.1.split_whitespace();
        let version = words.next()?.trim_end_matches(')');
        let security = words.any(|w| {
            let w = w.to_ascii_lowercase();
            w.contains("-security") || w.starts_with("debian-security:")
        });
        Some(AptUpdate {
            name,
            version,
            security,
        })
    };
    simulated.lines().filter_map(update).collect()
}

/// `names`만 올리는 apt 인자(새 패키지는 의존성으로만 들어온다). 이름 꼴이 아닌 것과 Orbivisor 자신은 버리고, 남는 것이 없으면 None
pub fn apt_upgrade_args<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<Vec<&'a str>> {
    let ok = |n: &&str| {
        n.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && n.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"+-.:".contains(&b))
            && !n.starts_with("orbivisor")
    };
    let names: Vec<&str> = names.into_iter().filter(ok).collect();
    if names.is_empty() {
        return None;
    }
    let mut args = vec!["-y", "-q", "-o", APT_LOCK];
    args.extend(["-o", "Dpkg::Options::=--force-confdef"]);
    args.extend(["-o", "Dpkg::Options::=--force-confold"]);
    args.extend(["install", "--only-upgrade"]);
    args.extend(names);
    Some(args)
}

/// [`DNF_NEEDS_RESTARTING`]이 재부팅하라고 했는지. 종료 코드 1은 "필요함"과 "명령이 없음"이 같다: 글로 본다.
pub fn says_reboot(needs_restarting: &str) -> bool {
    needs_restarting.contains("Reboot is required")
}

/// 지금 도는 커널과 같은 갈래(보통·64k·실시간·UEK) 가운데 가장 나중에 설치한 것이 도는 것과 다른지([`RPM_KERNELS`]의 출력). 새 커널로
/// 켜지 못하고 옛 커널로 돌아온 것도 안다. 도는 커널이 패키지가 아니면(직접 만든 커널) 모르므로 false다.
pub fn rpm_kernel_waits(running: &str, last: &str) -> bool {
    let running = running.trim();
    // (패키지 이름, 버전-릴리스.아키텍처)
    let kernels: Vec<(&str, &str)> = (last.lines())
        .filter_map(|l| {
            let full = l.split_whitespace().next()?;
            let (name, _) = full.rsplit_once('-')?.0.rsplit_once('-')?;
            (!name.contains("modules")).then(|| (name, &full[name.len() + 1..]))
        })
        .collect();
    // `uname -r`은 갈래를 뒤에 붙인다(`…aarch64+64k`).
    let runs = |vra: &str| running.split('+').next() == Some(vra);
    let Some((flavor, _)) = kernels.iter().find(|(_, vra)| runs(vra)) else {
        return false;
    };
    let newest = kernels.iter().find(|(name, _)| name == flavor);
    newest.is_some_and(|(_, vra)| !runs(vra))
}

/// 다음에 켤 커널을 가리키는 링크(Debian·Ubuntu의 `/boot/vmlinuz`·`/vmlinuz`)가 지금 도는 커널과 다른지. 있는 첫 번째를 본다.
pub fn linked_kernel_waits(running: &str, links: &[PathBuf]) -> bool {
    let next = links.iter().find_map(|l| {
        let to = std::fs::read_link(l).ok()?;
        let name = to.file_name()?.to_str()?;
        name.strip_prefix("vmlinuz-").map(str::to_string)
    });
    let running = running.trim();
    !running.is_empty() && next.is_some_and(|n| !n.is_empty() && n != running)
}

/// 오류로 보일 글: 주소 안의 계정(`https://user:token@…`)을 가리고, 줄 바꿈 말고는 제어 문자와 글의 방향을 바꾸는 문자를 빼고, 끝에서
/// `max`자만 남긴다.
pub fn shown_error(text: &str, max: usize) -> String {
    let odd = |c: char| {
        (c.is_control() && c != '\n')
            || matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    let mut out = String::new();
    let mut rest = text.trim();
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        out.push_str(before);
        let host = after
            .find(|c: char| c.is_whitespace() || "/?#'\"<>".contains(c))
            .unwrap_or(after.len());
        rest = match after[..host].rfind('@') {
            Some(i) => {
                out.push_str("***");
                &after[i..]
            }
            None => after,
        };
    }
    out.push_str(rest);
    let clean: Vec<char> = out.chars().filter(|c| !odd(*c)).collect();
    clean[clean.len().saturating_sub(max)..].iter().collect()
}

/// 배포판이 `dir`에 둔 저장소 키(`/etc/pki/rpm-gpg`). 시험판의 키는 쓰지 않는다.
pub fn rpm_keys(dir: &Path) -> Vec<PathBuf> {
    let mut keys: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            let name = name.to_ascii_lowercase();
            p.is_file()
                && !["test", "beta", "debug"].iter().any(|w| name.contains(w))
                && !name.contains(char::is_whitespace)
        })
        .collect();
    keys.sort();
    keys
}

/// 켜진 VM에 붙이는 패치 디스크의 serial. 게스트 에이전트가 이것으로 장치를 찾는다.
pub const PATCH_DISK_SERIAL: &str = "orbivisor-patch";

/// 배포판의 저장소 키 파일(apt). 새 배포판은 저장소마다 키를 적으므로 이름으로 준다. 모르는 배포판이면 None(시스템이 믿는 키를 쓴다)
pub fn apt_keyring(os: &OsName) -> Option<&'static str> {
    match os.id.as_str() {
        "debian" => Some("/usr/share/keyrings/debian-archive-keyring.gpg"),
        "ubuntu" => Some("/usr/share/keyrings/ubuntu-archive-keyring.gpg"),
        _ => None,
    }
}

/// 패치 파일만 가리키는 `sources.list`의 글. 패치 파일에는 패키지 목록만 있다: 번역이나 command-not-found의 목록은 찾지 않게 한다.
pub fn apt_sources(repos: &[AptRepo], keyring: Option<&str>) -> String {
    let signed = keyring.map_or(String::new(), |k| format!(" signed-by={k}"));
    (repos.iter())
        .map(|r| {
            format!(
                "deb [target=Packages{signed}] file:{} {} {}\n",
                r.dir.display(),
                r.release,
                r.component
            )
        })
        .collect()
}

/// apt가 시스템의 저장소 대신 `sources`만 쓰고 목록을 `lists`에 따로 두게 하는 인자. 서명은 늘 확인한다. 서명된 목록의 유효 기간은 보지
/// 않는다: 보안 저장소의 목록은 한 주면 끝나는데, 폐쇄망의 파일은 그보다 오래 쓴다.
pub fn apt_source_args(sources: &Path, lists: &Path) -> Vec<String> {
    let options = [
        format!("Dir::Etc::sourcelist={}", sources.display()),
        "Dir::Etc::sourceparts=-".into(),
        format!("Dir::State::lists={}", lists.display()),
        "Acquire::Check-Valid-Until=false".into(),
        "Acquire::AllowInsecureRepositories=false".into(),
        "APT::Get::AllowUnauthenticated=false".into(),
        // 패치 파일에는 꼭 필요한 의존성만 있다. 새 커널이 추천하는 패키지까지 찾으면 설치가 통째로 실패한다.
        "APT::Install-Recommends=false".into(),
        // 패치 파일은 root만 드나드는 폴더에 마운트한다: 따로 만든 `_apt` 사용자는 읽지 못한다.
        "APT::Sandbox::User=root".into(),
    ];
    options.into_iter().flat_map(|o| ["-o".into(), o]).collect()
}

/// 읽기 전용 마운트의 인자. 든 파일을 실행하거나 장치로 쓰지 못한다. `loop`면 파일(호스트), 아니면 장치(게스트에 붙은 디스크)다.
pub fn mount_args(from: &Path, at: &Path, looped: bool) -> Vec<std::ffi::OsString> {
    let options = if looped {
        "ro,loop,nosuid,nodev,noexec"
    } else {
        "ro,nosuid,nodev,noexec"
    };
    vec![
        "-t".into(),
        "iso9660".into(),
        "-o".into(),
        options.into(),
        from.into(),
        at.into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(id: &str, major: &str) -> OsName {
        OsName {
            id: id.into(),
            major: major.into(),
            arch: "x86_64".into(),
        }
    }

    fn write(dir: &Path, name: &str, text: &str) {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn os_release_is_read_and_strange_names_are_refused() {
        let text = "NAME=\"Rocky Linux\"\nVERSION_ID=\"10.3\"\nID=\"rocky\"\nID_LIKE=\"rhel\"\n";
        let got = OsName::parse(text, "aarch64").unwrap();
        assert_eq!(got.slug(), "rocky-10-aarch64");
        assert_eq!(OsName::from_slug("rocky-10-aarch64"), Some(got));
        for bad in ["rocky", "rocky-10", "a;b-1-x86_64", "a-$(x)-y", "--1-x"] {
            assert_eq!(OsName::from_slug(bad), None, "{bad}");
        }
        assert_eq!(
            OsName::parse("ID=ubuntu\nVERSION_ID=\"24.04\"\n", "x86_64").map(|o| o.slug()),
            Some("ubuntu-24-x86_64".into())
        );
        for bad in [
            "ID=arch\n",
            "ID=a;b\nVERSION_ID=1\n",
            "ID=-x\nVERSION_ID=1\n",
        ] {
            assert_eq!(OsName::parse(bad, "x86_64"), None, "{bad}");
        }
    }

    #[test]
    fn a_patch_file_for_another_os_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "orbivisor-patch",
            "orbivisor-patch 1\nos rocky 9 x86_64\n",
        );
        let e = find_repos(dir.path(), &os("rocky", "10")).unwrap_err();
        assert_eq!(
            e,
            "this patch file is for rocky 9 x86_64, not rocky 10 x86_64"
        );
        let e = find_repos(dir.path(), &os("rocky", "9")).unwrap_err();
        assert!(e.contains("cannot read"), "{e}");
        let empty = tempfile::tempdir().unwrap();
        assert!(find_repos(empty.path(), &os("rocky", "9")).is_err());
    }

    #[test]
    fn repositories_are_found_and_only_plain_names_are_used() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            root,
            "orbivisor-patch",
            "orbivisor-patch 1\nos rocky 10 x86_64\n",
        );
        write(
            root,
            "repos/baseos/repodata/repomd.xml",
            "<data type=\"primary\">",
        );
        write(
            root,
            "repos/appstream/repodata/repomd.xml",
            "<data type=\"updateinfo\">",
        );
        write(root, "repos/x,file:/etc/repodata/repomd.xml", "");
        let Repos::Dnf(dirs) = find_repos(root, &os("rocky", "10")).unwrap() else {
            panic!("not dnf")
        };
        assert_eq!(
            dirs,
            [root.join("repos/appstream"), root.join("repos/baseos")]
        );
        assert!(has_advisories(&dirs) && !has_advisories(&dirs[1..]));
        let args = dnf_source_args(&dirs, &["/k/A".into(), "/k/B".into()]);
        assert_eq!(args[0], "--disablerepo=*");
        assert!(args[1].starts_with("--repofrompath=orbivisor-patch-0,file:///"));
        assert_eq!(
            args[3],
            "--setopt=orbivisor-patch-*.gpgkey=file:///k/A file:///k/B"
        );
        // 설치 DVD
        let dvd = tempfile::tempdir().unwrap();
        write(
            dvd.path(),
            ".treeinfo",
            "[general]\narch = x86_64\nversion = 10.4\n",
        );
        write(dvd.path(), "BaseOS/repodata/repomd.xml", "");
        assert!(find_repos(dvd.path(), &os("rocky", "10")).is_ok());
        assert!(find_repos(dvd.path(), &os("rocky", "9")).is_err());
    }

    #[test]
    fn links_inside_the_image_cannot_reach_the_host() {
        let host = tempfile::tempdir().unwrap();
        write(host.path(), "secret", "os rocky 9 x86_64\n");
        write(host.path(), "repodata/repomd.xml", "type=\"updateinfo\"");
        let dir = tempfile::tempdir().unwrap();
        let link = |to: &Path, name: &str| {
            std::os::unix::fs::symlink(to, dir.path().join(name)).unwrap();
        };
        link(&host.path().join("secret"), "orbivisor-patch");
        let e = find_repos(dir.path(), &os("rocky", "9")).unwrap_err();
        assert!(e.contains("neither a patch file"), "{e}");
        std::fs::create_dir(dir.path().join("BaseOS")).unwrap();
        link(&host.path().join("repodata"), "BaseOS/repodata");
        write(dir.path(), ".treeinfo", "arch = x86_64\nversion = 9.8\n");
        assert!(find_repos(dir.path(), &os("rocky", "9")).is_err());
        assert!(!has_advisories(&[dir.path().join("BaseOS")]));
    }

    #[test]
    fn apt_updates_know_the_security_archive() {
        let text = "Reading package lists...\n\
            Inst libssl3 [3.0.1] (3.0.2 Debian-Security:13/stable-security [amd64])\n\
            Inst tzdata [1] (2 Ubuntu:24.04/noble-updates [all])\n\
            Inst linux-image-6.12 (6.12.48-1 Debian:13.2/stable [amd64])\nInst\nInst x [1\n";
        let got = apt_updates(text);
        let short: Vec<_> = (got.iter())
            .map(|u| (u.name, u.version, u.security))
            .collect();
        assert_eq!(
            short,
            [
                ("libssl3", "3.0.2", true),
                ("tzdata", "2", false),
                ("linux-image-6.12", "6.12.48-1", false),
            ]
        );
        let args = apt_upgrade_args(["libssl3", "-o", "a b", "$(x)", "orbivisor-agent"]).unwrap();
        assert_eq!(args.last(), Some(&"libssl3"));
        assert_eq!(args.iter().filter(|a| **a == "-o").count(), 3);
        assert_eq!(apt_upgrade_args(["--help"]), None);
    }

    #[test]
    fn a_kernel_that_is_not_running_waits_for_a_reboot() {
        let last =
            "kernel-core-6.12.0-2.el10.x86_64  Tue 30 Dec\nkernel-core-6.12.0-1.el10.x86_64  Mon\n";
        assert!(rpm_kernel_waits("6.12.0-1.el10.x86_64\n", last));
        assert!(!rpm_kernel_waits("6.12.0-2.el10.x86_64\n", last));
        assert!(!rpm_kernel_waits("", last) && !rpm_kernel_waits("6.1", ""));
        // 다른 갈래의 커널을 쓰는 서버: 그 갈래끼리만 견준다.
        let mixed = "kernel-modules-core-6.12.0-9.el10.aarch64 Tue\nkernel-core-6.12.0-9.el10.aarch64 Tue\n\
            kernel-64k-core-6.12.0-3.el10.aarch64 Tue\nkernel-64k-core-6.12.0-2.el10.aarch64 Mon\n\
            kernel-uek-core-6.12.0-7.el10uek.aarch64 Mon\n";
        assert!(!rpm_kernel_waits("6.12.0-3.el10.aarch64+64k", mixed));
        assert!(rpm_kernel_waits("6.12.0-2.el10.aarch64+64k", mixed));
        assert!(!rpm_kernel_waits("6.12.0-7.el10uek.aarch64", mixed));
        assert!(!rpm_kernel_waits("6.18.1-custom", mixed));
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("vmlinuz");
        std::os::unix::fs::symlink("boot/vmlinuz-6.12.48-amd64", &link).unwrap();
        assert!(linked_kernel_waits(
            "6.12.41-amd64",
            std::slice::from_ref(&link)
        ));
        assert!(!linked_kernel_waits("6.12.48-amd64", &[link]));
        assert!(!linked_kernel_waits("6.12.48-amd64", &["/none".into()]));
    }

    #[test]
    fn a_repository_that_cannot_be_reached_is_never_skipped_silently() {
        assert!(DNF_LIST.contains(&"--setopt=*.skip_if_unavailable=0"));
        assert!(APT_UPDATE.contains(&"APT::Update::Error-Mode=any"));
        assert!(dnf_without_advisories("\n", "bash\n"));
        assert!(!dnf_without_advisories("", "") && !dnf_without_advisories("X Low/Sec. a", "a"));
    }

    #[test]
    fn errors_hide_accounts_and_control_characters() {
        let e = "Cannot fetch https://user:pw@x.lan/a?b=1 and http://t@k@y.lan 'https://ok.lan/a@b' \u{1b}[31m\u{202e}end\n";
        assert_eq!(
            shown_error(e, 600),
            "Cannot fetch https://***@x.lan/a?b=1 and http://***@y.lan 'https://ok.lan/a@b' [31mend"
        );
        assert_eq!(shown_error(&"가".repeat(900), 600).chars().count(), 600);
        assert_eq!(shown_error("a://", 9), "a://");
    }

    #[test]
    fn values_of_the_image_are_short_in_errors_and_its_date_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let long = format!("os {}\u{1b}[31m\n", "x".repeat(5000));
        write(dir.path(), "orbivisor-patch", &long);
        let e = find_repos(dir.path(), &os("rocky", "10")).unwrap_err();
        assert!(e.len() < 200 && !e.contains('\u{1b}'), "{e}");
        assert_eq!(made_at(dir.path()), None);
        write(
            dir.path(),
            "orbivisor-patch",
            "orbivisor-patch 1\nos rocky 10 x86_64\nmade 2026-12-31T04:00:00Z\n",
        );
        assert_eq!(made_at(dir.path()).as_deref(), Some("2026-12-31T04:00:00Z"));
    }

    #[test]
    fn apt_sources_cannot_carry_options() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            root,
            "orbivisor-patch",
            "orbivisor-patch 1\nos debian 13 x86_64\n",
        );
        write(
            root,
            "repos/apt-sources",
            "0 trixie-security main\n1 trixie main\n../../etc trixie main\n2 [trusted=yes] main\n3 trixie\n",
        );
        let Repos::Apt(repos) = find_repos(root, &os("debian", "13")).unwrap() else {
            panic!("not apt")
        };
        let text = apt_sources(&repos, apt_keyring(&os("debian", "13")));
        assert_eq!(text.lines().count(), 2, "{text}");
        assert!(!text.contains("trusted"));
        assert!(text.starts_with(
            "deb [target=Packages signed-by=/usr/share/keyrings/debian-archive-keyring.gpg] file:/"
        ));
        assert!(apt_sources(&repos, None).starts_with("deb [target=Packages] file:/"));
        let args = apt_source_args(Path::new("/s"), Path::new("/l"));
        assert!(args.contains(&"APT::Get::AllowUnauthenticated=false".to_string()));
        assert!(args.contains(&"APT::Install-Recommends=false".to_string()));
        assert_eq!(args.iter().filter(|a| *a == "-o").count() * 2, args.len());
    }
}
