# guest-patches

> 기준 main `439f0bb0` (2026-12-31) · 도메인 compute · 계보 계획 199 · 안내서 `docs/guide/patching.md#os-보안-패치호스트와-게스트-계획-199-기능-os-patching`

## Purpose

VM 관리자는 실행 중인 게스트의 OS 보안 공지를 읽고, 여러 VM의 설치 순서와 동시 실행 수를 정한다.
VM이 도는 노드는 게스트 에이전트에 확인과 설치를 맡기고 실패한 작업의 복구에 쓸 스냅샷을 남긴다.

## Requirements

### Requirement: 지난 확인의 상세는 요약과 시각이 맞을 때만 보충한다

API는 VM 읽기 권한으로 `GET /vms/{key}/os-patches`를 받으면 VM 상태의 요약과 현재 노드에서 같은 시각에 기록한 공지 목록을 돌려줘야 한다(SHALL).

#### Scenario: 요약과 상세를 따로 저장한다

- **WHEN** 게스트의 확인에 성공해 공지가 남았다
- **THEN** VM의 `status.os_patches`는 수를 보존하고 목록을 비워 `truncated=true`로 쓴다. 노드의 `{vm}.json`에 상세와 이름을 보관하고 viewer의 상세 요청에는 200으로 목록도 준다

#### Scenario: 이동 직후

- **WHEN** 현재 노드에 상세가 없거나 `checked_at`이 다르다
- **THEN** 목록은 비고 `truncated=true`인 요약을 준다. VM에 보고 자체가 없으면 `checked_at=null`이다

### Requirement: 수동 확인과 설치 권한은 별도로 검사한다

API는 `POST /vms/{key}/os-patches/check`에는 대상의 `vm.config`, `POST /os-patches/vms`에는 각 VM의 `vm.config`와 `vm.power` 및 스냅샷을 만들 때 `vm.snapshot`을 요구해야 한다(SHALL).

#### Scenario: 조회만 가능하다

- **WHEN** viewer가 확인이나 설치를 요청한다
- **THEN** 403 `forbidden`이다. 권한이 있어도 모든 노드가 `os-patching`을 지원하지 않으면 409 `cluster_upgrading`이다

#### Scenario: 확인을 요청한다

- **WHEN** 사용 가능한 `web`에 빈 객체로 확인을 요청한다
- **THEN** 202 `vm-os-patch-check`이고 VM id가 대상, 현재 실행 노드가 담당이다. 감사 설명은 `vm os-patches check web`이다

### Requirement: 게스트 작업은 실행 중이고 채널이 있는 VM에서만 받는다

API는 컨테이너를 제외하고 원하는 전원과 실제 단계가 모두 `running`이며 배정 노드와 에이전트 채널이 있는 VM에만 수동 확인·설치 Task를 만들어야 한다(SHALL).

#### Scenario: 꺼진 VM과 지원하지 않는 대상

- **WHEN** 꺼진 VM을 확인하거나 설치한다
- **THEN** 409 `vm_not_running`이다. 컨테이너는 409 `container_vm`, `guest_agent`와 `ha.guest_watch`가 모두 없으면 409 `guest_agent_unavailable`이다
- **AND** 이중화가 켜졌거나 작업 중이거나 보조 노드·보유 디스크가 남아 있으면 두 Task 모두 409 `ft_active`다

### Requirement: 패치와 충돌하는 VM 작업을 막는다

API는 확인·설치 Task와 충돌하는 작업을 거절하되 패치 중에도 강제 정지는 허용해야 한다(SHALL).

#### Scenario: 설치 도중 전원 조작

- **WHEN** 설치가 끝나기 전에 다른 설치, 수동 확인, 정지, 재시작을 요청한다
- **THEN** 409 `vm_busy`다. `stop?mode=force`는 202로 받아 게스트가 멈추면 진행하던 설치가 실패한다

#### Scenario: 다른 작업이 진행 중이다

- **WHEN** 백업·스냅샷·핫플러그·게스트 에이전트 업데이트가 끝나기 전에 수동 확인을 요청한다
- **THEN** 409 `vm_busy`다. 라이브 복원 중이면 409 `vm_restoring`이다. 실행기에서는 수동 확인과 개별 설치를 VM별로 줄 세운다

### Requirement: 설치할 대수와 선택값을 먼저 제한한다

API는 입력 VM 1~500개와 `parallel` 1~10, `snapshot_days` 0~30만 허용하고 이름과 id로 찾은 같은 VM은 첫 위치에 한 번만 남겨야 한다(SHALL).

#### Scenario: 여러 대의 기본값

- **WHEN** `{"vms":["a","b","c","a"]}`를 보낸다
- **THEN** 중복을 뺀 `a`, `b`, `c` 순서이며 보안 전용 `security`, 게스트 자체 저장소, 재부팅 안 함, 스냅샷 7일, 동시 한 대가 기본이다. 감사 설명은 `vm os-patches install a, b, c`다

#### Scenario: 경계를 넘는다

