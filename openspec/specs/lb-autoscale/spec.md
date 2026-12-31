# lb-autoscale

> 기준 main `439f0bb0` (2026-12-31) · 도메인 network · 계보 계획 156·178-1·178-2, 199 · 안내서 `docs/guide/network.md#자동-확장`

## Purpose

운영자는 부하 분산기의 멤버 VM 하나를 원본으로 골라 부하에 따라 복제 수를 조절한다. 리더가 복제를 만들고 리스너에 붙이거나 떼며, 자동 관리 대상에서 벗어난 자원은 남겨 둔다.

## Requirements

### Requirement: 원본은 리스너의 VM 멤버여야 한다

API는 `lb-autoscale` 기능을 확인하고 리스너의 기본 목록 또는 HTTP 규칙에 NIC 멤버로 들어 있는 복제 가능한 VM만 원본으로 받아야 한다(SHALL).

#### Scenario: 옛 노드가 남음

- **WHEN** 기능을 알리지 않는 노드가 있을 때 자동 확장을 켠다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 멤버가 아닌 UUID

- **WHEN** 어느 리스너에도 없는 VM을 `source`로 지정한다
- **THEN** 400 `invalid_load_balancer`다

#### Scenario: 원본이 템플릿이거나 GPU를 사용함

- **WHEN** 원본 검사에서 템플릿이거나 GPU가 하나 이상이다
- **THEN** 400 `invalid_autoscale`이다

#### Scenario: HTTP 규칙에만 있는 원본

- **WHEN** 기본 멤버가 없고 규칙 1에만 VM의 NIC가 있을 때 그 VM을 원본으로 준다
- **THEN** 원본 멤버 검사를 통과한다
- **AND** 원본 자체가 시스템 프록시 VM이면 원본 검사에서 409 `managed_vm`으로 거절한다

### Requirement: 복제와 정리 권한을 설정 시 확인한다

API는 일반 설정 시 원본의 복제·구성 권한과 대상 폴더에서의 생성·전원·삭제 및 스토리지 할당 권한을 확인해야 한다(SHALL).

#### Scenario: 부족한 권한

- **WHEN** 다른 권한은 갖추고 `vm.clone`, `vm.config`, `vm.create`, `vm.power`, `vm.delete`, `storage.allocate` 중 하나를 빼고 설정한다
- **THEN** 403이다

#### Scenario: 복제 수 상한을 낮춤

- **WHEN** 나머지 설정을 유지한 채 상한만 낮추거나 낮추면서 일시정지하고, 기존 복제 VM에 전원 또는 삭제 권한이 없다
- **THEN** 해당 복제를 정리할 수 있는지 확인하는 단계에서 403으로 거절한다
- **AND** 문턱 등 다른 설정도 바꾸면 일반 설정 검사를 거친다

### Requirement: 설정 범위와 문턱이 겹치지 않는지 검사한다

API는 복제 수 상한을 0~32로 제한하고 확장 지표를 하나 이상 요구하며 축소 문턱이 각 확장 문턱보다 낮을 때만 설정을 받아야 한다(SHALL).

#### Scenario: 상한과 문턱

- **WHEN** 상한이 33이거나 확장과 축소가 모두 CPU 80%다
- **THEN** 유효성 검사에서 거절한다

#### Scenario: 관측 시간

- **WHEN** CPU만 쓰다가 메모리를 추가한다
- **THEN** 1~60분이던 확장·축소 시간이 모두 3~60분으로 제한된다

#### Scenario: 게스트 메모리 정보 없음

- **WHEN** 원본의 게스트 메모리 사용률을 얻을 수 없는데 메모리 문턱을 지정한다
- **THEN** 400 `invalid_autoscale`이다

### Requirement: CLI는 현재 설정에 지정한 값만 덮어쓴다

CLI는 `lb autoscale`에서 처음 설정할 때 원본을 요구하고 이후 지정하지 않은 값을 보존해야 한다(SHALL).

#### Scenario: 첫 설정

- **WHEN** 설정 없이 `lb autoscale set front --source web`을 실행한다
- **THEN** 원본 이름을 UUID로 풀고 최대 3대, CPU 90% 이상 5분, 축소 50% 이하 10분으로 켠다

