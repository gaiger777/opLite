//! 게스트 파일 내용 읽기(`/etc/os-release`, `/proc/self/mountinfo`, `/proc/stat`, `/proc/meminfo`, `/proc/loadavg`,
//! `/proc/<pid>/stat`). 모두 문자열을 받는 순수 함수라 어느 운영체제에서나 시험한다.

use std::collections::BTreeMap;

/// `os-release`(KEY=VALUE, 따옴표·`\` 풀기). 주석·빈 줄·잘못된 줄은 건너뛴다.
pub fn os_release(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, raw)) = line.split_once('=') else {
            continue;
        };
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        out.insert(key.to_string(), unquote(raw));
    }
    out
}

fn unquote(raw: &str) -> String {
    let (quote, body) = match raw.chars().next() {
        Some(q @ ('"' | '\'')) if raw.len() >= 2 && raw.ends_with(q) => {
            (Some(q), &raw[1..raw.len() - 1])
        }
        _ => (None, raw),
    };
    if quote == Some('\'') {
        return body.to_string();
    }
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(n) = chars.next() {
                out.push(n);
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// `/proc/self/mountinfo`의 마운트 하나
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    pub major: u32,
    pub minor: u32,
    pub mountpoint: String,
    pub fstype: String,
    pub source: String,
    pub read_only: bool,
}

/// 네트워크·FUSE·공유 폴더 파일 시스템(얼리지도, 디스크 파일 시스템으로 알리지도 않음)
const REMOTE_TYPES: &[&str] = &[
    "nfs",
    "nfs4",
    "cifs",
    "smb3",
    "smbfs",
    "ceph",
    "glusterfs",
    "9p",
    "virtiofs",
    "afs",
    "sshfs",
];

impl Mount {
    /// 블록 장치 위의 로컬 파일 시스템인가(proc·sysfs·tmpfs·overlay는 원천이 `/`로 시작하지 않는다)
    pub fn is_disk(&self) -> bool {
        self.source.starts_with('/')
            && !REMOTE_TYPES.contains(&self.fstype.as_str())
            && !self.fstype.starts_with("fuse")
    }

    /// 얼릴 대상인가(디스크 파일 시스템이고 읽기 전용이 아님)
    pub fn freezable(&self) -> bool {
        self.is_disk() && !self.read_only
    }
}

/// mountinfo를 읽는다. 읽을 수 없는 줄은 건너뛴다. 차례는 파일 그대로(마운트한 차례).
pub fn mountinfo(text: &str) -> Vec<Mount> {
    text.lines().filter_map(mount_line).collect()
}

fn mount_line(line: &str) -> Option<Mount> {
    let (head, tail) = line.split_once(" - ")?;
    let head: Vec<&str> = head.split(' ').collect();
    let tail: Vec<&str> = tail.split(' ').collect();
    let (major, minor) = head.get(2)?.split_once(':')?;
    let ro = |opts: Option<&&str>| opts.is_some_and(|o| o.split(',').any(|x| x == "ro"));
    Some(Mount {
        major: major.parse().ok()?,
        minor: minor.parse().ok()?,
        mountpoint: unescape_octal(head.get(4)?),
        fstype: tail.first()?.to_string(),
        source: unescape_octal(tail.get(1)?),
        read_only: ro(head.get(5)) || ro(tail.get(2)),
    })
}

/// mountinfo의 `\040`(공백) 같은 8진 풀기
fn unescape_octal(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 3 < b.len()
            && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c))
        {
            out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `/proc/stat` 첫 줄의 CPU 시간(모든 코어 합, 틱)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CpuTimes {
    /// user..steal 합
    pub total: u64,
    /// idle + iowait
    pub idle: u64,
}

/// `/proc/stat` → (전체 CPU 시간, 코어 수)
pub fn proc_stat(text: &str) -> Option<(CpuTimes, usize)> {
    let mut times = None;
    let mut cpus = 0;
    for line in text.lines() {
        let mut parts = line.split_ascii_whitespace();
        match parts.next() {
            Some("cpu") => {
                // user nice system idle iowait irq softirq steal (guest는 user에 이미 듦)
                let v: Vec<u64> = parts.take(8).map_while(|x| x.parse().ok()).collect();
                if v.len() < 4 {
                    return None;
                }
                times = Some(CpuTimes {
                    total: v.iter().sum(),
                    idle: v[3] + v.get(4).copied().unwrap_or(0),
                });
            }
            Some(name) if name.starts_with("cpu") && name[3..].parse::<u32>().is_ok() => cpus += 1,
            _ => {}
        }
    }
    Some((times?, cpus.max(1)))
}

/// 두 표본 사이 CPU 사용률(0–100). 사이가 0이면 0.
pub fn cpu_percent(prev: CpuTimes, now: CpuTimes) -> f64 {
    let total = now.total.saturating_sub(prev.total);
    let idle = now.idle.saturating_sub(prev.idle);
    if total == 0 {
        return 0.0;
    }
    round2(100.0 * total.saturating_sub(idle) as f64 / total as f64)
}

pub fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// `/proc/meminfo`(바이트로)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MemInfo {
    pub total: u64,
    pub available: u64,
    pub cached: u64,
    pub swap_total: u64,
    pub swap_free: u64,
}

