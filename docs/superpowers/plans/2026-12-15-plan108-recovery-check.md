<!-- 상태: 완료(2026-12-16) -->
# Orbivisor 계획 108: 깨끗한 복구 지점 찾기·격리 복원·부팅 검증(복구 시험)

**Goal:** VM의 백업들에서 깨끗한 복구 지점을 골라 주고(의심 뒤 백업 거름), 백업을 밖과 끊긴 거품 네트워크로 복원해 켜서 부팅을 확인하고(결과를 백업에
남김), 그 VM을 켜 둔 채 확인한 뒤 운영으로 넘길 수 있게 한다(격리 복원).

**설계:** `docs/superpowers/specs/2026-12-15-recovery-check-design.md`(§ 번호는 이 문서). 주인 요청 2026-12-15(외부 일정 "랜섬웨어 대응 백업 3일차").

**Architecture:** 순수 함수 둘 — `recovery_points`(백업 판정·자르기·권함)와 `plan`(복구 시험 상태 기계) — 을 `orbivisor-types`에 두고, 새 Raft 종류
`RecoveryCheck`를 리더의 `RecoveryCheckScheduler`가 DR 스케줄러와 같은 꼴(observe → plan → act → 상태 쓰기)로 돌린다. 복원은 기존
`start_restore`(principal None, 라벨·네트워크 맵)를, 거품은 DR에서 나눈 `bubble.rs`를 쓴다.

**Tech Stack:** Rust(orbivisor-types·cluster·api·orbivisord·orbivisorctl), React+TS(vitest).

## 단계
순서: 108-1(타입) → 108-2(API·스케줄러·CLI) → 108-3(웹, 108-2의 OpenAPI 위) → 108-4(안내서·실험실).
각 단계 끝에 `CARGO_INCREMENTAL=0 cargo build --workspace --tests --all-features`, clippy `--all-targets --all-features -D warnings`, 바뀐 크레이트 시험,
스키마가 바뀌면 data-format 줄(`cargo test -p orbivisord --bins data_format`이 알려 줌)과 terraform `TestSchemasMatchTheServer`(`ORBIVISOR_OPENAPI`),
옛 이름 검사 `sh packaging/tests/name-test.sh`. 빌드 대상 디렉터리 `CARGO_TARGET_DIR=/Users/mskim/ai-pjt/opLite-wt/p108-target`.