#### Scenario: 일시정지와 해제

- **WHEN** 기존 설정에 `--pause`를 준 뒤 `--resume`을 준다
- **THEN** `enabled`를 차례로 거짓과 참으로 바꾸고 다른 조건을 유지한다

#### Scenario: 설정 제거

- **WHEN** `lb autoscale clear front`를 실행한다
- **THEN** PATCH에 `autoscale: null`을 보낸다

### Requirement: 웹은 선택한 원본과 기본값을 보낸다

웹은 부하 분산기 상세에서 처음 자동 확장을 켤 때 선택한 멤버 VM과 기본 문턱을 함께 보내야 한다(SHALL).

#### Scenario: 기본 설정으로 저장

- **WHEN** 원본을 선택하고 문턱을 바꾸지 않는다
- **THEN** 요청의 최대 복제는 3대이고 확장 기준은 CPU 90%로 5분, 축소 기준은 50%로 10분이다

### Requirement: 리더가 안전하게 읽을 수 있을 때만 조정한다

리더는 모든 노드의 지원을 확인하고 진행 중인 업그레이드나 복원 확인 대기가 없으며 읽기 장벽을 통과한 때만 자동 확장을 처리해야 한다(SHALL).

#### Scenario: 시작을 기다리는 예약 업그레이드

- **WHEN** 클러스터 업그레이드가 `scheduled` 상태로만 남아 있다
- **THEN** 예약만으로는 자동 확장을 멈추지 않는다. 업그레이드 목록을 읽지 못하면 조정을 보류한다

#### Scenario: 업그레이드 중

- **WHEN** 10초 주기의 점검에서 `scheduled`가 아닌 미완료 업그레이드를 찾는다
- **THEN** 조정을 건너뛰고 문턱을 연속으로 넘긴 시간을 초기화한다

#### Scenario: 리더 교체

- **WHEN** 이전 리더가 더 이상 리더가 아니다
- **THEN** 부하 추적과 복제 실행 시작 시각을 비운다

### Requirement: 확장은 지표 하나의 평균만 높아도 된다

리더는 기본 멤버와 HTTP 규칙을 통틀어 중복된 VM을 한 번만 세고 실행 중인 VM의 유효한 표본을 평균해 켠 지표 중 하나라도 문턱 이상인 상태가 지정 시간 동안 이어지면 확장을 판단해야 한다(SHALL).

#### Scenario: 평균으로 판단

- **WHEN** 실행 중인 두 VM의 CPU가 100%와 60%이고 문턱이 90%다
- **THEN** 평균 80%이므로 CPU 조건을 충족하지 않는다

#### Scenario: 경계 시각

- **GIVEN** 평균 90%가 끊기지 않고 이어진다
- **WHEN** 90%로 5분을 설정하고 처음 관측한 뒤 299초와 300초에 판단한다
- **THEN** 299초에는 대기하고 300초에는 확장 조건을 충족한다

### Requirement: 축소 뒤 다시 바빠질 때는 줄이지 않는다

리더는 서비스 중인 복제가 있고 두 대 이상 실행 중이며 모든 지표에서 누락 없이 축소 문턱 이하로 유지되고 한 대를 뺀 예상 평균이 각 확장 문턱 미만일 때만 부하에 따라 줄여야 한다(SHALL).

#### Scenario: 경계에 닿는 예상 평균

- **WHEN** 두 대의 평균이 45%이고 확장 문턱이 90%, 축소 문턱이 50%다
- **THEN** 한 대가 남으면 90%이므로 줄이지 않는다

#### Scenario: 측정 누락

- **WHEN** CPU와 메모리를 쓰고 실행 중인 한 대의 메모리 값만 없다
- **THEN** 축소 지속 시간을 초기화한다

### Requirement: 한 번에 복제 하나를 조정한다

리더는 진행 중인 단계가 끝나고 복제 목록이 안정된 회차에만 새 조정을 시작하며 일시정지 중에는 이미 시작한 단계만 진행해야 한다(SHALL).

