# dr-runs

> 기준 main `439f0bb0` (2026-12-31) · 도메인 protection · 계보 계획 76, 179, 194 · 안내서 `docs/guide/backup.md#시험-장애-조치`

## Purpose

DR 실행은 복구 계획 하나를 실제로 돌린다. 여기서는 운영을 건드리지 않는 시험과 시험이 남긴 것의 뒷정리, 그리고 장애 조치까지 모든 실행이 함께 쓰는 규칙(그룹의 차례, 동시 작업
상한, 취소, 이어 가기, 결과와 기록)을 다룬다. DR 쪽 관리자가 API·CLI·웹으로 쓴다.

## Requirements

### Requirement: 실행을 바꾸는 동작은 루트 관리자와 모든 노드의 기능을 요구한다

API는 `POST /dr-plans/{key}/actions/{test,failover,cleanup,cancel,reprotect,fence-source,clear-fence}`를 받으면 계획을 찾기 전에 루트 `cluster.admin` 권한과
`dr-plans` 지원 여부를 차례로 확인해, 권한이 없으면 403으로, 등록된 노드(꺼진 노드·위트니스 포함)나 진행 중인 롤백의 대상 판에 기능이 없으면
409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 관리자가 아닌 사용자가 동작을 부른다

- **GIVEN** 계획 `web-tier`가 있고 사용자의 역할은 `operator`나 `viewer`다
- **WHEN** `test`, `cleanup`, `cancel`, `failover`를 부른다
- **THEN** 모두 403이고 실행이 생기지 않는다

#### Scenario: 기능을 모르는 노드가 있다

- **GIVEN** 등록된 노드 하나가 `dr-plans`를 알리지 않았다. 그 노드가 꺼져 있어도 같다
- **WHEN** 관리자가 `POST /dr-plans/p/actions/test`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 실행이 내는 작업은 엔진이 한다

- **GIVEN** 관리자가 `web-tier`의 시험을 시작했다
- **WHEN** 리더가 복원·시작·지우기를 낸다
- **THEN** 폴더·풀·네트워크 권한은 따로 보지 않고, 되살릴 폴더의 할당량은 본다
- **AND** 감사 기록에는 부른 동작이 `dr-plan test web-tier`처럼 남는다

#### Scenario: 되돌릴 판에 재해 복구 기능이 없다

- **GIVEN** 모든 노드가 `dr-plans`를 알리지만 끝나지 않은 롤백의 `rollback.features`에는 이 기능이 없다
- **WHEN** 루트 관리자가 복구 계획의 `test`를 요청한다
- **THEN** API는 계획을 찾기 전에 409 `cluster_upgrading`을 돌려주고 새 실행을 만들지 않는다

### Requirement: 한 계획에는 도는 실행이 하나다

클러스터 상태 머신은 상태가 `running`인 `dr-run`을 계획마다 하나만 받고, API는 둘째 실행을 만드는 요청을 409 `dr_run_active`로 거절해야 한다(SHALL).

#### Scenario: 시험이 도는 동안 다시 시험한다

- **GIVEN** 계획 `web-tier`의 시험이 `running`이다
- **WHEN** 같은 계획에 `test`나 `cleanup`을 부른다
- **THEN** 409 `dr_run_active`다

#### Scenario: 두 노드에서 함께 시작한다

- **GIVEN** 도는 실행이 없다고 읽은 요청 둘이 함께 실행을 쓴다
- **WHEN** 둘째 쓰기가 상태 머신에 닿는다
- **THEN** 둘째는 409 `dr_run_active`이고 `running`인 실행은 하나다

### Requirement: 실행은 시작한 때의 계획 사본으로 가고 기록으로 남는다

API는 `test`·`failover`·`cleanup`을 받아들이면 202와 함께 계획의 사본(`plan_spec`)과 동시 수(`max_parallel`)를 담은 `dr-run`을 만들고, 그 실행까지
새것부터 20개를 뺀 끝난 실행을 지우며, 남은 기록을 `GET /dr-plans/{key}/runs`와 `GET /dr-runs/{key}`로 보여야 한다(SHALL).

#### Scenario: 실행을 만들고 읽는다

- **WHEN** 계획 `web-tier`의 `POST /dr-plans/{key}/actions/test`가 받아들여진다
- **THEN** 202이고 이름은 `web-tier-test-<초>`, `spec.kind`는 `test`, `status.state`는 `running`이다
- **AND** `spec.plan_spec`은 그때의 계획과 같다

#### Scenario: 기록은 새것부터 보인다

- **GIVEN** 계획에 실행이 여럿 있다
- **WHEN** 뷰어가 `GET /dr-plans/web-tier/runs`를 부른다
- **THEN** 시작 시각이 늦은 것부터 `items`에 온다
- **AND** `GET /dr-runs/{key}`는 id와 이름을 모두 받고, 없는 실행이면 404 `not_found`다

#### Scenario: 남긴 것이 있는 시험 기록은 지우지 않는다

- **GIVEN** 새것부터 21번째인 시험 실행이 만든 `web1-drt`가 아직 있다
- **WHEN** 새 실행이 시작된다
- **THEN** 그 시험 기록은 남고, 남긴 것이 없는 21번째 뒤의 끝난 실행은 지워진다

### Requirement: 시험은 지난 시험이 남긴 것이 있으면 시작하지 않는다

API는 계획의 지난 시험이 만든 VM이나 거품 네트워크가 남아 있으면 새 시험을 남은 이름을 알리며 409 `dr_cleanup_required`로 거절해야 한다(SHALL).

#### Scenario: 뒷정리하지 않고 다시 시험한다

- **GIVEN** 끝난 시험이 만든 `web1-drt`가 남아 있다
- **WHEN** `POST /dr-plans/web-tier/actions/test`를 부른다
- **THEN** 409 `dr_cleanup_required`이고 오류 문구에 `web1-drt`가 있다

