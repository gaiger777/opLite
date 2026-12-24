//! 전원 끄기 펜싱 실행기([`Fencer`])와 [`power_off`]: 가짜 `ipmitool` 셸 스크립트, 프로세스 안의 가짜 Redfish
//! 서버(127.0.0.1 — `common::fake_bmc`), 명령 방법. 계획 93-5: 켜기(`on` — Redfish `On`/`PushPowerButton`, IPMI
//! `chassis power on`, 명령 `on`).

mod common;

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::fake_bmc::Bmc;
use orbivisor_api::power_fence::{Fencer, PowerFence, PowerOff, power_off, power_off_within};
use orbivisor_types::fence::{
    CommandFence, FenceKind, FenceMethod, IpmiFence, NodeFenceSpec, Power, RedfishFence,
};
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::resource::Resource;
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

fn node() -> Node {
    let mut n = Resource::new(
        "node-b",
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "10.1.2.3:8006".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    n.id = Uuid::from_u128(0xb);
    n
}

/// 가짜 `ipmitool`: 부를 때마다 `<인자> pw=<IPMI_PASSWORD>`를 `calls`에 더한다. `fail`이 있으면 실패하고,
/// `power off`면 `stuck`이 없을 때 `power`를 `off`로, `power on`이면 `on`으로 바꾼다. `power status`는 `Chassis Power is <power>`다.
const IPMITOOL: &str = r#"#!/bin/sh
d=$(dirname "$0")
echo "$* pw=${IPMI_PASSWORD-unset}" >> "$d/calls"
if [ -f "$d/fail" ]; then
    echo "Error: Unable to establish IPMI v2 / RMCP+ session ($*)" >&2
    exit 1
fi
case "$*" in
*"power off") [ -f "$d/stuck" ] || echo off > "$d/power"; echo "Chassis Power Control: Down/Off" ;;
*"power on") echo on > "$d/power"; echo "Chassis Power Control: Up/On" ;;
*"power status") echo "Chassis Power is $(cat "$d/power")" ;;
esac
"#;

struct FakeIpmi {
    dir: TempDir,
}

impl FakeIpmi {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("ipmitool");
        std::fs::write(&path, IPMITOOL).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        std::fs::write(dir.path().join("power"), "on\n").unwrap();
        Self { dir }
    }

    fn fencer(&self) -> Fencer {
        Fencer {
            pdu: None,
            ipmitool: self.dir.path().join("ipmitool"),
            timeout: Duration::from_secs(5),
        }
    }

    fn touch(&self, name: &str) {
        std::fs::write(self.dir.path().join(name), "").unwrap();
    }

    fn calls(&self) -> Vec<String> {
        read_lines(&self.dir.path().join("calls"))
    }
}

fn read_lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn ipmi(password: Option<&str>) -> FenceMethod {
    FenceMethod::Ipmi(IpmiFence {
        address: "10.9.9.9".into(),
        port: 623,
        user: "admin".into(),
        password: password.map(Into::into),
        lanplus: true,
    })
}

#[tokio::test]
async fn ipmi_turns_the_node_off_with_the_password_in_the_environment() {
    let fake = FakeIpmi::new();
    let fencer = fake.fencer();
    let m = ipmi(Some("s3cret"));
    assert_eq!(fencer.status(&node(), &m).await, Ok(Power::On));
    fencer.off(&node(), &m).await.unwrap();
    assert_eq!(fencer.status(&node(), &m).await, Ok(Power::Off));
    let base = "-I lanplus -H 10.9.9.9 -p 623 -U admin -E chassis power";
    assert_eq!(
        fake.calls(),
        [
            format!("{base} status pw=s3cret"),
            format!("{base} off pw=s3cret"),
            format!("{base} status pw=s3cret"),
        ]
    );

    // 비밀번호가 없으면 `-E`도 환경 변수도 없다.
    std::fs::remove_file(fake.dir.path().join("calls")).unwrap();
    fencer.status(&node(), &ipmi(None)).await.unwrap();
    assert_eq!(
        fake.calls(),
        ["-I lanplus -H 10.9.9.9 -p 623 -U admin chassis power status pw=unset"]
    );

    // 0이 아닌 종료는 실패이고 종료 상태만 담는다(stderr의 BMC 주소는 모든 뷰어가 읽는 오류에 넣지 않는다).
    fake.touch("fail");
    let err = fencer.off(&node(), &m).await.unwrap_err();
    assert_eq!(err, "ipmitool failed (exit status: 1)");
}