| 단계 | 내용 | 시험 |
|---|---|---|
| 108-1 | `orbivisor-types/src/recovery_check.rs`(새, `lib.rs`에 `pub mod`): 설계 §2.1 `RecoveryPoints{points, recommended, cutoff}`·`RecoveryPoint{backup, name, created_at, target, verdict, confidence, reason}`·`PointVerdict`(kebab: `clean`·`dismissed`·`after-suspicion`·`suspicious`·`verify-failed`·`boot-failed`·`broken-chain`)·`Confidence`(`boot-checked`·`verified`·`unchecked`)·`Cutoff{at, reason: CutoffReason}`(`#[serde(tag="kind")]` `suspicion{backup, name}`·`before`), 순수 `recovery_points(backups: &[Backup], vm: Uuid, before: Option<u64>) -> RecoveryPoints`(설계 §2.1 규칙 그대로 — 자르기는 미해제 의심 가운데 **가장 이른** `created_at`과 `before` 중 이른 것, 자르는 시각 이상은 `after-suspicion`(의심 자신은 `suspicious`), 오탐 표시는 `dismissed`(깨끗), 검증·부팅 실패, 체인 조상(`status.parent` 따라가기) 없음·`ready` 아님·검증 실패면 `broken-chain`, 권함 = 자르기 앞 `clean`·`dismissed` 가운데 가장 새것, `target`은 풀 이름 또는 `store:<이름>`, `reason` 영어 한 줄); 설계 §3.1 `RecoveryCheckSpec`·`RecoveryCheckStatus`·`CheckAttempt`·`GuestSeen{os, hostname, ips}`·`CheckState`(`pending`·`running`·`passed`·`failed`·`kept`·`promoted`·`cancelled`)·`AttemptPhase`(`networks`·`restoring`·`starting`·`waiting`·`passed`·`failed`·`cleaning`·`cleaned`)·`CheckWait`(`running`·`agent`·`ip`), 기본값·한도 상수(`MAX_CANDIDATES=5`, `DEFAULT_TIMEOUT_SECS=900`·60~3600, `DEFAULT_SETTLE_SECS=60`·0~600, `MAX_ACTIVE=2`, `KEEP_FINISHED=50`, 라벨 `RECOVERY_CHECK_LABEL="orbivisor.io/recovery-check"`, 오류 코드 상수 `recovery_check_invalid`·`recovery_check_network_required`·`recovery_check_not_isolated`·`recovery_check_busy`·`recovery_check_not_kept`·`recovery_check_leftovers`), `RecoveryCheckSpec::validate`, 이름 짓기 `check_vm_name(vm_name, taken: impl Fn(&str)->bool)`(`<vm>-chk`, 63자 넘으면 줄이고 해시 6자, 쓰였으면 `-2`…)·`bubble_name(check_id, n)`(`rc-<id 앞 8자>-<n>`); 상태 기계 — `CheckObservation{now, tasks: BTreeMap<Uuid, TaskOutcome>, vm: Option<VmSeen{id, running, running_since, guest: Option<GuestSeen>}>, networks: BTreeSet<String>, needs: Vec<String>(이 시도의 백업 NIC 네트워크 가운데 맵에 없는 것), taken_names}`, 순수 `plan(check: &RecoveryCheck, obs: &CheckObservation) -> CheckAction`(`CreateBubble{name, like}`·`Restore{backup, vm_name, networks}`·`Start{vm}`·`Stop{vm}`·`DeleteVm{vm_id}`·`DeleteBubble{name}`·`RecordBoot{backup, ok, detail}`·`Update(status)`·`Wait`) — 설계 §3.2 단계·`settle_secs`·`timeout_secs`·실행 끊김 즉시 실패·keep·다음 후보·거품은 시험 끝에만 지움·취소(지금 시도 치우고 `cancelled`)·뒷정리(kept → 치우고 `passed`); `BackupStatus.boot_check: Option<BootCheck{at, state: VerifyState 재사용 아님 — BootState{ok, failed}, wait: CheckWait, detail, check: Uuid, os: Option<String>}>`(`skip_serializing_if`); `Kind::RecoveryCheck`(`Kind::ALL` 60→61, `as_str` `recovery-check`, 경로 `recovery-checks`, 이력 추적, authz 읽기는 백업과 같고 쓰기는 백업 복원과 같은 동작, 폴더 없음 — `Kind::DrRun`을 grep해 자리를 모두 맞춤: resource.rs·exclusive.rs·watch.rs·tasks.rs 목록·declarative·spaces·quota); 기능 상수 `RECOVERY_CHECK="recovery-check"`(`FEATURES` 끝); 경보 조건 `AlertCondition::RecoveryCheckFailed`(`recovery_check_failed`, 대상 종류 새 `SubjectKind::RecoveryCheck` 또는 기존 꼴 따라 — `BackupSuspicious` 자리를 grep, 노드 거르기 400, 기본 규칙 없음); data-format 줄 | 단위: `recovery_points` 표(의심 없음 → 가장 새것 권함·자르기 없음; 의심 하나 → 그 뒤·그 자신 제외, 그 앞 권함; 의심 둘 → 가장 이른 것으로 자름; 오탐 표시 → 깨끗·자르지 않음; `before`만·둘 다(이른 것); 검증 실패·부팅 실패 건너뜀; 증분 조상 없음/실패/검증 실패 → broken-chain; 풀 백업도 시각으로 자름; 다른 VM 백업 무시; ready 아님 무시; 신뢰도 셋; 후보 없음 → None), `plan` 표(시도 단계 넘김 순서 전부, 거품 이미 있음 건너뜀, 복원 Task 실패 → 다음 후보, settle 전 끊김 → 실패, agent 답함+settle → 통과, ip 기다림, 시간 초과, keep 통과 → kept·치우지 않음, 통과 → 치우고 passed·거품 지움, 마지막 후보 실패 → failed, cancel 중간, kept cleanup, 리더 바뀜 뒤 같은 관찰 → 같은 동작(멱등)), 이름 짓기, validate, 직렬화 왕복(빈 칸 없음), `Kind::ALL` 짝, 경보 조건 왕복 |
| 108-2 | `orbivisor-api/src/bubble.rs`(새): DR `create_bubble`·`delete_network`의 몸통과 서브넷 본뜨기를 옮김 — `pub(crate) async fn ensure(state, name, (label_key, label_value), subnets, mtu) -> Result<(), String>`(SDN `require_ready`, 이름 겹침 라벨 검사, NameTaken 경쟁), `pub(crate) async fn remove(state, name, (label_key, label_value))`(쓰는 VM 있으면 오류, `drop_orphans`), `pub(crate) fn subnets_like(net: &NetworkSpec) -> Vec<Subnet>`(유동 풀·ipv6_mode 뺌), `pub(crate) fn routed(state, names) -> Result<Vec<String>, ApiError>`(브리지·공급자·라우터 붙음); DR `scheduler.rs`·`mod.rs`가 이것을 부르게(동작 같음 — DR의 IP 규칙 갈래 `bubble_subnets`는 DR에 남기고 `subnets_like`를 씀); `remove_vm`(끄고 지우고 디스크 지움)도 `pub(crate)`로 함께 씀. `orbivisor-api/src/recovery_checks.rs`(새): 엔드포인트 설계 §3.4 — `POST /recovery-checks`(요청 `{backups: Vec<String>?, backup: String?, pool, node?, networks?, wait?, timeout_secs?, settle_secs?, keep?, allow_routed_networks?}` — 이름·id로 백업 찾기, 검사 순서: 기능 409 → 권한(복원과 같게: 백업 읽기·풀 쓰기·네트워크 쓰기, 폴더) → 400 검증·`ready`·같은 VM·에이전트 채널(`guest::has_channel`과 같은 판단을 백업의 `vm_spec`으로) → 거품 필요한데 SDN 준비 안 됨 400 → 맵 대상 격리 400 → 도는 시험 2개 409·같은 백업 409 → 이름 `<vm>-<YYYYMMDD-HHMMSS>`(겹치면 `-2`) 만들기 202), `GET` 목록·하나, `POST …/actions/cancel|cleanup|promote`, `DELETE`(남은 것 409); `GET /backups/recovery-points?vm=&before=`(지금 VM 이름 → id, 없으면 백업 `vm_name`, id도 받음; 404 `vm_not_found`); `lib.rs` 라우트·`authz_routes.rs`·감사 문구·OpenAPI 등록. `orbivisor-api/src/recovery_checks/scheduler.rs`: `RecoveryCheckScheduler`(`member.rs`의 리더 작업 옆에 spawn, 5초 틱, 도는 시험마다 observe → `plan` → act → 상태 쓰기(CAS, 버전 충돌이면 다음 틱)) — act: 거품 `bubble::ensure`(라벨 `orbivisor.io/recovery-check=<id>`, 서브넷 `subnets_like(원본 네트워크)`, MTU 원본), 복원 `backups::start_restore(state, None, …)`(`RestoreRequest{name, pool, node, networks, labels}`, 폴더 없음), 켜기·끄기는 DR `power`와 같은 길, 지우기 `remove_vm`(라벨 검사 뒤), 게스트 `guest::cached_info`, `RecordBoot`는 백업 상태 CAS로 `boot_check`; 끝난 시험 정리(50개); promote(설계 §3.3 — VM 끄기 Task 기다림이 필요하면 상태에 `promote_requested{name, networks}`를 두고 스케줄러가 끄기 → NIC 되돌림·라벨 뗌·이름 바꿈(VM 스펙 업데이트는 `vms.rs`의 갱신 함수 재사용) → 거품 지움 → `promoted`); 경보 엔진 `recovery_check_failed` 평가(`BackupSuspicious` 평가 자리 옆, 대상 시험, 시험을 지우면 풀림); `node.rs` 기능은 108-1. CLI(`orbivisorctl/src/`): `backup recovery-points VM [--before RFC3339] [--check --pool P [--count N] [--wait-done]]`, `backup check BACKUP --pool P [--node] [--network A=B]... [--wait running\|agent\|ip] [--timeout 15m] [--settle 60s] [--allow-routed-networks] [--wait-done]`, `backup restore … --isolated`(keep 시험으로 보냄, `--name`은 무시하지 않고 오류 — 시험 VM 이름은 서버가 정함 → `--isolated`와 `--name` 함께 쓰면 클라이언트 오류), `recovery-check list\|get\|cancel\|cleanup\|delete\|promote [--name] [--network A=B]`; `backup list`에 `BOOT` 칸; `--wait-done` 진행 줄 | API(FakeStorage — CI check에 qemu-img 없음; DR 시험 테스트 `tests/dr*.rs`가 FakeStorage로 복원·켜기를 흉내 내는 방법을 그대로 씀): `tests/recovery_checks.rs` — 만들기 400 표(후보 0·6개, 다른 VM, ready 아님, 에이전트 없음+agent, 맵 대상 브리지 → not_isolated, allow_routed면 됨, SDN 없음+거품 필요 → network_required, 맵으로 모두 주면 SDN 없어도 됨), 409(기능 없는 노드, 도는 시험 2개, 같은 백업), 흐름(거품 만들어짐·라벨·서브넷 본뜸 → 복원 Task에 네트워크 맵·라벨 → 켜기 → 게스트 정보 흉내로 통과 → `boot_check` ok → VM·디스크·거품 지워짐 → `passed`), 실패 → 다음 후보 → 통과, 마지막 실패 → `failed`+`boot_check` failed+경보 조건 발화, keep → kept(VM·거품 남음) → promote(NIC 원본으로·라벨 없음·이름·거품 지움·`promoted`) / cleanup, cancel, delete 남은 것 409, 권한(viewer 403), `recovery-points`(의심 흉내 상태 써서 권함·자르기·`before`·지운 VM 이름); DR 회귀 `cargo test -p orbivisor-api --test dr` 등 dr 시험 전부; CLI 꼴 단위 |
| 108-3 | 웹: `pnpm gen:api`; `web/src/backups/recovery/`(새) — `points.ts`(API 부르기·판정 배지 색·문구 키), `RecoveryPointsDialog.tsx`(설계 §7: VM 고르기(VM 상세에서는 고정)·"공격 시각 이전만" 날짜·시각·목록(새것부터, 판정 배지·신뢰도·까닭, 자르기 줄 앞에 "여기부터 의심 뒤" 띠)·"권함" 표시·줄 동작 "복원"(기존 `RestoreDialog` 열기)·"격리 복원"·"부팅 검증"·머리 "후보 차례로 검증(N)"), `CheckDialog.tsx`(풀·노드·기다림·시간·격리 네트워크 맵(백업 NIC 네트워크마다 "거품(자동)" 또는 고른 네트워크)·keep 여부 → `POST /recovery-checks` → 복구 시험 탭으로), `RecoveryChecksTab.tsx`(목록·상태 배지·후보 수·통과 백업·시작·걸린 시간)·`RecoveryCheckSheet.tsx`(시도마다 단계 막대·VM 링크·게스트 OS·주소·까닭, 동작 취소·뒷정리·운영으로 넘기기(이름·네트워크 맵·확인 문구 = 시험 이름)·지우기, kept면 VM 콘솔 링크); `BackupsPage.tsx` 머리 단추 "복구 지점 찾기"·탭 "복구 시험"(`?tab=checks`); `VmBackups.tsx`에 "복구 지점 찾기"(그 VM); `BackupTable.tsx` "부팅" 칸(배지, 마우스 올리면 시각·까닭)과 `RestoreDialog`에 "격리된 네트워크에서 켜 보기" 스위치(켜면 이름 칸 대신 `CheckDialog`의 keep 경로); `BackupSheet.tsx` "부팅 검증" 칸(마지막 결과·단추); 오류 번역 새 코드 6개, 경보 조건 이름 "복구 시험 실패"; i18n ko·en(ko에 "그림"·"지도" 쓰지 않음) | vitest: 찾기 대화상자(자르기 띠 자리·권함·판정 배지·before 보냄·동작 단추가 맞는 대화상자를 엶), 검증 대화상자(요청 바이트 — 맵·keep·기본값), 탭·서랍(상태별 동작 단추, promote 확인 문구, 시도 단계), 백업 표 부팅 칸, 복원 대화상자 스위치, 오류 번역; `pnpm lint`·`pnpm build`·i18n 짝 |
| 108-4 | 안내서 `docs/guide/backup.md` "랜섬웨어 대비" 안에 "깨끗한 복구 지점 찾기와 복구 시험" 절(찾기 규칙·자르기 이유·판정 표·CLI·API, 복구 시험 단계·기다림·거품·결과·keep·promote·뒷정리·한계, 웹), 목차 줄, "PBS·Veeam과 견주기" 표의 부팅 검증 칸 고침, "다음 계획" 목록에서 부팅 검증 빼고 예약 부팅 검증·화면 갈무리로; `docs/index.md` 설계·계획 줄; 실험실 배포·확인 | 링크 검사; 실험실 기록을 이 파일에 |
| 실험실 | svc01·svc02(Rocky 10 aarch64 TCG, OVN `overlay` 영역 있음): 저장소 하나에 작은 VM(실험실 기존 게스트 이미지 — 게스트 에이전트 있는 것) 백업 3개 이상 → 게스트 안에서 디스크 일부를 무작위로 덮어쓰고 백업(의심 흉내 — 안 걸리면 `status.suspicion`을 그대로 둔 채 판정 표만 확인하고 기록에 적음) → `backup recovery-points`가 의심 앞을 권함 → `--check`로 부팅 검증 통과·`backup list` BOOT ok → `restore --isolated` → 거품 네트워크에서 VM이 밖과 끊겼는지(게이트웨이 핑 실패) → promote → 원래 네트워크·이름 → 지움. TCG라 부팅이 느리다 — `--timeout 30m` | 기록을 이 파일에 |

