# ha-simulation

> 기준 main `439f0bb0` (2026-12-31) · 도메인 placement · 계보 계획 81, 86, 94, 117, 159, 177, 179, 180 · 안내서 `docs/guide/capacity.md#ha-대비n1`

## Purpose

HA 대비 판정(N+1)은 리더가 "HA 노드 하나가 지금 죽으면 그 노드의 HA VM을 모두 켤 수 있나"를 늘 세어 두고, 모자라면 경보로 알린다.
시뮬레이션은 클러스터 상태의 사본에 노드·VM 더하기, 비우기, 장애를 쌓아 결과를 미리 보이고, 장애 미리보기는 장애 하나를 모의 시계로 돌려
무슨 일이 언제 일어나는지 보인다. 운영자가 클러스터를 바꾸지 않고 여유와 HA 동작을 확인하는 데 쓴다.

## Requirements

### Requirement: 리더는 HA 노드 하나하나의 장애를 미리 센다

리더는 10초마다 HA 상태를 알린 노드마다 그 노드 하나가 죽었을 때 옮길 HA VM과 놓을 곳이 없는 HA VM을 복구와 같은 차례·고르기로 세어 N+1 판정을
남겨야 한다(SHALL).

#### Scenario: 한 VM만 옮길 수 있다

- **GIVEN** HA 노드 `a`와 `b`의 리스가 살아 있고, `a`에서 HA VM `x`와 `a`에만 놓는 `restricted` 그룹의 HA VM `y`가 돈다
- **WHEN** 리더가 판정을 센다
- **THEN** 노드 `a`의 줄은 `ha_vms` 2, `moves` 1이고 `stranded`에 `y`와 놓지 못하는 까닭(`reason`)이 있다
- **AND** 전체 `level`은 `insufficient`다

#### Scenario: 꺼진 노드와 유지보수 노드

- **GIVEN** HA 상태를 알린 노드 하나가 유지보수 중이다
- **WHEN** 리더가 판정을 센다
- **THEN** `nodes`에 그 노드의 줄도 있다

### Requirement: 판정은 가장 나쁜 노드 장애를 따른다

리더는 노드마다의 판정을, 켜야 할 HA VM을 놓을 곳이 없으면 `insufficient`, 모두 놓지만 옮겨 받은 노드가 넘치거나(`overcommitted`) 메모리
위험(`oom_risk`)이 있거나 배치 규칙을 어기면 `degraded`, 그 밖이면 `ok`로 정하고 그 가운데 가장 나쁜 것을 전체 판정으로 삼아야 한다(SHALL).

#### Scenario: 메모리가 넘친다

- **GIVEN** 메모리 4096 MiB인 노드 `a`와 `b`에 3072 MiB HA VM이 하나씩 돌고 오버커밋 한도가 없다
- **WHEN** `a`가 죽는 경우를 센다
- **THEN** `a`의 VM은 `b`에 놓이고 판정은 `degraded`다

#### Scenario: 놓을 곳이 없다

- **GIVEN** 죽는 노드에 그 노드에만 놓는 `restricted` 그룹의 HA VM이 있다
- **WHEN** 그 노드가 죽는 경우를 센다
- **THEN** 판정은 `insufficient`이고 까닭은 `HA cannot place this VM: placement rule ha-group:<그룹>`이다

#### Scenario: 꺼진 채 두는 HA VM

- **GIVEN** 꺼진 채 두는(`state: stopped`) HA VM만 죽는 노드에 있고, 남은 노드는 메모리 한도가 꽉 찼다
- **WHEN** 그 노드가 죽는 경우를 센다
- **THEN** VM은 `stays_stopped`로 옮겨지고 판정은 `ok`다

### Requirement: 받는 노드의 넘침과 메모리 위험을 따로 적는다

API와 리더는 장애 뒤 받을 수 있는 노드마다 이중화 보조를 포함한 할당이 쓸 수 있는 메모리를 넘으면(오버커밋 한도가 있으면 CPU나 메모리 중 하나라도
설정 배율의 할당 가능량을 넘으면) `overcommitted`를, 추정 사용이 보통 메모리의 95 %를 넘으면 `oom_risk`를 참으로 적어야 한다(SHALL).

#### Scenario: 한도가 없다

- **GIVEN** 쓸 수 있는 메모리가 4096 MiB인 노드에 복구 뒤 할당이 6144 MiB다
- **WHEN** 그 노드의 뒤 상태를 센다
- **THEN** `mem_alloc_mib` 6144, `mem_usable_mib` 4096이고 `overcommitted`는 `true`다
- **AND** 노드 부하를 모르면 `mem_used_est_mib`가 없고 `oom_risk`는 `false`다

#### Scenario: 한도가 있다

- **GIVEN** CPU와 메모리 배율이 100 %이고 CPU 스레드 8개인 노드가 복구로 vCPU 10개를 맡는다
- **WHEN** 그 노드의 뒤 상태를 센다
- **THEN** `limits`는 `vcpus_allocatable` 8, `vcpus_committed` 10, `over_cpu`가 참이고 `overcommitted`도 `true`다

#### Scenario: 추정 사용을 센다

- **GIVEN** 노드가 잰 사용이 5000 MiB이고 그 가운데 hugepages 풀 예약이 2048 MiB이며, 옮겨 오는 1024 MiB VM의 실제 사용은 모른다
- **WHEN** 그 노드의 뒤 상태를 센다
- **THEN** `mem_used_est_mib`는 3976이다

#### Scenario: 받는 노드가 보조 자리다

- **GIVEN** 켜기로 된 2 vCPU·1024 MiB VM의 보조가 복구를 받을 수 있는 `n2`에 있고 주는 다른 노드에 있다
- **WHEN** 복구 뒤 `n2`의 할당량을 센다
- **THEN** `vcpus_alloc`에 2를, `mem_alloc_mib`에 보통 메모리 실행분 1024 MiB와 체크포인트 1024 MiB를 더한다
- **AND** `hugepages` VM이면 `mem_alloc_mib`에는 체크포인트 1024 MiB만 더한다
- **AND** 복구 뒤 주가 `n2`를 차지하면 이 VM은 주로 한 번만 세며 보조 몫은 더하지 않는다

### Requirement: 판정은 가장 나쁜 장애의 여유와 예약 상태를 싣는다

리더는 판정에 노드마다의 `spare_mib`(장애 뒤 받을 수 있는 노드들의 남는 메모리 합) 가운데 가장 작은 값과 그 노드(`worst`)를, 설정 `ha_reserve`가 있으면
그 예약이 지금 지켜지는지(`reserve`)를 실어야 한다(SHALL).

#### Scenario: 여유

- **GIVEN** 메모리 8192·8192·4096 MiB인 노드 `a`·`b`·`c`에서 `a`는 2048 MiB, `b`는 1024 MiB HA VM을 돌린다
- **WHEN** 판정을 센다
- **THEN** 노드마다의 `spare_mib`는 9216, 9216, 13312이고 전체는 `spare_mib` 9216, `worst` `a`다

#### Scenario: 예약이 있다

- **GIVEN** `ha_reserve`가 `{"nodes": 1}`이다
- **WHEN** 판정을 센다
- **THEN** `reserve`에 `capacity_mib`, `reserve_mib`, `used_mib`와, `used_mib`가 용량에서 예약을 뺀 값 이하인지를 뜻하는 `ok`가 있다

### Requirement: 어느 노드에 물어도 리더의 마지막 판정을 답한다

API는 `GET /ha/readiness`를 받으면 리더가 마지막으로 센 판정과 센 때(`computed_at`)를 답하고, 리더가 아닌 노드는 리더에 물어 답해야 한다(SHALL).

#### Scenario: 아직 센 적이 없다

- **WHEN** 리더가 한 번도 판정을 세지 않은 때 `GET /ha/readiness`를 부른다
- **THEN** 200이고 `readiness`가 없으며 `stale`은 `true`다

#### Scenario: 판정이 있다

- **WHEN** 리더가 방금 센 뒤 부른다
- **THEN** 200이고 `readiness.level`과 노드마다의 줄이 있으며 `stale`은 `false`다

#### Scenario: 리더에 물을 수 없다

- **WHEN** 리더가 아닌 노드가 리더의 답을 받지 못한다
- **THEN** 503 `placement_unavailable`이다

#### Scenario: 리더가 옛 판이다

- **WHEN** 리더의 답에 판정 칸이 없다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 오래된 판정은 stale로 알리고 복구 중에도 새로 센다

리더는 판정이 세는 간격의 세 배(기본 30초)보다 오래되면 `stale`을 참으로 답하고, 노드를 복구하는 동안에도 복구 뒤의 자리로 판정을 계속 새로 세어야
한다(SHALL).

#### Scenario: 복구가 끝나지 않는다

- **GIVEN** 죽은 노드에 놓을 곳이 없는 HA VM이 남아 리더가 계속 복구를 시도한다
- **WHEN** `GET /ha/readiness`를 거듭 부른다
- **THEN** `stale`은 `false`이고 `computed_at`이 앞으로 간다

#### Scenario: 판정이 낡았다

- **WHEN** 마지막으로 센 지 30초를 넘겼다
- **THEN** 마지막 판정을 그대로 보이면서 `stale`은 `true`다

#### Scenario: 복구 보류 중이다

- **GIVEN** 클러스터가 되살린 상태의 복구 보류 중이다
- **WHEN** 마지막으로 센 지 30초를 넘긴다
- **THEN** 리더가 판정을 새로 세지 않아 `stale`은 `true`이고 `ha_capacity_insufficient` 경보도 그대로다

### Requirement: 모자란 판정은 노드마다 경보로 울린다

리더는 `ha_capacity_insufficient` 규칙마다 노드별 판정이 `level`(기본 `insufficient`, `degraded`면 넘침·메모리 위험·규칙 위반도)에 들면 그 노드를 대상으로 경보를 울리고,
판정이 없거나 `stale`이면 경보를 그대로 두어야 한다(SHALL).

#### Scenario: 못 켜는 HA VM이 있다

