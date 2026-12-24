# 계획 156 부하 분산 자동 확장·축소 구현 계획

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 부하 분산 멤버의 평균 CPU·메모리가 정한 문턱을 정한 시간 넘으면 고른 멤버 VM을 복제해 붙이고, 한가하면 그 복제만 떼고 지운다.

**Architecture:** 설정은 `LoadBalancerSpec.autoscale`, 복제 목록과 단계는 `LoadBalancerStatus.autoscale`. 순수 판단은 `orbivisor-types`, 리더 반복 작업 `AutoscaleKeeper`는 `orbivisor-api`가 기존 복제·스냅샷·지우기 처리기를 부른다.

**Tech Stack:** Rust(axum, tokio), React/TypeScript, OVN.

**Spec:** `docs/superpowers/specs/2026-12-24-plan156-autoscale-design.md`

## Global Constraints

- 기능 이름 `lb-autoscale`, 모든 노드가 알릴 때만 설정을 받는다(409 `cluster_upgrading`).
- 기본값: CPU 90%·5분, 메모리 꺼짐, 줄이기 50%·10분, 최대 복제 3(0~32). 분은 1~60, 메모리 조건을 켜면 3 이상. 줄이기 % < 늘리기 %.
- 상수: 회차 10초, 지표 창 60초, 준비 60초, 켜지기 제한 300초, 비우기 60초, 종료 제한 180초, 쉬기 300초, 물러나기 60초→1800초, 최근 일 20개.
- 지우기는 상태의 목록에 있는 VM id이고, 레이블이 그것을 만든 Task의 id고, 어느 부하 분산기의 저장된 스펙에도 없고, 원본·템플릿이 아니고, 스냅샷이 없고, 적어 둔 볼륨만 붙었을 때만 한다.
- 시험은 svc01에서만(`svctest-all.sh`). GitHub Actions는 돌리지 않는다. 화면 글은 ko·en 모두, 시스템 용어로.

## Review Focus

1. 원본이 든 리스너를 고치거나 원본을 리스너에서 뺌 → 복제도 따라 바뀜, 원본이 어느 리스너에도 없는 설정은 400.
2. 사용자가 복제 VM을 직접 지우거나 스냅샷을 찍음 → 목록에서 빠짐 / 지우지 않고 까닭을 보임.
3. 복제 도중 리더가 바뀜 → 두 번 복제하지 않고 이어 감.
4. 일부러 꺼 둔 멤버 VM → 줄이기를 영영 막지 않음.
5. 설정을 없앤 직후 다시 켬 → 남기기로 한 VM이 지우기 대상이 되지 않음.

### Task 1: 자료형과 순수 판단

**Files:** Create `crates/orbivisor-types/src/lb_autoscale.rs`; Modify `load_balancer.rs`, `lib.rs`, `node.rs`(`LB_AUTOSCALE`), `alert/sdn.rs`.

**Produces:**
- `LbAutoscale { enabled: bool, source: Uuid, max_clones: u8, scale_out: ScaleOut { cpu_percent: Option<u8>, memory_percent: Option<u8>, minutes: u8 }, scale_in: ScaleIn { percent: u8, minutes: u8 } }`, `validate(&self) -> Result<(), AutoscaleError>`
- `LbAutoscaleState { clones: Vec<AutoscaleClone>, cooldown_until: u64, failures: u32, retry_at: u64, last_error: Option<String>, events: Vec<AutoscaleEvent> }`, `busy(&self) -> bool`
- `AutoscaleClone { name, task: Uuid, vm: Option<Uuid>, macs: Vec<MacPair { source, clone }>, volumes: Vec<Uuid>, phase: ClonePhase, since: u64, reason: Option<String> }`, `ClonePhase { Preparing, Starting, InService, Draining, Stopping, Deleting, Held }`
- `LoadBalancer::effective_spec(&self) -> Cow<LoadBalancerSpec>`
- `Usage { cpu: Option<f64>, memory: Option<f64>, running: bool }`, `Tracker::observe(&mut self, cfg, members: &[Usage], clones_in_service: usize, now) -> Decision { Hold, Out(String), In(String) }`, `Tracker::{high_since, low_since}`

- [x] 시험: `validates_ranges`, `effective_spec_adds_clone_members_for_each_source_listener`, `effective_spec_ignores_clones_not_in_service_or_without_autoscale`, `scale_out_after_the_full_duration_when_any_metric_is_high`, `scale_in_needs_every_metric_low_and_no_missing_sample`, `stopped_members_do_not_count`, `scale_in_is_refused_when_the_rest_would_be_busy`, `max_clones_below_count_shrinks_without_load`
- [x] 구현, `effective_spec`을 `ovn_sync/lb.rs`·`load_balancers.rs`(`lb_view`·`live_monitors`)·`alert/sdn.rs`에 씀. 커밋

### Task 2: API와 권한

**Files:** Modify `crates/orbivisor-api/src/{load_balancers,snapshots}.rs`, `declarative/kinds/load_balancer.rs`; Test `crates/orbivisor-api/tests/lb_autoscale.rs`.

**Produces:** `LoadBalancerPatch.autoscale: Option<Option<LbAutoscale>>`; `snapshots::plan_clone(state, principal: Option<&Principal>, vm, req) -> Result<(TaskOp, Uuid, String), ApiError>`(복제 처리기의 검사 — 키퍼는 주체 없이 부름).

