# 계획 179 — 업그레이드 롤백 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 올린 뒤 문제가 있으면 설정 › 업데이트에서 앞 판으로 내려가고, 내려가면 안 되는 때는 무엇 때문인지 보인다.

**Architecture:** 내려갈 판의 `orbivisord check-state`가 지금 상태(Raft 상태·남은 로그·설정·로컬 기록)를 자기 자료형으로 읽어 본다. 노드마다 Task가
묶음에서 그 바이너리를 꺼내 돌리고 결과를 묶음 상태에 적는다. 내려가기는 지금의 클러스터 업그레이드 실행기를 그대로 쓰고 spec에 `rollback`만 더한다.

**Tech Stack:** Rust(axum, openraft, redb, serde), React/TypeScript, RPM·deb.

**Spec:** `docs/superpowers/specs/2026-12-28-plan179-upgrade-rollback-design.md`

## 초안에서 바꾼 것 (설계 문서도 함께 고침)

- `rollback_floor`는 묶음 목록이 아니라 바이너리의 상수다. `BundleManifest`는 모르는 칸을 거절해, 칸을 더하면 옛 노드가 새 묶음을 못 읽는다.
- `lossy`는 지금 판의 `check-state`도 함께 돌려, 지금 판도 똑같이 잃는 칸은 뺀다(기본값 생략·별칭 때문의 거짓 경보).
- 노드에서 손으로 하는 되돌리기는 `orbivisord rollback-local`이다(멈춘 노드에서 도는 `recover-quorum`과 같은 자리).
- "노드 하나만" 고르기는 두지 않는다. 앞 판 그대로인 노드는 저절로 건너뛴다.
- 만든 뒤의 다시 확인은 따로 두지 않는다. 노드마다 패키지를 깔기 직전의 확인이 그 일을 한다(기능 거르기는 만든 순간부터).

## Global Constraints

- 기능 이름 `upgrade-rollback`(`UPGRADE_ROLLBACK`)을 `FEATURES` 끝에 더한다. 모든 노드가 알릴 때만 확인·롤백을 받는다(409 `cluster_upgrading`).
- `check-state`의 출력·오류·로그에 **값을 적지 않는다**. 종류·이름·id·칸의 길·갈래만.
- `check-state`는 상태를 디스크에 쓰지 않는다. 표준 입력을 읽기 전에 그룹을 버리고 uid·gid 65534로 바꾸고 `no_new_privs`를 켜고 네트워크를 끊는다.
- `unreadable`은 알고도 넘어갈 길이 없다. `lossy`는 `accept_loss: true`가 있어야 한다.
- 꺼낸 바이너리는 묶음 서명·SHA-256·RPM 서명(지금 있는 `plan`·`intact`·`check_signatures`)을 지난 패키지에서만 온다.
- 권한은 업그레이드와 같은 admin, 감사에 남는다. 앞 판 묶음을 저절로 지우지 않는다.
- 저장 자료형이 바뀌면 `crates/orbivisord/src/data-format.txt`에 지문. `DATA_FORMAT`은 1 그대로. 새 Task 팔은 `boxed(|| …)`.
- API 빌드는 `JOBS=1`, GitHub CI를 시작하지 않는다, `git commit -a` 금지. 화면 글은 한국어·영어 둘 다, 지어낸 낱말 금지.
- 커밋 끝: `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>`

## Review Focus

1. 비밀이 든 칸의 꼴이 틀릴 때 — 까닭 글에 값이 새지 않아야 한다(Task 1).
2. 확인한 뒤 새 판에서만 쓰는 기록을 만들고 시작 — 깔기 직전 확인이 막고 그 노드는 새 판 그대로 돈다(Task 3).
3. 되돌리는 도중 데몬이 앞 판으로 다시 떠 Task를 이어 볼 때 — 실패가 아니라 성공으로 끝난다(Task 3).
4. 되돌리는 도중 새 기능 쓰기 — 이미 내려간 노드가 없어도 만든 순간부터 409(Task 4).
5. 앞 판에 `check-state`가 없음 — "명령 실패"가 아니라 이 판으로는 화면에서 내려갈 수 없다는 까닭(Task 2).

