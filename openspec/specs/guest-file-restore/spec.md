# guest-file-restore

> 기준 main `6f633c4b` (2026-12-24) · 도메인 protection · 계보 계획 69 · 안내서 `docs/guide/backup.md#vm으로-되돌려-쓰기`

## Purpose

백업에서 고른 파일과 디렉터리를 실행 중인 VM 안으로 되돌려 쓴다. 파일 복원 세션에서 읽은 내용을 Task가 QEMU 게스트 에이전트로 게스트의 대상 디렉터리에 쓴다. 백업의 파일 복원 권한과
대상 VM의 설정 권한을 함께 가진 사용자가 API·CLI·웹으로 쓴다.

## Requirements

### Requirement: 게스트로 되돌려 쓰려면 백업과 VM의 권한이 모두 든다

API는 `POST /file-restore/sessions/{id}/restore-to-vm`에서 세션의 권한에 더해 대상 VM의 `vm.config`를 요구하고, 게스트 에이전트가 파일 쓰기를 받는 실행 중인 VM일 때만 Task
`file-restore-to-guest`를 202로 만들어야 한다(SHALL).

#### Scenario: 파일만 꺼내는 역할

- **GIVEN** `hd`는 백업의 `backup.file_restore`가 있고 VM `web`을 읽을 수 있지만 `web`의 `vm.config`가 없다
- **WHEN** 자기 세션에서 `web`으로 되돌려 쓰기를 청한다
- **THEN** 403이다. `web`을 읽을 수도 없으면 404다

#### Scenario: 꺼진 VM

- **WHEN** 꺼진 VM으로 청하거나 그 VM의 `GET /vms/{key}/guest/restore-caps`를 부른다
- **THEN** 409 `vm_not_running`이다

#### Scenario: 파일 쓰기를 막은 에이전트

- **GIVEN** 게스트 에이전트가 `guest-file-*` 명령을 막았다
- **WHEN** 되돌려 쓰기를 청한다
- **THEN** 409 `guest_agent_restricted`이고 글에 `/etc/sysconfig/qemu-ga`가 있다. `restore-caps`는 `file_write: false`다

#### Scenario: 명령 실행을 막은 에이전트

- **GIVEN** 에이전트가 `guest-exec`를 막았다
- **WHEN** 디렉터리를 고르거나, 파일을 `overwrite`로 청한다
- **THEN** 차례로 400 `guest_mkdir_unavailable`, 400 `guest_overwrite_unavailable`이다. 있는 디렉터리 바로 아래로 파일 하나를 쓰는 것은 된다

#### Scenario: 고를 수 없는 수

- **WHEN** `paths`를 비우거나 1000개를 넘겨 청한다
- **THEN** 400 `invalid_path`이고 Task를 만들지 않는다

#### Scenario: 끝난 세션

- **WHEN** 끝난 세션으로 되돌려 쓰기를 부른다
- **THEN** 409 `session_closed`이고 Task를 만들지 않는다

#### Scenario: 답하지 않는 에이전트

- **GIVEN** VM이 켜져 있지만 에이전트 채널이 없거나 에이전트가 답하지 않는다
- **WHEN** 되돌려 쓰기를 부른다
- **THEN** 409 `guest_agent_unavailable`이고 Task를 만들지 않는다

#### Scenario: `..`이 든 경로

- **WHEN** `paths`에 `/etc/../x`를 적어 되돌려 쓰기를 부른다
- **THEN** 400 `invalid_request`이고 Task를 만들지 않는다

### Requirement: 게스트 안에 쓸 자리와 이름을 거른다

API는 대상 디렉터리가 그 OS의 절대 경로(Linux `/…`, Windows `C:\…`)가 아니거나 `.`·`..`이 들면 400 `invalid_target_dir`로 거절하고, Task는 그 OS가 쓸 수 없는 이름과 심볼릭 링크·특수
파일을 건너뛰어 결과에 적어야 한다(SHALL).

