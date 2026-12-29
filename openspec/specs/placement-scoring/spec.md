# placement-scoring

> 기준 main `0ae8cf42` (2026-12-29) · 도메인 placement · 계보 계획 53, 86, 112, 147, 177 · 안내서 `docs/guide/ha.md#최적-배치`

## Purpose

노드가 리스 갱신에 실어 보낸 실제 부하로 리더가 노드마다의 CPU·메모리 사용률을 세고, 스케줄러가 VM을 놓을 노드를 고를 때 그 사용률로 후보의 점수를
매긴다. 만들기·켜기, HA 복구, 비우기, 규칙 바로잡기가 같은 점수를 쓴다. 운영자는 `GET /placement`와 `orbivisorctl placement status`로 노드마다의
부하를 보고, 클러스터 관리자가 고른 정책(`balance`, `pack`)이 앞에 둘 노드를 정한다.

## Requirements

### Requirement: 배치 상태는 리더가 만들어 어느 노드에서나 준다

API는 `GET /placement`에 리더가 만든 상태로 답하고, 리더가 아닌 노드가 리더에서 3초 안에 받지 못하면 503 `placement_unavailable`로 답해야
한다(SHALL).

#### Scenario: 리더가 아닌 노드에 묻는다

- **GIVEN** 두 노드 클러스터에서 리더의 5분 CPU 사용률이 90%, 다른 노드가 10%다
- **WHEN** 리더가 아닌 노드에 `GET /placement`를 부른다
- **THEN** 200이고 `leader`는 리더 노드의 id이며, 두 노드의 `cpu5_pct`는 900과 100이다

#### Scenario: 리더에서 받지 못한다

- **GIVEN** 리더가 노드 사이 연결로 배치 상태를 주지 않는다
- **WHEN** 리더가 아닌 노드에 `GET /placement`를 부른다
- **THEN** 503 `placement_unavailable`이다
- **AND** 리더 노드에 같은 요청을 부르면 200이다

#### Scenario: `cluster.read`가 없다

- **WHEN** 루트의 `cluster.read`가 없는 사용자가 `GET /placement`를 부른다
- **THEN** 403 `forbidden`이다

### Requirement: 배치 상태는 위트니스가 아닌 노드마다 부하를 보인다

API는 `GET /placement`의 `nodes`에 위트니스를 뺀 모든 노드를 이름 순으로 담고, 백분율은 0.1% 단위 정수로, `mem_total_mib`는 호스트 예약을
뺀 노드 메모리(설정 `overcommit`이 있으면 hugepages 풀도 뺀다)로 답해야 한다(SHALL).

#### Scenario: 요약이 있는 노드

- **GIVEN** 메모리 8192 MiB, 자동 호스트 예약 1433 MiB인 노드가 사용 메모리 1024 MiB를 알렸다
- **WHEN** `GET /placement`를 부른다
- **THEN** 그 노드의 `mem_used_mib`는 1024, `mem_total_mib`는 6759이고 `age_secs`는 30보다 작다

#### Scenario: 신선한 요약이 없는 노드

- **GIVEN** 온라인인 노드의 마지막 부하 요약이 31초 전 것이다
- **WHEN** `GET /placement`를 부른다
- **THEN** 그 노드의 줄에는 `cpu1_pct`, `cpu5_pct`, `mem_used_mib`, `age_secs`가 없고 `mem_allocated_mib`와 `vms`는 있다

#### Scenario: 오버커밋 한도가 있다

- **GIVEN** 설정 `overcommit`이 있고 노드에 hugepages 풀이 있다
- **WHEN** `GET /placement`를 부른다
- **THEN** `mem_total_mib`와 `mem_allocated_mib`는 hugepages 풀과 hugepages VM을 뺀 보통 메모리의 값이다

### Requirement: 배치 상태에 요청자가 볼 수 있는 만큼의 HA 대비 판정을 싣는다

API는 `GET /placement`의 `ha_readiness`에 리더가 마지막으로 센 N+1 판정을 `GET /ha/readiness`와 같은 꼴로 싣고, 요청자가 볼 수 없는 못 켜는 VM은 빼고 그
수만 노드마다 `hidden_vms`로 답해야 한다(SHALL).

