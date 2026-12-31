# guest-agent-update

> 기준 main `439f0bb0` (2026-12-31) · 도메인 compute · 계보 계획 96, 140, 199 · 안내서 `docs/guide/guest-tools.md#에이전트-업데이트`

## Purpose

에이전트 업데이트는 VM에 깔린 Orbivisor 에이전트를 새 판으로 바꾸는 일을 맡는다. 켜진 Linux VM의 Orbivisor 에이전트는 다시 켜지 않고 노드의
도구 ISO 판으로 바꿀 수 있다. VM 운영자가 API·CLI·웹으로 쓴다.

## Requirements

### Requirement: 에이전트 업데이트는 모든 노드가 기능을 알릴 때만 받는다

API는 `guest-agent-update`를 알리지 않은 노드가 있으면 에이전트 업데이트를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 에이전트 업데이트를 모르는 노드가 있다

- **GIVEN** `guest-agent-update`를 알리지 않은 노드가 있다
- **WHEN** 없는 VM `no-such-vm`으로 `POST /vms/{key}/guest/tools/update`를 부른다
- **THEN** VM을 찾기 전에 409 `cluster_upgrading`이다

### Requirement: 할 수 없는 업데이트는 Task 없이 까닭으로 거절한다

API는 `POST /vms/{key}/guest/tools/update`를 받으면 VM이 도는 노드에 업데이트할 수 있는지 먼저 묻고, 할 수 없으면 Task를 만들지 않고 까닭의 코드로
거절해야 한다(SHALL).

#### Scenario: 게스트 패치와 에이전트 교체의 충돌

- **WHEN** VM의 개별 OS 패치 확인 또는 설치 작업이 진행 중에 에이전트 교체를 요청한다
- **THEN** `vm_busy`로 거절한다

#### Scenario: 꺼진 VM

- **WHEN** 꺼진 VM에 부른다
- **THEN** 409 `vm_not_running`이다

#### Scenario: 도구 ISO가 없거나 서명이 없다

- **WHEN** VM이 도는 노드에 도구 ISO가 없거나, ISO에 `SHA256SUMS.sig`가 없다
- **THEN** 앞의 것은 409 `guest_tools_missing`, 뒤의 것은 409 `guest_tools_unsigned`다

#### Scenario: 스스로 바꾸지 못하는 에이전트

- **WHEN** 답한 에이전트가 qemu-ga이거나, 릴리스 키 없이 빌드됐거나, 정책이 `orbivisor-update`를 막거나, Linux가 아니다
- **THEN** 409 `agent_update_unsupported`다
- **AND** 문구는 qemu-ga면 게스트의 꾸러미 관리자를, 아니면 다시 깔기와 다시 시작을 권한다

#### Scenario: 에이전트나 노드가 답하지 않는다

- **WHEN** VM에 에이전트 채널이 없거나 에이전트가 답하지 않는다
- **THEN** 409 `guest_agent_unavailable`이다
- **AND** VM이 다른 노드에서 돌고 그 노드가 오프라인이거나 60초 안에 답하지 않으면 503 `node_unreachable`이다

### Requirement: 업데이트 Task는 옛 판과 새 판을 남긴다

API는 할 수 있는 업데이트면 Task `vm-guest-agent-update`를 만들어 202로 답하고, Task는 끝나면 옛 판과 새 판을 결과 문구로 남기고 설치 상태가
있으면 `guest_tools.version`을 새 판으로 고쳐야 한다(SHALL).

#### Scenario: 0.1.0에서 0.1.1로 바꾼다

- **GIVEN** 켜진 VM `web`의 `guest_tools.version`이 `0.1.0`이다
- **WHEN** 업데이트를 부르고 Task가 끝난다
- **THEN** Task는 `succeeded`이고 `status.error`는 `guest agent 0.1.0 → 0.1.1`, `guest_tools.version`은 `0.1.1`이다
- **AND** 감사 로그의 설명은 `vm guest tools update web 0.1.0 → 0.1.1`이다

#### Scenario: 옛 판을 모른다

- **WHEN** 노드가 그 VM의 에이전트 판을 아직 모은 적이 없다
- **THEN** 문구의 옛 판 자리는 `?`다