- **WHEN** 빈 VM 배열이나 `parallel=0`, `snapshot_days=31`을 보낸다
- **THEN** 400 `invalid_request`다. VM 수의 상한은 중복을 제거하기 전에 적용한다

### Requirement: 스냅샷을 만들 수 없는 대상은 설치 전에 거른다

API는 보관 일수가 양수이면 모든 대상에서 메모리 없는 스냅샷 생성 가능 여부를 설치 Task를 만들기 전에 검사해야 한다(SHALL).

#### Scenario: 두 번째 대상에 공유 디스크가 있다

- **WHEN** 두 대를 기본값으로 설치 요청한다
- **THEN** 409 `shared_disk`이며 첫 VM도 시작하지 않는다. 다른 노드에 복제하는 VM은 409 `snapshot_unsupported`다. `snapshot_days=0`이면 이 스냅샷 검사를 생략한다

### Requirement: 게스트용 원본은 요청한 사용자가 볼 수 있어야 한다

API는 `source`를 지정하면 이름 또는 id로 찾은 ISO 볼륨의 소유 대상에 `system.read`가 있는지 확인하고 볼 수 없으면 404로 처리해야 한다(SHALL).

#### Scenario: 원본을 지정한다

- **WHEN** 사용자가 접근할 수 없는 볼륨 id를 보낸다
- **THEN** 404 응답에 숨겨진 이름을 싣지 않는다. 볼 수 있어도 ISO가 아니면 400이다. 준비 상태 `ready`는 Task가 실제 파일을 얻을 때 검사한다

### Requirement: 패치 파일은 일시적인 읽기 전용 디스크다

노드는 선택한 ISO를 VM 스펙 변경 없이 200번 슬롯에 읽기 전용으로 붙이고 확인이나 설치가 끝나면 분리를 시도해야 한다(SHALL).

#### Scenario: ISO 확인에 성공하거나 실패한다

- **WHEN** `patch.iso`로 확인한다
- **THEN** 남은 디스크 제거, 추가, 제거 순서로 드라이버를 부르고 `disk=true`를 보낸다. 다른 OS용 파일이라 실패해도 분리를 시도한다
- **AND** SCSI 컨트롤러가 있으면 SCSI, 없으면 여유 포트에 virtio-blk를 쓰고 일련번호는 `orbivisor-patch`다. 배치 정보나 필요한 포트가 없으면 연결을 거절한다

#### Scenario: 실행 중인 설치

- **WHEN** 에이전트가 아직 작업 중이라고 답한다
- **THEN** 분리를 미룬다. 분리를 시도해 게스트가 놓지 않으면 기본 30초씩 세 번까지 요청한다

### Requirement: 게스트는 패치 디스크를 구별한 뒤 마운트한다

게스트 에이전트는 일련번호로 찾은 실제 장치가 하나이면 읽기 전용으로 마운트하고 OS가 맞는 파일의 저장소만 써야 한다(SHALL).

#### Scenario: 장치가 모호하다

- **WHEN** `orbivisor-patch`로 끝나는 이름들이 서로 다른 두 장치를 가리킨다
- **THEN** `more than one disk` 오류다. 같은 장치로 향하는 이름은 한 번만 세고 장치가 없으면 200밀리초 간격으로 20초까지 기다린다

#### Scenario: 일치하는 장치

- **WHEN** Debian에서 디스크로 보안 업데이트를 설치한다
- **THEN** `iso9660`을 `ro,nosuid,nodev,noexec`로 마운트해 보안 후보만 지정한다. 다른 OS의 디스크면 설치하지 않고 마운트 해제를 시도한다

### Requirement: 게스트 에이전트는 패치 작업을 한 번에 하나만 실행한다

게스트 에이전트는 정책이 허용한 `orbivisor-patch-check`와 `orbivisor-patch-apply`의 인자를 확인한 뒤 배경에서 한 작업만 실행해야 한다(SHALL).

#### Scenario: 잘못된 요청과 중복

- **WHEN** `disk` 불리언을 빼거나 설치 `scope`에 `security`·`all` 외 값을 준다
- **THEN** 매개변수 오류다. dnf와 apt가 모두 없으면 거절한다. 앞 작업 중에는 `another patch operation is running`이며 실패가 끝나면 새 요청을 받는다

#### Scenario: 설치 실행

- **WHEN** `systemd-run`이 있는 게스트에서 dnf로 설치한다
- **THEN** `--scope --unit=orbivisor-patch`를 사용해 서비스 밖에서 실행하고 출력을 파일에 기록한다. 도구가 없으면 설치 명령을 직접 실행한다

### Requirement: 작업 결과는 상태와 조각으로 받는다

노드는 `orbivisor-patch-status`로 상태를 읽고 패키지 관리자에 해당하는 결과만 조각으로 받아 보고를 만들어야 한다(SHALL).

#### Scenario: dnf 결과 읽기