## 완료 기준
- [x] 타입·찾기·상태 기계·boot_check·종류·기능·경보 조건 — 108-1
- [x] 거품 나눔·API·스케줄러·promote·경보·CLI — 108-2
- [x] 웹 찾기·검증·탭·부팅 칸·격리 복원 스위치 — 108-3
- [x] 안내서 — 108-4
- [x] main 합침·CI·실험실 — main `381207f1`, CI 고침 `ba4f7826`(데이터 모양 지문 줄·복구 시험 폼을 옆 서랍으로) 뒤 CI 모두 통과

## 주의(앞 계획에서 배운 것)
- 구조체 필드를 더한 뒤 `cargo build --workspace --tests --all-features`, 그리고 Linux 전용 시험 파일(`#![cfg(... target_os = "linux")]`)의 리터럴을
  grep으로 확인 — 이 Mac에서는 빌드되지 않는다. `BackupStatus` 리터럴(`..Default::default()` 없는 곳)에 `boot_check: None`.
- `Kind::ALL` 크기가 박혀 있다(60). 새 종류는 `Kind::DrRun`을 grep해 자리를 모두 본다(빠진 `match`는 컴파일 오류).
- `FEATURES`에 기능을 더하면 기능 목록을 세는 시험(`bootstrap.rs` 시험의 기능 배열 넷 곳, `upgrade.rs` `MIXED_CHECKED`)도 고친다.
- 디버그 스택: `tasks::perform`에 상자 없는 새 팔을 더하지 않는다. 스케줄러의 큰 async 동작은 `Box::pin`(DR `act`와 같게).
- DR 거품 코드를 옮길 때 동작이 바뀌면 안 된다 — dr 시험 전부가 옮기기 전과 같이 통과해야 한다(옮기기만 하는 커밋을 따로).
- 새 오류 코드는 웹 `errors.*` 두 언어 모두, 새 바꾸는 라우트는 감사 문구도. utoipa: `Resource<…>` 필드는 `#[schema(inline)]`, 새 enum은 `openapi`
  기능 아래 `ToSchema`.