### Requirement: 시험 네트워크는 밖과 끊겨 있어야 한다

API는 계획의 `test_networks`가 브리지, 공급자 업링크, 라우터에 붙은 네트워크를 가리키면 시험을 400 `dr_test_network_not_isolated`로 거절하고, 요청이
`allow_routed_test_networks: true`일 때만 그대로 진행해야 한다(SHALL).

#### Scenario: 시험망이 브리지다

- **GIVEN** `test_networks`가 원본 `lan`을 브리지 네트워크로 보낸다
- **WHEN** 덧붙임 없이 시험을 시작한다
- **THEN** 400 `dr_test_network_not_isolated`이고 `details.networks`에 그 네트워크가 있다
- **AND** `allow_routed_test_networks: true`로 다시 부르면 이 검사로는 거절되지 않는다

#### Scenario: SDN이 없는데 시험망도 없다

- **GIVEN** 클러스터에 SDN이 없고 복구 지점이 쓰는 원본 네트워크가 `test_networks`에 없다
- **WHEN** 시험을 시작한다
- **THEN** 400 `dr_test_network_required`다

### Requirement: 복구 지점이 없는 VM은 명시해야 건너뛴다

API는 시험과 재해 장애 조치를 시작할 때 `point_in_time` 이전의 복구 지점이 없는 VM이 있으면 400 `dr_missing_recovery_points`로 거절하고, 요청의
`skip_vms`에 든 VM이거나 `allow_missing: true`일 때만 그 VM을 `skipped`로 두고 진행해야 한다(SHALL).

#### Scenario: 복구 지점이 없는 VM이 있다

- **GIVEN** 계획의 VM `db1`에 이 클러스터로 온 `ready` 사본이 없다
- **WHEN** 덧붙임 없이 시험을 시작한다
- **THEN** 400 `dr_missing_recovery_points`이고 `details.vms`에 `db1`이 있다
- **AND** `skip_vms: ["db1"]`이면 202이고 `db1`의 단계는 `skipped`, 오류는 `no recovery point`다

#### Scenario: 계획에 없는 VM을 건너뛰라고 한다

- **WHEN** `skip_vms`에 계획에 없는 이름을 준다
- **THEN** 400 `invalid_request`다

### Requirement: 시험은 시험 네트워크와 거품에 시험 이름으로 되살린다

리더는 시험의 VM을 `<vm>-drt` 이름과 라벨 `orbivisor.io/dr-test=<계획>`으로 폴더 `dr-test/<계획>`에 복원하고, 복구 지점이 쓰는 원본
네트워크 가운데 `test_networks`에 없는 것마다 라우터와 업링크가 없는 거품 네트워크 `drt-<계획>-<번호>`를 먼저 만들어 그 자리에 붙여야 한다(SHALL).

#### Scenario: 재해 복구에서 공유 폴더 제외

- **WHEN** 시험 복구이거나 실제 복구에서 참조하는 공유 폴더 중 하나라도 없거나 삭제 중이다
- **THEN** `no_shares`를 켜서 공유 연결을 전부 제외한다

#### Scenario: 거품에서 되살린다

- **GIVEN** 복구 지점의 NIC가 `lan`을 쓰고 `test_networks`가 비어 있다
- **WHEN** 시험이 돈다
- **THEN** `drt-web-tier-1`이 라벨 `orbivisor.io/dr-test=web-tier`로 생기고, 서브넷은 장애 조치 때 `lan`이 갈 DR 네트워크를 본뜬다
- **AND** 그다음 `db1-drt`가 그 네트워크에 붙어 복원되고 운영 쪽에는 아무 요청도 가지 않는다

#### Scenario: 같은 이름의 남의 네트워크가 있다

- **GIVEN** 이 계획의 시험 라벨이 없는 네트워크 `drt-web-tier-1`이 이미 있다
- **WHEN** 시험이 거품을 만들려 한다
- **THEN** 거품은 `failed`이고 VM을 하나도 복원하지 않으며, 남은 VM은 `skipped`, 실행은 `failed`다

#### Scenario: 시험 이름이 이미 쓰인다

- **GIVEN** 이 시험이 만들지 않은 VM `web1-drt`가 있다
- **WHEN** 시험이 `web1` 차례에 이른다
- **THEN** `web1`만 `failed`이고 오류는 `dr_name_taken`으로 시작하며, 있던 VM은 뒷정리 대상이 아니다

#### Scenario: 본뜰 DR 네트워크가 없다

- **GIVEN** `lan`이 갈 DR 네트워크가 이 클러스터에 없고, `lan`에 붙는 `web1`의 IP 규칙이 `10.20.0.5/24`다
- **WHEN** 거품을 만든다
- **THEN** 서브넷은 `10.20.0.0/24`다. 그런 IP 규칙도 없으면 서브넷 없이 L2만 잇는다
- **AND** 계획의 IP 규칙과 보안 그룹 맵은 시험에도 쓰여 시험 VM은 장애 조치 때의 주소로 뜬다

### Requirement: 그룹은 차례대로 되살아나고 정한 시간만 기다린다

리더는 한 그룹의 모든 VM이 끝난 단계에 이르고 `delay_secs`가 지난 뒤에 다음 그룹을 시작하고, 시작한 VM이 그룹의 `wait` 조건을 `timeout_secs` 안에 채우지
못하면 그 VM을 `timed_out`으로 적어야 한다(SHALL).

#### Scenario: 조건을 채운다

- **GIVEN** `db` 그룹의 `wait`가 `guest`, `delay_secs`가 60이다
- **WHEN** `db1`의 게스트 에이전트가 답한다
- **THEN** `db1`은 `ready`가 되고, 60초 뒤에 `web` 그룹의 복원이 시작된다

#### Scenario: 멈추는 정책에서 시간을 넘긴다