#### Scenario: 도중에 orbivisord가 다시 시작한다

- **WHEN** Task를 맡은 노드의 orbivisord가 Task가 도는 사이 다시 시작한다
- **THEN** 이어 가지 않고 Task가 실패로 끝난다

#### Scenario: 판이 같거나 더 옛것이다

- **GIVEN** 에이전트는 `0.1.1`이고 노드의 도구 ISO는 `0.1.1`이거나 `0.1.0`이다
- **WHEN** 업데이트를 부른다
- **THEN** 판을 견주지 않고 202로 받아 ISO의 바이너리로 바꾼다

#### Scenario: 줄에서 기다리는 사이 VM이 움직였다

- **GIVEN** 업데이트 Task가 같은 VM의 다른 Task 뒤에서 기다린다
- **WHEN** Task가 돌 때 VM이 다른 노드에서 돌거나 꺼져 있다
- **THEN** 앞의 것이면 지금 도는 노드로 보내고, 뒤의 것이면 `is not running`이 든 까닭으로 실패한다

### Requirement: 노드는 체크섬이 맞는 바이너리만 게스트로 보낸다

VM이 도는 노드는 자기 도구 ISO에서 VM의 아키텍처에 맞는 `linux/orbivisor-agent.<arch>`를 읽어 `SHA256SUMS`와 체크섬이 맞고 64 MiB를 넘지 않을 때만
게스트로 보내야 한다(SHALL).

#### Scenario: 맞는 바이너리

- **WHEN** x86_64 VM의 업데이트 배치를 읽는다
- **THEN** `VERSION`, `SHA256SUMS`, `SHA256SUMS.sig`, `linux/orbivisor-agent.x86_64` 네 파일이다

#### Scenario: 바뀐 바이너리

- **WHEN** ISO 안의 바이너리가 `SHA256SUMS`와 다르다
- **THEN** 게스트에 쓰지 않고, 202로 받은 Task가 `checksum mismatch for linux/orbivisor-agent.x86_64`가 든 까닭으로 실패한다
- **AND** 미리 묻기는 바이너리를 읽지 않아 이것을 알리지 않는다

### Requirement: 업데이트에 쓴 파일은 끝나면 지운다

VM이 도는 노드는 업데이트 파일을 게스트의 고정 디렉터리 `/var/lib/orbivisor-agent/update`에만 쓰고, 성공하든 실패하든 쓴 파일을 지워야 한다(SHALL).

#### Scenario: 성공한다

- **WHEN** 파일을 쓰고 에이전트에 `orbivisor-update`를 시킨다
- **THEN** 새 Orbivisor 에이전트가 답하기를 기다린 뒤 파일을 지우고, 열어 둔 파일이 남지 않는다(빈 폴더는 남는다)

#### Scenario: 게스트가 쓰기를 거절한다

- **WHEN** 파일을 쓰다가 게스트의 디스크가 찬다
- **THEN** `orbivisor-update`를 부르지 않고 이미 쓴 파일을 지운 뒤 실패한다

#### Scenario: 새 에이전트가 답하지 않는다

- **WHEN** 바꾼 뒤 120초 안에 Orbivisor 에이전트가 답하지 않는다
- **THEN** 파일을 지우고 `the updated agent did not answer within 120 s`로 실패한다

#### Scenario: 미리 묻기

- **WHEN** Task를 만들기 전에 할 수 있는지 묻는다
- **THEN** 게스트에 아무 파일도 쓰지 않는다

#### Scenario: 게스트 정책이 폴더를 막는다

- **GIVEN** 게스트의 `policy.toml`에서 `allow_exec`에 `/bin/mkdir`이 없거나, 비어 있지 않은 `allow_file_paths`에 업데이트 폴더가 없다
- **WHEN** 업데이트를 부른다
- **THEN** 미리 묻기는 지나 202로 받고, Task가 `the agent policy does not allow`가 든 까닭으로 실패하며 에이전트는 그대로다

### Requirement: 에이전트는 서명을 확인한 뒤에만 자기를 바꾼다