#### Scenario: 못 켜는 VM을 볼 수 없다

- **GIVEN** 노드 `a`가 죽으면 HA VM `y`를 켤 곳이 없고, 사용자는 루트의 `cluster.read`만 있어 VM을 하나도 볼 수 없다
- **WHEN** 리더가 판정을 센 뒤 그 사용자가 `GET /placement`를 부른다
- **THEN** `ha_readiness.readiness`의 노드 `a` 줄은 `hidden_vms`가 1이고 답 어디에도 `y`라는 이름이 없다

#### Scenario: 못 켜는 VM을 볼 수 있다

- **GIVEN** 같은 판정이 있다
- **WHEN** 관리자가 `GET /placement`를 부른다
- **THEN** 답에 `y`의 이름이 있다

#### Scenario: 아직 센 적이 없다

- **WHEN** 리더가 판정을 한 번도 세지 않은 때 `GET /placement`를 부른다
- **THEN** 200이고 `ha_readiness`에 `readiness`가 없으며 `stale`은 `true`다

### Requirement: 노드는 부하 요약을 리스 갱신에 실어 보낸다

노드는 지난 1분과 5분의 평균 CPU 사용률, 사용 메모리, 도는 VM마다의 5분 평균 CPU 사용률과 RSS를 요약해 새 요약마다 한 번 리스 갱신으로
리더에 보내야 한다(SHALL).

#### Scenario: 새 요약이 없는 갱신

- **GIVEN** 노드가 요약을 한 번 보냈고 그 뒤 새로 잰 것이 없다
- **WHEN** 노드가 리스를 다시 갱신한다
- **THEN** 리더가 가진 그 노드의 요약과 받은 시각이 그대로다

#### Scenario: 리더에 닿지 못한 요약

- **GIVEN** 네트워크가 끊겨 새 요약을 실은 갱신이 실패했다
- **WHEN** 연결이 돌아온 뒤 노드가 리스를 갱신한다
- **THEN** 그 갱신이 요약을 다시 싣는다

#### Scenario: 요약에 담는 VM

- **WHEN** 마지막 측정이 15초보다 오래된 VM이 있거나 VM이 256개를 넘는다
- **THEN** 오래된 VM은 빠지고, 남은 VM은 RSS가 큰 것부터 256개만 담긴다

#### Scenario: 잴 수 없는 노드

- **WHEN** 노드가 5분 CPU 사용률도 사용 메모리도 재지 못했다
- **THEN** 요약을 보내지 않는다

### Requirement: 사용률은 30초 안의 요약과 할당으로 센다

리더는 받은 지 30초가 지나지 않은 노드 요약만 써서 CPU 사용률은 5분 평균으로, 메모리 사용률은 요약에서 빠진 VM의 할당으로 보정한 실제 사용과
이중화 보조의 체크포인트를 포함한 할당 중 큰 값으로 세야 한다(SHALL).

#### Scenario: 할당이 실제보다 크다

- **GIVEN** 노드에서 켜기로 된 VM이 모두 요약에 있고, 그 메모리 합이 노드의 사용 메모리보다 크다
- **WHEN** 리더가 메모리 사용률을 센다
- **THEN** 할당 메모리로 센다

#### Scenario: 요약 뒤에 놓인 VM

- **GIVEN** 메모리 8192 MiB인 노드가 사용 메모리 4096 MiB를 알린 뒤, 요약에 없는 512 MiB VM 둘이 그 노드에 놓였다
- **WHEN** 리더가 `mem_use_pct`를 센다
- **THEN** 실제 사용을 5120 MiB로 보아 625(62.5%)다
- **AND** 요약이 VM 256개로 찼으면 빠진 VM이 실제에 들었는지 모르므로 더하지 않는다

#### Scenario: 오버커밋 한도가 있을 때의 메모리

- **GIVEN** 설정 `overcommit`이 있다
- **WHEN** 리더가 메모리 사용률을 센다
- **THEN** 할당에서 hugepages 실행분을 빼되 이중화 보조의 체크포인트는 보통 메모리로 세고, hugepages 풀과 호스트 예약을 뺀 보통 메모리로 나눈다