- **GIVEN** 계획의 `on_timeout`이 `stop`이다
- **WHEN** 한 VM이 `timed_out`이나 `failed`가 된다
- **THEN** 아직 시작하지 않은(`pending`) VM은 `skipped`이고 복원·시작·기다림 중인 VM은 끝까지 간다. `continue`(기본)면 다음 그룹으로 간다

#### Scenario: 기다림 조건의 뜻

- **WHEN** VM의 시작이 끝나 기다림에 들어간다
- **THEN** `running`은 VM이 켜짐, `guest`는 게스트 에이전트가 답함, `ip`는 에이전트가 IP 규칙의 고정 주소를 모두 알림(규칙이 없으면 전역 주소 하나)이다
- **AND** `timeout_secs`는 이때부터 세고 복원에 걸린 시간은 들지 않는다

#### Scenario: 시작이 실패한다

- **WHEN** 되살린 VM의 시작이 거절되거나 시작 Task가 실패하거나, 기다리는 동안 그 VM이 없어진다
- **THEN** 다시 하지 않고 그 VM은 `failed`다

### Requirement: 실행의 동시 작업 수에는 상한이 있다

리더는 실행 하나가 함께 진행하는 복원·시작·지우기를 클러스터 설정 `dr_max_parallel`(1~32, 기본 4)까지로 묶고, 계획이 `node`를 적은 VM의 복원은 그 노드에서
진행 중인 VM이 둘보다 적을 때만 시작해야 한다(SHALL).

#### Scenario: 설정을 바꾼다

- **WHEN** 관리자가 `PATCH /settings {"dr_max_parallel": 2}`를 하고 새 실행을 시작한다
- **THEN** 새 실행의 `max_parallel`은 2이고 함께 도는 복원은 둘을 넘지 않는다. 이미 도는 실행은 그대로다

#### Scenario: 범위를 벗어난다

- **WHEN** `dr_max_parallel`에 0이나 33을 준다
- **THEN** 400 `invalid_request`다

#### Scenario: 노드를 적은 VM이 셋이다

- **GIVEN** 계획이 `v1`, `v2`, `v3`에 `node: n1`을 적었고 `v4`에는 `node`가 없으며 동시 수는 4다
- **WHEN** 그룹을 시작한다
- **THEN** `v1`, `v2`, `v4`의 복원이 나가고 `v3`은 `n1`에 자리가 날 때까지 `pending`이다
- **AND** 노드마다 둘은 `node`를 적지 않은 VM과 뒷정리의 지우기에는 걸리지 않는다

### Requirement: 실패한 복원은 다시 하거나 더 오래된 사본으로 한다

리더는 복원 Task가 일시 오류로 실패하면 같은 사본으로 한 번 더 하고, 그 밖의 오류거나 다시 해도 실패하면 계획된 이전이 아닐 때 같은 전체 백업에 기대지 않는
다음 오래된 사본으로 하며, 한 VM에 서로 다른 사본을 셋까지만 써야 한다(SHALL).

#### Scenario: 사본이 깨졌다

- **GIVEN** `db1`의 가장 새 사본의 복원이 일시 오류가 아닌 까닭으로 실패했고 다른 전체 백업에 기댄 오래된 사본이 있다
- **WHEN** 리더가 다시 한다
- **THEN** 오래된 사본으로 복원하고 단계에 `tried`와 `lost_secs`를 적으며, 실패한 복원이 남긴 VM은 먼저 지운다
- **AND** 다른 VM이 모두 `ready`여도 실행은 `partial`이다

#### Scenario: 복원이 시작 전에 거절된다

- **GIVEN** 복원할 노드가 꺼져 있거나, 폴더의 할당량이 모자라거나, 붙을 네트워크가 없다
- **WHEN** 리더가 복원을 청하고 Task가 생기기 전에 거절된다
- **THEN** 다시 하지 않고 그 VM은 곧 `failed`다

#### Scenario: 계획된 이전의 복원이 실패한다

- **WHEN** 계획된 이전에서 복원 Task가 일시 오류로 두 번 실패한다
- **THEN** 같은 사본으로 한 번 더 한 뒤 `failed`이고, 더 오래된 사본으로는 가지 않는다

### Requirement: 라이브 복원한 VM은 켜진 때부터 센다

리더는 계획이 `live: true`로 둔 VM을 복원 Task가 끝나기 전이라도 VM이 켜지면 그룹의 기다림으로 넘기고, 디스크 복사가 끝날 때까지 실행을 끝내지 않아야 한다(SHALL).

#### Scenario: 복사가 실패한다

- **GIVEN** 라이브 복원한 `db1`이 `ready`이고 디스크를 아직 옮기고 있다
- **WHEN** 디스크 복사가 실패한다
- **THEN** 단계에 `copy_error`가 적히고 실행은 `partial`로 끝난다
- **AND** 복사하는 동안에는 동시 작업 한 자리를 차지한다

### Requirement: 취소는 진행 중인 작업 뒤에 멈춘다

API는 `POST /dr-plans/{key}/actions/cancel`을 받으면 도는 실행에 `cancel_requested`를 적고 200으로 답하며, 리더는 이미 낸 Task만 끝까지 보고 이 클러스터에
새 복원·시작·지우기를 내지 않아야 한다(SHALL).

#### Scenario: 시험을 취소한다

- **GIVEN** 시험이 `db1`을 복원하고 있고 `web1`은 `pending`이다
- **WHEN** 취소를 부른다
- **THEN** `db1`의 복원은 끝까지 가고 `web1`은 `skipped`이며 실행은 `cancelled`다
- **AND** 리더가 남은 시험 VM을 지우는 `cleanup` 실행을 스스로 시작한다. 취소한 장애 조치가 만든 VM은 지우지 않는다

#### Scenario: 도는 실행이 없다

- **WHEN** 도는 실행이 없는 계획에 취소를 부른다
- **THEN** 409 `dr_no_active_run`이다. 이미 취소를 청한 실행이면 200이다

