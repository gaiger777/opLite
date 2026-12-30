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
                "this patch file is for {line}, not {} {} {}",
                os.id, os.major, os.arch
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
                "this installation image is for version {version} ({arch}), not {} {} ({})",
                os.id, os.major, os.arch
            ));
        }
        return dnf_dirs(root);
    }
    Err("this image is neither a patch file nor an installation DVD with packages".into())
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

/// `repodata/repomd.xml`이 있는 바로 아래 폴더들(이름 순)
fn dnf_dirs(root: &Path) -> Result<Repos, String> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root)
        .map_err(|e| format!("cannot read the patch file: {e}"))?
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

/// 배포판의 저장소 키 파일(apt). 새 배포판은 저장소마다 키를 적으므로 이름으로 준다. 모르는 배포판이면 None(시스템이 믿는 키를 쓴다)
pub fn apt_keyring(os: &OsName) -> Option<&'static str> {
    match os.id.as_str() {
        "debian" => Some("/usr/share/keyrings/debian-archive-keyring.gpg"),
        "ubuntu" => Some("/usr/share/keyrings/ubuntu-archive-keyring.gpg"),
        _ => None,
    }
}

/// 패치 파일만 가리키는 `sources.list`의 글
pub fn apt_sources(repos: &[AptRepo], keyring: Option<&str>) -> String {
    let signed = keyring.map_or(String::new(), |k| format!("[signed-by={k}] "));
    (repos.iter())
        .map(|r| {
            format!(
                "deb {signed}file:{} {} {}\n",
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
        assert!(
            text.starts_with(
                "deb [signed-by=/usr/share/keyrings/debian-archive-keyring.gpg] file:/"
            )
        );
        let args = apt_source_args(Path::new("/s"), Path::new("/l"));
        assert!(args.contains(&"APT::Get::AllowUnauthenticated=false".to_string()));
        assert_eq!(args.iter().filter(|a| *a == "-o").count() * 2, args.len());
    }
}