pub fn meminfo(text: &str) -> MemInfo {
    let mut m = MemInfo::default();
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let mut parts = rest.split_ascii_whitespace();
        let Some(n) = parts.next().and_then(|n| n.parse::<u64>().ok()) else {
            continue;
        };
        let bytes = if parts.next() == Some("kB") {
            n.saturating_mul(1024)
        } else {
            n
        };
        match key {
            "MemTotal" => m.total = bytes,
            "MemAvailable" => m.available = bytes,
            "Cached" => m.cached = bytes,
            "SwapTotal" => m.swap_total = bytes,
            "SwapFree" => m.swap_free = bytes,
            _ => {}
        }
    }
    m
}

/// `/proc/loadavg` → 1·5·15분 부하
pub fn loadavg(text: &str) -> Option<[f64; 3]> {
    let mut parts = text.split_ascii_whitespace().map(|x| x.parse::<f64>().ok());
    Some([parts.next()??, parts.next()??, parts.next()??])
}

/// `/proc/<pid>/stat`의 쓰는 칸
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcStat {
    pub name: String,
    /// utime + stime(틱)
    pub ticks: u64,
    /// 상주 페이지 수
    pub rss_pages: u64,
}

pub fn pid_stat(text: &str) -> Option<ProcStat> {
    // 이름(comm)에 공백·괄호가 들 수 있으므로 첫 '('와 마지막 ')' 사이가 이름이다.
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let name = text.get(open + 1..close)?.to_string();
    let rest: Vec<&str> = text.get(close + 1..)?.split_ascii_whitespace().collect();
    let num = |i: usize| rest.get(i).and_then(|x| x.parse::<u64>().ok());
    Some(ProcStat {
        name,
        ticks: num(11)? + num(12)?,
        rss_pages: num(21)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_release_is_parsed() {
        let m = os_release(
            r#"PRETTY_NAME="Ubuntu 24.04.1 LTS"
NAME="Ubuntu"
VERSION_ID="24.04"
VERSION="24.04.1 LTS (Noble Numbat)"
ID=ubuntu
ID_LIKE=debian
# comment
BAD LINE
HOME_URL='https://www.ubuntu.com/'
QUOTED="a \"b\" \\c"
"#,
        );
        assert_eq!(m["ID"], "ubuntu");
        assert_eq!(m["PRETTY_NAME"], "Ubuntu 24.04.1 LTS");
        assert_eq!(m["VERSION"], "24.04.1 LTS (Noble Numbat)");
        assert_eq!(m["HOME_URL"], "https://www.ubuntu.com/");
        assert_eq!(m["QUOTED"], "a \"b\" \\c");
        assert!(!m.contains_key("BAD LINE"));
    }

    const MOUNTINFO: &str = "\
22 1 252:1 / / rw,relatime shared:1 - ext4 /dev/vda1 rw
23 22 0:21 / /proc rw,nosuid shared:12 - proc proc rw
24 22 0:22 / /sys rw,nosuid shared:7 - sysfs sysfs rw
25 22 0:5 / /dev rw,nosuid shared:2 - devtmpfs udev rw,size=4096k
30 22 252:15 / /boot/efi rw,relatime shared:3 - vfat /dev/vda15 rw,fmask=0077
31 22 7:0 / /snap/core/1 ro,nodev,relatime shared:4 - squashfs /dev/loop0 ro
32 22 0:40 / /mnt/nfs rw shared:5 - nfs4 server:/export rw
33 22 252:16 / /srv/my\\040data rw shared:6 - xfs /dev/vdb rw
34 22 0:41 / /run/user/1000 rw shared:8 - tmpfs tmpfs rw
35 22 0:42 / /home/u/fuse rw shared:9 - fuse.sshfs /dev/fuse rw
garbage line
";

    #[test]
    fn mountinfo_is_parsed_and_filtered() {
        let m = mountinfo(MOUNTINFO);
        assert_eq!(m.len(), 10);
        assert_eq!(
            m[0],
            Mount {
                major: 252,
                minor: 1,
                mountpoint: "/".into(),
                fstype: "ext4".into(),
                source: "/dev/vda1".into(),
                read_only: false,
            }
        );
        let disk: Vec<&str> = m
            .iter()
            .filter(|m| m.is_disk())
            .map(|m| m.mountpoint.as_str())
            .collect();
        assert_eq!(disk, ["/", "/boot/efi", "/snap/core/1", "/srv/my data"]);
        let frozen: Vec<&str> = m
            .iter()
            .filter(|m| m.freezable())
            .map(|m| m.mountpoint.as_str())
            .collect();
        assert_eq!(frozen, ["/", "/boot/efi", "/srv/my data"]);
    }

    #[test]
    fn octal_escapes_at_the_end_and_broken_ones() {
        assert_eq!(unescape_octal("/a\\040"), "/a ");
        assert_eq!(unescape_octal("/a\\04"), "/a\\04");
        assert_eq!(unescape_octal("/a\\134b"), "/a\\b");
    }

    #[test]
    fn proc_stat_and_cpu_percent() {
        let a = "cpu  100 0 100 700 100 0 0 0 0 0\ncpu0 50 0 50 350 50 0 0 0 0 0\ncpu1 50 0 50 350 50 0 0 0 0 0\nintr 1 2\nctxt 9\n";
        let b = "cpu  250 0 150 800 100 0 0 0 0 0\ncpu0 1 1 1 1\ncpu1 1 1 1 1\n";
        let (ta, n) = proc_stat(a).unwrap();
        assert_eq!(n, 2);
        assert_eq!(
            ta,
            CpuTimes {
                total: 1000,
                idle: 800
            }
        );
        let (tb, _) = proc_stat(b).unwrap();
        // 300틱 지남, 그중 idle 100 → 66.67%
        assert_eq!(cpu_percent(ta, tb), 66.67);
        assert_eq!(cpu_percent(tb, tb), 0.0);
        assert!(proc_stat("intr 1\n").is_none());
        assert!(proc_stat("cpu 1 2\n").is_none());
    }

    #[test]
    fn meminfo_and_loadavg() {
        let m = meminfo(
            "MemTotal:        4028624 kB\nMemFree:  100 kB\nMemAvailable:    3000000 kB\nBuffers: 1 kB\nCached:  512 kB\nSwapCached: 7 kB\nSwapTotal: 1024 kB\nSwapFree: 1000 kB\nHugePages_Total: 0\n",
        );
        assert_eq!(
            m,
            MemInfo {
                total: 4028624 * 1024,
                available: 3000000 * 1024,
                cached: 512 * 1024,
                swap_total: 1024 * 1024,
                swap_free: 1000 * 1024,
            }
        );
        assert_eq!(
            loadavg("0.52 0.58 0.59 2/394 12345\n"),
            Some([0.52, 0.58, 0.59])
        );
        assert_eq!(loadavg("0.5"), None);
    }

    #[test]
    fn pid_stat_handles_odd_names() {
        let s = "4321 (my (odd) name) S 1 4321 4321 0 -1 4194560 100 0 0 0 25 15 0 0 20 0 1 0 12345 1000000 300 18446744073709551615";
        let p = pid_stat(s).unwrap();
        assert_eq!(p.name, "my (odd) name");
        assert_eq!(p.ticks, 40);
        assert_eq!(p.rss_pages, 300);
        assert!(pid_stat("1 (x) S 1").is_none());
    }
}