게스트의 Orbivisor 에이전트는 빌드 때 넣은 릴리스 공개 키로 `SHA256SUMS`의 Ed25519 서명을 확인하고 새 바이너리의 체크섬이 그 목록과 맞을 때만 자기
바이너리를 바꿔야 한다(SHALL).

#### Scenario: 서명이 맞지 않는다

- **WHEN** 다른 키로 서명했거나 서명한 뒤 `SHA256SUMS`가 바뀌었다
- **THEN** `SHA256SUMS.sig does not match SHA256SUMS`로 거절한다

#### Scenario: 바이너리가 목록과 다르다

- **WHEN** 서명은 맞지만 바이너리가 바뀌었다
- **THEN** `checksum mismatch`로 거절한다

#### Scenario: 키 없이 빌드했다

- **WHEN** 릴리스 공개 키를 넣지 않고 빌드한 Linux 에이전트에 업데이트를 시킨다
- **THEN** `this agent has no release key built in`으로 거절한다

#### Scenario: 확인을 지났다

- **WHEN** 서명과 체크섬이 모두 맞다
- **THEN** 같은 디렉터리의 임시 파일에 쓴 뒤 이름을 바꾸고, 답을 보낸 다음 같은 인자로 다시 시작한다

### Requirement: 에이전트 업데이트는 VM 설정 권한이 있어야 한다

API는 `POST /vms/{key}/guest/tools/update`에 그 VM의 `vm.config`를 요구해야 한다(SHALL).

#### Scenario: 읽기만 할 수 있는 사용자

- **WHEN** `viewer` 역할의 사용자가 켜진 VM의 업데이트를 부른다
- **THEN** 403이고 게스트에 묻지도 않는다

### Requirement: CLI의 에이전트 업데이트는 끝날 때까지 기다려 결과를 보인다

CLI는 `vm guest update`를 받으면 Task가 끝날 때까지 기다려 옛 판과 새 판이 든 결과 문구를 보여야 한다(SHALL).

#### Scenario: 성공한다

- **WHEN** `vm guest update web`이 성공한다
- **THEN** `vm web: guest agent 0.1.0 → 0.1.1`을 출력한다

### Requirement: 웹 게스트 탭은 새 에이전트 판을 알리고 확인을 받아 업데이트한다

웹의 게스트 탭은 VM이 도는 노드의 도구 ISO가 답한 Orbivisor 에이전트보다 새 판이면 새 판이 있다고 알리고, 업데이트는 쓰기 권한이 있는 사용자가
확인 창에서 승인한 뒤에만 불러야 한다(SHALL).

#### Scenario: 새 판이 있다

- **GIVEN** 에이전트는 `1.2.0`, 노드의 도구 ISO는 `1.3.0`이다
- **WHEN** 업데이트 단추를 누르고 확인 창에서 승인한다
- **THEN** 확인 창에 `1.2.0 → 1.3.0`이 보이고, 승인한 뒤에만 업데이트를 부른다

#### Scenario: 읽기만 할 수 있는 사용자

- **WHEN** `viewer`가 같은 탭을 연다
- **THEN** 판은 보이고 업데이트 단추는 없다

#### Scenario: qemu-ga를 쓰는 VM

