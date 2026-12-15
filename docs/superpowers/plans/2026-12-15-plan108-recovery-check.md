<!-- 상태: 진행 중(2026-12-15) -->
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
- [ ] 거품 나눔·API·스케줄러·promote·경보·CLI — 108-2
- [ ] 웹 찾기·검증·탭·부팅 칸·격리 복원 스위치 — 108-3
- [ ] 안내서 — 108-4
- [ ] main 합침·CI·실험실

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