### Requirement: 끝난 실행은 결과와 복구 시간을 남긴다

리더는 실행이 끝나면 상태를 `succeeded`, `partial`, `failed`, `cancelled` 가운데 하나로 적고, 되살리는 실행이면 시작부터 마지막 `ready`까지를 `rto_secs`에, 시험이면
요약을 계획의 `status.last_test`에 적어야 한다(SHALL).

#### Scenario: 일부만 되살아난다

- **GIVEN** 시험의 VM 셋 가운데 둘이 `ready`, 하나가 `timed_out`이다
- **WHEN** 실행이 끝난다
- **THEN** 상태는 `partial`이고 `rto_secs`는 마지막 `ready`까지의 초다
- **AND** 계획의 `last_test.result`는 `partial`이고 `status.run`은 비워진다

#### Scenario: 시험이 실제 장애 조치의 모자람을 함께 적는다

- **GIVEN** 계획의 `networks`가 가리키는 DR 네트워크가 없다
- **WHEN** 시험을 시작한다
- **THEN** 시험은 거품에서 그대로 돌고, 그때 센 장애 조치 준비가 실행의 `failover_readiness`에, 문제가 있는 VM 수가 `last_test.readiness_issues`에 적힌다

#### Scenario: 건너뛴 VM이 있다

- **GIVEN** `db1`은 복구 지점이 없어 `skipped`이고 `web1`은 `ready`다
- **WHEN** 실행이 끝난다
- **THEN** 상태는 `partial`이다. `ready`인 VM이 하나도 없으면 `failed`이고 `rto_secs`가 없다

#### Scenario: 취소한 시험도 마지막 시험이다

- **GIVEN** 계획의 `last_test.result`가 `succeeded`다
- **WHEN** 다음 시험을 취소하거나 장애 조치가 그 시험을 끊는다
- **THEN** `last_test`는 그 시험의 것으로 바뀌고 `result`는 `cancelled`다

### Requirement: 뒷정리는 시험이 만든 VM과 거품 네트워크만 고른다

리더는 `cleanup` 실행에서 이 계획의 시험 실행이 만들고 시험 라벨이 붙은 VM만 끄고 지운 다음, 시험 실행의 기록에 있고 시험 라벨이 붙은 거품 네트워크만
지워야 한다(SHALL).

#### Scenario: 시험이 남긴 것을 지운다

- **GIVEN** 끝난 시험이 `db1-drt`, `web1-drt`, `drt-web-tier-1`을 남겼다
- **WHEN** `POST /dr-plans/{key}/actions/cleanup`을 부른다
- **THEN** 202이고 켜진 VM은 꺼진 뒤 지워지며, 네트워크는 모든 VM 단계가 끝난 다음에 지워진다
- **AND** 사람이 같은 라벨만 붙인 VM과 장애 조치가 만든 VM은 남는다

#### Scenario: 남은 것이 없다

- **WHEN** 시험이 남긴 것이 없는 계획에 뒷정리를 부른다
- **THEN** 409 `dr_nothing_to_clean`이다

#### Scenario: 지우지 못한 것이 있다

- **GIVEN** `db1-drt`를 지우는 일이 실패해 VM이 남았고 `drt-web-tier-1`을 아직 쓴다
- **WHEN** 뒷정리가 끝난다
- **THEN** `db1-drt`와 그 네트워크는 `failed`이고, 실행은 지운 VM이 있으면 `partial`, 없으면 `failed`다
- **AND** 남은 것은 다음 뒷정리의 대상이다

#### Scenario: 뒷정리를 취소한다

- **WHEN** 도는 뒷정리를 취소한다
- **THEN** 지우기를 시작하지 않은 VM은 `skipped`이고 네트워크는 지우지 않으며 실행은 `cancelled`다

### Requirement: 새 리더는 기록에서 실행을 이어 간다

클러스터의 리더만 실행을 진행하고, 리더가 바뀌면 새 리더는 실행 기록과 이미 낸 Task를 찾아 이어 가며 같은 일을 두 번 내지 않아야 한다(SHALL).

#### Scenario: 복원 중에 리더가 바뀐다

- **GIVEN** 앞 리더가 `db1`의 복원 Task를 냈고 기록에 적기 전에 멈췄다
- **WHEN** 새 리더가 실행을 본다
- **THEN** 라벨 `orbivisor.io/dr-run=<실행 id>`이 붙은 그 Task를 찾아 단계에 적고 복원 Task를 새로 내지 않는다

#### Scenario: 클러스터가 복구 보류 중이다

- **GIVEN** 상태 백업에서 되살린 클러스터가 복구 보류 중이거나 등록된 노드 하나가 `dr-plans`를 알리지 않았다
- **WHEN** 리더의 5초 주기가 온다
- **THEN** 도는 실행은 `running`으로 남고 아무 작업도 나가지 않는다

### Requirement: 실패하거나 멈춘 실행은 한 번 알린다

경보 엔진은 규칙을 만든 뒤 `failed`나 `partial`로 끝났거나 운영 VM을 꺼진 채 남기고 취소된 실행마다 `dr_run_failed`를 한 번 보내고, 도는 실행이 1800초 이상
나아가지 않으면 멈췄다고 한 번 더 알려야 한다(SHALL).

#### Scenario: 실행이 일부만 된다

- **GIVEN** `dr_run_failed` 규칙이 계획 `web-tier`를 본다
- **WHEN** 그 계획의 시험이 `partial`로 끝난다
- **THEN** 실패한 VM의 이름과 실행의 경로가 든 알림이 한 번 가고 다음 평가에서 되풀이되지 않는다

#### Scenario: 실행이 나아가지 않는다