#### Scenario: 요약이 없는 노드

- **GIVEN** 노드 a와 b는 신선한 요약이 있고 c는 없다
- **WHEN** 리더가 `cpu_use_pct`와 `mem_use_pct`를 센다
- **THEN** c의 CPU는 a와 b의 평균이고 메모리는 할당 메모리의 비율이다

#### Scenario: 30초를 넘긴 요약과 위트니스

- **GIVEN** 한 노드의 요약은 31초 전 것이고, 위트니스의 요약은 방금 받았다
- **WHEN** 리더가 노드 부하를 모은다
- **THEN** 노드 사용률에는 둘 다 쓰지 않는다
- **AND** 31초 전 요약의 VM별 부하는 더 최근의 노드 요약에 그 VM이 없으면 배치 점수를 매길 때 쓸 수 있다. 받은 지 5분이 되면 이 부하도 쓰지 않는다

#### Scenario: 요약에서 이중화 보조가 빠졌다

- **GIVEN** 오버커밋 한도가 있고 1024 MiB `hugepages` VM의 보조가 있는 노드가 사용량 4096 MiB를 알렸지만 요약의 VM 목록에는 이 VM이 없다
- **WHEN** 목록에 VM이 256개 미만이고 리더가 메모리 사용률을 센다
- **THEN** 보통 메모리 할당에는 보조의 체크포인트 1024 MiB만 더한다
- **AND** 실제 사용을 보정할 때는 보조의 실행분과 체크포인트를 합친 `allocated_mib` 2048 MiB를 더해 6144 MiB로 본다
- **AND** 목록이 256개로 찼으면 빠진 보조의 할당을 실제 사용에 더하지 않는다

### Requirement: 배치 점수는 VM을 놓은 뒤의 사용률로 매긴다

스케줄러는 후보 노드마다 놓을 VM의 CPU 몫과 메모리를 더한 뒤의 사용률로 점수를 매기고, VM의 부하는 5분이 지나지 않은 요약에서 가져와야
한다(SHALL).

#### Scenario: CPU 몫

- **GIVEN** CPU 16개인 노드의 5분 CPU 사용률이 50%이고, vCPU 4개인 VM의 5분 CPU 사용률이 50%다
- **WHEN** 그 노드에 VM을 놓을 때의 점수를 매긴다
- **THEN** VM의 몫 12.5%포인트를 더한 62.5%를 CPU 사용률로 본다
- **AND** VM의 부하를 모르면 몫은 0이다

#### Scenario: 놓을 VM의 메모리

- **GIVEN** 메모리 8192 MiB인 노드가 사용 메모리 6144 MiB를 알렸고, 그 노드의 VM은 모두 요약에 있다
- **WHEN** RSS가 512 MiB로 알려진 1024 MiB VM을 놓을 때의 점수를 매긴다
- **THEN** 6656 MiB, 곧 81.25%를 메모리 사용률로 본다
- **AND** 놓을 VM의 RSS를 모르면 그 VM의 할당 메모리를 더한다

#### Scenario: 죽은 노드의 VM

- **GIVEN** 리스가 끊긴 노드의 마지막 요약이 40초 전 것이고, 거기 있던 vCPU 4개 VM의 CPU 사용률이 50%였다
- **WHEN** CPU 4개이고 CPU 사용률이 50%인 노드에 그 VM을 놓을 때의 점수를 매긴다
- **THEN** CPU 사용률을 100%로 본다
- **AND** 마지막 요약이 5분 전 것이면 그 VM의 부하를 모르는 것으로 본다

#### Scenario: 모드가 `off`다

- **WHEN** 설정 `placement`의 모드가 `off`일 때 VM을 놓을 노드를 고른다
- **THEN** 점수를 그대로 쓴다

### Requirement: `balance`는 여유가 큰 노드를, `pack`은 넘치지 않는 바쁜 노드를 앞에 둔다

스케줄러는 정책이 `balance`이면 CPU 여유와 메모리 여유의 합이 큰 노드에, `pack`이면 CPU 80%와 메모리 90%를 넘지 않는 노드 가운데 사용률의 합이
큰 노드에 더 큰 점수를 주어야 한다(SHALL).

#### Scenario: `balance`