- `orbivisor-api` 시험 대상 이름은 `schedules`(`scheduler` 아님). `inventory::tests::scale_counts_contents_search`는 이 Mac에서 원래 실패(회귀 아님).
  웹 성능 시험(clusterMap perf, MapScene.dom)은 부하에 흔들림 — 혼자 다시.
- `web/tsconfig.tsbuildinfo`·`.dripper` 커밋 금지, `git commit -a` 금지(경로를 하나씩 stage). 디스크: `CARGO_INCREMENTAL=0`, 끝난 작업트리 지움
  (`*-target` 포함).

## 실행 후 기록

### 108-1 (2026-12-15)
만든 것: `orbivisor-types/src/recovery_check.rs`(+ `recovery_check/tests.rs` 32개), `BackupStatus.boot_check`, `Kind::RecoveryCheck`
(`Kind::ALL` 61, `recovery-check`, 이력 추적 안 함 — DR 실행처럼 작업 기록), 기능 `RECOVERY_CHECK="recovery-check"`(`FEATURES` 끝),
경보 조건 `AlertCondition::RecoveryCheckFailed`(`recovery_check_failed`)·`SubjectKind::RecoveryCheck`(`recovery_check`).

다른 크레이트에 이어 둔 자리:
- authz `kind_privilege`: 읽기 `system.read`(백업과 같음), 쓰기·동작 `backup.restore`(API `RoleAuthorizer`도 operator 쓰기·동작 허용으로 맞춤). 폴더 없음(`folder_kind`에 넣지 않음). Task 대상 종류
  (`tasks.rs` `TARGET_KINDS`)에는 넣지 않았다 — 시험을 대상으로 하는 Task가 없다(복원·켜기 Task는 VM·백업이 대상).
- Raft 겹침 키 `recovery-check-backup`(`exclusive.rs` — `pending`·`running` 시험의 후보 백업마다, 상태 없음 = pending; `kept`·끝난 시험은
  잡지 않음) → API `error.rs`가 409 `recovery_check_busy`로 바꾼다. 108-2의 "같은 백업의 시험이 돌고 있음 409"는 이것으로 경쟁까지 막힌다.
- `watch.rs` WATCHABLE에 `RecoveryCheck`(루트 종류 단위 권한).
- 경보: `alerts/mod.rs` `check_rule`이 기능 `recovery-check`를 요구, 주인 `SubjectKind::RecoveryCheck → None`(루트 `alert.read`). 평가는 108-2
  (엔진 `match`에 `_` 갈래가 있어 지금은 아무것도 내지 않는다). CLI `--condition recovery_check_failed`도 받는다.
- 기능 목록 시험: `bootstrap.rs` 배열 넷, `node.rs` 배열, `upgrade.rs` `MIXED_CHECKED`(+ 섞인 판에서 `recovery_check_failed` 규칙 409 단언).
- `dr.rs`의 `fit_name`·`MAX_NAME`·`has_global`을 `pub(crate)`로(이름 줄이기·전역 주소 판단을 함께 씀).

계획이 모호해 정한 것:
- `before`도 "같거나 뒤"를 자른다(의심 자르기와 같은 규칙). `before`로 잘린 백업도 판정은 `after-suspicion`이고 까닭이
  `made at or after the given time`. 의심과 `before`가 같은 시각이면 의심 쪽을 까닭으로 적는다.
- 판정 우선순위: suspicious > after-suspicion > verify-failed > boot-failed > broken-chain > dismissed > clean. 만든 시각이 없는 백업은 뺀다.
  체인 판정은 입력 백업 전체(다른 VM 포함)로 조상을 찾고, 조상이 실패(`failed`)여도 깨짐이다. 신뢰도는 모든 점에 같은 식으로 적는다.
- 관찰은 계획의 `needs` 대신 `backups: BTreeMap<Uuid, BackupSeen{name, vm_name, ready, networks}>`(후보 백업 모두)를 받는다 — 거품 필요는
  순수 함수가 `networks`에서 spec 맵을 빼서 센다. `obs.networks`는 **이 시험의 라벨이 붙은** 네트워크 이름, `obs.vm`은 지금 시도의 `vm`
  이름이고 라벨이 맞는 VM.
- 상태에 `bubbles: BTreeMap<원본, 거품 이름>`을 더했다(시도들이 거품을 함께 쓰려면 원본을 알아야 함). 거품 이름을 먼저 상태에 적고(`Update`)
  만든다 — 리더가 바뀌어도 같은 이름. `CheckAttempt.networks`는 그 시도의 VM이 붙는 거품 이름.
- `CheckAttempt`에 `result: Option<BootState>`(치운 뒤에도 통과·실패가 남게)와 `boot_recorded: bool`을 더했다. 부팅 결과(`boot_check`)는
  **켜진 시도만**(`booted_at`이 있음) 쓴다 — 거품·복원·켜기 실패는 환경 탓일 수 있어 백업을 `boot-failed`로 만들지 않는다(시도 `detail`에만).
- `RecordBoot{backup, boot: BootCheck}` — 계획의 `{backup, ok, detail}` 대신 쓸 값 전체(시각·기다림·시험 id·OS)를 싣는다.
- 부수 효과의 결과는 `RecoveryCheckStatus::record(&action, CheckResult)`로 적는다(DR `record`와 같은 꼴). 거품 만들기·복원·켜기 실패 →
  시도 실패, 끄기·지우기·거품 지우기·결과 쓰기 실패 → `status.error`에 적고 다음 틱에 다시(성공하면 지움).
- 거품 이름은 `rc-<시험 id **끝** 8자>-<n>` — UUIDv7 앞 8자는 시각이라 1분 안에 만든 두 시험(`MAX_ACTIVE=2`)이 겹친다.
- 시험 VM 이름이 쓰였으면 `<vm>-chk-2`, `-3`…(63자에 맞게 줄이고 해시). `validate`는 `settle_secs < timeout_secs`도 본다.
- `kept`에서 `cancel_requested`도 뒷정리처럼 치운다(끝 상태 `cancelled`). `kept`의 `finished_at`은 비워 둔다.
- 기다림 통과 문구: `VM kept running for 1m` / `guest agent answered (Rocky Linux 10)` / `guest reported address 10.0.0.5`. 실패:
  `VM stopped after 12s`, `guest agent did not answer within 15m`, `guest reported no global address within 15m`,
  `VM did not keep running for 1m within 15m`, `restore failed: …`, `cannot start: …`, `cannot create isolated network <name>: …`,
  `backup is gone`/`backup is not ready`, 취소는 `cancelled`(결과 없음).

