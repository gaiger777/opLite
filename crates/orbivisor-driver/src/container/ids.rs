//! 컨테이너가 쓰는 노드 UID·GID 범위. 컨테이너의 0번부터 65535번이 노드에서는 아무 권한 없는 이 범위다. 디스크에는 0부터 적히므로
//! (idmap 마운트) 켤 때마다 달라도 된다.

use std::collections::BTreeSet;

/// 컨테이너 하나가 쓰는 UID 수
pub const UID_COUNT: u32 = 65536;

const FIRST: u32 = 1_000_000;
/// systemd가 컨테이너에 쓰라고 정한 범위의 끝
const LAST: u32 = 1_879_048_191 - UID_COUNT;

/// 이 노드에서 이미 쓰는 UID·GID 구간(끝은 빼고)
#[derive(Debug, Clone, Default)]
pub struct UidRanges {
    taken: Vec<(u64, u64)>,
}

impl UidRanges {
    /// 이 노드의 `/etc/subuid`·`/etc/subgid`·`/etc/passwd`·`/etc/group`
    pub fn of_host() -> Self {
        let read = |files: [&str; 2]| {
            files
                .map(|f| std::fs::read_to_string(f).unwrap_or_default())
                .join("\n")
        };
        Self::parse(
            &read(["/etc/subuid", "/etc/subgid"]),
            &read(["/etc/passwd", "/etc/group"]),
        )
    }

    /// `sub`은 `이름:시작:개수`, `ids`는 셋째 칸이 번호인 줄들
    fn parse(sub: &str, ids: &str) -> Self {
        let number = |line: &str, n: usize| line.split(':').nth(n)?.trim().parse::<u64>().ok();
        let ranges = sub.lines().filter_map(|l| {
            let start = number(l, 1)?;
            Some((start, start + number(l, 2)?))
        });
        let single = ids.lines().filter_map(|l| {
            let id = number(l, 2)?;
            Some((id, id + 1))
        });
        Self {
            taken: ranges.chain(single).collect(),
        }
    }

    /// 컨테이너를 켤 때와 반대쪽 끝에서 고른 자리. 이미지를 푸는 동안만 쓴다(디스크에는 0부터 적힌다).
    pub fn for_unpacking(&self) -> Option<u32> {
        let steps = (LAST - FIRST - 1) / UID_COUNT;
        (0..=steps)
            .rev()
            .map(|n| FIRST + n * UID_COUNT)
            .find(|&base| self.is_free(base))
    }

    fn is_free(&self, base: u32) -> bool {
        let (start, end) = (u64::from(base), u64::from(base) + u64::from(UID_COUNT));
        self.taken
            .iter()
            .all(|&(from, to)| to <= start || end <= from)
    }

    /// 노드가 쓰는 구간과 `used`(다른 컨테이너의 첫 UID)를 피한 첫 자리
    pub fn allocate(&self, used: &BTreeSet<u32>) -> Option<u32> {
        (FIRST..LAST)
            .step_by(UID_COUNT as usize)
            .find(|&base| self.is_free(base) && used.iter().all(|&u| base.abs_diff(u) >= UID_COUNT))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thousand_containers_never_overlap() {
        let ranges = UidRanges::default();
        let mut used = BTreeSet::new();
        for _ in 0..1000 {
            let base = ranges.allocate(&used).unwrap();
            assert!(base >= 1_000_000);
            assert!(used.insert(base));
        }
        let bases: Vec<_> = used.iter().collect();
        assert!(bases.windows(2).all(|w| w[1] - w[0] >= UID_COUNT));
    }

    /// podman 같은 다른 프로그램의 범위와 노드 사용자는 건너뛴다.
    #[test]
    fn ranges_of_the_node_are_skipped() {
        let ranges = UidRanges::parse(
            "core:524288:65536\n# 주석\nbig:1000000:200000\nbad:x:y\n",
            "root:x:0:0::/root:/bin/sh\nldap:x:1300000:100::/:/bin/sh\ngrp:x:1450000:a,b\n",
        );
        let mut used = BTreeSet::new();
        for _ in 0..20 {
            let base = u64::from(ranges.allocate(&used).unwrap());
            let end = base + u64::from(UID_COUNT);
            assert!(base >= 1_200_000, "{base}");
            for id in [1_300_000, 1_450_000] {
                assert!(!(base..end).contains(&id), "{base}");
            }
            used.insert(base as u32);
        }
    }

    /// 자리가 없으면 겹치게 주지 않는다.
    #[test]
    fn a_full_node_gives_nothing() {
        let ranges = UidRanges::parse("all:0:4294967295\n", "");
        assert_eq!(ranges.allocate(&BTreeSet::new()), None);
    }

    #[test]
    fn unpacking_uses_the_far_end() {
        let ranges = UidRanges::parse("top:1878900000:200000\n", "");
        let base = ranges.for_unpacking().unwrap();
        assert!(base > 1_800_000_000 && u64::from(base) + u64::from(UID_COUNT) <= 1_878_900_000);
        let full = UidRanges::parse("all:0:4294967295\n", "");
        assert_eq!(full.for_unpacking(), None);
    }
}