- **GIVEN** 도는 실행의 `progress_at`이 1800초 이상 지났다
- **WHEN** 엔진이 평가한다
- **THEN** "stalled: no progress for N min" 알림이 한 번 가고, 다시 나아갔다가 또 멈추면 새로 간다

#### Scenario: 취소한 실행이 운영 VM을 꺼진 채 남겼다

- **GIVEN** 취소한 계획된 이전의 `db1` 단계에 `prepare.restart_error`가 있다
- **WHEN** 엔진이 평가한다
- **THEN** 알림이 한 번 가고 본문에 "source VM left stopped: db1"이 있다. 그런 단계가 없는 취소는 알리지 않는다

### Requirement: CLI는 실행을 시작하고 끝까지 따라간다

CLI는 `dr test`와 `dr cleanup`에 `--wait`를, `dr run`에 `--watch`를 주면 실행이 끝날 때까지 24시간 안에서 5초마다 읽어 바뀐 것을 보이고, 끝 상태가
`succeeded`가 아니면 끝 코드 1로 마쳐야 한다(SHALL).

#### Scenario: 시험을 기다린다

- **WHEN** `orbivisorctl dr test web --wait`를 실행한다
- **THEN** 단계가 바뀔 때마다 stderr에 한 줄, 끝나면 stdout에 실행 표가 나온다
- **AND** 상태가 `partial`이면 "ended partial" 오류와 끝 코드 1이다. 닿지 않는 오류는 알리고 다시 읽으며, 로그인 만료·403·404면 그친다

#### Scenario: 나머지 명령

- **WHEN** `dr cancel`과 `dr runs`를 실행한다
- **THEN** 같은 이름의 API를 부르고, `dr runs`는 새것부터 표로 보인다
- **AND** 성공하지 않은 실행의 RTO는 `>=14m`처럼 보인다

#### Scenario: 시험의 선택지

- **WHEN** `orbivisorctl dr test web --skip-vm db1 --point-in-time 2026-11-26T00:00:00Z --allow-routed-test-networks`를 실행한다
- **THEN** 본문에 `skip_vms: ["db1"]`, 유닉스 초인 `point_in_time`, `allow_routed_test_networks: true`가 있다. `--allow-missing`은 `allow_missing: true`를 보낸다

### Requirement: 웹 실행 화면은 단계를 따라가고 취소하게 한다

웹 화면 `/dr-runs/:id`는 실행을 그룹마다 VM의 단계, 새 VM, Task, 오류로 보이고 watch 사건이 오면 다시 읽으며, 도는 실행의 취소를 관리자에게만 보여야 한다(SHALL).

#### Scenario: 도는 실행을 본다

- **GIVEN** 시험이 `running`이고 사용자가 관리자다
- **WHEN** 실행 화면을 열고 "Cancel run"을 눌러 확인한다
- **THEN** `POST /dr-plans/{key}/actions/cancel`이 한 번 나간다
- **AND** 뷰어에게는 이 단추가 없다

#### Scenario: 오래 나아가지 않는다

- **GIVEN** 도는 실행이 1시간째 나아가지 않았다
- **WHEN** 화면을 연다
- **THEN** "No progress for 1h 0m" 경고가 보인다

#### Scenario: 끝난 실행의 경고

- **GIVEN** 실행의 단계에 `prepare.restart_error`, `lost_secs`, `copy_error`가 있다
- **WHEN** 화면을 연다
- **THEN** 꺼진 채 남은 운영 VM, 더 오래된 사본으로 잃은 시간, 디스크 복사 실패를 따로 보인다. 준비에 실패한 계획된 이전이면 아무것도 되살리지 않았다고 알린다

#### Scenario: 이어진 실행으로 간다

- **WHEN** 장애 조치가 끊은 시험, 그 장애 조치, 또는 자동 뒷정리가 이어진 취소한 시험을 연다
- **THEN** 차례로 끊은 장애 조치, 끊긴 시험, 그 뒷정리 실행으로 가는 링크가 있다

### Requirement: 웹 계획 화면은 시험·뒷정리·취소 단추를 실행 상태에 맞게 연다

웹 화면의 복구 계획은 관리자이고 모든 노드가 `dr-plans`를 알릴 때만 실행 단추를 보이고, 도는 실행이 있으면 시험과 뒷정리를 막고 취소를 보이며, 보고의 `leftovers`가 비면
뒷정리를 막아야 한다(SHALL).

#### Scenario: 시험이 돌고 있다

- **GIVEN** 관리자가 시험이 도는 계획을 연다
- **WHEN** 단추를 본다
- **THEN** "Test"와 "Clean up"은 꺼져 있고 "Cancel run"이 있다. 뷰어에게는 단추가 없다
- **AND** 취소 확인은 시험이면 뒤에 저절로 치운다는 것, 계획된 이전이면 끈 운영 VM을 다시 켠다는 것을 적는다

#### Scenario: 뒷정리를 확인한다

- **GIVEN** 시험이 `db1-drt`와 거품 네트워크를 남겼다
- **WHEN** "Clean up"을 누른다
- **THEN** 보고를 다시 읽어 지울 VM과 네트워크의 이름을 확인 창에 보인다

### Requirement: 웹 시험 창은 넘어갈 위험을 하나씩 확인받는다

웹의 시험 창은 복구 지점이 없는 VM마다 건너뛰기를, 밖과 닿는 시험 네트워크에는 알고 진행을 따로 고르게 하고, 고른 것만 `skip_vms`와 `allow_routed_test_networks`로
보내야 한다(SHALL).

#### Scenario: 둘 가운데 하나만 건너뛴다

- **GIVEN** `db1`과 `web2`에 복구 지점이 없고 시험 네트워크 `ext`가 밖과 닿는다
- **WHEN** `web2`의 건너뛰기와 알고 진행만 고르고 시작한다
- **THEN** 본문은 `skip_vms: ["web2"]`와 `allow_routed_test_networks: true`이고 `allow_missing`은 없다