108-2가 쓸 공개 API(`orbivisor_types::recovery_check`):
- 타입 `RecoveryCheck = Resource<RecoveryCheckSpec, RecoveryCheckStatus>`, `RecoveryCheckSpec{backups, pool, node, networks, wait,
  timeout_secs, settle_secs, keep, allow_routed_networks}`(deny_unknown_fields), `RecoveryCheckSpec::validate() -> Result<(), RecoveryCheckError>`,
  `RecoveryCheckStatus{state, attempts, bubbles, passed, cancel_requested, cleanup_requested, started_at, finished_at, error}`,
  `CheckState{Pending, Running, Passed, Failed, Kept, Promoted, Cancelled}`(`is_finished`·`is_active`), `CheckAttempt{backup, backup_name, phase,
  result, vm, vm_id, networks, task, started_at, booted_at, finished_at, guest, detail, boot_recorded}`, `AttemptPhase`,
  `GuestSeen{os, hostname, ips}`(`From<&GuestInfo>`), `CheckWait{Running, Agent, Ip}`(`default_for(&VmSpec)`, `needs_agent()`),
  `BootCheck{at, state: BootState, wait, detail, check, os}`, `BootState{Ok, Failed}`.
- 찾기: `recovery_points(backups: &[Backup], vm: Uuid, before: Option<u64>) -> RecoveryPoints{points, recommended, cutoff}`,
  `RecoveryPoint{backup, name, created_at, target, verdict, confidence, reason}`, `Cutoff{at, reason: CutoffReason::{Suspicion{backup, name}, Before}}`,
  `PointVerdict`, `Confidence`.
- 상태 기계: `plan(check: &RecoveryCheck, obs: &CheckObservation) -> CheckAction`, `CheckObservation{now, tasks: BTreeMap<Uuid, dr::TaskOutcome>,
  backups: BTreeMap<Uuid, BackupSeen>, vm: Option<VmSeen>, networks: BTreeSet<String>, taken_names: BTreeSet<String>}`, `BackupSeen::of(&Backup)`,
  `VmSeen{id, running, running_since, guest}`, `CheckAction::{CreateBubble{name, like}, Restore{backup, vm_name, networks}, Start{vm}, Stop{vm},
  DeleteVm{vm_id}, DeleteBubble{name}, RecordBoot{backup, boot}, Update(Box<RecoveryCheckStatus>), Wait}`, `CheckResult::{Task(Uuid),
  Restored{task, vm}, Done, Failed(String)}`, `RecoveryCheckStatus::record(&mut self, &CheckAction, CheckResult)`. 실행기 약속: `Restore`는
  이 시험 라벨의 같은 이름 VM이 이미 있으면 다시 만들지 않는다, `Stop`은 강제 끄기, `DeleteVm`은 라벨 확인 뒤 지우고 디스크 지우기 Task,
  `RecordBoot`는 백업이 없으면 `Done`.
- 이름: `check_vm_name(vm_name, taken: impl Fn(&str) -> bool)`, `bubble_name(check: Uuid, n: usize)`.
- 상수: `MAX_CANDIDATES=5`, `DEFAULT_CANDIDATES=3`, `DEFAULT_TIMEOUT_SECS=900`·`MIN_TIMEOUT_SECS=60`·`MAX_TIMEOUT_SECS=3600`,
  `DEFAULT_SETTLE_SECS=60`·`MAX_SETTLE_SECS=600`, `MAX_ACTIVE=2`, `KEEP_FINISHED=50`, `RECOVERY_CHECK_LABEL`, `CHECK_VM_SUFFIX="-chk"`,
  `BUBBLE_PREFIX="rc-"`, `ERR_INVALID`·`ERR_NETWORK_REQUIRED`·`ERR_NOT_ISOLATED`·`ERR_BUSY`·`ERR_NOT_KEPT`·`ERR_LEFTOVERS`.
- 경보: `AlertCondition::is_recovery_check()`.

시험(2026-12-15, 이 Mac): `cargo build --workspace --tests --all-features` 경고 없음, `cargo clippy --workspace --all-targets --all-features -- -D
warnings` 통과, `cargo fmt --check` 통과, `cargo test -p orbivisor-types` 1268 통과(새 `recovery_check` 32·`alert` 1·`node` 1), `cargo test -p
orbivisor-cluster` 모두 통과(새 `exclusive` 1), `cargo test -p orbivisor-api --lib` 903 통과, `--test alerts/janitor/two_nodes/vm_disks` 통과,
`cargo test -p orbivisorctl alerts` 통과, data-format 줄 `1 3e029bd3…`을 더함(옛 판이 읽음 — 새 칸은 없으면 안 씀, 새 종류·조건은 기능으로 막음) 뒤
`cargo test -p orbivisord --bins data_format` 통과, `sh packaging/tests/name-test.sh` 통과. Linux 전용 시험 파일에 `BackupStatus` 리터럴 없음.
`upgrade.rs` 섞인 판 시험은 앞 판 바이너리가 있어야 돌아 여기서는 돌리지 않았다.

### 108-2 (2026-12-15)
커밋: `8a94068a` 거품 나눔(옮기기만), `a4c25c9e` API·실행기·넘기기, `d28d1e8d` 경보 평가, `3ba656d2` CLI.

만든 것:
- `orbivisor-api/src/bubble.rs`: `ensure(state, name, (key, value), subnets, mtu)`·`remove(state, name, (key, value))`·`subnets_like(&NetworkSpec)`·
  `routed(state, names)`. DR `create_bubble`·`delete_network`·`routed_networks`가 이것을 부른다(IP 규칙 서브넷 갈래 `bubble_subnets`는 DR에 남음).
  `dr/scheduler.rs`의 `remove_vm_task`·`power_task`(Task id를 돌려줌)·`task_since`·`engine`·`outcome`·`api_error`를 `pub(crate)`로.
  dr 시험 20개·lib `dr` 55개가 옮기기 전후 같게 통과(DR 쪽 `dr*.rs`는 `dr.rs` 하나 — `drain.rs`는 DR이 아님).
- `orbivisor-api/src/recovery_checks/mod.rs`(엔드포인트)·`scheduler.rs`(`RecoveryCheckScheduler`, `member.rs`의 `DrScheduler` 옆, 5초 틱,
  시험마다 한 틱에 최대 12걸음 — 걸음마다 다시 관찰). 실행기 약속(108-1)을 지킴: 이미 낸 복원 Task(이름·백업·시험 라벨)·켜기·끄기 Task를
  찾아 쓰고, 이 시험 라벨의 같은 이름 VM이 있으면 다시 복원하지 않는다. 저장은 `update_status_checked`, 버전이 어긋나면 사람이 단 표시
  (`cancel_requested`·`cleanup_requested`·`promote`)만 합쳐 다시 쓰고 그 밖이면 이번 걸음을 버린다. 끝난 시험은 남은 VM·거품이 없는 것만
  50개 넘으면 오래된 것부터 지운다.