#### Scenario: 상한 0으로 일시정지

- **WHEN** 서비스 중인 복제 하나에 `enabled=false`, `max_clones=0`을 설정한다
- **THEN** 600초가 지나도 멤버로 남고 재개하면 부하와 관계없이 `draining`으로 들어간다

#### Scenario: 조정 직후

- **WHEN** 복제를 붙인 지 70초이고 상한 초과가 없다
- **THEN** 300초 휴지기가 끝날 때까지 부하에 따른 축소를 시작하지 않는다

#### Scenario: 진행 도중 일시정지

- **WHEN** `enabled=false`가 됐지만 복제가 진행 단계에 있다
- **THEN** 기존 단계는 먼저 처리하고 새 부하 조정은 시작하지 않는다

#### Scenario: 원본이 속한 리스너에 빈자리가 없다

- **WHEN** 확장 문턱을 넘었지만 원본이 속한 기본 목록이나 HTTP 규칙 한 곳이라도 멤버가 64개다
- **THEN** 확장을 요청하지 않고 멤버 수 제한을 사유로 기록한다

### Requirement: 상한에서 확장 판단이 나오면 처음 확인한 때를 남긴다

리더는 새 조정을 판단하는 회차에 확장 조건이 충족되고 복제 목록의 수가 0보다 큰 상한 이상이면 모든 노드가 `lb-metrics`를 지원할 때 처음 확인한 시각을 `status.autoscale.capped_since`에 유닉스 초로 기록해야 한다(SHALL).

#### Scenario: 한 대까지 늘리고도 바쁘다

- **GIVEN** 모든 노드가 기능을 지원하고 `max_clones`가 1이며 복제 한 대가 `in-service`다
- **WHEN** CPU 평균 95%가 설정 시간을 채워 처음으로 상한에서 확장 판단이 나오고 다음 판단 때도 같다
- **THEN** 복제는 한 대로 남고 `capped_since`는 처음 판단 때의 값으로 유지된다
- **AND** 다음 판단에서 CPU가 50%로 내려가 확장 조건에서 벗어나면 그 칸이 빠진다

#### Scenario: 상한을 낮춰 당장 줄여야 한다

- **GIVEN** 모든 노드가 기능을 지원하고 복제 두 대가 서비스 중이다
- **WHEN** 상한을 1로 낮춘 뒤 계속 확장 판단이 나온다
- **THEN** 상한 초과로 한 대를 `draining`으로 바꾸는 회차에도 `capped_since`를 기록한다
- **AND** 복제 단계가 진행 중이면 새 판단을 적용할 때까지 이 값을 그대로 둔다

#### Scenario: 상한 표시를 만들지 않는 경우

- **GIVEN** `capped_since`가 없고 모든 노드가 `lb-autoscale`을 지원한다
- **WHEN** 상한이 0이거나 한 노드가 `lb-metrics`를 지원하지 않는다
- **THEN** 확장 판단이 나와도 `capped_since`를 새로 넣지 않는다

#### Scenario: 일시정지

- **WHEN** `capped_since`가 있는 상태에서 `enabled=false`가 된 뒤 리더가 다음 회차를 처리한다
- **THEN** 부하 추적을 멈추고 `capped_since`를 지운다

### Requirement: 최대 수 경보는 저장된 상한 표시를 읽는다

리더는 SDN이 `ready`이고 중앙이 하나 이상일 때 자동 확장이 켜진 부하 분산기마다 `capped_since`가 있으면 `sdn_lb_autoscale_max`를 참으로 평가해야 한다(SHALL).

#### Scenario: 건강 관찰이 없어도 판단한다

- **GIVEN** `front`의 자동 확장 상한은 3이고 OVN 멤버 건강 관찰이 없다
- **WHEN** 저장된 `capped_since`가 있다
- **THEN** `front`에서 참이고 문구는 `Load balancer front is still busy with the most clones allowed (3)`이다
- **AND** 자동 확장은 켜져 있지만 상태나 `capped_since`가 없으면 거짓이다

#### Scenario: 평가 대상이 없다

