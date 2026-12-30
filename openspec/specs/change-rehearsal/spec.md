# change-rehearsal

> 기준 main `a4202cbb` (2026-12-30) · 도메인 network · 계보 계획 180 · 안내서 `docs/guide/flows.md#저장하기-전에-미리-보기`

## Purpose

운영자는 라우터·유동 IP·부하 분산기·보안 그룹을 바꾸거나 노드를 끄기 전에 변경을 한꺼번에 예행한다.
지난 통신 기록을 변경 전후의 경로와 견주어 끊길 통신과 다시 연결할 통신을 구별하고, 옮겨지거나 멈출 VM과 확인하지 못한 범위를 함께 본다.

## Requirements

### Requirement: 사본에 변경을 차례로 쌓아 끝 상태와 견준다

API는 `POST /rehearsals`의 `changes`를 요청 순서대로 사본에 반영해 시작할 때 읽은 `revision`과 변경 전후의 차이를 200으로 돌려주고 실제 리소스를 바꾸거나 Task를 만들지 않아야 한다(SHALL).

#### Scenario: 유동 IP를 먼저 뗀다

- **GIVEN** 라우터 `r1`을 통해 VM `web`에 유동 IP `f1`이 붙어 있고 밖과 주고받는 TCP 443 흐름이 한 줄씩 있다
- **WHEN** `floating_ip`에서 `f1`의 `target`을 뺀 스펙을 주고 이어 `router`에서 `r1`의 `external`을 뺀 스펙을 준다
- **THEN** `refused`는 빈 배열이고 `cut`은 두 줄이다
- **AND** 다른 쓰기가 없으면 클러스터 리비전은 그대로다

### Requirement: 예행의 감사 설명에 변경 내용을 요약한다

API는 변경 수와 기간 검사를 통과하면 감사 설명에 변경 수, 종류와 이름 또는 노드 키를 적고 보안 그룹은 그룹 이름과 NIC 수만 적어 스펙 본문을 싣지 않아야 한다(SHALL).

#### Scenario: 그룹 규칙과 NIC를 함께 바꾼다

- **WHEN** 그룹 `closed`의 규칙을 바꾸고 NIC 하나에 거는 `security_groups`를 보낸다
- **THEN** 감사 설명은 `rehearse 1 change(s): security groups ["closed"] (1 NICs)`다

### Requirement: 흐름 관측 기능을 지원하는 클러스터에서만 예행한다

API는 위트니스를 포함해 `flow-observe`를 알리지 않은 노드가 있거나 진행 중인 롤백의 대상 판이 이 기능을 모르면 예행 전체를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 노드만 끄는 요청

- **GIVEN** 노드 한 대의 `status.features`에 `flow-observe`가 없다
- **WHEN** `{"changes":[{"node_off":{"node":"svc02"}}]}`를 보낸다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 변경 수와 조회 기간을 제한한다

API는 변경 1~16개, 보안 그룹 변경 전체에서 그룹 64개와 NIC 5,000개 이하, 유닉스 초로 시작이 끝보다 이르고 길이가 90일 이하이며 끝이 현재 시각에서 60초 뒤를 넘지 않는 `window`만 받고 기간을 생략하면 최근 7일을 써야 한다(SHALL).

#### Scenario: 요청에 정의하지 않은 필드가 있다

- **WHEN** 요청 최상위나 `node_off`·`router`·`floating_ip`·`load_balancer` 변경 자체에 알 수 없는 필드를 넣는다
- **THEN** 본문을 읽을 때 400 `invalid_request`로 거절하고 예행 처리기의 기능 검사까지 가지 않는다

#### Scenario: 같은 이름을 합치기 전의 수로 검사한다

- **WHEN** `changes`가 0개·17개이거나 두 `security_groups`에 NIC를 2,501개씩 넣어 보낸다
- **THEN** 400 `invalid_request`이고 NIC의 VM을 찾기 전에 거절한다

#### Scenario: 기간 경계

- **WHEN** 길이 91일인 기간이나 `from`과 `to`가 같은 기간, 끝이 현재보다 61초 뒤인 기간을 보낸다
- **THEN** 400 `invalid_request`다
- **AND** 현재가 1,000,000초일 때 기간을 생략한 정상 요청의 `window`는 `{"from":395200,"to":1000000}`이다

### Requirement: 예행과 시뮬레이션은 노드마다 두 자리와 실행 제한 시간을 둔다

API는 같은 노드의 `POST /simulate`와 두 자리를 함께 쓰고 자리가 없으면 곧바로 429 `simulation_busy`로, 실행 시간이 30초를 넘겨 시간 제한에 걸리면 503 `simulation_timeout`으로 답해야 한다(SHALL).

#### Scenario: 이미 두 요청이 계산 중이다

- **GIVEN** 한 노드에서 시뮬레이션 하나와 예행 하나가 계산 중이다
- **WHEN** 그 노드에 예행을 하나 더 요청한다
- **THEN** 기다리지 않고 429 `simulation_busy`다

#### Scenario: 흐름 비교가 오래 걸린다

- **WHEN** 30초 안에 흐름 비교가 끝나지 않아 시간 제한에 걸린다
- **THEN** 503 `simulation_timeout`이고 뒤에서 실행 중인 비교는 중단 표시를 보고 다음 줄을 처리하지 않는다
- **AND** 응답 대기가 끝나도 이미 시작한 별도 계산이 끝날 때까지 그 계산이 잡은 자리는 남는다

### Requirement: 네트워크 변경마다 대상과 참조할 객체의 권한을 검사한다

API는 라우터·유동 IP·부하 분산기·보안 그룹의 생성이나 변경과 앞 세 종류의 삭제에 해당 폴더나 객체의 `network.config`와 변경에 필요한 네트워크·VM 권한을 요구하되 기존 VM에서 유동 IP만 떼는 경우 그 VM의 `vm.config`로도 허용해야 한다(SHALL).

#### Scenario: 보는 권한만 있다

- **WHEN** 읽기만 가능한 사용자가 라우터 수정, 유동 IP 삭제, 보안 그룹 생성 중 하나를 예행한다
- **THEN** 403 `forbidden`으로 전체 요청이 끝난다

#### Scenario: 라우터의 경로를 바꾼다

- **GIVEN** `r1`을 고칠 수 있지만 `r1`의 인터페이스 네트워크 `t2`에는 `network.config`가 없고 읽기만 가능하다
- **WHEN** `t2`를 남긴 채 `routes`를 바꾼다
- **THEN** 403 `forbidden`이다
- **AND** 새 인터페이스에는 `network.config`, 새 외부 네트워크에는 `network.assign`이 필요하다

#### Scenario: 부하 분산기에 새 대상을 넣는다

- **GIVEN** VIP 네트워크와 새 외부 네트워크에 `network.assign`이 있다
- **WHEN** 새 VM NIC 또는 주소를 리스너에 넣어 예행한다
- **THEN** 새 VM에는 `vm.config`나 `network.config` 중 하나, 주소로 적은 새 대상의 네트워크에는 `network.assign`이 필요하다

#### Scenario: 유동 IP의 대상만 뗀다

- **GIVEN** 사용자가 `f1`을 볼 수 있고 붙어 있는 VM에 `vm.config`가 있다
- **WHEN** 설명은 그대로 두고 `target`만 뺀 스펙으로 예행한다
- **THEN** `f1`의 `network.config` 없이도 200이다
- **AND** 새 대상으로 바꾸려면 `f1`의 `network.config`와 새 VM의 `vm.config`가 필요하다

### Requirement: 보이지 않는 대상을 찾을 때 저장된 이름을 드러내지 않는다

API는 읽을 수 없는 대상을 지우거나 노드·VM의 id로 권한 검사에서 거절할 때는 요청한 키로 404 `not_found`를 내고, 읽을 수 없는 이름에 스펙을 주면 생성 권한부터 검사해야 한다(SHALL).

