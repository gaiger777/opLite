//! VMware 이전 보고서와 실패 한꺼번에 다시(계획 113 §3): 계획·항목을 클러스터에 바로 두고(vSphere 없이) 보고서 JSON·CSV의
//! 셈과 retry-failed의 다시 한 항목·건너뛴 항목을 본다.

mod common;

use common::Env;
use orbivisor_types::vmware::{VmwareMigration, VmwareMigrationSpec, VmwareVm, VmwareVmSpec};
use reqwest::StatusCode;
use serde_json::json;
use uuid::Uuid;

async fn seed(env: &Env, phase: &str) -> Uuid {
    let m: VmwareMigration = serde_json::from_value(json!({
        "id": Uuid::now_v7(), "name": "wave-1", "revision": 0, "labels": {},
        "spec": { "source": Uuid::now_v7(), "mode": "warm" },
        "status": { "phase": phase }
    }))
    .unwrap();
    env.cluster.create(&m).await.unwrap();
    let disk = |volume: Option<Uuid>, copied: u64| {
        json!({ "key": 2000, "file": "[ds] x-flat.vmdk", "capacity_bytes": 1000,
                "volume": volume, "copied_bytes": copied, "last_delta_bytes": 10 })
    };
    let items = [
        (
            "web01",
            json!({ "state": "done", "rounds": 3, "downtime_s": 40, "disks": [disk(Some(Uuid::now_v7()), 1000)] }),
        ),
        (
            "web02",
            json!({ "state": "done", "rounds": 2, "downtime_s": 80, "disks": [disk(Some(Uuid::now_v7()), 1000)] }),
        ),
        // 복사를 시작한 뒤 실패 — 다시 하면 동기화로
        (
            "db01",
            json!({ "state": "failed", "rounds": 1, "error": "sync failed", "disks": [disk(Some(Uuid::now_v7()), 500)] }),
        ),
        // 시작하지 않고 실패(미리 확인) — 다시 하려면 원본에 닿아야 한다(여기는 없음 → 건너뜀)
        (
            "app01",
            json!({ "state": "failed", "error": "=blocked, \"quoted\"" }),
        ),
    ];
    for (name, status) in items {
        let v: VmwareVm = serde_json::from_value(json!({
            "id": Uuid::now_v7(), "name": format!("wave-1-{name}"), "revision": 0, "labels": {},
            "spec": { "migration": m.id, "source_ref": format!("DC1/vm/{name}"),
                      "instance_uuid": format!("u-{name}"), "target_name": name },
            "status": status
        }))
        .unwrap();
        env.cluster.create(&v).await.unwrap();
        // 상태는 만들 때 버려지므로 따로 적는다.
        env.cluster
            .update_status::<VmwareVmSpec>(v.id, &v.status)
            .await
            .unwrap();
    }
    env.cluster
        .update_status::<VmwareMigrationSpec>(m.id, &m.status)
        .await
        .unwrap();
    m.id
}

#[tokio::test]
async fn report_counts_and_exports_csv() {
    let env = Env::start().await;
    let admin = env.admin().await;
    seed(&env, "running").await;
    let (status, r) = admin.get("/vmware-migrations/wave-1/report").await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["migration"], "wave-1");
    assert_eq!(r["mode"], "warm");
    let s = &r["summary"];
    assert_eq!(s["vms"], 4);
    assert_eq!(s["by_state"], json!({ "done": 2, "failed": 2 }));
    assert_eq!(s["capacity_bytes"], 3000);
    assert_eq!(s["copied_bytes"], 2500);
    assert_eq!(s["downtime_s"], json!({ "count": 2, "avg": 60, "max": 80 }));
    let names: Vec<&str> = r["vms"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["app01", "db01", "web01", "web02"]);

    let resp = admin
        .http
        .get(format!(
            "{}/api/v1/vmware-migrations/wave-1/report?format=csv",
            admin.base
        ))
        .bearer_auth(admin.token.clone().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(
        resp.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/csv")
    );
    assert!(
        resp.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .contains("wave-1-report.csv")
    );
    let text = resp.text().await.unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 5, "{text}");
    assert!(lines[0].starts_with("name,source,state,"));
    assert_eq!(
        lines[1],
        "app01,DC1/vm/app01,failed,0,0,0,0,,,,0,\"'=blocked, \"\"quoted\"\"\""
    );

    let (status, e) = admin
        .get("/vmware-migrations/wave-1/report?format=pdf")
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{e}");
}

#[tokio::test]
async fn retry_failed_retries_what_it_can() {
    let env = Env::start().await;
    let admin = env.admin().await;
    seed(&env, "running").await;
    let (status, got) = admin
        .post("/vmware-migrations/wave-1/actions/retry-failed", json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["retried"], json!(["db01"]));
    let skipped = got["skipped"].as_array().unwrap();
    assert_eq!(skipped.len(), 1, "{got}");
    assert_eq!(skipped[0]["name"], "app01");
    let db = env
        .cluster
        .get_by_name::<VmwareVmSpec>("wave-1-db01")
        .unwrap()
        .unwrap();
    assert_eq!(db.status.state.as_str(), "syncing");
    assert!(db.status.error.is_none());
}

#[tokio::test]
async fn retry_failed_needs_a_running_or_paused_plan() {
    let env = Env::start().await;
    let admin = env.admin().await;
    seed(&env, "draft").await;
    let (status, e) = admin
        .post("/vmware-migrations/wave-1/actions/retry-failed", json!({}))
        .await;
    assert_eq!(
        (status, e["code"].as_str()),
        (StatusCode::CONFLICT, Some("migration_state")),
        "{e}"
    );
}
