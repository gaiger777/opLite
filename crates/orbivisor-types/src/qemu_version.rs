//! QEMU 판 비교(계획 143-4): 라이브 마이그레이션의 받는 쪽 검사와 스케줄러가 함께 쓴다.

/// QEMU 판 문자열의 `(MAJOR, MINOR, PATCH)`. 앞 `v`를 허용하고 처음 `a.b.c` 또는 `a.b`(PATCH 0)만 읽으며 배포판 꼬리
/// (`9.2.0 (qemu-9.2.0-3.el10)`, `-rc1`)는 무시한다. 읽지 못하면 None이다.
pub fn parse(v: &str) -> Option<(u32, u32, u32)> {
    let v = v.trim();
    let v = v.strip_prefix('v').unwrap_or(v);
    let end = v
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(v.len());
    let mut parts = v[..end].split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = match parts.next() {
        None | Some("") => 0,
        Some(p) => p.parse().ok()?,
    };
    Some((major, minor, patch))
}

/// 판 `(a, b, c)` 뒤 배포판 꼬리의 릴리스 번호: 문자열 안 `a.b.c-` 바로 뒤의 점으로 이은 숫자들(`9.2.0 (qemu-9.2.0-3.el10)` →
/// `[3]`, `…-9.2.0-3.1.el10` → `[3, 1]`). 없거나 숫자로 시작하지 않으면(`-rc1`) None이다.
fn release(v: &str, (a, b, c): (u32, u32, u32)) -> Option<Vec<u32>> {
    let marker = format!("{a}.{b}.{c}-");
    let rest = &v[v.find(&marker)? + marker.len()..];
    let out: Vec<u32> = rest
        .split('.')
        .map_while(|p| {
            (!p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()))
                .then(|| p.parse().ok())
                .flatten()
        })
        .collect();
    (!out.is_empty()).then_some(out)
}

/// 원본 QEMU `source`에서 대상 QEMU `target`으로 라이브로 옮길 수 있는지. 같은 판이면 늘 된다. 다르면 모든 노드가
/// `migrate-machine-pin`을 알리고(`pin_everywhere`) 원본이 판 있는 머신 꼴 이름을 보냈고(`machine_known`) 대상이 같거나
/// 더 새 판일 때만 된다 — 옛 QEMU는 새 판의 이동 흐름을 모를 수 있다. 둘 중 하나라도 읽지 못하면 같은 판만이다.
/// `a.b.c`가 같고 문자열만 다르면 배포판 릴리스 번호(`-3.el10`)를 견주고, 둘 다 읽지 못하면 같은 문자열만 된다.
pub fn may_receive(
    source: &str,
    target: &str,
    machine_known: bool,
    pin_everywhere: bool,
) -> Result<(), String> {
    if source == target {
        return Ok(());
    }
    let same = || {
        format!(
            "the target node runs QEMU {target} but the source runs {source}; live migration needs the same version"
        )
    };
    let (Some(s), Some(t)) = (parse(source), parse(target)) else {
        return Err(same());
    };
    if !pin_everywhere || !machine_known {
        return Err(same());
    }
    let older = t < s
        || (t == s
            && match (release(source, s), release(target, t)) {
                (Some(rs), Some(rt)) => rt < rs,
                _ => return Err(same()),
            });
    if older {
        return Err(format!(
            "the target node runs QEMU {target}, older than the source's {source}; a VM moves live only to the same or a newer QEMU"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qemu_version_parse_ignores_tails() {
        assert_eq!(parse("9.2.0"), Some((9, 2, 0)));
        assert_eq!(parse("9.2.0 (qemu-9.2.0-3.el10)"), Some((9, 2, 0)));
        assert_eq!(parse("v9.2.0-rc1"), Some((9, 2, 0)));
        assert_eq!(parse("10.0.50"), Some((10, 0, 50)));
        assert_eq!(parse("8.2"), Some((8, 2, 0)));
        assert_eq!(parse("x.y"), None);
        assert_eq!(parse("9"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn qemu_version_may_receive() {
        // 같음은 늘 된다(기능·머신 꼴이 없어도).
        assert_eq!(may_receive("9.2.0", "9.2.0", false, false), Ok(()));
        // 새 대상
        assert_eq!(may_receive("9.2.0", "9.2.3", true, true), Ok(()));
        assert_eq!(
            may_receive("9.2.0", "10.0.0 (qemu-10.0.0-1.el10)", true, true),
            Ok(())
        );
        // 옛 대상
        let e = may_receive("9.2.3", "9.2.0", true, true).unwrap_err();
        assert!(e.contains("older than the source's 9.2.3"), "{e}");
        // 머신 꼴 모름(옛 원본)
        let e = may_receive("9.2.0", "9.2.3", false, true).unwrap_err();
        assert!(e.contains("needs the same version"), "{e}");
        // 기능이 모든 노드에 없음(업그레이드 중)
        assert!(may_receive("9.2.0", "9.2.3", true, false).is_err());
        // 못 읽음
        assert!(may_receive("9.2.0", "x.y", true, true).is_err());
        assert!(may_receive("dev", "9.2.3", true, true).is_err());
    }

    #[test]
    fn qemu_version_compares_distro_release() {
        assert_eq!(
            release("9.2.0 (qemu-9.2.0-3.el10)", (9, 2, 0)),
            Some(vec![3])
        );
        assert_eq!(
            release("9.2.0 (qemu-kvm-9.2.0-3.1.el10_0)", (9, 2, 0)),
            Some(vec![3, 1])
        );
        assert_eq!(release("v9.2.0-rc1", (9, 2, 0)), None);
        assert_eq!(release("9.2.0", (9, 2, 0)), None);
        // 같은 a.b.c, 옛 배포판 릴리스로는 안 된다.
        let e = may_receive(
            "9.2.0 (qemu-9.2.0-5.el10)",
            "9.2.0 (qemu-9.2.0-3.el10)",
            true,
            true,
        )
        .unwrap_err();
        assert!(e.contains("older than the source's"), "{e}");
        // 새 릴리스는 된다.
        assert_eq!(
            may_receive(
                "9.2.0 (qemu-9.2.0-3.el10)",
                "9.2.0 (qemu-9.2.0-5.el10)",
                true,
                true
            ),
            Ok(())
        );
        assert_eq!(
            may_receive(
                "9.2.0 (qemu-9.2.0-3.el10)",
                "9.2.0 (qemu-9.2.0-3.1.el10)",
                true,
                true
            ),
            Ok(())
        );
        // 릴리스를 읽지 못하면 같은 문자열만
        assert!(may_receive("9.2.0", "9.2.0 (qemu-9.2.0-3.el10)", true, true).is_err());
        assert!(may_receive("v9.2.0-rc1", "9.2.0", true, true).is_err());
        // 같은 문자열은 늘 된다.
        assert_eq!(
            may_receive(
                "9.2.0 (qemu-9.2.0-3.el10)",
                "9.2.0 (qemu-9.2.0-3.el10)",
                false,
                false
            ),
            Ok(())
        );
    }
}