#### Scenario: 보이지 않는 라우터와 없는 라우터를 지운다

- **WHEN** 읽을 수 없는 `r1`과 없는 `r9`를 각각 이름만 주어 지운다
- **THEN** 둘 다 404이고 오류 문구는 요청한 이름만 다르다

#### Scenario: id로 새 대상을 가리킨다

- **WHEN** 유동 IP의 대상이나 부하 분산기 구성원으로 읽을 수 없는 VM의 id와 올바른 MAC을 준다
- **THEN** 권한 검사에서 404이고 오류에 입력한 id는 있어도 저장된 VM 이름은 없다

#### Scenario: 보이지 않는 이름에 스펙을 준다

- **WHEN** 다른 폴더에 있는 부하 분산기 `l1`이나 보안 그룹 `g1`과 같은 이름으로 유효한 스펙을 준다
- **THEN** 어느 폴더에도 만들 권한이 없는 사용자가 루트에 만들려고 하면 없는 이름과 같은 403이다
- **AND** 만들 권한이 있으면 200이고 `refused`에 `already_exists`가 담긴다

### Requirement: 네트워크 객체에는 변경 뒤의 전체 스펙을 준다

API는 `router`·`floating_ip`·`load_balancer`의 `name`에 `spec`이 없거나 `null`이면 삭제로, 있으면 생성 또는 전체 스펙 변경으로 보고 기존 부하 분산기는 네트워크·폴더 변경이나 현재와 다른 VIP 지정을 먼저 거절하고 이 검사를 통과한 경우에만 `monitors`를 기존 값으로 되돌려 나머지 스펙을 검사해야 한다(SHALL).

#### Scenario: 기존 부하 분산기의 모니터와 대상 네트워크가 달라진다

- **WHEN** 읽을 수 있는 다른 `monitors` 값과 바뀐 대상 목록을 보내고 나머지 검사를 통과한다
- **THEN** 예행 사본에는 기존 모니터가 남고 계속 필요한 네트워크의 주소는 유지된다
- **AND** 새로 필요한 네트워크에는 주소를 배정하고 쓰지 않게 된 주소는 뺀다

#### Scenario: 잘못된 인터페이스나 폴더

- **WHEN** 라우터 인터페이스에 없는 네트워크 `nope`를 쓰거나 기존 라우터의 `folder`를 바꾼다
- **THEN** 400 `invalid_router`다

#### Scenario: 유동 IP와 부하 분산기의 주소

- **WHEN** 기존 유동 IP의 `network`·`folder`·`address` 또는 기존 부하 분산기의 `network`·`folder`·`vip`에 다른 값을 준다
- **THEN** 유동 IP는 400 `invalid_request`, 부하 분산기는 400 `invalid_load_balancer`다
- **AND** 주소를 생략하면 기존 주소를 유지하고 새로 만들 때에는 사본에서 빈 주소를 고른다

#### Scenario: 부하 분산기의 자동 확장

- **WHEN** 새로 `autoscale`을 설정하거나 기존 설정을 지우거나 바꾸는 스펙을 준다
- **THEN** 400 `invalid_load_balancer`다

### Requirement: 저장을 막는 충돌을 영향과 함께 알린다

API는 SDN 기능·준비 상태, 라우터를 쓰는 유동 IP·부하 분산기와 남은 인터페이스, 삭제할 부하 분산기의 자동 확장 복제본, 제거할 노드의 OVN 중앙 여부를 검사해 발견한 저장 충돌을 0부터 센 `change`와 `code`·`message`로 `refused`에 담고 예행을 계속해야 한다(SHALL).

#### Scenario: 라우터 변경을 저장할 수 없어도 끊길 흐름이 보인다

- **GIVEN** `r1`에서 `t1`을 빼면 유동 IP가 경로를 잃는다
- **WHEN** 그 인터페이스를 뺀 전체 스펙으로 예행한다
- **THEN** 200이고 `refused[0].code`는 `fip_in_use`이며 `cut`에 끊길 흐름도 나온다
- **AND** 유동 IP를 먼저 떼고 두 번째 변경으로 인터페이스가 남은 `r1`을 삭제하면 `change`는 1, `code`는 `router_in_use`다

#### Scenario: SDN이 준비되지 않았거나 기능이 빠져 있다

- **WHEN** 다른 검사를 통과하는 라우터 변경에 필요한 `sdn-routing`이나 비어 있지 않은 정책의 `router-policies`가 빠져 있다
- **THEN** `refused`에 `cluster_upgrading`이 담긴다
- **AND** 유동 IP는 `sdn-routing`, 부하 분산기는 `sdn-services`를 검사하며 해당 기능이 있어도 SDN이 준비되지 않으면 `sdn_not_ready`가 담긴다

#### Scenario: 지우거나 빼기 전에 정리할 대상이 남았다

- **WHEN** 외부 부하 분산기의 경로를 끊는 라우터 변경, 자동 확장 복제본이 남은 부하 분산기 삭제, OVN 중앙 노드 제거를 각각 예행한다
- **THEN** `refused`에 각각 `lb_in_use`, `autoscale_has_clones`, `sdn_central_on_node`가 담긴다

#### Scenario: 유동 IP를 경로가 없는 NIC에 새로 붙인다

- **WHEN** 붙일 권한은 있지만 해당 NIC에서 유동 IP의 외부 네트워크에 닿을 라우터가 없다
- **THEN** 대상 검사에서 바로 409 `fip_not_routable`로 끝난다

### Requirement: 노드를 끄거나 뺄 때 해당 노드를 비울 권한이 필요하다

API는 `node_off.node`로 지정한 이름이나 id의 노드에 `node.maintain`을 요구하고 `remove`가 참이면 그보다 먼저 루트의 `cluster.admin`도 확인해야 한다(SHALL).

#### Scenario: 비우기와 제거의 권한 차이

- **GIVEN** 사용자가 호스트 폴더의 관리자이고 루트의 `cluster.admin`은 없다
- **WHEN** 그 폴더의 노드 id로 `node_off`를 요청한다
- **THEN** `remove`를 생략하면 200이고 `remove=true`면 403 `forbidden`이다
- **AND** 읽기만 가능한 사용자는 끄기도 403이고 노드를 읽을 수도 없으면 끄기는 404 `not_found`다

### Requirement: 노드를 비우고 껐을 때 VM마다 생길 일을 구분한다

API는 사본에서 노드를 비운 뒤 유지보수·오프라인으로 두거나 `remove=true`면 노드 목록에서 빼고, VM별 결과를 `moves`·`stops`·`left_behind`·`unprotected`로 구분해 `vms`에 이름순으로 담아야 한다(SHALL).

#### Scenario: 옮길 노드가 하나도 없다

- **GIVEN** 유일한 노드에서 `web`이 켜져 있고 다른 VM은 꺼져 있다
- **WHEN** 그 노드를 끄는 예행을 한다
- **THEN** `vms`에는 `web`만 있고 `effect`가 `stops`이며 `reason`에 옮기지 못한 까닭이 있다
- **AND** 멈출 VM의 흐름과 그 VM으로 향하던 상대의 기록에는 `cut`의 까닭 `endpoint_stops`가 붙는다

#### Scenario: 옮길 수 있는 VM과 그 노드에 남는 VM

- **GIVEN** `web`은 켜져 있고 `old`는 꺼져 있으며 둘 다 `svc02`에 배정되어 있다
- **WHEN** 관리자가 `svc02`를 빼고 비우기 계산에서 `web`의 대상이 `svc01`로 정해진다
- **THEN** `old`는 `left_behind`, `web`은 `moves`이고 `to`는 `svc01`이다
- **AND** 템플릿은 꺼진 채 남는 VM에 들지 않는다

#### Scenario: 옮겨야 할 로컬 디스크와 VM 스냅샷이 있다