- **GIVEN** 메모리 사정이 같은 두 노드의 CPU 사용률이 70%와 20%다
- **WHEN** 정책 `balance`로 VM을 놓을 노드를 고른다
- **THEN** 20%인 노드다

#### Scenario: `pack`

- **GIVEN** 같은 두 노드가 있다
- **WHEN** 정책 `pack`으로 VM을 놓을 노드를 고른다
- **THEN** 70%인 노드다
- **AND** 바쁜 노드의 CPU 사용률이 90%이면 다른 노드다

#### Scenario: 넘치는 노드끼리

- **WHEN** 정책이 `pack`이고 놓은 뒤의 사용률이 모든 후보에서 CPU 80%나 메모리 90%를 넘는다
- **THEN** 덜 쓴 노드가 앞이다
- **AND** 꼭 80%와 90%인 노드는 넘치지 않은 것으로 본다

### Requirement: 리더가 아닌 노드는 노드를 고를 때만 리더에 부하를 묻는다

리더가 아닌 노드의 API는 VM을 놓을 노드를 골라야 할 때만 리더에 부하를 1초까지 묻고, 받지 못하면 부하 없이 놓으며 5초 동안 다시 묻지 않아야
한다(SHALL).

#### Scenario: 리더가 아는 부하로 놓는다

- **GIVEN** 리더 노드의 CPU 사용률은 90%, 다른 노드는 10%이고, 켜진 VM 하나가 이미 그 다른 노드에 있다
- **WHEN** 리더가 아닌 노드에 노드를 정하지 않은 VM의 켜기를 부른다
- **THEN** 10%인 노드에 놓는다
- **AND** 정책은 요청을 받은 노드가 읽은 설정을 쓴다

#### Scenario: 노드를 고르지 않는 요청

- **WHEN** 노드를 정한 VM을 만들어 켜거나, 노드 없이 꺼진 채 VM을 만든다
- **THEN** 리더에 부하를 묻지 않는다

#### Scenario: 리더가 답하지 못한다

- **GIVEN** 리더가 배치 상태를 주지 못한다
- **WHEN** 리더가 아닌 노드에서 노드를 정하지 않은 VM 둘을 켠 채로 잇따라 만든다
- **THEN** 둘 다 201이고 노드가 정해지며, 리더에는 한 번만 묻는다

### Requirement: CLI는 배치 상태를 줄과 표로 보인다

CLI는 `placement status`에서 설정, 불균형, 마지막과 다음 실행, 쉬는 까닭을 줄로, 노드마다의 부하를 표로 보이고, 없는 값은 `-`로 보여야
한다(SHALL).

#### Scenario: 아직 회차가 없다

- **GIVEN** 설정이 기본값이고 상태에 불균형과 실행 시각이 없다
- **WHEN** `orbivisorctl placement status`를 실행한다
- **THEN** `mode: recommend  policy: balance  threshold: 15%`, `imbalance: -`, `last run: -  next run: -`를 보이고 `paused:` 줄은 없다

#### Scenario: 쉬고 있다

- **GIVEN** 상태의 `paused`가 `a node is in maintenance`이고 불균형이 210(CPU 182, 메모리 238)이다
- **WHEN** `orbivisorctl placement status`를 실행한다
- **THEN** `imbalance: 21.0% (cpu 18.2%, memory 23.8%)`와 `paused: a node is in maintenance`를 보인다

#### Scenario: 요약이 없는 노드의 행

- **WHEN** 노드의 상태에 `cpu1_pct`·`cpu5_pct`·`mem_used_mib`·`age_secs`가 없다
- **THEN** 그 행의 `CPU1`·`CPU5`·`MEM_USED`·`AGE`는 `-`이고 `CPU%`와 `MEM_ALLOC`은 값을 보인다

### Requirement: 같은 점수에서 USB 위치 반영

배치기는 후보의 점수까지 같은 경우에만 VM이 참조하는 USB 장치가 있는 노드를 우선해야 한다(SHALL).

#### Scenario: 장치가 없는 후보의 점수가 더 높다

