//! 게스트 도구 자동 설치(계획 96 §4.3·§4.5): 설치가 끝나지 않은 VM은 켤 때 도구 CD를 달고 씨앗 vendor-data에 설치 부분을 넣으며
//! `installing`을 쓴다. 에이전트가 처음 답하면 `done`(판)과 매체 빼기, 다음 시작부터는 달지 않는다. 노드에 도구 ISO가 없으면
//! `failed`, 시간 안에 답이 없으면 `failed`(VM은 그대로 돈다).

mod common;

use std::path::PathBuf;

use common::{Env, vm};
use orbivisor_driver::GuestAnswer;
use orbivisor_reconciler::GuestToolsIso;
use orbivisor_types::cloud_init::CloudInit;
use orbivisor_types::guest::GuestInfo;
use orbivisor_types::guest_tools::{GuestToolsState, InstalledAgent, NodeGuestTools};
use orbivisor_types::runtime::VmRuntimeSpec;
use orbivisor_types::vm::{AgentKind, GuestAgentSpec, PowerState, Vm, VmPhase, VmSpec};

const ISO: &str = "/usr/share/orbivisor/guest-tools/orbivisor-guest-tools-1.0.0.iso";

fn iso() -> GuestToolsIso {
    GuestToolsIso {
        path: PathBuf::from(ISO),
        info: NodeGuestTools {
            version: "1.0.0".into(),
            sha256: "00".repeat(32),
        },
    }
}

fn install_vm(env: &Env) -> Vm {
    let mut v = vm("web", env.node);
    v.spec.guest_agent = Some(GuestAgentSpec {
        install: true,
        ..Default::default()
    });
    v.spec.cloud_init = Some(CloudInit::default());
    v
}

fn launched(env: &Env, v: &Vm) -> VmRuntimeSpec {
    env.hv
        .launch_specs()
        .into_iter()
        .rfind(|s| s.id == v.id)
        .expect("VM was not launched")
}

fn state(v: &Vm) -> Option<GuestToolsState> {
    v.status.guest_tools.as_ref().map(|t| t.state)
}

#[tokio::test]
async fn the_tools_cd_is_attached_until_the_agent_answers() {
    let env = Env::start_with(|c| c.guest_tools = Some(iso())).await;
    let v = install_vm(&env);
    env.hv.set_guest_agent(v.id, GuestAnswer::Hang);
    env.create(&v).await;
    let got = env
        .wait(v.id, "installing", |v| {
            state(v) == Some(GuestToolsState::Installing)
        })
        .await;
    assert!(got.status.hardware.unwrap().tools_cd);
    let spec = launched(&env, &v);
    assert!(spec.tools_cd);
    assert_eq!(spec.tools_iso, Some(PathBuf::from(ISO)));
    let vendor = spec.cloud_init.unwrap().vendor_data.unwrap();
    assert!(vendor.contains("set -- auto\n"), "{vendor}");
    assert_eq!(env.hv.tools_medium(v.id), Some(Some(PathBuf::from(ISO))));

    // 에이전트가 답한다 → done, 매체 빼기
    env.hv.set_guest_info(
        v.id,
        GuestInfo {
            agent_version: Some("9.2.0".into()),
            agent_kind: Some(InstalledAgent::Orbivisor),
            ..Default::default()
        },
    );
    env.hv.set_guest_agent(v.id, GuestAnswer::Ok);
    let got = env
        .wait(v.id, "done", |v| state(v) == Some(GuestToolsState::Done))
        .await;
    let tools = got.status.guest_tools.unwrap();
    assert_eq!(tools.agent, Some(InstalledAgent::Orbivisor));
    assert_eq!(tools.version.as_deref(), Some("9.2.0"));
    assert_eq!(env.hv.tools_medium(v.id), Some(None));

    // 다시 켜면 도구 CD도 설치 부분도 없다.
    env.set_power(v.id, PowerState::Stopped).await;
    env.wait(v.id, "stopped", |v| v.status.phase == VmPhase::Stopped)
        .await;
    let before = env.hv.launch_specs().len();
    env.set_power(v.id, PowerState::Running).await;
    env.wait(v.id, "running again", |v| {
        v.status.phase == VmPhase::Running
    })
    .await;
    assert!(env.hv.launch_specs().len() > before);
    let spec = launched(&env, &v);
    assert!(!spec.tools_cd);
    assert_eq!(spec.tools_iso, None);
    assert_eq!(spec.cloud_init.unwrap().vendor_data, None);
    let got = env.cluster.get::<VmSpec>(v.id).unwrap().unwrap();
    assert_eq!(state(&got), Some(GuestToolsState::Done));
}

