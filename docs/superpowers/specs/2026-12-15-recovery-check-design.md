# 계획 108 설계: 깨끗한 복구 지점 찾기·격리 복원·부팅 검증

상태: 설계(2026-12-15). 주인 요청(2026-12-15, 외부 일정 "[2차] Orbivisor 고도화 - 랜섬웨어 대응 백업 — 3일차"): 아직 없는 세 가지를 만든다 —
(1) 여러 백업을 훑어 **깨끗한 복구 지점**을 찾아 주기, (2) DR 계획 없이 **VM 하나를 격리된 네트워크로 복원**, (3) 복원한 VM이 실제로
**부팅되고 정상인지 확인**(Veeam SureBackup 같은 부팅 검증). 주인 지침 "추천방식으로 끝까지 진행" — 물음은 권고안으로 정했다(§11).

## 1. 지금과 목표

### 1.1 지금(main `1317c0fc`)
- 의심 탐지(계획 78)는 **저장소 백업 하나**를 판정해 `status.suspicion`을 쓰고 그 VM의 마지막 깨끗한 백업을 자동으로 잠근다
  (`orbivisor-api/src/backup_suspicion.rs`). 웹 복원 대화상자는 의심 백업에 "마지막 깨끗한 백업으로 바꾸기"(`web/src/backups/locks.ts:47`
  `lastCleanBackup`)를 보인다. 그러나 **암호화가 끝난 뒤의 백업**은 바뀐 양이 다시 작아 깨끗하게 보인다 — 의심 백업보다 뒤의 백업이
  더 위험한데 "마지막 깨끗한 백업"은 그것을 고를 수 있다(의심 백업 뒤에 판정 깨끗한 백업이 있으면).
- 청크 검증(`status.verify`, 저장소 백업만)은 데이터가 온전한지만 본다. 부팅되는지는 모른다.
- 격리 복원은 DR 계획의 **시험 장애 조치**에만 있다(`dr/scheduler.rs` `create_bubble`·`bubble_subnets`·`delete_network`, 거품 SDN 네트워크
  `drt-<계획>-<n>`). DR 계획 없이 백업 하나를 격리해 되살릴 길이 없다.
- 부팅 확인도 DR 시험의 기다림(`DrWait::{Running, Guest, Ip}`, `dr.rs:195` `wait_met`)뿐이고 결과가 백업에 남지 않는다. 화면 갈무리 API는 없다.

### 1.2 목표
1. **복구 지점 찾기** — VM 하나의 모든 백업(풀·저장소)을 새것부터 훑어 백업마다 판정(깨끗함·의심 뒤·의심·검증 실패·부팅 실패·체인 깨짐)을
   붙이고 **권하는 복구 지점** 하나를 고른다. 의심 백업이 있으면 그보다 **앞선** 백업만 후보다. 공격 시각을 알면 `before`로 자른다.
2. **복구 시험(RecoveryCheck)** — 백업을 **거품 네트워크**(밖과 끊긴 SDN 네트워크)로 새 VM에 복원해 켜고, 정해진 기다림(실행 유지·게스트
   에이전트 응답·IP)을 확인한 뒤 **결과를 백업에 남기고**(`status.boot_check`) 치운다 — 부팅 검증. 후보를 여러 개 주면 새것부터 차례로
   시험해 **처음 통과한 것**에서 멈춘다 — 찾기 + 검증.
3. **격리 복원** — 복구 시험을 `keep`으로 하면 통과한 VM을 치우지 않고 거품 안에서 켜 둔다. 사람이 콘솔로 들어가 보고, 괜찮으면 **운영으로
   넘기기**(원래 네트워크로 NIC를 돌리고 거품을 지움), 아니면 뒷정리.