- **WHEN** 작업이 끝나고 관리자가 dnf다
- **THEN** `list`, `info`, `upgrades`, `names`를 받는다. apt는 `simulated`, `names`다. 상태의 글은 정리해 마지막 600자까지 읽고 알 수 없는 관리자·작업·잘못된 OS 값은 버린다
- **AND** `section`과 바이트 `offset`으로 요청하면 최대 512 KiB의 base64 변환 전 자료와 전체 크기를 준다. 없는 항목이나 끝을 넘는 위치는 거절한다. 노드는 항목별 8 MiB 도달 시 수집을 끝내고 최대 64조각을 요청한다

### Requirement: 응답을 기다릴 때 작업별 한도를 적용한다

노드는 에이전트의 작업 상태를 기본 3초마다 확인하고 확인과 설치에 서로 다른 대기 한도를 적용해야 한다(SHALL).

#### Scenario: 설치 중 응답이 잠시 끊겼다

- **WHEN** 에이전트가 대답을 멈춘 뒤 300초 안에 다시 실행 중으로 답한다
- **THEN** 계속 기다린다. 설치 완료 대기 한도는 4시간이고 확인은 결과 수집까지 1,200초다. 실행이 끝난 응답의 `op`가 요청과 다르면 재확인을 안내하고 실패한다

### Requirement: 확인 실패의 원인과 지난 수를 함께 남긴다

노드는 확인이 실패하면 지난 공지 수와 재부팅 필요를 보존하고 실패 원인을 `status.os_patches.problem`으로 구분해야 한다(SHALL).

#### Scenario: 채널은 있으나 명령을 실행하지 못한다

- **WHEN** 에이전트가 명령을 모르거나 응답하지 않는다
- **THEN** 각각 `agent_old`, `agent_missing`이다. 정책 거절은 `agent_denied`, 미지원 OS는 `unsupported`, 패치 디스크나 OS 불일치는 `source`다

#### Scenario: 폐쇄망에서 첫 확인이 실패한다

- **WHEN** 저장소에 연결하지 못했지만 OS와 설치된 이름을 얻었다
- **THEN** `unreachable`을 남기고 패치 파일 스크립트에 쓸 이름을 보관한다

### Requirement: 설치는 에이전트 확인과 스냅샷을 먼저 마친다

노드는 `vm-os-patch`에서 에이전트 상태를 먼저 확인하고 보관을 선택했으면 메모리 없는 스냅샷을 만든 뒤에만 설치해야 한다(SHALL).

#### Scenario: 에이전트 확인에 성공한다

- **WHEN** 기본 설정으로 한 대를 설치한다
- **THEN** `snapshot` 단계에서 `before-patch-` 뒤에 UUID 끝 12자를 붙여 `memory=false`, `scheduled=false`로 만든다. `installing patches`는 4단계 중 진행값 1이다

#### Scenario: 에이전트가 명령을 모른다

- **WHEN** 설치 전 상태 조회가 거절된다
- **THEN** 스냅샷을 만들지 않는다. 상태 조회 뒤 스냅샷 생성 자체가 실패해도 설치로 넘어가지 않는다

### Requirement: 설치 성공과 재확인 실패를 구분한다

노드는 설치 성공 뒤 같은 원본으로 다시 확인하며 재확인 실패나 남은 심각·중요 공지를 경고로 알려야 한다(SHALL).

#### Scenario: 설치 후 저장소 연결이 끊긴다

- **WHEN** 설치는 재부팅이 필요하다고 답했으나 재확인에 실패했고 재부팅을 고르지 않았다
- **THEN** Task는 `succeeded`이며 `status.error`에 재확인 실패와 재시작 안내가 함께 남는다. 재확인에 성공하면 그 보고의 재부팅 판단을 쓴다. 분리 실패도 경고에 더한다

### Requirement: 필요하고 요청한 경우에만 VM을 재시작한다

노드는 설치 결과 재부팅이 필요하고 `reboot=true`일 때 VM을 다시 시작하고 에이전트의 부팅 식별자가 달라졌는지 확인해야 한다(SHALL).

#### Scenario: 새 커널로 켜진다

- **WHEN** 재부팅을 선택해 설치하고 `boot_id`가 바뀌고 `kernel_waits=false`다
- **THEN** 오류가 없는 보고에서 `reboot_required`를 해제한다. 오류가 있으면 기존 값을 유지한다. 옛 커널이면 부팅 설정을 확인하라는 경고를 남긴다. 재부팅을 고르지 않으면 VM을 유지하고 재시작을 안내한다

#### Scenario: 재시작 대기

- **WHEN** `restarting the VM`에서 1,800초 안에 재시작하지 못하거나 `waiting for the guest`에서 기본 900초 동안 부팅 변경을 확인하지 못한다
- **THEN** Task가 실패한다

### Requirement: 성공한 설치에만 스냅샷 삭제 시각을 붙인다

노드는 설치 작업에 성공하면 보관 일수 뒤의 삭제 시각을 기록하고 실패하면 스냅샷 이름을 알리며 자동으로 되돌리지 않아야 한다(SHALL).

#### Scenario: 설치가 끝났다