#### Scenario: 상대 경로

- **WHEN** `target_dir`로 `srv`나 `/srv/../etc`를 준다
- **THEN** 400 `invalid_target_dir`다

#### Scenario: Windows가 쓸 수 없는 이름

- **WHEN** 이름이 `CON`이거나 `:`이 들거나 점으로 끝나는 파일을 Windows 게스트로 되돌려 쓴다
- **THEN** 그 파일은 건너뛰고 결과에 이름과 까닭이 있다

#### Scenario: 심볼릭 링크

- **WHEN** 링크 `localtime`이 든 `/etc`를 되돌려 쓴다
- **THEN** 링크는 쓰지 않고 결과에 `etc/localtime (symbolic links are not restored)`가 있다

#### Scenario: 없는 대상 디렉터리

- **GIVEN** 게스트에 `/srv/restore`가 없고 에이전트가 `guest-exec`를 받는다
- **WHEN** `/etc`를 `/srv/restore`로 되돌려 쓴다
- **THEN** `/srv/restore`를 만들고 쓴다. 만들지 못하면 Task가 실패한다

#### Scenario: 건너뛴 디렉터리의 아래

- **WHEN** 고른 디렉터리 안의 디렉터리 하나를 게스트에 만들지 못한다
- **THEN** 그 디렉터리는 실패로, 그 아래의 항목은 `its directory was not restored`로 건너뛴 것으로 적는다

### Requirement: 있는 파일은 시킨 대로만 바꾼다

Task는 대상에 같은 이름이 있으면 `conflict`에 따라 새 이름으로 쓰거나(`keep`, 기본) 건너뛰거나(`skip`) 임시 파일에 다 쓴 뒤 바꾸고(`overwrite`), 있는지 알 수 없는 파일은 쓰지 않고
실패로 적어야 한다(SHALL).

#### Scenario: 새 이름으로 쓴다

- **GIVEN** 게스트에 `/srv/etc/hostname`이 있다
- **WHEN** `/etc`를 `/srv`로 `conflict` 없이 되돌려 쓴다
- **THEN** 있던 파일은 그대로이고 `hostname.restored-YYYYMMDD-HHMMSS` 꼴의 새 파일이 생긴다

#### Scenario: 덮어쓴다

- **WHEN** 같은 파일을 `overwrite`로 되돌려 쓴다
- **THEN** 백업의 내용으로 바뀌고 이름에 `.orbivisor-`가 든 임시 파일이 남지 않는다

#### Scenario: 읽을 수 없는 파일

- **GIVEN** 게스트의 `/srv/etc/hostname`을 에이전트가 읽기로 열 수 없다
- **WHEN** `overwrite`·`keep`·`skip`으로 되돌려 쓴다
- **THEN** 셋 다 Task가 실패하고 까닭에 `cannot tell whether it exists`가 있으며 그 파일은 그대로다

#### Scenario: 새 이름도 있다

- **GIVEN** 게스트에 `hostname`과 `hostname.restored-YYYYMMDD-HHMMSS`가 모두 있다
- **WHEN** `keep`으로 되돌려 쓴다
- **THEN** 끝에 `-2`부터 `-99`까지 차례로 붙여 처음 비는 이름으로 쓴다

### Requirement: 되돌려 쓰기는 한도 안에서 하고 결과를 글로 남긴다

Task는 `guest_max_files`나 `guest_max_bytes`를 넘으면 그 자리에서 멈춰 실패하고, 파일 하나라도 실패하면 나머지를 마친 뒤 실패하며, 쓴 것·건너뛴 것·실패한 것을 결과 글에 적어야
한다(SHALL).

#### Scenario: 모두 쓴다

- **WHEN** 파일 2개가 든 디렉터리를 되돌려 쓴다
- **THEN** Task가 성공하고 결과에 `restored 2 file(s)`와 `owners, modes and times were not restored`가 있다

#### Scenario: 게스트의 디스크가 가득 찬다