- **WHEN** 자동 확장 설정이 없거나 꺼져 있거나 SDN이 아직 `bootstrapping`이다
- **THEN** 해당 부하 분산기에 대한 판정이 없다

### Requirement: 리더는 멤버 수와 평균 사용률을 두 칸에 기록하고 사건은 한 번만 센다

리더는 자동 확장 설정이 남은 부하 분산기의 회차를 처리하면 로컬 지표 기록이 켜져 있을 때 5초 전과 현재 두 칸에 회차 시작 시점의 멤버 수와 사용률을 넣고 상태 저장에 성공한 사건 수만 현재 칸에 넣어야 한다(SHALL).

#### Scenario: 표본이 있는 VM만 지표마다 평균한다

- **GIVEN** 여러 리스너에 겹치는 VM을 한 번씩 세면 실행 중인 멤버는 둘이고 CPU 평균은 각각 80%와 60%이며 메모리는 한 대의 40%만 있다
- **WHEN** 유닉스 시각 100초에 복제 늘림 하나를 저장한다
- **THEN** 95000ms와 100000ms 두 칸의 `lb_members`·`lb_cpu`·`lb_memory`는 각각 2·70·40이다
- **AND** `lb_scale_out`·`lb_scale_in`·`lb_scale_failed`는 앞 칸이 0·0·0, 뒤 칸이 1·0·0이다

#### Scenario: 상태를 쓰지 못했다

- **WHEN** 리비전이 달라 상태 저장에 실패하거나 이전 상태와 같아 쓰지 않는다
- **THEN** 멤버 수와 사용률은 기록하되 두 칸의 사건 수는 모두 0이다

#### Scenario: 일시정지한 멤버

- **GIVEN** 자동 확장을 일시정지했고 유일한 멤버 VM은 실행 중이며 다른 부하 분산기의 멤버가 아니다
- **WHEN** 리더가 회차를 처리한다
- **THEN** 멤버 수는 1이고 사용률 두 값은 비어 있다
- **AND** 설정 자체를 해제하면 이후 회차에는 이 부하 분산기의 자동 확장 표본을 보내지 않는다

### Requirement: 실행을 확인한 복제만 멤버가 된다

리더는 원본을 켜 둔 채 복제를 만들고 실행 상태를 처음 본 뒤 60초가 지나면 해당 복제를 원본이 속하고 자리가 있는 각 기본 목록과 HTTP 규칙에 대응하는 NIC와 같은 대상 포트로 붙여야 한다(SHALL).

#### Scenario: 서비스 편입

- **GIVEN** 원본 한 대가 포트 8080으로 서비스한다
- **WHEN** 복제가 `preparing`, `starting`을 거쳐 `in-service`가 된다
- **THEN** 저장한 리스너 멤버는 한 대이고 합친 보기에는 포트 8080에 서로 다른 IP 두 개가 있다

#### Scenario: 규칙마다 원본 포트가 다르다

- **GIVEN** 같은 원본 NIC를 규칙 1에서 8080, 규칙 2에서 8081로 쓰고 기본 목록에는 두지 않았다
- **WHEN** 대응하는 복제 NIC가 있는 복제 하나가 `in-service`에 든다
- **THEN** 실제 설정에는 규칙 1에 8080, 규칙 2에 8081로 하나씩 더하고 기본 목록에는 넣지 않는다
- **AND** 부하를 셀 때 원본과 복제는 합쳐 2대다

#### Scenario: 시작 지연

- **WHEN** `starting`이 된 뒤 300초가 지나도 실행 상태가 아니다
- **THEN** 실패를 기록하고 `stopping`으로 옮긴다

### Requirement: 축소할 때 먼저 트래픽에서 뺀다

리더는 서비스 중인 가장 최근 복제를 먼저 멤버에서 빼고 60초가 지난 뒤 끄기와 삭제를 진행해야 한다(SHALL).

#### Scenario: 연결 정리

- **WHEN** `draining`으로 넘어간 직후 멤버를 조회한다
- **THEN** 복제 VM은 아직 돌지만 멤버에 보이지 않는다

#### Scenario: 오래 걸리는 종료