- [x] 시험: 기능 없음 409, 원본이 멤버가 아님 400 `invalid_autoscale`, 권한(원본 `vm.clone` 없음 → 403), 메모리 조건인데 에이전트 없음 400, 없애기가 복제를 멤버로 옮김, 단계 중 없애기 409 `autoscale_busy`, 복제가 있을 때 지우기·원본 바꾸기 409 `autoscale_has_clones`, 매니페스트에 없으면 드리프트 없음
- [x] 구현, 커밋

### Task 3: 리더 반복 작업

**Files:** Create `crates/orbivisor-api/src/lb_autoscale.rs`; Modify `lib.rs`, `metrics.rs`(`recent_vm_cpu`), `crates/orbivisord/src/member.rs`; Test 같은 `tests/lb_autoscale.rs`.

**Produces:** `AutoscaleKeeper::spawn(Arc<AppState>, Duration)`, `AutoscaleTicker::tick_once(&mut self, now: u64)`.

- [x] 시험(가짜 지표·스토리지, 시각을 넣어 줌): 늘리기 끝까지(복제 → 켜짐 → 붙음), 줄이기 끝까지(뗌 → 끔 → VM·볼륨 지움, 원본 그대로), 새 `AutoscaleTicker`로 바꿔도 이어 감(복제는 하나), 복제 실패 → 치우고 물러남, 스냅샷 있는 복제 → `Held`로 두고 지우지 않음, 다른 디스크가 붙음 → `Held`, 사용자가 지운 복제 → 목록에서 빠짐
- [x] 구현, 커밋

### Task 4: CLI·화면·문서

**Files:** Modify `crates/orbivisorctl/src/lb.rs`, `web/src/lb/{LoadBalancersPage.tsx,lb.ts}`, `web/src/i18n/{ko,en}.json`; Create `web/src/lb/{AutoscaleSection,AutoscaleDialog}.tsx`와 시험; `docs/guide`의 부하 분산 문서, OpenAPI·`schema.d.ts`, `data-format.txt`, 기능 목록(`node.rs`·`bootstrap.rs`·`tests/upgrade.rs`).

- [x] 시험 먼저(대화상자의 기본값·검사·보내는 본문, 상태 표시), 구현, 커밋

### Task 5: 확인

- [x] svc01 전체 시험 → 보안 검토(`superpowers:requesting-code-review`) → main 병합 → 실험실 배포 → 실제 CPU 부하로 늘어남·연결 감·줄어듦을 봄 → 화면 찍기

## 보안 검토(2026-12-25)

높음 0, 중간 9, 낮음 8. 고친 것:

- 지우기 직전에 떼어 간 디스크, Task가 끝난 뒤 붙인 디스크, 다른 부하 분산기가 쓰는 복제를 지우지 않는다.
- 복제 Task 쓰기가 시간을 넘기면 실패로 보지 않고 같은 id로 다시 본다. 복제한 뒤 원본이 지워졌으면 복제를 `held`로 둔다.
- 멈추기·최대 수 낮추기·없애기는 원본을 다시 보지 않는다. 낮추기는 복제마다의 `vm.power`·`vm.delete`를 본다.
- 바꾸기의 답과 거절 글에 가린 복제가 나오지 않는다.
- 강제 끄기 Task를 쌓지 않고, 지우는 중에 켜진 복제는 다시 끄고, 디스크 지우기는 해 본 뒤에만 포기한다.
- 늘릴 때도 원본이 템플릿·GPU·공유 디스크인지 본다. 클러스터 업그레이드 중에는 움직이지 않는다. 멤버가 64개인 리스너가 있으면 늘리지 않는다.

남긴 것: 지우는 단계에서 사용자가 10초 안에 디스크를 떼고 VM까지 직접 지우면 그 디스크도 지운다(우리가 지운 것과 가릴 수 없다). 쓰기 시간
초과는 시험으로 일으키지 못해 코드로만 확인했다. 원본을 옮긴 폴더에 복제가 생기는 것은 안내서에 적었다. 설정한 뒤 원본에
더한 전용 CPU·노드 그룹·허용 주소는 권한을 다시 보지 않고 물려받는다(그것을 원본에 더한 사람의 권한은 그때 봤다).

## 실행 기록(2026-12-25)

서버 전체 시험 통과(svc01 `1fd2cfac`: API·web·shell, svc02 `0137b825`: 나머지. 두 커밋의 차이는 시험 파일 하나와 이미 main에 있던
계획 155). 0.1.3을 두 노드에 배포하고 멤버 하나(`as-web1`)에 CPU 부하를 걸어 봤다. 설정은 최대 복제 1, 늘리기 90%·1분, 줄이기 50%·2분.

- 02:30:37 늘리기 시작(평균 102%) → 02:32:07 붙임 → 02:32:20 건강 검사 통과. 바깥 VIP의 연결이 두 VM으로 나뉘었다.
- 부하가 끝난 뒤 02:38:57 줄이기 시작, 곧바로 새 연결은 모두 원본으로 감 → 02:40:13 꺼짐 → 02:40:29까지 복제와 그 디스크가 지워짐.
  원본과 따로 만들어 둔 꺼진 복제는 그대로 남았다.
- 첫 시도에서는 복제가 끝까지 `offline`이었다. 시험 이미지(Alpine tiny-cloud)가 user-data를 디스크마다 한 번만 돌려 복제에서 웹 서버가
  뜨지 않은 것이다. 서비스가 부팅 때 스스로 뜨게 해야 한다(안내서에 적음).
- 두 대가 붙어 있는 동안 요청 400번쯤 가운데 4번은 응답이 기록되지 않았다. 모두 원본에 부하가 걸린 때다. 시험용 `nc` 서버가 응답마다
  연결을 재설정(curl 56)해서로 보이지만 따로 확인하지는 않았다.
