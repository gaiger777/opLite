# 모의 재현 기록

`439f0bb0`의 제품 소스를 별도 디렉터리에 풀고 시험만 추가했다. 원본 제품 파일과 기존 시험은 변경하지 않았다. 아래 시험은 의심 현상이 관찰될 때 통과하도록 작성했다. 수정 후에는 기대값을 다시 정해야 한다. [상태 대장](issues.tsv)과 [원본 시험 결과](tests.tsv)를 함께 본다.

| 항목 | 입력과 조작 | 실제 결과 | 확인한 범위 |
|---|---|---|---|
| Q-2031 | 디스크 한도 100 MiB인 폴더에 제한 60 MiB인 공유 폴더를 만든 뒤 사용량을 읽고 41 MiB를 더 요청 | 조회값 두 곳 모두 0바이트, 생성은 409 `quota_exceeded` | 모의 Ceph 환경에서 실제 API와 저장소 판정. 이동 미리 보기는 코드 대조 |
| Q-2032 | 자동분 99개가 남아 있는 상태에서 보존 수를 1로 낮추고 수동 촬영 후 자동 작업 실행 | 수동 촬영은 성공해 총 100개. 자동 촬영은 한도 오류로 실패. 이어진 수동 요청도 202 뒤 작업 실패 | 기존 자동분은 상태에 주입. 스케줄러의 실제 시계는 기다리지 않음 |
| Q-2033 | 게스트를 `patch.iso`로 확인한 뒤 모의 에이전트가 상세 응답을 주지 않도록 하고 주기 확인 실행 | 원본 식별자가 있던 요약이 `AgentOld` 및 `source=None`으로 변경 | 조회 실패 뒤의 저장 상태. 후속 저장소 접속과 실제 OS 변경은 확인하지 않음 |
| Q-2034 | 발생 중인 경보가 없고 대기 경보만 있는 응답을 진단 화면에 제공 | 결론에 `This alert has already cleared.`, 같은 화면의 시간표에 `Alert pending: cpu-hot` | 브라우저 컴포넌트와 모의 응답. 실제 서버가 이 응답을 주는 시점은 미확인 |
| Q-2035 | NFS 마운트 명령이 프로토콜 미지원으로 실패하도록 설정 | `vers=4.1`·`vers=4.1,hard`는 버전을 빼고 두 번째 시도. `hard,vers=4.1`·`nfsvers=4.1`·`vers=4.2`는 한 번만 시도 | 전달한 옵션과 횟수. 실제 서버 협상 결과는 미확인 |
| Q-2036 | 1 MiB인 공유 폴더의 편집 창에서 아무 값도 바꾸지 않고 저장 | `0.001` GiB를 표시하고 1,048,576바이트 대신 1,073,742바이트를 PATCH로 보냄 | 모의 서버에서 요청 본문과 리비전을 확인. 저장소에 적용하지 않음 |

## 재실행 방법

아래 코드는 재현용 시험이다. Rust 예제는 기존 시험의 내부 도우미와 같은 범위에서 사용한다. 웹 예제는 Vitest와 기존 테스트 서버를 사용한다. 진단 예제만 별도 파일로 저장하고 공유 폴더 예제는 기존 시험 옆에 붙인다. 같은 시험을 중복 집계하지 않도록 추가 실행 결과는 원본 시험과 나눴다.

```sh
cargo test --locked -p orbivisor-api --test ceph_tasks --test guest_patches -- delta_ --nocapture --test-threads=1
cargo test --locked -p orbivisord --bin orbivisord -- delta_explicit_nfs --nocapture
cd web
pnpm exec vitest run src/diagnose/PendingOnlyReview.test.tsx src/shares/shares.test.tsx --maxWorkers=1 -t 'shows both pending|roundtrip 1MiB'
```

### Q-2031과 Q-2032

`crates/orbivisor-api/tests/ceph_tasks.rs`의 시험들과 같은 범위에 둔다.