- **WHEN** `stopping`에서 180초가 지나도 꺼지지 않았고 진행 중이거나 최근 60초 안에 끝난 강제 종료 작업도 없다
- **THEN** 강제 종료를 요청한다

#### Scenario: VM을 지우고도 디스크가 남았다

- **WHEN** `deleting` 단계에 들어간 지 600초 이상이고 남은 볼륨의 삭제 작업이 실패한 이력이 있거나 삭제 요청이 거절됐다
- **THEN** 남은 디스크 이름을 실패로 기록하고 해당 복제를 추적 목록에서 뺀다
- **AND** 경과 시간만으로는 정리를 포기하지 않는다

### Requirement: 소유 관계가 달라진 자원은 보존한다

리더는 끄거나 삭제하기 전에 복제의 소유 관계와 사용처를 다시 확인하고 자동 정리 대상이 아니면 보류해야 한다(SHALL).

#### Scenario: 추가한 디스크와 스냅샷

- **WHEN** 복제 후 다른 디스크를 붙였거나 스냅샷을 만들었다
- **THEN** 복제를 `held`에 두고 이유를 기록한다

#### Scenario: 자동 관리 표시 변경

- **WHEN** 사용자가 `orbivisor.io/autoscale` 레이블을 바꾸거나 리스너에 직접 등록한다
- **THEN** 자동 삭제하지 않는다

#### Scenario: 분리한 볼륨

- **WHEN** 사용자가 복제 디스크 하나를 떼어 갔다
- **THEN** 정리 대상에서 그 볼륨을 뺀다

### Requirement: 실패 후에는 재시도 간격을 늘린다

리더는 실패 이유를 기록하고 연속 실패 때 재시도 대기를 60초부터 두 배씩 최대 1,800초까지 늘려야 한다(SHALL).

#### Scenario: 반복 실패

- **WHEN** 첫 실패와 두 번째 연속 실패가 발생한다
- **THEN** 각각 그 시각에서 60초와 120초 뒤로 `retry_at`을 정한다

#### Scenario: 최근 사건

- **WHEN** 사건이 21개가 된다
- **THEN** 최근 20개를 보존하고 상태 저장에 성공한 회차의 사건을 `lb.autoscale`로 감사 기록에 남긴다

### Requirement: 설정 해제와 최대 수 0은 결과가 다르다

API는 작업 중인 복제가 없는 상태에서 설정을 해제하면 서비스 중인 복제를 일반 멤버로 넘기고 VM을 남겨야 한다(SHALL).

#### Scenario: 해제 전후의 충돌

- **WHEN** 복제를 추가하거나 줄이는 중에 설정을 없앤다
- **THEN** 409 `autoscale_busy`이고 해제 뒤 상태가 정리되기 전에도 재설정이 409다

#### Scenario: 원본 소실

- **WHEN** 다른 설정을 그대로 두고 일시정지 또는 해제만 요청한다
- **THEN** 원본이 지워졌어도 원본을 다시 검사하지 않는다

#### Scenario: 기존 복제를 유지하고 해제

- **WHEN** 서비스 중인 복제와 원본이 있는 리스너를 그대로 두고 설정을 해제한다
- **THEN** 200이고 복제 멤버를 리스너에 저장한다

#### Scenario: 설정 해제와 함께 규칙에서 원본을 뺀다

- **GIVEN** 서비스 중인 복제가 하나이며 HTTP 규칙의 조건은 호스트 하나와 경로 `/api`다
- **WHEN** 해제하면서 같은 리스너·호스트 목록·경로 조건을 두고 원본만 뺀다
- **THEN** 자리가 있으면 이전 규칙의 복제 멤버를 새 규칙으로 넘긴다
- **AND** 원본도 빼고 경로를 `/v2`로 바꾸면 이전 조건에 따라 넘길 곳이 없다

### Requirement: 원본을 읽을 수 없으면 복제 상태를 숨긴다

API는 원본 VM을 볼 수 없는 사용자에게 조회와 watch에서 자동 확장 상태를 내보내지 않아야 한다(SHALL).

#### Scenario: 복제 이름 숨기기

