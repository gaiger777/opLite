# 계획 196 1부: 공개 백업 API 넓히기 — 구현 계획

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.
> **끝(2027-01-01, 0.1.64).** 시험 이름이 다른 것: 죽은 세션의 스냅샷, 7일 보존, 읽는 중인 `since`는 `unused_rbd_checkpoints_are_removed` 하나가 본다.

**Goal:** 바깥 백업 제품과 복제가 서로의 체크포인트를 건드리지 않고, Ceph RBD의 VM은 껐다 켜거나 다른 노드로 옮긴 뒤에도 바뀐 구역만 읽게 한다.

**Architecture:** 읽기 세션에 사슬 이름(`chain`)을 붙이고 체크포인트를 사슬마다 하나씩 둔다. 디스크가 모두 암호화하지 않은 RBD면 fleecing 대신 RBD 스냅샷을 찍어 그 스냅샷에서 읽고, 구역은 `rbd diff`로 구한다. 데이터 평면에 해시와 펌웨어 읽기를 더한다.

**Tech Stack:** Rust(axum, tokio), QEMU QMP `transaction`, `qemu-nbd`, `rbd` 19.2.

**Spec:** `docs/superpowers/specs/2026-12-31-plan196-dr-replication-design.md` §2.4, §5, §7

## Global Constraints

