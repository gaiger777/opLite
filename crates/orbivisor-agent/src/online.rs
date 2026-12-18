//! 핫플러그로 들어온 vCPU·메모리 켜기(계획 129, Linux). 호스트가 실행 중인 VM에 vCPU(ACPI)나 메모리(virtio-mem)를 더하면
//! 커널은 장치를 만들지만 켜는 것(online)은 udev 규칙이나 커널 기본값(`auto_online_blocks`)에 맡긴다 — 둘 다 없는 게스트는
//! 더한 자원을 쓰지 못하고, virtio-mem은 켜지 않은 블록이 있으면 더 꽂지도 않는다. [`Watcher`]가 sysfs를 2초마다 보고:
//!
//! - **새로 나타난** 꺼진 CPU(`cpu/cpuN/online` = 0)를 켠다. 에이전트가 뜰 때 이미 꺼져 있던 CPU는 건드리지 않는다
//!   (`maxcpus=`·`nosmt`·사람이 끈 것). 알던 CPU가 꺼져도 두고(호스트가 떼는 중이면 커널이 끈 것), 사라졌다 다시 나타나면
//!   새것이다.
//! - 꺼진 메모리 블록(`memory/memoryN/state` = offline)을 켠다. 부팅 메모리는 커널이 늘 켜므로 뜰 때 꺼진 블록도 핫플러그로
//!   들어온 것이다(에이전트가 부팅 중에 다시 시작한 때만 사람이 끈 블록일 수 있다). 알던 블록이 꺼지면 두고(떼는 중), 사라졌다
//!   다시 나타나면 새것이다.
//! - 처음 본 꺼진 것은 다음 차례까지 기다린다 — udev 규칙·커널이 먼저 켜게(그것들이 고른 영역을 덮지 않음).
//! - 메모리는 `online_movable`(다시 뗄 수 있음)로 켜되, 옮길 수 있는 메모리가 커널 메모리의 3배를 넘으면(커널의
//!   `auto-movable` 기본 비율 301%와 같은 생각 — 커널 할당이 모자라지 않게) `online`(커널이 고르는 영역)이다.
//!   `online_movable`을 거절하면 `online`으로 다시 해 본다.
//!
//! 정책 `auto_online = false`면 돌지 않는다. 게스트가 보는 것은 [`summary`]가 지표(`orbivisor-metrics`의 `hotplug`)로 알린다.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// Linux sysfs의 시스템 장치 디렉터리
pub const SYSFS: &str = "/sys/devices/system";
/// 살피는 간격
pub const INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);
/// 옮길 수 있는(movable) 메모리를 커널 메모리의 몇 배까지 두나
const MOVABLE_RATIO: u64 = 3;

/// 꺼졌거나 켜진 항목 하나(번호, 켜짐)
type Item = (u32, bool);

fn numbered(dir: &Path, prefix: &str) -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut ids: Vec<u32> = entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().to_str()?.strip_prefix(prefix)?.parse().ok())
        .collect();
    ids.sort_unstable();
    ids
}

fn read_trim(p: &Path) -> Option<String> {
    std::fs::read_to_string(p)
        .ok()
        .map(|s| s.trim().to_string())
}

/// CPU들(번호, 켜짐). `online` 파일이 없는 CPU(대개 cpu0 — 끌 수 없음)는 켜짐이다.
fn cpus(root: &Path) -> Vec<Item> {
    let dir = root.join("cpu");
    numbered(&dir, "cpu")
        .into_iter()
        .map(|n| {
            let online = read_trim(&dir.join(format!("cpu{n}/online")));
            (n, online.as_deref() != Some("0"))
        })
        .collect()
}

/// 메모리 블록들(번호, 켜짐). 상태가 정확히 `offline`인 것만 꺼짐이다(`going-offline`은 떼는 중).
fn blocks(root: &Path) -> Vec<(u32, String)> {
    let dir = root.join("memory");
    numbered(&dir, "memory")
        .into_iter()
        .filter_map(|n| Some((n, read_trim(&dir.join(format!("memory{n}/state")))?)))
        .collect()
}