- **WHEN** 부하 분산기를 읽을 수 있지만 원본은 읽지 못한다
- **THEN** 조회 결과의 `status.autoscale`에서 복제 이름이나 사건을 볼 수 없다

#### Scenario: 원본이 사라짐

- **WHEN** 원본 VM이 지워진 뒤 상태를 조회한다
- **THEN** 루트 `system.read`가 있어야 그 상태를 읽을 수 있다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 원본은 리스너의 VM 멤버여야 한다 | `crates/orbivisor-types/src/load_balancer.rs::validate` `crates/orbivisor-api/src/load_balancers.rs::check_lb` `crates/orbivisor-api/src/load_balancers.rs::check_autoscale` `crates/orbivisor-api/src/load_balancers.rs::check_source` `crates/orbivisor-types/src/load_balancer.rs::all_members` `crates/orbivisor-api/src/lb_proxy.rs::refuse_managed` | `crates/orbivisor-api/tests/lb_autoscale.rs::settings_are_checked` | 시험 |
| 복제와 정리 권한을 설정 시 확인한다 | `crates/orbivisor-api/src/load_balancers.rs::check_autoscale` `crates/orbivisor-api/src/load_balancers.rs::require_fewer` `crates/orbivisor-api/src/load_balancers.rs::patch_load_balancer` `crates/orbivisor-api/src/load_balancers.rs::eases` | `crates/orbivisor-api/tests/lb_autoscale.rs::settings_are_checked` `crates/orbivisor-api/tests/lb_autoscale.rs::clones_are_hidden_from_users_who_cannot_see_the_source` | 시험 |
| 설정 범위와 문턱이 겹치지 않는지 검사한다 | `crates/orbivisor-types/src/lb_autoscale.rs::validate` `crates/orbivisor-types/src/load_balancer.rs::validate` `crates/orbivisor-api/src/load_balancers.rs::check_autoscale` | `crates/orbivisor-types/src/lb_autoscale.rs::validates_ranges` `crates/orbivisor-api/tests/lb_autoscale.rs::settings_are_checked` | 시험 |
| CLI는 현재 설정에 지정한 값만 덮어쓴다 | `crates/orbivisorctl/src/lb.rs::lb` `crates/orbivisorctl/src/lb.rs::patch_lb` `crates/orbivisorctl/src/lb.rs::AutoscaleCmd` | — | 코드 |
| 웹은 선택한 원본과 기본값을 보낸다 | `web/src/lb/autoscale/AutoscaleSection.tsx::AutoscaleSection` | `web/src/lb/autoscale/AutoscaleSection.test.tsx` `crates/orbivisor-types/src/lb_autoscale.rs::defaults_match_the_design` | 시험 |
| 리더가 안전하게 읽을 수 있을 때만 조정한다 | `crates/orbivisor-api/src/lb_autoscale.rs::tick_once` `crates/orbivisor-api/src/lb_autoscale.rs::run` `crates/orbivisor-api/src/lb_autoscale.rs::may_act` `crates/orbivisor-types/src/upgrade.rs::is_active` | — | 코드 |
| 확장은 지표 하나의 평균만 높아도 된다 | `crates/orbivisor-api/src/lb_autoscale.rs::members` `crates/orbivisor-api/src/lb_autoscale.rs::step` `crates/orbivisor-types/src/lb_autoscale.rs::average` `crates/orbivisor-types/src/lb_autoscale.rs::observe` | `crates/orbivisor-types/src/lb_autoscale.rs::scale_out_after_the_full_duration_when_any_metric_is_high` `crates/orbivisor-types/src/lb_autoscale.rs::the_average_decides_not_one_member` `crates/orbivisor-types/src/lb_autoscale.rs::stopped_members_do_not_count` | 시험 |
| 축소 뒤 다시 바빠질 때는 줄이지 않는다 | `crates/orbivisor-types/src/lb_autoscale.rs::average` `crates/orbivisor-types/src/lb_autoscale.rs::observe` | `crates/orbivisor-types/src/lb_autoscale.rs::scale_in_needs_every_metric_low_and_no_missing_sample` `crates/orbivisor-types/src/lb_autoscale.rs::scale_in_is_refused_when_the_rest_would_be_busy` | 시험 |
| 한 번에 복제 하나를 조정한다 | `crates/orbivisor-api/src/lb_autoscale.rs::step` `crates/orbivisor-api/src/lb_autoscale.rs::decide` `crates/orbivisor-types/src/lb_autoscale.rs::busy` `crates/orbivisor-api/src/lb_autoscale.rs::full` | `crates/orbivisor-api/tests/lb_autoscale.rs::max_clones_and_pause` `crates/orbivisor-api/tests/lb_autoscale.rs::scales_out_and_back_in` | 시험 |
| 상한에서 확장 판단이 나오면 처음 확인한 때를 남긴다 | `crates/orbivisor-api/src/lb_autoscale.rs::step` `crates/orbivisor-api/src/lb_autoscale.rs::decide` `crates/orbivisor-types/src/lb_autoscale.rs::LbAutoscaleState` `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-api/tests/lb_autoscale.rs::max_clones_and_pause` | 시험 |
| 최대 수 경보는 저장된 상한 표시를 읽는다 | `crates/orbivisor-types/src/alert/sdn.rs::evaluate` `crates/orbivisor-types/src/alert/sdn.rs::lb_autoscale_max` | — | 코드 |
| 리더는 멤버 수와 평균 사용률을 두 칸에 기록하고 사건은 한 번만 센다 | `crates/orbivisor-api/src/lb_autoscale.rs::world` `crates/orbivisor-api/src/lb_autoscale.rs::members` `crates/orbivisor-api/src/lb_autoscale.rs::scale_values` `crates/orbivisor-api/src/lb_autoscale.rs::step` `crates/orbivisor-api/src/lb_autoscale.rs::record` `crates/orbivisor-types/src/metrics.rs::LB_SCALE_FIELDS` `crates/orbivisord/src/metrics/store.rs::record_lb_scale` | — | 코드 |
| 실행을 확인한 복제만 멤버가 된다 | `crates/orbivisor-api/src/lb_autoscale.rs::prepare` `crates/orbivisor-api/src/lb_autoscale.rs::push` `crates/orbivisor-types/src/lb_autoscale.rs::effective_spec` `crates/orbivisor-types/src/load_balancer.rs::member_lists_mut` `crates/orbivisor-api/src/lb_autoscale.rs::members` | `crates/orbivisor-api/tests/lb_autoscale.rs::scales_out_and_back_in` `crates/orbivisor-types/src/lb_autoscale.rs::effective_spec_adds_clone_members_for_each_source_listener` `crates/orbivisor-types/src/lb_autoscale.rs::effective_spec_ignores_clones_not_in_service_or_without_autoscale` | 시험 |
| 축소할 때 먼저 트래픽에서 뺀다 | `crates/orbivisor-api/src/lb_autoscale.rs::shrink` `crates/orbivisor-api/src/lb_autoscale.rs::push` `crates/orbivisor-api/src/lb_autoscale.rs::stop_vm` `crates/orbivisor-api/src/lb_autoscale.rs::delete` | `crates/orbivisor-api/tests/lb_autoscale.rs::scales_out_and_back_in` | 시험 |
| 소유 관계가 달라진 자원은 보존한다 | `crates/orbivisor-api/src/lb_autoscale.rs::not_ours` `crates/orbivisor-api/src/lb_autoscale.rs::hold` `crates/orbivisor-api/src/lb_autoscale.rs::drop_detached` `crates/orbivisor-api/src/lb_autoscale.rs::delete` `crates/orbivisor-api/src/lb_autoscale.rs::made_by` | `crates/orbivisor-api/tests/lb_autoscale.rs::touched_clones_are_held_not_deleted` `crates/orbivisor-api/tests/lb_autoscale.rs::user_changes_are_respected` `crates/orbivisor-api/tests/lb_autoscale.rs::late_changes_are_respected` `crates/orbivisor-api/src/lb_autoscale.rs::only_volumes_of_the_clone_task_are_ours` | 시험 |
| 실패 후에는 재시도 간격을 늘린다 | `crates/orbivisor-api/src/lb_autoscale.rs::fail` `crates/orbivisor-api/src/lb_autoscale.rs::decide` `crates/orbivisor-api/src/lb_autoscale.rs::step` `crates/orbivisor-types/src/lb_autoscale.rs::push_event` | `crates/orbivisor-api/tests/lb_autoscale.rs::a_failed_clone_backs_off` `crates/orbivisor-types/src/lb_autoscale.rs::events_keep_the_newest` | 시험 |
| 설정 해제와 최대 수 0은 결과가 다르다 | `crates/orbivisor-api/src/load_balancers.rs::eases` `crates/orbivisor-api/src/load_balancers.rs::change_autoscale` `crates/orbivisor-api/src/load_balancers.rs::delete_load_balancer` `crates/orbivisor-api/src/lb_autoscale.rs::step` | `crates/orbivisor-api/tests/lb_autoscale.rs::turning_it_off_keeps_the_clones_as_members` `crates/orbivisor-api/tests/lb_autoscale.rs::max_clones_and_pause` `crates/orbivisor-api/tests/lb_autoscale.rs::a_deleted_source_does_not_lock_the_settings` | 시험 |
| 원본을 읽을 수 없으면 복제 상태를 숨긴다 | `crates/orbivisor-api/src/load_balancers.rs::hide_autoscale` `crates/orbivisor-api/src/load_balancers.rs::sees_source` `crates/orbivisor-api/src/load_balancers.rs::redact_json` | `crates/orbivisor-api/tests/lb_autoscale.rs::clones_are_hidden_from_users_who_cannot_see_the_source` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 시작 예약과 실행 중인 업그레이드를 구분했다. 예약만 있을 때의 동시 동작은 코드 대조다.