- 경보 `recovery_check_failed`: `alerts/engine.rs`·`trees.rs`의 `BackupSuspicious` 옆, 끝난 시험마다 `failed`면 참(대상 `recovery_check`, 시험을
  지우면 풀림, 자세히는 후보마다 `backup: detail`).
- CLI `orbivisorctl/src/recovery_check.rs` + `cli.rs`: `backup recovery-points`·`backup check`·`backup restore --isolated`·`recovery-check
  list|get|cancel|cleanup|delete|promote`, `backup list` `BOOT` 칸(13번째).

정한 것·계획과 다른 것:
- **넘기기는 VM 이름을 바꾸지 않는다** — 클러스터에 리소스 이름 바꾸기 길이 없다(Raft 이름 불변, API·`update_spec`도 이름을 받지 않음). 지웠다
  같은 id로 다시 만드는 길은 노드 reconciler가 VM 파일(UEFI 변수·TPM)을 치울 수 있어 쓰지 않았다. 그래서 promote 본문에 `name`이 없고 CLI
  `recovery-check promote`에 `--name`이 없다. 넘긴 VM은 시험 VM 이름(`<vm>-chk`) 그대로(필요하면 사람이 복제).
- 넘기기는 순수 상태 기계에 넣었다(타입 크레이트 고침): `RecoveryCheckStatus.promote: Option<PromoteRequest{networks, remapped}>`,
  `CheckAction::Promote{vm_id, networks}`, `promote_networks(check, req)`(거품 → 그것이 맡은 원본, 사람이 고른 격리 네트워크 → 그것을 쓴 원본이
  하나뿐이면 그 원본, 요청 맵에 원본이 있으면 그 대상). `kept`에서 `promote`가 있으면: 켜져 있으면 강제 끄기 → 꺼지면 `Promote`(실행기는
  `vms::write_spec`으로 NIC 네트워크를 바꾸고 라벨을 뗌 — VM 고치기와 같은 검사·주소 배정) → 거품 지우기 → `promoted`. `Promote`가 실패하면
  (예: 원본 VM이 아직 같은 고정 주소를 쥠 → `ip_in_use`) 요청을 거두고 `status.error = "cannot promote: …"`, 시험은 `kept` 그대로(다시 청할 수
  있음). VM이 없어졌으면 같은 꼴로 거둔다. 타입 시험 2개 더함.
- 거품 라벨이 맞지 않을 때의 오류 문구가 `… is not labelled <key>=<value>`로 바뀌었다(DR도 — 동작은 같음).
- 취소는 끝난 시험이면 그대로 200(새 오류 코드를 만들지 않음). 뒷정리는 `kept`가 아니면(끝난 시험 포함) 409 `recovery_check_not_kept`,
  넘기기를 청한 뒤의 뒷정리도 409. 지우기는 끝나지 않았어도 409 `recovery_check_leftovers`(문구 "cancel it … first").
- 사용자 모드 NAT(`user`)를 `networks` 맵 대상으로 주면 밖과 닿는 것으로 본다(`not_isolated`). 원본 NIC가 `user`면 거품이 맡는다(서브넷 없음).
- 기본 기다림: 후보 모두에 게스트 에이전트 채널이 있으면 `agent`, 아니면 `running`. 채널 없는 후보가 있는데 `agent`·`ip`를 청하면 400.
- VM `status.started_at`은 밀리초라 관찰에서 초로 바꾼다(`running_since`).
- 커밋 나눔: 엔드포인트와 실행기는 한 모듈(`recovery_checks/`)이라 한 커밋, 시험은 그 기능 커밋에 함께 넣었다.
- 웹 오류 번역(`errors.*`)은 108-3에서: i18n 시험이 모든 서버 코드를 요구하지 않는다. 새 코드는 6개 + `vm_not_found`(복구 지점 404).

웹 단계(108-3)가 쓸 API(`/api/v1`, OpenAPI 태그 `backups`):
- `POST /recovery-checks` 본문 `CreateRecoveryCheck{backups?: string[], backup?: string, pool: string, node?: string, networks?: {원본: 격리},
  wait?: "running"|"agent"|"ip", timeout_secs?: number(60~3600, 기본 900), settle_secs?: number(0~600, < timeout, 기본 60), keep?: bool,
  allow_routed_networks?: bool}`(백업은 이름·id, `backup`은 `backups` 뒤에 붙음) → 202 `Resource<RecoveryCheckSpec, RecoveryCheckStatus>`
  (이름 `<vm>-<YYYYMMDD-HHMMSS>`, `spec.backups`는 id, `spec.wait`는 채움, `status.state` `pending`).
  오류: 400 `recovery_check_invalid`(후보 0·6개 넘음·다른 VM·ready 아님·채널 없음+agent/ip·한도·없는 맵 대상), 400
  `recovery_check_network_required`(SDN 없음+거품 필요 — 문구에 원본 네트워크), 400 `recovery_check_not_isolated`(`details.networks`), 409
  `recovery_check_busy`(도는 시험 2개·같은 백업), 409 `cluster_upgrading`, 404(없는 백업·노드·풀), 403.
- `GET /recovery-checks` → `List<…>`(새것부터), `GET /recovery-checks/{key}`(이름·id).
- `POST /recovery-checks/{key}/actions/cancel` → 200 시험(`status.cancel_requested`; 끝났으면 그대로). `…/cleanup` → 200 /
  409 `recovery_check_not_kept`. `…/promote` 본문(없어도 됨) `PromoteBody{networks?: {원본: 대상}}` → 200 시험(`status.promote` 채움) /
  409 `recovery_check_not_kept` / 400(맵 원본이 이 시험의 네트워크가 아님·대상 없음) / 403(대상 `network.assign`). 진행은 `status.state`가
  `kept` → `promoted`, 실패면 `status.promote` 비고 `status.error` "cannot promote: …".
- `DELETE /recovery-checks/{key}` → 204 / 409 `recovery_check_leftovers`(`details.vms`·`details.networks`, 또는 끝나지 않음).
- `GET /backups/recovery-points?vm=<이름|id>&before=<유닉스 초>` → `RecoveryPoints{points: [{backup, name, created_at, target("bk"·
  "store:offsite"), verdict, confidence, reason}], recommended?: id, cutoff?: {at, reason: {kind: "suspicion", backup, name} | {kind: "before"}}}`
  (볼 수 있는 백업만) / 404 `vm_not_found`.