- **WHEN** 기본 보관 일수로 성공한다
- **THEN** `orbivisor.io/delete-after`에 현재 유닉스 초에 7일을 더해 표시한다. 기록 실패는 경고다. 리더는 기한이 지난 준비 상태의 스냅샷을 VM별 한 개씩 고르고 이미 삭제 중이면 건너뛴다

#### Scenario: 패키지 설치가 실패한다

- **WHEN** 스냅샷 생성 후 서명 확인 오류가 난다
- **THEN** 실패 메시지에 보존한 이름과 되돌리기 안내가 들어가고 삭제 시각은 붙지 않는다. 스냅샷으로 되돌리면 VM의 지난 패치 보고가 지워진다

### Requirement: 중단한 설치를 다시 실행하지 않는다

노드와 게스트 에이전트는 재시작 후에도 진행 중임을 확인한 설치를 중복 실행하지 않고 결과를 잃은 작업을 실패로 알려야 한다(SHALL).

#### Scenario: 노드 실행기가 다시 시작한다

- **WHEN** 에이전트가 설치 중으로 응답한다
- **THEN** 노드는 중단한 Task의 정리 단계에서 기본 4시간 한도로 기다리고 그동안 VM을 다른 작업에 내주지 않는다. 설치가 끝나면 디스크 분리를 시도하고 Task는 실패한다

#### Scenario: 에이전트가 다시 시작한다

- **WHEN** 기존 설치의 systemd 범위가 살아 있다
- **THEN** 에이전트는 `apply` 실행 중으로 답하며 2초마다 확인한다. 설치가 끝나면 마운트 해제를 시도하고 설치 결과를 알 수 없다고 답한다

### Requirement: 같은 부하 분산기의 VM은 차례로 설치한다

API는 같은 부하 분산기에 속한 VM의 설치가 겹치지 않게 개별 설치 직전에 다시 검사해야 한다(SHALL).

#### Scenario: 같은 부하 분산기에 둘이 있다

- **WHEN** `a`와 `b`가 같은 부하 분산기에 있고 `a` 설치 중에 별도 요청으로 `b`만 설치한다
- **THEN** 409 `vm_busy`다. 묶음 요청에서 `parallel=2`이고 다음에 독립된 `c`가 있으면 `b`보다 `c`를 먼저 고를 수 있다

#### Scenario: 설치 후 건강 검사

- **WHEN** 묶음에 같은 부하 분산기의 대상이 더 남고 앞 VM의 멤버 상태가 `Offline`이다
- **THEN** 다음 멤버를 보류하고 600초를 넘겨도 실패 상태이면 묶음이 실패한다. 건강 상태 미상이나 조회 오류는 이 대기를 유발하지 않는다

### Requirement: 여러 대를 맡은 Task는 실패 뒤 새 설치를 중단한다

노드는 `vm-os-patch-many`에서 `parallel` 한도 안에서 VM별 설치 Task를 시작하고 실패를 발견하면 이미 시작한 작업만 기다려야 한다(SHALL).

#### Scenario: 두 번째 VM이 실패한다

- **WHEN** `a`, `b`, `c`를 한 대씩 처리하다 `b`가 실패한다
- **THEN** 요청 수신 노드가 맡은 부모 Task에 `b`의 오류와 `not started: c`가 남는다. 진행 단계는 `patching VMs`다. 자식 Task 삭제도 실패로 본다
- **AND** 시작할 때 `vm_busy`이면 대기열 앞에 다시 넣고 첫 충돌 후 3,600초 미만 동안 재시도한다. 모두 성공하면 자식 경고를 VM 이름과 함께 합친다

### Requirement: 실행 노드가 게스트를 주기적으로 확인한다

노드는 공통 기능을 갖추면 실행 중인 비컨테이너 VM 중 채널이 있고 개별 패치 Task가 없는 대상을 차례로 자동 확인해야 한다(SHALL).

#### Scenario: 처음 본 VM

- **WHEN** 60초 주기의 점검에서 새로 보거나 시작 시각이 달라졌다
- **THEN** 기본 600초 대기 후 확인한다. 부팅 뒤 최근 성공 기록이 있으면 24시간까지 남은 시간을 고려한다. 실패나 재부팅 대기 때는 기본 한 시간 뒤 다시 상태를 살핀다

#### Scenario: 앞서 패치 파일로 확인했다

- **WHEN** 에이전트가 상태를 정상 회신하고 지난 보고에 `source`가 있다
- **THEN** 게스트의 일반 저장소로 재확인하지 않는다. 보고에 오류가 없고 재부팅 대기 중이고 에이전트에 지난 작업과 대기 커널이 없으면 재부팅 필요 표시를 해제한다

### Requirement: CLI는 게스트 설치 진행과 결과를 구분한다

CLI는 `patch vms`로 게스트 보고를 보여 주고 `patch install`로 지정한 VM과 선택값을 전송한 뒤 대기를 생략하지 않으면 결과를 알려야 한다(SHALL).

#### Scenario: 두 대를 설치한다