- **WHEN** 같은 우선순위와 벌점에서 장치가 없는 노드의 점수가 더 높다
- **THEN** 점수가 높은 노드를 고른다. 장치를 참조해도 원격 노드를 배제하지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 배치 상태는 리더가 만들어 어느 노드에서나 준다 | `crates/orbivisor-api/src/placement_api.rs::get_placement` `crates/orbivisor-api/src/score.rs::status` `crates/orbivisor-api/src/score.rs::read_leader` `crates/orbivisor-api/src/score.rs::STATUS_READ_TIMEOUT` `crates/orbivisor-api/src/placement_board.rs::PlacementStatusSource` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/two_nodes.rs::a_follower_reads_placement_and_places_with_the_leader_loads` `crates/orbivisor-api/tests/two_nodes.rs::placement_is_unavailable_when_the_leader_does_not_serve_it` | 시험 |
| 배치 상태는 위트니스가 아닌 노드마다 부하를 보인다 | `crates/orbivisor-api/src/placement_board.rs::placement_status` `crates/orbivisor-api/src/placement_board.rs::permille` `crates/orbivisor-api/src/scheduler.rs::memory_less_reserve_mib` `crates/orbivisor-api/src/scheduler.rs::small_memory_mib` `crates/orbivisor-types/src/placement.rs::NodeLoadView` | `crates/orbivisor-api/tests/two_nodes.rs::a_follower_reads_placement_and_places_with_the_leader_loads` | 시험 |
| 배치 상태에 요청자가 볼 수 있는 만큼의 HA 대비 판정을 싣는다 | `crates/orbivisor-api/src/placement_board.rs::placement_status` `crates/orbivisor-api/src/placement_board.rs::HaBoard` `crates/orbivisor-api/src/placement_api.rs::get_placement` `crates/orbivisor-api/src/simulate_api.rs::Hidden` | `crates/orbivisor-api/tests/simulate.rs::the_leader_shows_ha_readiness` | 시험 |
| 노드는 부하 요약을 리스 갱신에 실어 보낸다 | `crates/orbivisord/src/metrics/store.rs::summary` `crates/orbivisord/src/metrics/sampler.rs::tick` `crates/orbivisor-cluster/src/cluster.rs::set_lease_load` `crates/orbivisor-types/src/placement.rs::truncate_vms` | `crates/orbivisor-cluster/tests/lease.rs::renewals_carry_a_new_load_summary_once` `crates/orbivisor-cluster/tests/lease.rs::load_summaries_keep_at_most_the_largest_vms` `crates/orbivisord/src/metrics/store.rs::summary_averages_node_cpu_over_one_and_five_minutes` `crates/orbivisord/src/metrics/store.rs::summary_has_fresh_vms_only` `crates/orbivisord/src/metrics/sampler.rs::each_tick_hands_the_load_summary_to_the_lease` | 시험 |
| 사용률은 30초 안의 요약과 할당으로 센다 | `crates/orbivisor-api/src/score.rs::node_use` `crates/orbivisor-api/src/score.rs::from_leases` `crates/orbivisor-api/src/score.rs::LOAD_STALE` `crates/orbivisor-api/src/score.rs::VM_LOAD_STALE` `crates/orbivisor-api/src/placement.rs::unreported_mib` `crates/orbivisor-api/src/placement.rs::small_free` `crates/orbivisor-api/src/placement.rs::allocated_mib` `crates/orbivisor-api/src/placement.rs::load_on` `crates/orbivisor-api/src/placement.rs::seat_on` `crates/orbivisor-api/src/placement.rs::ft_secondary` `crates/orbivisor-api/src/placement.rs::Load` `crates/orbivisor-api/src/scheduler.rs::vm_small_mib` `crates/orbivisor-types/src/placement.rs::MAX_LOAD_VMS` | `crates/orbivisor-api/src/score.rs::memory_is_the_larger_of_actual_and_allocated` `crates/orbivisor-api/src/score.rs::vms_placed_after_the_summary_count_their_memory` `crates/orbivisor-api/src/score.rs::a_node_without_a_summary_gets_the_mean_cpu_of_the_others` `crates/orbivisor-api/src/score.rs::stale_summaries_are_ignored` `crates/orbivisor-api/src/score.rs::vm_loads_of_a_dead_node_count_for_five_minutes` | 시험 |
| 배치 점수는 VM을 놓은 뒤의 사용률로 매긴다 | `crates/orbivisor-api/src/score.rs::node_use` `crates/orbivisor-api/src/score.rs::vm_cpu_share` `crates/orbivisor-api/src/score.rs::VM_LOAD_STALE` `crates/orbivisor-api/src/placement.rs::score_with` | `crates/orbivisor-api/src/score.rs::the_vm_share_is_its_cpu_times_vcpus_over_node_cpus` `crates/orbivisor-api/src/score.rs::memory_is_the_larger_of_actual_and_allocated` `crates/orbivisor-api/src/score.rs::vm_loads_of_a_dead_node_count_for_five_minutes` | 시험 |
| `balance`는 여유가 큰 노드를, `pack`은 넘치지 않는 바쁜 노드를 앞에 둔다 | `crates/orbivisor-api/src/score.rs::score` `crates/orbivisor-api/src/score.rs::PACK_CPU_LIMIT` `crates/orbivisor-api/src/score.rs::PACK_MEMORY_LIMIT` | `crates/orbivisor-api/src/score.rs::balance_prefers_free_cpu_and_memory` `crates/orbivisor-api/src/score.rs::pack_prefers_the_busiest_node_that_does_not_overflow` `crates/orbivisor-api/src/scheduler.rs::picks_the_node_with_less_cpu_load_when_memory_is_equal` | 시험 |
| 리더가 아닌 노드는 노드를 고를 때만 리더에 부하를 묻는다 | `crates/orbivisor-api/src/score.rs::scorer` `crates/orbivisor-api/src/score.rs::SCORER_READ_TIMEOUT` `crates/orbivisor-api/src/score.rs::SCORER_READ_BACKOFF` `crates/orbivisor-api/src/vms.rs::start_picks` | `crates/orbivisor-api/tests/two_nodes.rs::a_follower_asks_the_leader_only_when_it_picks_a_node` `crates/orbivisor-api/tests/two_nodes.rs::a_follower_reads_placement_and_places_with_the_leader_loads` | 시험 |
| CLI는 배치 상태를 줄과 표로 보인다 | `crates/orbivisorctl/src/cli.rs::placement_status_lines` `crates/orbivisorctl/src/cli.rs::placement_node_row` | `crates/orbivisorctl/src/cli.rs::placement_status_lines_and_rows` | 시험 |
| 같은 점수에서 USB 위치 반영 | `crates/orbivisor-api/src/placement.rs::compare` `crates/orbivisor-api/src/placement.rs::best` | — | 코드 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-11-11-availability-scale-design.md` §8.3과 계획 53이 부하 요약, 점수, 균형 조정기를 넣었다. 뒤 계획은
  코드의 계획 번호 주석으로 확인했다: 86(오버커밋 한도), 112(요약 뒤에 놓인 VM의 메모리), 147(호스트 예약).