- **GIVEN** 에이전트가 `guest-exec`를 받는다
- **WHEN** 3 MiB 파일을 쓰다가 게스트가 `No space left on device`로 거절한다
- **THEN** Task가 실패하고 결과에 `1 item(s) could not be restored`와 그 까닭이 있으며 다 쓰지 못한 파일은 지워진다

#### Scenario: 파일이 너무 많다

- **GIVEN** `guest_max_files`가 10,000이다
- **WHEN** 그보다 많은 파일이 든 디렉터리를 되돌려 쓴다
- **THEN** 한도에서 멈추고 실패하며, 이미 쓴 파일은 게스트에 남는다

#### Scenario: 지우지 못한 파일

- **GIVEN** 에이전트가 `guest-exec`를 막았다
- **WHEN** 파일을 쓰다가 게스트가 거절한다
- **THEN** 다 쓰지 못한 파일이 게스트에 남고 결과에 `partly written files were left`와 그 이름이 있다

#### Scenario: 걸을 항목이 너무 많다

- **WHEN** 고른 것 아래의 항목이 건너뛴 것까지 더해 `download_max_entries`를 넘는다
- **THEN** 그 자리에서 멈추고 Task가 실패한다

### Requirement: 되돌려 쓰기는 VM의 다른 Task와 차례로 돌고 끊기면 이어 가지 않는다

노드는 Task `file-restore-to-guest`를 그 노드가 돌리는 같은 VM의 백업·복제·마이그레이션 Task와 한 번에 하나씩 받은 차례로 돌리고, orbivisord가 다시 뜨면 돌던 되돌려 쓰기를 이어 가지
않고 실패로 끝내야 한다(SHALL).

#### Scenario: 백업과 겹친다

- **GIVEN** VM `web`의 백업 Task가 `web`의 노드에서 돌고, 파일 복원 세션도 그 노드에 있다
- **WHEN** `web`으로 되돌려 쓰기를 청한다
- **THEN** 202이고 되돌려 쓰기 Task는 백업이 끝날 때까지 기다린다

#### Scenario: 도는 중에 orbivisord가 다시 뜬다