---

### Task 1: `orbivisord check-state`

**Files:**
- Create: `crates/orbivisor-types/src/state_check.rs`(입출력 자료형, 값 견주기), `crates/orbivisord/src/check_state.rs`(명령)
- Modify: `crates/orbivisor-types/src/lib.rs`, `crates/orbivisor-cluster/src/lib.rs`·`log_store.rs`·`cluster.rs`, `crates/orbivisord/src/main.rs`
- Test: 두 새 파일의 `mod tests`, `crates/orbivisor-cluster/tests/single_node.rs`

**Interfaces — Produces:**

```rust
// orbivisor_types::state_check
pub const CHECK_FORMAT: u32 = 1;
/// 표준 입력: 한 줄에 JSON 하나. 첫 줄은 Head
#[serde(rename_all = "snake_case")]
pub enum CheckItem {
    Head { format: u32, data_format: u32, schema_version: u32 },
    Object { kind: String, resource: serde_json::Value },
    History { row: serde_json::Value },
    Log { index: u64, entry: serde_json::Value },
    Config { text: String },
    File { file: LocalFile, owner: String, body: serde_json::Value },
}
#[serde(rename_all = "kebab-case")]
pub enum LocalFile { FtSeat, Container, LiveRestore, Replica, Promote, Promoted, MeteringOpen,
                     Hardware, Confidential, DiskMove, Pinning, Lockdown }
pub enum StateProblemLevel { Unreadable, Lossy }          // snake_case
pub struct StateProblem { pub level: StateProblemLevel, pub what: String, pub name: String,
                          pub id: Option<Uuid>, pub paths: Vec<String>, pub reason: String }
pub struct StateReport { pub format: u32, pub version: String, pub data_format: u32, pub schema_version: u32,
                         pub features: Vec<String>, pub checked: u64, pub problems: Vec<StateProblem>, pub more: u64 }
pub const MAX_PROBLEMS: usize = 200;                 // 넘는 것은 more에 수만
pub fn lost_paths(input: &Value, output: &Value) -> Vec<String>;   // "spec.nics[].zone" 꼴, 겹치면 하나
pub fn safe_reason(e: &serde_json::Error) -> String;
impl StateReport { pub fn without(self, baseline: &StateReport) -> StateReport; }
// orbivisor_cluster
impl Cluster { pub fn raw_log(&self) -> Result<Vec<(u64, serde_json::Value)>, ClusterError>; } // 풀지 않은 JSON 그대로
```

- `kind`는 글자열이다: 앞 판이 모르는 종류를 줄 전체의 오류가 아니라 그 기록의 `unreadable`로 만들려고.
- `CheckItem`을 모르는 줄은 `unreadable`(what `input`)이다.
- 종류마다 `Resource<Spec, Status>`로 풀어 다시 적는 곳은 `Kind`에 대한 빠짐없는 `match` 하나(`_` 팔 금지 — 새 종류를 더하면 컴파일이 실패).

- [ ] **Step 1: 실패하는 시험** (`state_check.rs`)

```rust
#[test]
fn lost_paths_names_the_missing_fields_only() {
    let input = json!({"a": 1, "nics": [{"mac": "x", "zone": "z"}, {"zone": "q"}], "off": false, "none": null, "e": [], "m": {}, "s": ""});
    let output = json!({"a": 1, "nics": [{"mac": "x"}, {}]});
    assert_eq!(lost_paths(&input, &output), ["nics[].zone"]);
}
#[test]
fn a_changed_value_is_lost_too() {
    assert_eq!(lost_paths(&json!({"a": 5}), &json!({"a": 4})), ["a"]);
}
#[test]
fn reasons_never_carry_values() {
    #[derive(Deserialize, Debug)] #[serde(deny_unknown_fields)] #[allow(dead_code)] struct S { n: u32 }
    let r = |v: Value| safe_reason(&serde_json::from_value::<S>(v).unwrap_err());
    assert!(!r(json!({"n": "hunter2"})).contains("hunter2"));
    assert_eq!(r(json!({"n": 1, "extra": 2})), "unknown field `extra`");
    assert_eq!(r(json!({})), "missing field `n`");
}
#[test]
fn the_baseline_removes_what_the_running_version_loses_too() { /* 같은 (level, what, id, paths)를 뺀다; paths가 더 많으면 남는 길만 남는다 */ }
```