#[tokio::test]
async fn a_node_without_the_tools_iso_reports_it() {
    let env = Env::start().await;
    let v = install_vm(&env);
    env.create(&v).await;
    let got = env
        .wait(v.id, "failed", |v| {
            state(v) == Some(GuestToolsState::Failed)
        })
        .await;
    assert_eq!(got.status.phase, VmPhase::Running);
    assert!(
        got.status
            .guest_tools
            .unwrap()
            .error
            .unwrap()
            .contains("no guest tools ISO")
    );
    assert!(!launched(&env, &v).tools_cd);
}

/// 설치를 시작한 지 오래됐는데 답이 없으면 실패로 쓴다(도구 CD는 남겨 손으로 깔 수 있게).
#[tokio::test]
async fn an_agent_that_never_answers_fails_the_install() {
    let env = Env::start_with(|c| c.guest_tools = Some(iso())).await;
    let v = install_vm(&env);
    env.hv.set_guest_agent(v.id, GuestAnswer::Hang);
    env.create(&v).await;
    let got = env
        .wait(v.id, "installing", |v| {
            state(v) == Some(GuestToolsState::Installing)
        })
        .await;
    // 시작 시각을 오래전으로 돌린다.
    let mut status = got.status.clone();
    status.guest_tools.as_mut().unwrap().since = 1;
    env.cluster
        .update_status::<VmSpec>(v.id, &status)
        .await
        .unwrap();
    let got = env
        .wait(v.id, "failed", |v| {
            state(v) == Some(GuestToolsState::Failed)
        })
        .await;
    assert!(
        got.status
            .guest_tools
            .unwrap()
            .error
            .unwrap()
            .contains("did not answer within 20 minutes")
    );
    assert_eq!(env.hv.tools_medium(v.id), Some(Some(PathBuf::from(ISO))));
}

