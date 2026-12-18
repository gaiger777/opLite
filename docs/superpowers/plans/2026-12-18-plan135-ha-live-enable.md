# 계획 135 — 켜진 VM의 HA 켜기와 VM 목록의 HA 칸 (구현 계획)

브랜치 `feat/plan135-ha-live-enable`(작업 트리 `~/ai-pjt/opLite-wt/ws135`), 한 번에 병합한다. 사용 안내는
[HA](../../guide/ha.md#켜진-vm의-ha-켜기)·[VM](../../guide/vms.md).

사용자 요청(2026-12-18): HA 켜기가 VM 편집 › 일반에 숨어 있어 목록에서 켜고 싶고, 목록에 HA를 켤 수 있는지가 함께 나오면
좋겠고, **왜 VM이 멈춰 있을 때만 켤 수 있는지** 불편하다.

멈춤 규칙(커밋 f2ae9de4)의 까닭: 노드가 과반수와 끊긴 동안 HA를 켜면 그 노드는 VM이 HA인 줄 모르므로(새 스펙을 받지 못함)
리스가 끝나도 VM을 끄지 않고 watchdog도 그 VM 몫으로 노드를 재시작하지 않는다. 그 사이 리더는 리스가 끝난 노드의 HA VM을
다른 노드에서 켠다 → 같은 디스크로 두 벌이 돈다(디스크 망가짐). 멈춘 VM은 노드가 켤 때 리스·watchdog를 확인하므로 안전했다.

## 135-1 "보호 준비 중" 표시와 노드의 확인 (VMware "HA 보호됨"과 같은 모델)

- `VmHaStatus.protect_pending: Option<Uuid>`(새 칸, 없으면 보호 중). **없으면 보호 중**이라 업그레이드 전부터 돌던 HA VM은
  옮겨 쓰기 없이 그대로 보호된다. 값은 켤 때마다 새로 만든 표(uuid)다.
- API(`write_spec`, `PUT /vms/{key}`·새 `POST /vms/{key}/ha` 같은 길): 멈추지 않은 VM의 HA를 끔 → 켬으로 바꿀 때
  1. status에 새 표를 쓴다(`update_status_checked`, 읽은 revision),
  2. 그 쓰기의 revision으로 스펙을 쓴다(`update_spec`, 기대 revision). 그 사이 누가 쓰면 둘째가 실패하고 처음부터 다시 한다.
  리더가 표 없이 "HA 켜짐" 스펙을 보는 순간이 없다(표가 스펙보다 먼저 커밋된다).
- 노드(작업자 `reconcile`): 이 노드에 배정된 VM의 status를 쓸 때 표를 지운다 —
  - 켜진 HA VM: QEMU가 이 노드에서 돌고, guard에 도는 HA VM으로 알렸고(`report_running`), `guard.arm()`이 성공했을 때(리스가
    살아 있고 watchdog가 열림). 이 쓰기는 과반수가 있어야 커밋되므로 커밋된 뒤에는 노드가 HA인 줄 알고 끊기면 스스로 끈다.
  - HA VM인데 QEMU가 이 노드에 없음(켤 때 `ha_blocked`가 리스·watchdog를 다시 본다). HA가 꺼진 VM의 표는 두다 — 처음에는
    지웠는데, API가 표를 쓰고 스펙을 쓰기 전에 노드가 곧바로 지워 스펙 쓰기가 revision 충돌로 열 번 다 실패했다(시험이 찾음,
    409 `busy`). 리더는 HA가 아닌 VM을 보지 않으므로 남아도 뜻이 없고, 다시 켜면 새 표로 바뀐다.
  - 표 지우기는 **읽은 revision에 한 첫 쓰기에서만** 적용된다(`merge_ha`). 다시 읽어 쓰는 재시도는 저장된 표를 그대로 둔다 —
    그 사이 HA가 꺼졌다 다시 켜졌으면 새 표이고, 옛 판단으로 지우면 안 된다. 다음 단계가 새로 판단한다.
- 리더: `runs_ha`·`recoverable`이 표가 있는 VM을 HA가 아닌 VM처럼 본다(`Vm::ha_protected`) — 다른 노드에서 켜지 않고 그 VM
  몫으로 노드 전원을 끄지 않는다. 노드가 끊긴 채 확인하지 못하면 표가 남아 복구하지 않는다(안전한 쪽).
- 섞인 판: 옛 리더는 표를 모르고 복구하고 옛 노드는 status를 쓸 때 표를 버린다 → 새 기능 `ha-live-enable`을 모든 노드가
  알릴 때만 켜진 VM의 HA를 켠다. 아니면 지금처럼 409 `vm_running`(문구에 "업그레이드를 마치거나 멈춘 뒤").
- `guest_watch`는 그대로 멈춘 VM에서만 켜고 끈다(게스트 에이전트 채널 장치가 바뀌어 도는 QEMU와 어긋난다). 기본 정책은
  `guest_watch`가 없으므로 목록의 켜기와 상관없다.

## 135-2 `POST /vms/{key}/ha` (목록·여러 대 켜기·끄기)

- 본문 `{"enabled": bool}`. 켜기: 정책이 없으면 기본 정책(`true`), `ignored`면 `started`로(나머지 값은 그대로). 이미
  켜졌으면 그대로 200. 끄기: 기본 정책이면 `false`, 아니면 `ignored`(우선순위·그룹을 잃지 않음). `write_spec` 길이라 HA
  가능 노드·공유 풀 ISO·템플릿 검사가 그대로다.
- 경로표 `Object(Vm, VmConfig)`(PUT과 같은 권한), 모든 노드가 `ha-live-enable`을 알아야 한다(VM을 찾기 전 409
  `cluster_upgrading`). 감사: 라우트 항목 + 설명 `vm ha {name} on|off`.
- CLI `orbivisorctl vm set --ha`의 도움말 "VM이 멈춰 있어야" 문구를 고친다.

## 135-3 웹

- `vms/ha.ts`: `haProtection(vm)` = `off`·`pending`(켜짐·보호 준비 중)·`protected`, `haBlock(vm, nodes, upgraded)` = 켤 수
  없는 까닭(템플릿, 노드 강제 차단 꺼짐, HA 가능 노드 없음, 섞인 판에서 켜진 VM).
- VM 목록 HA 칸: 켜짐(보호 중) / 보호 준비 중 / 꺼짐 + 켤 수 없으면 까닭(title·sr-only). `vm.config`가 있으면 칸 안의
  스위치로 켜고(바로), 끄기는 확인 대화상자를 거친다. 여러 대: 일괄 막대에 "HA 켜기"·"HA 끄기"(권한 `vm.config`, VM마다 까닭).
- VM 상세 머리 배지·개요 줄·미리보기: "HA 보호 준비 중".
- 편집 › 일반: 실행 중 잠금(`vmForm.haRunning`)은 섞인 판일 때만, 실행 중에 켜면 "켜 둔 노드가 확인하면 보호" 안내.

## 시험

- API(`tests/vms.rs`): 켜진 VM의 HA 켜기 200 + `status.ha.protect_pending`, 섞인 판(기능 없는 노드) 409, 끄기는 늘 됨,
  `POST /vms/{key}/ha` 켜기·끄기·권한(403)·감사.
- 리더(`ha.rs` 단위): 표가 있는 VM은 `recoverable`·`runs_ha`가 거짓, 표가 없으면 참.
- 작업자(`worker.rs` 단위): 리스 살아 있고 도는 VM → 표 지움, 리스가 끝난(끊긴) 노드 → 쓰지 못해 남음, 재시도에서 새 표를
  지우지 않음(`merge_ha`).
- 업그레이드(`orbivisord/tests/upgrade.rs`): 섞인 판에서 `POST /vms/web/ha` 409 `cluster_upgrading`.
- 웹: 목록 칸 세 상태·까닭·스위치·끄기 확인·권한 없음, 일괄 까닭.

## 실험실 확인

2026-12-18, main a015ee7d를 svc01·svc02(둘 다 watchdog 강제 차단)에 깔고 확인했다. 그림은 `opLite-wt/shots-p135/`.

- 두 노드 모두 `ha-live-enable`을 알린다.
- svc02에서 도는 `san-vm`(SAN 디스크)에 `POST /vms/san-vm/ha {"enabled":true}`: 응답에 `status.ha.protect_pending`이 있고, 0.16초 뒤
  읽으면 표가 없다(노드가 `arm()` 뒤 지움 — 보호 중). 끄기는 `spec.ha=false`.
- 목록(1440px): HA 칸에 `san-vm` "—" → 스위치 켜기 → "켜짐", `test-vm`은 "켤 수 없음"과 까닭(ISO가 노드 로컬 풀). 끄기는
  확인 창을 거친다. 노드가 너무 빨리 확인해 "보호 준비 중"은 화면에 잡히지 않았다(API 응답과 시험으로 확인).
- 처음 깔았을 때 HA 칸이 1920px부터만 열이라 1440 화면에서는 펼침 행에 숨었다 → 1280px부터 열로 고쳤다(a015ee7d).
- 감사 로그: `POST /vms/{key}/ha` 200, 세부 `vm ha san-vm on` / `off`.

## 보안

기본은 안전한 쪽이다: 확인이 없으면 보호하지 않는다(표가 남으면 복구하지 않는다). 끄기는 늘 된다.

- **스플릿 브레인(핵심).** 리더가 다른 노드에서 VM을 켜는 것은 VM을 돌리는 노드가 그 VM의 HA를 **과반수 커밋으로** 확인한
  뒤뿐이다. 확인 쓰기(표 지우기)는 노드가 HA가 켜진 스펙을 읽고, 그 VM을 guard에 도는 HA VM으로 알리고, `arm()`(리스 살아
  있음 + watchdog 열림)이 된 뒤에만 하고, 읽은 revision에 조건부(`update_status_checked`)라 그 사이 스펙·표가 바뀌면
  적용되지 않는다. 끊긴 노드는 쓰기를 커밋하지 못하므로 표가 남는다.
- **순서.** 표(status) → 스펙 순으로 쓰고 스펙 쓰기는 표 쓰기의 revision을 기대한다: 리더가 "HA 켜짐 + 표 없음"을 볼 수 있는
  순간이 없다. 표만 남는 실패(스펙 쓰기 거절)는 HA 꺼진 VM이라 리더가 보지 않는다.
- **켰다 끄고 다시 켜기.** 켤 때마다 새 표(uuid v4). 노드의 지우기는 읽은 revision의 첫 쓰기에서만 적용되고 다시 읽어 쓰는
  재시도는 저장된 표를 둔다(`merge_ha`) — 옛 판단이 새 표를 지우지 않는다.
- **섞인 판.** 옛 리더·옛 노드는 표를 모르거나 버리므로 모든 노드가 `ha-live-enable`을 알 때만 켜진 VM의 HA를 켠다(아니면
  예전 409). `POST /vms/{key}/ha`는 VM을 찾기 전에 409 `cluster_upgrading`.
- **권한.** `POST /vms/{key}/ha`는 경로표 `Object(Vm, VmConfig)` — PUT과 같다(폴더·객체 grant, API 토큰 범위, 울타리 토큰은
  레이블을 바꾸지 않음). 웹은 VM마다 `vm.config`가 있을 때만 스위치를 보이고 일괄 막대는 VM마다 `denied` 까닭을 보인다(서버가
  다시 본다). 읽기 사용자는 403(시험).
- **감사.** 새 라우트 항목(`POST /vms/{key}/ha`, 웹 감사 문구 "VM {{key}} HA 켜기·끄기")과 설명 `vm ha <이름> on|off`, PUT의
  설명에 `ha=on`·`ha=off`.
- **입력.** 본문은 `deny_unknown_fields`의 `{enabled: bool}` 하나. 나머지 검사(HA 가능 노드, 템플릿, 공유 풀 ISO, HA 용량
  예약 `ha_capacity`, 할당량)는 `write_spec` 그대로다.
- **알려진 창(문서화).** 켠 순간부터 노드 확인까지(보통 몇 초)는 보호되지 않는다. 노드가 확인 전에 죽으면 VM은 다른 노드에서
  켜지지 않는다(노드가 돌아오면 그 노드에서). watchdog가 열리지 않는 노드는 확인하지 않는다(표와 status 까닭이 남는다).

## 보안 검토

병합 전 자체 검토(2026-12-18).

- **split brain**: 리더가 VM을 다른 노드에서 켜는 조건은 `protected(vm)`(HA 켜짐 + 표 없음) 하나다. 표는 API가 스펙보다
  먼저 revision을 이어 쓰므로 "HA 켜짐인데 표가 없는" 틈이 없다. 노드는 `report_running` 뒤 `arm()`이 성공해야 지우고,
  지우기는 읽은 revision으로 확인하며 쓰는 첫 시도에서만 한다(다시 읽은 status에 다른 표가 있으면 그대로 둔다).
  리스를 못 늘리는 노드는 표를 지우지 않아(시험 `Partitioned`) 그 VM은 다른 노드에서 켜지지 않는다. 문제 없음.
- **시험이 찾은 버그**: 처음에는 HA가 꺼진 VM의 표도 노드가 지웠는데, 표 쓰기와 스펙 쓰기 사이에 노드가 지워 스펙 쓰기가
  revision 충돌로 끝나지 않았다(409 `busy`). HA VM일 때만 지우도록 고쳤다(6949e3a4).
- **섞인 판**: `ha-live-enable` 기능이 없는 노드가 있으면 켜진 VM의 HA 켜기는 409(옛 노드는 표를 모르고 리더도 옛 판일 수
  있다). `POST /vms/{key}/ha`는 기능 자체를 요구한다(`cluster_upgrading`). 업그레이드 시험이 확인.
- **권한**: `POST /vms/{key}/ha`는 `PUT /vms/{key}`와 같은 VM 객체 `vm.config`. 읽기 전용 사용자는 403(시험). 웹은
  `vm.config`가 없으면 스위치·여러 대 동작을 숨긴다. 요청 본문은 `enabled` 하나(`deny_unknown_fields`).
- **감사**: 경로 이름("VM … HA 켜기·끄기")과 세부 `vm ha {이름} on|off`. 편집 화면(PUT)도 `ha=on`/`ha=off`를 남긴다.
- **남은 위험(받아들임)**: HA를 끈 뒤 남은 표는 그 VM을 멈춘 채 다시 HA를 켜면 그대로 남고, VM이 노드에서 켜지기 전
  그 노드가 죽으면 리더가 복구하지 않는다(더 안전한 쪽). 노드가 VM을 다룰 때 지운다.
