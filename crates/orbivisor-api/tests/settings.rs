//! 클러스터 설정 API: 없으면 기본값, 처음 PATCH가 만듦, 요청 검사와 권한.

mod common;

use common::Env;
use orbivisor_types::node::{FAST_HA, HA_FLAP, NodeSpec, PLACEMENT};
use orbivisor_types::resource::Resource;
use orbivisor_types::settings::{
    Channel, HaReserve, PlacementMode, PlacementPolicy, PlacementSettings, SETTINGS_NAME,
    SettingsSpec, ShutdownPolicy,
};
use reqwest::StatusCode;
use serde_json::{Value, json};

fn assert_error(got: &(StatusCode, Value), status: StatusCode, code: &str) {
    assert_eq!(got.0, status, "{}", got.1);
    assert_eq!(got.1["code"], code, "{}", got.1);
}

#[tokio::test]
async fn settings_default_until_the_first_patch_creates_them() {
    let env = Env::start().await;
    let admin = env.admin().await;

    // 리소스가 없으면 기본값을 리소스 모양으로 보인다.
    let (status, got) = admin.get("/settings").await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["id"], "00000000-0000-0000-0000-000000000000");
    assert_eq!(got["name"], SETTINGS_NAME);
    assert_eq!(got["revision"], 0);
    assert_eq!(got["spec"], json!({ "updates": { "channel": "stable" } }));
    assert!(
        env.cluster
            .get_by_name::<SettingsSpec>(SETTINGS_NAME)
            .unwrap()
            .is_none()
    );

    // 처음 PATCH가 만든다.
    let (status, created) = admin
        .patch(
            "/settings",
            json!({ "updates": { "channel": "testing" } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["name"], SETTINGS_NAME);
    assert_eq!(created["spec"]["updates"]["channel"], "testing");
    let stored = env
        .cluster
        .get_by_name::<SettingsSpec>(SETTINGS_NAME)
        .unwrap()
        .unwrap();
    assert_eq!(stored.spec.updates.channel, Channel::Testing);
    assert_eq!(created["id"], stored.id.to_string());
    assert_eq!(created["revision"], stored.revision);

    // 다음 PATCH는 같은 리소스를 바꾼다.
    let (status, updated) = admin
        .patch(
            "/settings",
            json!({ "updates": { "channel": "stable" } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["id"], created["id"]);
    assert_eq!(updated["spec"]["updates"]["channel"], "stable");
    assert!(updated["revision"].as_u64() > created["revision"].as_u64());
    let (_, got) = admin.get("/settings").await;
    assert_eq!(got, updated);

    // 같은 값이면 쓰지 않는다.
    let (status, same) = admin
        .patch("/settings", json!({ "updates": {} }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{same}");
    assert_eq!(same["revision"], updated["revision"]);
}

#[tokio::test]
async fn settings_patch_checks_the_request() {
    let env = Env::start().await;
    let admin = env.admin().await;
    assert_error(
        &admin.patch("/settings", json!({}), None).await,
        StatusCode::BAD_REQUEST,
        "invalid_request",
    );
    assert_error(
        &admin
            .patch("/settings", json!({ "telemetry": { "interval": 1 } }), None)
            .await,
        StatusCode::BAD_REQUEST,
        "invalid_request",
    );
    assert_error(
        &admin
            .patch("/settings", json!({ "updates": { "mirror": "x" } }), None)
            .await,
        StatusCode::BAD_REQUEST,
        "invalid_request",
    );
    assert_error(
        &admin
            .patch(
                "/settings",
                json!({ "updates": { "channel": "nightly" } }),
                None,
            )
            .await,
        StatusCode::BAD_REQUEST,
        "invalid_request",
    );
    // If-Match는 읽은 revision과 맞아야 한다(없는 설정은 0).
    let body = json!({ "updates": { "channel": "testing" } });
    assert_error(
        &admin.patch("/settings", body.clone(), Some(5)).await,
        StatusCode::PRECONDITION_FAILED,
        "revision_mismatch",
    );
    let (status, created) = admin.patch("/settings", body.clone(), Some(0)).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let revision = created["revision"].as_u64().unwrap();
    let body = json!({ "updates": { "channel": "stable" } });
    assert_error(
        &admin
            .patch("/settings", body.clone(), Some(revision - 1))
            .await,
        StatusCode::PRECONDITION_FAILED,
        "revision_mismatch",
    );
    let (status, got) = admin.patch("/settings", body, Some(revision)).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["spec"]["updates"]["channel"], "stable");
}

#[tokio::test]
async fn only_admins_change_settings() {
    let env = Env::start().await;
    let body = json!({ "updates": { "channel": "testing" } });
    for role in ["operator", "viewer"] {
        let client = env.user(role, role).await;
        let (status, got) = client.get("/settings").await;
        assert_eq!(status, StatusCode::OK, "{got}");
        assert_eq!(got["spec"]["updates"]["channel"], "stable");
        assert_error(
            &client.patch("/settings", body.clone(), None).await,
            StatusCode::FORBIDDEN,
            "forbidden",
        );
    }
    assert_error(
        &env.anonymous().get("/settings").await,
        StatusCode::UNAUTHORIZED,
        "unauthorized",
    );
    assert!(
        env.cluster
            .get_by_name::<SettingsSpec>(SETTINGS_NAME)
            .unwrap()
            .is_none()
    );
}

/// 같은 If-Match 0으로 함께 만들면 하나만 만들고 나머지는 412다(409 name_taken이 아니다).
/// 요청이 정말 겹치도록 여러 스레드에서 돈다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_first_patches_with_if_match_lose_with_412() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let body = json!({ "updates": { "channel": "testing" } });
    let got = futures_util::future::join_all(
        (0..32).map(|_| admin.patch("/settings", body.clone(), Some(0))),
    )
    .await;
    let created = got.iter().filter(|g| g.0 == StatusCode::OK).count();
    assert_eq!(created, 1, "{got:?}");
    for g in got.iter().filter(|g| g.0 != StatusCode::OK) {
        assert_error(g, StatusCode::PRECONDITION_FAILED, "revision_mismatch");
    }
}

/// 버전을 적지 않은 옛 노드가 있으면 옛 노드가 풀지 못하는 설정을 쓰지 않는다.
#[tokio::test]
async fn settings_wait_until_every_node_is_upgraded() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let mut olds = Vec::new();
    for name in ["old", "ancient"] {
        let old = Resource::new(
            name,
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "10.0.0.9:8006".into(),
                maintenance: false,
                witness: true,
                roles: None,
                gpu: None,
            },
        );
        env.cluster.create(&old).await.unwrap();
        olds.push(old.id);
    }
    let body = json!({ "updates": { "channel": "testing" } });
    let got = admin.patch("/settings", body.clone(), None).await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    assert_eq!(
        got.1["message"],
        "some nodes run an older Orbivisor (ancient, old); finish the upgrade on every node first"
    );

    for old in olds {
        let mut status = env.cluster.get::<NodeSpec>(old).unwrap().unwrap().status;
        status.version = Some("0.1.0".into());
        env.cluster
            .update_status::<NodeSpec>(old, &status)
            .await
            .unwrap();
    }
    let (status, got) = admin.patch("/settings", body, None).await;
    assert_eq!(status, StatusCode::OK, "{got}");
}

/// 투표 멤버 상한은 3·5만 받고(7·1은 뺐다), 준 값을 적는다(없으면 적지 않는다).
#[tokio::test]
async fn voters_are_three_or_five() {
    let env = Env::start().await;
    let admin = env.admin().await;
    for bad in [
        json!(0),
        json!(1),
        json!(4),
        json!(7),
        json!(9),
        json!("5"),
        json!(-1),
    ] {
        let got = admin
            .patch("/settings", json!({ "voters": bad }), None)
            .await;
        assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
    }
    let (status, got) = admin.patch("/settings", json!({ "voters": 3 }), None).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["spec"]["voters"], 3);
    let stored = env
        .cluster
        .get_by_name::<SettingsSpec>(SETTINGS_NAME)
        .unwrap()
        .unwrap();
    assert_eq!(stored.spec.voter_limit(), 3);
    // 다른 키만 바꾸면 그대로다.
    let (_, got) = admin
        .patch(
            "/settings",
            json!({ "updates": { "channel": "testing" } }),
            None,
        )
        .await;
    assert_eq!(got["spec"]["voters"], 3);
}