/// 메모리 블록 크기(`memory/block_size_bytes`, 16진)
fn block_size(root: &Path) -> Option<u64> {
    let text = read_trim(&root.join("memory/block_size_bytes"))?;
    u64::from_str_radix(text.trim_start_matches("0x"), 16).ok()
}

/// 게스트가 보는 vCPU·메모리(지표의 `hotplug`): 켜진·꺼진 CPU 수, 켜진·꺼진 메모리 블록의 바이트. sysfs를 읽지 못하면 None.
pub fn summary(root: &Path) -> Option<Value> {
    let cpus = cpus(root);
    if cpus.is_empty() {
        return None;
    }
    let size = block_size(root).unwrap_or(0);
    let blocks = blocks(root);
    let count = |online: bool| {
        blocks
            .iter()
            .filter(|(_, s)| (s == "online") == online)
            .count() as u64
    };
    Some(json!({
        "cpus_online": cpus.iter().filter(|(_, on)| *on).count(),
        "cpus_offline": cpus.iter().filter(|(_, on)| !*on).count(),
        "memory_online": count(true) * size,
        "memory_offline": count(false) * size,
    }))
}

/// 켠 것 하나(로그용)
#[derive(Debug, PartialEq, Eq)]
pub enum Onlined {
    Cpu(u32),
    /// 블록 번호와 쓴 상태(`online_movable`·`online`)
    Memory(u32, &'static str),
    /// 켜지 못함(무엇, 까닭)
    Failed(String, String),
}

/// sysfs를 살피며 새로 들어온 것을 켠다(모듈 설명).
#[derive(Debug)]
pub struct Watcher {
    root: PathBuf,
    /// 처음 살피기 전이면 None
    known_cpus: Option<BTreeSet<u32>>,
    known_blocks: BTreeSet<u32>,
    /// 지난 차례에 처음 본 꺼진 것(이번에도 꺼져 있으면 켠다)
    waiting_cpus: BTreeSet<u32>,
    waiting_blocks: BTreeSet<u32>,
}

impl Watcher {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            known_cpus: None,
            known_blocks: BTreeSet::new(),
            waiting_cpus: BTreeSet::new(),
            waiting_blocks: BTreeSet::new(),
        }
    }

    /// 한 차례 살피고 켠 것을 돌려준다.
    pub fn tick(&mut self) -> Vec<Onlined> {
        let mut done = Vec::new();
        self.cpus(&mut done);
        self.memory(&mut done);
        done
    }

    fn cpus(&mut self, done: &mut Vec<Onlined>) {
        let now = cpus(&self.root);
        let first = self.known_cpus.is_none();
        let known = self.known_cpus.get_or_insert_with(BTreeSet::new);
        let ids: BTreeSet<u32> = now.iter().map(|(n, _)| *n).collect();
        known.retain(|n| ids.contains(n));
        self.waiting_cpus.retain(|n| ids.contains(n));
        for (n, online) in now {
            if self.waiting_cpus.remove(&n) {
                if !online {
                    let path = self.root.join(format!("cpu/cpu{n}/online"));
                    done.push(match std::fs::write(&path, "1") {
                        Ok(()) => Onlined::Cpu(n),
                        Err(e) => Onlined::Failed(format!("cpu{n}"), e.to_string()),
                    });
                }
                known.insert(n);
            } else if known.insert(n) && !first && !online {
                known.remove(&n);
                self.waiting_cpus.insert(n);
            }
        }
    }

    fn memory(&mut self, done: &mut Vec<Onlined>) {
        let now = blocks(&self.root);
        let ids: BTreeSet<u32> = now.iter().map(|(n, _)| *n).collect();
        self.known_blocks.retain(|n| ids.contains(n));
        self.waiting_blocks.retain(|n| ids.contains(n));
        let Some(size) = block_size(&self.root) else {
            return;
        };
        // 켜진 블록의 영역(`valid_zones`가 Movable이면 옮길 수 있음, 아니면 커널 메모리) — 켤 블록이 있을 때만 센다(큰 VM은
        // 블록이 수천 개다)
        let dir = self.root.join("memory");
        let (mut movable, mut kernel) = (0u64, 0u64);
        let onlining = now
            .iter()
            .any(|(n, s)| s == "offline" && self.waiting_blocks.contains(n));
        for (n, state) in &now {
            if onlining && state == "online" {
                let zone = read_trim(&dir.join(format!("memory{n}/valid_zones")));
                if zone.as_deref() == Some("Movable") {
                    movable += size;
                } else {
                    kernel += size;
                }
            }
        }
        for (n, state) in now {
            let offline = state == "offline";
            if self.waiting_blocks.remove(&n) {
                if offline {
                    let path = dir.join(format!("memory{n}/state"));
                    let movable_ok = movable + size <= kernel.saturating_mul(MOVABLE_RATIO);
                    let first = if movable_ok {
                        "online_movable"
                    } else {
                        "online"
                    };
                    let result = std::fs::write(&path, first).map(|()| first).or_else(|e| {
                        if first == "online_movable" {
                            std::fs::write(&path, "online").map(|()| "online")
                        } else {
                            Err(e)
                        }
                    });
                    match result {
                        Ok(how) => {
                            if how == "online_movable" {
                                movable += size;
                            } else {
                                kernel += size;
                            }
                            done.push(Onlined::Memory(n, how));
                        }
                        Err(e) => done.push(Onlined::Failed(format!("memory{n}"), e.to_string())),
                    }
                }
                self.known_blocks.insert(n);
            } else if !self.known_blocks.contains(&n) {
                if offline {
                    self.waiting_blocks.insert(n);
                } else {
                    self.known_blocks.insert(n);
                }
            }
        }
    }
}

