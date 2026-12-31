//! 디스크 쓰기의 판정(계획 203 §3.1). 노드가 1분마다 VM의 쓴 양·읽은 양과, 많이 썼으면 새로 쓴 조각의 표본 가운데 눌리지 않는 몫을
//! [`WriteGuard`]에 넣는다. 암호화는 (1) 평소보다 훨씬 많이 쓰고 (2) 쓴 것이 거의 눌리지 않으며 (3) 그만큼 읽는다. 내려받기와
//! 복원은 읽지 않고, 데이터베이스 적재는 눌리고, 원래 눌리지 않는 것을 쓰는 VM(미디어)은 판정하지 않는다.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

const MIB: u64 = 1 << 20;

/// 1분에 이보다 적게 쓰면 표본을 읽지 않는다(대부분의 VM은 여기서 끝난다).
pub const QUIET_BYTES: u64 = 32 * MIB;
/// 1분에 적어도 이만큼은 써야 의심이다.
pub const MIN_BYTES: u64 = 256 * MIB;
/// 평소(95번째 백분위)의 몇 배부터 의심인가
pub const FACTOR: u64 = 4;
/// 새로 쓴 조각 가운데 눌리지 않는 몫(%)이 이 이상이면 의심이다.
pub const INCOMPRESSIBLE: u8 = 90;
/// 평소에도 눌리지 않는 몫이 이보다 크면 판정하지 않는다(%).
pub const MAX_USUAL_INCOMPRESSIBLE: u8 = 60;
/// 이만큼(분) 이어져야 의심이다.
pub const STREAK: usize = 3;
/// 배운 분이 이보다 적으면 판정하지 않는다.
pub const LEARN_MINUTES: u32 = 60;
/// 이만큼(분) 배우면 모두 반으로 줄인다(지난 한두 주를 본다).
const FORGET_MINUTES: u32 = 7 * 1440;
/// 눌리지 않는 몫의 평소를 말하려면 재야 하는 분
const MIN_SHARES: u32 = 10;

/// 1분 동안 본 것
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Minute {
    pub written: u64,
    pub read: u64,
    /// 새로 쓴 조각의 표본 가운데 눌리지 않는 몫(%). 적게 썼거나 재지 못했으면 없다.
    pub incompressible: Option<u8>,
}

/// 암호화처럼 보인 쓰기
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WriteSignal {
    /// 1분에 쓴 바이트(이어진 분들의 평균)
    pub written_bytes: u64,
    pub read_bytes: u64,
    /// 새로 쓴 조각 가운데 눌리지 않는 몫(%)
    pub incompressible: u8,
    /// 평소 1분에 쓰는 바이트(95번째 백분위)
    pub usual_bytes: u64,
    /// 평소의 눌리지 않는 몫(%). 많이 쓴 적이 드물면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub usual_incompressible: Option<u8>,
}

impl WriteSignal {
    pub fn reason(&self) -> String {
        let usual = match self.usual_incompressible {
            Some(p) => format!(", usually {p}%"),
            None => String::new(),
        };
        format!(
            "{} MiB rewritten per minute (usually up to {} MiB) and {}% of it does not compress{usual}",
            self.written_bytes / MIB,
            self.usual_bytes / MIB,
            self.incompressible
        )
    }
}

/// 이 VM을 지금 판정할 수 있는가
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum WriteWatch {
    /// 평소를 배우는 중(`minutes`/60분)
    Learning {
        minutes: u32,
    },
    Watching,
    /// 평소에도 눌리지 않는 데이터를 쓰는 VM이라 쓰기로는 가려내지 못한다.
    NotAssessed {
        incompressible: u8,
    },
}

/// 노드가 VM 하나를 보고 배운 것. 화면이 상태를 읽고, VM이 옮겨 가면 새 노드가 평소를 이어받는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchRecord {
    pub vm: Uuid,
    /// 마지막으로 본 시각(유닉스 초)
    pub at: u64,
    pub watch: WriteWatch,
    pub baseline: Baseline,
    /// 미끼 파일. 정책이 쓰지 않으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decoys: Option<DecoyWatch>,
    /// 게스트에 둔 미끼가 있다. 에이전트가 답하지 않는 동안에도 나중에 치울 것을 잊지 않는다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub decoys_left: bool,
    /// 미끼가 모두 온전했던 마지막 시각(유닉스 초)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decoys_intact_at: Option<u64>,
}

/// 게스트의 미끼 파일 상태
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum DecoyWatch {
    Placed {
        files: u32,
    },
    /// 두지 못한 까닭(영어 한 줄)
    Unavailable {
        reason: String,
    },
}