- [ ] **Step 2: 실패 확인** — `cargo test -p orbivisor-types state_check` → 컴파일 오류
- [ ] **Step 3: `state_check.rs` 구현.** `safe_reason`은 `unknown field`·`unknown variant`·`missing field`·`duplicate field`로 시작할 때만 첫 백틱 이름
  (영숫자·`_`·`-`, 64자까지)을 싣고, 나머지는 `"does not match the expected shape"`.
- [ ] **Step 4: 통과 확인** — 같은 명령 → PASS
- [ ] **Step 5: 명령의 실패하는 시험** (`check_state.rs`; `fn check(input: impl BufRead) -> StateReport`를 직접 부름)

```rust
known_state_has_no_problems            // 노드·VM·설정·Task·묶음 하나씩 + 로그 → problems 비고 checked = 줄 수 - 1
an_unknown_kind_is_unreadable          // kind "future-thing" → Unreadable, what "future-thing", name은 resource.name
an_unknown_variant_is_unreadable       // Task op.kind "future-op" → reason "unknown variant `future-op`"
an_unknown_field_is_lossy              // deny가 없는 자료형의 새 칸 → Lossy, paths ["status.future"]
an_unknown_log_command_is_unreadable   // what "raft-log", name은 로그 번호
a_newer_data_format_is_unreadable      // Head의 data_format·schema_version이 이 빌드보다 큼 → what "data-format"
an_unknown_config_section_names_the_section_only // "[future]\npassword='hunter2'" → what "config", 글에 "future"는 있고 "hunter2"는 없음
a_future_file_body_is_unreadable       // LocalFile마다 표로 한 번씩
```

- [ ] **Step 6: `check_state.rs` 구현.** `Command::CheckState`(`#[command(hide = true)]`): 권한 버리기(Linux, root일 때만) → `check(stdin)` → JSON 한 덩이를
  표준 출력에. 문제가 있어도 종료 0, 입력을 읽지 못하면 1. `LocalFile`의 자료형이 다른 크레이트의 비공개면 그 크레이트에
  `pub fn recheck(body: &Value) -> Result<Value, serde_json::Error>`만 연다(자료형은 열지 않는다).
- [ ] **Step 7: `Cluster::raw_log`와 시험** `raw_log_returns_every_remaining_entry`(`single_node.rs`: 쓰기 셋 뒤 줄 수·차례) — 구현, PASS
- [ ] **Step 8: 커밋** `feat(orbivisord): check-state — 앞 판이 지금 상태를 읽을 수 있는지 그 바이너리로 봄(계획 179)`

### Task 2: 노드의 확인 Task

**Files:**
- Create: `crates/orbivisor-api/src/rollback_check.rs`(꺼내기·돌리기·입력 만들기)
- Modify: `crates/orbivisor-types/src/{node,task,update_bundle,container,ft}.rs`, `crates/orbivisor-api/src/{update_bundles,tasks}.rs`, 라우터, `crates/orbivisord/src/member.rs`(로컬 파일 모으개 넘기기), `data-format.txt`
- Test: `crates/orbivisor-api/tests/update_bundles.rs`

**Interfaces:**
- Consumes: Task 1의 자료형, `Cluster::export_state`·`raw_log`
- Produces:

```rust
pub const UPGRADE_ROLLBACK: &str = "upgrade-rollback";           // node.rs
/// 이 판에서 내려갈 수 있는 가장 낮은 판(자료가 읽혀도). OVN 인증서를 바꾼 0.1.18보다 높아야 한다.
pub const ROLLBACK_FLOOR: &str = "0.1.24";                       // update_bundle.rs — check-state가 든 첫 판
TaskOp::NodeRollbackCheck { bundle: Uuid }
pub struct RollbackSeen { pub at: u64, pub from: String, pub error: Option<String>, pub report: Option<StateReport> }
BundleNode { …, pub rollback: Option<RollbackSeen> }             // serde default, 없으면 생략
pub trait LocalState: Send + Sync { fn items(&self) -> Result<Vec<CheckItem>, String>; }   // Config·File 줄
impl BundleInstaller { pub(crate) async fn check_rollback(&self, bundle: &UpdateBundle) -> Result<StateReport, String>; }
POST /update-bundles/{key}/actions/check-rollback → 202 UpdateBundleView
```

- [ ] **Step 1: 실패하는 시험** — 가짜 패키지 도구(`BundleInstaller.rpm` 옆의 `rpm2cpio` 대신 쓰는 셸 스크립트)와 가짜 `orbivisord`로:

```rust
an_older_bundle_prepares_with_oldpackage     // BUILD보다 낮은 묶음: plan이 거절하지 않고 `-U --test --replacepkgs --oldpackage`(deb: `-s … --allow-downgrades`)
a_bundle_below_the_floor_is_refused          // ROLLBACK_FLOOR 아래 → prepare 실패 "cannot go back below 0.1.24"
check_rollback_records_the_report_per_node   // 202, 노드마다 rollback.report; admin이 아니면 403; 감사 "update-bundle check-rollback"
a_version_without_check_state_says_so        // 종료 2(clap) → error "Orbivisor <판> cannot check the current state, so it cannot be a rollback target"
the_check_removes_the_extracted_binary       // 끝나거나 실패해도 임시 폴더가 없다
a_node_without_the_feature_refuses           // 409 cluster_upgrading
```

- [ ] **Step 2: 실패 확인** — `cargo test -p orbivisor-api --test update_bundles`
- [ ] **Step 3: 구현.** 꺼내기: rpm은 `rpm2cpio <파일> | cpio -i --quiet --to-stdout ./usr/bin/orbivisord`, deb는 `dpkg-deb --fsys-tarfile <파일> | tar -xO ./usr/bin/orbivisord`
  → 묶음 폴더의 `.check-<uuid>/orbivisord`(0700, 512 MiB 상한). 돌리기: 빈 환경, 300초 한도, 표준 출력 4 MiB 상한. 같은 입력을 지금 도는
  바이너리(`/proc/self/exe`)로도 돌려 `without`으로 뺀다. `prepare`가 낮은 판이면 끝에 확인도 함께 한다. 확인 API는 상태 백업이 설정돼 있고 도는
  것이 없으면 상태 백업 Task도 하나 만든다.
- [ ] **Step 4: 로컬 파일 모으개** (`orbivisord`): 설정 파일 글, 도는 VM·컨테이너의 상태 폴더, 복제 기록, 투표 노드 파일, `open.json`, `lockdown.json`.
  JSON이 아니면 그 파일을 `body: null`로 준다(앞 판이 `unreadable`로 답한다). 시험 `local_items_cover_every_known_file`(임시 폴더에 하나씩 만들어 `LocalFile`마다 한 줄).
- [ ] **Step 5: 통과 확인 뒤 커밋** `feat(api): 앞 판으로 내려갈 수 있는지 노드마다 확인(계획 179)`

### Task 3: 내려 깔기

**Files:**
- Modify: `crates/orbivisor-api/src/update_bundles.rs`, `crates/orbivisord/src/main.rs`; Create: `crates/orbivisord/src/rollback_local.rs`
- Test: `crates/orbivisor-api/tests/update_bundles.rs`, `rollback_local.rs`의 `mod tests`

**Interfaces:** Consumes `check_rollback`. Produces: `install_script(node, id, accept_loss: bool)`, `TaskOp::NodePackageInstall { bundle, accept_loss }`(`accept_loss`는 기본 false·생략), `orbivisord rollback-local [--yes]`

- [ ] **Step 1: 실패하는 시험**

