# node-topology

> 기준 main `6f633c4b` (2026-12-24) · 도메인 compute · 계보 계획 64 · 안내서 `docs/guide/cluster.md#호스트-준비-예약전용-cpu와-hugepages`

## Purpose

노드는 CPU·NUMA 구성을 알리고, API·CLI·웹은 그 구성과 쓰인 몫을 보여 준다.
루트 `cluster.read`가 있는 사용자가 노드의 예약·전용·공유 CPU와 hugepages 가운데 무엇이 쓰이고 어느 VM이 쓰는지 볼 때 쓴다.

## Requirements

### Requirement: 노드가 CPU와 NUMA 구성을 알린다

Linux 노드(위트니스 제외)는 온라인 CPU, 소켓, SMT 형제, L3 묶음, NUMA 노드와 거리, hugepages 풀을 읽어 `status.topology`에 적고, 값이 바뀔
때만 다시 적어야 한다(SHALL).

#### Scenario: NUMA가 없는 커널

- **GIVEN** `/sys`에 NUMA 노드 디렉터리가 없는 호스트
- **WHEN** 노드가 구성을 읽는다
- **THEN** 모든 온라인 CPU와 `/proc/meminfo`의 전체 메모리가 든 호스트 노드 0 하나를 알리고 노드 사이 거리는 비운다

#### Scenario: 오프라인 CPU

- **WHEN** 호스트의 CPU 하나가 오프라인이다
- **THEN** CPU 목록, 호스트 노드의 CPU, 형제, L3 묶음 어디에도 그 CPU가 없다

#### Scenario: 옛 노드가 있는 클러스터

- **GIVEN** 기능 `numa`를 알리지 않는 노드가 있다
- **WHEN** 노드가 구성을 읽는다
- **THEN** `status.topology`에 적지 않고, 모든 노드가 `numa`를 알린 다음 회차에 적는다
- **AND** 노드가 클러스터에 등록할 때도 같은 조건으로 적고, 조건에 맞지 않으면 이미 적힌 값을 지우지 않는다

#### Scenario: 구성을 읽지 못했다

- **GIVEN** 구성을 한 번 읽어 적은 노드
- **WHEN** 다음에 읽을 때 `/sys`를 읽지 못한다
- **THEN** 앞에서 읽은 CPU·NUMA 노드·hugepages 값을 그대로 두고 `status.topology.error`에 까닭을 적는다

### Requirement: 노드의 구성과 쓰인 자리를 보여 준다

API `GET /nodes/{key}/topology`는 루트 `cluster.read`가 있는 사용자에게 노드의 구성, 예약·전용·공유 집합, 호스트 NUMA 노드마다의 쓴 전용 CPU와
hugepages, 배치된 VM, 노드가 응답하면 지금 값 `live`를 돌려주어야 한다(SHALL).

#### Scenario: 전용 VM이 도는 노드

- **GIVEN** 전용 CPU 가운데 일부를 전용 VM이 쓰는 노드 `n1`
- **WHEN** 관리자가 `GET /nodes/n1/topology`를 부른다
- **THEN** 200이고 `host_nodes`의 `dedicated_used`에 그 CPU가, `vms`에 그 VM의 배치가 있다

#### Scenario: 다른 노드의 지금 값

- **WHEN** 응답한 API 노드가 아닌 온라인 노드를 부른다
- **THEN** 그 노드에 물어 `live`에 빈 메모리와 빈 hugepages를 싣는다
- **AND** 오프라인이거나 5초 안에 답하지 않으면 `live`를 빼고 200이다

#### Scenario: 구성을 알리지 않은 노드

- **WHEN** 관리자가 위트니스나 macOS 노드처럼 토폴로지를 알리지 않은 노드를 부른다
- **THEN** 200이고 `topology`·`sets`·`live`가 없으며 `host_nodes`와 `vms`는 빈 배열이다
- **AND** 그 노드에 지금 값을 묻지 않는다

#### Scenario: 권한이 없다