- **WHEN** 이중화하지 않은 켜진 VM에 로컬 풀에서 옮겨야 할 디스크와 VM 스냅샷이 모두 있다
- **THEN** 그 노드를 끄면 `stops`이고 관리자가 보는 `reason.code`는 `local_disks_snapshots`다

#### Scenario: 무중단 이중화로 보호 중이다

- **GIVEN** VM의 이중화의 `state.kind`가 `protected`이고 주 노드 `a`와 보조 노드 `b`가 모두 켜져 있다
- **WHEN** 둘 중 한 노드만 끄는 예행을 한다
- **THEN** 주 노드를 끄면 보조 노드로 넘겨 `unprotected`이고 관리자가 보는 `to`는 `b`다
- **AND** 보조 노드만 끄면 넘기지 않고 `unprotected`다

### Requirement: 볼 수 있는 범위에서만 VM과 최종 HA 대비를 보인다

API는 읽을 수 없는 VM을 `vms`에서 빼고 수만 알리며, 노드 끄기나 제거를 예행한 사용자가 루트의 `cluster.read`를 가진 경우에만 이동 대상 노드와 최종 N+1 판정 `readiness`를 보여야 한다(SHALL).

#### Scenario: 해당 노드의 폴더 권한만 있다

- **WHEN** 호스트 폴더 관리자와 루트 관리자가 같은 노드 끄기를 예행한다
- **THEN** 루트 관리자에게만 `readiness`가 있다
- **AND** 루트 `cluster.read`가 없으면 `to`를 빼고 다른 노드나 배치 규칙을 드러낼 수 있는 사유는 `no_capacity`로 바꾼다

#### Scenario: 보이지 않는 VM 두 대 중 하나가 멈춘다

- **WHEN** 볼 수 없는 VM 중 하나는 옮기고 하나는 멈추는 것으로 계산한다
- **THEN** `hidden_vms`는 2, `hidden_harmed`는 1이고 두 VM은 목록에서 빠진다
- **AND** 최종 상태에서 온라인인 HA 노드마다 한 대의 장애를 계산할 때도 `stranded`에서 읽을 수 없는 VM을 빼고 해당 노드의 `hidden_vms`로 센다

### Requirement: 경로가 바뀔 수 있는 NIC와 상대 주소를 찾는다

API는 변경 전후의 라우터 스펙·첫 게이트웨이·유동 IP·부하 분산기에 따라 영향을 받는 네트워크와 멈추는 VM의 NIC를 고르고, 달라질 수 있는 주소로 통신한 다른 네트워크의 관측 기록도 경로 비교에 넣되 `deny` 기록은 빼야 한다(SHALL).

#### Scenario: 다른 네트워크에서 부하 분산기에 접속한다

- **GIVEN** 단순 브리지 네트워크의 `client`에서 부하 분산기 외부 주소의 443번 포트와 다른 주소의 53번 포트로 나간 기록이 있다
- **WHEN** 그 부하 분산기를 지우는 예행을 한다
- **THEN** `cut`에는 `client`의 443번 통신만 있고 까닭은 `no_address`다

#### Scenario: 라우터의 한쪽 인터페이스를 뺀다

- **GIVEN** `t1`과 `t2`를 잇는 라우터에서 `t2`를 뺀다
- **WHEN** `t1`의 `web`에서 `t2`의 `db`로 TCP 5432 연결을 건 쪽과 받은 쪽에 모두 기록이 있다
- **THEN** 두 네트워크를 모두 비교하고 `cut`에 `web`에서 `db`로 가는 `no_route` 한 줄이 생긴다

### Requirement: 흐름 권한과 관측 구간에 따라 확인하지 못한 범위를 알린다

API는 VM의 `network.flows`가 없는 경우 그 VM의 기록을 비교하지 않고 영향권의 NIC 수만 `unknown.hidden_nics`에 넣으며, 허용 연결을 관측하지 않은 NIC와 처음 또는 끝이 요청 기간에 못 미치는 NIC를 구분해야 한다(SHALL).

#### Scenario: 권한이 없는 VM의 기록과 그 VM을 상대하는 기록

- **GIVEN** 사용자에게 `web`의 흐름 권한이 있고 `other`의 읽기와 흐름 권한은 없다
- **WHEN** `other`의 트래픽에만 차이가 나는 두 라우터 정책을 각각 예행한다
- **THEN** 두 답 모두 `hidden_nics`가 1이고 `verdict`는 `partial`이며 `revision`과 `window`를 제외한 결과가 같다
- **AND** `web`이 `other`로 건 TCP 9000을 막으면 `web` 쪽 기록에는 상대 주소가 남고 상대 VM의 이름·id가 없다. 기록에 VM 참조가 있으면 `vm_hidden`으로 바꿔 NIC 번호도 가린다

#### Scenario: 관측을 켠 지 5분이다

- **WHEN** 최근 7일을 예행할 때 영향권 NIC 세 개의 허용 연결을 300초 전부터 관측했고 발견한 영향이 없다
- **THEN** `partly_observed_nics`는 3, `unobserved_nics`는 0이고 `verdict`는 `partial`이다
- **AND** 관측이 하나도 없으면 `unobserved_nics`가 3이고 `cut`이 비어도 `partial`이다

#### Scenario: VM에 없는 주소를 대상으로 쓴 부하 분산기

- **WHEN** VM NIC 주소에 없는 `10.10.0.77`을 대상으로 둔 부하 분산기 하나를 지우며 끊길 통신은 발견되지 않았다
- **THEN** `unknown.unrecorded_lbs`는 1이고 `verdict`는 `partial`이다

### Requirement: 일부 기록이 빠진 결과와 조회 실패를 구별한다

API는 경로 비교에 최대 200,000행을 쓰고 일부 기록이 빠지거나 노드가 답하지 않으면 `unknown`에 표시하며 필수 기록을 아예 읽을 수 없으면 요청을 409로 거절해야 한다(SHALL).

#### Scenario: 비교할 기록이 200,001행이다

- **WHEN** 경로 비교에 남은 행이 200,001개다
- **THEN** 앞 200,000행만 비교하고 `unknown.truncated`가 참이다
- **AND** 경로 비교 후보에 `sampled` 기록이 있거나 조회원이 잘림을 알리거나 `window.from`이 현재보다 30일 넘게 이른 시각여도 참이다

#### Scenario: 노드 일부가 답하지 않았다

- **WHEN** 경로와 보안 그룹 계산에 각각 `svc02`, `svc02`와 `svc01`의 응답이 빠졌다
- **THEN** `unknown.incomplete_nodes`는 `["svc01","svc02"]`이고 다른 영향이 없으면 `partial`이다

#### Scenario: 조회할 수 없다

- **WHEN** 관측된 NIC의 기록을 읽어야 하는데 노드에 조회원이 없거나 조회 자체가 실패한다
- **THEN** 각각 409 `flow_source_missing`, 409 `flows_unavailable`이다

### Requirement: 라우터를 지나는 통신은 응답 방향까지 판정한다

API는 같은 네트워크의 직접 통신을 라우터 경로와 구분하고 라우터에서 요청과 응답에 우선순위가 높은 첫 일치 정책을 적용한 뒤 가장 긴 접두의 경로를 고르되 길이가 같으면 직접 연결된 네트워크를 우선해야 한다(SHALL).

#### Scenario: 정책의 우선순위와 응답 방향

- **GIVEN** `10.20.0.0/24`를 버리는 우선순위 10 정책과 `10.20.0.11/32`를 허용하는 우선순위 20 정책이 있다
- **WHEN** 다른 네트워크에서 `10.20.0.11`의 TCP 5432로 가는 기록을 비교한다
- **THEN** 허용 정책이 먼저 적용된다
- **AND** 응답이 들어오는 인터페이스에서 응답을 버리는 정책만 추가해도 `cut`의 까닭은 `policy_drop`이다