### 1.3 하지 않는 것(§10)
- 예약 부팅 검증(백업 작업마다 자동 SureBackup), 화면 갈무리, 게스트 안 스크립트·포트 검사, 여러 VM을 묶은 시험(DR 계획이 한다).
- OVN이 없는 클러스터의 자동 거품(커널 vxlan 영역으로 거품 만들기) — 그때는 사람이 고른 격리 네트워크를 맵으로 준다.
- 백업 안 파일 단위 악성 코드 검사.

## 2. 복구 지점 찾기

### 2.1 순수 함수(`orbivisor-types/src/recovery_check.rs`)
```rust
pub fn recovery_points(backups: &[Backup], vm: Uuid, before: Option<u64>) -> RecoveryPoints
pub struct RecoveryPoints {
    pub points: Vec<RecoveryPoint>,          // 새것부터
    pub recommended: Option<Uuid>,           // 권하는 복구 지점(백업 id)
    pub cutoff: Option<Cutoff>,              // 무엇으로 잘랐나
}
pub struct Cutoff { pub at: u64, pub reason: CutoffReason }   // Suspicion{backup, name} | Before
pub struct RecoveryPoint {
    pub backup: Uuid, pub name: String, pub created_at: u64, pub target: String,   // "bk" 또는 "store:offsite"
    pub verdict: PointVerdict,               // clean | after-suspicion | suspicious | verify-failed | boot-failed | broken-chain | dismissed
    pub confidence: Confidence,              // boot-checked | verified | unchecked (clean·dismissed만 의미)
    pub reason: String,                      // 사람이 읽는 까닭
}
```
- **대상**: 그 VM id의 `ready` 백업 모두(풀·저장소·받은 사본). 지운 VM도 id로 찾는다.
- **자르기(cutoff)**: 오탐으로 표시하지 않은 의심 백업 가운데 **가장 이른 것**의 `created_at`, `before`가 있으면 둘 가운데 이른 것.
  자르는 시각 이후(같거나 뒤)의 백업은 `after-suspicion`(의심 백업 자신은 `suspicious`) — 암호화가 시작된 뒤라 깨끗하다고 믿지 않는다.
  가장 이른 것을 쓰는 까닭: 둘째 의심은 첫 공격이 이어진 것이거나 새 공격이다 — 어느 쪽이든 첫 의심 앞이 안전하다.
- **빼기**: `status.verify.state == failed` → `verify-failed`, `status.boot_check.state == failed` → `boot-failed`, 증분 체인의 조상 가운데
  `ready`가 아니거나 목록에 없거나 검증 실패인 것이 있으면 `broken-chain`.
- **권하는 지점**: 자르기 앞의 `clean`·`dismissed` 가운데 가장 새것. 신뢰도는 `boot-checked`(부팅 검증 통과) > `verified`(청크 검증 ok) >
  `unchecked`로 적기만 하고 고르는 순서는 바꾸지 않는다(새것이 데이터 잃음이 적다). 후보가 없으면 `recommended: None`.
- 풀 백업은 의심 판정이 없다 — 저장소 백업의 의심으로 정한 자르기는 같은 VM의 풀 백업에도 똑같이 적용한다(시각으로 자른다).

### 2.2 API·CLI
- `GET /api/v1/backups/recovery-points?vm=<VM 이름|id>[&before=<유닉스 초>]` → `RecoveryPoints`(+ 백업 이름). 읽기 권한(백업 읽기와 같다).
  VM 이름이 지금 VM과 지운 VM(백업의 `vm_name`) 둘에 맞으면 지금 VM.
- `orbivisorctl backup recovery-points web [--before 2026-11-29T02:00:00Z]` — 표(NAME CREATED TARGET VERDICT CONFIDENCE REASON)와 맨 위
  `recommended: web-20261128-030000 (verified)` 줄, 자르기가 있으면 `cut at 2026-11-29 03:00 UTC: suspicious backup web-20261129-030000`.
  `--check [--count 3]`면 권하는 지점부터 후보 N개(기본 3, 최대 5)로 복구 시험을 시작한다(§3).