- **WHEN** `patch install web db --reboot --source p`를 실행한다
- **THEN** `web`, `db` 순서로 `security`, 재부팅 허용, 원본 `p`, 보관 7일, 동시 한 대를 보낸다. 최대 24시간 기다리고 바뀐 진행을 표준 오류에, 성공과 남은 조치를 표준 출력에 쓴다
- **AND** `--no-wait`이면 시작한 Task id만 알린다. `patch vms web`은 상세 API를 호출한다

### Requirement: 웹은 설치 가능한 게스트에서 대상을 고른다

웹은 게스트 탭에서 템플릿과 컨테이너를 제외하고 설치 대화상자에서 실행 상태와 채널·이중화·에이전트 오류에 따라 대상을 걸러야 한다(SHALL).

#### Scenario: 여러 VM 중 설치할 것을 고른다

- **WHEN** 패치가 남은 `db`, 저장소에 연결하지 못한 `web`, 미지원 `win`이 있다
- **THEN** 상단 설치 버튼은 `db`를 미리 고르고 `web`을 추가 선택할 수 있게 하며 `win`은 후보에서 뺀다. 처음 선택한 대상에 `unreachable`이 있으면 후보 ISO 중 id 내림차순 첫 파일이 기본이다
- **AND** 보관 일수는 0·1·3·7·14·30일, 동시 수는 1·2·3·5·10대이고 한 대만 고르면 1을 보낸다. 체크한 순서와 무관하게 후보 목록 순서로 id를 보낸다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 지난 확인의 상세는 요약과 시각이 맞을 때만 보충한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/guest_patches.rs::get_vm_os_patches` `crates/orbivisor-api/src/guest_patches.rs::detail` `crates/orbivisor-api/src/guest_patches.rs::keep` `crates/orbivisor-api/src/guest_patches.rs::record` `crates/orbivisor-api/src/guest.rs::guest_patch_report` `crates/orbivisor-types/src/os_patch.rs::summary` | `crates/orbivisor-api/tests/guest_patches.rs::a_check_records_the_counts_and_keeps_the_list_on_the_node` | 시험 |
| 수동 확인과 설치 권한은 별도로 검사한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/guest_patches.rs::check_vm_os_patches` `crates/orbivisor-api/src/guest_patches.rs::patch_vms` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-types/src/task.rs::needs_os_patching` | `crates/orbivisor-api/tests/guest_patches.rs::a_check_records_the_counts_and_keeps_the_list_on_the_node` | 시험 |
| 게스트 작업은 실행 중이고 채널이 있는 VM에서만 받는다 | `crates/orbivisor-api/src/guest_patches.rs::check_vm` `crates/orbivisor-api/src/guest_patches.rs::check_install` `crates/orbivisor-api/src/guest.rs::not_running` `crates/orbivisor-api/src/guest.rs::no_channel` `crates/orbivisor-types/src/vm.rs::agent_channel` `crates/orbivisor-api/src/ft_api.rs::holds` `crates/orbivisor-api/src/ft_api.rs::check_op` `crates/orbivisor-api/src/ft_api.rs::active` `crates/orbivisor-types/src/ft.rs::ft_allows` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` | `crates/orbivisor-api/tests/guest_patches.rs::guests_that_cannot_be_patched_say_why` | 시험 |
| 패치와 충돌하는 VM 작업을 막는다 | `crates/orbivisor-api/src/guest_patches.rs::check_vm` `crates/orbivisor-api/src/snapshots.rs::check_not_busy` `crates/orbivisor-api/src/snapshots.rs::check_settled` `crates/orbivisor-api/src/snapshots.rs::check_no_snapshot_task` `crates/orbivisor-api/src/snapshots.rs::check_no_hotplug_task` `crates/orbivisor-api/src/vms.rs::act_on_vm` `crates/orbivisor-types/src/task.rs::is_guest_patch` `crates/orbivisor-api/src/tasks.rs::queue` | `crates/orbivisor-api/tests/guest_patches.rs::a_vm_that_is_being_patched_is_busy` | 시험 |
| 설치할 대수와 선택값을 먼저 제한한다 | `crates/orbivisor-api/src/guest_patches.rs::GuestPatchRequest` `crates/orbivisor-api/src/guest_patches.rs::patch_vms` `crates/orbivisor-api/src/guest_patches.rs::one` `crates/orbivisor-api/src/guest_patches.rs::keep_a_week` `crates/orbivisor-types/src/guest_patch.rs::MAX_KEEP_DAYS` `crates/orbivisor-types/src/guest_patch.rs::MAX_PARALLEL` `crates/orbivisor-types/src/os_patch.rs::OsPatchScope` | `crates/orbivisor-api/tests/guest_patches.rs::guests_that_cannot_be_patched_say_why` `crates/orbivisor-api/tests/guest_patches.rs::many_vms_are_patched_in_order_and_a_failure_stops_the_rest` | 시험 |
| 스냅샷을 만들 수 없는 대상은 설치 전에 거른다 | `crates/orbivisor-api/src/guest_patches.rs::patch_vms` `crates/orbivisor-api/src/guest_patches.rs::check_install` `crates/orbivisor-api/src/shared_disks.rs::refuse_shared` `crates/orbivisor-api/src/snapshots.rs::check_can_snapshot` `crates/orbivisor-api/src/snapshots.rs::plan_create` | — | 코드 |
| 게스트용 원본은 요청한 사용자가 볼 수 있어야 한다 | `crates/orbivisor-api/src/guest_patches.rs::iso` `crates/orbivisor-api/src/guest_patches.rs::patch_vms` `crates/orbivisor-api/src/guest_patches.rs::check_vm_os_patches` `crates/orbivisor-api/src/authz/mod.rs::require_isos` `crates/orbivisor-api/src/os_patch_files.rs::volume_of` | — | 코드 |
| 패치 파일은 일시적인 읽기 전용 디스크다 | `crates/orbivisor-api/src/guest_patches.rs::attach` `crates/orbivisor-api/src/guest_patches.rs::check` `crates/orbivisor-api/src/guest_patches.rs::done_with_disk` `crates/orbivisor-api/src/guest_patches.rs::release` `crates/orbivisor-types/src/os_patch_cmd.rs::PATCH_DISK_SERIAL` | `crates/orbivisor-api/tests/guest_patches.rs::a_patch_file_is_attached_only_while_it_is_used` | 시험 |
| 게스트는 패치 디스크를 구별한 뒤 마운트한다 | `crates/orbivisor-agent/src/patch.rs::mount_disk` `crates/orbivisor-agent/src/patch.rs::repositories` `crates/orbivisor-agent/src/patch.rs::forget_mount` `crates/orbivisor-agent/src/patch.rs::Mounted` `crates/orbivisor-types/src/os_patch_cmd.rs::mount_args` | `crates/orbivisor-agent/src/patch.rs::two_disks_with_the_serial_are_refused` `crates/orbivisor-agent/src/patch.rs::a_debian_guest_uses_only_the_attached_disk` `crates/orbivisor-agent/src/patch.rs::a_disk_for_another_os_is_refused_and_unmounted` | 시험 |
| 게스트 에이전트는 패치 작업을 한 번에 하나만 실행한다 | `crates/orbivisor-agent/src/agent.rs::dispatch` `crates/orbivisor-agent/src/patch.rs::start` `crates/orbivisor-agent/src/patch.rs::apply` `crates/orbivisor-agent/src/patch.rs::check` `crates/orbivisor-agent/src/patch.rs::change` `crates/orbivisor-agent/src/patch.rs::install` `crates/orbivisor-types/src/guest_patch.rs::command` `crates/orbivisor-types/src/file_restore.rs::GuestFileOp` | `crates/orbivisor-agent/src/patch.rs::only_one_operation_runs_and_other_systems_are_refused` `crates/orbivisor-agent/src/patch.rs::a_dnf_guest_is_checked_and_patched_in_the_background` `crates/orbivisor-agent/src/patch.rs::a_failed_install_tells_why_and_the_next_one_can_start` | 시험 |
| 작업 결과는 상태와 조각으로 받는다 | `crates/orbivisor-agent/src/patch.rs::status` `crates/orbivisor-agent/src/patch.rs::check` `crates/orbivisor-types/src/guest_patch.rs::from_agent` `crates/orbivisor-types/src/guest_patch.rs::sections` `crates/orbivisor-types/src/guest_patch.rs::report` `crates/orbivisor-api/src/guest_patches.rs::text` `crates/orbivisor-api/src/guest_patches.rs::look` | `crates/orbivisor-agent/src/patch.rs::a_dnf_guest_is_checked_and_patched_in_the_background` `crates/orbivisor-types/src/guest_patch.rs::what_the_guest_says_is_trimmed_and_unknown_values_are_dropped` `crates/orbivisor-types/src/guest_patch.rs::a_report_is_built_from_the_texts` | 시험 |
| 응답을 기다릴 때 작업별 한도를 적용한다 | `crates/orbivisor-api/src/guest_patches.rs::GuestPatchConfig` `crates/orbivisor-api/src/guest_patches.rs::finish` `crates/orbivisor-api/src/guest_patches.rs::look` `crates/orbivisor-api/src/guest_patches.rs::install` `crates/orbivisor-api/src/guest_patches.rs::text` | — | 코드 |
| 확인 실패의 원인과 지난 수를 함께 남긴다 | `crates/orbivisor-api/src/guest_patches.rs::refused` `crates/orbivisor-api/src/guest_patches.rs::problem_in_guest` `crates/orbivisor-api/src/guest_patches.rs::record` `crates/orbivisor-api/src/guest_patches.rs::record_failure` `crates/orbivisor-api/src/guest_patches.rs::keep_names` `crates/orbivisor-types/src/guest_patch.rs::refusal` `crates/orbivisor-types/src/os_patch.rs::followed_by` `crates/orbivisor-agent/src/patch.rs::known` | `crates/orbivisor-api/tests/guest_patches.rs::guests_that_cannot_be_patched_say_why` `crates/orbivisor-api/tests/guest_patches.rs::a_guest_without_a_repository_still_counts_for_the_script` `crates/orbivisor-api/tests/guest_patches.rs::a_patch_file_is_attached_only_while_it_is_used` `crates/orbivisor-types/src/guest_patch.rs::refusals_are_told_apart` `crates/orbivisor-api/src/guest_patches.rs::errors_inside_the_guest_say_what_to_do` | 시험 |
| 설치는 에이전트 확인과 스냅샷을 먼저 마친다 | `crates/orbivisor-api/src/tasks/guest_patch.rs::install` `crates/orbivisor-api/src/tasks/guest_patch.rs::snapshot` `crates/orbivisor-api/src/guest_patches.rs::ready` | `crates/orbivisor-api/tests/guest_patches.rs::an_install_takes_a_snapshot_patches_and_restarts` `crates/orbivisor-api/tests/guest_patches.rs::guests_that_cannot_be_patched_say_why` | 시험 |
| 설치 성공과 재확인 실패를 구분한다 | `crates/orbivisor-api/src/guest_patches.rs::install` `crates/orbivisor-api/src/guest_patches.rs::look` `crates/orbivisor-api/src/guest_patches.rs::done_with_disk` `crates/orbivisor-api/src/tasks/guest_patch.rs::install` | `crates/orbivisor-api/tests/guest_patches.rs::an_install_that_cannot_be_checked_again_still_succeeded` | 시험 |
| 필요하고 요청한 경우에만 VM을 재시작한다 | `crates/orbivisor-api/src/tasks/guest_patch.rs::install` `crates/orbivisor-api/src/guest_patches.rs::booted` `crates/orbivisor-api/src/guest_patches.rs::GuestPatchConfig` | `crates/orbivisor-api/tests/guest_patches.rs::an_install_takes_a_snapshot_patches_and_restarts` | 시험 |
| 성공한 설치에만 스냅샷 삭제 시각을 붙인다 | `crates/orbivisor-api/src/tasks/guest_patch.rs::install` `crates/orbivisor-api/src/schedule.rs::delete_later` `crates/orbivisor-api/src/schedule.rs::expired` `crates/orbivisor-api/src/schedule.rs::tick` `crates/orbivisor-api/src/tasks/snapshot.rs::revert` | `crates/orbivisor-api/tests/guest_patches.rs::an_install_takes_a_snapshot_patches_and_restarts` `crates/orbivisor-api/tests/guest_patches.rs::a_failed_install_keeps_the_snapshot_and_names_it` `crates/orbivisor-api/tests/guest_patches.rs::reverting_a_snapshot_forgets_the_last_check` `crates/orbivisor-api/src/schedule.rs::a_snapshot_is_deleted_when_its_time_is_up` | 시험 |
| 중단한 설치를 다시 실행하지 않는다 | `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/tasks.rs::cleanup` `crates/orbivisor-api/src/tasks/guest_patch.rs::settle` `crates/orbivisor-api/src/guest_patches.rs::settle` `crates/orbivisor-api/src/guest_patches.rs::release` `crates/orbivisor-agent/src/patch.rs::resume` `crates/orbivisor-agent/src/patch.rs::install_runs` | `crates/orbivisor-api/tests/guest_patches.rs::an_interrupted_install_keeps_the_disk_until_the_guest_ends` `crates/orbivisor-agent/src/patch.rs::a_restarted_agent_waits_for_the_installation_it_lost` | 시험 |
| 같은 부하 분산기의 VM은 차례로 설치한다 | `crates/orbivisor-api/src/guest_patches.rs::patch_vms` `crates/orbivisor-api/src/guest_patches.rs::run_many` `crates/orbivisor-api/src/guest_patches.rs::next_vm` `crates/orbivisor-api/src/guest_patches.rs::balancers` `crates/orbivisor-api/src/guest_patches.rs::check_balancer` `crates/orbivisor-api/src/guest_patches.rs::start_install` `crates/orbivisor-api/src/load_balancers.rs::down_in` | `crates/orbivisor-api/tests/guest_patches.rs::vms_of_one_balancer_wait_for_each_other` `crates/orbivisor-api/src/guest_patches.rs::vms_behind_the_same_balancer_are_not_patched_together` | 시험 |
| 여러 대를 맡은 Task는 실패 뒤 새 설치를 중단한다 | `crates/orbivisor-api/src/guest_patches.rs::patch_vms` `crates/orbivisor-api/src/guest_patches.rs::run_many` `crates/orbivisor-api/src/guest_patches.rs::start_install` `crates/orbivisor-api/src/tasks.rs::perform` | `crates/orbivisor-api/tests/guest_patches.rs::many_vms_are_patched_in_order_and_a_failure_stops_the_rest` | 시험 |
| 실행 노드가 게스트를 주기적으로 확인한다 | `crates/orbivisor-api/src/guest_patches.rs::spawn` `crates/orbivisor-api/src/guest_patches.rs::tick` `crates/orbivisor-api/src/guest_patches.rs::running` `crates/orbivisor-api/src/guest_patches.rs::look_by_itself` `crates/orbivisor-api/src/guest_patches.rs::busy_vms` `crates/orbivisor-api/src/guest_patches.rs::GuestPatchConfig` `crates/orbivisord/src/member.rs::start_inner` | `crates/orbivisor-api/tests/guest_patches.rs::running_guests_are_checked_by_themselves` | 시험 |
| CLI는 게스트 설치 진행과 결과를 구분한다 | `crates/orbivisorctl/src/patch.rs::patch` `crates/orbivisorctl/src/patch.rs::install_body` `crates/orbivisorctl/src/patch.rs::rows_of` `crates/orbivisorctl/src/patch.rs::InstallArgs` | `crates/orbivisorctl/src/patch.rs::install_sends_the_choices_and_prints_what_is_left` `crates/orbivisorctl/src/patch.rs::the_lists_show_the_reason_and_the_advisories` | 시험 |
| 웹은 설치 가능한 게스트에서 대상을 고른다 | `web/src/patches/PatchesPage.tsx::PatchesPage` `web/src/patches/PatchesPage.tsx::CheckWithFile` `web/src/patches/model.ts::vmBlock` `web/src/patches/model.ts::vmState` `web/src/patches/model.ts::guests` `web/src/patches/VmPatchDialog.tsx::VmPatchDialog` `web/src/patches/VmPatchDialog.tsx::firstFile` `web/src/patches/parts.tsx::AdvisoriesSheet` | `web/src/patches/patches.test.tsx` | 시험 |