#### Scenario: 붙어 있는 네트워크와 고정 경로가 겹친다

- **WHEN** 라우터에 붙은 `10.20.0.0/24`에 같은 접두 길이의 고정 경로를 추가한다
- **THEN** `10.20.0.11`로 가는 경로는 그대로다
- **AND** 라우터를 없애도 같은 서브넷의 두 VM이 직접 주고받던 TCP 5432는 그대로다

### Requirement: 외부 경로의 주소와 게이트웨이 변화를 구분한다

API는 외부 통신에서 유동 IP를 SNAT 주소보다 우선하고 온라인 게이트웨이 후보를 다시 골라, 외부 경로가 끊기면 `cut`에, 연결은 가능하지만 변환 주소나 거치는 게이트웨이가 바뀌면 `changed`에 담아야 한다(SHALL).

#### Scenario: VM의 유동 IP를 뗀다

- **GIVEN** 유동 IP로만 들어오던 TCP 443과 밖으로 나가던 TCP 443이 있고 라우터의 SNAT는 켜져 있다
- **WHEN** 유동 IP를 뗀다
- **THEN** 들어오던 통신은 `no_address`로 끊기고 나가던 통신은 `changed`에 한 줄로 나온다

#### Scenario: 첫 게이트웨이가 바뀐다

- **WHEN** 첫 게이트웨이를 맡은 노드를 끄고 다른 후보가 첫 게이트웨이가 된다
- **THEN** SNAT와 중앙에서 NAT를 하는 유동 IP는 `changed`이고 분산 NAT 유동 IP는 이 변화만으로 다시 연결하지 않는다
- **AND** 후보가 없으면 해당 외부 통신은 `no_gateway`로 끊긴다

### Requirement: 부하 분산기 주소와 남은 대상을 견준다

API는 부하 분산기 주소·프로토콜·포트별로 멈추는 VM을 제외한 대상 집합을 비교해 주소나 리스너가 사라진 경우, 대상이 없는 경우, 일부만 빠진 경우를 구분해야 한다(SHALL).

#### Scenario: TCP 80 리스너에서 대상 둘을 바꾼다

- **GIVEN** 손님이 VIP `10.10.0.100`의 TCP 80으로 접속한 기록이 있다
- **WHEN** 대상 둘 가운데 하나만 빼거나 둘 다 빼거나 리스너 포트를 81로 바꾼다
- **THEN** 각각 `changed`, `cut`의 `no_member`, `cut`의 `no_address`다
- **AND** 두 대상을 그대로 두고 하나 더 넣기만 하면 이 기록은 두 목록에 들지 않는다

### Requirement: 기록만으로 경로를 정할 수 없으면 모르는 흐름으로 센다

API는 변경 전에 경로를 찾을 수 없거나, 여러 수신 경로 중 일부만 사라지거나, 바뀐 다음 홉 너머나 주소 변환을 끈 뒤의 복귀 경로를 판정할 수 없는 기록을 `unknown.flows`에 더해야 한다(SHALL).

#### Scenario: 들어온 주소가 기록에 없다

- **GIVEN** 외부에서 VM의 TCP 8080으로 들어온 한 줄이 유동 IP와 부하 분산기 둘 중 어느 쪽을 거쳤는지 모른다
- **WHEN** 유동 IP만 뗀다
- **THEN** 그 기록은 `unknown.flows`에 1을 더한다

#### Scenario: 접힌 상대나 확인할 수 없는 다음 홉

- **WHEN** 상대가 `10.20.0.0/24`로 접혔거나, 요청을 `10.10.0.9`의 VNF로 새로 돌리거나, 유동 IP 없이 나가던 IPv4 연결의 SNAT를 끈다
- **THEN** 각 기록의 경로 판정은 모름이다
- **AND** 응답의 목적지 포트를 몰라 `1024-65535` 정책이 맞는지 정할 수 없는 경우도 모름이다

### Requirement: 보안 그룹 변경을 합쳐 지난 흐름에 돌려 본다

API는 `security_groups` 변경 사이에 같은 그룹 이름이나 같은 VM·NIC가 다시 나오면 뒤의 값으로 합쳐 한 번 판정하고, 새로 막힐 기록은 `rule`로 `cut`에 더하되 경로가 이미 끊긴 같은 기록은 빼고 새로 열릴 기록 수는 `opened`로 알려야 한다(SHALL).

#### Scenario: 보이지 않는 그룹과 이름이 겹치는 변경에 NIC도 있다

- **WHEN** 한 `security_groups` 변경 안에서 이름 충돌로 `already_exists`가 `refused`에 들어간다
- **THEN** 그 항목에 함께 넣은 다른 그룹과 NIC도 병합에서 빼고 다음 변경을 처리한다

#### Scenario: 새 그룹으로 들어오는 TCP 5432를 막는다

- **GIVEN** `db`의 NIC 0에서 `web`의 TCP 5432 연결 5건을 한 줄로 관측했다
- **WHEN** 규칙이 빈 `closed` 그룹을 만들고 그 NIC에 거는 변경을 준다
- **THEN** `cut`에 받는 쪽이 `db`이고 까닭이 `rule`인 줄이 나온다
- **AND** 그룹을 고치려면 `network.config`, NIC에 걸 그룹을 바꾸려면 VM의 `vm.config`와 해당 변경에 정의가 없는 새 참조 그룹의 `network.assign`이 필요하다

#### Scenario: 같은 그룹에 두 번 변경을 준다

- **WHEN** 첫 변경의 `base` 규칙을 두 번째 변경에서 대체해 지금 막힌 TCP 8080 한 줄을 허용한다
- **THEN** 최종 규칙을 적용해 `opened`가 1이다
- **AND** 한 변경 안에서 같은 이름 또는 같은 VM의 NIC 0을 두 번 주어 최종 변경에 중복이 남으면 400 `invalid_request`다

### Requirement: 양쪽 기록을 한 줄로 모아 목록마다 200줄까지 보인다

API는 `cut`과 `changed` 각각에서 보낸 쪽·받은 쪽·프로토콜·포트가 같은 기록을 모아 양쪽 합계 중 큰 수를 `count`로, 마지막 시각을 `last_ms`로 두고 연결 수와 마지막 시각의 내림차순으로 200줄까지 보내야 한다(SHALL).

#### Scenario: 관측한 NIC에 주소가 여럿이다

- **WHEN** 상대 주소가 IPv6이고 관측 NIC에 IPv4 주소 하나와 IPv6 주소 두 개가 있다
- **THEN** 자기 쪽에는 첫 IPv6 주소를 /128로 표시한다
- **AND** 상대 주소가 없거나 IPv4이면 첫 IPv4 주소를 /32로 쓰며 맞는 주소가 없으면 주소를 비운다

#### Scenario: 양쪽에서 같은 연결을 기록했다

- **WHEN** `10.0.0.1`에서 `10.0.0.2`의 TCP 5432로 보낸 기록은 4건과 3건, 받은 기록은 5건이고 마지막 시각은 각각 4·3·5밀리초다
- **THEN** `from`은 `10.0.0.1/32`, `to`는 `10.0.0.2/32`의 끝을 담고 `proto`는 6, `port`는 5432, `count`는 7, `last_ms`는 5다

#### Scenario: 두 목록과 보안 그룹의 한도를 넘는다

- **WHEN** 합친 뒤 끊김이 202줄, 다시 연결이 201줄이고 별도로 보안 그룹 한 곳에서 막힐 기록 105줄 중 100줄만 비교 목록에 넘겼다
- **THEN** 두 목록은 각각 200줄이고 `more`는 2와 1에 그룹별 상한으로 빠진 5를 더한 8이다

### Requirement: 확인한 영향을 모름보다 먼저 판정한다

