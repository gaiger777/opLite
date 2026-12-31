# 계획 196 3부: 복제 시점으로 시험·장애 조치·되돌리기

> **끝(2027-01-01, 0.1.64).**

설계: [2026-12-31-plan196-dr-replication-design.md](../specs/2026-12-31-plan196-dr-replication-design.md) §3. 앞: [2부](2026-12-31-plan196-dr-2-engine.md).

**목표:** DR 계획의 시험·장애 조치·계획된 이전이 백업 사본과 복제 시점 가운데 새것을 쓴다. 장애 조치 시간은 디스크 크기와 무관하다. 되돌리기는 달라진 조각만 보낸다.

## 정한 것

0. **VM 설정은 백업 세션이 준다**(`/firmware/vm-spec`). `GET /vms`의 답은 비밀을 `********`로 가리므로 그것을 남기면 되살린 VM의 게스트 비밀번호와 user-data가 그 글자가 된다. 감싼 디스크 키는 넣지 않는다.
1. **시점을 사본의 모양으로 바꿔 넣는다.** 엔진의 순수 함수(보호 상태·준비·복구 지점 고르기·상태 기계)는 `&[Backup]`을 받는다. `recovery_copies(replica, source_ca, limit) -> Vec<Backup>`가 시점마다 `Backup` 모양 하나(id = 시점 id, 이름 = `web1@2026-12-31T09:41:00Z`, 출처 = 운영 CA, `ready`, 부모 없음)를 만들어 목록 뒤에 붙인다. 함수의 모양과 시험 2천 줄이 그대로다. 실행과 보고에는 모든 시점을, 1분마다 도는 보호 상태 셈에는 가장 새것 하나만 만든다(새것 셋으로 자르면 실행하는 동안 쌓인 새 시점이 고른 시점을 밀어낸다). 만든 것은 저장하지 않는다.
   VM 설정을 풀지 못하는 시점(운영 쪽이 더 새 버전)은 넣지 않고 준비 상태의 문제로 알린다.
2. **`VmProtection.kind`·`DrStep.kind`**(`backup`이면 쓰지 않음 | `replica`): 화면이 백업으로 가는 링크를 달지 않는다.
3. **Task 하나 `ReplicaRecover{replica, point, name, folder, remap, test}`**(대상 = 새 VM id, 노드 = 복제를 맡은 노드). 하는 일은 `BackupRestore`의 뒷부분과 같다(스펙 맵, 펌웨어, `create_vm`). 디스크만 다르다.
   - 시험: 시점의 스냅샷에서 새 볼륨으로 복사한다(`copy_volume(tag)`). 복제는 계속 돈다. 도는 시험이 쓰는 시점은 보관 규칙에서 뺀다(`expired`의 `pinned` = 끝나지 않은 실행이 고른 시점). 지금은 저장소가 무엇이든 복사한다. RBD·ZFS·thin 풀의 즉시 복제본은 뒤에 한다(복제본이 남아 있는 동안 시점을 지울 수 없는 것을 함께 풀어야 한다).
   - 장애 조치: 복제를 멈추고(회차가 놓을 때까지 기다림), 머리를 그 시점으로 되돌려 그대로 VM의 디스크로 쓴다.
4. **회차와 Task가 겹치지 않게** 복제마다 프로세스 안 잠금 하나(`dr::replica::lock(id)`). 에이전트는 회차 동안, Task는 하는 동안 쥔다. 옮기는 동안 0.5초마다 로컬 기록의 `paused`를 보고 곧 놓는다. 운영 쪽이 답하지 않아 읽기가 멈춰 있어도 장애 조치가 기다리지 않는다.
5. **시점의 태그를 UUID 글로 바꾼다**(`opl-dr-…` 대신). VM 스냅샷의 태그와 같은 모양이라, 장애 조치한 VM의 스냅샷 기록을 만들기만 하면 옛 시점으로 되돌릴 수 있다. 남은 태그 치우기는 `replica_of`가 있는 볼륨을 건너뛴다(에이전트가 치운다). 아직 내보내지 않은 형식이라 옮길 것이 없다.
   고른 시점과 그 앞의 새것 다섯(디스크 목록이 고른 시점과 같은 것만)을 VM 스냅샷 `dr-<때>`로 남기고 나머지는 지운다. 고른 것보다 새것도 지운다(ZFS는 되돌릴 때 지워진다. 고르지 않은 까닭이 있는 시점이다).
   시점에 남기는 VM 설정의 디스크 이름은 이 클러스터의 머리 볼륨으로 바꿔 둔다(순서에 기대지 않고 짝을 맞춘다).
   되돌리기 전에 상태에 `failover {vm, point}`를 적고 기준(`checkpoint`)을 지운다. 되돌린 뒤 VM을 만들지 못했으면 다시 돌려도 되고, `resume`하면 다음 회차가 디스크를 모두 견준다. VM 기록이 생긴 뒤 끊기면 리더가 볼륨을 마저 넘긴다(`failover::finish`).