## 3. 복구 시험(RecoveryCheck)

### 3.1 리소스
새 Raft 종류 `Kind::RecoveryCheck`(경로 `/recovery-checks`, 이름은 서버가 `<vm 이름>-<YYYYMMDD-HHMMSS>`로 정함, 폴더 없음).
```rust
pub struct RecoveryCheckSpec {
    pub backups: Vec<Uuid>,            // 시험할 후보, 차례대로(1~5개, 같은 VM)
    pub pool: String,                  // 시험 VM 디스크를 둘 풀
    pub node: Option<String>,
    pub networks: BTreeMap<String, String>,  // 원본 네트워크 → 사람이 고른 격리 네트워크(없는 것은 거품)
    pub wait: CheckWait,               // running | agent | ip (기본: 백업 VM에 게스트 에이전트 채널이 있으면 agent, 없으면 running)
    pub timeout_secs: u64,             // 켠 뒤 기다림 한도(기본 900, 60~3600)
    pub settle_secs: u64,              // 실행이 이만큼 이어져야 통과(기본 60, 0~600) — 부팅 고리·커널 패닉 뒤 꺼짐을 잡는다
    pub keep: bool,                    // 격리 복원: 통과한 VM을 켜 둔다
    pub allow_routed_networks: bool,   // networks 맵 대상이 밖과 닿아도(브리지·공급자·라우터) 진행
}
pub struct RecoveryCheckStatus {
    pub state: CheckState,             // pending | running | passed | failed | kept | promoted | cancelled
    pub attempts: Vec<CheckAttempt>,   // 후보마다 하나, 시작한 것만
    pub passed: Option<Uuid>,          // 통과한 백업
    pub cancel_requested: bool, pub cleanup_requested: bool,
    pub started_at: Option<u64>, pub finished_at: Option<u64>,
    pub error: Option<String>,
}
pub struct CheckAttempt {
    pub backup: Uuid, pub backup_name: String,
    pub phase: AttemptPhase,           // networks | restoring | starting | waiting | passed | failed | cleaning | cleaned
    pub vm: Option<String>, pub vm_id: Option<Uuid>,
    pub networks: Vec<String>,         // 이 시도가 만든 거품
    pub task: Option<Uuid>,            // 지금 기다리는 Task(복원·켜기·끄기·지우기)
    pub started_at: u64, pub booted_at: Option<u64>, pub finished_at: Option<u64>,
    pub guest: Option<GuestSeen>,      // {os, hostname, ips} — 에이전트가 답했으면
    pub detail: String,                // 통과·실패 까닭
}
```
라벨: 시험 VM·거품 네트워크에 `orbivisor.io/recovery-check=<시험 id>`. 지우기·치우기는 이 라벨이 맞는 것만 한다(DR과 같은 규칙).

### 3.2 상태 기계(순수 `plan(check, obs) -> Action`, 리더의 `RecoveryCheckScheduler`가 실행)
`DrScheduler`와 같은 꼴: 리더가 몇 초마다 `observe`로 VM·Task·네트워크·게스트 정보를 모으고, 순수 함수가 다음 동작 하나를 정하고, 실행기가
하고 상태를 Raft에 쓴다. 리더가 바뀌어도 상태에서 이어진다.

시도 하나:
1. **networks** — 백업 VM 스펙의 NIC 네트워크 가운데 `networks` 맵에 없는 것마다 거품 `rc-<시험 id 앞 8자>-<n>`(SDN, 라우터·업링크 없음,
   서브넷은 원본 네트워크의 서브넷을 본뜸 — 유동 풀·IPv6 알리기 뺌, MTU 같음). 이미 이 시험의 거품이면 그대로. 한 시험의 시도들은
   거품을 함께 쓴다(시도가 끝나도 지우지 않고 시험이 끝날 때 지운다).