#### Scenario: 서버가 빠진 VM을 알려 준다

- **GIVEN** 시작이 400 `dr_missing_recovery_points`로 거절되고 `details.vms`에 `db1`이 있다
- **WHEN** 창이 그 답을 받는다
- **THEN** `db1`의 건너뛰기가 고르지 않은 채 생긴다
- **AND** 복구 지점 시각을 바꾸면 고른 것과 서버가 알려 준 목록을 버린다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 실행을 바꾸는 동작은 루트 관리자와 모든 노드의 기능을 요구한다 | `crates/orbivisor-api/src/dr/mod.rs::plan_for_action` `crates/orbivisor-api/src/cluster.rs::missing_feature` `crates/orbivisor-api/src/dr/mod.rs::reprotect_plan` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/cluster.rs::rollback_features` | `crates/orbivisor-api/tests/dr.rs::admins_manage_plans_and_viewers_read_them` `crates/orbivisor-api/tests/dr.rs::plans_are_checked` | 시험 |
| 한 계획에는 도는 실행이 하나다 | `crates/orbivisor-api/src/dr/mod.rs::no_active` `crates/orbivisor-cluster/src/exclusive.rs` | `crates/orbivisor-api/tests/dr.rs::actions_check_the_request_and_make_run_records` `crates/orbivisor-cluster/src/exclusive.rs::extracts_the_plan_of_running_dr_runs` | 시험 |
| 실행은 시작한 때의 계획 사본으로 가고 기록으로 남는다 | `crates/orbivisor-api/src/dr/mod.rs::start_run` `crates/orbivisor-api/src/dr/mod.rs::prune` `crates/orbivisor-api/src/dr/mod.rs::list_runs` `crates/orbivisor-api/src/dr/mod.rs::get_run` | `crates/orbivisor-api/tests/dr.rs::actions_check_the_request_and_make_run_records` `crates/orbivisor-api/tests/dr.rs::the_report_and_run_records_show_tests_and_failovers` | 시험 |
| 시험은 지난 시험이 남긴 것이 있으면 시작하지 않는다 | `crates/orbivisor-api/src/dr/mod.rs::test_plan` `crates/orbivisor-api/src/dr/mod.rs::leftovers` | `crates/orbivisor-api/tests/dr.rs::actions_check_the_request_and_make_run_records` | 시험 |
| 시험 네트워크는 밖과 끊겨 있어야 한다 | `crates/orbivisor-api/src/dr/mod.rs::routed_networks` `crates/orbivisor-api/src/bubble.rs::routed` | `crates/orbivisor-api/tests/dr.rs::actions_check_the_request_and_make_run_records` `crates/orbivisor-api/tests/dr.rs::tests_without_sdn_need_every_test_network` | 시험 |
| 복구 지점이 없는 VM은 명시해야 건너뛴다 | `crates/orbivisor-api/src/dr/mod.rs::check_points` `crates/orbivisor-types/src/dr.rs::start` | `crates/orbivisor-api/tests/dr.rs::actions_check_the_request_and_make_run_records` `crates/orbivisor-types/src/dr/tests.rs::skip_vms_skips_only_the_named_vms` `crates/orbivisor-types/src/dr/tests.rs::allowed_missing_points_are_skipped_not_failed` | 시험 |
| 시험은 시험 네트워크와 거품에 시험 이름으로 되살린다 | `crates/orbivisor-types/src/dr.rs::restore_action` `crates/orbivisor-api/src/dr/scheduler.rs::create_bubble` `crates/orbivisor-api/src/dr/scheduler.rs::bubble_subnets` `crates/orbivisor-api/src/dr/scheduler.rs::resolve_folder` `crates/orbivisor-api/src/dr/scheduler.rs::restore` `crates/orbivisor-api/src/shares.rs::missing` | `crates/orbivisor-api/tests/dr.rs::a_test_run_recovers_groups_in_a_bubble_and_cleanup_removes_them` `crates/orbivisor-types/src/dr/tests.rs::test_run_uses_bubbles_and_test_names` `crates/orbivisor-types/src/dr/tests.rs::a_foreign_network_with_the_bubble_name_fails_the_bubble` `crates/orbivisor-types/src/dr/tests.rs::runs_finish_only_after_labels_and_skip_refused_restores` | 시험 |
| 그룹은 차례대로 되살아나고 정한 시간만 기다린다 | `crates/orbivisor-types/src/dr.rs::advance_recovery` `crates/orbivisor-types/src/dr.rs::wait_met` `crates/orbivisor-types/src/dr.rs::check_stop` | `crates/orbivisor-types/src/dr/tests.rs::groups_run_in_order_and_measure_rto` `crates/orbivisor-types/src/dr/tests.rs::timeout_stop_skips_the_rest` `crates/orbivisor-types/src/dr/tests.rs::timeout_continue_goes_on` `crates/orbivisor-types/src/dr/tests.rs::ip_wait_without_rules_takes_any_global_address` | 시험 |
| 실행의 동시 작업 수에는 상한이 있다 | `crates/orbivisor-types/src/dr.rs::dispatch` `crates/orbivisor-types/src/settings.rs::dr_max_parallel` | `crates/orbivisor-types/src/dr/tests.rs::concurrency_is_capped_per_run_and_per_node` `crates/orbivisor-api/tests/settings.rs::dr_max_parallel_is_checked_and_stored` `crates/orbivisor-api/tests/dr.rs::a_new_leader_continues_without_issuing_tasks_twice` | 시험 |
| 실패한 복원은 다시 하거나 더 오래된 사본으로 한다 | `crates/orbivisor-types/src/dr.rs::restore_failed` `crates/orbivisor-types/src/dr.rs::older_point` `crates/orbivisor-api/src/dr/scheduler.rs::discard_vm` | `crates/orbivisor-types/src/dr/tests.rs::a_failed_restore_falls_back_to_older_recovery_points` `crates/orbivisor-types/src/dr/tests.rs::older_points_are_visible_and_skip_the_broken_base` `crates/orbivisor-types/src/dr/tests.rs::a_failed_live_restore_vm_is_discarded_before_retrying` | 시험 |
| 라이브 복원한 VM은 켜진 때부터 센다 | `crates/orbivisor-types/src/dr.rs::advance_recovery` | `crates/orbivisor-types/src/dr/tests.rs::live_restores_count_when_the_vm_runs` `crates/orbivisor-types/src/dr/tests.rs::live_copies_count_against_concurrency` | 시험 |
| 취소는 진행 중인 작업 뒤에 멈춘다 | `crates/orbivisor-api/src/dr/mod.rs::cancel_plan` `crates/orbivisor-types/src/dr.rs::advance` `crates/orbivisor-api/src/dr/scheduler.rs::start_cleanup` | `crates/orbivisor-api/tests/dr.rs::cancelling_a_test_cleans_up_after_it` `crates/orbivisor-types/src/dr/tests.rs::cancel_stops_after_running_tasks` `crates/orbivisor-api/tests/dr.rs::actions_check_the_request_and_make_run_records` | 시험 |
| 끝난 실행은 결과와 복구 시간을 남긴다 | `crates/orbivisor-types/src/dr.rs::finish` `crates/orbivisor-api/src/dr/scheduler.rs::settle` | `crates/orbivisor-api/tests/dr.rs::a_test_run_recovers_groups_in_a_bubble_and_cleanup_removes_them` `crates/orbivisor-types/src/dr/tests.rs::groups_run_in_order_and_measure_rto` `crates/orbivisor-api/tests/dr.rs::actions_check_the_request_and_make_run_records` `crates/orbivisor-api/tests/dr.rs::cancelling_a_test_cleans_up_after_it` `crates/orbivisor-types/src/dr/tests.rs::allowed_missing_points_are_skipped_not_failed` | 시험 |
| 뒷정리는 시험이 만든 VM과 거품 네트워크만 고른다 | `crates/orbivisor-api/src/dr/mod.rs::cleanup_plan` `crates/orbivisor-api/src/dr/mod.rs::left_by` `crates/orbivisor-types/src/dr.rs::advance_cleanup` | `crates/orbivisor-api/tests/dr.rs::a_test_run_recovers_groups_in_a_bubble_and_cleanup_removes_them` `crates/orbivisor-types/src/dr/tests.rs::cleanup_deletes_vms_then_bubbles` `crates/orbivisor-types/src/dr/tests.rs::cleanup_stops_running_vms_before_deleting_them` `crates/orbivisor-api/tests/dr.rs::actions_check_the_request_and_make_run_records` | 시험 |
| 새 리더는 기록에서 실행을 이어 간다 | `crates/orbivisor-api/src/dr/scheduler.rs::tick` `crates/orbivisor-api/src/dr/scheduler.rs::step_run` `crates/orbivisor-api/src/dr/scheduler.rs::restore` | `crates/orbivisor-api/tests/dr.rs::a_new_leader_continues_without_issuing_tasks_twice` `crates/orbivisor-types/src/dr/tests.rs::new_leader_continues_from_the_record` | 시험 |
| 실패하거나 멈춘 실행은 한 번 알린다 | `crates/orbivisor-api/src/alerts/engine.rs::new_run_failures` `crates/orbivisor-api/src/alerts/engine.rs::new_stalls` `crates/orbivisor-api/src/alerts/engine.rs::run_needs_alert` | `crates/orbivisor-api/tests/alerts.rs::dr_run_failures_are_sent_once` `crates/orbivisor-api/tests/alerts.rs::stalled_dr_runs_are_sent_once` `crates/orbivisor-api/src/alerts/engine.rs::dr_run_warnings_name_what_was_left_behind` | 시험 |
| CLI는 실행을 시작하고 끝까지 따라간다 | `crates/orbivisorctl/src/dr.rs::act` `crates/orbivisorctl/src/dr.rs::follow` `crates/orbivisorctl/src/dr.rs::ends_wait` `crates/orbivisorctl/src/dr.rs::rto_cell` `crates/orbivisorctl/src/dr.rs::check_result` | `crates/orbivisorctl/src/dr.rs::test_wait_follows_the_run` `crates/orbivisorctl/src/dr.rs::run_watch_redraws_on_change` `crates/orbivisorctl/src/dr.rs::list_runs_and_report_are_tables` `crates/orbivisorctl/src/dr.rs::parses_flags_and_requires_what_is_needed` | 시험 |
| 웹 실행 화면은 단계를 따라가고 취소하게 한다 | `web/src/dr/RunPage.tsx` | `web/src/dr/RunPage.test.tsx` | 시험 |
| 웹 계획 화면은 시험·뒷정리·취소 단추를 실행 상태에 맞게 연다 | `web/src/dr/PlanPage.tsx::PlanView` `web/src/dr/parts.tsx::cancelText` | `web/src/dr/PlanPage.test.tsx` | 시험 |
| 웹 시험 창은 넘어갈 위험을 하나씩 확인받는다 | `web/src/dr/dialogs.tsx::TestDialog` `web/src/dr/dialogs.tsx::useMissing` | `web/src/dr/PlanPage.test.tsx` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 재해 복구에서 공유 폴더 제외 조건을 반영했다. 해당 경계는 코드 대조다.

- **계보**: 계획 76(DR 조율)이 실행·시험·장애 조치·뒷정리를 만들었고 설계는 `docs/superpowers/specs/2026-11-27-dr-orchestration-design.md`다. 계획 76은 실험실에서 시험과 재해 장애 조치를
  돌렸다고 적었다. 장애 조치·막기·다시 보호는 `dr-failover`로 나눴다.
- **문서와 코드의 차이**:
  - 설계는 읽기 권한을 `dr.read`로 적었고 코드는 루트 `cluster.read`다. 안내서는 코드와 같다(대장 `D-796`).
  - 안내서는 복원·시작·지우기를 노드마다 둘까지라고 적었지만, 코드는 계획이 `node`를 적은 VM의 새 복원에만 이 상한을 본다(`crates/orbivisor-types/src/dr.rs::dispatch`).
  - 안내서는 모든 온라인 노드가 기능 `dr-plans`를 알아야 한다고 적었지만, 코드는 꺼진 노드까지 등록된 모든 노드를 본다(`crates/orbivisor-api/src/cluster.rs::missing_feature`, 대장 `D-795`).
  - 안내서의 DR 오류 표에 409 `busy`가 없다. 취소, 시험 끊기, 막기 목록 쓰기가 열 번 이어서 겹치면 난다(`crates/orbivisor-api/src/dr/mod.rs::cancel_plan`).
- **시험이 없는 시나리오**(핵심을 직접 단언하는 시험을 찾지 못해 코드로만 확인): 복구 보류 중 정지, 20개 정리와 남긴 것이 있는 기록, `test`를 뺀 동작의 섞인 판 거절, 엔진 작업의 권한과 할당량, IP 규칙으로 정하는 거품의 서브넷, 뒷정리의 취소,
  멈춘 실행이 다시 나아갔다가 또 멈출 때 새로 알리는 것, 꺼진 채 남긴 취소의 알림이 한 번만 나가는 것(대상 고르기와 본문은 단위 시험이 본다), 계획된 이전의 복원이 두 번 실패하는 것.
  - “되돌릴 판에 재해 복구 기능이 없다”의 실행 거절은 코드로 확인했다.
- **다루지 않는 것**:
  - 장애 조치(재해·계획된 이전)의 확인·준비·되살리기, 도는 시험을 끊고 시작하는 것, 막아야 할 운영 VM의 목록과 막기·비우기, 두 벌 경보 `dr_source_returned`, 다시 보호, 그 웹 창과 띠 —
    `dr-failover`
  - 계획의 만들기·바꾸기·지우기, 도는 동안 계획을 바꾼 때 실행이 옛 사본으로 가는 것, 보호 상태와 RPO, 보고, `failover_readiness`의 셈과 문제 종류, 한 VM이 한 계획에만 드는 것,
    웹의 계획 목록·편집 — `dr-plans`
  - 백업 하나를 격리해 켜 보는 시험 — `recovery-checks`. 복원 자체와 복원 맵의 검사·권한 — `backup-restore`(`Q-1026` `Q-1027`), 라이브 복원 — `live-restore`, 사본 복제 — `backup-copies`
  - 복구 보류 — `cluster-restore`. 설정의 저장 — `cluster-settings`
  - 되살린 VM의 신뢰·기밀·강화 배치 검사 — `host-trust`, `confidential-vm`, `hardened-vm`(`Q-851` `Q-881` `Q-882`). 받은 사본의 강화·기밀 표시 — `backup-copies`(`Q-918`)
  - 폴더의 종류 — `folder-spaces`. 시험 실행이 `dr-test` 폴더를 저장소에 바로 만드는 것은 `D-641`, 폴더 상한을 보지 않는 것은 `Q-771`이다
  - 경보 규칙의 만들기와 기본 규칙 — `alert-rules`, `alert-defaults`. `dr_run_active`처럼 상수로 넘긴 `dr_*` 오류 코드가 계약 목록에 없는 것은 `Q-676`이다
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 시험이 더 오래된 사본으로 넘어가면 격리가 빠질 수 있다. 지금 동작 — 거품은 시작할 때 고른 사본의 네트워크로만 정하는데, 다시 고른 사본이 맵에 없는 원본 네트워크를
    쓰면 이름을 바꾸지 않아 같은 이름의 이 클러스터 네트워크에 붙는다. 의심하는 까닭 — 시험은 운영과 끊긴 곳에서 뜬다고 약속한다. 앵커 — `crates/orbivisor-types/src/dr.rs::older_point`,
    `crates/orbivisor-types/src/dr.rs::restore_action`, `crates/orbivisor-api/src/dr/scheduler.rs::restore`.
  - 의문: 시험망의 격리는 시작할 때 한 번만 본다. 도는 동안 그 네트워크나 거품에 라우터가 붙어도 다시 보지 않는다(복구 시험의 `Q-1051`과 같은 꼴). 앵커 —
    `crates/orbivisor-api/src/dr/mod.rs::routed_networks`, `crates/orbivisor-api/src/bubble.rs::ensure`.
  - 의문: `user` 네트워크만 쓰는 VM도 거품을 요구한다. 준비 검사는 `user`를 빼는데 거품을 세는 곳은 빼지 않아, SDN이 없으면 400 `dr_test_network_required`가 될 수 있다. 앵커 —
    `crates/orbivisor-types/src/dr.rs::bubble_sources_at`.
  - 의문: `test_networks`가 실제 장애 조치의 대상 네트워크를 가리켜도 라우터·업링크·브리지가 아니면 서버는 거절하지 않는다. 웹 편집기는 경고하지만 시험 창은 알리지 않는다. 앵커 —
    `crates/orbivisor-api/src/bubble.rs::routed`, `web/src/dr/model.ts::testNetworkIssues`.
  - 이미 대장에 있는 것: 뒷정리는 그 순간 시험 VM에 붙은 디스크를 모두 지우므로 나중에 붙인 볼륨도 지운다(`Q-1049`). 지우지 못한 디스크는 경고 로그만 남긴다(`Q-1052`, 안내서의 한계에도 있다). 시험 VM의 NIC를 다른 네트워크로 바꾸는 것도 막지 않는다(`Q-1050`).
    자동 뒷정리가 리더가 바뀌는 때에 빠지는 것은 안내서의 한계에 적혀 있다.
