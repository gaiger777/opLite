//! 노드의 배포판 계열(`/etc/os-release`의 `ID`·`ID_LIKE`). 꾸러미 관리자(apt·dnf)와 배포판 단위 이름이 계열마다 다르다
//! (SDN·Ceph 자동 구성이 본다).

use std::path::Path;

/// 배포판 정보 파일
pub const OS_RELEASE: &str = "/etc/os-release";

/// 배포판 계열
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Distro {
    /// Debian·Ubuntu(apt·dpkg)
    #[default]
    Debian,
    /// RHEL·Rocky·Alma·CentOS Stream(dnf·rpm)
    Rhel,
    /// 모르는 배포판(`ID`, 파일이 없으면 빈 글)
    Other(String),
}

impl Distro {
    /// `os-release` 글의 `ID`를 먼저, 없으면 `ID_LIKE`의 낱말을 차례로 본다.
    pub fn from_os_release(text: &str) -> Self {
        let value = |key: &str| {
            text.lines()
                .filter_map(|l| l.trim().split_once('='))
                .find(|(k, _)| k.trim() == key)
                .map(|(_, v)| {
                    v.trim()
                        .trim_matches(|c| c == '"' || c == '\'')
                        .to_lowercase()
                })
                .unwrap_or_default()
        };
        let id = value("ID");
        let like = value("ID_LIKE");
        for word in std::iter::once(id.as_str()).chain(like.split_whitespace()) {
            match word {
                "debian" | "ubuntu" => return Self::Debian,
                "rhel" | "centos" | "fedora" | "rocky" | "almalinux" => return Self::Rhel,
                _ => {}
            }
        }
        Self::Other(id)
    }

    /// 이 노드의 계열(`/etc/os-release`를 읽지 못하면 `Other("")`)
    pub fn detect() -> Self {
        Self::read(Path::new(OS_RELEASE))
    }

    pub fn read(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .map(|text| Self::from_os_release(&text))
            .unwrap_or(Self::Other(String::new()))
    }

    /// 오류 글에 쓰는 이름
    pub fn name(&self) -> &str {
        match self {
            Self::Debian => "Debian/Ubuntu",
            Self::Rhel => "RHEL family",
            Self::Other(id) if id.is_empty() => "an unknown distribution",
            Self::Other(id) => id,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn families() {
        let rocky = "NAME=\"Rocky Linux\"\nVERSION=\"10.3 (Red Quartz)\"\nID=\"rocky\"\n\
                     ID_LIKE=\"rhel centos fedora\"\nVERSION_ID=\"10.3\"\n";
        assert_eq!(Distro::from_os_release(rocky), Distro::Rhel);
        let alma = "ID=\"almalinux\"\nID_LIKE=\"rhel centos fedora\"\n";
        assert_eq!(Distro::from_os_release(alma), Distro::Rhel);
        assert_eq!(
            Distro::from_os_release("ID=\"rhel\"\nID_LIKE=\"fedora\"\n"),
            Distro::Rhel
        );
        assert_eq!(
            Distro::from_os_release("ID=centos\nID_LIKE=\"rhel fedora\"\n"),
            Distro::Rhel
        );
        assert_eq!(
            Distro::from_os_release("ID=ubuntu\nID_LIKE=debian\nVERSION_ID=\"24.04\"\n"),
            Distro::Debian
        );
        assert_eq!(Distro::from_os_release("ID=debian\n"), Distro::Debian);
        // 파생 배포판은 ID_LIKE로 안다.
        assert_eq!(
            Distro::from_os_release("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n"),
            Distro::Debian
        );
        assert_eq!(
            Distro::from_os_release("ID=opensuse-tumbleweed\nID_LIKE=\"opensuse suse\"\n"),
            Distro::Other("opensuse-tumbleweed".into())
        );
        assert_eq!(
            Distro::read(Path::new("/nonexistent/os-release")),
            Distro::Other(String::new())
        );
        assert_eq!(
            Distro::Other(String::new()).name(),
            "an unknown distribution"
        );
        assert_eq!(Distro::Other("arch".into()).name(), "arch");
    }
}
