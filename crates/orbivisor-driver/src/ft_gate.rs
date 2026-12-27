//! FT VM의 tap 막기(계획 177 §6). QEMU와 상관없이 노드 커널이 막으므로, 데몬이나 QEMU가 멈춰도 진 쪽이 밖으로 말하지 못한다.
//!
//! COLO가 견주어 내보내는 것은 IPv4뿐이다. 그래서 연 tap에서도 손님이 보내는 것은 IPv4와 ARP만 지나가고, 짝이 있는 동안의 ARP는
//! 데몬이 계속 새로 고치는 시간제한 집합 `alive`에 그 tap이 있을 때만 지나간다.

use std::time::Duration;

use async_trait::async_trait;

use crate::firewall::safe_ifname;
use crate::{DriverError, Firewall, Nft};

/// 새로 고침이 이만큼 끊기면 커널이 ARP를 막는다.
pub const ALIVE: Duration = Duration::from_secs(2);
const TABLE: &str = "netdev orbivisor_ft";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// 두 방향 모두 버린다.
    Closed,
    /// 짝과 함께 도는 주. ARP는 새로 고치는 동안만 나간다.
    Paired,
    /// 이 노드만 돌린다. 데몬이 없어도 그대로 열려 있다.
    Open,
}

#[async_trait]
pub trait FtGate: Send + Sync + std::fmt::Debug {
    /// tap의 규칙을 한 번에 갈아 끼운다. tap이 있어야 하고, 켜기 전에 부른다.
    async fn set(&self, tap: &str, gate: Gate) -> Result<(), DriverError>;
    /// [`Gate::Paired`]인 tap들의 ARP를 지금부터 `keep` 동안 살려 둔다.
    async fn refresh(&self, taps: &[String], keep: Duration) -> Result<(), DriverError>;
    async fn remove(&self, tap: &str) -> Result<(), DriverError>;
}

#[async_trait]
impl FtGate for Nft {
    async fn set(&self, tap: &str, gate: Gate) -> Result<(), DriverError> {
        self.apply(&set_rules(checked(tap)?, gate)).await
    }

    async fn refresh(&self, taps: &[String], keep: Duration) -> Result<(), DriverError> {
        let taps: Vec<&str> = taps.iter().map(|t| checked(t)).collect::<Result<_, _>>()?;
        if taps.is_empty() {
            return Ok(());
        }
        self.apply(&refresh_rules(&taps, keep)).await
    }

    async fn remove(&self, tap: &str) -> Result<(), DriverError> {
        let tap = checked(tap)?;
        let mut out = table() + &forget(&format!("\"{tap}\""));
        for dir in ["in", "out"] {
            let chain = format!("chain {TABLE} {tap}_{dir}");
            out.push_str(&format!("add {chain}\nflush {chain}\ndelete {chain}\n"));
        }
        self.apply(&out).await
    }
}

fn checked(tap: &str) -> Result<&str, DriverError> {
    if safe_ifname(tap) {
        Ok(tap)
    } else {
        Err(DriverError::InvalidSpec(format!("bad tap name {tap:?}")))
    }
}

fn table() -> String {
    format!("add table {TABLE}\nadd set {TABLE} alive {{ type ifname; flags timeout; }}\n")
}

/// 집합에서 뺀다. 먼저 넣어 두면 없던 것이어도 실패하지 않는다.
fn forget(taps: &str) -> String {
    format!("add element {TABLE} alive {{ {taps} }}\ndelete element {TABLE} alive {{ {taps} }}\n")
}

/// 있는 원소에 다시 넣는 것은 옛 커널에서 시간을 늘리지 않으므로 뺐다 넣는다. 한 묶음이라 그 사이가 보이지 않는다.
fn refresh_rules(taps: &[&str], keep: Duration) -> String {
    let list = |after: &str| {
        let taps = taps.iter().map(|t| format!("\"{t}\"{after}"));
        taps.collect::<Vec<_>>().join(", ")
    };
    let timed = list(&format!(" timeout {}s", keep.as_secs()));
    table() + &forget(&list("")) + &format!("add element {TABLE} alive {{ {timed} }}\n")
}

/// `_in`은 손님이 보내는 쪽(tap의 ingress), `_out`은 손님이 받는 쪽(egress)이다.
fn set_rules(tap: &str, gate: Gate) -> String {
    let mut out = table();
    for (dir, hook) in [("in", "ingress"), ("out", "egress")] {
        let chain = format!("chain {TABLE} {tap}_{dir}");
        out.push_str(&format!(
            "add {chain} {{ type filter hook {hook} device \"{tap}\" priority 0; }}\nflush {chain}\n"
        ));
    }
    let rule = |dir: &str, rule: &str| format!("add rule {TABLE} {tap}_{dir} {rule}\n");
    // 0x8035(RARP)는 QEMU가 손님이 이 노드로 옮겨 왔음을 스위치에 알리는 것이라 ARP와 같이 다룬다.
    match gate {
        Gate::Closed => {
            out.push_str(&forget(&format!("\"{tap}\"")));
            out.push_str(&(rule("in", "drop") + &rule("out", "drop")));
        }
        Gate::Paired | Gate::Open => {
            let paired = gate == Gate::Paired;
            let alive = if paired { " iifname @alive" } else { "" };
            for ether in ["ether type", "ether type 8021q vlan type"] {
                out.push_str(&rule("in", &format!("{ether} ip accept")));
                out.push_str(&rule(
                    "in",
                    &format!("{ether} {{ arp, 0x8035 }}{alive} accept"),
                ));
                out.push_str(&rule("out", &format!("{ether} ip6 drop")));
            }
            out.push_str(&rule("in", "drop"));
            out.push_str(&match paired {
                true => refresh_rules(&[tap], ALIVE),
                false => forget(&format!("\"{tap}\"")),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_name_only_this_tap() {
        let closed = set_rules("opab12n0", Gate::Closed);
        let paired = set_rules("opab12n0", Gate::Paired);
        let open = set_rules("opab12n0", Gate::Open);
        for rules in [&closed, &paired, &open] {
            assert!(rules.contains("hook ingress device \"opab12n0\""));
            assert!(rules.contains("hook egress device \"opab12n0\""));
        }
        assert!(!closed.contains("accept"), "{closed}");
        // 연 순간의 GARP가 나가도록 집합에도 함께 넣고, 닫으면 뺀다.
        let last = |rules: &str| {
            rules
                .lines()
                .rfind(|l| l.contains(" element "))
                .map(|l| l[..3].to_string())
        };
        assert_eq!(last(&paired).as_deref(), Some("add"));
        assert_eq!(last(&open).as_deref(), Some("del"));
        // 짝이 없으면 데몬이 새로 고치지 않아도 ARP가 나간다.
        assert!(paired.contains("@alive") && !open.contains("@alive"));
        assert_eq!(last(&closed).as_deref(), Some("del"));
        assert_eq!(
            refresh_rules(&["opa0", "opb0"], ALIVE)
                .matches("\"opb0\"")
                .count(),
            3
        );
        assert!(refresh_rules(&["opa0"], ALIVE).contains("\"opa0\" timeout 2s"));
    }

    #[tokio::test]
    async fn a_name_that_is_not_a_tap_is_refused() {
        let gate = Nft::default();
        for bad in ["", "eth0\" drop", "a b", "waytoolongtapname0"] {
            assert!(matches!(
                gate.set(bad, Gate::Open).await,
                Err(DriverError::InvalidSpec(_))
            ));
        }
    }
}