- **WHEN** 루트 `cluster.read`가 없는 사용자가 부른다
- **THEN** 403이다

### Requirement: 클러스터의 전용 CPU와 hugepages를 요약한다

API `GET /topology/usage`는 루트 `cluster.read`가 있는 사용자에게 위트니스가 아닌 노드마다 고정할 수 있는지, 전용 CPU의 전체와 쓴 수, 크기마다
hugepages의 전체와 쓴 MiB를 이름순으로 돌려주어야 한다(SHALL).

#### Scenario: 토폴로지가 없는 노드

- **GIVEN** 토폴로지를 알리지 않은 노드
- **WHEN** 관리자가 `GET /topology/usage`를 부른다
- **THEN** 그 노드의 `pinning`은 거짓이고 전용 CPU의 전체와 쓴 수는 0이다

#### Scenario: 웹 노드 목록의 열

- **GIVEN** 전용 CPU 4개 가운데 2개, 2M 풀 2048 MiB 가운데 512 MiB를 쓰는 노드
- **WHEN** 루트 `cluster.read`가 있는 사용자가 웹의 노드 목록을 본다
- **THEN** 전용 CPU 열에 2/4, hugepages 열에 2M의 쓴 양과 전체를 보인다
- **AND** 루트 `cluster.read`가 없으면 이 API를 부르지 않고 두 칸을 `—`로 보인다

#### Scenario: 권한이 없다

- **WHEN** 루트 `cluster.read`가 없는 사용자가 부른다
- **THEN** 403이다

### Requirement: orbivisorctl로 노드의 구성을 본다

CLI는 `orbivisorctl node topology <NODE>`로 노드의 집합·호스트 노드 표·배치된 VM을 찍고, `-o json`이면 API의 답을 그대로 찍어야 한다(SHALL).

#### Scenario: 지금 값까지 본다

- **WHEN** `orbivisorctl node topology n1 --live`를 실행한다
- **THEN** 표 뒤에 호스트 노드마다 빈 메모리와 빈 hugepages를 찍는다
- **AND** 노드가 답하지 않으면 `live: the node did not answer`를 찍는다

#### Scenario: 토폴로지가 없는 노드

- **WHEN** 토폴로지를 알리지 않은 노드에 `node topology`를 실행한다
- **THEN** `node n1: no NUMA topology (only Linux nodes report one)`을 찍고 성공으로 끝난다

### Requirement: 웹 노드 상세는 CPU마다의 쓰임을 보인다

웹 화면은 루트 `cluster.read`가 있는 사용자가 위트니스가 아닌 노드를 볼 때 노드 상세의 NUMA 탭에 CPU마다 예약·공유·빈 전용·쓰는 전용과 쓰는 VM을, 호스트 노드마다
쓰인 자리를 보이고, 준비가 덜 된 것을 경고 띠로 알려야 한다(SHALL).

#### Scenario: 전용 VM이 쓰는 CPU

- **GIVEN** VM `db`가 CPU 8을 전용으로 쓰는 노드
- **WHEN** NUMA 탭을 연다
- **THEN** CPU 8은 쓰는 전용이고 `db`가 쓴다고 보인다

#### Scenario: 경고 띠

- **GIVEN** 온라인 CPU가 16개이고 예약 CPU가 없는 노드
- **WHEN** NUMA 탭을 연다
- **THEN** 예약 CPU를 두라고 권하는 줄이 보인다(온라인 CPU가 4개보다 적으면 보이지 않는다)
- **AND** `topology.error`, 노드의 `warnings`, orbivisord가 예약 CPU에서 돌지 않는다는 지금 값도 같은 띠에 보인다

#### Scenario: 보일 것이 없는 노드