/// 계획 141: 다시 깔기 표가 있으면 켤 때 씨앗에 부팅마다 도는 boothook 부분(표)을 넣고 `installing`에도 표를 남긴다. 옛
/// 에이전트가 먼저 답해 `done`이 되어도 도구 CD를 빼지 않고(떼어 돈 설치가 읽는 중), 다시 돈 설치가 판을 바꾸면 판을 고친다.
#[tokio::test]
async fn a_reinstall_token_reruns_the_installer_and_keeps_the_cd() {
    const TOKEN: &str = "0123456789abcdef";
    let env = Env::start_with(|c| c.guest_tools = Some(iso())).await;
    let mut v = install_vm(&env);
    v.status.guest_tools = Some(orbivisor_types::guest_tools::GuestToolsStatus {
        state: GuestToolsState::Pending,
        reinstall: Some(TOKEN.into()),
        ..Default::default()
    });
    env.hv.set_guest_agent(v.id, GuestAnswer::Hang);
    env.create(&v).await;
    let got = env
        .wait(v.id, "installing", |v| {
            state(v) == Some(GuestToolsState::Installing)
        })
        .await;
    assert_eq!(
        got.status.guest_tools.unwrap().reinstall.as_deref(),
        Some(TOKEN)
    );
    let spec = launched(&env, &v);
    let seed = spec.cloud_init.unwrap();
    let vendor = seed.vendor_data.unwrap();
    assert!(
        vendor.contains("Content-Type: text/cloud-boothook"),
        "{vendor}"
    );
    assert!(vendor.contains(&format!("\ntoken={TOKEN}\n")), "{vendor}");
    // 표는 instance-id에 들지 않는다.
    let plain = orbivisor_types::cloud_init::render(v.id, &v.name, &CloudInit::default(), &[]);
    assert_eq!(seed.instance_id, plain.instance_id);

    // 옛 에이전트가 먼저 답한다 → done(표는 빠짐), CD는 그대로
    env.hv.set_guest_info(
        v.id,
        GuestInfo {
            agent_version: Some("0.1.0".into()),
            agent_kind: Some(InstalledAgent::Orbivisor),
            ..Default::default()
        },
    );
    env.hv.set_guest_agent(v.id, GuestAnswer::Ok);
    let got = env
        .wait(v.id, "done", |v| state(v) == Some(GuestToolsState::Done))
        .await;
    let tools = got.status.guest_tools.unwrap();
    assert_eq!(tools.version.as_deref(), Some("0.1.0"));
    assert_eq!(tools.reinstall, None);
    assert_eq!(env.hv.tools_medium(v.id), Some(Some(PathBuf::from(ISO))));

    // 다시 돈 설치가 바꾼 에이전트가 새 판을 알린다 → 판을 고친다.
    env.hv.set_guest_info(
        v.id,
        GuestInfo {
            agent_version: Some("0.1.1".into()),
            agent_kind: Some(InstalledAgent::Orbivisor),
            ..Default::default()
        },
    );
    env.wait(v.id, "new version", |v| {
        v.status
            .guest_tools
            .as_ref()
            .is_some_and(|t| t.version.as_deref() == Some("0.1.1"))
    })
    .await;
}

#[tokio::test]
async fn a_preinstalled_qemu_ga_does_not_end_an_orbivisor_agent_install() {
    // 클라우드 이미지에 qemu-ga가 미리 깔려 있으면 설치 스크립트보다 먼저 답한다. Orbivisor 에이전트를 고른 VM은 그 답으로
    // 끝내지 않는다(끝내면 매체를 빼서 설치 스크립트가 CD를 못 찾는다).
    let env = Env::start_with(|c| c.guest_tools = Some(iso())).await;
    let mut v = install_vm(&env);
    v.spec.guest_agent = Some(GuestAgentSpec {
        install: true,
        kind: AgentKind::Orbivisor,
        ..Default::default()
    });
    env.hv.set_guest_info(
        v.id,
        GuestInfo {
            agent_version: Some("10.1.0".into()),
            agent_kind: Some(InstalledAgent::QemuGa),
            ..Default::default()
        },
    );
    env.hv.set_guest_agent(v.id, GuestAnswer::Ok);
    env.create(&v).await;
    env.wait(v.id, "installing", |v| {
        state(v) == Some(GuestToolsState::Installing)
    })
    .await;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while env.hv.guest_info_calls(v.id) < 3 {
        assert!(
            std::time::Instant::now() < deadline,
            "guest info was not polled"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let got = env.cluster.get::<VmSpec>(v.id).unwrap().unwrap();
    assert_eq!(state(&got), Some(GuestToolsState::Installing));
    assert_eq!(env.hv.tools_medium(v.id), Some(Some(PathBuf::from(ISO))));

    // 설치 스크립트가 Orbivisor 에이전트를 깔고 그것이 답한다 → done, 매체 빼기
    env.hv.set_guest_info(
        v.id,
        GuestInfo {
            agent_version: Some("0.1.0".into()),
            agent_kind: Some(InstalledAgent::Orbivisor),
            ..Default::default()
        },
    );
    let got = env
        .wait(v.id, "done", |v| state(v) == Some(GuestToolsState::Done))
        .await;
    assert_eq!(
        got.status.guest_tools.unwrap().agent,
        Some(InstalledAgent::Orbivisor)
    );
    assert_eq!(env.hv.tools_medium(v.id), Some(None));
}