API는 저장 거절·끊김·재연결·목록 초과나 멈춤·남겨짐·이중화 상실이 하나라도 있으면 `verdict`를 `impact`로, 그 밖에 모르는 항목이나 숨은 VM이 있으면 `partial`로, 둘 다 없으면 `clear`로 정해야 한다(SHALL).

#### Scenario: 보이지 않는 VM의 영향

- **WHEN** 보이는 영향 없이 `hidden_vms=1`이고 `hidden_harmed=0`이다
- **THEN** `partial`이고 `hidden_harmed`도 1이면 `impact`다
- **AND** `changed` 한 줄만 있어도 `impact`다

#### Scenario: 영향과 관측 누락이 없다

- **WHEN** 같은 라우터 스펙으로 예행하고 확인하지 못한 항목이 없다
- **THEN** `clear`다
- **AND** VM의 `moves`, 새 허용 수 `opened`, N+1의 `readiness.level`만으로는 이 결론이 바뀌지 않는다

### Requirement: CLI는 하위 명령 하나 또는 변경 파일 하나를 요청으로 만든다

CLI는 `rehearse`에서 하위 명령 하나와 YAML·JSON 파일 `-f` 중 하나만 받아 `changes`를 만들고 `--window`가 주어지면 파일의 기간보다 우선해 현재까지의 기간으로 바꿔야 한다(SHALL).

#### Scenario: 조회 기간에 여러 바이트 단위를 넣는다

- **WHEN** `rehearse node-off demo --window 1일 --help`를 호출한다
- **THEN** 잘못된 기간 입력으로 종료 코드 2를 돌려준다. `1d`는 유효하며 `90d`와 `2160h`까지 허용한다

#### Scenario: 노드를 빼는 명령

- **WHEN** 현재가 1,000,000초일 때 `rehearse node-off svc01 --remove --window 1d`를 실행한다
- **THEN** `changes`에는 `{"node_off":{"node":"svc01","remove":true}}`가 하나 있고 기간은 913,600초부터 1,000,000초까지다
- **AND** `--remove`를 빼면 `remove`는 거짓이다

#### Scenario: 네트워크 객체를 지우는 명령

- **WHEN** `rehearse router r1 --delete`, `rehearse fip f1 --delete`, `rehearse lb l1 --delete`를 각각 실행한다
- **THEN** 각각 `router`·`floating_ip`·`load_balancer`에 `name`만 담아 보내며 `--delete`가 없으면 명령을 거절한다

#### Scenario: 목록이나 요청 본문을 파일로 준다

- **WHEN** `rehearse -f changes.yaml`에 변경 배열 또는 `changes`가 있는 객체를 준다
- **THEN** 배열은 `changes`로 감싸고 객체는 그대로 보내며 `-f -`는 표준 입력을 읽는다
- **AND** `--window`는 1~90일(`d`) 또는 1~2,160시간(`h`)을 받는다
- **AND** 파일과 하위 명령을 모두 주거나 둘 다 빼거나 `changes` 없는 객체를 주면 전송 전에 거절한다

### Requirement: CLI는 결과를 출력하고 결론에 맞는 종료 코드를 돌려준다

CLI는 예행에 성공하면 표 또는 JSON으로 결과를 출력하고 `clear`는 0, `impact`와 모르는 결론은 2, `partial`은 기본 0이나 `--strict`일 때는 2로 끝내야 한다(SHALL).

#### Scenario: 일부만 확인했다

- **WHEN** `verdict`가 `partial`이다
- **THEN** 기본으로는 표준 오류에 확인하지 못한 범위를 경고하고 0으로 끝내며 `--strict`면 2로 끝낸다

#### Scenario: 첫 변경을 저장할 수 없다

- **WHEN** `impact`이고 `refused[0].change`가 0이며 끊김·재연결·VM 영향과 누락된 기록이 있다
- **THEN** 표에는 결론 다음에 `change 1`의 거절 사유, 끊김, 다시 연결할 통신, VM 영향, 확인하지 못한 항목 순으로 나오고 종료 코드는 2다

### Requirement: 웹은 현재 입력에 맞는 예행 결과와 확인하지 못한 항목을 보인다

웹 화면은 `flow-observe` 미지원이 확인되면 미리 보기 단추를 숨기고, 예행할 때는 지금 입력한 변경에 맞는 결과만 보이며 `partial`이나 HA 대비가 부족한 `clear`는 경고로 표시해야 한다(SHALL).

#### Scenario: 저장할 변경과 같은 내용으로 미리 본다

- **WHEN** 라우터 인터페이스 빼기·외부 변경·정책 추가, 유동 IP 붙이기·떼기에서 미리 보기를 누른다
- **THEN** 바뀐 전체 스펙을 담은 `changes`만 보내 기본 7일로 비교한다
- **AND** 라우터·대상이 붙은 유동 IP·부하 분산기의 삭제 창은 이름만 보내고 노드 비우기와 제거 창은 `node_off`에 노드 id와 각각 `remove=false`·`remove=true`를 보낸다

#### Scenario: 입력을 바꾸거나 권한이 없다

- **WHEN** 앞 결과가 나온 뒤 입력이 달라진다
- **THEN** 앞 결과를 숨기고 보낼 변경이 없거나 실행 중이면 단추를 비활성화한다
- **AND** 403을 받으면 오류를 표시한다

#### Scenario: 판정과 목록을 읽는다

- **WHEN** `partial`이거나 `clear`인데 `readiness.level`이 `insufficient`다
- **THEN** 성공 색으로 표시하지 않고 확인하지 못한 항목이나 HA 대비 판정을 함께 보인다
- **AND** 저장 거절은 통신 표 앞에 표시하고 끊김·재연결·VM 목록은 각각 20개까지만 펴서 나머지는 수로 보인다

### Requirement: 장치가 꽂힌 노드를 잃는 VM

노드 중단 예행에서 해당 노드의 USB를 쓰는 실행 희망 VM을 찾고 제거 예행에서는 정지 희망 VM도 찾아야 한다(SHALL).

#### Scenario: 이동할 수 있어도 장치는 잃는 경우