/// 켠 것을 적는 글(표준 오류 → journal)
pub fn describe(o: &Onlined) -> String {
    match o {
        Onlined::Cpu(n) => format!("onlined hot-added cpu{n}"),
        Onlined::Memory(n, how) => format!("onlined hot-added memory block memory{n} ({how})"),
        Onlined::Failed(what, why) => format!("cannot online hot-added {what}: {why}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 가짜 sysfs: CPU(번호, online 파일 내용 — None이면 파일 없음), 메모리 블록(번호, 상태, 영역), 블록 크기 128 MiB
    struct Fake(tempfile::TempDir);

    impl Fake {
        fn new() -> Self {
            let f = Self(tempfile::tempdir().unwrap());
            std::fs::create_dir_all(f.0.path().join("cpu/cpufreq")).unwrap();
            std::fs::create_dir_all(f.0.path().join("memory")).unwrap();
            std::fs::write(f.0.path().join("memory/block_size_bytes"), "8000000\n").unwrap();
            f
        }
        fn root(&self) -> &Path {
            self.0.path()
        }
        fn cpu(&self, n: u32, online: Option<&str>) {
            let d = self.root().join(format!("cpu/cpu{n}"));
            std::fs::create_dir_all(&d).unwrap();
            if let Some(v) = online {
                std::fs::write(d.join("online"), format!("{v}\n")).unwrap();
            }
        }
        fn cpu_state(&self, n: u32) -> String {
            read_trim(&self.root().join(format!("cpu/cpu{n}/online"))).unwrap()
        }
        fn remove_cpu(&self, n: u32) {
            std::fs::remove_dir_all(self.root().join(format!("cpu/cpu{n}"))).unwrap();
        }
        fn block(&self, n: u32, state: &str, zone: &str) {
            let d = self.root().join(format!("memory/memory{n}"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("state"), format!("{state}\n")).unwrap();
            std::fs::write(d.join("valid_zones"), format!("{zone}\n")).unwrap();
        }
        fn block_state(&self, n: u32) -> String {
            read_trim(&self.root().join(format!("memory/memory{n}/state"))).unwrap()
        }
    }

    #[test]
    fn a_hot_added_cpu_is_onlined_on_the_tick_after_it_appears() {
        let f = Fake::new();
        f.cpu(0, None);
        f.cpu(1, Some("1"));
        f.cpu(2, Some("0")); // 뜰 때 이미 꺼짐(maxcpus=·사람) — 건드리지 않는다
        let mut w = Watcher::new(f.root());
        assert!(w.tick().is_empty());
        f.cpu(3, Some("0"));
        assert!(w.tick().is_empty(), "udev gets the first chance");
        assert_eq!(f.cpu_state(3), "0");
        assert_eq!(w.tick(), vec![Onlined::Cpu(3)]);
        assert_eq!(f.cpu_state(3), "1");
        assert_eq!(f.cpu_state(2), "0");
        // 다시 꺼져도(호스트가 떼는 중이면 커널이 끔·사람이 끔) 알던 것이라 두고
        f.cpu(3, Some("0"));
        assert!(w.tick().is_empty() && w.tick().is_empty());
        assert_eq!(f.cpu_state(3), "0");
        // 사라졌다 다시 나타나면 새것이다
        f.remove_cpu(3);
        assert!(w.tick().is_empty());
        f.cpu(3, Some("0"));
        w.tick();
        assert_eq!(w.tick(), vec![Onlined::Cpu(3)]);
    }

    #[test]
    fn a_cpu_that_udev_already_onlined_is_left_alone() {
        let f = Fake::new();
        f.cpu(0, None);
        let mut w = Watcher::new(f.root());
        w.tick();
        f.cpu(1, Some("0"));
        w.tick();
        f.cpu(1, Some("1")); // udev 규칙이 켬
        assert!(w.tick().is_empty());
        f.cpu(1, Some("0"));
        assert!(w.tick().is_empty(), "known now — not onlined again");
    }

    #[test]
    fn offline_memory_is_onlined_movable_while_the_ratio_allows_it() {
        let f = Fake::new();
        f.cpu(0, None);
        // 커널 메모리 2 블록(256 MiB)이면 옮길 수 있는 메모리는 6 블록까지
        f.block(0, "online", "DMA32");
        f.block(1, "online", "Normal");
        f.block(2, "offline", "Movable Normal"); // 뜰 때 꺼진 블록도 핫플러그로 들어온 것이다
        let mut w = Watcher::new(f.root());
        assert!(w.tick().is_empty());
        assert_eq!(w.tick(), vec![Onlined::Memory(2, "online_movable")]);
        assert_eq!(f.block_state(2), "online_movable");
        f.block(2, "online", "Movable");
        for n in 3..=9 {
            f.block(n, "offline", "Movable Normal");
        }
        w.tick();
        let done = w.tick();
        let movable = done
            .iter()
            .filter(|o| matches!(o, Onlined::Memory(_, "online_movable")))
            .count();
        // 2..=7이 옮길 수 있는 6 블록을 채우고 8은 커널 메모리 — 그러면 커널이 3 블록이라 9는 다시 옮길 수 있다
        assert_eq!(movable, 6, "{done:?}");
        assert_eq!(done.len(), 7);
        assert_eq!(f.block_state(8), "online");
        assert_eq!(f.block_state(9), "online_movable");
        // 알던 블록이 꺼지면(virtio-mem이 떼는 중) 두고, going-offline도 두고
        f.block(4, "offline", "Movable");
        f.block(5, "going-offline", "Movable");
        assert!(w.tick().is_empty() && w.tick().is_empty());
    }

    #[test]
    fn the_summary_counts_what_the_guest_sees() {
        let f = Fake::new();
        assert_eq!(summary(f.root()), None, "no cpus — not a Linux sysfs");
        f.cpu(0, None);
        f.cpu(1, Some("1"));
        f.cpu(2, Some("0"));
        f.block(0, "online", "Normal");
        f.block(1, "online", "Movable");
        f.block(2, "offline", "Movable Normal");
        let s = summary(f.root()).unwrap();
        assert_eq!(
            s,
            json!({ "cpus_online": 2, "cpus_offline": 1, "memory_online": 256u64 << 20, "memory_offline": 128u64 << 20 })
        );
    }
}