6. **장애 조치한 복제**는 `phase: recovered`, `paused: true`, 볼륨 없음으로 남고, 되살린 시점 하나를 기록으로 둔다(실행을 다시 돌리면 그 시점을 골라 되살린 VM을 찾는다). 계획에 복제 규칙이 있어도 지금 도는 VM 위로 다시 복제하지 않는다. `resume`은 되살린 VM이 있으면 409 `dr_recovered`이고, `overwrite=true`면 그 VM을 지우고 그 디스크에 이어 받으며, 없으면 처음부터 다시 받는다.
7. **계획된 이전**: 복제하는 VM은 `Backup`·`Replicate` 단계 대신 `Sync` — 운영 VM이 꺼진 뒤 시작한 회차의 시점이 올 때까지. 시계를 믿지 않는다: 회차를 열기 전에 운영 VM이 이미 꺼져 있었는지를 시점에 적는다(`source_stopped`). 원격 토큰에 `vm.power`와 `backup.create`만 있으면 된다(`cluster.admin` 아님).
8. **되돌리기**: 돌아온 운영 쪽에 반대 방향 계획을 만들 때 `POST /dr-plans?overwrite_vms=web1,db1`로 남은 옛 VM의 이름을 댄다. 계획에 두는 칸이 아니라 한 번의 지시다: 계획에 남으면 나중에 복제를 다시 만들 때 그사이 되살린 VM을 지울 수 있다.
   - 요청에서 확인: 그 VM이 꺼져 있고 스냅샷·도는 Task가 없고 디스크가 계획의 풀에 있다. 아니면 409이고 계획을 만들지 않는다.
   - 넘겨받기는 첫 회차가 운영 쪽 세션을 연 뒤에 한다: 짝을 `VmReplica.volumes`에 적고 → VM 기록을 revision을 걸어 지우고 → 볼륨에 `replica_of`를 단다. VM이 있는 동안은 디스크에 쓰지 않는다. 그사이 켜졌으면 멈추고 까닭을 적는다.
   - 디스크는 차례로 맞춘다. 더 크거나 암호화 여부가 다르면 쓰지 않는다. 하나도 맞지 않으면 VM을 두고 처음부터 받는다. 짝이 틀려도 해시로 견주므로 내용은 맞다.

## Global Constraints
- `dr-replication` 기능 뒤에만 새 Task·단계·칸을 쓴다. 옛 기록의 직렬화는 바이트까지 그대로.
- 운영 쪽이 준 VM 설정은 남의 입력이다: 사본 복원과 같은 검사(GPU 풀, 공유 폴더, 호스트 장치, 매체, 스펙 `validate`)를 지나야 한다.
- 어디서 끊겨도 시점을 잃지 않는다: 되돌리기 전에 기록하고, 다시 하면 같은 결과가 된다.

## Review Focus
- 장애 조치 Task가 되돌린 뒤 VM 기록을 만들기 전에 죽으면: 다시 돌려도 되고, 복제는 멈춘 채 시점이 남아 있어야 한다.
- 노드가 갈린 사이 옛 노드의 회차가 되돌린 머리에 쓰는 일이 없는가(회차의 `read_index` 10초와 오프라인 판정의 차이).
- 다른 계획·다른 VM의 시점을 집지 않는가(CA 지문, `source_vm`).

### Task 1: 시점을 복구 지점으로
**Files:** `types/dr.rs`, `types/dr/replica.rs`, `types/dr/tests.rs`, `api/dr/{mod,scheduler,protection}.rs`, 경보 `alerts/engine.rs`
- [x] 시험: `the_newest_of_copies_and_points_wins`, `a_failed_point_falls_back_to_the_one_before`, `a_point_of_another_cluster_is_ignored`, `unreadable_settings_are_a_readiness_issue`, `rpo_counts_replica_points`(API)
- [x] 구현: `recovery_copies`, `kind`, 목록을 읽는 곳을 `recovery_sources(cluster, plan, source_ca)` 하나로

### Task 2: `ReplicaRecover`
**Files:** `types/task.rs`, `api/tasks.rs`, 새 `api/tasks/replica_recover.rs`, `api/tasks/backup.rs`(뒷부분을 함수로), `api/dr/replica/{mod,agent}.rs`, `authz/owners.rs`, `types/{ft,container}.rs`
- [x] 시험(`tests/dr_replica_rounds.rs`): `a_test_copies_the_point_and_replication_goes_on`, `a_failover_reuses_the_disks_and_keeps_older_points`, `a_running_round_lets_go_first`, `an_interrupted_failover_can_be_repeated_or_undone`, `the_leader_finishes_an_interrupted_failover`, `the_firmware_state_comes_back_and_the_spec_is_mapped`
- [x] 구현

### Task 3: 엔진과 잇기
**Files:** `types/dr.rs`(단계 `Sync`, `DrAction::SyncReplica`), `api/dr/{scheduler,mod}.rs`
- [x] 시험: 상태 기계 `a_planned_failover_syncs_replicated_vms`, `a_planned_failover_does_not_sync_a_recovered_replica`, API `a_test_then_a_disaster_failover_from_points`, `a_planned_failover_takes_the_last_writes_without_an_admin_token`
- [x] 구현: `restore`에서 시점 id면 `ReplicaRecover`(맡은 노드가 꺼졌고 공유 풀이면 옮겨지기를 기다림), 사전 검사 나누기

### Task 4: 되돌리기
**Files:** `types/dr/replica.rs`(`reuse`), `api/dr/{mod,replica/{reuse,keeper,agent}}.rs`, `api/vms.rs`(`delete_checked`)
- [x] 시험: `a_reverse_plan_reuses_the_old_disks`, `a_running_vm_is_never_taken_over`, `different_disks_start_from_nothing`
- [x] 구현과 안내서

### Task 5: 확인
- [x] 두 컨테이너 클러스터로 진짜 시험·재해·계획된 이전·되돌리기, 시간 재기
- [x] 보안 검토, clippy, svc01·svc02 전체 시험