- **WHEN** 토폴로지를 알리지 않은 노드의 NUMA 탭을 연다
- **THEN** 구성을 알리지 않았다는 글만 보인다
- **AND** 위트니스이거나 루트 `cluster.read`가 없으면 아무것도 보이지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 노드가 CPU와 NUMA 구성을 알린다 | `crates/orbivisord/src/topology.rs::probe` `crates/orbivisord/src/topology.rs::TopologyWatch` `crates/orbivisord/src/bootstrap.rs::register_node` | `crates/orbivisord/src/topology.rs::probes_a_two_socket_x86_host` `crates/orbivisord/src/topology.rs::a_kernel_without_numa_is_one_node` `crates/orbivisord/src/topology.rs::offline_cpus_are_left_out` `crates/orbivisord/src/checks.rs::the_topology_probe_waits_for_the_feature_and_applies_host_resources` `crates/orbivisord/src/bootstrap.rs::registration_records_the_topology` `crates/orbivisord/src/topology.rs::the_watch_applies_settings_and_keeps_the_time_when_nothing_changes` | 시험 |
| 노드의 구성과 쓰인 자리를 보여 준다 | `crates/orbivisor-api/src/numa.rs::get_node_topology` `crates/orbivisor-api/src/numa.rs::read_live` | `crates/orbivisor-api/tests/numa.rs::host_resources_are_checked_and_kept` `crates/orbivisor-peer/tests/grpc.rs::the_live_topology_is_read_from_another_node` | 시험 |
| 클러스터의 전용 CPU와 hugepages를 요약한다 | `crates/orbivisor-api/src/numa.rs::topology_usage` `web/src/nodes/NodesPage.tsx::NodesPage` | `crates/orbivisor-api/tests/numa.rs::host_resources_are_checked_and_kept` `web/src/numa/numa.test.tsx` | 시험 |
| orbivisorctl로 노드의 구성을 본다 | `crates/orbivisorctl/src/numa.rs::node_topology` | — | 코드 |
| 웹 노드 상세는 CPU마다의 쓰임을 보인다 | `web/src/numa/NodeTopologySection.tsx::NodeTopologySection` | `web/src/numa/numa.test.tsx` | 시험 |

## 확인 메모

- **계보**: 계획 64(NUMA·전용 CPU·hugepages). 설계 `docs/superpowers/specs/2026-11-19-numa-pinning-design.md`.
- **문서와 코드의 차이**:
  - 설계 §13: 노드가 답하지 않으면 `live: null`이라고 한다. 코드는 `live` 칸을 뺀다(`crates/orbivisor-api/src/numa.rs::NodeTopologyInfo`).
- **시험이 없는 시나리오**(코드로만 확인):
  - 등록 때 조건이 맞지 않아 앞 값을 두는 것, "구성을 알리지 않은 노드", 오프라인이거나 5초 안에 답하지 않는 노드의 `live`, `GET /topology/usage`의
    `pinning` 거짓, 웹 노드 목록에서 권한이 없을 때, 웹 노드 상세의 위트니스·`topology.error`·CPU 4개 미만.
  - 이 스펙을 쓰면서 시험을 돌리지 않았다.
- **다루지 않는 것**:
  - VM의 전용 CPU·게스트 NUMA·hugepages 칸과 그 권한, 자리 셈과 놓기, 스레드 고정, VM마다 놓일 수 있는 노드(`GET /vms/{key}/numa`, `vm numa`), 기능 `numa`를
    모든 노드가 알리기 전에 VM의 배치 칸을 거절하는 것 — `numa-pinning`.
  - 노드의 예약 CPU·전용 집합·hugepages 풀 설정과 검증, `node resources`와 웹의 호스트 자원 설정, 호스트 준비 경고, orbivisord 자신의 친화 — `host-reserve`.
  - 역할과 권한 — `permissions`.
- **남은 의문**:
  - 결함 의심: orbivisord를 예약 CPU에 한 번도 고정하지 못한 채 예약을 지우면 `cannot pin orbivisord to the reserved CPUs …` 경고가 orbivisord를 다시 시작할 때까지
    `warnings`에 남는다. 예약이 비고 고정한 적이 없으면 오류를 지우지 않고 돌아간다. orbivisord의 친화는 `host-reserve`의 몫이다. `crates/orbivisord/src/topology.rs::TopologyWatch`.
    코드로만 확인, 재현하지 않음.