#[tokio::test]
async fn power_off_confirms_and_gives_up_when_the_power_stays_on() {
    let fake = FakeIpmi::new();
    let fencer = fake.fencer();
    let spec = NodeFenceSpec {
        methods: vec![ipmi(Some("pw"))],
    };
    assert_eq!(
        power_off(&fencer, &node(), &spec).await,
        PowerOff::Off {
            method: FenceKind::Ipmi
        }
    );

    // 끄기는 성공해도 전원이 계속 켜져 있으면 확인 제한 시간 뒤 실패다.
    std::fs::write(fake.dir.path().join("power"), "on\n").unwrap();
    fake.touch("stuck");
    let started = std::time::Instant::now();
    let PowerOff::Failed(errors) =
        power_off_within(&fencer, &node(), &spec, Duration::from_secs(2)).await
    else {
        panic!("the power never went off");
    };
    assert!(started.elapsed() >= Duration::from_secs(1), "{errors:?}");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].starts_with("ipmi: power off not confirmed"),
        "{errors:?}"
    );
    assert!(errors[0].contains("power is on"), "{errors:?}");
}

/// 끌 때 `off-mark`를 만들고 받은 환경 변수를 `env`에 적는 명령 방법
fn command(dir: &Path) -> FenceMethod {
    let d = dir.display();
    FenceMethod::Command(CommandFence {
        off: format!(
            "echo \"$ORBIVISOR_NODE_NAME $ORBIVISOR_NODE_ID $ORBIVISOR_NODE_ADDRESS\" > {d}/env; touch {d}/off-mark"
        ),
        status: format!("if [ -f {d}/off-mark ]; then echo OFF; else echo ' on'; fi"),
        on: None,
    })
}