- **WHEN** 다른 노드로 옮길 수 있으나 원래 노드의 장치를 쓴다
- **THEN** `moves` 대신 `loses_usb`로 표시한다. 템플릿은 제외하고 다른 기존 영향은 보존한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 사본에 변경을 차례로 쌓아 끝 상태와 견준다 | `crates/orbivisor-api/src/rehearsals.rs::rehearse`, `crates/orbivisor-api/src/rehearsals.rs::run`, `crates/orbivisor-types/src/rehearsal.rs::Change` | `crates/orbivisor-api/tests/rehearsals.rs::changes_stack_in_order`, `crates/orbivisor-api/tests/rehearsals.rs::router_interface_removed_lists_the_flow_and_the_refusal` | 시험 |
| 예행의 감사 설명에 변경 내용을 요약한다 | `crates/orbivisor-api/src/rehearsals.rs::rehearse`, `crates/orbivisor-api/src/rehearsals.rs::describe` | — | 코드 |
| 흐름 관측 기능을 지원하는 클러스터에서만 예행한다 | `crates/orbivisor-api/src/rehearsals.rs::rehearse`, `crates/orbivisor-api/src/cluster.rs::require_feature`, `crates/orbivisor-api/src/cluster.rs::missing_feature` | — | 코드 |
| 변경 수와 조회 기간을 제한한다 | `crates/orbivisor-api/src/rehearsals.rs::rehearse`, `crates/orbivisor-types/src/rehearsal.rs::MAX_CHANGES`, `crates/orbivisor-types/src/flow_simulate.rs::MAX_CHANGE_GROUPS`, `crates/orbivisor-types/src/flow_simulate.rs::MAX_CHANGE_NICS`, `crates/orbivisor-api/src/flow_suggestions.rs::check_window` `crates/orbivisor-types/src/rehearsal.rs::RehearsalRequest` `crates/orbivisor-api/src/error.rs::Json` | `crates/orbivisor-api/tests/rehearsals.rs::limits`, `crates/orbivisor-api/tests/rehearsals.rs::policy_limits_add_up` | 시험 |
| 예행과 시뮬레이션은 노드마다 두 자리와 실행 제한 시간을 둔다 | `crates/orbivisor-api/src/rehearsals.rs::rehearse`, `crates/orbivisor-api/src/rehearsals.rs::CancelOnDrop`, `crates/orbivisor-api/src/rehearsals.rs::run`, `crates/orbivisor-api/src/simulate_api.rs::simulate`, `crates/orbivisor-api/src/simulate_api.rs::timeout_error` | — | 코드 |
| 네트워크 변경마다 대상과 참조할 객체의 권한을 검사한다 | `crates/orbivisor-api/src/routing.rs::rehearse_router`, `crates/orbivisor-api/src/routing.rs::require_router_change`, `crates/orbivisor-api/src/routing.rs::check_fip_patch`, `crates/orbivisor-api/src/routing.rs::check_target`, `crates/orbivisor-api/src/load_balancers.rs::rehearse_load_balancer`, `crates/orbivisor-api/src/load_balancers.rs::require_members`, `crates/orbivisor-api/src/security_groups.rs::require_change` | `crates/orbivisor-api/tests/rehearsals.rs::needs_the_right_to_save` | 시험 |
| 보이지 않는 대상을 찾을 때 저장된 이름을 드러내지 않는다 | `crates/orbivisor-api/src/routing.rs::rehearse_router`, `crates/orbivisor-api/src/routing.rs::rehearse_floating_ip`, `crates/orbivisor-api/src/load_balancers.rs::rehearse_load_balancer`, `crates/orbivisor-api/src/security_groups.rs::require_change`, `crates/orbivisor-api/src/authz/mod.rs::Authz::require_keyed` | `crates/orbivisor-api/tests/rehearsals.rs::needs_the_right_to_save`, `crates/orbivisor-api/tests/rehearsals.rs::an_id_does_not_give_away_a_hidden_name`, `crates/orbivisor-api/tests/rehearsals.rs::a_spec_does_not_give_away_a_hidden_name` | 시험 |
| 네트워크 객체에는 변경 뒤의 전체 스펙을 준다 | `crates/orbivisor-types/src/rehearsal.rs::RouterChange`, `crates/orbivisor-api/src/routing.rs::rehearse_router`, `crates/orbivisor-api/src/routing.rs::rehearse_floating_ip`, `crates/orbivisor-api/src/load_balancers.rs::rehearse_load_balancer`, `crates/orbivisor-api/src/load_balancers.rs::fill_addresses` | `crates/orbivisor-api/tests/rehearsals.rs::limits`, `crates/orbivisor-api/tests/rehearsals.rs::changes_stack_in_order`, `crates/orbivisor-api/tests/rehearsals.rs::load_balancer_without_members_cuts` | 시험 |
| 저장을 막는 충돌을 영향과 함께 알린다 | `crates/orbivisor-api/src/rehearsals.rs::run`, `crates/orbivisor-api/src/routing.rs::refusal`, `crates/orbivisor-api/src/routing.rs::rehearse_router`, `crates/orbivisor-api/src/routing.rs::rehearse_floating_ip`, `crates/orbivisor-api/src/routing.rs::check_target`, `crates/orbivisor-api/src/load_balancers.rs::rehearse_load_balancer`, `crates/orbivisor-api/src/sdn.rs::check_node_removal` | `crates/orbivisor-api/tests/rehearsals.rs::changes_stack_in_order`, `crates/orbivisor-api/tests/rehearsals.rs::router_interface_removed_lists_the_flow_and_the_refusal` | 시험 (실기 미확인) |
| 노드를 끄거나 뺄 때 해당 노드를 비울 권한이 필요하다 | `crates/orbivisor-api/src/rehearsals.rs::check_node_off`, `crates/orbivisor-types/src/rehearsal.rs::NodeOff` | `crates/orbivisor-api/tests/rehearsals.rs::needs_the_right_to_save`, `crates/orbivisor-api/tests/rehearsals.rs::an_id_does_not_give_away_a_hidden_name`, `crates/orbivisor-api/tests/rehearsals.rs::node_off_keeps_the_rest_of_the_cluster_to_itself` | 시험 |
| 노드를 비우고 껐을 때 VM마다 생길 일을 구분한다 | `crates/orbivisor-api/src/rehearsals.rs::node_off`, `crates/orbivisor-api/src/simulate_api.rs::simulate_upgrade_drain`, `crates/orbivisor-api/src/simulate_api.rs::drain`, `crates/orbivisor-types/src/net_path.rs::compare` | `crates/orbivisor-api/tests/rehearsals.rs::node_off_stops_vms_and_closes_the_gateway`, `crates/orbivisor-api/tests/rehearsals.rs::peers_of_stopping_vms_are_listed`, `crates/orbivisor-types/src/net_path.rs::stopped_vms_cut_their_peers`, `crates/orbivisor-api/src/simulate_api.rs::a_protected_vm_is_handed_to_its_second_copy` | 시험 (실기 미확인) |
| 볼 수 있는 범위에서만 VM과 최종 HA 대비를 보인다 | `crates/orbivisor-api/src/rehearsals.rs::run`, `crates/orbivisor-api/src/rehearsals.rs::hide_nodes`, `crates/orbivisor-api/src/rehearsals.rs::ready_after`, `crates/orbivisor-api/src/simulate_api.rs::Hidden::readiness`, `crates/orbivisor-api/src/routing.rs::sees_nodes` | `crates/orbivisor-api/tests/rehearsals.rs::node_off_keeps_the_rest_of_the_cluster_to_itself` | 시험 (실기 미확인) |
| 경로가 바뀔 수 있는 NIC와 상대 주소를 찾는다 | `crates/orbivisor-api/src/rehearsals.rs::touched`, `crates/orbivisor-api/src/rehearsals.rs::run`, `crates/orbivisor-api/src/rehearsals.rs::read` | `crates/orbivisor-api/tests/rehearsals.rs::clients_on_other_networks_count`, `crates/orbivisor-api/tests/rehearsals.rs::router_interface_removed_lists_the_flow_and_the_refusal`, `crates/orbivisor-api/tests/rehearsals.rs::peers_of_stopping_vms_are_listed` | 시험 |
| 흐름 권한과 관측 구간에 따라 확인하지 못한 범위를 알린다 | `crates/orbivisor-api/src/rehearsals.rs::touched`, `crates/orbivisor-api/src/rehearsals.rs::read`, `crates/orbivisor-api/src/rehearsals.rs::reads_flows`, `crates/orbivisor-api/src/rehearsals.rs::covers`, `crates/orbivisor-api/src/rehearsals.rs::Names::fill`, `crates/orbivisor-types/src/flow_suggest.rs::observed_spans`, `crates/orbivisor-api/src/flow_suggestions.rs::hide_peer` | `crates/orbivisor-api/tests/rehearsals.rs::someone_elses_flows_are_only_counted`, `crates/orbivisor-api/tests/rehearsals.rs::nothing_observed_is_partial`, `crates/orbivisor-api/tests/rehearsals.rs::a_short_watch_is_partial`, `crates/orbivisor-api/tests/rehearsals.rs::clients_on_other_networks_count` | 시험 |
| 일부 기록이 빠진 결과와 조회 실패를 구별한다 | `crates/orbivisor-api/src/rehearsals.rs::read`, `crates/orbivisor-api/src/rehearsals.rs::run`, `crates/orbivisor-api/src/rehearsals.rs::MAX_ROWS`, `crates/orbivisor-api/src/rehearsals.rs::FLOW_KEEP_SECS`, `crates/orbivisor-api/src/flow_suggestions.rs::simulate_change` | — | 코드 |
| 라우터를 지나는 통신은 응답 방향까지 판정한다 | `crates/orbivisor-types/src/net_path.rs::PathIndex::policy`, `crates/orbivisor-types/src/net_path.rs::PathIndex::route`, `crates/orbivisor-types/src/net_path.rs::PathIndex::reply`, `crates/orbivisor-types/src/net_path.rs::PathIndex::leg`, `crates/orbivisor-types/src/net_path.rs::compare` | `crates/orbivisor-types/src/net_path.rs::a_higher_allow_policy_wins`, `crates/orbivisor-types/src/net_path.rs::reply_policies_count`, `crates/orbivisor-types/src/net_path.rs::longest_static_route_wins`, `crates/orbivisor-types/src/net_path.rs::same_network_is_direct`, `crates/orbivisor-types/src/net_path.rs::losing_an_interface_cuts` | 시험 |
| 외부 경로의 주소와 게이트웨이 변화를 구분한다 | `crates/orbivisor-api/src/routing.rs::first_gateways`, `crates/orbivisor-api/src/routing.rs::central_fips`, `crates/orbivisor-types/src/net_path.rs::PathIndex::leg`, `crates/orbivisor-types/src/net_path.rs::PathIndex::floating`, `crates/orbivisor-types/src/net_path.rs::compare` | `crates/orbivisor-api/tests/rehearsals.rs::changes_stack_in_order`, `crates/orbivisor-types/src/net_path.rs::detaching_a_fip`, `crates/orbivisor-types/src/net_path.rs::gateways_matter`, `crates/orbivisor-api/tests/rehearsals.rs::node_off_stops_vms_and_closes_the_gateway` | 시험 (실기 미확인) |
| 부하 분산기 주소와 남은 대상을 견준다 | `crates/orbivisor-types/src/net_path.rs::PathIndex::add_lbs`, `crates/orbivisor-types/src/net_path.rs::PathIndex::balanced`, `crates/orbivisor-types/src/net_path.rs::Way::judge`, `crates/orbivisor-types/src/net_path.rs::compare` | `crates/orbivisor-types/src/net_path.rs::lb_members`, `crates/orbivisor-types/src/net_path.rs::stopped_vms_cut_their_peers`, `crates/orbivisor-api/tests/rehearsals.rs::load_balancer_without_members_cuts` | 시험 (실기 미확인) |
| 기록만으로 경로를 정할 수 없으면 모르는 흐름으로 센다 | `crates/orbivisor-types/src/net_path.rs::compare`, `crates/orbivisor-types/src/net_path.rs::PathIndex::incoming`, `crates/orbivisor-types/src/net_path.rs::Way::judge`, `crates/orbivisor-types/src/net_path.rs::matches_policy`, `crates/orbivisor-api/src/rehearsals.rs::run` | `crates/orbivisor-types/src/net_path.rs::one_of_two_ways_in_is_unknown`, `crates/orbivisor-types/src/net_path.rs::what_we_cannot_judge_is_unknown`, `crates/orbivisor-types/src/net_path.rs::reroute_to_a_vnf_is_unknown`, `crates/orbivisor-types/src/net_path.rs::snat_off_is_unknown`, `crates/orbivisor-types/src/net_path.rs::reply_policies_count` | 시험 |
| 보안 그룹 변경을 합쳐 지난 흐름에 돌려 본다 | `crates/orbivisor-api/src/rehearsals.rs::run`, `crates/orbivisor-api/src/rehearsals.rs::merge`, `crates/orbivisor-api/src/security_groups.rs::require_change`, `crates/orbivisor-types/src/flow_simulate.rs::apply_change`, `crates/orbivisor-api/src/flow_suggestions.rs::simulate_change`, `crates/orbivisor-types/src/flow_simulate.rs::simulate` | `crates/orbivisor-api/tests/rehearsals.rs::security_groups_are_rehearsed_too`, `crates/orbivisor-types/src/flow_simulate/tests.rs::audit_groups_and_newly_allowed` | 시험 (실기 미확인) |
| 양쪽 기록을 한 줄로 모아 목록마다 200줄까지 보인다 | `crates/orbivisor-types/src/rehearsal.rs::Lines::add`, `crates/orbivisor-types/src/rehearsal.rs::Lines::finish`, `crates/orbivisor-api/src/rehearsals.rs::run`, `crates/orbivisor-types/src/flow_simulate.rs::simulate` `crates/orbivisor-api/src/rehearsals.rs::own_end` | `crates/orbivisor-types/src/rehearsal.rs::lines_merge_both_sides` | 시험 |
| 확인한 영향을 모름보다 먼저 판정한다 | `crates/orbivisor-types/src/rehearsal.rs::Rehearsal::judge`, `crates/orbivisor-types/src/rehearsal.rs::Effect::harms`, `crates/orbivisor-types/src/rehearsal.rs::Unknowns::any` | `crates/orbivisor-types/src/rehearsal.rs::verdict_needs_everything_known`, `crates/orbivisor-api/tests/rehearsals.rs::nothing_observed_is_partial` | 시험 |
| CLI는 하위 명령 하나 또는 변경 파일 하나를 요청으로 만든다 | `crates/orbivisorctl/src/rehearse.rs::RehearseArgs`, `crates/orbivisorctl/src/rehearse.rs::RehearseCmd`, `crates/orbivisorctl/src/rehearse.rs::Gone`, `crates/orbivisorctl/src/rehearse.rs::request`, `crates/orbivisorctl/src/flow.rs::parse_since` | `crates/orbivisorctl/src/rehearse.rs::rehearse_args_build_the_body` `crates/orbivisorctl/src/flow.rs::tests::a_duration_with_another_unit_is_an_error` | 시험 |
| CLI는 결과를 출력하고 결론에 맞는 종료 코드를 돌려준다 | `crates/orbivisorctl/src/rehearse.rs::rehearse`, `crates/orbivisorctl/src/rehearse.rs::exit`, `crates/orbivisorctl/src/rehearse.rs::print`, `crates/orbivisorctl/src/rehearse.rs::unknown` | `crates/orbivisorctl/src/rehearse.rs::verdict_exit_codes`, `crates/orbivisorctl/src/rehearse.rs::output_lists_unknowns_last` | 시험 |
| 웹은 현재 입력에 맞는 예행 결과와 확인하지 못한 항목을 보인다 | `web/src/rehearsal/RehearseButton.tsx::RehearseButton`, `web/src/rehearsal/api.ts::rehearse`, `web/src/rehearsal/RehearsalResult.tsx::RehearsalResult`, `web/src/rehearsal/RehearsalResult.tsx::Lines`, `web/src/routing/RoutersPage.tsx::RoutersPage`, `web/src/routing/RoutersPage.tsx::InterfacesSection`, `web/src/routing/RoutersPage.tsx::ExternalSection`, `web/src/routing/PoliciesSection.tsx::PoliciesSection`, `web/src/routing/FloatingIpsPage.tsx::FloatingIpsPage`, `web/src/routing/FloatingIpsPage.tsx::AttachDialog`, `web/src/lb/LoadBalancersPage.tsx::LoadBalancersPage`, `web/src/nodes/NodeActions.tsx::useNodeActions` | `web/src/rehearsal/RehearseButton.test.tsx`, `web/src/rehearsal/pages.test.tsx` | 시험 |
| 장치가 꽂힌 노드를 잃는 VM | `crates/orbivisor-api/src/rehearsals.rs::node_off` | — | 코드 |