- **GIVEN** `for_secs` 300인 규칙이 있고, 노드 `a`가 죽으면 HA VM `y` 하나를 놓을 곳이 없다
- **WHEN** 그 상태가 300초 이어진다
- **THEN** 대상이 노드 `a`인 경보가 울리고 문구는 `If a fails, 1 HA VM cannot start (y: `로 시작한다
- **AND** `y`가 없어져 판정이 `ok`인 채 60초가 지나면 경보가 풀린다

#### Scenario: 넘침까지 본다

- **GIVEN** 규칙의 `level`이 `degraded`이고, 노드 `ccc`가 죽으면 `a`가 넘치고 규칙 `spread`를 어긴다
- **WHEN** 리더가 평가한다
- **THEN** 문구는 `If ccc fails, memory is overcommitted on a; placement rules are broken: spread`다

#### Scenario: 꺼진 채 두는 VM은 세지 않는다

- **WHEN** 놓을 곳이 없는 VM 셋 가운데 하나가 `state: stopped`다
- **THEN** 문구는 `2 HA VMs cannot start`이고 그 VM의 이름이 없다

#### Scenario: 못 켜는 VM이 많다

- **WHEN** 노드 하나의 장애로 못 켜는 HA VM이 일곱이다
- **THEN** 문구에는 다섯의 이름과 까닭만 있고 끝은 `2 more`다

#### Scenario: 규칙이 보는 노드

- **WHEN** 규칙의 `nodes`가 `ccc`뿐이다
- **THEN** 다른 노드의 판정은 울리지 않는다
- **AND** 경보가 울리던 노드가 HA 상태를 알리지 않아 판정에서 빠지면 `The node is no longer an HA node.`로 풀린다

#### Scenario: 기본 규칙

- **WHEN** 모든 노드가 `alert-safety`와 `capacity-forecast`를 안다
- **THEN** 리더가 까는 `default-ha-capacity-insufficient`는 `level` `insufficient`, 심각도 `warning`, `for_secs` 300이고 알림 대상이 없다

#### Scenario: 조건을 모르는 노드가 있다

- **GIVEN** 노드 하나가 `capacity-forecast`를 알리지 않는다
- **WHEN** 이 조건의 경보 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이고 기본 규칙도 아직 깔지 않는다

#### Scenario: 판정이 낡았다

- **WHEN** 경보가 울리는 동안 판정이 `stale`이 된다
- **THEN** 리더는 경보를 풀지도 새로 울리지도 않는다

### Requirement: 모든 온라인 노드가 기능을 알 때만 답한다

API는 온라인 노드 가운데 `capacity-forecast`를 모르는 노드가 있으면 `GET /ha/readiness`와 `POST /simulate`를, `ha-flap`을 모르는 노드가 있으면
`POST /ha/simulate`를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 있다

- **GIVEN** 온라인 노드 하나가 `capacity-forecast`를 알리지 않는다
- **WHEN** `POST /simulate`나 `GET /ha/readiness`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 장애 미리보기만 모른다

- **GIVEN** 온라인 노드 하나가 `ha-flap`을 알리지 않는다
- **WHEN** `POST /ha/simulate`를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 옛 노드가 꺼져 있다

- **WHEN** 기능을 모르는 노드가 오프라인이다
- **THEN** 그 노드 때문에 거절하지 않는다

### Requirement: 루트 읽기 권한으로 묻고 클러스터를 바꾸지 않는다

API는 루트의 `cluster.read`가 있는 사용자에게만 `GET /ha/readiness`, `POST /simulate`, `POST /ha/simulate`를 허락하고, 클러스터 상태의 사본만 고쳐
리소스와 Task를 만들거나 바꾸지 않아야 한다(SHALL).

#### Scenario: 보기만 하는 사용자

- **WHEN** 역할이 `viewer`인 사용자가 `POST /simulate`나 `POST /ha/simulate`를 부른다
- **THEN** 200이다

#### Scenario: 권한이 없다

- **WHEN** 아무 권한이 없는 사용자가 세 끝점을 부른다
- **THEN** 403이다

#### Scenario: 비우기를 시뮬레이션한다

- **WHEN** `drain` 단계를 돌린다
- **THEN** 실제 노드의 유지보수 표시와 VM의 노드는 그대로이고 Task가 생기지 않는다

#### Scenario: 감사 기록

- **WHEN** 사용자가 `POST /simulate`나 `POST /ha/simulate`를 부른다
- **THEN** 바꾸는 것이 없어도 감사 기록에 남고, `GET /ha/readiness`는 남지 않는다

### Requirement: 볼 수 없는 VM은 수로만 답한다

API는 판정과 시뮬레이션의 VM 목록에서 요청자가 읽을 권한이 없는 실제 VM을 빼고 뺀 수를 `hidden_vms`로 답해야 한다(SHALL).

#### Scenario: 판정을 읽는다

- **GIVEN** 루트 `cluster.read`만 있고 VM은 하나도 볼 수 없는 사용자가 있다
- **WHEN** 못 켜는 HA VM이 하나 있는 노드의 판정을 읽는다
- **THEN** 그 노드의 줄에 `stranded`가 없고 `hidden_vms`는 1이며 `ha_vms`와 `moves`는 그대로다

#### Scenario: 시뮬레이션의 가짜 VM

- **WHEN** 같은 사용자가 VM 더하기와 장애를 쌓아 묻는다
- **THEN** 실제 VM은 `moves`·`stranded`·`not_ha`에서 빠져 `hidden_vms`로만 세고, `sim-vm-1` 같은 가짜 VM은 이름이 보인다

#### Scenario: 비우기의 까닭에 든 이름

- **WHEN** 보이는 VM이 막힌 까닭이 볼 수 없는 묶음 구성원 때문이다
- **THEN** 까닭은 `an affinity partner you cannot see could not move`이고 `code`는 `affinity_partner_hidden`이다

#### Scenario: 장애 미리보기

- **WHEN** 같은 사용자가 `POST /ha/simulate`를 부른다
- **THEN** 시작할 때 켜져 돌던 VM 가운데 볼 수 없는 것은 `vms`와 사건의 `vms`에서 빠지고 `hidden_vms`에 센다

### Requirement: 시뮬레이션은 노드마다 동시에 둘, 30초까지만 돈다

API는 한 노드에서 `POST /simulate`와 `POST /ha/simulate`를 합쳐 둘이 도는 동안 온 요청을 429 `simulation_busy`로, 30초를 넘긴 `POST /simulate`를 503
`simulation_timeout`으로 끝내야 한다(SHALL).

#### Scenario: 셋째 요청

- **GIVEN** 한 노드에서 시뮬레이션 둘이 돌고 있다
- **WHEN** 같은 노드에 `POST /simulate`를 부른다
- **THEN** 429 `simulation_busy`다

#### Scenario: 오래 걸린다

- **WHEN** `POST /simulate`의 계산이 30초를 넘는다
- **THEN** 503 `simulation_timeout`이고, 뒤에서 돌던 계산은 다음 단계나 다음 VM 앞에서 멈춘다

### Requirement: 시뮬레이션 요청은 한도 안의 단계만 받는다