#[tokio::test]
async fn command_gets_the_node_in_its_environment() {
    let dir = TempDir::new().unwrap();
    let fencer = Fencer::default();
    let m = command(dir.path());
    assert_eq!(fencer.status(&node(), &m).await, Ok(Power::On));
    fencer.off(&node(), &m).await.unwrap();
    assert_eq!(fencer.status(&node(), &m).await, Ok(Power::Off));
    assert_eq!(
        read_lines(&dir.path().join("env")),
        [format!("node-b {} 10.1.2.3", Uuid::from_u128(0xb))]
    );

    // 첫 줄이 `on`·`off`가 아니면 모름, 0이 아닌 종료는 실패다.
    let garbage = FenceMethod::Command(CommandFence {
        off: "exit 3".into(),
        status: "echo standby; echo off".into(),
        on: None,
    });
    assert_eq!(fencer.status(&node(), &garbage).await, Ok(Power::Unknown));
    let err = fencer.off(&node(), &garbage).await.unwrap_err();
    assert!(err.contains("exit status: 3"), "{err}");
    // 명령의 출력은 비밀을 담을 수 있어 오류(Task·`fence_check`로 간다)에 담지 않는다.
    let err = fencer
        .off(
            &node(),
            &FenceMethod::Command(CommandFence {
                off: "echo nope >&2; false".into(),
                status: "echo on".into(),
                on: None,
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(err, "command failed (exit status: 1)");

    // 제한 시간을 넘긴 명령은 버린다.
    let slow = Fencer {
        timeout: Duration::from_millis(300),
        ..Fencer::default()
    };
    let hang = FenceMethod::Command(CommandFence {
        off: "sleep 10".into(),
        status: "sleep 10".into(),
        on: None,
    });
    let started = std::time::Instant::now();
    let err = slow.status(&node(), &hang).await.unwrap_err();
    assert!(err.starts_with("timed out"), "{err}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// 명령에는 orbivisord의 환경을 넘기지 않는다: `PATH`와 `ORBIVISOR_NODE_*`(그리고 셸이 스스로 두는 것)만 있다.
#[tokio::test]
async fn a_command_gets_only_path_and_the_node_variables() {
    let dir = TempDir::new().unwrap();
    let d = dir.path().display();
    let m = FenceMethod::Command(CommandFence {
        off: "true".into(),
        status: format!("env > {d}/env; echo on"),
        on: None,
    });
    assert_eq!(Fencer::default().status(&node(), &m).await, Ok(Power::On));
    let names: Vec<String> = read_lines(&dir.path().join("env"))
        .iter()
        .filter_map(|l| l.split_once('=').map(|(k, _)| k.to_string()))
        .collect();
    assert!(names.iter().any(|n| n == "PATH"), "{names:?}");
    assert!(
        names.iter().any(|n| n == "ORBIVISOR_NODE_NAME"),
        "{names:?}"
    );
    // 셸이 두는 것 말고는 없다(시험 프로세스의 `HOME`·`CARGO_*` 등이 새지 않는다).
    let allowed = [
        "PATH",
        "ORBIVISOR_NODE_NAME",
        "ORBIVISOR_NODE_ID",
        "ORBIVISOR_NODE_ADDRESS",
        "PWD",
        "OLDPWD",
        "SHLVL",
        "_",
    ];
    assert!(
        names.iter().all(|n| allowed.contains(&n.as_str())),
        "{names:?}"
    );
}

#[tokio::test]
async fn power_off_falls_back_to_the_next_method() {
    let fake = FakeIpmi::new();
    fake.touch("fail");
    let fencer = fake.fencer();
    let dir = TempDir::new().unwrap();
    let spec = NodeFenceSpec {
        methods: vec![ipmi(Some("pw")), command(dir.path())],
    };
    assert_eq!(
        power_off(&fencer, &node(), &spec).await,
        PowerOff::Off {
            method: FenceKind::Command
        }
    );
    assert!(dir.path().join("off-mark").exists());

    // 모두 실패하면 방법마다의 이유
    let spec = NodeFenceSpec {
        methods: vec![
            ipmi(Some("pw")),
            FenceMethod::Command(CommandFence {
                off: "echo broken >&2; exit 1".into(),
                status: "echo on".into(),
                on: None,
            }),
        ],
    };
    let PowerOff::Failed(errors) = power_off(&fencer, &node(), &spec).await else {
        panic!("a method succeeded");
    };
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors[0].starts_with("ipmi: "), "{errors:?}");
    assert!(errors[1].starts_with("command: "), "{errors:?}");
    assert!(!errors[1].contains("broken"), "{errors:?}");
}

/// 명령이 끝나면 출력 파이프를 쥔 채 남은 백그라운드 자식을 기다리지 않는다.
#[tokio::test]
async fn a_command_leaving_a_background_child_ends_with_the_command() {
    let fencer = Fencer {
        timeout: Duration::from_secs(4),
        ..Fencer::default()
    };
    let m = FenceMethod::Command(CommandFence {
        off: "true".into(),
        status: "sleep 6 & echo on".into(),
        on: None,
    });
    let started = std::time::Instant::now();
    assert_eq!(fencer.status(&node(), &m).await, Ok(Power::On));
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
}

/// 제한 시간을 넘긴 명령은 그 명령이 띄운 손자 프로세스까지 끝낸다.
#[tokio::test]
async fn a_timed_out_command_kills_its_grandchildren() {
    let dir = TempDir::new().unwrap();
    let pid_file = dir.path().join("pid");
    let fencer = Fencer {
        timeout: Duration::from_millis(500),
        ..Fencer::default()
    };
    let m = FenceMethod::Command(CommandFence {
        off: format!("sleep 30 & echo $! > {}; wait", pid_file.display()),
        status: "echo on".into(),
        on: None,
    });
    let err = fencer.off(&node(), &m).await.unwrap_err();
    assert!(err.starts_with("timed out"), "{err}");
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    let pid = pid.trim();
    let alive = || {
        std::process::Command::new("kill")
            .args(["-0", pid])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while alive() {
        assert!(
            std::time::Instant::now() < deadline,
            "the grandchild {pid} is still running"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn redfish(url: &str, password: &str, system_id: Option<&str>) -> FenceMethod {
    FenceMethod::Redfish(RedfishFence {
        url: format!("{url}/"),
        user: "admin".into(),
        password: Some(password.into()),
        system_id: system_id.map(Into::into),
        ca_pem: None,
        insecure: false,
    })
}

#[tokio::test]
async fn redfish_finds_the_only_system_resets_it_and_reads_the_power() {
    let (bmc, url) = Bmc::start(1).await;
    let fencer = Fencer::default();
    let m = redfish(&url, "pw", None);
    assert_eq!(fencer.status(&node(), &m).await, Ok(Power::On));
    let spec = NodeFenceSpec {
        methods: vec![m.clone()],
    };
    assert_eq!(
        power_off(&fencer, &node(), &spec).await,
        PowerOff::Off {
            method: FenceKind::Redfish
        }
    );
    assert_eq!(
        *bmc.resets.lock().unwrap(),
        [("1".to_string(), json!({ "ResetType": "ForceOff" }))]
    );
    assert_eq!(fencer.status(&node(), &m).await, Ok(Power::Off));

    // 틀린 비밀번호는 401이다. 오류에는 HTTP 상태만 담는다(BMC 주소 없이).
    let err = fencer
        .status(&node(), &redfish(&url, "wrong", None))
        .await
        .unwrap_err();
    assert_eq!(err, "GET returned 401 Unauthorized");
}

/// 닿지 않는 BMC는 "connection failed"만 남긴다(주소는 경고 로그에만).
#[tokio::test]
async fn an_unreachable_redfish_fails_without_its_address() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let err = Fencer::default()
        .status(&node(), &redfish(&url, "pw", Some("1")))
        .await
        .unwrap_err();
    assert_eq!(err, "GET connection failed");
}

/// 끄기 요청이 실패해도 전원이 이미 꺼져 있으면 그 방법으로 꺼진 것이다. 켜져 있으면 끄기의 오류로 실패한다.
#[tokio::test]
async fn a_refused_reset_of_a_node_that_is_already_off_counts_as_off() {
    let (bmc, url) = Bmc::start(1).await;
    bmc.refuse.store(true, Ordering::SeqCst);
    let fencer = Fencer::default();
    let spec = NodeFenceSpec {
        methods: vec![redfish(&url, "pw", Some("1"))],
    };
    let PowerOff::Failed(errors) =
        power_off_within(&fencer, &node(), &spec, Duration::from_secs(1)).await
    else {
        panic!("the power was on");
    };
    assert_eq!(errors, ["redfish: POST returned 409 Conflict"]);
    bmc.off.store(true, Ordering::SeqCst);
    assert_eq!(
        power_off(&fencer, &node(), &spec).await,
        PowerOff::Off {
            method: FenceKind::Redfish
        }
    );
    assert!(bmc.resets.lock().unwrap().is_empty());
}

/// `Systems`의 멤버가 `url`과 다른 출처면 따라가지 않는다(Basic 인증을 다른 곳으로 보내지 않게).
#[tokio::test]
async fn redfish_does_not_follow_a_system_on_another_host() {
    let (bmc, url) = Bmc::start(1).await;
    bmc.foreign.store(true, Ordering::SeqCst);
    let err = Fencer::default()
        .off(&node(), &redfish(&url, "pw", None))
        .await
        .unwrap_err();
    assert_eq!(err, "the BMC lists a system on another host");
    assert!(bmc.resets.lock().unwrap().is_empty());
}

#[tokio::test]
async fn redfish_needs_a_system_id_when_there_are_several_systems() {
    let (bmc, url) = Bmc::start(2).await;
    let fencer = Fencer::default();
    let err = fencer
        .off(&node(), &redfish(&url, "pw", None))
        .await
        .unwrap_err();
    assert_eq!(err, "the BMC lists 2 systems; set system_id");
    fencer
        .off(&node(), &redfish(&url, "pw", Some("2")))
        .await
        .unwrap();
    assert_eq!(
        *bmc.resets.lock().unwrap(),
        [("2".to_string(), json!({ "ResetType": "ForceOff" }))]
    );
}

/// 1 MiB를 넘는 본문, JSON이 아닌 200은 읽지 못함이다(계획 82 리뷰 1 — 펜싱의 Redfish 읽기도 상한).
#[tokio::test]
async fn redfish_refuses_huge_or_non_json_bodies() {
    let (bmc, url) = Bmc::start(1).await;
    let fencer = Fencer::default();
    bmc.odd_body.store(1, Ordering::SeqCst);
    let err = fencer
        .status(&node(), &redfish(&url, "pw", Some("1")))
        .await
        .unwrap_err();
    assert!(err.contains("over 1048576 bytes"), "{err}");
    bmc.odd_body.store(2, Ordering::SeqCst);
    let err = fencer
        .status(&node(), &redfish(&url, "pw", Some("1")))
        .await
        .unwrap_err();
    assert!(err.contains("not JSON"), "{err}");
    bmc.odd_body.store(0, Ordering::SeqCst);
    assert_eq!(
        fencer
            .status(&node(), &redfish(&url, "pw", Some("1")))
            .await,
        Ok(Power::On)
    );
}

#[tokio::test]
async fn a_slow_redfish_times_out() {
    let (bmc, url) = Bmc::start(1).await;
    bmc.slow.store(true, Ordering::SeqCst);
    let fencer = Fencer {
        timeout: Duration::from_millis(300),
        ..Fencer::default()
    };
    let started = std::time::Instant::now();
    let err = fencer
        .status(&node(), &redfish(&url, "pw", Some("1")))
        .await
        .unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(3), "{err}");
    assert!(
        err.contains("timed out") || err.contains("timeout"),
        "{err}"
    );
}

/// 계획 93-5: IPMI 켜기는 `chassis power on`이고 비밀번호는 환경 변수로만 간다.
#[tokio::test]
async fn ipmi_powers_the_node_on() {
    let fake = FakeIpmi::new();
    std::fs::write(fake.dir.path().join("power"), "off\n").unwrap();
    let fencer = fake.fencer();
    let m = ipmi(Some("s3cret"));
    fencer.on(&node(), &m).await.unwrap();
    assert_eq!(fencer.status(&node(), &m).await, Ok(Power::On));
    assert_eq!(
        fake.calls()[0],
        "-I lanplus -H 10.9.9.9 -p 623 -U admin -E chassis power on pw=s3cret"
    );
}

/// Redfish 켜기는 허용 값을 읽어 `On`을 고르고, `On`을 모르는 BMC면 `PushPowerButton`을 누른다. 둘 다 모르면 보내지 않는다.
#[tokio::test]
async fn redfish_powers_on_with_on_or_the_power_button() {
    let (bmc, url) = Bmc::start(1).await;
    bmc.off.store(true, Ordering::SeqCst);
    let fencer = Fencer::default();
    let m = redfish(&url, "pw", None);
    // 허용 값이 없으면 표준의 `On`
    fencer.on(&node(), &m).await.unwrap();
    assert_eq!(fencer.status(&node(), &m).await, Ok(Power::On));
    bmc.allow(&["ForceOff", "PushPowerButton"]);
    bmc.off.store(true, Ordering::SeqCst);
    fencer.on(&node(), &m).await.unwrap();
    assert_eq!(bmc.reset_types(), ["On", "PushPowerButton"]);
    bmc.allow(&["ForceOff", "GracefulShutdown"]);
    let err = fencer.on(&node(), &m).await.unwrap_err();
    assert_eq!(err, "the BMC allows neither On nor PushPowerButton");
    assert_eq!(bmc.resets.lock().unwrap().len(), 2);
    assert!(
        bmc.calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c == "POST /redfish/v1/Systems/1/Actions/ComputerSystem.Reset")
    );
}

/// 명령 켜기는 `on`을 펜싱 명령과 같은 환경으로 돌리고, `on`이 없으면 켤 수 없다.
#[tokio::test]
async fn a_command_powers_on_only_with_an_on_command() {
    let dir = TempDir::new().unwrap();
    let d = dir.path().display();
    let fencer = Fencer::default();
    let m = FenceMethod::Command(CommandFence {
        off: "true".into(),
        status: "echo on".into(),
        on: Some(format!("echo \"$ORBIVISOR_NODE_NAME\" > {d}/on")),
    });
    fencer.on(&node(), &m).await.unwrap();
    assert_eq!(read_lines(&dir.path().join("on")), ["node-b"]);
    let err = fencer.on(&node(), &command(dir.path())).await.unwrap_err();
    assert_eq!(err, "the command method has no on command");
}
