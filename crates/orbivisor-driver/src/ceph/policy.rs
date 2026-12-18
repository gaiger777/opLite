//! Ceph 풀의 저장 정책(계획 130-4): 장치 종류·장애 영역별 CRUSH 규칙, 이레이저 코딩 데이터 풀. 이름에 설정을 담아 같은
//! 정책은 같은 규칙·프로필을 다시 쓴다(다시 해도 같은 결과).

use orbivisor_types::ceph::CephFailureDomain;

use super::host::{CephError, CephHost};
use super::json::parse_pool_ls;
use super::runner::Cmd;

/// 이레이저 코딩 풀 `pool`의 데이터 풀 이름(`{pool}-data`)
pub fn data_pool(pool: &str) -> String {
    format!("{pool}-data")
}

/// 장애 영역의 CRUSH 이름
fn domain_name(domain: CephFailureDomain) -> &'static str {
    match domain {
        CephFailureDomain::Host => "host",
        CephFailureDomain::Osd => "osd",
    }
}

/// 복제 풀의 CRUSH 규칙 이름(`opl-rep-ssd-host`, 장치 종류가 없으면 `any`). 기본(장치 종류 없음·호스트)이면 없다 —
/// Ceph의 `replicated_rule`을 그대로 쓴다.
pub fn replicated_rule(class: Option<&str>, domain: CephFailureDomain) -> Option<String> {
    if class.is_none() && domain == CephFailureDomain::Host {
        return None;
    }
    Some(format!(
        "opl-rep-{}-{}",
        class.unwrap_or("any"),
        domain_name(domain)
    ))
}

/// 이레이저 코딩 프로필 이름(`opl-ec-4-2-host`, 장치 종류가 있으면 `-ssd`를 붙인다)
pub fn ec_profile(k: u8, m: u8, class: Option<&str>, domain: CephFailureDomain) -> String {
    let mut name = format!("opl-ec-{k}-{m}-{}", domain_name(domain));
    if let Some(class) = class {
        name.push('-');
        name.push_str(class);
    }
    name
}

/// `ceph osd crush rule dump NAME`의 규칙이 기본 루트(장치 종류가 있으면 `default~CLASS`)에서 장애 영역 `domain`마다 하나씩
/// 고르는지
fn rule_matches(dump: &[u8], class: Option<&str>, domain: CephFailureDomain) -> bool {
    let Ok(rule) = serde_json::from_slice::<serde_json::Value>(dump) else {
        return false;
    };
    let root = match class {
        Some(c) => format!("default~{c}"),
        None => "default".into(),
    };
    let steps = rule
        .get("steps")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let takes_root = steps.iter().any(|s| {
        s.get("op").and_then(serde_json::Value::as_str) == Some("take")
            && s.get("item_name").and_then(serde_json::Value::as_str) == Some(root.as_str())
    });
    let chooses = steps.iter().any(|s| {
        s.get("op")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|op| op.starts_with("choose"))
            && s.get("type").and_then(serde_json::Value::as_str) == Some(domain_name(domain))
    });
    takes_root && chooses
}

impl CephHost {
    /// 복제 풀 `pool`에 장치 종류 `class`·장애 영역 `domain`의 CRUSH 규칙을 건다(규칙이 없으면 만든다). 기본 정책이면 아무것도
    /// 하지 않는다.
    pub async fn apply_replicated_rule(
        &self,
        pool: &str,
        class: Option<&str>,
        domain: CephFailureDomain,
    ) -> Result<(), CephError> {
        let Some(rule) = replicated_rule(class, domain) else {
            return Ok(());
        };
        let mut args = vec![
            "osd",
            "crush",
            "rule",
            "create-replicated",
            &rule,
            "default",
            domain_name(domain),
        ];
        if let Some(class) = class {
            args.push(class);
        }
        // 같은 이름의 규칙이 이미 있으면 Ceph가 성공으로 답한다 — 사람이 다르게 만든 같은 이름의 규칙은 쓰지 않는다.
        self.ceph(&args).await?;
        let dump = self
            .ceph_json(&["osd", "crush", "rule", "dump", &rule])
            .await?;
        if !rule_matches(&dump, class, domain) {
            return Err(CephError::Command(format!(
                "the CRUSH rule {rule} exists but does not place copies on {} of the default root{}; \
                 Orbivisor does not change it — rename or remove that rule",
                domain_name(domain),
                class.map(|c| format!(" ({c})")).unwrap_or_default()
            )));
        }
        self.ceph(&["osd", "pool", "set", pool, "crush_rule", &rule])
            .await
            .map(drop)
    }