/// 종료 정책은 네 값만 받고, 기본(`conditional`)은 적지 않는다. `ha-placement`를 모르는 노드가 있으면 409다.
#[tokio::test]
async fn shutdown_policy_is_written_unless_default_and_waits_for_the_feature() {
    let env = Env::start().await;
    let admin = env.admin().await;
    for bad in [json!("Freeze"), json!("ignore"), json!(1)] {
        let got = admin
            .patch("/settings", json!({ "shutdown_policy": bad }), None)
            .await;
        assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
    }
    let (status, got) = admin
        .patch("/settings", json!({ "shutdown_policy": "migrate" }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["spec"]["shutdown_policy"], "migrate");
    let stored = || {
        env.cluster
            .get_by_name::<SettingsSpec>(SETTINGS_NAME)
            .unwrap()
            .unwrap()
            .spec
    };
    assert_eq!(stored().shutdown_policy(), ShutdownPolicy::Migrate);
    // 다른 키만 바꾸면 그대로다.
    let (_, got) = admin.patch("/settings", json!({ "voters": 3 }), None).await;
    assert_eq!(got["spec"]["shutdown_policy"], "migrate");
    // 기본으로 돌리면 필드가 빠진다(옛 모양).
    let (status, got) = admin
        .patch(
            "/settings",
            json!({ "shutdown_policy": "conditional" }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert!(got["spec"].get("shutdown_policy").is_none(), "{got}");
    assert_eq!(stored().shutdown_policy, None);

    // 버전은 같지만 기능을 적지 않은 노드(옛 위트니스)가 있으면 거절한다.
    let mut old: orbivisor_types::node::Node = Resource::new(
        "old",
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "10.0.0.9:8006".into(),
            maintenance: false,
            witness: true,
            roles: None,
            gpu: None,
        },
    );
    old.status.version = Some(orbivisor_types::version::BUILD.into());
    env.cluster.create(&old).await.unwrap();
    let got = admin
        .patch("/settings", json!({ "shutdown_policy": "freeze" }), None)
        .await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    assert!(
        got.1["message"].as_str().unwrap().contains("ha placement"),
        "{}",
        got.1
    );
    assert_eq!(stored().shutdown_policy, None);
}

/// HA 용량 예약과 동시 시작: 범위 밖은 400, 기본값·`"none"`은 적지 않고, `fast-ha`를 모르는 노드가 있으면 409다.
#[tokio::test]
async fn ha_reserve_and_start_concurrency_are_checked_and_wait_for_the_feature() {
    let env = Env::start().await;
    let admin = env.admin().await;
    for bad in [
        json!({ "ha_reserve": { "nodes": 0 } }),
        json!({ "ha_reserve": { "nodes": 9 } }),
        json!({ "ha_reserve": { "percent": 0 } }),
        json!({ "ha_reserve": { "percent": 91 } }),
        json!({ "ha_reserve": "all" }),
        json!({ "ha_reserve": { "hosts": 1 } }),
        json!({ "ha_start_concurrency": 0 }),
        json!({ "ha_start_concurrency": 33 }),
    ] {
        let got = admin.patch("/settings", bad.clone(), None).await;
        assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
    }
    let stored = || {
        env.cluster
            .get_by_name::<SettingsSpec>(SETTINGS_NAME)
            .unwrap()
            .unwrap()
            .spec
    };
    let (status, got) = admin
        .patch(
            "/settings",
            json!({ "ha_reserve": { "nodes": 1 }, "ha_start_concurrency": 2 }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["spec"]["ha_reserve"], json!({ "nodes": 1 }));
    assert_eq!(got["spec"]["ha_start_concurrency"], 2);
    assert_eq!(stored().ha_reserve, Some(HaReserve::Nodes(1)));
    assert_eq!(stored().ha_start_concurrency(), 2);
    let (_, got) = admin
        .patch(
            "/settings",
            json!({ "ha_reserve": { "percent": 30 } }),
            None,
        )
        .await;
    assert_eq!(got["spec"]["ha_reserve"], json!({ "percent": 30 }));
    assert_eq!(got["spec"]["ha_start_concurrency"], 2);
    // `"none"`과 기본값(4)은 필드를 뺀다.
    let (status, got) = admin
        .patch(
            "/settings",
            json!({ "ha_reserve": "none", "ha_start_concurrency": 4 }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert!(got["spec"].get("ha_reserve").is_none(), "{got}");
    assert!(got["spec"].get("ha_start_concurrency").is_none(), "{got}");
    assert_eq!(stored().ha_reserve, None);
    assert_eq!(stored().ha_start_concurrency, None);

    // `fast-ha`를 모르는 노드가 있으면 거절한다.
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.features.retain(|f| f != FAST_HA);
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    for body in [
        json!({ "ha_reserve": { "nodes": 1 } }),
        json!({ "ha_start_concurrency": 8 }),
    ] {
        let got = admin.patch("/settings", body, None).await;
        assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
        assert!(
            got.1["message"].as_str().unwrap().contains("fast ha"),
            "{}",
            got.1
        );
    }
    assert_eq!(stored().ha_reserve, None);
}

/// 플랩 감지(계획 117): 끊김 2~20번·창 60~86400초 밖은 400, 기본값은 적지 않고, 운영자는 바꾸지 못하며, `ha-flap`을
/// 모르는 노드가 있으면 409다.
#[tokio::test]
async fn ha_flap_is_checked_and_admin_only() {
    let env = Env::start().await;
    let admin = env.admin().await;
    for bad in [
        json!({ "ha_flap": { "count": 1 } }),
        json!({ "ha_flap": { "count": 21 } }),
        json!({ "ha_flap": { "window_secs": 59 } }),
        json!({ "ha_flap": { "window_secs": 86_401 } }),
    ] {
        let got = admin.patch("/settings", bad.clone(), None).await;
        assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
    }
    let stored = || {
        env.cluster
            .get_by_name::<SettingsSpec>(SETTINGS_NAME)
            .unwrap()
            .unwrap()
            .spec
    };
    let (status, got) = admin
        .patch(
            "/settings",
            json!({ "ha_flap": { "count": 5, "window_secs": 1800, "premigrate": true } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(
        got["spec"]["ha_flap"],
        json!({ "count": 5, "window_secs": 1800, "premigrate": true })
    );
    assert_eq!(stored().ha_flap().count, 5);
    // 기본값(3번, 600초, 끔)은 필드를 뺀다.
    let (status, got) = admin
        .patch(
            "/settings",
            json!({ "ha_flap": { "count": 3, "window_secs": 600, "premigrate": false } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert!(got["spec"].get("ha_flap").is_none(), "{got}");
    assert_eq!(stored().ha_flap, None);

    let operator = env.user("op", "operator").await;
    assert_error(
        &operator
            .patch("/settings", json!({ "ha_flap": { "count": 5 } }), None)
            .await,
        StatusCode::FORBIDDEN,
        "forbidden",
    );

    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.features.retain(|f| f != HA_FLAP);
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    let got = admin
        .patch("/settings", json!({ "ha_flap": { "count": 5 } }), None)
        .await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    assert_eq!(stored().ha_flap, None);
}

/// 최적 배치: 준 값만 바꾸고, 모두 기본이면 적지 않으며, 문턱은 1~50이고, `placement`를 모르는 노드가 있으면 409, admin만
/// 바꾼다.
#[tokio::test]
async fn placement_settings_merge_and_wait_for_the_feature() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let stored = || {
        env.cluster
            .get_by_name::<SettingsSpec>(SETTINGS_NAME)
            .unwrap()
            .map(|s| s.spec)
            .unwrap_or_default()
    };
    for bad in [
        json!({ "placement": { "threshold": 0 } }),
        json!({ "placement": { "threshold": 51 } }),
        json!({ "placement": { "policy": "spread" } }),
        json!({ "placement": { "interval": 60 } }),
    ] {
        let got = admin.patch("/settings", bad.clone(), None).await;
        assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
    }
    let got = admin
        .patch(
            "/settings",
            json!({ "placement": { "threshold": 0 } }),
            None,
        )
        .await;
    assert_eq!(
        got.1["message"],
        "placement.threshold must be between 1 and 50 (got 0)"
    );
    let (status, got) = admin
        .patch(
            "/settings",
            json!({ "placement": { "mode": "auto", "threshold": 20 } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(
        got["spec"]["placement"],
        json!({ "mode": "auto", "threshold": 20 })
    );
    // 준 값만 바꾼다.
    let (_, got) = admin
        .patch(
            "/settings",
            json!({ "placement": { "policy": "pack" } }),
            None,
        )
        .await;
    assert_eq!(
        got["spec"]["placement"],
        json!({ "policy": "pack", "mode": "auto", "threshold": 20 })
    );
    assert_eq!(
        stored().placement(),
        PlacementSettings {
            policy: PlacementPolicy::Pack,
            mode: PlacementMode::Auto,
            threshold: 20,
        }
    );
    // 모두 기본으로 되돌리면 적지 않는다.
    let (status, got) = admin
        .patch(
            "/settings",
            json!({ "placement": { "policy": "balance", "mode": "recommend", "threshold": 15 } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert!(got["spec"].get("placement").is_none(), "{got}");
    assert_eq!(stored().placement, None);

    // 운영자는 바꾸지 못한다.
    let operator = env.user("op", "operator").await;
    assert_error(
        &operator
            .patch("/settings", json!({ "placement": { "mode": "off" } }), None)
            .await,
        StatusCode::FORBIDDEN,
        "forbidden",
    );

    // `placement`를 모르는 노드가 있으면 거절한다.
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.features.retain(|f| f != PLACEMENT);
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    let got = admin
        .patch("/settings", json!({ "placement": { "mode": "off" } }), None)
        .await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    assert_eq!(stored().placement, None);
}

/// 계획 76: DR 실행의 동시 복원·시작 수(1~32, 기본 4는 쓰지 않음 — 새 실행이 쓰는 것은 `tests/dr.rs`). 모든 노드가
/// `dr-plans`를 알아야 한다.
#[tokio::test]
async fn dr_max_parallel_is_checked_and_stored() {
    let env = Env::start().await;
    let admin = env.admin().await;
    for bad in [
        json!({ "dr_max_parallel": 0 }),
        json!({ "dr_max_parallel": 33 }),
    ] {
        let got = admin.patch("/settings", bad, None).await;
        assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
    }
    let (status, got) = admin
        .patch("/settings", json!({ "dr_max_parallel": 8 }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["spec"]["dr_max_parallel"], 8);
    let stored = || {
        env.cluster
            .get_by_name::<SettingsSpec>(SETTINGS_NAME)
            .unwrap()
            .unwrap()
            .spec
    };
    assert_eq!(stored().dr_max_parallel(), 8);
    let (_, got) = admin
        .patch("/settings", json!({ "dr_max_parallel": 4 }), None)
        .await;
    assert!(got["spec"].get("dr_max_parallel").is_none(), "{got}");
    assert_eq!(stored().dr_max_parallel(), 4);
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status
        .features
        .retain(|f| f != orbivisor_types::node::DR_PLANS);
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    let got = admin
        .patch("/settings", json!({ "dr_max_parallel": 0 }), None)
        .await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
}

/// 계획 87: 계량 설정(켜기·끄기, 시간 칸 31~1100일·날 합 1~10년). 켠 적이 있다는 표시라 기본값이어도 쓴다. 모든 노드가
/// `metering`을 알아야 한다.
#[tokio::test]
async fn metering_settings_are_checked_and_stored() {
    let env = Env::start().await;
    let admin = env.admin().await;
    for bad in [
        json!({ "metering": { "hourly_retention_days": 30 } }),
        json!({ "metering": { "hourly_retention_days": 1101 } }),
        json!({ "metering": { "retention_years": 0 } }),
        json!({ "metering": { "retention_years": 11 } }),
    ] {
        let got = admin.patch("/settings", bad, None).await;
        assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
    }
    let stored = || {
        env.cluster
            .get_by_name::<SettingsSpec>(SETTINGS_NAME)
            .unwrap()
            .map(|s| s.spec.metering)
    };
    let (status, got) = admin
        .patch(
            "/settings",
            json!({ "metering": { "enabled": false, "hourly_retention_days": 500 } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(
        got["spec"]["metering"],
        json!({ "enabled": false, "hourly_retention_days": 500, "retention_years": 5 })
    );
    let (_, got) = admin
        .patch(
            "/settings",
            json!({ "metering": { "enabled": true } }),
            None,
        )
        .await;
    assert_eq!(got["spec"]["metering"]["hourly_retention_days"], 500);
    let m = stored().flatten().unwrap();
    assert!(m.enabled && m.retention_years == 5);
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status
        .features
        .retain(|f| f != orbivisor_types::node::METERING);
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    let got = admin
        .patch(
            "/settings",
            json!({ "metering": { "enabled": false } }),
            None,
        )
        .await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
}

/// 계획 104: 잠금 모드 — 예외 사용자 검사(400), strict는 `confirm: "strict"`(400), 기능 `lockdown`이 없는 노드가 있으면
/// 409 `feature_unavailable`(off는 받음), `off`는 설정에서 지우고, 바꿈은 감사에 남는다.
#[tokio::test]
async fn lockdown_is_checked_confirmed_and_audited() {
    use orbivisor_types::audit::{AuditEntry, AuditQuery};
    use orbivisor_types::lockdown::{LockdownMode, LockdownSettings};
    let env = Env::start().await;
    let admin = env.admin().await;
    let patch = |body: Value| {
        let admin = &admin;
        async move {
            admin
                .patch("/settings", json!({ "lockdown": body }), None)
                .await
        }
    };
    for users in [json!(["root"]), json!(["Admin"]), json!(["a".repeat(33)])] {
        let got = patch(json!({ "mode": "normal", "exception_users": users })).await;
        assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
    }
    let many: Vec<String> = (0..17).map(|i| format!("u{i}")).collect();
    let got = patch(json!({ "mode": "normal", "exception_users": many })).await;
    assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
    let got = patch(json!({ "mode": "strict" })).await;
    assert_error(&got, StatusCode::BAD_REQUEST, "confirmation_required");
    let got = patch(json!({ "mode": "strict", "confirm": "yes" })).await;
    assert_error(&got, StatusCode::BAD_REQUEST, "confirmation_required");

    let stored = || {
        env.cluster
            .get_by_name::<SettingsSpec>(SETTINGS_NAME)
            .unwrap()
            .and_then(|s| s.spec.lockdown)
    };
    let (status, got) = patch(json!({ "mode": "normal", "exception_users": ["admin"] })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(
        got["spec"]["lockdown"],
        json!({ "mode": "normal", "exception_users": ["admin"] })
    );
    let (status, got) = patch(json!({ "mode": "strict", "confirm": "strict" })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(
        stored(),
        Some(LockdownSettings {
            mode: LockdownMode::Strict,
            exception_users: vec![],
        })
    );

    // 기능 `lockdown`을 모르는 노드가 있으면 off만 받는다.
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status
        .features
        .retain(|f| f != orbivisor_types::node::LOCKDOWN);
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    let got = patch(json!({ "mode": "normal" })).await;
    assert_error(&got, StatusCode::CONFLICT, "feature_unavailable");
    let (status, got) = patch(json!({ "mode": "off", "exception_users": ["admin"] })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert!(got["spec"].get("lockdown").is_none(), "{got}");
    assert_eq!(stored(), None);

    let deadline = std::time::Instant::now() + common::WAIT;
    let details: Vec<Option<String>> = loop {
        let entries: Vec<AuditEntry> = env
            .state
            .audit
            .read(AuditQuery {
                since: 0,
                until: u64::MAX,
                user: None,
                action: Some("PATCH /settings".into()),
                limit: 1000,
                folders: None,
                folder_paths: Vec::new(),
            })
            .await
            .unwrap();
        let details: Vec<_> = entries.into_iter().filter_map(|e| e.detail).collect();
        if details.len() >= 3 {
            break details.into_iter().map(Some).collect();
        }
        assert!(std::time::Instant::now() < deadline, "{details:?}");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    assert_eq!(
        details,
        [
            Some("settings lockdown mode=off except=[admin]".to_string()),
            Some("settings lockdown mode=strict except=[]".to_string()),
            Some("settings lockdown mode=normal except=[admin]".to_string()),
        ]
    );
}

/// 역할별 메뉴: 역할마다 숨길 항목을 고르고(차례·겹침 정리), 숨길 수 없는 것과 꼴이 틀린 것은 400, 모두 보이면 칸이 빠진다. 관리자만
/// 바꾸고, `role-menus`를 모르는 노드가 있으면 409다.
#[tokio::test]
async fn hidden_menus_are_checked_admin_only_and_wait_for_the_feature() {
    let env = Env::start().await;
    let admin = env.admin().await;
    for bad in [
        json!({ "viewer": ["dashboard"] }),
        json!({ "admin": ["users"] }),
        json!({ "operator": ["net/work"] }),
        json!({ "operator": [""] }),
        json!({ "auditor": ["a".repeat(41)] }),
        json!({ "viewer": (0..65).map(|i| format!("m{i}")).collect::<Vec<_>>() }),
        json!({ "none": ["networks"] }),
        json!(["networks"]),
    ] {
        let got = admin
            .patch("/settings", json!({ "hidden_menus": bad }), None)
            .await;
        assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
    }
    let (status, got) = admin
        .patch(
            "/settings",
            json!({ "hidden_menus": { "viewer": ["storage", "network", "securityGroups", "storage"], "operator": ["users"] } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(
        got["spec"]["hidden_menus"],
        json!({ "viewer": ["network", "securityGroups", "storage"], "operator": ["users"] })
    );
    // 그 역할의 사용자가 읽고, 바꾸지는 못한다.
    let viewer = env.user("viewer", "viewer").await;
    let (status, seen) = viewer.get("/settings").await;
    assert_eq!(status, StatusCode::OK, "{seen}");
    assert_eq!(seen["spec"]["hidden_menus"], got["spec"]["hidden_menus"]);
    let got = viewer
        .patch("/settings", json!({ "hidden_menus": {} }), None)
        .await;
    assert_eq!(got.0, StatusCode::FORBIDDEN, "{}", got.1);
    // 숨긴 것이 없으면 칸이 빠진다(옛 모양).
    let (status, got) = admin
        .patch("/settings", json!({ "hidden_menus": {} }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert!(got["spec"].get("hidden_menus").is_none(), "{got}");

    let mut old: orbivisor_types::node::Node = Resource::new(
        "old",
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "10.0.0.9:8006".into(),
            maintenance: false,
            witness: true,
            roles: None,
            gpu: None,
        },
    );
    old.status.version = Some(orbivisor_types::version::BUILD.into());
    env.cluster.create(&old).await.unwrap();
    let got = admin
        .patch(
            "/settings",
            json!({ "hidden_menus": { "viewer": ["network"] } }),
            None,
        )
        .await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
}