```rust
#[tokio::test]
async fn delta_quota_view() {
    let c = Ceph::start().await;
    shares_ready(&c).await;
    let (code, folder) = c
        .admin
        .post(
            "/folders",
            json!({"name":"lab","kind":"storage","parent":null,"quota":{"disk_bytes":100u64<<20}}),
        )
        .await;
    assert_eq!(code, 201, "{folder}");
    let id = folder["id"].as_str().unwrap();
    let req = |name: &str, m: u64| json!({"name":name,"spec":{"pool":"files","folder":id,"quota_bytes":m<<20}});
    let (status, task) = c.admin.post("/shares", req("alpha", 60)).await;
    assert_eq!(status, 202, "{task}");
    let task = c.admin.wait_task(&task).await;
    assert_eq!(state(&task), "succeeded", "{task}");
    let (status, usage) = c.admin.get(&format!("/folders/{id}/usage")).await;
    assert_eq!(status, 200, "{usage}");
    println!("usage={usage}");
    let (status, reject) = c.admin.post("/shares", req("beta", 41)).await;
    println!("status={status} err={}", reject["code"]);
    assert_eq!(status, 409, "{reject}");
    assert_eq!(reject["code"], "quota_exceeded");
    assert_eq!(usage["usage"]["disk_bytes"], 0);
    assert_eq!(usage["limits"][0]["usage"]["disk_bytes"], 0);
}
#[tokio::test]
async fn delta_schedule_room() {
    use orbivisor_types::share::{ShareSnapshot, ShareSpec};
    let c = Ceph::start().await;
    shares_ready(&c).await;
    let req =
        json!({"name":"docs","spec":{"pool":"files","snapshots":{"every_hours":1,"keep":99}}});
    let (st, task) = c.admin.post("/shares", req).await;
    assert_eq!(st, 202, "{task}");
    assert_eq!(state(&c.admin.wait_task(&task).await), "succeeded");
    let s = c
        .env
        .cluster
        .get_by_name::<ShareSpec>("docs")
        .unwrap()
        .unwrap();
    let mut status = s.status.clone();
    status.snapshots = (1..=99u64)
        .map(|i| ShareSnapshot {
            name: format!("auto-{i}"),
            created_at: i,
            scheduled: true,
        })
        .collect();
    c.env
        .cluster
        .update_status::<ShareSpec>(s.id, &status)
        .await
        .unwrap();
    let (sc, body) = c
        .admin
        .patch(
            "/shares/docs",
            json!({"snapshots":{"every_hours":1,"keep":1}}),
            None,
        )
        .await;
    println!("plan response {sc}");
    if sc == 202 {
        assert_eq!(state(&c.admin.wait_task(&body).await), "succeeded");
    } else {
        assert_eq!(sc, 200, "{body}");
    }
    let (sc, first) = c
        .admin
        .post("/shares/docs/snapshots", json!({"name":"manual"}))
        .await;
    assert_eq!(sc, 202, "{first}");
    assert_eq!(state(&c.admin.wait_task(&first).await), "succeeded");
    let full = c
        .env
        .cluster
        .get_by_name::<ShareSpec>("docs")
        .unwrap()
        .unwrap();
    assert_eq!(full.status.snapshots.len(), 100);
    let auto = c
        .run(
            TaskOp::ShareSnapshotCreate {
                name: "next".into(),
                scheduled: true,
            },
            s.id,
        )
        .await;
    println!("auto state={}", state(&auto));
    assert_eq!(state(&auto), "failed", "{auto}");
    assert!(auto.to_string().contains("at most 100"), "{auto}");
    let (sc, next) = c
        .admin
        .post("/shares/docs/snapshots", json!({"name":"more"}))
        .await;
    assert_eq!(sc, 202, "{next}");
    let result = c.admin.wait_task(&next).await;
    assert_eq!(state(&result), "failed", "{result}");
    assert!(result.to_string().contains("at most 100"), "{result}");
}
```

### Q-2033

`crates/orbivisor-api/tests/guest_patches.rs`의 모의 게스트와 같은 범위에 둔다.