```rust
installing_an_older_bundle_downgrades            // 스크립트에 --oldpackage(rpm)·--allow-downgrades(deb), 높은 판에는 없음
an_older_bundle_is_checked_again_before_install  // 확인 뒤 새 문제가 생김 → Task 실패, 유닛을 띄우지 않음, 까닭에 종류·이름
lossy_needs_accept_loss                          // Lossy만: false면 실패, true면 깐다
a_resumed_downgrade_does_not_check_again         // resume이고 유닛이 성공 → 성공(확인 바이너리를 부르지 않음)
```

- [ ] **Step 2: 실패 확인 → 구현 → 통과 확인** — `cargo test -p orbivisor-api --test update_bundles`
- [ ] **Step 3: `rollback-local`.** root·데몬 멈춤 확인(`recover-quorum`과 같은 검사) → 멈춘 저장소에서 묶음 목록을 읽어 지금 판보다 낮은 가장 높은 판을 고름 →
  서명·해시·RPM 서명 확인 → 같은 확인 → `--yes` 없으면 할 일만 보임, 있으면 패키지를 깔고 데몬을 켬. 시험:
  `picks_the_highest_older_bundle_that_is_intact`, `refuses_while_the_daemon_runs`, `shows_the_plan_without_yes`, `stops_on_unreadable_records`
- [ ] **Step 4: 커밋** `feat: 앞 판 패키지로 내려 깔기, 멈춘 노드의 rollback-local(계획 179)`

### Task 4: 클러스터 롤백

**Files:**
- Modify: `crates/orbivisor-types/src/upgrade.rs`, `crates/orbivisor-api/src/cluster_upgrades/{mod,manager}.rs`, `crates/orbivisor-api/src/cluster.rs`, 기능을 직접 보는 곳 가운데 "모든 노드가 아는가"를 묻는 것(`host_trust.rs:821`, `ha.rs:885`, `ha_health.rs:746`, `fleet.rs:59`, `fleet_collector.rs:407`), `data-format.txt`
- Test: `upgrade.rs`의 `mod tests`, `crates/orbivisor-api/tests/cluster_upgrades.rs`

**Interfaces — Produces:**

```rust
UpgradeOptions { …, pub rollback: bool, pub accept_loss: bool }            // 둘 다 기본 false·생략
ClusterUpgradeSpec { …, pub rollback: Option<RollbackSpec> }               // 생략 가능
pub struct RollbackSpec { pub features: Vec<String>, pub accept_loss: bool }
/// 노드가 알린 기능에서, 도는 롤백이 내려갈 판이 모르는 것을 뺀다
pub fn shared_features(cluster: &Cluster) -> Result<Option<BTreeSet<String>>, ClusterError>;  // cluster.rs
```

- [ ] **Step 1: 상태 기계의 실패하는 시험** — `rolling_back_may_lose_the_newer_features`(대상이 아는 기능만 줄었는지 봄), `a_feature_the_target_knows_must_not_go_missing`,
  `the_summary_says_rollback`(`"cluster rollback 0.1.25 -> 0.1.24 finished: …"`). `cargo test -p orbivisor-types upgrade` → 실패 → 구현 → 통과
- [ ] **Step 2: API의 실패하는 시험.** 사전 점검 이름과 정도:

| 이름 | 때 | 정도 |
|---|---|---|
| `bundle_older` | `rollback: false`인데 낮은 판(지금 그대로) | 막음 |
| `rollback_not_older` | `rollback: true`인데 어떤 노드도 더 높지 않거나, 더 낮은 노드가 있음 | 막음 |
| `rollback_unchecked` | 내려갈 노드에 이 판(`from == version`)에서 한 1시간 안의 확인이 없음 | 막음 |
| `rollback_failed` | 확인이 오류로 끝남 | 막음 |
| `rollback_unreadable` | `Unreadable`이 있음(노드·종류·이름) | 막음 |
| `rollback_lossy` | `Lossy`가 있음 | `accept_loss`면 주의, 아니면 막음 |
| `state_backup` | 롤백이면 1시간 안의 상태 백업이 없음 | 주의 |