- **문서와 코드의 차이**:
  - `docs/guide/ha.md#최적-배치` — 상태와 추천은 "로그인한 누구나" 읽는다(핸들러의 API 설명도 같다) — 루트의 `cluster.read`가 있어야 하고 없으면 403이다.
  - 같은 절 — 메모리 사용률의 분모는 "노드 메모리" — 오버커밋 한도가 있으면 보통 메모리(hugepages 풀과 호스트 예약을 뺀 것)이고, `mem_total_mib`는
    한도가 없어도 호스트 예약을 뺀 값이다.
  - 같은 절의 "점수" — 실제 사용은 요약의 사용 메모리에 VM RSS를 더하고 뺀 것이다 — 요약에 없는 VM의 할당 메모리도 더하고, 놓을 VM의 RSS를 모르면
    할당 메모리를 더한다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 배치 상태는 리더가 만들어 어느 노드에서나 준다: "`cluster.read`가 없다".
  - 배치 상태는 위트니스가 아닌 노드마다 부하를 보인다: "신선한 요약이 없는 노드", "오버커밋 한도가 있다".
  - 배치 상태에 요청자가 볼 수 있는 만큼의 HA 대비 판정을 싣는다: "아직 센 적이 없다"(시험은 같은 때의 `GET /ha/readiness`만 본다).
  - 사용률은 30초 안의 요약과 할당으로 센다: "오버커밋 한도가 있을 때의 메모리"와 "요약에서 이중화 보조가 빠졌다". 요약의 상한은 일반 VM으로 시험했고 `crates/orbivisor-api/src/placement.rs::the_secondary_takes_its_place`는 `hugepages` 보조의 두 메모리 몫을 따로 확인한다.
  - 배치 점수는 VM을 놓은 뒤의 사용률로 매긴다: "모드가 `off`다".
  - 리더가 아닌 노드는 노드를 고를 때만 리더에 부하를 묻는다: 1초와 5초라는 값, 정책을 읽는 곳.