```rust
#[tokio::test]
async fn delta_iso_agent_error() {
    let (env, admin, patches) = env().await;
    let closed = running_vm(&env, &admin, "closed").await;
    let file = iso(&env).await;
    let done = run(
        &admin,
        "/vms/closed/os-patches/check",
        json!({"source":"patch.iso"}),
    )
    .await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(brief(&env, closed).source, Some(file));
    give(&env, closed, None);
    let agent = GuestPatchAgent::spawn(patches.clone());
    let deadline = tokio::time::Instant::now() + WAIT;
    while brief(&env, closed).problem.is_none() {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    agent.shutdown().await;
    let after = brief(&env, closed);
    println!("after={:?} source={:?}", after.problem, after.source);
    assert_eq!(after.problem, Some(OsPatchProblem::AgentOld));
    assert!(after.source.is_none());
}
```

### Q-2034

`web/src/diagnose/PendingOnlyReview.test.tsx`에 둔다.

```tsx
import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { DiagnosePage } from "@/diagnose/DiagnosePage";
import { diagnoseHref } from "@/diagnose/link";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

it("shows both pending and cleared for a diagnosis with one pending alert and no firing alerts", async () => {
  const user = userEvent.setup();
  const at = Date.UTC(2026, 11, 19, 3, 0, 0);
  const id = "00000001-0000-4000-8000-000000000000/node/00000002-0000-4000-8000-000000000000";
  const condition = "node_metric";
  mockLists({});
  server.use(
    http.get(apiUrl("/ai/disclosure"), () => HttpResponse.json({ enabled: false })),
    http.get(apiUrl("/diagnose"), () =>
      HttpResponse.json({
        at,
        checked_at: at + 1000,
        condition,
        target: { kind: "alert", id, name: "cpu-hot · n1" },
        symptom: "general",
        window: { from: at - 900000, to: at + 900000 },
        checks: [
          {
            id: "firing_alerts",
            title_code: "firing_alerts",
            state: "ok",
            detail_code: "no_firing_alerts",
          },
        ],
        timeline: [
          {
            at,
            source: "alert",
            level: "warning",
            title_code: "alert_pending",
            params: { rule: "cpu-hot", subject: "n1", condition },
            href: "/alerts",
          },
        ],
      }),
    ),
  );
  renderPage(<DiagnosePage />, { path: "/diagnose", url: diagnoseHref("alert", id) });
  const conclusion = await screen.findByRole("region", { name: "Cause and fix" });
  expect(conclusion).toHaveTextContent("This alert has already cleared.");
  await user.click(
    screen.getByText(/related record.*15 minutes|related record.*15 minutes|15 minutes around/i, {
      selector: "summary",
    }),
  );
  const row = await screen.findByText(/Alert pending: cpu-hot/);
  expect(row).toBeVisible();
});
```

### Q-2035

`crates/orbivisord/src/pools.rs` 안에서 `FakeMount`를 정의한 시험 모듈에 둔다.

```rust
#[tokio::test]
async fn delta_explicit_nfs() {
    let fake = FakeMount::default();
    *fake.mount_error.lock().unwrap() = Some("mount.nfs: Protocol not supported".into());
    for (input, expected) in [
        ("vers=4.1", 2),
        ("nfsvers=4.1", 1),
        ("vers=4.2", 1),
        ("hard,vers=4.1", 1),
        ("vers=4.1,hard", 2),
    ] {
        let args = mount_args("nas", "/srv/vm", Some(input), Path::new("/p"));
        mount_nfs(&fake, &args).await.unwrap_err();
        let calls = fake.calls();
        println!("{input} -> {calls:?}");
        assert_eq!(calls.len(), expected);
        if expected == 2 {
            assert!(!calls[1].contains("vers="));
        }
    }
}
```

### Q-2036

`web/src/shares/shares.test.tsx`의 기존 도우미와 같은 범위에 둔다.

```tsx
it("roundtrip 1MiB", async () => {
  const docs = share("docs", { quota_bytes: 1048576 }, { snapshots: [] });
  const sent = serve([docs], []);
  renderPage(<SharesPage />, { as: ADMIN });
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: /^Edit/ }));
  const limit = await screen.findByLabelText("Size limit (GiB)");
  expect(limit).toHaveValue("0.001");
  await user.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({
    call: `PATCH /shares/${docs.id}`,
    match: "7",
    body: { quota_bytes: 1073742, snapshots: null },
  });
});
```