```rust
each_rollback_check_blocks_and_names_the_record
a_rollback_goes_down_node_by_node              // 노드 셋, 하나는 이미 앞 판 → 건너뜀, 끝나면 succeeded
new_feature_writes_are_refused_from_the_start  // 만들자마자(내려간 노드 없음) require_feature(대상이 모르는 기능) → 409, 끝나거나 중단되면 다시 됨
a_rollback_needs_packages_file                 // rollback인데 packages apt·skip → 400
```

- [ ] **Step 3: 구현.** `missing_feature`는 도는 롤백의 `features`에 없는 기능이면 새 판을 도는 모든 노드의 이름을 돌려준다. 위의 다섯 곳은
  `shared_features`를 지난 목록을 본다. 한 노드의 능력만 묻는 곳(GPU 등)은 그대로 둔다.
- [ ] **Step 4: 통과 확인** — `cargo test -p orbivisor-api --test cluster_upgrades`, `cargo test -p orbivisord data_format`
- [ ] **Step 5: 커밋** `feat(api): 클러스터를 앞 판으로 되돌리기(계획 179)`

### Task 5: 화면·CLI·안내서

**Files:**
- Modify: `web/src/settings/{ClusterUpgradeSection,UpdateBundles}.tsx`와 시험, `web/src/i18n`(ko·en), `crates/orbivisorctl/src`의 클러스터 업그레이드 명령, `docs/guide/patching.md`(되돌리기), `docs/support-policy.md`, `docs/index.md`
- Create: `web/src/settings/RollbackDialog.tsx`

**Interfaces:** Consumes Task 2·4의 API. Produces: `orbivisorctl cluster upgrade check-rollback <판> [--wait]`, `… start --bundle <판> --rollback [--accept-loss]`, `… history`

- [ ] **Step 1: 실패하는 웹 시험**

```text
shows the running version, and the versions per node when they differ
marks the current bundle "지금 판" and the one just below it "롤백용"
opens "이 판으로 되돌리기" only for older bundles, admin only
lists unreadable records by kind and name and disables 시작
asks to accept the fields that would be lost before 시작 is enabled
warns that rollback becomes impossible when the 롤백용 bundle is deleted
names the bundle to delete when three are kept (the oldest that is not 롤백용)
offers "중단하고 되돌리기" when an upgrade is blocked at a node
lists past upgrades with time, versions, 올리기/되돌리기, result and user
```

- [ ] **Step 2: 실패 확인 → 구현 → 통과 확인** — `npx vitest run src/settings`, `npx tsc -b`(뒤에 `git checkout -- web/tsconfig.tsbuildinfo`)
- [ ] **Step 3: CLI** 시험(가짜 서버)과 구현 — `cargo test -p orbivisorctl upgrade`
- [ ] **Step 4: 안내서.** 되돌리기 절을 화면·CLI·`rollback-local` 차례로 다시 쓰고, 되돌릴 수 없는 때(0.1.24 아래, 읽지 못하는 기록, `[ft]` 같은 새 설정 절)와
  지난 그래프가 안 보일 수 있음을 적는다. 지원 정책의 "수 판끼리 오르내릴 수 있다"를 확인이 정한다로 고친다.
- [ ] **Step 5: 실물 화면을 찍어 보고 커밋** `feat(web): 업그레이드 되돌리기 화면과 기록(계획 179)`

### Task 6: 검토·전체 시험·실험실

- [ ] 가지 전체의 코드 검토 하나와 보안 검토 하나 → 한 번에 고침
- [ ] svc01·svc02에서 `tools/svctest-all.sh`(API는 `JOBS=1`) → `### RESULT` 모두 ok
- [ ] 실험실: 0.1.24을 올리고, 판 번호만 다른 0.1.25와 새 종류·새 설정 절을 하나 더한 시험용 0.1.26를 만든다.
  0.1.25 → 0.1.24이 되고 VM·컨테이너·FT 짝이 그대로 돈다(부팅 시각·연결 유지). 0.1.26에서 새 기록을 만든 뒤에는 막히고 그 이름이 보이며, 지우면 내려간다.
  `rollback-local`을 보조 노드에서 한 번. 노드 재부팅은 하지 않는다.
- [ ] 결과를 설계 문서에 적고 main에 합침