- **GIVEN** 되돌려 쓰기 Task가 `running`이고 파일 몇 개를 이미 썼다
- **WHEN** 그 노드의 orbivisord가 다시 뜬다
- **THEN** Task는 `failed`이고 오류는 `interrupted: orbivisord restarted while the task was running`이다. 쓴 파일은 게스트에 남고 결과에 무엇을 썼는지는 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 게스트로 되돌려 쓰려면 백업과 VM의 권한이 모두 든다 | `crates/orbivisor-api/src/file_restore.rs::restore_to_vm`, `crates/orbivisor-api/src/guest.rs::vm_restore_caps`, `crates/orbivisor-types/src/file_restore.rs::guest_restore_caps`, `crates/orbivisor-types/src/file_restore.rs::EntryPath` | `crates/orbivisor-api/tests/file_restore.rs::restoring_into_a_guest_checks_the_agent_and_the_request`, `crates/orbivisor-types/src/file_restore.rs::guest_caps_follow_the_enabled_commands` | 시험 (실기 미확인) |
| 게스트 안에 쓸 자리와 이름을 거른다 | `crates/orbivisor-types/src/file_restore.rs::GuestDir`, `crates/orbivisor-types/src/file_restore.rs::guest_path_ok`, `crates/orbivisor-api/src/tasks/file_restore.rs::Walker` | `crates/orbivisor-types/src/file_restore.rs::guest_path_rules`, `crates/orbivisor-types/src/file_restore.rs::guest_dirs_are_absolute_and_filtered`, `crates/orbivisor-api/tests/file_restore.rs::restoring_into_a_guest_checks_the_agent_and_the_request` | 시험 |
| 있는 파일은 시킨 대로만 바꾼다 | `crates/orbivisor-api/src/tasks/file_restore.rs::start_file`, `crates/orbivisor-api/src/tasks/file_restore.rs::finish`, `crates/orbivisor-types/src/file_restore.rs::guest_target_name`, `crates/orbivisor-types/src/file_restore.rs::guest_keep_names` | `crates/orbivisor-api/tests/file_restore.rs::files_are_restored_into_a_running_guest`, `crates/orbivisor-api/tests/file_restore.rs::files_whose_existence_is_unknown_are_not_overwritten`, `crates/orbivisor-types/src/file_restore.rs::guest_target_names` | 시험 |
| 되돌려 쓰기는 한도 안에서 하고 결과를 글로 남긴다 | `crates/orbivisor-api/src/tasks/file_restore.rs::to_guest`, `crates/orbivisor-api/src/tasks/file_restore.rs::GuestReport`, `crates/orbivisor-api/src/tasks/file_restore.rs::Walker` | — | 코드 |
| 되돌려 쓰기는 VM의 다른 Task와 차례로 돌고 끊기면 이어 가지 않는다 | `crates/orbivisor-api/src/tasks.rs::queue`, `crates/orbivisor-api/src/tasks.rs::start`, `crates/orbivisor-api/src/tasks/file_restore.rs::to_guest` | — | 코드 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-11-24-file-restore-design.md`(계획 69)는 §9~§13의 한도·끊김·되돌려 쓰기와 스테이지·리뷰 기록을 골라 읽었고(되돌려 쓰기는 §12), 안내서
  `docs/guide/backup.md`의 파일 단위 복원 절은 모두 읽었다. 계획 문서 `docs/superpowers/plans/2026-11-24-plan69-file-restore.md`는
  동작을 말하는 줄만 골라 읽었다. 이 스펙은 `file-restore`에서 나눴다.
- **문서와 코드의 차이**:
  - 설계 §12.2 7 — Task를 취소하면 쓰던 파일을 지운다 — 취소하는 API가 없고, Task가 버려질 때의 지킴이만 있다(안내서는 맞게 적었다).
    `crates/orbivisor-api/src/tasks/file_restore.rs::OpenFile`
  - `docs/guide/backup.md` 찾아보기와 내려받기, 오류 코드 — 걷기 한도를 넘으면 413 `file_restore_too_large`다 — 이 코드가 API의 답으로 나가는 길이 없다. 내려받기는 200인 채
    `stopped:`로 맺고, 되돌려 쓰기는 Task가 실패한다. `crates/orbivisor-api/src/file_restore.rs::pump_archive`, `crates/orbivisor-api/src/file_restore.rs::helper_error`
  - `docs/guide/backup.md` VM으로 되돌려 쓰기 — 한도를 넘어 멈추면 이미 쓴 파일이 결과에 목록으로 남는다 — 결과에는 쓴 파일의 수와 바이트만 있고, 이름은 새 이름으로 쓴 것·건너뛴 것·실패한 것·남은
    것만 10개까지 적는다. `crates/orbivisor-api/src/tasks/file_restore.rs::GuestReport`
- **실기 미확인**: `docs/guide/backup.md` RHEL·Rocky 게스트 에이전트 설정 절은 실제 RHEL 게스트로 시험하지 않았고 막힘은 가짜 에이전트로 보았다고 적었다. "게스트로 되돌려 쓰려면 백업과 VM의 권한이 모두
  든다" 가운데 에이전트가 명령을 막은 시나리오에만 해당한다. 같은 문서의 VM으로 되돌려 쓰기 절은 Windows 게스트를 손으로 확인하는 차례만 두었다(확인했는지는 적지 않아 표시를 붙이지 않았다).
- **시험이 없는 시나리오**(코드로만 확인): 끝난 세션, 답하지 않는 에이전트, `..`이 든 경로, 없는 대상 디렉터리 만들기, `-2`~`-99` 이름을 게스트에서 고르기(이름 규칙은 시험이 있다), 되돌려 쓰기의 줄과 끊김, Windows 게스트의 건너뛴 이름이 결과에 적히는 것,
  `guest_max_files`·`guest_max_bytes`에서 멈추기.
- **다루지 않는 것**:
  - 되돌려 쓰기가 섞여 `file-restore`에 둔 요구사항 — "모든 노드가 파일 복원을 알 때만 받는다"(기능 `file-restore`를 모르는 노드가 있을 때의 `restore-caps`), "쓰지 않는 세션과 오래된 세션은 스스로
    닫힌다"(되돌려 쓰기도 세션을 쓴 것으로 친다), "파일을 꺼낸 일을 감사에 남긴다"(되돌려 쓰기의 감사), "CLI는 백업 이름만으로 세션을 다룬다"(`backup files restore`와 `--wait`·`--conflict`),
    "웹은 할 수 있을 때만 찾아보기를 연다"(`/backups/:id/files`의 "VM으로 복원"), "노드마다 파일 복원의 한도를 정한다"(`guest_max_bytes`·`guest_max_files`의 기본값)
  - 세션(Task `file-restore-session`)을 여닫는 것과 볼 수 있는 사용자, 세션 요청마다 `backup.file_restore`를 다시 보는 것, 도우미 VM의 격리, 볼륨과 경로, 내려받기 — `file-restore`
  - Task의 줄 규칙·시간 제한·조회 권한(세션 Task는 백업, 되돌려 쓰기 Task는 VM을 따른다) — `tasks`
  - 게스트 에이전트 켜기와 정보 — `guest-agent`, NIC 주소를 게스트에 다시 올리기 — `live-nic-ip`
- **남은 의문**:
  - 결함 의심: 세션 노드와 VM의 노드가 다르면 되돌려 쓰는 동안의 마이그레이션이 막히지 않는다. 지금 동작 — Task의 줄은 노드마다 따로이고 마이그레이션의 검사는 되돌려 쓰기 Task를 보지 않는다. 되돌려 쓰기는 시작할 때의 VM
    노드로 계속 보내므로 옮긴 뒤의 쓰기가 실패하고, 쓰던 파일이 남을 수 있다. 의심하는 까닭 — 같은 노드면 줄이 막는 일이다. 앵커 — `crates/orbivisor-api/src/tasks.rs::queue`,
    `crates/orbivisor-api/src/vms.rs::check_migration`, `crates/orbivisor-api/src/tasks/file_restore.rs::to_guest`. 확신 중간. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 되돌려 쓰다가 게스트 에이전트나 VM의 노드가 답하지 않으면 다 쓰지 못한 파일이나 임시 파일이 남을 수 있고 결과 글에 그 이름이 없다. 지금 동작 — 쓰기·닫기에서 끊기면 뒤에서 지우기를 한 번 해 볼 뿐
    결과에 적지 않고, `overwrite`의 마지막 바꾸기에서 끊기면 이미 다 쓴 것으로 표시해 지우기도 하지 않는다. 의심하는 까닭 — 에이전트가 거절한 때는 지우거나 결과에 적는다. 앵커 —
    `crates/orbivisor-api/src/tasks/file_restore.rs::finish`, `crates/orbivisor-api/src/tasks/file_restore.rs::OpenFile`. 확신 중간. 코드로만 확인, 재현하지 않음.
  - 의문: 되돌려 쓰기 Task는 받은 뒤에 권한을 다시 보지 않는다. 도는 동안 요청한 사람의 `backup.file_restore`나 `vm.config`를 빼도 끝까지 쓴다. 의도인지 정하지 못했다. 앵커 —
    `crates/orbivisor-api/src/tasks/file_restore.rs::to_guest`. 코드로만 확인.
  - 의문: 되돌려 쓰기는 게스트의 대상 디렉터리 아래에 이미 있는 심볼릭 링크를 따라 쓴다. 설계와 안내서에 말이 없다. 앵커 — `crates/orbivisor-api/src/tasks/file_restore.rs::start_file`. 코드로만 확인.