## 확인 메모

- **계보** — `docs/superpowers/specs/2026-12-28-plan180-change-rehearsal-design.md` §3~7은 기존 비우기·보안 그룹 계산에 경로 비교와 권한에 따른 가리기를 더한다.
  `docs/superpowers/plans/2026-12-28-plan180-change-rehearsal.md`의 검토 항목과 작업 2·4에서 비용 한도와 화면의 적용 범위를 확인했다.
- **문서와 코드의 차이**
  - `D-1400` — 설계 §6의 부하 분산기 편집·노드 유지보수·보안 그룹 통합 미리 보기 중 부하 분산기는 삭제 창, 노드는 비우기·제거 창에 단추가 있다.
    보안 그룹 편집은 별도 `POST /security-groups/-simulate`를 쓴다(`web/src/security-groups/SecurityGroupPage.tsx::simulate`, `web/src/flows/actions.ts::simulateGroups`).
    안내서가 적은 유동 IP 삭제 창은 대상이 연결된 경우에만 단추를 보인다. 안내서의 영향 표에는 이중화 보호 상실(`unprotected`)이 빠져 있다.
  - `D-1401` — 안내서 "저장하기 전에 미리 보기"는 주소로 적은 부하 분산기 대상을 확인하지 못한다고 한다. `crates/orbivisor-api/src/rehearsals.rs::touched`는 그 주소가
    변경 전 VM NIC의 주소와 일치하면 그 대상 때문에 `unrecorded_lbs`를 늘리지는 않는다.