2. **restoring** — `start_restore(principal None)`: 이름 `<vm>-chk`(63자 넘으면 줄이고 해시), 풀·노드, 네트워크 맵(거품·사람 맵), 라벨,
   보안 그룹은 그대로. 이미 그 이름의 VM이 있으면(남의 것) 이름 뒤에 `-2`…를 붙인다. 복원 Task가 실패하면 시도 `failed`.
3. **starting** — VM 켜기 Task. 실패하면 `failed`("cannot start: …").
4. **waiting** — 통과: `running`이 `settle_secs` 동안 이어지고, 그 위에 `agent`면 게스트 에이전트가 답함(`guest::cached_info`), `ip`면 전역 주소가
   하나 이상 보임. 실행이 끊기면(꺼짐·크래시) 곧 `failed`("VM stopped after N s"), `timeout_secs`가 지나면 `failed`("guest agent did not
   answer within 15m"). 에이전트 채널이 없는 VM에 `agent`·`ip`를 청하면 만들 때 400.
5. **결과 쓰기** — 백업 `status.boot_check = {at, state: ok|failed, wait, detail, check: 시험 id, os?}`(늘 마지막 것 하나).
6. **치우기** — `keep`이고 통과면 남긴다(시험 `kept`). 아니면 VM을 강제로 끄고 지우고 디스크를 지운다(`dr/scheduler.rs`의 `remove_vm`과 같다).
   실패했고 다음 후보가 있으면 다음 시도로, 통과면 시험 `passed`, 후보가 끝났으면 `failed`. 마지막에 거품을 지운다(`kept`면 남김).

취소(`cancel`)는 지금 시도를 치우고 `cancelled`. `kept` 시험의 **뒷정리**(`cleanup`)는 VM·거품을 지우고 `passed`로 끝낸다(결과는 이미 백업에 있다).

### 3.3 운영으로 넘기기(promote, 격리 복원의 끝)
`POST /recovery-checks/{key}/actions/promote {"name"?: 새 이름, "networks"?: {거품이 맡은 원본 → 대상}}` — `kept`일 때만(아니면 409
`recovery_check_not_kept`). VM을 끄고(켜져 있으면), NIC를 원본 네트워크로(맵이 있으면 그 대상으로) 돌리고, 시험 라벨을 떼고, 이름을 주면 바꾸고,
거품을 지운다. VM은 꺼진 채 남는다(사람이 켬 — 같은 주소의 원본이 아직 돌 수 있다). 대상 네트워크가 없으면 400. 상태 `promoted`.

### 3.4 API
- `POST /api/v1/recovery-checks` `{backups|backup, pool, node?, networks?, wait?, timeout_secs?, settle_secs?, keep?, allow_routed_networks?}` → 202
  시험. 루트 `backup.restore`와 같은 권한(operator 이상, 풀·네트워크 권한은 복원과 같게 본다).
  - 400: 후보 0개·6개 넘음·서로 다른 VM·`ready`가 아님(`recovery_check_invalid`), 거품이 필요한데 SDN이 세워지지 않음
    (`recovery_check_network_required` — `networks` 맵으로 격리 네트워크를 고르라는 문구), 맵 대상이 밖과 닿음(`recovery_check_not_isolated`,
    `details.networks`), 에이전트 채널 없는 VM에 `agent`·`ip`.
  - 409: 도는 시험이 클러스터에 2개(`recovery_check_busy` — 시험 VM이 풀·메모리를 먹는다), 같은 백업의 시험이 돌고 있음, `cluster_upgrading`
    (기능 `recovery-check`).
- `GET /recovery-checks`·`GET /recovery-checks/{key}`, `POST …/actions/cancel`·`cleanup`·`promote`, `DELETE /recovery-checks/{key}`(끝났고
  남은 VM·거품이 없을 때만, 아니면 409 `recovery_check_leftovers`).
- `POST /backups/{key}/actions/restore`(기존)는 그대로. 웹·CLI의 "격리 복원"은 `keep: true` 시험이다.
- 정리: 끝났고 남은 것이 없는 시험은 50개만 남긴다(리더 틱).

### 3.5 CLI
```bash
orbivisorctl backup check web-20261128-030000 --pool local [--wait agent|ip|running] [--timeout 15m] [--wait-done]
orbivisorctl backup recovery-points web --check --pool local --count 3 --wait-done     # 찾기 + 차례로 검증
orbivisorctl backup restore web-20261128-030000 --name web-iso --pool local --isolated   # keep 시험(이름은 시험 VM 이름)
orbivisorctl recovery-check list|get|cancel|cleanup|delete NAME
orbivisorctl recovery-check promote NAME [--name web] [--network lan=lan]
```
`backup list`에 `BOOT` 칸(ok·failed·-). `--wait-done`은 시도마다 단계가 바뀔 때 한 줄(`web-20261128-030000: waiting (guest agent)`)과 끝 줄.

## 4. 판 섞임
기능 `recovery-check`(`node.rs` FEATURES). 모든 노드가 알아야 시험을 만든다(409 `cluster_upgrading`). 백업의 `boot_check`는
`skip_serializing_if = None`이라 옛 노드가 읽어도 문제없다. 복원은 기존 Task(`BackupRestore`)를 그대로 쓴다.

## 5. 거품 코드 나누기
DR의 `create_bubble`·`bubble_subnets`(네트워크를 본뜨는 부분)·`delete_network`의 몸통을 새 모듈 `orbivisor-api/src/bubble.rs`로 옮긴다:
`ensure(state, name, label: (&str, &str), subnets, mtu)`, `remove(state, name, label)`, `subnets_like(net)`. DR은 이것을 부르고(IP 규칙에서 망을
세는 DR만의 갈래는 DR에 남김) 동작은 같다 — DR 시험 테스트가 그대로 통과해야 한다. 격리 검사 `routed_networks`도 네트워크 이름 목록을 받는
함수로 바꿔 함께 쓴다.

## 6. 경보
조건 `recovery_check_failed`(시험이 `failed`로 끝남, 대상 시험 — 지우면 풀림). 규칙을 만들어야 알린다(기본 규칙 없음).

## 7. 화면
- **보호 › 백업**: 머리에 "복구 지점 찾기" 단추 → 대화상자: VM 고르기(VM 상세 백업 탭에서 열면 그 VM), "공격 시각 이전만"(날짜·시각, 선택),
  목록(새것부터, 판정 배지·신뢰도·까닭, 자르기 줄을 목록 사이에 "여기부터 의심 뒤" 띠로), 권하는 지점에 "권함" 표시. 줄마다 "복원"·"격리 복원"·
  "부팅 검증", 머리에 "후보 차례로 검증(3개)".
- 백업 목록에 "부팅" 칸(배지 ok·실패, 마우스를 올리면 시각·까닭). 상세 서랍에 "부팅 검증" 칸(마지막 결과, "부팅 검증" 단추).
- **보호 › 백업 › 복구 시험** 탭: 시험 목록(상태·후보·통과한 백업·시작·걸린 시간), 서랍에 시도마다 단계·VM(링크)·게스트 OS·주소·까닭, 동작
  "취소"·"뒷정리"·"운영으로 넘기기"(이름·네트워크 맵, 확인)·"지우기". `kept`면 시험 VM 콘솔 링크.
- 복원 대화상자: "격리된 네트워크에서 켜 보기(격리 복원)" 스위치 — 켜면 이름 대신 시험이 만들어지고 복구 시험 탭으로 간다.
- 문구에 "그림"·"지도"를 쓰지 않는다(i18n 규칙).

## 8. 권한·감사
만들기·취소·뒷정리·넘기기·지우기는 operator 이상(복원과 같음), 넘기기는 대상 네트워크 쓰기 권한을 본다. 모두 감사 기록(`recovery-check
create <이름> (backups …)` 등).

## 9. 시험
- 순수: `recovery_points`(자르기 — 가장 이른 미해제 의심, `before`, 둘 다; 검증·부팅 실패 빼기; 체인 깨짐; 오탐 표시는 깨끗; 풀 백업도 시각으로
  자름; 권하는 지점·신뢰도), `plan`(시도 단계 넘김, 실행 끊김, 시간 초과, keep, 다음 후보, 취소·뒷정리, 거품 함께 씀).
- API(FakeStorage, 기존 DR 시험 테스트처럼): 만들기 검사 400·409, 복원 Task가 라벨·거품 맵으로 만들어짐, 통과 뒤 `boot_check` 쓰기·치우기,
  실패 → 다음 후보, keep → promote(NIC 되돌림·라벨 뗌·거품 지움), cleanup, delete leftovers 409, 기능 없는 노드 409, 경보 조건.
- DR 회귀: 거품 코드를 옮긴 뒤 기존 `dr` 테스트 전부.
- 웹: 찾기 대화상자(자르기 띠·권함·동작), 복구 시험 탭·서랍, 복원 대화상자 스위치, ko/en 문구.
- 실험실: svc01/svc02에서 작은 VM(cirros 또는 Rocky, 게스트 에이전트 있음)을 저장소로 백업 3개 이상 → 의심을 흉내(디스크를 무작위로 덮어쓰고
  백업) → `recovery-points`가 그 앞을 권함 → `--check`로 부팅 검증 통과·`boot_check` 기록 → 격리 복원 keep → 콘솔 확인 → promote → 지움.

## 10. 하지 않는 것·뒤로 미룸
- 예약 부팅 검증(백업 작업 `verify_boot`), 화면 갈무리(QMP `screendump`), 게스트 안 스크립트·포트 검사, 앱 그룹 시험(DR 계획이 한다).
- OVN 없는 클러스터의 자동 거품. 거품의 DHCP는 SDN 서브넷 DHCP 그대로다(본뜬 서브넷이 DHCP면 시험 VM이 주소를 받는다).
- 다른 클러스터로 복제된 사본만 있는 백업의 시험(그 클러스터에서 한다).

## 11. 정한 것(권고안)
1. 자르기 기준은 **가장 이른** 미해제 의심(가장 늦은 것이 아니라) — 첫 공격 앞이 안전하다.
2. 권하는 지점은 신뢰도보다 **새것** 우선 — 데이터 잃음이 적고, 신뢰도는 보이고 "후보 차례로 검증"이 확인해 준다.
3. 시험 하나 = 백업 후보 목록(1~5). 단일 검증과 "찾기+검증"이 같은 상태 기계.
4. 격리 복원 = `keep` 시험(따로 기능을 만들지 않음) + promote.
5. 거품은 DR 코드를 나눠 함께 쓴다(같은 격리 보장). OVN이 없으면 사람이 고른 격리 네트워크.
6. 클러스터에 도는 시험은 2개까지.
7. 기본 기다림: 에이전트 채널이 있으면 `agent`, 없으면 `running` + 60초 유지.

## 12. 단계
- 108-1 타입: `recovery_check.rs`(리소스·`recovery_points`·`plan`), `BackupStatus.boot_check`, 종류·경로·기능 상수, 경보 조건 타입.
- 108-2 API·스케줄러·CLI: `bubble.rs`로 DR 거품 나누기, 엔드포인트, `RecoveryCheckScheduler`, `boot_check` 쓰기, 경보 조건 평가, CLI, 테스트.
- 108-3 웹: 찾기 대화상자, 부팅 칸·서랍 칸, 복구 시험 탭, 복원 대화상자 스위치.
- 108-4 안내서(`backup.md` "랜섬웨어 대비"에 "깨끗한 복구 지점 찾기와 복구 시험" 절, PBS·Veeam 견주기 표 고침, 다음 계획 목록 고침) + 실험실.