API는 `POST /simulate`의 단계가 1~16개가 아니거나, 더하는 VM의 합이 500, 더하는 노드의 합이 32를 넘거나, 모르는 노드·풀·HA 그룹을 가리키면 400
`invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 단계 수

- **WHEN** `steps`가 비었거나 17개다
- **THEN** 400이다

#### Scenario: 단계 하나의 한도

- **WHEN** VM 하나의 디스크 17개, 레이블 33개, 64자 레이블 키, 257자 레이블 값, `fail`의 노드 129개 가운데 하나를 보낸다
- **THEN** 400이다

#### Scenario: 장애 대상

- **WHEN** `fail`에 `nodes`와 `node_tag`를 모두 비우거나 둘 다 주거나, `node_tag`가 `key=value` 꼴이 아니거나, 그 레이블의 노드가 없다
- **THEN** 400이다

#### Scenario: 값이 범위 밖이다

- **WHEN** `count`·`vcpus`·`memory_mib` 0, `vcpus` 65536, `ha.priority` 101, 형식에 없는 칸 가운데 하나를 보낸다
- **THEN** 400이다

### Requirement: 단계는 앞 단계의 결과 위에 차례로 쌓인다

API는 `POST /simulate`의 단계를 요청한 차례로 같은 사본에 적용하고, 상태의 리비전과 요청이 같고 `use_load`가 `false`이면 같은 답을 돌려주어야 한다(SHALL).

#### Scenario: 네 단계를 겹친다

- **WHEN** 노드 더하기, VM 더하기, `b` 비우기, `zone=x` 장애를 `use_load: false`로 두 번 보낸다
- **THEN** 두 답의 바이트가 같다
- **AND** `zone=x` 장애는 첫 단계에서 더한 `sim-a-1`도 죽은 노드로 세고, 비운 `b`에는 놓지 않는다

#### Scenario: 부하로 순서를 매긴다

- **WHEN** `use_load`를 적지 않거나 `true`로 보낸다
- **THEN** 리더가 아는 부하로 놓을 노드의 순서를 매기고 `scored`는 `true`다
- **AND** 부하를 받지 못하면 부하 없이 세고 `scored`는 `false`다

### Requirement: 장애 단계는 HA 복구가 놓을 곳에 놓는다

API는 `fail` 단계에서 온라인이고 HA 가능하며 유지보수나 종료 중이 아닌 노드를 받을 노드로 보고 HA 복구와 같은 차례·고르기를 불러, 옮기는 VM(`moves`), 놓지 못하는
HA VM(`stranded`), 켜져 있던 HA가 아닌 VM(`not_ha`), 받을 수 있는 노드의 뒤 상태(`nodes_after`)를 답해야 한다(SHALL).

#### Scenario: 실제 복구와 견준다

- **GIVEN** 죽을 노드에 HA 그룹, `restricted` 그룹, `ha_may_violate` 규칙, `state: stopped`, HA가 아닌 VM이 섞여 있다
- **WHEN** 그 노드의 `fail`을 돌린 뒤 같은 상태에서 리더가 실제로 복구한다
- **THEN** 실제로 옮긴 노드가 `moves`의 `to_name`과 모두 같다
- **AND** 남은 VM의 `last_error`는 `stranded`의 `reason`과 같다

#### Scenario: 규칙을 어기고 놓는다

- **WHEN** 막는 규칙이 모두 `ha_may_violate`라 어기고 놓는다
- **THEN** 그 VM의 `broken_rules`에 규칙 이름이 있다

#### Scenario: 복제본으로 켠다

- **GIVEN** 노드 로컬 풀 디스크를 쓰는 HA VM의 쓸 수 있는 복제본이 노드 `b`에 있다
- **WHEN** 그 VM이 도는 노드의 `fail`을 돌린다
- **THEN** `moves`의 `to_name`은 `b`이고 `replica_at`에 그 복제본의 시점이 있다

#### Scenario: 여러 노드가 함께 죽는다

- **GIVEN** 노드 `a`·`b`가 함께 죽고 `a`의 `p`와 `b`의 `q`는 서로 떨어져야 한다
- **WHEN** 두 노드의 `fail`을 돌린다
- **THEN** `p`가 `c`로 가면 `q`는 그 자리를 세어 `d`로 간다
- **AND** 함께 죽은 노드가 TPM 상태를 가졌으면 그 사본을 가진 노드에만 놓는다

#### Scenario: 실제와 다를 수 있는 점

- **WHEN** `fail` 단계가 하나라도 있다
- **THEN** `warnings`에 리스와 HA 상태 검사를 보지 않고 동시 시작 상한은 시작만 늦춘다는 글이 있다

### Requirement: 더한 노드는 본뜬 노드의 용량과 공유 풀만 가진다

API는 `add_nodes` 단계에서 `like` 노드의 용량·구성·HA 설정을 본뜬 온라인 노드를 `sim-<like>-<번호>`로 더하되, 공유 풀만 쓰게 하고 로컬 풀은 준비되지 않은
것으로 두어야 한다(SHALL).

#### Scenario: 노드를 더하면 놓인다

- **GIVEN** 레이블 `zone=x`인 노드에만 놓는 HA VM `xvm`이 `a`에서 돌고, `zone=x` 노드는 `a`뿐이다
- **WHEN** `a`를 본뜬 `zone=x` 노드를 더한 뒤 `a`의 장애를 돌린다
- **THEN** `xvm`은 `sim-a-1`로 가고 `stranded`는 비어 있다

#### Scenario: 유지보수 중인 노드를 본뜬다

- **WHEN** `like`가 유지보수 중이거나 꺼진 노드다
- **THEN** 더한 노드는 온라인이고 유지보수가 아니다

#### Scenario: 위트니스를 본뜬다

- **WHEN** `like`가 위트니스 노드다
- **THEN** 400 `invalid_request`다

### Requirement: 더한 VM은 하나씩 스케줄러로 놓는다

API는 `add_vms` 단계에서 가짜 VM `sim-vm-<번호>`을 하나씩 HA 예약과 스케줄러에 물어 놓고, 놓은 VM(`placed`), 까닭이 붙은 놓지 못한 VM(`refused`), 디스크를
더한 풀의 뒤 상태(`pools`)를 답해야 한다(SHALL).

#### Scenario: HA 예약을 넘는다

- **GIVEN** 8192 MiB HA 노드가 둘이고 `ha_reserve`가 노드 1대다
- **WHEN** 3072 MiB HA VM 셋을 더한다
- **THEN** 둘은 놓이고 셋째는 `would use capacity reserved for HA recovery`가 든 까닭으로 `refused`에 든다

#### Scenario: GPU를 청구한다

- **GIVEN** GPU 하나를 가진 노드와 GPU 없는 노드가 있다
- **WHEN** 그 GPU 풀을 청구하는 VM 둘을 더한다
- **THEN** 하나는 GPU 노드에 놓이고 하나는 GPU가 모자란 까닭으로 거절된다
- **AND** 없는 GPU 풀이나 노드 그룹, 장치를 못 박은 청구는 400이다

#### Scenario: 풀이 넘친다

- **WHEN** 더한 디스크로 볼륨 크기의 합이 풀 전체를 넘는다
- **THEN** VM은 놓이고 그 풀의 `overflows`가 `true`다

#### Scenario: 공유 풀 디스크

- **GIVEN** 공유 풀 `ceph`를 노드 `a`만 쓸 수 있다
- **WHEN** `ceph` 디스크를 가진 VM을 더한다
- **THEN** `a`에만 놓이고, `a`에 자리가 없으면 `refused`에 든다

#### Scenario: 아키텍처가 섞여 있다

- **WHEN** 위트니스를 뺀 노드가 x86_64 둘, aarch64 하나다
- **THEN** 가짜 VM은 x86_64이고, 두 아키텍처의 수가 같으면 aarch64다

### Requirement: 비우기 단계는 비우기 Task와 같은 고르기로 옮긴다

API는 `drain` 단계에서 노드를 유지보수로 두고 일반 VM은 비우기 Task와 같은 함수로 대상 노드를 고르고 보호된 이중화 VM은 보조로 넘겨, 옮긴 VM(`moved`)과 까닭이
붙은 남는 VM(`blocked`)을 답해야 한다(SHALL).

#### Scenario: 보호된 VM의 주 노드와 보조를 차례로 비운다

- **GIVEN** `a`에서 도는 이중화 VM의 보조가 `b`이고 상태는 `protected`다
- **WHEN** 업그레이드 계획에서 `a`를 비우고 돌아온 뒤 `b`를 비우는 순서를 모의한다
- **THEN** 첫 단계의 목적지는 `b`, 다음 단계의 목적지는 `a`다

#### Scenario: 아직 보조가 준비되지 않았다

- **WHEN** `unprotected` 상태에서 주 노드를 비우는 계획을 계산한다
- **THEN** 해당 VM은 `moved`에 없고 `blocked`의 코드는 `ft_live_migration_unsupported`다

#### Scenario: 배치 규칙이 막는다

- **GIVEN** VM `stuck`은 규칙 `stay-a`로 노드 `a`에만 놓인다
- **WHEN** `a`를 비운다
- **THEN** `blocked`는 `vm_name` `stuck`, `reason` `placement rule stay-a`, `code` `placement_rule`, `params.rules` `stay-a`다

#### Scenario: 묶음 구성원이 남는다

- **GIVEN** 켜진 `p`와 `q`는 hard `affinity` 묶음이고 함께 받을 노드가 없다
- **WHEN** 두 VM이 도는 노드를 비운다
- **THEN** `p`는 고르지 못한 까닭으로, `q`는 `code` `affinity_partner`와 `params.vm` `p`로 `blocked`에 든다

#### Scenario: 로컬 풀 ISO를 넣었다

- **WHEN** 비울 VM에 노드 로컬 풀의 ISO가 들어 있다
- **THEN** `blocked`의 `code`는 `local_cdrom`이고 `params`에 `vm`·`iso`·`pool`이 있다

#### Scenario: 로컬 디스크가 있다

- **WHEN** 비울 VM 가운데 노드 로컬 풀 디스크를 쓰는 것이 있다
- **THEN** `warnings`에 스냅샷과 스토리지 마이그레이션 지원은 확인하지 않았다는 글이 있다

### Requirement: 시뮬레이션은 끝 상태의 판정과 용량을 답한다

API는 `POST /simulate`의 단계를 마친 상태에서 HA 상태를 알린 모든 노드의 N+1 판정(`readiness`, 요청의 `readiness`가 `false`이면 뺀다)과 용량(`capacity_after`)을
다시 세어 답해야 한다(SHALL).

#### Scenario: 끝 판정

- **GIVEN** `a`에만 놓을 수 있는 HA VM이 있다
- **WHEN** `a`의 장애 한 단계를 돌린다
- **THEN** `readiness.level`은 `insufficient`다

#### Scenario: 판정을 빼고 묻는다

- **WHEN** `readiness: false`로 묻는다
- **THEN** 답에 `readiness`가 없고 `capacity_after`는 있다

### Requirement: CLI는 단계 하나나 파일로 묻고 N+1 줄로 맺는다

CLI는 `orbivisorctl simulate`에서 하위 명령 하나(`simulate fail`, `simulate add-vms`, `simulate add-node`, `simulate drain`)나 `-f` 파일 가운데 하나만 받아
`POST /simulate`로 보내고, `orbivisorctl ha readiness`와 함께 끝에 N+1 판정 한 줄을 출력해야 한다(SHALL).

#### Scenario: 영역 장애

- **WHEN** `orbivisorctl simulate fail --zone zone=rack-a --no-load`를 부른다
- **THEN** 본문은 `{"steps": [{"fail": {"node_tag": "zone=rack-a"}}], "use_load": false}`다

#### Scenario: 파일

- **WHEN** 단계 목록이 든 YAML 파일을 `-f`로 준다
- **THEN** 그 목록이 `steps`로 간다
- **AND** `-f`와 하위 명령을 함께 주거나 둘 다 없으면 요청 없이 실패한다

#### Scenario: 판정을 읽는다

- **WHEN** `orbivisorctl ha readiness`를 부른다
- **THEN** 노드마다 `IF NODE FAILS`·`HA VMS`·`MOVES`·`CANNOT START`·`OVERCOMMITTED`·`SPARE MIB`·`LEVEL` 표와 `N+1: <판정> (spare <수> MiB if <노드> fails)` 줄이 있다

#### Scenario: 아직 판정이 없다

- **WHEN** 리더가 아직 세지 않았다
- **THEN** `N+1: not computed yet`을 출력한다

#### Scenario: 결과 글

- **GIVEN** 답의 `fail`에 못 켜는 VM `db1`과 `hidden_vms` 2가, `warnings`에 글 하나가 있다
- **WHEN** `orbivisorctl simulate fail svc02`를 부른다
- **THEN** `db1` 줄에 `CANNOT START`와 까닭이, 그 아래에 `2 VM(s) you cannot see are left out`과 `note: <글>`이 있다
- **AND** `--output json`이면 서버의 답을 그대로 출력한다

#### Scenario: 낡은 판정

- **WHEN** `orbivisorctl ha readiness`의 답이 `stale: true`다
- **THEN** 끝에 `(stale: …)` 줄이 있다

### Requirement: 장애 미리보기는 장애 하나를 모의 시계로 돌린다

API는 `POST /ha/simulate`를 받으면 `scenario`의 장애 하나를 사본에 넣고 `horizon_secs`(30~1800, 기본 300)까지 1초씩 돌려, 시간 순의 사건(`events`)과
시작 시 실행 노드를 알 수 있고 이중화가 소유권을 정하지 않는 실행 중인 VM의 결과(`vms`), 추정에 쓴 값(`assumptions`)을 답해야 한다(SHALL).

#### Scenario: 같은 요청

- **WHEN** 상태가 그대로인 때 같은 요청을 두 번 보낸다
- **THEN** 두 답이 같다

#### Scenario: 잘못된 요청

- **WHEN** 모르는 노드, `horizon_secs` 5나 99999, `flap`의 `times` 0이나 `cut_secs` 0, 모르는 `kind`, 노드가 없는 `partition` 가운데 하나를 보낸다
- **THEN** 400 `invalid_request`다

#### Scenario: 추정값

- **WHEN** 미리보기를 받는다
- **THEN** `assumptions`는 `election_secs` 5, `reelection_secs` 2, `power_off_secs` 3, `vm_start_secs` 3, `node_boot_secs` 60, `acpi_secs` 10,
  `daemon_restart_secs` 7이다

#### Scenario: 결과에 드는 VM

- **WHEN** 꺼진 VM과 `status.phase`가 `starting`인 VM을 포함한 클러스터에서 장애 미리보기를 시작한다
- **THEN** `spec.power`와 `status.phase`가 모두 `running`인 VM 중 `status.node` 또는 `spec.node`가 있는 VM만 후보가 된다
- **AND** 처음 실행한 노드는 `status.node`를 우선하고 없으면 `spec.node`를 쓴다

#### Scenario: 이중화가 소유권을 정하는 VM은 결과에서 뺀다

- **GIVEN** `svc02`에서 일반 HA VM `plain`과 `status.ft.state.kind`가 `protected`인 `ft`가 모두 실행 중이다
- **WHEN** `svc02`의 `power_loss`를 모의한다
- **THEN** `vms`에는 `plain`의 결과만 있다
- **AND** 보호가 끝났더라도 `status.ft.overlay`가 남아 있으면 그 VM도 `vms`에서 제외한다

#### Scenario: 투표와 노드 값

- **WHEN** 투표 멤버가 셋인 클러스터에서 돌린다
- **THEN** `voters`는 3, `majority`는 2이고, `nodes`에 노드마다의 강제 차단 방식·`fence_after_secs`·`recover_after_secs`·`power_fencing`·`links`·`leader`가 있다

#### Scenario: 셈하지 않은 것을 알린다

- **WHEN** 미리보기를 받는다
- **THEN** `warnings`에 게스트 부팅, 대상 노드의 HA 상태 검사, 디스크 잠금 대기가 빠졌다는 글이 늘 있다
- **AND** 링크가 하나뿐인 노드의 `link_one`과, wdmd 시간을 알리지 않은 노드가 있는데 `profile`을 바꿔 본 때는 그 글이 더 있다

### Requirement: 전원이 끊긴 노드의 HA VM은 복구 시간 뒤 옮겨진다

장애 미리보기는 리더가 아니고 전원 끄기 강제 차단이 없는 노드의 `power_loss`이면 노드가 알린 `recover_after_secs`가 지난 때 HA VM을 다른 노드로 옮겨 켜고,
HA가 아닌 VM은 그 노드가 다시 뜰 때까지 꺼진 채로 두어야 한다(SHALL).

#### Scenario: 22초 노드

- **GIVEN** `svc02`는 `fence_after_secs` 10, `recover_after_secs` 22이고 리더가 아니다
- **WHEN** `svc02`의 `power_loss`를 돌린다
- **THEN** `recover`는 22초이고 HA VM의 결과는 `moved`, `down_secs` 25다
- **AND** HA가 아닌 VM의 결과는 `stopped`다

#### Scenario: 전원이 돌아온다

- **GIVEN** 같은 노드다
- **WHEN** `back_after_secs` 30으로 돌린다
- **THEN** 90초에 `node_back`이 있고, HA VM은 돌아오지 않아 `moved`로 남는다
- **AND** HA가 아닌 VM은 그 노드에서 다시 켜져 결과가 `restarted`, `down_secs` 93이다

#### Scenario: 전원 끄기 강제 차단이 등록되어 있다

- **GIVEN** 같은 노드에 전원 끄기 강제 차단이 등록되어 있고 리더도 HA 노드다
- **WHEN** `overrides` 없이 돌린다
- **THEN** 10초에 `power_off_start`, 13초에 `power_off_confirmed`와 `recover`가 있다
- **AND** `back_after_secs` 30을 주어도 끈 노드의 `node_back`은 없다
- **AND** 리더가 HA 노드가 아니면 끄지 않고 22초에 `recover`가 있다

### Requirement: 관리망 끊김의 결과는 끊긴 길이를 따른다

장애 미리보기는 전원 끄기 강제 차단이 없는 노드의 `link_cut`이면 리스가 `fence_after_secs` 안에 돌아올 때 HA VM을 그대로 두고, 그 뒤 복구 전에 돌아오면
같은 노드에서 다시 켜고, `recover_after_secs`까지 이어지지 않으면 다른 노드에서 켜되, 2초 이상 끊긴 투표 멤버의 리스는 이어진 뒤 다시 뽑기 2초가 지나야 돌아오는
것으로 세어야 한다(SHALL).

#### Scenario: 짧게 끊긴다

- **GIVEN** 투표 멤버인 노드 셋의 `fence_after_secs`는 10, `recover_after_secs`는 22다
- **WHEN** 리더가 아닌 노드의 `link_cut`을 `back_after_secs` 6으로 돌린다
- **THEN** HA VM의 결과는 `unaffected`이고, 6초에 `reelection`, 8초에 `lease_back`이 있다

#### Scenario: 다시 뽑기가 강제 차단 시간을 넘긴다

- **WHEN** 같은 노드를 `back_after_secs` 9로 돌린다
- **THEN** 9초에 `reelection`, 10초에 `self_fence`, 11초에 `restart_same_node`가 있고 결과는 `restarted`, `down_secs` 4다
- **AND** `back_after_secs` 8이면 10초에 `lease_back`이 있고 결과는 `unaffected`다

#### Scenario: 강제 차단 뒤에 이어진다

- **WHEN** `back_after_secs` 15로 돌린다
- **THEN** 10초에 `self_fence`, 17초에 `restart_same_node`가 있고 결과는 `restarted`, `down_secs` 10이다

#### Scenario: 복구 뒤에 이어진다

- **WHEN** `back_after_secs` 30으로 돌린다
- **THEN** 22초에 `recover`가 있고 결과는 `moved`이며, HA가 아닌 VM은 `unaffected`다

#### Scenario: 링크 하나만 끊긴다

- **WHEN** `link_one`을 돌린다
- **THEN** 클러스터 링크가 둘 이상인 노드는 0초에 `fault`와 `link_failover`만 있고 리스가 끊기지 않으며, 하나뿐인 노드는 `link_cut`과 같다

### Requirement: 과반수와 리더를 잃는 장애를 센다

장애 미리보기는 과반수가 남지 않으면 아무 노드도 복구하지 않게 하고, 리더가 죽으면 새 리더를 뽑은 때부터 복구 시간을 다시 세어야 한다(SHALL).

#### Scenario: 노드 둘, 위트니스 없음

- **GIVEN** 두 노드가 모두 투표 멤버다
- **WHEN** 노드 둘인 클러스터에서 한 노드의 `link_cut`을 돌린다
- **THEN** `quorum_kept`는 `false`이고 0초에 `no_quorum`이 있으며 두 노드 모두 `self_fence`로 HA VM을 끈다

#### Scenario: 리더가 죽는다

- **WHEN** `recover_after_secs`가 22인 노드 셋에서 리더의 `power_loss`를 돌린다
- **THEN** 5초에 `leader_elected`, 27초에 `recover`가 있다

#### Scenario: 클러스터가 갈라진다

- **GIVEN** 노드 넷이 모두 투표 멤버다
- **WHEN** 위트니스 없는 노드 넷에서 둘을 `partition`의 `nodes`로 뗀다
- **THEN** `quorum_kept`는 `false`이고 `recover`가 없다
- **AND** 하나만 떼면 남은 셋이 과반수라 뗀 노드의 HA VM만 다른 노드로 옮긴다
- **AND** `back_after_secs`를 주면 뗀 노드가 모두 그때 다시 이어진다

### Requirement: 바로 옮기지 못하는 HA VM은 까닭과 함께 기다린다

장애 미리보기는 놓을 노드가 없는 HA VM을 까닭이 든 `recover_waiting`으로, 대상 노드의 동시 시작 수가 설정 `ha_start_concurrency`에 닿아 미룬 HA VM을
`start_queued`로 알리고 다음 초에 다시 골라야 한다(SHALL).

#### Scenario: 놓을 노드가 없다

- **GIVEN** `recover_after_secs`가 22인 노드에 그 노드에만 놓는 `restricted` 그룹의 켜진 HA VM이 있다
- **WHEN** 그 노드의 `power_loss`를 돌린다
- **THEN** 22초에 `recover_waiting`이 한 번 있고 `reason`은 `HA cannot place this VM: placement rule ha-group:<그룹>`이다
- **AND** 그 VM의 결과는 `waiting`이다

#### Scenario: 동시 시작이 찼다

- **GIVEN** `ha_start_concurrency`가 1이고, 같은 노드에 HA VM이 둘 돌며 받을 수 있는 노드는 하나다
- **WHEN** 그 노드의 `power_loss`를 돌린다
- **THEN** 22초에 한 VM은 `recover`, 다른 VM은 `start_queued`이고, 다른 VM의 `recover`는 26초다
- **AND** 두 VM의 `down_secs`는 25와 29다

### Requirement: 거듭 끊기는 노드를 불안정으로 센다

장애 미리보기는 `flap`이면 리더의 플랩 셈으로 끊김을 기록해 문턱에 이르면 `unstable`을 내고, 미리 옮기기 설정이 켜져 있으면 그 노드의 HA VM을 라이브로 옮겨야
한다(SHALL).

#### Scenario: 세 번 끊긴다

- **WHEN** 기본 설정에서 `cut_secs` 6, `gap_secs` 30, `times` 3으로 돌린다
- **THEN** 끊김 기록은 8·44·80초이고 80초에 `unstable`이 있으며 옮기기는 없다

#### Scenario: 미리 옮기기를 켰다

- **WHEN** 미리 옮기기를 켠 설정으로 같은 요청을 돌린다
- **THEN** 80초에 `premigrate`가 있고 HA VM의 결과는 `migrated`다

### Requirement: 데몬만 죽은 노드는 watchdog 시간을 따른다

장애 미리보기는 `daemon_kill`이면 orbivisord가 watchdog 시간 안에 돌아올 때 HA VM을 그대로 두고, 강제 차단 방식이 `watchdog`이고 HA VM이 도는 노드가 그
기한을 넘기면 노드를 재시작시켜야 한다(SHALL).

#### Scenario: 제때 돌아온다

- **WHEN** `back_after_secs` 없이 돌린다
- **THEN** 7초에 `daemon_back`이 있고 HA VM의 결과는 `unaffected`다

#### Scenario: 늦게 돌아온다

- **GIVEN** 노드의 watchdog 시간은 10초다
- **WHEN** `back_after_secs` 40으로 돌린다
- **THEN** 10초에 `watchdog_reset`, 22초에 `recover`가 있다

#### Scenario: wdmd 노드

- **GIVEN** `fast` 노드가 검사 간격 10초, `fire_timeout` 60초인 wdmd를 쓴다
- **WHEN** 데몬이 7초에 돌아온다
- **THEN** 7초에 `daemon_back`이 있고 `watchdog_reset`이 없으며 HA VM은 `unaffected`다. 실제 연결 인수는 `ha-recovery`에서 다룬다

#### Scenario: wdmd 기한 초과

- **WHEN** 같은 노드에서 데몬이 200초 뒤 돌아온다
- **THEN** 기한 20초에 장치 제한 60초를 더한 80초에 `watchdog_reset`, 92초에 `recover`가 있고 HA VM의 결과는 `moved`다

#### Scenario: process 강제 차단 노드

- **GIVEN** 강제 차단 방식이 `process`이고 `recover_after_secs`가 12인 노드에서 HA VM이 돈다
- **WHEN** `back_after_secs` 40으로 돌린다
- **THEN** `watchdog_reset`은 없고, 12초에 `recover`와 옛 VM이 아직 돈다는 `double_run_risk`가 있다

### Requirement: 정상 종료는 종료 정책대로 센다

장애 미리보기는 `shutdown`이면 설정 `shutdown_policy`가 정하는 동작(`freeze`·`failover`·`migrate`)을 `shutdown_policy` 사건으로 알리고 그대로 돌려야 한다(SHALL).

#### Scenario: 기본 정책으로 재부팅한다

- **WHEN** `reboot: true`로 돌린다
- **THEN** 사건의 `reason`은 `freeze`이고 `recover`가 없으며, 70초에 `node_back`이 있고 HA VM의 결과는 `restarted`다

#### Scenario: 기본 정책으로 끈다

- **GIVEN** 노드의 `recover_after_secs`는 22다
- **WHEN** `reboot: false`로 돌린다
- **THEN** 31초에 `recover`가 있다

#### Scenario: 옮기는 정책

- **WHEN** 정책이 `migrate`다
- **THEN** 끄기 전에 VM을 하나씩 비우기와 같은 고르기로 라이브로 옮기는 `migrate` 사건이 있다

### Requirement: 스토리지망과 VM망 장애는 HA 상태 검사를 따른다

장애 미리보기는 `storage_net`·`vm_net`이면 그 노드를 단일 대상으로 보는 켜진 같은 역할의 HA 상태 검사가 있을 때 `grace_secs` 뒤 그 대응을 돌리고, 없으면 영향받는
VM을 `degraded`로 답해야 한다(SHALL).

#### Scenario: 검사가 없다

- **WHEN** 스토리지 검사가 없는 노드의 `storage_net`을 돌린다
- **THEN** 공유 풀 디스크를 쓰는 VM의 결과는 `degraded`이고 사건의 `reason`은 `disk I/O errors`다

#### Scenario: 관찰만 하는 검사

- **WHEN** 맞는 검사가 관찰 모드이거나 다중 조건 검사뿐이다
- **THEN** 검사가 없는 것과 같다

#### Scenario: 전원 끄기 대응

- **GIVEN** 맞는 검사의 대응이 전원 끄기다
- **WHEN** 그 노드에 전원 끄기 강제 차단이 없다
- **THEN** 끄지 않고 영향받는 HA VM의 결과는 `degraded`다

### Requirement: 저장하지 않은 설정으로 다시 돌려 본다

장애 미리보기는 `overrides`의 `profile`(모든 HA 노드), `power_fencing`(장애 노드), `witness`를 저장하지 않고 이번 계산에만 적용해야 한다(SHALL).

#### Scenario: safe 프로필

- **WHEN** `profile: "safe"`로 돌아오지 않는 `link_cut`을 돌린다
- **THEN** `self_fence`는 30초, `recover`는 62초다

#### Scenario: 전원 끄기 강제 차단

- **GIVEN** 리더도 HA 노드이고 장애 노드의 `fence_after_secs`는 10이다
- **WHEN** `power_fencing: true`로 `power_loss`를 돌린다
- **THEN** 10초에 `power_off_start`, 13초에 `recover`가 있다

#### Scenario: 위트니스를 더한다

- **WHEN** 위트니스가 없는 노드 둘에서 `witness: true`로 `link_cut`을 돌린다
- **THEN** `voters`는 3, `quorum_kept`는 `true`이고 남은 노드의 HA VM은 `unaffected`다

#### Scenario: 있는 것을 없다고 본다

- **WHEN** 전원 끄기 강제 차단이 등록된 노드의 `power_loss`를 `power_fencing: false`로 돌린다
- **THEN** `power_off_start`가 없고 `recover`는 그 노드의 `recover_after_secs`에 있다
- **AND** 노드 둘과 위트니스 하나에서 `witness: false`로 `link_cut`을 돌리면 `voters`는 2, `quorum_kept`는 `false`다

### Requirement: 장애 미리보기 화면은 고를 때마다 서버에 다시 묻는다

웹의 `/ha-preview` 화면은 노드, 경우 카드, "바꿔 보기"를 고를 때마다 `POST /ha/simulate`를 불러 서버가 답한 시간 줄과 VM마다의 결과를 보여야 한다(SHALL).

#### Scenario: 화면을 연다

- **GIVEN** 리더가 `svc01`이고 HA 노드 `svc02`가 있다
- **WHEN** 화면을 연다
- **THEN** 리더가 아닌 `svc02`의 전원 끊김(`power_loss`)을 빈 `overrides`(`{}`)로 묻는다

#### Scenario: VM 결과를 해석한다

- **WHEN** 미리보기의 VM 결과가 `stopped`다
- **THEN** HA VM에는 다시 켜지지 않은 까닭을 시간표에서 확인하도록 안내하고 일반 VM에는 HA를 켜야 자동 복구된다고 설명한다
- **AND** `waiting`에는 메모리나 배치 규칙을 확인하는 방법을, `degraded`에는 HA 검사와 대응 설정을 설명한다

#### Scenario: 끊긴 시간을 노드에서 정한다

- **GIVEN** `svc02`의 `fence_after_secs`는 10, `recover_after_secs`는 22다
- **WHEN** 잠깐 끊김과 가운데 끊김 카드를 고른다
- **THEN** `back_after_secs`는 각각 5와 16이다

#### Scenario: 바꿔 본다

- **WHEN** 전원 끄기 강제 차단을 "있음"으로 고른다
- **THEN** `overrides`가 `{"power_fencing": true}`인 요청을 다시 보낸다

#### Scenario: 리더 장애 카드

- **WHEN** 고른 노드가 리더가 아니다
- **THEN** 리더 노드의 `power_loss`를 묻는 카드가 더 있고, 리더를 고르면 그 카드가 없다

#### Scenario: 보일 수 없는 것

- **WHEN** 서버가 요청을 거절한다
- **THEN** 화면은 그 오류 글을 보인다
- **AND** 답의 `hidden_vms`가 0보다 크면 그 수를 보이고, HA 노드가 없으면 요청을 보내지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 리더는 HA 노드 하나하나의 장애를 미리 센다 | `crates/orbivisor-api/src/ha.rs::plan` `crates/orbivisor-api/src/simulate.rs::failure_outcome` | `crates/orbivisor-api/tests/simulate.rs::the_leader_shows_ha_readiness` | 시험 |
| 판정은 가장 나쁜 노드 장애를 따른다 | `crates/orbivisor-api/src/simulate.rs::level` `crates/orbivisor-api/src/simulate.rs::readiness` | `crates/orbivisor-api/src/simulate.rs::memory_overflow_is_placed_and_flagged` `crates/orbivisor-api/src/simulate.rs::stranded_vms_are_kept_with_the_recovery_error` `crates/orbivisor-api/src/simulate.rs::a_stopped_ha_vm_is_never_stranded_by_the_limits` | 시험 |
| 받는 노드의 넘침과 메모리 위험을 따로 적는다 | `crates/orbivisor-api/src/simulate.rs::nodes_after` `crates/orbivisor-api/src/simulate.rs::OOM_RISK_PCT` `crates/orbivisor-api/src/placement.rs::ft_secondary` `crates/orbivisor-api/src/placement.rs::seat_on` `crates/orbivisor-api/src/placement.rs::Load` `crates/orbivisor-api/src/placement.rs::occupied` `crates/orbivisor-api/src/scheduler.rs::vm_small_mib` | `crates/orbivisor-api/src/simulate.rs::memory_overflow_is_placed_and_flagged` `crates/orbivisor-api/src/simulate.rs::failover_restarts_go_past_the_cpu_ratio_but_not_past_normal_memory` `crates/orbivisor-api/src/simulate.rs::estimated_use_leaves_out_the_hugepages_pool` | 시험 |
| 판정은 가장 나쁜 장애의 여유와 예약 상태를 싣는다 | `crates/orbivisor-api/src/simulate.rs::readiness` `crates/orbivisor-api/src/scheduler.rs::reserve_check` | `crates/orbivisor-api/src/simulate.rs::readiness_takes_the_worst_single_failure` `crates/orbivisor-api/src/scheduler.rs::ha_reserve_counts_allocatable_memory_under_limits` | 시험 |
| 어느 노드에 물어도 리더의 마지막 판정을 답한다 | `crates/orbivisor-api/src/simulate_api.rs::get_readiness` `crates/orbivisor-api/src/score.rs::status` `crates/orbivisor-api/src/placement_board.rs::HaBoard` | `crates/orbivisor-api/tests/simulate.rs::the_leader_shows_ha_readiness` | 시험 |
| 오래된 판정은 stale로 알리고 복구 중에도 새로 센다 | `crates/orbivisor-api/src/placement_board.rs::HaBoard` `crates/orbivisor-api/src/ha.rs::plan` | `crates/orbivisor-api/tests/simulate.rs::readiness_keeps_up_while_a_node_is_being_recovered` | 시험 |
| 모자란 판정은 노드마다 경보로 울린다 | `crates/orbivisor-api/src/alerts/engine.rs::ha_capacity_findings` `crates/orbivisor-api/src/alerts/engine.rs::ha_shortfall_text` `crates/orbivisor-types/src/alert.rs::default_safety_rules` `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` | `crates/orbivisor-api/src/alerts/engine.rs::ha_capacity_findings_follow_the_level_and_name_what_fails` `crates/orbivisor-api/tests/alerts.rs::ha_capacity_insufficient_fires_after_for_secs_and_resolves` `crates/orbivisor-api/tests/alerts.rs::capacity_default_rules_are_added_once_after_every_node_knows_capacity_forecast` | 시험 |
| 모든 온라인 노드가 기능을 알 때만 답한다 | `crates/orbivisor-api/src/simulate_api.rs::require_forecast` `crates/orbivisor-api/src/ha_sim.rs::simulate_ha` | `crates/orbivisor-api/tests/simulate.rs::simulate_needs_cluster_read_the_feature_and_a_valid_body` `crates/orbivisor-api/tests/ha_simulate.rs::ha_simulate_needs_cluster_read_the_feature_and_a_valid_body` | 시험 |
| 루트 읽기 권한으로 묻고 클러스터를 바꾸지 않는다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/simulate_api.rs::run` `crates/orbivisor-api/src/ha_sim.rs::simulate` | `crates/orbivisor-api/tests/simulate.rs::simulate_needs_cluster_read_the_feature_and_a_valid_body` `crates/orbivisor-api/tests/ha_simulate.rs::ha_simulate_needs_cluster_read_the_feature_and_a_valid_body` | 시험 |
| 볼 수 없는 VM은 수로만 답한다 | `crates/orbivisor-api/src/simulate_api.rs::Hidden` `crates/orbivisor-api/src/simulate_api.rs::hidden_vms` `crates/orbivisor-api/src/ha_sim.rs::hide` | `crates/orbivisor-api/tests/simulate.rs::simulate_hides_vms_the_caller_cannot_see` `crates/orbivisor-api/src/simulate_api.rs::drain_reasons_hide_names_the_caller_cannot_see` `crates/orbivisor-api/tests/ha_simulate.rs::ha_simulate_hides_vms_the_caller_cannot_see` | 시험 |
| 시뮬레이션은 노드마다 동시에 둘, 30초까지만 돈다 | `crates/orbivisor-api/src/simulate_api.rs::CONCURRENCY` `crates/orbivisor-api/src/simulate_api.rs::TIMEOUT` `crates/orbivisor-api/src/simulate_api.rs::simulate` `crates/orbivisor-api/src/ha_sim.rs::simulate_ha` | — | 코드 |
| 시뮬레이션 요청은 한도 안의 단계만 받는다 | `crates/orbivisor-api/src/simulate_api.rs::validate` `crates/orbivisor-api/src/simulate_api.rs::labels_ok` | `crates/orbivisor-api/tests/simulate.rs::simulate_needs_cluster_read_the_feature_and_a_valid_body` | 시험 |
| 단계는 앞 단계의 결과 위에 차례로 쌓인다 | `crates/orbivisor-api/src/simulate_api.rs::run` `crates/orbivisor-api/src/simulate_api.rs::fake_id` | `crates/orbivisor-api/tests/simulate.rs::stacked_steps_are_deterministic` `crates/orbivisor-api/src/simulate_api.rs::the_same_input_gives_the_same_bytes_in_any_list_order` | 시험 |
| 장애 단계는 HA 복구가 놓을 곳에 놓는다 | `crates/orbivisor-api/src/simulate_api.rs::fail` `crates/orbivisor-api/src/simulate_api.rs::eligible` `crates/orbivisor-api/src/simulate.rs::failure_outcome` | `crates/orbivisor-api/tests/simulate.rs::the_real_recovery_matches_the_simulation` `crates/orbivisor-api/src/simulate.rs::a_later_failed_node_counts_the_moves_of_an_earlier_one` `crates/orbivisor-api/src/simulate_api.rs::a_tpm_vm_follows_its_copy_when_the_holder_fails_too` | 시험 (실기 미확인) |
| 더한 노드는 본뜬 노드의 용량과 공유 풀만 가진다 | `crates/orbivisor-api/src/simulate_api.rs::add_nodes` | `crates/orbivisor-api/tests/simulate.rs::stacked_steps_are_deterministic` | 시험 |
| 더한 VM은 하나씩 스케줄러로 놓는다 | `crates/orbivisor-api/src/simulate_api.rs::add_vms` `crates/orbivisor-api/src/scheduler.rs::ha_capacity` | `crates/orbivisor-api/tests/simulate.rs::add_vms_refuses_past_the_ha_reserve_and_drain_reports_blocked_vms` `crates/orbivisor-api/src/simulate_api.rs::add_vms_places_gpu_requests_on_gpu_nodes_only` | 시험 |
| 비우기 단계는 비우기 Task와 같은 고르기로 옮긴다 | `crates/orbivisor-api/src/simulate_api.rs::drain` `crates/orbivisor-api/src/tasks/drain.rs::target` `crates/orbivisor-api/src/tasks/drain.rs::bundle` `crates/orbivisor-api/src/simulate_api.rs::simulate_upgrade_drain` | `crates/orbivisor-api/tests/simulate.rs::add_vms_refuses_past_the_ha_reserve_and_drain_reports_blocked_vms` `crates/orbivisor-api/src/simulate_api.rs::a_protected_vm_is_handed_to_its_second_copy` | 시험 |
| 시뮬레이션은 끝 상태의 판정과 용량을 답한다 | `crates/orbivisor-api/src/simulate_api.rs::run` `crates/orbivisor-api/src/simulate.rs::readiness` | `crates/orbivisor-api/tests/simulate.rs::stacked_steps_are_deterministic` | 시험 |
| CLI는 단계 하나나 파일로 묻고 N+1 줄로 맺는다 | `crates/orbivisorctl/src/simulate.rs::request` `crates/orbivisorctl/src/simulate.rs::nodes_table` `crates/orbivisorctl/src/simulate.rs::print_step` | `crates/orbivisorctl/src/simulate.rs::each_command_makes_one_step` `crates/orbivisorctl/src/simulate.rs::a_steps_file_is_read_as_yaml` `crates/orbivisorctl/src/simulate.rs::prints_moves_stranded_vms_and_the_n_plus_one_line` | 시험 |
| 장애 미리보기는 장애 하나를 모의 시계로 돌린다 | `crates/orbivisor-api/src/ha_sim.rs::simulate` `crates/orbivisor-api/src/ha_sim.rs::simulate_ha` `crates/orbivisor-types/src/ft.rs::ft_decides` `crates/orbivisor-types/src/ft.rs::decides` | `crates/orbivisor-api/tests/ha_simulate.rs::a_power_loss_preview_follows_the_node_times` `crates/orbivisor-api/src/ha_sim.rs::bad_requests_are_refused` `crates/orbivisor-api/tests/ha_simulate.rs::a_protected_vm_is_not_part_of_the_simulation` | 시험 (실기 미확인) |
| 전원이 끊긴 노드의 HA VM은 복구 시간 뒤 옮겨진다 | `crates/orbivisor-api/src/ha_sim.rs::power_down` `crates/orbivisor-api/src/ha_sim.rs::recover` `crates/orbivisor-api/src/ha.rs::power_off_due` | `crates/orbivisor-api/src/ha_sim.rs::power_loss_recovers_after_recover_after` | 시험 |
| 관리망 끊김의 결과는 끊긴 길이를 따른다 | `crates/orbivisor-api/src/ha_sim.rs::apply` `crates/orbivisor-api/src/ha_sim.rs::renew` `crates/orbivisor-api/src/ha_sim.rs::self_fence` `crates/orbivisor-api/src/ha_sim.rs::local_restart` | `crates/orbivisor-api/src/ha_sim.rs::link_cut_outcomes_follow_the_cut_length` `crates/orbivisor-api/src/ha_sim.rs::losing_one_of_two_links_changes_nothing` | 시험 |
| 과반수와 리더를 잃는 장애를 센다 | `crates/orbivisor-api/src/ha_sim.rs::quorum` `crates/orbivisor-api/src/ha_sim.rs::leader_tick` | `crates/orbivisor-api/src/ha_sim.rs::two_nodes_without_a_witness_fence_everything` `crates/orbivisor-api/src/ha_sim.rs::a_leader_failure_adds_the_election` | 시험 |
| 바로 옮기지 못하는 HA VM은 까닭과 함께 기다린다 | `crates/orbivisor-api/src/ha_sim.rs::recover` `crates/orbivisor-api/src/ha.rs::Starting` `crates/orbivisor-api/src/ha.rs::pick_error` | — | 코드 |
| 거듭 끊기는 노드를 불안정으로 센다 | `crates/orbivisor-api/src/ha_sim.rs::flaps` `crates/orbivisor-api/src/ha_sim.rs::premigrate` | `crates/orbivisor-api/src/ha_sim.rs::repeated_flaps_mark_the_node_unstable` | 시험 |
| 데몬만 죽은 노드는 watchdog 시간을 따른다 | `crates/orbivisor-api/src/ha_sim.rs::apply` `crates/orbivisor-api/src/ha_sim.rs::tick` | `crates/orbivisor-api/src/ha_sim.rs::a_daemon_kill_is_harmless_when_it_comes_back_in_time` `crates/orbivisor-api/src/ha_sim.rs::a_daemon_kill_on_a_wdmd_node_resets_it_only_without_a_restart` | 시험 |
| 정상 종료는 종료 정책대로 센다 | `crates/orbivisor-api/src/ha_sim.rs::shutdown` `crates/orbivisor-api/src/ha_sim.rs::policy_name` | `crates/orbivisor-api/src/ha_sim.rs::graceful_shutdown_follows_the_policy` | 시험 |
| 스토리지망과 VM망 장애는 HA 상태 검사를 따른다 | `crates/orbivisor-api/src/ha_sim.rs::network_check` `crates/orbivisor-api/src/ha_sim.rs::degrade` `crates/orbivisor-api/src/ha_health.rs::affected` | — | 코드 |
| 저장하지 않은 설정으로 다시 돌려 본다 | `crates/orbivisor-api/src/ha_sim.rs::simulate` | `crates/orbivisor-api/src/ha_sim.rs::the_profile_override_changes_the_times` `crates/orbivisor-api/src/ha_sim.rs::power_loss_recovers_after_recover_after` `crates/orbivisor-api/src/ha_sim.rs::two_nodes_without_a_witness_fence_everything` | 시험 |
| 장애 미리보기 화면은 고를 때마다 서버에 다시 묻는다 | `web/src/ha-preview/HaPreviewPage.tsx::HaPreviewPage` `web/src/ha-preview/preview.ts::presets` `web/src/ha-preview/preview.ts::overrides` `web/src/ha-preview/HaPreviewPage.tsx::Result` `web/src/stateHints/i18n/ko.json` | `web/src/ha-preview/HaPreviewPage.test.tsx` `web/src/ha-preview/preview.test.ts` | 시험 |

