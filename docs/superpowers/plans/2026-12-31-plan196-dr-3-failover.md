# 계획 196 3부: 복제 시점으로 시험·장애 조치·되돌리기

설계: [2026-12-31-plan196-dr-replication-design.md](../specs/2026-12-31-plan196-dr-replication-design.md) §3. 앞: [2부](2026-12-31-plan196-dr-2-engine.md).

**목표:** DR 계획의 시험·장애 조치·계획된 이전이 백업 사본과 복제 시점 가운데 새것을 쓴다. 장애 조치 시간은 디스크 크기와 무관하다. 되돌리기는 달라진 조각만 보낸다.

## 정한 것

1. **시점을 사본의 모양으로 바꿔 넣는다.** 엔진의 순수 함수(보호 상태·준비·복구 지점 고르기·상태 기계)는 `&[Backup]`을 받는다. `recovery_copies(replicas, source_ca, before) -> Vec<Backup>`가 시점마다 `Backup` 모양 하나(id = 시점 id, 이름 = `web1@2026-12-31T09:41:00Z`, 출처 = 운영 CA, `ready`, 부모 없음)를 만들어 목록 뒤에 붙인다. 함수의 모양과 시험 2천 줄이 그대로다. 복제마다 `before` 이하의 새것 셋만 만든다(엔진은 세 번까지 해 본다). 만든 것은 저장하지 않는다.
   VM 설정을 풀지 못하는 시점(운영 쪽이 더 새 버전)은 넣지 않고 준비 상태의 문제로 알린다.
2. **`VmProtection.kind`·`DrStep.kind`**(`backup`이면 쓰지 않음 | `replica`): 화면이 백업으로 가는 링크를 달지 않는다.
3. **Task 하나 `ReplicaRecover{replica, point, name, folder, remap, test}`**(대상 = 새 VM id, 노드 = 복제를 맡은 노드). 하는 일은 `BackupRestore`의 뒷부분과 같다(스펙 맵, 펌웨어, `create_vm`). 디스크만 다르다.
   - 시험: 시점의 스냅샷에서 새 볼륨으로 복사한다(`copy_volume(tag)`). 복제는 계속 돈다. 도는 시험이 쓰는 시점은 보관 규칙에서 뺀다(`expired`의 `pinned` = 끝나지 않은 `ReplicaRecover`의 시점).
   - 장애 조치: 복제를 멈추고(회차가 놓을 때까지 기다림), 머리를 그 시점으로 되돌려 그대로 VM의 디스크로 쓴다.
4. **회차와 Task가 겹치지 않게** 복제마다 프로세스 안 잠금 하나(`dr::replica::lock(id)`). 에이전트는 회차 동안, Task는 하는 동안 쥔다. 에이전트는 구역마다 로컬 기록의 `paused`를 보고 곧 놓는다(지금은 10초마다).
5. **시점의 태그를 UUID 글로 바꾼다**(`opl-dr-…` 대신). VM 스냅샷의 태그와 같은 모양이라, 장애 조치한 VM의 스냅샷 기록을 만들기만 하면 옛 시점으로 되돌릴 수 있다. 남은 태그 치우기는 `replica_of`가 있는 볼륨을 건너뛴다(에이전트가 치운다). 아직 내보내지 않은 형식이라 옮길 것이 없다.
   고른 시점과 그 앞의 새것 다섯을 VM 스냅샷 `dr-<때>`로 남기고 나머지는 지운다. 고른 것보다 새것도 지운다(ZFS는 되돌릴 때 지워진다. 고르지 않은 까닭이 있는 시점이다).
6. **장애 조치한 복제**는 `phase: recovered`, `paused: true`, 볼륨 없음으로 남는다. 계획에 복제 규칙이 있어도 지금 도는 VM 위로 다시 복제하지 않는다. `resume`은 되살린 VM이 있으면 409 `dr_recovered`이고, 없으면 처음부터 다시 받는다.
7. **계획된 이전**: 복제하는 VM은 `Backup`·`Replicate` 단계 대신 `Sync` — 운영 VM이 꺼진 뒤 시작한 회차의 시점이 올 때까지. 원격 토큰에 `vm.power`와 `backup.create`만 있으면 된다(`cluster.admin` 아님).
8. **되돌리기**: 돌아온 운영 쪽에 반대 방향 계획을 만들 때, 거기 남은 옛 VM의 디스크를 머리로 쓴다. `DrVm.reuse_disks: true`면 지기(keeper)가 같은 이름의 꺼진 VM에서 볼륨을 넘겨받고(`replica_of`를 달고 VM 기록을 지움) 첫 회차는 `Compare`다. 디스크는 차례와 크기로 맞춘다. 요청에 `confirm_overwrite: [vm…]`이 있어야 한다.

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
- [ ] 시험: `the_newest_of_copies_and_points_wins`, `points_after_the_time_are_not_offered`, `at_most_three_points_per_replica`, `a_point_of_another_cluster_is_ignored`, `unreadable_settings_are_a_readiness_issue`, `rpo_counts_replica_points`(API)
- [ ] 구현: `recovery_copies`, `kind`, 목록을 읽는 다섯 곳을 `recovery_sources(cluster, ca, before)` 하나로

### Task 2: `ReplicaRecover`
**Files:** `types/task.rs`, `api/tasks.rs`, 새 `api/tasks/replica_recover.rs`, `api/tasks/backup.rs`(뒷부분을 함수로), `api/dr/replica/{mod,agent}.rs`, `authz/owners.rs`, `types/{ft,container}.rs`
- [ ] 시험(`tests/dr_replica_failover.rs`): `a_test_copies_the_point_and_replication_goes_on`, `a_failover_reuses_the_disks`, `older_points_become_snapshots`, `a_running_round_lets_go_first`, `an_interrupted_failover_can_be_repeated`, `the_firmware_state_comes_back`, `the_spec_is_mapped_like_a_restore`, `retention_keeps_a_point_in_use`
- [ ] 구현

### Task 3: 엔진과 잇기
**Files:** `types/dr.rs`(단계 `Sync`, `DrAction::SyncReplica`), `api/dr/{scheduler,mod}.rs`
- [ ] 시험: 상태 기계 `a_planned_failover_syncs_replicated_vms`, API `test_then_disaster_failover_from_points`, `a_planned_failover_needs_no_admin_token`, `recovered_replicas_do_not_restart`, `resume_after_the_vm_is_gone_seeds_again`, 노드 오프라인이고 공유 풀이면 다른 노드에서
- [ ] 구현: `restore`에서 시점 id면 `ReplicaRecover`, 사전 검사 나누기

### Task 4: 되돌리기
**Files:** `types/dr.rs`(`reuse_disks`), `api/dr/{mod,replica/keeper}.rs`, `orbivisorctl/dr.rs`
- [ ] 시험: `a_reverse_plan_reuses_the_old_disks`, `a_running_vm_is_never_taken_over`, `different_disks_start_from_nothing`, `the_overwrite_is_confirmed`
- [ ] 구현과 안내서

### Task 5: 확인
- [ ] 두 컨테이너 클러스터로 진짜 시험·재해·계획된 이전·되돌리기, 시간 재기
- [ ] 보안 검토, clippy, svc01·svc02 전체 시험