- 상태 칸(108-1 그대로 + `promote`): `state`·`attempts[{backup, backup_name, phase, result?, vm?, vm_id?, networks[], task?, started_at,
  booted_at?, finished_at?, guest?{os?, hostname?, ips[]}, detail, boot_recorded}]`·`bubbles{원본: 거품}`·`passed?`·`cancel_requested`·
  `cleanup_requested`·`started_at?`·`finished_at?`·`error?`·`promote?{networks, remapped}`. 백업 `status.boot_check{at, state, wait, detail,
  check, os?}`.
- 권한: 읽기 루트 `system.read`(viewer), 바꾸기 루트 `backup.restore`(operator 이상) + 만들기는 풀 `storage.allocate`·맵 대상 `network.assign`,
  넘기기는 대상 `network.assign`.

시험(2026-12-15, 이 Mac):
`cargo build --workspace --tests --all-features` 경고 없음, `cargo clippy --workspace --all-targets --all-features -- -D warnings` 통과,
`cargo fmt --check` 통과, `cargo test -p orbivisor-api` 전부 통과(시험 대상 161개, 2623 통과·0 실패·6 무시 — 새 `recovery_checks` 6, `alerts` 55에
새 1, `dr` 20, lib 903; 이번에는 `inventory::tests::scale_counts_contents_search`도 통과), `cargo test -p orbivisor-types` 1270 통과(넘기기 2 더함),
`cargo test -p orbivisorctl` 493 통과(새 `recovery_check` 5·`cli` 2), data-format 줄 `1 fb23d1f3…`을 더함(옛 판은 기능 `recovery-check`로
막혀 시험을 만들지 않고, 새 칸 `promote`는 없으면 안 씀) 뒤 `cargo test -p orbivisord --bins data_format` 통과, terraform
`TestSchemasMatchTheServer`(`ORBIVISOR_OPENAPI`=새 문서) 통과, k8s 스키마 시험은 이 Mac에서 대상 없음, `sh packaging/tests/name-test.sh` 통과.

### 108-3 (2026-12-15)
커밋: `1261e851` OpenAPI 스키마 이름 겹침 고침, `f40d70d0` 웹.

만든 것:
- `web/src/backups/recovery/`: `points.ts`(질의 `useRecoveryPoints`·`useRecoveryChecks`(키 `["recovery-checks"]`), 판정·상태 색,
  `candidates`(깨끗함·오탐을 새것부터 3개 — 서버 `recommended`와 같은 판단), `cutoffIndex`, `beforeSecs`, `sourceNetworks`, `promoteSources`,
  단계 막대 `STEPS`·`stepOf`), `RecoveryPointsDialog.tsx`, `CheckDialog.tsx`, `RecoveryChecksTab.tsx`, `RecoveryCheckSheet.tsx`,
  `BootBadge.tsx`(백업 표와 서랍이 함께 씀 — `BackupTable`↔`BackupSheet` 순환을 피해 따로).
- `BackupsPage`: 머리 "복구 지점 찾기", 탭 "백업"·"복구 시험"(`?tab=checks`, 루트 `system.read` — 없으면 탭 없이 표만). 탭을 바꾸면
  표의 `q`·`sort`·`guard`를 지운다. `VmBackups`: 백업이 있으면 "복구 지점 찾기"(그 VM 고정).
- `BackupTable`: "부팅" 칸(배지, 툴팁 = 시각·까닭), `RestoreDialog`를 내보내고 "격리된 네트워크에서 켜 보기(격리 복원)" 스위치 — 켜면
  이름·네트워크 맵·보안 그룹·라이브 복원을 숨기고 `POST /recovery-checks {backups:[id], pool, keep:true}`(거품 기본) → 그 시험 서랍.
  `BackupSheet`: "부팅 검증" 칸(마지막 결과·게스트 OS·"시험 보기" 링크·"부팅 검증" 단추).
- 권한 종류 `recovery-check`(읽기 `system.read`, 쓰기·동작 `backup.restore`), watch 보기 종류(`VIEW_KINDS`·`REFRESH_ON`), 시험 서버 기본
  `GET /recovery-checks` 빈 목록. 경보 `recovery_check_failed`: `CONDITION_KINDS`(백업 묶음 `isBackupStore` — 노드 거르기 없음), 트리
  잎·대상 `recovery_check`, 경보 링크 `/backups?tab=checks&open=<id>`, 조건 이름 "복구 시험 실패"/"Recovery check failed", 대응
  (`alertRunbook`). 오류 번역 7개(`recovery_check_*` 6 + `vm_not_found`), 감사 라우트 이름 5개.

정한 것·계획과 다른 것:
- **OpenAPI 스키마 겹침(108-1/2 결함)**: 복구 시험의 `CheckState`·`Confidence`가 노드 검사 `CheckState`·흐름 제안 `Confidence`를
  덮어 `pnpm gen:api` 뒤 웹 형 검사가 깨졌다. 타입 크레이트에서 `schema(as = RecoveryCheckState)`·`schema(as = PointConfidence)`로
  나누고 `tests/openapi.rs`에 단언을 더했다(직렬화는 그대로).
- 넘기기 대화상자는 네트워크 맵만(원본 = 거품 맡은 원본 ∪ 고른 격리 네트워크 원본, 기본은 원본 — 바꾼 것만 보냄), 확인 문구 = 시험
  이름, 설명에 "VM은 시험 이름을 그대로 쓰고 꺼진 채 남는다". 이름 칸은 없다(108-2 그대로).
- 검증 대화상자는 만들기 흐름(Composer)이 아니라 복원 대화상자와 같은 `FormDialog`(칸이 적고 복원과 나란히 쓰임). 고친 칸만 보낸다
  (기본: `{backups, pool}`). 기다림 한도는 분으로(1~60), 안정 시간(`settle_secs`)·`allow_routed_networks`는 화면에 두지 않았다(서버 기본).
- 찾기 대화상자의 동작은 그 대화상자를 닫고 복원·검증 대화상자로 바뀐다(취소해도 찾기로 돌아가지 않음). VM 고르기는 백업이 있는 VM
  (지운 VM은 백업에 남은 이름)이고 id로 묻는다.
- 띠 문구는 "여기부터 위는 의심 뒤(…)" — 목록이 새것부터라 띠 위가 의심 뒤다.
- 시험 서랍의 동작: `pending`·`running` 취소, `kept`(넘기기·뒷정리 요청 없음) 넘기기·뒷정리·콘솔 링크, 끝난 시험 지우기.