## 확인 메모

- **계보** — `docs/superpowers/specs/2026-12-30-plan199-os-patching-design.md` 3-4·3-5·4절과 `docs/guide/patching.md`의 확인·게스트 패치 절을 대조했다.
- **문서와 코드의 차이**
  - 안내서 확인 절은 리더가 게스트를 확인한다고 적었다. `crates/orbivisor-api/src/guest_patches.rs::running`은 각 노드에 배정된 실행 VM만 고른다.
  - 안내서 게스트 패치 절의 전원 변경 금지에는 강제 정지 예외가 있다. `crates/orbivisor-api/tests/guest_patches.rs::a_vm_that_is_being_patched_is_busy`가 202를 확인한다.
  - 설계 3-4절은 에이전트 설치 인자로 `source`를 적었다. `crates/orbivisor-types/src/guest_patch.rs::command`는 `scope`와 `disk`만 넘긴다.
- **시험이 없는 시나리오** — 상세 시각 불일치, 혼합 버전, 세분 권한과 감사, 채널 누락·컨테이너·라이브 복원, 대수 상한, 디스크 버스·포트와 대기 시간, 결과 분할 한도, 재부팅 실패·옛 커널, 삭제 예약 실패, 부하 분산기 건강 대기와 `vm_busy` 재시도, 자동 확인의 실제 주기, CLI 대기 생략과 웹의 첫 ISO 자동 선택이다.
- **다루지 않는 것** — 공지 집계와 공통 `patch check`는 `os-patches`, ISO 전달과 보관은 `patch-files`, 일반 스냅샷은 `vm-snapshots`, 이중화는 `vm-ft`, 부하 분산기 상태는 `load-balancers`가 맡는다.
- **남은 의문**
  - 결함 의심(Q-2033, 구버전 응답 모의 재현). ISO 확인 뒤 자동 상태 조회가 실패하면 `crates/orbivisor-api/src/guest_patches.rs::look_by_itself`가 원본을 검사하기 전에 `record_failure`에 원본 없음으로 전달한다. `crates/orbivisor-types/src/os_patch.rs::followed_by`가 `source`를 지워 폐쇄망 결과를 유지하려는 다음 자동 확인의 예외가 사라질 수 있다. 코드로만 확인, 재현하지 않음.
  - 결함 의심. `web/src/patches/PatchesPage.tsx::PatchesPage`는 수동 확인 메뉴에도 `vm.power`를 요구한다. `crates/orbivisor-api/src/authz_routes.rs::ROUTES`는 `vm.config`만 요구한다. 반대로 웹의 설치 대상 체크박스는 `vm.snapshot`을 확인하지 않아 기본 보관 7일로 보내면 `crates/orbivisor-api/src/guest_patches.rs::patch_vms`의 권한 검사에서 거절될 수 있다. 코드로만 확인, 재현하지 않음.
  - 결함 의심. `web/src/patches/PatchesPage.tsx::PatchesPage`는 이중화가 켜져 있어도 채널이 있는 실행 VM의 수동 확인을 허용한다. `crates/orbivisor-types/src/ft.rs::ft_allows`와 `crates/orbivisor-api/src/ft_api.rs::check_op`는 이 Task도 거절한다. 코드로만 확인, 재현하지 않음.
  - 실제 게스트의 패키지 설치·재시작과 부하 분산기 복귀는 재현하지 않았다.