- **WHEN** 답한 에이전트가 qemu-ga다
- **THEN** 에이전트 업데이트 줄이 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 에이전트 업데이트는 모든 노드가 기능을 알릴 때만 받는다 | `crates/orbivisor-api/src/guest.rs::update_guest_tools` `crates/orbivisor-types/src/node.rs::GUEST_AGENT_UPDATE` | `crates/orbivisor-api/tests/guest_tools_api.rs::agent_update_runs_as_a_task_and_records_the_versions` | 시험 |
| 할 수 없는 업데이트는 Task 없이 까닭으로 거절한다 | `crates/orbivisor-api/src/guest.rs::update_guest_tools` `crates/orbivisor-api/src/guest.rs::agent_error` `crates/orbivisord/src/guest.rs::probe_update` `crates/orbivisor-types/src/guest_tools.rs::AgentUpdateRefusal` `crates/orbivisor-api/src/snapshots.rs::check_no_snapshot_task` | `crates/orbivisor-api/tests/guest_tools_api.rs::agent_update_runs_as_a_task_and_records_the_versions` `crates/orbivisord/src/guest.rs::agent_update_refuses_without_a_signed_iso_or_a_capable_agent` | 시험 |
| 업데이트 Task는 옛 판과 새 판을 남긴다 | `crates/orbivisor-api/src/guest.rs::run_agent_update` `crates/orbivisor-types/src/task.rs::VmGuestAgentUpdate` | `crates/orbivisor-api/tests/guest_tools_api.rs::agent_update_runs_as_a_task_and_records_the_versions` | 시험 |
| 노드는 체크섬이 맞는 바이너리만 게스트로 보낸다 | `crates/orbivisord/src/guest.rs::read_tools_update` `crates/orbivisor-types/src/guest_tools.rs::MAX_AGENT_BINARY_BYTES` | `crates/orbivisord/src/guest.rs::reading_the_tools_iso_checks_the_binary_against_sha256sums` | 시험 |
| 업데이트에 쓴 파일은 끝나면 지운다 | `crates/orbivisord/src/guest.rs::update_agent` `crates/orbivisord/src/guest.rs::remove_files` `crates/orbivisord/src/guest.rs::wait_agent_back` | `crates/orbivisord/src/guest.rs::agent_update_writes_the_signed_set_and_waits_for_the_new_agent` `crates/orbivisord/src/guest.rs::agent_update_cleans_up_when_the_guest_refuses_a_write` | 시험 |
| 에이전트는 서명을 확인한 뒤에만 자기를 바꾼다 | `crates/orbivisor-agent/src/sign.rs::check_update` `crates/orbivisor-agent/src/agent.rs::update` `crates/orbivisor-agent/src/agent.rs::replace_binary` `crates/orbivisor-agent/src/agent.rs::serve` | `crates/orbivisor-agent/src/sign.rs::a_signed_cd_is_accepted` `crates/orbivisor-agent/src/sign.rs::a_wrong_key_a_changed_list_or_a_changed_binary_is_refused` | 시험 |
| 에이전트 업데이트는 VM 설정 권한이 있어야 한다 | `crates/orbivisor-api/src/authz_routes.rs` | `crates/orbivisor-api/tests/guest_tools_api.rs::agent_update_runs_as_a_task_and_records_the_versions` | 시험 |
| CLI의 에이전트 업데이트는 끝날 때까지 기다려 결과를 보인다 | `crates/orbivisorctl/src/firmware.rs::guest` | — | 코드 |
| 웹 게스트 탭은 새 에이전트 판을 알리고 확인을 받아 업데이트한다 | `web/src/vms/VmGuest.tsx::AgentUpdate` | `web/src/vms/VmGuest.test.tsx` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 게스트 패치와 에이전트 교체의 충돌 조건을 반영했다. 해당 경계는 코드 대조다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-10-guest-tools-design.md`와 계획 96이 자동 설치, 도구 ISO, 설치 스크립트, Orbivisor 에이전트를 만들었다.
  - 계획 140이 켜진 VM의 에이전트 업데이트와 설치 스크립트의 바이너리 바꾸기를 더했다.
- **문서와 코드의 차이**:
  - 설계 §7의 `update` — 실행 중인 VM에 CD를 넣고 `orbivisor-update`를 부른다 — CD를 넣지 않고 게스트 파일 명령으로 고정 디렉터리에 쓴다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 할 수 없는 업데이트는 Task 없이 까닭으로 거절한다: "에이전트나 노드가 답하지 않는다", 권하는 문구, 정책이 막거나 Linux가 아닌 에이전트.
  - 업데이트 Task는 옛 판과 새 판을 남긴다: "옛 판을 모른다", "도중에 orbivisord가 다시 시작한다", "판이 같거나 더 옛것이다",
    "줄에서 기다리는 사이 VM이 움직였다".
  - 노드는 체크섬이 맞는 바이너리만 게스트로 보낸다: 64 MiB 상한, Task의 실패로 끝나는 것(시험은 읽는 함수의 오류만 본다).
  - 업데이트에 쓴 파일은 끝나면 지운다: "새 에이전트가 답하지 않는다", "게스트 정책이 폴더를 막는다", 빈 폴더가 남는 것.
  - 에이전트는 서명을 확인한 뒤에만 자기를 바꾼다: 답을 보낸 다음 다시 시작하는 것. 키 없는 빌드의 시험은 문구가 `unsupported`여도 통과한다.
  - 웹 게스트 탭은 새 에이전트 판을 알리고 확인을 받아 업데이트한다: 승인하기 전에는 부르지 않는 것(시험은 승인한 뒤 한 번 불렸는지만 본다).
- **다루지 않는 것**:
  - 에이전트를 까는 것(자동 설치와 설치 상태, 다시 깔기, 설치 스크립트가 깔린 바이너리를 바꾸는 것), 도구 ISO를 고르고 보이고 만들고 서명하는 것 — `guest-tools`
  - 게스트 정보와 지표, 두 에이전트 포트 가운데 쓸 것을 고르는 규칙, 정책 파일의 뜻 — `guest-agent`
  - Task의 줄·취소·재시작·읽기 권한 — `tasks`
  - 같은 서명 키를 쓰는 취약점 권고 — `security-advisories`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 옛 판을 "새 버전 있음"이라고 알린다. 지금 동작 — 웹은 판이 다른지만 보므로 노드의 도구 ISO가 에이전트보다 옛것이어도 새 판이라고 하고,
    누르면 옛 판으로 내려간다. 의심하는 까닭 — 판이 섞인 클러스터에서 옛 노드로 옮긴 VM이 그렇다. 다만 안내서도 "다르면" 알린다고 적는다. 앵커 —
    `web/src/vms/VmGuest.tsx::AgentUpdate`.
  - 결함 의심: Windows와 FreeBSD 게스트에 듣지 않는 방법을 권한다. 지금 동작 — 409 `agent_update_unsupported`의 문구가 다시 깔기와 다시 시작을
    권하지만, 두 설치 스크립트는 이미 깔린 Orbivisor 에이전트를 바꾸지 않고 Windows는 다시 깔기 표도 쓰지 않는다. 의심하는 까닭 — 권하는 대로 해도
    판이 바뀌지 않는다. 앵커 — `crates/orbivisor-api/src/guest.rs::agent_error`, `packaging/guest-tools/windows/install.ps1`.
  - 대장 `Q-287`(`guest-agent`와 같은 뿌리): 라이브로 옮기는 중(`migrating`)인 VM의 업데이트도 409 `vm_not_running`이다. 앵커 —
    `crates/orbivisor-api/src/guest.rs::running_node`.
  - 대장 `Q-289`(`guest-agent`와 같은 뿌리): 도구 ISO를 읽지 못한 오류가 에이전트 오류로 보인다. 이 스펙에서 나는 꼴은 둘이다. ISO를 열지 못하거나 `SHA256SUMS`·`VERSION`을 읽지 못하거나 목록에 그 아키텍처의 줄이 없으면 업데이트가 409 `guest_agent_unavailable`이고 문구는
    `the guest agent of VM … did not answer:`로 시작한다(에이전트에는 묻지도 않았다). 목록에는 있는데 바이너리가 없거나 깨졌거나 64 MiB를 넘으면
    202로 받은 뒤 Task가 실패한다. 앵커 — `crates/orbivisord/src/guest.rs::read_tools_update`, `crates/orbivisor-api/src/guest.rs::agent_error`.
  - 대장 `Q-17`·`Q-170`: Task 주인 표에 `vm-guest-agent-update`가 없어 루트의 `cluster.read`로 본다. `vm.config`만 가진 사용자는 업데이트를 시작해도 그
    Task를 읽지 못한다(`crates/orbivisor-api/src/authz/owners.rs::task`).
  - 배포하는 도구 ISO가 서명되는지 저장소에서 찾지 못했다. CI 설정에 `ORBIVISOR_TOOLS_KEY`도 `ORBIVISOR_TOOLS_PUBKEY`도 없어, CI가 만든 ISO를 그대로 쓰면
    업데이트는 늘 409 `guest_tools_unsigned`다(`.github/workflows/ci.yml`, `packaging/guest-tools/build.sh`).