시험(2026-12-15, 이 Mac): 새 `backups/recovery/recovery.test.tsx` 13개(찾기 — 띠 자리·권함·판정 배지·before 보냄·axe, 띠 자리 순수
함수, 동작 단추가 맞는 대화상자를 엶, 검증 요청 바이트 — 기본값·맵·기다림·한도·keep, VM 탭에서 고정 VM, 탭 목록, 상태별 동작·단계
막대, promote 확인 문구·맵·axe, 지우기·뒷정리, 백업 표 부팅 칸·서랍 칸, 복원 스위치, 오류 번역), 고친 시험: `rule.test.ts` 조건 하나,
`LiveProvider.test.tsx` watch 종류. `pnpm lint`·`pnpm typecheck`·`pnpm build` 통과, `pnpm vitest run` 357 파일 4226개 중 `LiveProvider`
하나만 실패 → 고친 뒤 혼자 통과(16). i18n 짝·"그림·지도" 시험 통과. Rust: `cargo fmt --check`, `cargo test -p orbivisor-api --test openapi
--test recovery_checks`(1·6), `cargo test -p orbivisor-types recovery_check`(36) 통과. terraform 스키마 시험은 다시 돌리지 않았다(이름만 바뀐
두 스키마는 terraform이 쓰지 않음).

### 108-4 (2026-12-15)
커밋: `fa2e974f` 안내서.

만든 것: `docs/guide/backup.md` "랜섬웨어 대비" 안 "깨끗한 복구 지점 찾기와 복구 시험" 절(의심 탐지 다음) — 자르기 까닭(가장 이른
미해제 의심·`before`, 같거나 뒤), 판정 표(우선순위 차례)·신뢰도·권함, `backup recovery-points` 예시(CLI 코드의 머리 줄·열 그대로)·API,
복구 시험 여섯 단계·기다림 표(기본은 채널로)·한도·실패 문구, `--check`·`backup check` `--wait-done` 진행 줄, BOOT 열, 거품(OVN 필요·서브넷
본뜸·`user`)·맵 격리 검사·`allow_routed_networks`, 격리 복원(`restore --isolated` — `--network`만)·`recovery-check get`·넘기기(이름
그대로·꺼진 채·`ip_in_use`면 `kept`에 `cannot promote: …`)·뒷정리·취소(끝났으면 200)·지우기(409 leftovers)·50개 정리, API·오류 코드 표,
도는 시험 2개(`kept`는 세지 않음)·권한(읽기 `system.read`, 바꾸기 `backup.restore` + 풀·네트워크)·감사·경보 예시. 목차 줄, 절 머리 문단,
"웹 화면"에 복구 지점·복구 시험 줄, "랜섬웨어 대비의 한계"에 다섯 줄, PBS·Veeam 표(검증 칸에 요청할 때의 부팅 검증, "없는 것"은 예약
부팅 검증·화면 갈무리), 계획 68 한계의 "다음 계획" 줄. `docs/index.md` 진행 내역·설계·계획 줄.

정한 것: 예시의 판정 까닭은 `recovery_points`의 실제 문구(`no suspicion; verified` 등 — CLI 시험의 `clean`은 고정값일 뿐), 진행 줄은
`progress`의 꼴(3초마다 읽어 단계 몇은 빠질 수 있어 `…`). 새 앵커 셋(`#깨끗한-복구-지점-찾기와-복구-시험`·`#시험-장애-조치`·`#웹-화면`)과
파일의 모든 `](#…)` 링크가 제목 앵커로 풀리는지 스크립트로 확인.

남은 것: 실험실 배포·확인(위 "실험실" 줄)과 main 합치기·CI — 이 단계에서는 하지 않았다(코드 고침 없음).

### 실험실 (2026-12-15)
배포: p108 `e5b057a1`(웹·바이너리)을 svc01·svc02에. 뒤 커밋은 문서뿐.

준비: VM `rcsrc`(Debian 12 aarch64, 1GiB, 디스크 `rcsrc-root` 4G `local`, NIC `lan`, cloud-init 고정 주소 10.99.0.10 — vmbr0은 바깥·DHCP가
없는 안쪽 다리라 svc01에 임시 10.99.0.1/24를 붙임, 게스트 에이전트는 deb로 손수 설치). 저장소 `lab-store`에 백업 `rcsrc-clean-1..3`(VM을
끈 채 — 켠 VM의 저장소 백업이 새 빌드에서 `No file descriptor supplied via SCM_RIGHTS`로 실패, 계획 108과 따로인 버그로 고침 중) →
게스트에서 1GB 무작위 덮어씀 → `rcsrc-attack`이 의심 `yes`("26% of the disk changed (usual 1%) and new data does not compress (0.95, usual
0.17)"), `rcsrc-clean-3`이 저절로 2026-12-29까지 잠김 → `rcsrc-after`(탐지는 깨끗)는 의심 뒤로 보임.

확인한 것:
- `backup recovery-points rcsrc`: `rcsrc-clean-3` 권함, `rcsrc-attack`에서 자름.
- `--check --pool local --count 3 --wait-done`: 거품 `rc-156a0993-1`(overlay 영역) → `rcsrc-chk`로 복원 → 켬 → 게스트 에이전트 응답(Debian 12)
  → 치움. 3분 33초에 통과, 시험 `rcsrc-20261215-131923` passed, `backup list` BOOT ok(`rcsrc-clean-3`), 거품·VM 지워짐.
- `backup restore rcsrc-clean-3 --pool local --isolated --wait`(원본 `rcsrc`는 끔): 시험 `rcsrc-20261215-132411` `kept`, 격리망
  `lan→rc-8b1dc1c3-1`, `rcsrc-chk` 켜짐·게스트 에이전트 응답. 복원 작업 경고대로 cloud-init 고정 주소는 떨어지고 IPAM을 따름.
- 격리: `rcsrc-chk`의 NIC는 `rc-8b1dc1c3-1`, vmbr0에 붙은 탭은 `test-vm` 것 하나뿐. svc01(vmbr0)에서 `ping 10.99.0.10`과 시험 VM의
  링크 로컬 `fe80::5054:ff:fe64:a9c8%vmbr0` 모두 100% 손실.
- `recovery-check promote`: 상태 `promoted`, NIC `lan`으로 돌아옴, 시험 라벨 없음, VM 꺼짐, 거품 네트워크 지워짐(`network list`에 `rc-` 없음).
  이름은 `rcsrc-chk` 그대로(설계대로).
- 뒷정리: 시험 기록 둘·VM 둘·볼륨 셋·백업 넷 지움. `rcsrc-clean-3`은 잠금(`backup_locked`, 2026-12-29까지)이라 지울 수 없어 남김.
  svc01 임시 주소·키·deb 지움.

막힌 것: 처음 `restore --isolated`를 `--wait-done`으로 줬다가 없는 옵션이라 실패 — `restore`는 `--wait`(시험이 만들어질 때까지)만 있다.