/// VM의 평소. 분마다의 쓴 양은 2의 거듭제곱 칸, 눌리지 않는 몫은 10% 칸의 도수다(크기가 정해져 있다).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Baseline {
    /// 0번은 [`QUIET_BYTES`] 아래, `i`번은 `QUIET_BYTES << (i-1)`부터 그 두 배까지
    bytes: [u32; 20],
    shares: [u32; 10],
}

impl Baseline {
    fn learn(&mut self, m: &Minute) {
        let bucket = match m.written / QUIET_BYTES {
            0 => 0,
            n => (n.ilog2() as usize + 1).min(self.bytes.len() - 1),
        };
        self.bytes[bucket] += 1;
        if let Some(p) = m.incompressible {
            self.shares[usize::from(p / 10).min(9)] += 1;
        }
        if self.minutes() >= FORGET_MINUTES {
            self.bytes.iter_mut().for_each(|n| *n /= 2);
            self.shares.iter_mut().for_each(|n| *n /= 2);
        }
    }

    pub fn minutes(&self) -> u32 {
        self.bytes.iter().sum()
    }

    /// 분마다 쓴 양의 95번째 백분위가 든 칸의 위 끝
    fn usual_bytes(&self) -> u64 {
        let rank = u64::from(self.minutes()) * 95 / 100;
        let mut seen = 0;
        for (i, n) in self.bytes.iter().enumerate() {
            seen += u64::from(*n);
            if seen > rank {
                return QUIET_BYTES << i;
            }
        }
        QUIET_BYTES
    }

    /// 눌리지 않는 몫의 중앙값이 든 칸의 가운데(%)
    fn usual_share(&self) -> Option<u8> {
        let total: u32 = self.shares.iter().sum();
        if total < MIN_SHARES {
            return None;
        }
        let mut seen = 0;
        let mid = self.shares.iter().position(|n| {
            seen += n;
            seen * 2 > total
        });
        mid.map(|i| i as u8 * 10 + 5)
    }
}

/// VM 하나의 판정 상태(노드의 메모리)
#[derive(Debug, Clone, Default)]
pub struct WriteGuard {
    baseline: Baseline,
    /// 이어진 의심스러운 분들. 평소로 배우지 않고 들고 있다.
    streak: Vec<Minute>,
}

impl WriteGuard {
    pub fn new(baseline: Baseline) -> Self {
        Self {
            baseline,
            streak: Vec::new(),
        }
    }

    pub fn baseline(&self) -> &Baseline {
        &self.baseline
    }

    pub fn watch(&self) -> WriteWatch {
        let minutes = self.baseline.minutes();
        match self.baseline.usual_share() {
            _ if minutes < LEARN_MINUTES => WriteWatch::Learning { minutes },
            Some(p) if p > MAX_USUAL_INCOMPRESSIBLE => {
                WriteWatch::NotAssessed { incompressible: p }
            }
            _ => WriteWatch::Watching,
        }
    }

    /// 1분을 넣는다. 의심스러운 분이 [`STREAK`]개 이어지면 신호다. `tolerated`는 사람이 오탐으로 닫은 양이다.
    pub fn observe(&mut self, m: Minute, tolerated: u64) -> Option<WriteSignal> {
        // 많이 썼는데 재지 못한 분(백업 중)은 이어짐을 끊지도 늘리지도 않는다.
        if m.written >= QUIET_BYTES && m.incompressible.is_none() {
            return None;
        }
        let usual = self.baseline.usual_bytes();
        let least = (usual.saturating_mul(FACTOR)).max(MIN_BYTES).max(tolerated);
        let suspicious = self.watch() == WriteWatch::Watching
            && m.written > least
            && m.read >= m.written / 2
            && m.incompressible.is_some_and(|p| p >= INCOMPRESSIBLE);
        if !suspicious {
            for past in std::mem::take(&mut self.streak) {
                self.baseline.learn(&past);
            }
            self.baseline.learn(&m);
            return None;
        }
        self.streak.push(m);
        if self.streak.len() < STREAK {
            return None;
        }
        // 신호를 낸 분들은 평소가 아니므로 배우지 않는다.
        let minutes = std::mem::take(&mut self.streak);
        let mean = |f: fn(&Minute) -> u64| minutes.iter().map(f).sum::<u64>() / STREAK as u64;
        Some(WriteSignal {
            written_bytes: mean(|m| m.written),
            read_bytes: mean(|m| m.read),
            incompressible: mean(|m| u64::from(m.incompressible.unwrap_or(0))) as u8,
            usual_bytes: usual,
            usual_incompressible: self.baseline.usual_share(),
        })
    }

    /// 의심스러운 분이 이어지고 있는가(에이전트가 꺼지는지 볼 때)
    pub fn is_alert(&self) -> bool {
        !self.streak.is_empty()
    }
}