- 기능 상수 `dr-replication`(`node::DR_REPLICATION`). `chain`을 적은 세션은 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`). 적지 않은 세션은 지금과 같이 `backup-api`만 있으면 된다.
- 사슬 이름은 `[a-z0-9-]` 1~32자. 기본 사슬의 체크포인트 이름은 지금 그대로(`opl-ext-<id>`), 그 밖은 `opl-ext-<사슬>-<id>`. VM마다 사슬 4개까지.
- 체크포인트 이름은 UUID로 읽히면 안 된다(남은 스냅샷 치우기 `sweep_block_tags`가 UUID 태그를 지운다).
- 티켓·토큰·디스크 내용·TPM 상태를 로그, Task 오류, 감사에 넣지 않는다.
- 한 요청의 상한: 읽기 64 MiB(지금 그대로), 해시 256 MiB.
- 쓰지 않는 RBD 체크포인트는 7일 뒤 지운다. RBD 스냅샷은 옛 블록을 붙잡아 풀을 채운다.
- `rbd diff --whole-object`(fast-diff)는 되돌린 적이 없는 구간에만 쓴다. 복제본 이미지를 되돌리면 구역을 빠뜨린다(설계 §7의 2). 되돌린 구간은 `--whole-object` 없이 구한다.
- 화면·CLI 글은 ko·en, 콘솔 용어, "버전"("판" 금지). 시험은 svc01·svc02와 컨테이너(ov194).

## Review Focus

- 운영 쪽 관리자가 VM을 지난 스냅샷으로 되돌림 → 다음 증분은 되돌아간 구역까지 담는다. RBD는 스냅샷이 남아 있어 그대로 증분이고, 비트맵은 전체가 된다(Task 3).
- 백업 제품이 `since` 없이 전체 세션을 거듭 commit → 옛 체크포인트가 쌓이지 않는다(Task 2). 지금 쌓인다.
- 세션이 열린 채 노드가 죽음 → 찍어 둔 스냅샷이 남지 않는다(Task 4).
- 세션이 몇 시간 걸림 → 그동안 VM의 스냅샷·이주·백업이 막히지 않는다(RBD, Task 3).
- 디스크를 세션 사이에 더하거나 늘림 → 새 디스크는 전체로, 늘어난 곳은 바뀐 구역으로 나온다. 조용히 빠지지 않는다(Task 3).

---

### Task 1: 사슬 이름과 자료형

**Files:** Modify `crates/orbivisor-types/src/{backup_api,task,node}.rs`, `crates/orbivisor-api/src/{backup_api,containers}.rs`, `crates/orbivisor-api/src/tasks.rs`, `crates/orbivisord/{data-format.txt,tests/upgrade.rs}`; Test `crates/orbivisor-api/tests/backup_api.rs`

**Interfaces:**
- Produces:
  - `backup_api::{MAX_CHAINS: usize = 4, check_chain(&str) -> Result<(), String>, checkpoint_name(chain: Option<&str>, session: Uuid) -> String, parse_checkpoint(&str) -> Option<(Option<String>, Uuid)>}`. `checkpoint_bitmap(id)`는 없애고 부르던 곳을 `checkpoint_name(None, id)`로 바꾼다.
  - `OpenBackupSession.chain: Option<String>`, `TaskOp::BackupApiSession.chain: Option<String>`(둘 다 없으면 직렬화하지 않음), `SessionView.chain: Option<String>`
  - `node::DR_REPLICATION = "dr-replication"`

- [x] 실패하는 시험(types)

```rust
#[test]
fn a_chain_is_part_of_the_checkpoint_name() {
    let id = Uuid::from_u128(7);
    assert_eq!(checkpoint_name(None, id), format!("opl-ext-{}", id.simple()));
    assert_eq!(checkpoint_name(Some("dr-1"), id), format!("opl-ext-dr-1-{}", id.simple()));
    for chain in [None, Some("dr-1"), Some("a"), Some("0123456789abcdef0123456789abcdef")] {
        let name = checkpoint_name(chain, id);
        assert_eq!(parse_checkpoint(&name), Some((chain.map(Into::into), id)));
        assert!(name.parse::<Uuid>().is_err() && !crate::backup::is_backup_bitmap(&name));
    }
    for other in ["opl-ext-", "opl-ext-x", "opl-repl-1", "s1"] {
        assert_eq!(parse_checkpoint(other), None);
    }
    for bad in ["", "A", "a b", "a_b", "opl/x", &"a".repeat(33)] {
        assert!(check_chain(bad).is_err(), "{bad:?}");
    }
}
```

- [x] 실패하는 시험(api): `a_named_chain_needs_every_node`(한 노드가 `dr-replication`을 알리지 않으면 `chain`이 든 요청은 409 `cluster_upgrading`, 없는 요청은 202), 틀린 이름은 400
- [x] 구현하고 `cargo test -p orbivisor-types backup_api`, `cargo test -p orbivisor-api --test backup_api --test openapi`, `cargo test -p orbivisord --bins data_format` 통과. 커밋

### Task 2: 사슬마다 체크포인트 하나

**Files:** Modify `crates/orbivisor-api/src/tasks/backup_api.rs`; Test `crates/orbivisor-api/tests/backup_api.rs`

**Interfaces:**
- Consumes: Task 1의 이름 함수, 있는 `ctx.hv.backup_bitmaps(vm)`·`drop_bitmaps(ctx, vm, &names)`(`tasks/vm_replicate.rs`)
- Produces: commit 뒤 부르는 `async fn prune_chain(ctx, vm: Uuid, chain: Option<&str>, keep: Uuid)`: 같은 사슬의 다른 체크포인트를 모두 지운다. 실패는 경고만.

- [x] 실패하는 시험 `chains_do_not_touch_each_other`: 기본 사슬 commit(A) → `chain: "dr"` commit(B) → 기본 사슬을 `since: A`로 열면 `incremental: true`, `dr`를 `since: B`로 열어도 `incremental: true`
- [x] 실패하는 시험 `repeated_full_sessions_leave_one_checkpoint`: `since` 없이 세 번 commit → 디스크의 `opl-ext-` 비트맵은 마지막 하나
- [x] 실패하는 시험 `a_fifth_chain_is_refused`: 살아 있는 사슬이 4개일 때 새 사슬은 Task가 `this VM already has 4 backup chains (a, b, c, d); remove one first`로 실패
- [x] 구현, 통과, 커밋

### Task 3: RBD 스냅샷 체크포인트

**Files:** Create `crates/orbivisor-api/src/tasks/backup_api/rbd.rs`; Modify `crates/orbivisor-driver/src/{storage,storage/rbd}.rs`, `crates/orbivisor-api/src/{backup_api,tasks}.rs`, `crates/orbivisor-api/src/tasks/backup_api.rs`, `crates/orbivisor-api/tests/common/`(가짜 저장 장치); Test `crates/orbivisor-api/tests/backup_api_rbd.rs`, `crates/orbivisor-driver/tests/rbd_storage.rs`

**Interfaces:**
- Consumes: 있는 `Hypervisor::snapshot_save(vm, tag, memory: false, quiesce)`(모든 디스크를 `transaction` 하나로), `Hypervisor::snapshot_delete`, `Storage::{snapshot_create, snapshot_delete, snapshot_tags, volume_source(.., Some(tag))}`
- Produces:
  - `RbdSnapshot.id: u64`(`rbd snap ls`의 `id`)
  - `RbdOps::{reverted(&self, image) -> Result<Option<u64>, DriverError>, set_reverted(&self, image, snap_id: u64) -> Result<(), DriverError>}`: 이미지의 메타 `orbivisor-reverted`. `snapshot_revert`는 되돌리기 **전에** 그때의 가장 큰 스냅샷 번호를 적는다(적지 못하면 되돌리지 않는다).
  - `RbdOps::diff(&self, image: &RbdTarget, from: Option<&str>, to: &str, exact: bool) -> Result<Vec<(u64, u64)>, DriverError>`: `rbd diff --format json [--whole-object] [--from-snap F] IMAGE@TO`(`exact`면 `--whole-object`를 뺀다, 시간 제한 `RBD_LONG_TIMEOUT`). `exists: false`인 구역도 담는다(0으로 읽힌다). 차례대로, 붙은 것은 합침.
  - `Storage::snapshot_diff(&self, pool, id, format, from: Option<&str>, to: &str) -> Result<Option<Vec<(u64, u64)>>, DriverError>`: 지원하지 않는 풀은 `Ok(None)`(기본 구현)
  - `OpenDisk.changed: Option<Vec<(u64, u64)>>`: 있으면 `kind=changed`가 NBD 문맥 대신 이것에서 답한다.
  - `rbd::applies(ctx, &[(Volume, StoragePool)]) -> bool`: 디스크가 모두 RBD이고 암호화하지 않았을 때만

세션의 흐름: 스냅샷 `checkpoint_name(chain, task.id)`를 찍는다(켜진 VM은 `snapshot_save`, 꺼진 VM은 디스크마다 `snapshot_create`) → `since` 스냅샷이 모든 디스크에 있으면 증분 → 스냅샷에서 읽기 전용 `qemu-nbd`를 연다. commit이면 같은 사슬의 앞 스냅샷을 지우고, 아니면 이번 것을 지운다. `since` 뒤에 생긴 디스크는 스냅샷이 없으므로 그 세션은 전체가 되고 까닭은 `disk data was added after checkpoint <id>`다.

- [x] 실패하는 시험(driver, 가짜 `RbdOps`): `a_diff_keeps_discarded_extents`(입력 `[{"offset":0,"length":4194304,"exists":"true"},{"offset":4194304,"length":4194304,"exists":"false"}]` → `[(0, 8388608)]`), `a_missing_snapshot_is_an_error`, `a_reverted_image_is_compared_exactly`(기준 스냅샷 번호 5, 표시 5 → `--whole-object` 없음 / 기준 6, 표시 5 → 있음), `a_revert_marks_the_image_first`(메타를 적지 못하면 `rollback`을 부르지 않음)
- [x] 실패하는 시험(api, `backup_api_rbd.rs`)
  - `a_checkpoint_survives_a_restart`: commit → VM 끄고 켜기 → `since`로 열면 `incremental: true`
  - `a_stopped_vm_is_incremental_too`: 꺼진 VM에서도 `checkpoint`가 있고 다음 세션이 증분
  - `a_revert_is_part_of_the_next_increment`: `since` 뒤 볼륨을 되돌려도 증분이고 바뀐 구역은 가짜가 준 것 그대로
  - `a_disk_added_later_makes_it_full`: 까닭 문구까지
  - `a_grown_disk_reports_the_new_part`: 디스크를 1 MiB에서 2 MiB로 늘린 뒤 `changed`에 늘어난 곳에 쓴 구역이 있고 `disks[0].size`는 2 MiB
  - `an_encrypted_or_mixed_vm_uses_the_bitmap`: 한 디스크가 qcow2이거나 암호화면 `fleece_calls`가 1
  - `the_vm_is_not_held_while_a_session_is_open`: 세션이 `ready`인 동안 VM 스냅샷 Task가 `succeeded`
  - `abort_removes_the_snapshot`
- [x] 구현: RBD 세션은 VM의 Task 줄에 서지 않는다(`tasks.rs`의 줄 고르기에서 세션 id를 쓴다). 스냅샷을 찍는 순간 VM이 옮겨졌거나 꺼지면 Task가 `VM changed while the snapshot was taken; try again`으로 실패한다.
- [x] 통과, 커밋

### Task 4: 남은 체크포인트 치우기

**Files:** Modify `crates/orbivisor-api/src/tasks.rs`(`sweep_block_tags` 옆); Test `crates/orbivisor-api/tests/backup_api_rbd.rs`

**Interfaces:**
- Produces: `sweep_checkpoints(ctx)`: `tag_sweep`마다, RBD 볼륨의 `parse_checkpoint`되는 태그 가운데 (1) 그 세션 Task가 commit으로 끝나지 않았고 지금 돌지도 않거나 (2) 만든 지 7일(`CHECKPOINT_MAX_AGE`)이 지난 것을 지운다. Task 기록이 이미 없으면(janitor가 지움) 나이로만 본다.

- [x] 실패하는 시험: `a_snapshot_of_a_dead_session_is_removed`, `a_checkpoint_is_kept_for_seven_days`(6일은 남고 8일은 지워짐), `the_checkpoint_of_an_open_session_is_kept`(8일이 지났어도 지금 읽는 `since`는 남는다)
- [x] 구현, 통과, 커밋

### Task 5: 해시와 펌웨어

**Files:** Modify `crates/orbivisor-types/src/backup_api.rs`, `crates/orbivisor-api/src/{backup_api,lib,authz_routes}.rs`, `crates/orbivisor-api/src/tasks/{backup_api,backup_store}.rs`(`read_firmware`를 `pub(super)`로); Test `crates/orbivisor-api/tests/backup_api.rs`

**Interfaces:**
- Produces:
  - `GET /backup-data/{id}/disks/{disk}/hashes?offset=&length=` → `HashPage { offset: u64, chunk: u32 = 1048576, sha256: Vec<String>, next: Option<u64> }`. `offset`은 1 MiB의 배수(아니면 400 `unaligned`), `length`는 256 MiB까지(넘으면 자르고 `next`). 디스크 끝의 조각은 남은 길이만 셈한다. 할당되지 않은 조각은 읽지 않고 0의 해시를 준다.
  - `GET /backup-data/{id}/firmware/{kind}`(`uefi-vars`|`tpm`) → 200 바이트 또는 404 `no_firmware`. 암호화된 vTPM(`spec.encryption`)은 409 `tpm_encrypted`: 상태가 이 클러스터의 키로 잠겨 있어 다른 곳에서 열 수 없다. 내용은 세션을 열 때 읽어 노드 메모리에 두고, 닫으면 지운다.
  - `DataInfo.firmware: Vec<String>`(있는 것의 이름)

- [x] 실패하는 시험: `hashes_match_the_disk`(1.5 MiB 디스크 → 조각 둘, 둘째는 512 KiB의 해시, 뒤가 빈 디스크의 0 조각), `a_hash_request_is_bounded`(300 MiB를 물으면 256개와 `next`), `firmware_goes_only_to_the_ticket`(틀린 티켓 404, 쓰기 세션 409 `write_only_session`, 답에 `cache-control: no-store`), `an_encrypted_tpm_is_refused`, `firmware_never_shows_in_debug`(`ApiSession`·`Ready`의 `Debug`)
- [x] 감사: 펌웨어를 읽으면 `backup-session firmware <kind>` 한 줄. 해시와 디스크 읽기는 지금처럼 남기지 않는다.
- [x] 구현, 통과, 커밋

### Task 6: 안내서·CLI·예제와 실물 확인

**Files:** Modify `docs/guide/backup-api.md`, `scripts/backup-api-client.py`, `web/src/api/schema.d.ts`(생성), `web/src/releases/notes/<버전>.md`; Create `W/deploy/p196/api.sh`(저장소 밖)

- [x] 안내서: 사슬, RBD 체크포인트(남는 때, 7일, 붙잡는 공간), 해시, 펌웨어, 줄에 서지 않는 세션. "앞 체크포인트는 지운다 — VM마다 하나"를 "사슬마다 하나"로
- [x] 예제 클라이언트에 `--chain`과 `--resync`(해시로 다른 조각만 받기)를 더하고 `--self-test` 통과
- [x] `pnpm gen:api` 차이를 커밋
- [x] 진짜 Ceph(ov194): 디스크 둘인 VM(TCG)에 쓰면서 세션 20번, 사본과 스냅샷의 내용이 매번 같음 / 템플릿에서 만든(복제본) VM을 여러 번 되돌리며 같은 확인 / VM을 껐다 켠 뒤 증분 / 다른 노드로 라이브 마이그레이션한 뒤 증분 / 세션 중 `orbivisord` 강제 종료 뒤 남은 스냅샷을 다음 세션이 지움 / 8 GiB 디스크에서 바뀐 것 64 MiB를 받는 시간
- [x] 보안 검토(새 읽기 길 둘, 줄에 서지 않는 세션, 스냅샷이 공간을 채우는 공격), clippy, 전체 시험은 svc01·svc02. 커밋
