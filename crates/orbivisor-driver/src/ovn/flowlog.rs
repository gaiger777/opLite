//! 흐름 관측(계획 89-4)의 chassis 쪽: ovn-controller가 ACL 기록(`acl_log` 모듈)을 로그 파일에 쓰게 하기와, 기록 ACL 상한
//! 미터(`fair` — chassis에서는 ACL마다 `<NB 이름>__<ACL uuid>`)가 버린 패킷 수 읽기. 출력 해석은 순수 함수(고정물은 실험실
//! OVN 26.03·OVS 3.5의 실제 출력).

use std::collections::BTreeSet;

use super::host::{OvnError, OvnHost};
use crate::ceph::runner::Cmd;

/// `vlog/set` 인자: `acl_log` 모듈을 로그 파일에 info로(배포판 설정이 파일 수준을 낮췄어도 기록 줄이 파일에 남게)
pub const ACL_LOG_VLOG: &str = "acl_log:file:info";

/// `ovn-appctl -t ovn-controller meter-table-list` 출력(`<이름>: <OpenFlow 미터 id>` 줄)에서 NB 미터 `meter`의 id들 —
/// 이름이 그것이거나 `fair` 미터의 `<이름>__…`인 것
pub fn meter_ids(text: &str, meter: &str) -> BTreeSet<u32> {
    let fair = format!("{meter}__");
    text.lines()
        .filter_map(|l| l.trim().rsplit_once(": "))
        .filter(|(name, _)| *name == meter || name.starts_with(&fair))
        .filter_map(|(_, id)| id.trim().parse().ok())
        .collect()
}

/// `ovs-ofctl -O OpenFlow15 meter-stats br-int` 출력에서 미터 `ids`의 띠(`drop`)가 버린 패킷 합. 모르는 줄은 건너뛴다.
pub fn meter_band_drops(text: &str, ids: &BTreeSet<u32>) -> u64 {
    let mut current: Option<u32> = None;
    let mut total = 0u64;
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("meter:") {
            current = rest
                .split_whitespace()
                .next()
                .and_then(|id| id.parse().ok());
            continue;
        }
        if !current.is_some_and(|id| ids.contains(&id)) {
            continue;
        }
        // 띠 줄: `<n>: packet_count:<p> byte_count:<b>`
        if let Some((band, rest)) = line.split_once(": ")
            && band.bytes().all(|c| c.is_ascii_digit())
            && !band.is_empty()
        {
            total += rest
                .split_whitespace()
                .find_map(|kv| kv.strip_prefix("packet_count:"))
                .and_then(|p| p.parse::<u64>().ok())
                .unwrap_or(0);
        }
    }
    total
}

impl OvnHost {
    /// ovn-controller가 ACL 기록을 로그 파일에 info로 쓰게 한다(멱등 — SDN 에이전트가 시작·차례마다 부른다).
    ///
    /// 그다음 `vlog/reopen`: 로그 파일이 돌려졌는데(logrotate) ovn-controller가 지운 옛 파일에 계속 쓰면 수집기가 읽는
    /// 새 파일은 비어 있다 — 실험실(Rocky 10, `ovn26.03`)에서 배포판 logrotate의 postrotate `vlog/reopen`이 듣지 않아
    /// ovn-controller가 `ovn-controller.log-<날짜> (deleted)`에 쓰고 있었다(계획 89-9). OVS의 reopen은 같은 파일(장치·inode)이면
    /// 아무것도 하지 않으므로 차례마다 불러도 된다.
    pub async fn ensure_acl_log(&self) -> Result<(), OvnError> {
        self.run_ok(&Cmd::new(
            "ovn-appctl",
            &["-t", "ovn-controller", "vlog/set", ACL_LOG_VLOG],
        ))
        .await?;
        self.run_ok(&Cmd::new(
            "ovn-appctl",
            &["-t", "ovn-controller", "vlog/reopen"],
        ))
        .await
        .map(|_| ())
    }

    /// 이 chassis에서 NB 미터 `meter`(기록 상한)의 띠가 지금까지 버린 패킷 합(ovn-controller·OVS가 다시 시작하면 0부터).
    /// 그 미터가 아직 없으면 0.
    pub async fn meter_drops(&self, meter: &str) -> Result<u64, OvnError> {
        let table = self
            .run_ok(&Cmd::new(
                "ovn-appctl",
                &["-t", "ovn-controller", "meter-table-list"],
            ))
            .await?;
        let ids = meter_ids(&String::from_utf8_lossy(&table.stdout), meter);
        if ids.is_empty() {
            return Ok(0);
        }
        let stats = self
            .run_ok(&Cmd::new(
                "ovs-ofctl",
                &["-O", "OpenFlow15", "meter-stats", "br-int"],
            ))
            .await?;
        Ok(meter_band_drops(
            &String::from_utf8_lossy(&stats.stdout),
            &ids,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = include_str!("fixtures/meter-table-list.txt");
    const STATS: &str = include_str!("fixtures/meter-stats.txt");

    #[test]
    fn fair_meters_are_found_by_their_nb_name() {
        assert_eq!(
            meter_ids(TABLE, "orbivisor_flowlog"),
            BTreeSet::from([1, 2, 3, 4, 5])
        );
        assert!(meter_ids(TABLE, "orbivisor").is_empty());
        assert!(meter_ids(TABLE, "other").is_empty());
        assert_eq!(
            meter_ids("plain: 7\nplain__x: 8\nplainer: 9\nbroken: x\n", "plain"),
            BTreeSet::from([7, 8])
        );
    }

    #[test]
    fn band_drops_add_up_for_our_meters_only() {
        let ids = meter_ids(TABLE, "orbivisor_flowlog");
        assert_eq!(meter_band_drops(STATS, &ids), 697 * 2);
        assert_eq!(meter_band_drops(STATS, &BTreeSet::from([5])), 697);
        assert_eq!(meter_band_drops(STATS, &BTreeSet::from([4])), 0);
        assert_eq!(meter_band_drops("", &ids), 0);
        assert_eq!(
            meter_band_drops("garbage\nmeter:x\n0: packet_count:9\n", &ids),
            0
        );
    }
}