- **실기 미확인** — `U-165`. 설계 §10의 실험실에서 유동 IP 떼기와 라우터 인터페이스 빼기는 대조했다. 노드는 비운 뒤 남은 컨테이너를 끄기까지 했다.
  라우터 실제 삭제, 부하 분산기와 보안 그룹 변경, 노드 전원을 끄는 경우는 결과를 대조하지 않았다. 근거 표의 표시는 해당 흐름에만 적용한다.
- **시험이 없는 시나리오** — 근거가 시험인 항목 중 아래는 전부 또는 일부를 코드로만 확인했다.
  - 알 수 없는 필드 거절, 부하 분산기의 불변 필드 검사와 모니터 복원 순서, 기존 모니터 유지와 주소 재배정, 숨은 이름 충돌 시 변경 전체 제외, 관측 NIC의 표시 주소 선택.
  - 요청의 시작 리비전 값, 그룹 64개와 기간 경계의 정확한 값, 라우터 참조 권한·부하 분산기 대상 권한·유동 IP 떼기 예외,
    폴더·주소 불변과 자동 확장 변경, SDN 준비·기능 거절, `lb_in_use`·`autoscale_has_clones`·`sdn_central_on_node`·`fip_not_routable`의 응답 위치.
  - `moves`·`left_behind`·`local_disks_snapshots`, 이중화 넘김 뒤 예행의 `unprotected`와 보조만 끄기, 숨은 VM 수와 이동 대상·사유 가리기, 최종 HA 계산의 상세 조건.
  - VM 참조가 있는 상대를 `vm_hidden`으로 바꾸는 예행 응답, `deny` 제외, 그룹 병합·중복·권한·경로와의 중복 제거, `opened`로 옮겨 담기,
    목록 한도와 `more`, 이동·새 허용·HA 대비만 있는 결론. 경로 단위 시험은 경로 판정을 확인하며 API의 `unknown.flows` 합산까지 확인하지는 않는다.
  - CLI의 표준 입력·파일 기간 덮어쓰기·경고 문구·JSON 출력, 웹의 라우터 외부·정책 추가·삭제와 유동 IP 붙이기, 노드 제거, 실행 중 단추와 20개 표시 상한.
- **다루지 않는 것** — 실제 저장은 `sdn-routers`·`floating-ips`·`load-balancers`·`lb-autoscale`·`security-groups`, 흐름 기록과 범위는 `flow-collect`·`flow-watches`,
  노드 비우기 실행은 `node-maintenance`, HA 계산은 `ha-simulation`, 무중단 이중화 실행은 `vm-ft`, 노드 제거는 `cluster-membership`, 감사 기록은 `audit-recording`에서 다룬다.
- **남은 의문**
  - 결함 의심 `Q-420` — 예행의 비우기는 이름 순이고 실제 Task는 다시 보호 중인 VM을 뒤로 두고 HA 우선순위가 높은 순, 메모리가 작은 순, 이름순으로 고른다.
    [모의 노드 검토](../../revision-834cb920.md#경보와-비우기)에서 대상 메모리 800 MiB(가용 600 MiB)일 때 예행은 `a-large`를 옮긴다고 했고 Task는 `z-small`의 마이그레이션을 먼저 시작했다. 실제 이동 완료는 확인하지 않았다.
    `crates/orbivisor-api/src/rehearsals.rs::node_off`, `crates/orbivisor-api/src/simulate_api.rs::simulate_upgrade_drain`, `crates/orbivisor-api/src/simulate_api.rs::drain`, `crates/orbivisor-api/src/tasks/drain.rs::drain`.
  - 결함 의심 `Q-1953` — `remove=false`로 주 노드를 끄면 사본의 옛 주 노드가 오프라인 보조로 남는다. 이어 새 주 노드를 꺼도 비우기 계산은 보조 id만 찾아 앞서 끈 노드로 넘길 수 있다.
    실행할 노드가 없는데도 `unprotected`로 남아 멈춤과 통신 끊김이 빠질 수 있다. `crates/orbivisor-api/src/rehearsals.rs::node_off`, `crates/orbivisor-api/src/simulate_api.rs::drain`. 모의 예행에서 첫 노드의 제거 여부만 바꾸면 `unprotected`와 `stops`로 갈렸다.
  - 결함 의심 `Q-1954` — 경로와 보안 그룹이 같은 NIC에 닿으면 `hidden_nics`·`unobserved_nics`는 두 계산에서 각각 더해 실제 NIC 수보다 커질 수 있다.
    `partly_observed_nics`는 집합으로 중복을 뺀다. `crates/orbivisor-api/src/rehearsals.rs::read`, `crates/orbivisor-api/src/rehearsals.rs::run`, `crates/orbivisor-api/src/flow_suggestions.rs::simulate_change`. 모의 예행에서 3개 NIC의 `unobserved_nics`가 4였다. `hidden_nics`는 코드로만 확인했다.
  - 결함 의심 `Q-1955` — 경로가 달라져 `changed`에 넣은 흐름이 새 보안 그룹에 막히면 `cut`에도 들어갈 수 있다. 설계 §4에서 다시 연결할 수 있는 통신이라고 한 뜻과 다르다.
    `crates/orbivisor-api/src/rehearsals.rs::run`은 경로 비교에서 `cut`인 열쇠만 중복에서 뺀다. 모의 예행에서 유동 IP 연결 해제와 송신 차단을 합치자 같은 TCP 443 흐름이 두 목록에 나타났다.
  - 기존 `Q-1324`·`Q-1337` — `crates/orbivisor-types/src/flow_suggest.rs::observed_spans`가 관측 사이의 빈 기간과 나중에 범위에 들어온 VM의 이전 기간을 포함할 수 있어
    `crates/orbivisor-api/src/rehearsals.rs::covers`도 일부 관측을 놓칠 수 있다. 기존 `Q-1386`과 같이 `crates/orbivisor-api/src/flow_suggestions.rs::hide_peer`는 VM만 가려
    `crates/orbivisor-api/src/rehearsals.rs::Names::fill`이 이름을 빼도 다른 종류의 상대 id가 남을 수 있다. 의도한 범위인지는 확인하지 못했다. 코드로만 확인, 재현하지 않음.
  - `Q-1957` CLI는 마지막 유니코드 문자의 시작에서 단위를 나눈다. `1일`은 사용법 오류로 끝난다. 이전 종료 코드 101은 과거 기록이다.
    `1x`는 사용법 오류(2), `1d`는 도움말(0)이다. `crates/orbivisorctl/src/rehearse.rs::RehearseArgs`가 공유하는
    `crates/orbivisorctl/src/flow.rs::parse_since`는 `char_indices`로 마지막 문자의 시작을 찾는다.