## 확인 메모

- **이번 증분** — 계획 177·179의 이중화 인계와 계획 180의 노드 종료 예행이 비우기 계산을 공유한다. 실제 재보호 대기는 `node-maintenance`에서 다룬다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-01-capacity-forecast-design.md`와 계획 81이 N+1 판정·`POST /simulate`·경보를 만들었다. 리뷰에서 복구
    중에도 판정을 새로 세게 했다.
  - 계획 86이 오버커밋 한도와 `limits` 칸을, 계획 94가 `add_vms`의 GPU 청구와 노드 그룹을 더했다.
  - 설계 `docs/superpowers/specs/2026-12-17-operator-experience-design.md` §5와 계획 117이 `POST /ha/simulate`와 `/ha-preview`를 만들었다.
- **실기 확인**: 계획 81은 HA VM이 없는 2노드 실험실에서 판정과 `fail`이 답하는 것만 보았고, 펜싱이 없어 실제 장애와의 비교는 못 했다고 적었다.
  계획 117은 VM 실험실에서 장애 여섯 경우의 결과가 미리보기와 같았다고 적었고, 시간을 x86 실기에서 다시 재는 것은 남은 일이라고 했다.
- **같은 함수인가**: 실제 복구, N+1(`ha.rs::plan`), `POST /simulate`의 `fail`, `POST /ha/simulate`가 모두 `recovery_round`·`may_receive`·`recovery_pick`·`count_move`를
  부른다. 부르는 쪽이 `may_receive`에 더하는 받을 노드 조건은 이렇게 다르다.
  - 실제 복구(`ha.rs::recover_vm`): 끄는 중이 아님, 리스가 `fence_after_secs`보다 새로움, 그 VM에 영향을 주는 HA 상태 검사가 실패하지 않음.
  - N+1(`ha.rs::plan`): 앞의 둘만(설계 §3.4가 정함). `POST /ha/simulate`(`ha_sim.rs::recover`)도 앞의 둘을 모의 리스로 보고, 검사를 빼는 것은 `warnings`로 알린다.
  - `POST /simulate`(`simulate_api.rs::eligible`): 온라인, HA 가능, 유지보수·종료 중이 아님. 리스와 검사를 보지 않는 것을 `warnings`로 알린다.
  - 조건 밖의 차이: 실제 복구는 미리 고른 대상이 아직 맞으면 다시 고르지 않는다. `POST /ha/simulate`는 부하 없이 고른다. 얼린 노드는 실제 복구와 `POST /ha/simulate`가 복구하지
    않지만 N+1과 `fail`은 그 노드의 HA VM도 옮기는 것으로 센다.
- **의도로 본 것**: `ha_capacity_insufficient`의 문구는 못 켜는 VM의 이름을 가리지 않는다. 설계 §3.5와 `docs/guide/capacity.md` "쓸 수 있는 때와 권한"이 경보 문구는 그대로
  둔다고 적었고, 노드 경보는 루트 `alert.read`로만 보인다(`crates/orbivisor-api/src/alerts/mod.rs::subject_owner`). 짧은 끊김이 다시 뽑기 2초 때문에 `fence_after_secs`를 넘길
  수 있는 것도 `docs/guide/ha.md` 경우 표 #3이 적었다.
- **문서와 코드의 차이**:
  - `docs/guide/capacity.md` "한계"와 설계 §3.4 — 지금 실패 중인 HA 검사가 있으면 `warnings`에 적는다 — 코드는 검사를 읽지 않고 `fail` 단계가 있으면
    늘 같은 문장(`simulate_api.rs::FAIL_WARNING`)을 싣는다.
  - `docs/guide/capacity.md` "시뮬레이션" — 비우기의 남는 까닭이 비우기 Task가 남길 것과 같다 — GPU VM과 기밀 VM은 Task가 정책에 따라 꺼서 옮기거나 끌
    수 있는데(`tasks/drain.rs`), 시뮬레이션은 늘 `gpu_live_migration_unsupported`·`confidential_live_migration_unsupported`로 남긴다.
  - 같은 절의 `drain` 줄 — 비우기 Task와 같은 차례로 옮긴다 — 시뮬레이션은 이름 순이고 Task는 재보호 대상을 뒤로 두고 HA 우선순위·메모리·이름 순이다(`simulate_api.rs::drain`).
  - 같은 절 — 400은 모르는 노드·풀·HA 그룹, 레이블 모양, 위트니스 — 코드는 모르는 노드 그룹·GPU 풀, 0인 수, 65535를 넘는 vCPU, 100을 넘는 우선순위, 형식에
    없는 칸도 거절한다.
  - 같은 절 — 단계 없이 물으면 HA 대비 탭과 같은 판정이다 — 단계가 비면 400이다(`simulate_api.rs::validate`).
  - 같은 절 — 볼 수 없는 묶음 구성원은 이름 대신 "a VM you cannot see"로 적는다 — 묶음 문구는 `an affinity partner you cannot see could not move`이고 앞의 말은 ISO 문구에만
    쓴다(`simulate_api.rs::Hidden`).
  - `docs/guide/capacity.md` "HA 대비(N+1)" — 메모리 넘침은 "못 켬"이 아니다 — 오버커밋 한도가 있으면 비상 천장에 들지 않는 VM은 `stranded`이고 판정은
    `insufficient`다(같은 안내서의 오버커밋 절은 맞게 적었다). `simulate.rs::failure_outcome`.
  - `HaReadinessReport.stale`의 API 설명, CLI의 `(stale: the leader is recovering or …)`, `docs/guide/cluster.md` 알림 표와 `alert.rs`의 `HaCapacityInsufficient` 주석 — 리더가 복구
    중이면 낡은 것으로 보고 경보를 그대로 둔다 — 코드는 센 때만 보고 복구 중에도 판정을 새로 세어 평가한다(`placement_board.rs::HaBoard`).
  - 설계 §3.7의 `degraded` 문구 `svc01 memory is allocated ×1.3` — 코드는 배율 없이 `memory is overcommitted on <노드>`다.
  - `docs/guide/ha.md` "장애 미리보기" — 400은 모르는 노드와 `horizon_secs`이고 `witness`는 하나를 더하거나 뺀다 — `flap`의 `times`·`cut_secs`와 빈 `partition`도 400이고,
    `witness: false`는 투표하는 위트니스를 모두 뺀다(`ha_sim.rs::simulate_ha`, `ha_sim.rs::simulate`).
  - 같은 절 — 리더의 판단 함수 가운데 HA 예비도 쓴다 — 장애 미리보기는 설정 `ha_reserve`를 읽지 않는다. 리더도 N+1 판정에서만 본다(`ha.rs::plan`).
- **시험이 없는 시나리오**:
  - VM 결과별 상태 설명은 코드와 한국어 문구를 대조했다.
  - "받는 노드가 보조 자리다"의 `nodes_after` 합산과 주·보조가 겹칠 때의 처리. `crates/orbivisor-api/src/placement.rs::the_secondary_takes_its_place`는 배치에서 메모리를 세는 함수만 확인한다.
  - 판정과 경보: 유지보수 노드의 판정 줄, 리더가 아닌 노드의 `GET /ha/readiness`와 503 `placement_unavailable`, 옛 리더의 409, 30초를 넘긴 `stale`과 복구 보류, 메모리 위험으로 난
    `degraded`, `stale`일 때의 경보, 못 켜는 VM이 다섯을 넘는 문구, 판정에서 빠진 노드의 경보.
  - 시뮬레이션: 비우기 뒤 실제 노드와 VM이 그대로인 것, 감사 기록, 범위를 벗어난 값 하나하나, `scored: false`, `replica_at`, 풀의 `overflows`, 공유 풀 디스크와 섞인 아키텍처의
    가짜 VM, `affinity_partner`·`local_cdrom`으로 남는 VM, `readiness: false`, `capacity_after`. 잘못된 요청의 서버 시험은 400과 422를 모두 받아들인다(코드는 400).
  - CLI와 화면: `not computed yet`, `(stale: …)` 줄, `note:` 줄, `--output json`, 화면의 오류 글과 숨긴 수와 HA 노드가 없을 때.
  - 장애 미리보기: `vms`의 실행 희망·단계 조합, 실행 노드 선택과 `overlay`만 남은 VM의 제외, `warnings`와 `majority`, 전원이 돌아온 노드, 등록된 전원 끄기 강제 차단(`overrides`로 켠 것만 시험이 있다)과 HA 노드가 아닌 리더,
    `back_after_secs` 8과 9의 경계, `partition`, `process` 강제 차단 노드, 종료 정책 `migrate`, `overrides`로 끄는 것.
  - 근거가 `코드`인 셋(동시 실행과 30초 한도, 바로 옮기지 못하는 HA VM, `storage_net`·`vm_net`)은 시나리오 모두 시험이 없다. 멈춤 표지가 `simulation_timeout`을 내는 것만 단위
    시험이 본다.
- **다루지 않는 것**:
  - 복구의 차례·고르기, 미리 고른 대상, 설정 `ha_reserve`·`ha_start_concurrency`와 409 `ha_capacity`, 자기 강제 차단 — `ha-recovery`. 복제본의 시점으로 고르기 — `local-replication`. 설정 배율·비상 천장·`limits` 셈 —
    `overcommit`.
  - 스케줄러의 거르기와 배치 규칙 — `placement-rules`, HA 그룹 — `ha-groups`. 플랩 셈과 미리 옮기기 — `ha-flap`. 전원 끄기 강제 차단과 임기마다의 한도 — `node-fencing`.
  - HA 상태 검사 — `ha-checks`, 다중 조건 검사와 관찰 모드 — `ha-check-conditions`. 유지보수와 비우기 Task(옮기는 차례도) — `node-maintenance`. 설정 `shutdown_policy`와 얼린
    노드 — `host-shutdown`.
  - `/capacity-planning` 화면(HA 대비·시뮬레이션 탭)과 `GET /capacity` — `capacity`. 같은 함수를 쓰는 전원 관리의 미리 계산 — `dpm`. `GET /placement`를 만들어
    답하는 것과 그 답의 `ha_readiness`에서 볼 수 없는 VM을 가리는 것 — `placement-scoring`(거기 담긴 판정은 이 스펙이 다룬다). 복구 보류 — `cluster-restore`. 감사 기록의 꼴 — `audit-recording`.
  - 기본 규칙을 한 번만 까는 표지, 지운 규칙을 다시 만들지 않는 것, 알림 대상 붙이기 — `alert-defaults`. 이 조건을 조건 묶음 안에 넣지 못하는 것 — `alert-rules`.
- **남은 의문**:
  - 결함 의심: 장애 미리보기의 가리기가 `events`의 일부를 빠뜨린다. `hide`는 `vms`에 든 VM만 가리는데 `vms`에는 시작할 때 켜져 돌던 VM만 있다. 복구는 꺼진 채 두는
    (`state: stopped`) HA VM과 아직 돌지 않는 HA VM도 다루므로, 그 VM의 사건에는 볼 수 있는 사람에게도 이름 대신 id가 나오고, 볼 수 없는 사람에게도 id가 남으며 `hidden_vms`에 세지
    않는다. 또 `events[].reason`은 고치지 않아 TPM 문구(`firmware.rs::tpm_unavailable`)의 VM 이름과 복제본 문구(`ha.rs::no_replica`)의 볼륨 이름이 남는다. 안내서는 볼 수 없는 VM을
    수로만 보인다고 하고 비우기의 까닭은 이름을 가린다. `crates/orbivisor-api/src/ha_sim.rs::hide`, `crates/orbivisor-api/src/ha_sim.rs::vm_name`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 보호 준비 중(`protect_pending`)인 HA VM이 판정과 `fail` 결과에서 빠진다. `recoverable`이 아니라 `moves`·`stranded`에 없고, HA가 켜져 있어 `not_ha`에도 없다. 그
    노드가 죽으면 켜지지 않는데 어디에도 보이지 않는다. 라이브 복원 중인 VM과 다른 클러스터와 주고받는 VM도 같다. `ha.rs::protected`의 주석은 준비 중인 VM을 HA가 아닌 것처럼
    다룬다고 한다. `crates/orbivisor-api/src/simulate.rs::failure_outcome`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 끄는 미리보기의 `quorum_kept`가 틀릴 수 있다. 0초의 동작만 보는데 `shutdown`의 전원 꺼짐은 10초라, 위트니스 없는 노드 둘에서 하나를 끄면 시간 줄에는
    `no_quorum`이 있어도 `quorum_kept`는 `true`다. HA 상태 검사의 전원 끄기 대응도 같다. `crates/orbivisor-api/src/ha_sim.rs::simulate`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: CLI의 N+1 줄과 `CANNOT START` 칸이 꺼진 채 두는 VM(`stays_stopped`)도 못 켜는 것으로 센다. 서버의 판정과 경보 문구는 빼므로 판정 `ok` 옆에 못 켠다는 글이 붙을 수
    있다. 볼 수 없는 VM을 세는 것은 주석과 시험이 밝힌 의도다. `crates/orbivisorctl/src/simulate.rs::stranded_count`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(대장 `Q-420`. 요구사항 "비우기 단계는 비우기 Task와 같은 고르기로 옮긴다"는 노드 고르기만 말하고 VM의 차례는 정하지 않는다): 비우기 시뮬레이션의 차례가 비우기 Task와 다르다. 시뮬레이션은 이름 순이고 Task는 재보호 대상을 뒤로 두고 HA 우선순위가 높은 것, 메모리가 작은 것, 이름 순이라 자리가 모자라면 옮겨 갈 곳과
    남는 VM이 달라진다. 계획 118이 Task의 차례만 바꿨고 시뮬레이션의 주석과 안내서는 Task와 같다고 한다. 시뮬레이션은 Task가 건너뛰는, 다른 클러스터와 주고받는 VM도 옮긴다. 같은
    함수를 쓰는 업그레이드 계획과 `dpm`의 끄기 전 계산도 같다. `crates/orbivisor-api/src/simulate_api.rs::drain`, `crates/orbivisor-api/src/tasks/drain.rs::drain`.
    `change-rehearsal`의 노드 종료 예행과 비우기 작업의 [첫 선택 차이](../../revision-834cb920.md#경보와-비우기)를 모의 노드로 확인했다. 최종 배치와 클러스터 간 이동은 미확인이다.
  - 결함 의심: 리스가 살아 있는 유지보수 노드의 남는 메모리가 리더 판정의 `spare_mib`에 든다. `POST /simulate`의 끝 판정에는 들지 않아 `spare_mib`와 `worst`가 다를 수 있다(`level`은 같다).
    안내서는 두 판정이 같고 유지보수인 대기 노드는 남는 메모리에 없다고 한다. `crates/orbivisor-api/src/ha.rs::plan`, `crates/orbivisor-api/src/simulate_api.rs::eligible`. 코드로만 확인,
    재현하지 않음.
  - 결함 의심: HA 상태 검사의 대응이 옮기기나 다른 노드에서 다시 켜기인데 받을 노드가 없으면 장애 미리보기가 그 VM에 아무 표시도 하지 않아, 디스크 오류나 망 끊김이 이어지는데도
    결과가 `unaffected`다. 같은 함수의 경고 대응과 전원을 끌 수 없는 대응은 `degraded`로 표시한다. `crates/orbivisor-api/src/ha_sim.rs::network_check`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 오버커밋 한도가 있고 CPU만 넘쳐도 경보 문구가 `memory is overcommitted on <노드>`이고 CLI도 메모리 수만 보인다.
    `crates/orbivisor-api/src/alerts/engine.rs::ha_shortfall_text`, `crates/orbivisorctl/src/simulate.rs::print_step`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 종료 정책 `migrate`의 미리보기가 hard `affinity` 묶음을 함께 옮기지 않는다. VM을 하나씩만 넘기므로 짝이 남은 노드 말고는 규칙에 막혀 옮기지 못한 것으로 보이고 까닭도
    남기지 않는다. 비우기 Task와 `drain` 단계는 묶음을 함께 옮긴다. `crates/orbivisor-api/src/ha_sim.rs::shutdown`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: `double_run_risk`가 난 VM의 결과가 `unaffected`다. 옛 VM이 꺼진 적이 없어 멈춘 시간이 0이고, 0이면 노드가 바뀌었는지 보기 전에 `unaffected`로 정한다(`end_node`는 새
    노드다). `crates/orbivisor-api/src/ha_sim.rs::response`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 로컬 풀 디스크를 가진 가짜 VM이 그 풀이 없는 노드에도 놓일 수 있다. 로컬 풀 볼륨은 노드를 고른 뒤에 더하고, 스케줄러는 모르는 볼륨을 막지 않는다. 더한 가짜 노드는
    로컬 풀이 준비되지 않은 것으로 두면서도 그런 VM을 받는다. `crates/orbivisor-api/src/simulate_api.rs::add_vms`, `crates/orbivisor-api/src/scheduler.rs::reaches_disks`. 코드로만 확인,
    재현하지 않음.
  - 결함 의심(대장 `Q-387`, 주인은 `placement-rules`): 장애 미리보기는 `ha_may_violate` 규칙을 어기는 노드로도 미리 옮기기와 검사의 옮기기를 한 것으로 보이지만, 실제는 시작이 409
    `placement_rule`로 거절된다. `crates/orbivisor-api/src/ha_sim.rs::premigrate`, `crates/orbivisor-api/src/ha_sim.rs::network_check`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(대장 `Q-394`, 주인은 `placement-scoring`): 비우기 단계도 VM마다의 부하를 비운 점수를 써서 노드 메모리를 두 번 셀 수 있다. `crates/orbivisor-api/src/simulate_api.rs::drain`.
    코드로만 확인, 재현하지 않음.
  - 의문: 맞는 HA 상태 검사가 여럿이면 장애 미리보기는 첫째만 돌린다. 계획 117에서 정한 곳을 찾지 못했다. `crates/orbivisor-api/src/ha_sim.rs::network_check`.
  - 의문: 사건 종류 `fault_end`는 형식과 화면 문구에만 있고 내보내는 코드가 없다. `crates/orbivisor-types/src/ha_sim.rs::HaSimEventKind`.
  - 의문: `flap`의 `cut_secs`와 `gap_secs`에는 위 한도가 없어 아주 큰 값의 셈이 넘칠 수 있다. `crates/orbivisor-api/src/ha_sim.rs::schedule`. 코드로만 확인.
  - 의문: 웹 화면이 답의 `warnings`를 보이지 않아 링크가 하나뿐이라는 글과 wdmd 시간을 모른다는 글이 나오지 않는다. `web/src/ha-preview/HaPreviewPage.tsx::Result`.