- **다루지 않는 것**:
  - 정책·모드·문턱의 저장과 기본값(설정 `placement`)과 그것을 바꾸는 권한, 기능 `placement` — `optimal-placement`
  - 상태 답의 `imbalance`, `last_run`, `next_run`, `paused`, `recommendations`, `hidden_recommendations` 칸이 정해지는 규칙(불균형의 셈, 회차, 쉬는 까닭, 추천,
    볼 수 없는 VM 가리기) — `optimal-placement`
  - 추천 목록과 적용, 균형 옮기기와 규칙 바로잡기, 웹 화면 `/placement`, CLI `placement set`·`placement recommendations`·`placement apply` — `optimal-placement`
  - 노드를 거르는 조건, hard·soft 규칙의 뜻, 후보를 견주는 차례(우선순위 → 벌점 → 점수 → 메모리)와 부하를 아는 후보가 없을 때 점수를 0으로 두는 것 —
    `placement-rules`
  - 할당 가능 vCPU·메모리의 셈 — `overcommit`, 호스트 예약 — `host-reserve`
  - `GET /placement`의 `ha_readiness`에 담긴 판정을 세는 것과 `stale`이 되는 때 — `ha-simulation`, `dpm` 칸 — `dpm`
  - 측정과 지표 — `metrics`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 리더가 아닌 노드의 배치와 노드 비우기는 노드 메모리를 두 번 센다. 지금 동작 — 두 길은 VM마다의 부하 목록을 비우는데, 점수의 셈은
    요약에 없는 VM을 요약 뒤에 놓인 것으로 보아 할당 메모리를 실제 사용에 더한다. 목록이 비면 그 노드의 모든 VM이 한 번 더 더해져, 메모리 8192, 사용
    4096, 할당 3072 MiB인 노드가 리더에서는 50%, 리더가 아닌 노드에서는 87.5%다. 의심하는 까닭 — 더하기는 계획 112가 요약 뒤에 놓인 VM만 세려고
    넣었고, 구현 기록은 리더와 다른 노드의 계산이 같아야 한다고 적는다. `pack`은 90% 상한에 일찍 걸린다. 앵커 —
    `crates/orbivisor-api/src/score.rs::node_use`, `crates/orbivisor-api/src/score.rs::from_status`, `crates/orbivisor-api/src/score.rs::without_vms`,
    `crates/orbivisor-api/src/placement.rs::unreported_mib`, `crates/orbivisor-api/src/tasks/drain.rs::drain`, `crates/orbivisor-api/src/simulate_api.rs::drain`.
  - 불균형의 메모리 사용률은 요약에 없는 VM의 할당을 실제 사용에 더하지 않아 `mem_use_pct`와 다를 수 있다. `balance.rs`의 머리 주석은 같은 셈이라고
    한다. 다음 요약이 오면 풀린다. 앵커 — `crates/orbivisor-api/src/balance.rs::Slot`, `crates/orbivisor-api/src/score.rs::node_use`.
  - 한도가 없고 호스트 예약이 있으면 `mem_use_pct`는 노드 메모리 전체로 나누고, `mem_total_mib`와 불균형의 셈은 예약을 뺀 메모리로 나눈다. 화면의 막대와
    전체 메모리가 맞지 않는데 의도인지 정하지 못했다. 앵커 — `crates/orbivisor-api/src/score.rs::node_use`, `crates/orbivisor-api/src/balance.rs::memory_total`,
    `crates/orbivisor-api/src/placement_board.rs::placement_status`.