- **계보** — 계획 156에서 원본 선택과 문턱, 복제의 상태 관리, CLI와 웹 설정이 추가됐다. 계획 178-1에서 상한 표시와 경보, 리더의 지표 기록을 더했다. 178-2에서 HTTP 규칙으로 원본과 복제의 범위를 넓혔다.
- **문서와 코드의 차이** — 안내서 ‘자동 확장’에서 새 차이를 찾지 못했다.
- **시험이 없는 시나리오** — 규칙에만 있는 원본, 프록시 VM 거절, HTTP 규칙별 포트와 해제 시 조건 비교, 원본이 템플릿이거나 GPU를 사용함, 시작 지연, 오래 걸리는 종료, 원본 소실 후 상태 표시, 중도 일시정지, 리스너 상한, 디스크 삭제 중단, 감사 기록과 반복 실패의 전체 대기열은 코드로 확인했다. `max_clones_and_pause`는 상한 표시의 생성·해제를 본다. 최초 시각 유지, 상한 초과·0, 기능 미지원과 일시정지 시 표시의 처리, 경보 판정과 회차별 지표 쓰기는 직접 단언하지 않는다.
- **다루지 않는 것** — 프록시 VM과 최대 확장 시 규칙 크기 제한은 `lb-proxy`, 부하 분산기 자체의 권한·삭제·VIP는 `load-balancers`, 임시 스냅샷 복제는 `templates-clones`가 다룬다. 지표 조회와 모니터 탭은 `lb-metrics`, 권하는 규칙과 지속 시간은 `alert-defaults`, 울림과 해제는 `alerts`가 다룬다.
- **남은 의문**:
  - 결함 의심(`Q-923`) — 부하 분산기를 만들 때 `crates/orbivisor-api/src/load_balancers.rs::create_load_balancer`는 멤버 권한보다 먼저 `check_autoscale`을 부른다. `source` id로 찾은 VM에 `vm.clone`·`vm.config`를 검사할 때 `crates/orbivisor-api/src/authz/mod.rs::Authz::require`가 읽을 수 없는 VM의 저장된 이름을 404에 담을 수 있다. 멤버 검사 `require_members`는 요청한 id를 쓴다. 코드로 대조했고 실제 요청은 재현하지 않았다.
  - 실제 부하에서 기존 연결이 끝나는 시간은 확인하지 않았다.