    /// 이레이저 코딩 데이터 풀 `data`(k+m, 장치 종류·장애 영역)를 만들어 Orbivisor RBD 풀 `name`의 표시를 달고 RBD가 덮어쓸 수
    /// 있게 한 뒤 메타 풀 `pool`의 RBD 이미지가 데이터를 그 풀에 두게 한다(`rbd config pool set POOL rbd_default_data_pool DATA`
    /// — 이미지를 만드는 쪽은 바꿀 것이 없다). 메타 풀은 이미 있어야 한다(`rbd pool init` 뒤). 이미 있는 `data`는 이 풀의 표시가
    /// 있거나(다시 하기) application이 없고(앞 Task가 표시 전에 멈춤) 같은 프로필일 때만 이어서 쓴다 — 남의 풀은 건드리지 않는다.
    pub async fn apply_ec_data_pool(
        &self,
        name: &str,
        pool: &str,
        data: &str,
        (k, m): (u8, u8),
        class: Option<&str>,
        domain: CephFailureDomain,
    ) -> Result<(), CephError> {
        let profile = ec_profile(k, m, class, domain);
        let (k_arg, m_arg) = (format!("k={k}"), format!("m={m}"));
        let domain_arg = format!("crush-failure-domain={}", domain_name(domain));
        let class_arg = class.map(|c| format!("crush-device-class={c}"));
        let mut args = vec![
            "osd",
            "erasure-code-profile",
            "set",
            &profile,
            &k_arg,
            &m_arg,
            &domain_arg,
        ];
        if let Some(c) = &class_arg {
            args.push(c);
        }
        // 이름에 설정이 다 들어 있어 같은 이름이면 같은 프로필이다.
        self.ceph(&args).await?;
        let existing = parse_pool_ls(&self.ceph_json(&["osd", "pool", "ls", "detail"]).await?)
            .map_err(CephError::Command)?
            .into_iter()
            .find(|p| p.name == data);
        let marked = match &existing {
            None => {
                self.ceph(&["osd", "pool", "create", data, "erasure", &profile])
                    .await?;
                false
            }
            Some(p) => {
                let mine = p.orbivisor_pool.as_deref() == Some(name);
                if !p.applications.is_empty() && !mine {
                    let used = match &p.orbivisor_pool {
                        Some(other) => format!("Orbivisor storage pool {other}"),
                        None => p.applications.join(", "),
                    };
                    return Err(CephError::Command(format!(
                        "Ceph pool {data} already exists for {used}; Orbivisor does not change it — \
                         choose another Ceph pool name"
                    )));
                }
                if p.erasure_code_profile.as_deref() != Some(profile.as_str()) {
                    return Err(CephError::Command(format!(
                        "Ceph pool {data} already exists and is not erasure-coded with {profile}; \
                         Orbivisor does not change it — choose another Ceph pool name"
                    )));
                }
                mine
            }
        };
        // 덮어쓰기(되돌릴 수 없음)를 켜기 전에 이 풀의 것으로 표시한다.
        if !marked {
            self.ceph(&["osd", "pool", "application", "enable", data, "rbd"])
                .await?;
            self.ceph(&[
                "osd",
                "pool",
                "application",
                "set",
                data,
                "rbd",
                super::json::ORBIVISOR_POOL_KEY,
                name,
            ])
            .await?;
        }
        self.ceph(&["osd", "pool", "set", data, "allow_ec_overwrites", "true"])
            .await?;
        self.run_ok(&Cmd::new(
            "rbd",
            &["config", "pool", "set", pool, "rbd_default_data_pool", data],
        ))
        .await
        .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 규칙 확인: 루트(장치 종류)와 장애 영역이 맞아야 한다.
    #[test]
    fn checks_an_existing_rule() {
        let ssd_host = br#"{"rule_name":"opl-rep-ssd-host","steps":[{"op":"take","item":-2,"item_name":"default~ssd"},{"op":"chooseleaf_firstn","num":0,"type":"host"},{"op":"emit"}]}"#;
        assert!(rule_matches(ssd_host, Some("ssd"), CephFailureDomain::Host));
        assert!(!rule_matches(ssd_host, None, CephFailureDomain::Host));
        assert!(!rule_matches(ssd_host, Some("ssd"), CephFailureDomain::Osd));
        assert!(!rule_matches(b"not json", None, CephFailureDomain::Osd));
    }

    #[test]
    fn rule_and_profile_names_carry_the_policy() {
        assert_eq!(replicated_rule(None, CephFailureDomain::Host), None);
        assert_eq!(
            replicated_rule(Some("ssd"), CephFailureDomain::Host).as_deref(),
            Some("opl-rep-ssd-host")
        );
        assert_eq!(
            replicated_rule(None, CephFailureDomain::Osd).as_deref(),
            Some("opl-rep-any-osd")
        );
        assert_eq!(
            ec_profile(4, 2, None, CephFailureDomain::Host),
            "opl-ec-4-2-host"
        );
        assert_eq!(
            ec_profile(2, 1, Some("nvme"), CephFailureDomain::Osd),
            "opl-ec-2-1-osd-nvme"
        );
    }
}
