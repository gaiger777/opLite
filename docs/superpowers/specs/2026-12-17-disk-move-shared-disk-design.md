# 계획 121 설계 — 디스크 옮기기(Storage vMotion·Move disk)와 공유 디스크(멀티 어태치)

작성일: 2026-12-17
기준 트리: `c414ec03`(계획 120 끝). 사용자 물음(2026-12-17): "스토리지 마이그레이션 기능", "볼륨 하나를 여러 VM에 멀티 어태치".
상위 문서: 계획 49·55(로컬 디스크 복사 마이그레이션, `migration_disks.rs`), 계획 68 §11(라이브 복원 mirror → 갈아타기), 계획 88(볼륨
독립 객체·붙이기), 계획 98-6(SELinux 범주), 계획 116(미리보기는 서버의 실제 판단 코드), 계획 118(이동 입장 제어).

## 1. 지금 있는 것 (코드로 확인)

| 바라는 것 | 있는 곳 | 빈 곳 |
|---|---|---|
| 켜진 VM 디스크를 다른 노드로 복사하며 옮기기 | `vm migrate --pool`, `tasks/migrate.rs` `copy_disks` → `Hypervisor::mirror_disks`(NBD `blockdev-mirror`), `scheduler::disk_moves`, 정리 기록 `migration_disks.rs` | 같은 노드에서 디스크만 다른 풀로 못 옮김. 디스크마다 다른 대상 풀 없음. 취소 없음 |
| mirror 뒤 장치를 새 노드로 갈아타기 | 라이브 복원(계획 68) `qemu/live_restore.rs`: `blockdev-mirror` → `job-complete`(장치가 대상 노드로) → 옛 노드 `blockdev-del` | 디스크 옮기기에 쓰지 않음 |
| 꺼진 볼륨 복사(형식 바꿈) | `Storage::copy_volume`(백엔드 사이, `qemu-img convert`), 볼륨 복사 Task(계획 88), 암호화 바꾸기 Task(계획 103 — 같은 풀 새 볼륨으로 옮겨 바꿔 끼움) | 다른 풀로 "옮기기"(같은 id, 기록 고치기, 원본 지우기) 없음 |
| 볼륨 기록을 새 위치로 고치기 | `resolve::move_volume(cluster, id, pool, format, node)`(마이그레이션 확정·복제본 승격) | — |
| 볼륨 독립 객체·핫플러그 붙이기 | `POST /vms/{key}/disks`(`vm_disks.rs`), 웹 디스크 붙이기 | "볼륨은 VM 하나": API(`vms.rs` 검사 409 `volume_in_use`)와 **Raft 상태 머신**(`orbivisor-cluster/src/exclusive.rs` — VM `disks[].volume`이 배타 값) 두 겹 |
| 여러 VM이 같은 파일 | CD 매체(ISO, 읽기 전용) | 쓰기 공유 없음. VMware 이전은 multi-writer 디스크를 `vmware_multi_writer`로 막음(`vmware_migrations/plan.rs`) |

QEMU 노드 이름: 명령줄이 디스크 i의 형식 노드를 `disk{i}`, 파일 노드를 `disk{i}-file`로 붙이고 드라이버 곳곳(`disk_index`·`disk_nodes`,
`remove_disk`, 플리싱 되돌리기, 마이그레이션 mirror)이 이 이름을 디스크 번호로 쓴다. 노드 이름은 바꿀 수 없으므로 같은 QEMU 안에서
갈아타면 이름이 바뀐다 — §4.1의 핵심 제약.

## 2. 목표와 비목표

**목표**
- A1. 켜진 VM 디스크를 **같은 노드**에서 다른 풀로 라이브 이동(멈춤 없음).
- A2. 꺼진 VM의 디스크와 붙지 않은 볼륨을 다른 풀로 이동(오프라인 복사).
- A3. 라이브 마이그레이션에서 디스크마다 대상 풀(`pools`), 기존 `pool`은 기본값.
- A4. 취소: 디스크 옮기기 Task 전체, 마이그레이션의 `queued`·`copying-disks` 단계. 원본은 그대로 계속.
- A5. CLI·API·웹·미리보기(서버 판단 코드 호출)·문서.
- B1~B4. 공유 볼륨: 공유 풀의 raw 볼륨을 여러 VM에 동시에 쓰기로 붙인다(VMware multi-writer·OpenStack multiattach 수준).
- B5. VMware 이전의 multi-writer 디스크를 공유 볼륨 하나로 옮겨 계획 안의 VM들에 붙인다(꺼서 이전).

**비목표(문서·화면에 적는다)**
- SCSI persistent reservation(PR) — Windows 장애 조치 클러스터(WSFC)·SCSI-3 PR 펜싱은 되지 않는다.
- 쿠버네티스 CSI RWX 블록 볼륨(계획 88 CSI는 그대로 RWO·ROX).
- 공유 암호화 볼륨, 공유 qcow2(여러 쓰기는 raw만 안전).
- 노드를 건너는 오프라인 이동(꺼진 VM 디스크를 다른 노드의 로컬 풀로) — `vm move --cold`·마이그레이션의 일.
- 암호화 볼륨 옮기기(첫 판은 409, §8).
- ISO 볼륨 옮기기.

## 3. 제약

- **Raft 결정성**: 배타 값 검사는 상태 머신이 커밋 순서대로 한다. 공유 디스크를 배타에서 빼는 규칙은 모든 노드가 같은 코드여야 하므로
  기능 `shared-disks`가 모든 노드에 있을 때만 API가 `shared` 디스크를 쓴다(아니면 409 `cluster_upgrading`).
- **스펙 호환**: `VolumeSpec`·`DiskSpec`·`TaskOp`는 `deny_unknown_fields`라 옛 노드가 새 칸을 풀지 못한다 → 새 칸은 거짓·빈 값이면 쓰지
  않고, 쓸 때는 기능 `disk-move`·`shared-disks`가 모든 노드에 있어야 한다.
- **노드 이름**(§1): 갈아탄 디스크의 형식 노드는 `disk{i}`가 아니게 된다.
- **QEMU 쓰기 공유**: 두 QEMU가 한 이미지를 쓰려면 장치 `share-rw=on`, 호스트 캐시 없이(`cache.direct=on`), raw(qcow2 메타데이터는 한
  쓰기만), 파일 잠금은 그대로(공유 잠금끼리는 함께 연다 — 공유가 아닌 QEMU가 열면 거절되어 실수를 막는다).
- **SELinux(계획 98-6)**: VM마다 범주 `s0:cA,cB`. 범주 없는 `svirt_image_t:s0`은 MCS에서 모든 범주가 지배하므로 읽기·**쓰기** 모두 된다
  (libvirt `<shareable/>`과 같은 라벨). 실험실(SELinux enforcing Rocky 10)에서 두 VM 동시 쓰기로 확인한다.
- svc01 RAM 7GB: 시험은 `-j 1`.

## 4. 접근

### 4.1 같은 노드 라이브 이동

| 접근 | 내용 | 판단 |
|---|---|---|
| ① 같은 노드로 마이그레이션 | 받는 QEMU를 같은 노드에 띄우고 기존 mirror·메모리 보내기 | VM 상태 디렉터리·QMP 소켓·tap 이름·SELinux 범주·cgroup이 VM id로 하나라 두 QEMU가 겹친다. 메모리까지 옮기는 비용. 버림 |
| ② 같은 QEMU 안 mirror → 갈아타기, 노드 이름 둘 번갈아 | 대상 볼륨을 `disk{i}-mv`(또는 지금이 `-mv`면 `disk{i}`)로 열고 `blockdev-mirror` → ready → `job-complete`(장치가 대상 노드로) → 옛 노드 지움. 드라이버의 디스크 번호 풀기가 두 이름을 모두 디스크 i로 읽는다 | 라이브 복원이 이미 쓰는 길. 바꿀 곳은 드라이버 안 이름 규칙 몇 군데(`disk_index`, `remove_disk`, 플리싱 되돌리기). **고름** |
| ③ 갈아탄 뒤 VM 재시작 표시 | 이름이 어긋난 채 두고 다음 켜기에 맞춤 | 스냅샷·백업·핫플러그가 그 사이 깨진다. 버림 |

②의 세부: `disk_index("disk3-mv") = 3`. `disk_nodes`는 같은 번호의 두 이름이 함께 있으면(옮기는 중) 맨 이름을 고른다(옮기는 중에는 VM 줄이
다른 Task를 막고, 끊긴 이동은 아래 정리가 먼저 푼다). 파일 노드는 `{형식 노드}-file`. 앞선 이동의 끊긴 흔적은 `settle_disk_move`가
정리한다: 옮기는 작업이 있으면 취소·대상 노드 지움(→ 옛 것), 장치가 대상 이름에 붙어 있으면 옛 노드 지움(→ 새 것).

이름이 바뀐 디스크가 있는 VM을 라이브 마이그레이션할 때 dirty bitmap(`dirty-bitmaps` 능력)은 노드 이름으로 짝지어지므로 받는 쪽
(명령줄 그대로 `disk{i}`)과 어긋난다. 보내는 쪽이 디스크 노드 이름이 `disk{i}`가 아닌 것이 있으면 `block-bitmap-mapping`(QEMU 5.2+)으로
모든 디스크 노드를 별칭 `disk{i}`, 비트맵은 같은 이름으로 짝짓는다(받는 쪽은 짝이 없으면 이름 = 별칭). NBD 내보내기 이름은 받는 쪽 이름
(`disk{i}`)이라 그대로다.

### 4.2 꺼진 디스크·붙지 않은 볼륨

`Storage::copy_volume`(같은 볼륨 id, 다른 풀·형식)으로 복사 → `move_volume`으로 기록 고침 → 원본 지움. 대상 형식은 `disk_moves`와 같은
규칙(대상 풀이 지금 형식을 담으면 그대로, 아니면 그 풀의 기본). 같은 볼륨 id라 VM 스펙(볼륨 이름)은 그대로다.

### 4.3 공유 디스크 — 배타 검사를 어떻게 푸나

| 접근 | 판단 |
|---|---|
| ① 볼륨에만 `shared` 표시, 상태 머신이 볼륨을 찾아 봄 | 상태 머신의 배타 검사는 VM 스펙 JSON만 본다(볼륨을 읽으면 검사가 다른 종류에 기대 결정성·성능 문제). 버림 |
| ② VM 디스크 줄에 `shared` 표시, 상태 머신은 그 줄을 배타에서 뺌. API가 디스크 줄의 `shared`를 늘 볼륨의 `shared`와 같게 채움 | 상태 머신 변경이 한 줄. 볼륨 표시는 붙지 않았을 때만 바꿀 수 있어 "공유 VM과 배타 VM이 섞임"이 생기지 않는다. **고름** |
| ③ 볼륨을 VM마다 별칭 볼륨으로 | 볼륨 기록·정리·사용량이 둘로 갈라진다. 버림 |

### 4.4 공유 디스크의 스냅샷·백업

| 접근 | 판단 |
|---|---|
| ① VMware independent처럼 빼고 찍기 | 드라이버의 스냅샷(`snapshot-save` 장치 목록)·백업(플리싱 묶음)·되돌리기·백업 복원(디스크 없는 VM 스펙)까지 바뀐다. 다른 VM이 쓰는 중인 공유 디스크는 어차피 VM 한 대의 시점과 맞지 않는다 |
| ② 거절(409 `shared_disk`) + 백업 작업은 건너뛰고 까닭을 남김 | 작고 뜻이 분명하다. 공유 데이터의 보호는 게스트(클러스터 파일 시스템) 쪽 백업 또는 VM을 모두 끈 뒤 볼륨 복사. **첫 판으로 고름**, ①은 남긴 것(§9) |

## 5. 결정

### 5.1 형식(types)
- `VolumeSpec.shared: bool`(거짓이면 안 씀). `DiskSpec.shared: bool`(API가 채움, 거짓이면 안 씀). `RuntimeDisk.shared: bool`.
- `TaskOp::VolumeMove { pool: String }` — 대상 볼륨. 켜진 VM이 쓰면 라이브, 아니면 오프라인(실행할 때 다시 판단).
- `TaskOp::VmMigrate.pools: BTreeMap<Uuid, String>`(볼륨 id → 대상 풀, 비면 안 씀).
- 기능 `disk-move`(VolumeMove·`pools`·Task 취소), `shared-disks`(공유 표시·배타 예외). bootstrap 기대 목록 4곳, 데이터 형식 지문.
- 취소 요청은 Task 레이블 `orbivisor.io/cancel=requested`(레이블은 옛 노드도 그대로 저장한다 — 스펙 형식이 바뀌지 않는다).

### 5.2 디스크 옮기기 API
- `POST /volumes/{key}/move` `{pool}` → 202 Task `volume-move`. `POST /volumes/{key}/move/-preview` `{pool}` → 200 `MovePlan`:
  `{mode: live|offline, node, vm?, from_pool, to_pool, from_format, to_format, size_bytes, need_bytes, available_bytes?, problems:[{code,message}]}`.
  두 끝점 모두 같은 `plan_move()`(판단 하나)를 부르고, 이동 끝점은 `problems`가 있으면 첫 문제를 그 코드로 돌려준다(웹은 미리보기 결과를 그대로 보인다 — 계획 116).
- 거절: 같은 풀 400, 없는 풀 404, ISO 400, 준비 안 됨 409 `volume_not_ready`, 암호화 409 `volume_encrypted`, 다른 볼륨의 연결 복제 기반 409
  `volume_is_base`, 볼륨 스냅샷 있음 409 `volume_has_snapshots`, 쓰는 VM에 VM 스냅샷 있음 409 `vm_has_snapshots`, 공유 볼륨인데 켜진 쓰는 VM이
  있음 409 `shared_disk`, 공유 볼륨을 공유 아닌 풀로 400, 쓰는 VM이 켜지거나 꺼지는 중·다른 Task 중 409 `vm_busy`, 대상 풀을 그 노드에서 쓸 수
  없음 409 `pool_unavailable`, 공간 부족 409 `no_capacity`(대상 노드가 알린 남은 공간 < 할당된 크기), 기능 없음 409 `cluster_upgrading`.
- 권한: 볼륨 쪽은 경로표(볼륨의 주인 — 붙은 VM 또는 풀), 대상 풀의 `storage.allocate`.
- CLI: `orbivisorctl volume move VOL --pool P [--dry-run] [--no-wait]`, `orbivisorctl vm disk move VM DISK --pool P`(DISK는 볼륨 이름·id
  또는 디스크 번호 — 볼륨 이동을 부른다). 기다리며 진행률을 stderr에.

### 5.3 디스크 옮기기 Task
- 줄: 쓰는 VM이 있으면 그 VM의 줄(스냅샷·백업·핫플러그·마이그레이션과 차례로), 없으면 볼륨의 줄. 시간 제한 없음(디스크 크기만큼).
- 실행 노드: 켜진 VM이면 그 노드. 아니면 원본이 로컬 풀이면 볼륨의 노드(`status.node`, 오프라인이면 409 `node_unavailable`), 공유 풀이면
  차례로 VM의 `spec.node`(꺼진 VM이 고정된 노드), 요청을 받은 노드, 그 밖의 온라인 노드 가운데 **두 풀을 모두 쓸 수 있는**(풀 목록에 있고
  준비됨) 첫 노드. 없으면 409 `pool_unavailable`. 대상 풀은 그 노드에서 쓸 수 있어야 한다(로컬 → 다른 노드의 로컬은 비목표).
- 연결 복제(자식): 옮기면 평탄화된다(라이브는 `sync: full`로 사슬 전체, 오프라인은 `copy_volume`이 사슬을 읽어 씀) — 마이그레이션과 같다.
  `move_volume`이 `base`를 지운다. 필요 공간은 가상 크기로 어림한다(사슬 전체가 들어오므로). 다른 볼륨의 기반(템플릿 디스크)은 409.
- 정리 기록: `migration-disks/{task}.json`을 그대로 쓰되 `kind: move`(새 칸, 기본 `migration`)와 항목의 `source`(원본 사본 — 옮긴 뒤 지울
  것). 규칙: Task가 끝나지 않았으면 둔다. 끝났으면 볼륨 기록이 가리키지 않는 항목(`created` 또는 `source`)을 지운다(QEMU를 보지 않는다 —
  끝난 Task는 아래 settle로 QEMU를 이미 맞췄다).
- 라이브: 다시 검사 → 기록(대상, created=false) → `create_volume`(같은 id·크기, 대상 형식) → created=true → `activate_volume` →
  `disk_location`으로 `RuntimeDisk` → `Hypervisor::move_disk(vm, 디스크 순번, &runtime, opts{speed, timeout, stall, progress, cancel})` →
  `move_volume`(확정) → 원본 끄기·지우기 → 기록 지움. 진행률 단계 `copying-disks`(바이트, 마이그레이션과 같은 이름), 5초에 한 번까지(마이그레이션과 같은 `report_copy`).
  속도는 `[migration] bandwidth_mib`, 한도는 `disk_timeout`·10분 정체(마이그레이션과 같은 값).
- 오프라인: 기록 → `copy_volume`(취소가 오면 복사를 끊고 대상 지움) → `move_volume` → 원본 지움.
- 끊긴 Task(orbivisord 재시작): 실패로 기록하기 전 정리에서 `Hypervisor::settle_disk_move`로 QEMU를 맞추고, 장치가 새 사본에 있으면 확정
  (`move_volume`) 뒤 원본을 지울 것으로, 아니면 새 사본을 지울 것으로 둔다.
- 비트맵: 옮긴 디스크의 dirty bitmap은 따라가지 않는다 → 그 VM의 다음 증분 백업·복제 회차는 전체(마이그레이션의 qcow2→raw와 같다).
- VM 켜기 막기: 오프라인 이동 중에는 API 켜기가 409 `vm_busy`(VM의 끝나지 않은 Task), reconciler도 그 볼륨의 `volume-move`가 돌면 켜지 않는다
  (크기 늘리기와 같은 규칙).

### 5.4 마이그레이션의 디스크마다 풀과 취소
- `POST /vms/{key}/migrate` `{node, pool?, pools?: {"볼륨 이름 또는 id": "풀"}}`. `pools`의 열쇠는 복사할(노드 로컬) 디스크여야 한다(아니면 400).
  `scheduler::disk_moves`가 볼륨마다 덮어쓰기를 받는다. 복제본으로 옮기는 경우(`existing`)와 섞이면 지금처럼 400.
- 취소 `POST /tasks/{id}/cancel` → 202(Task). 받는 것: `volume-move`(어느 단계든 — 끝나지 않았으면), `vm-migrate`의 아직 시작 전·`queued`·
  `copying-disks`. 그 밖 409 `not_cancellable`(메모리 단계는 짧고 시간 제한이 있다). 실행 노드가 `disk-move`를 모르면 409 `cluster_upgrading`.
  권한: 그 Task를 만드는 권한(마이그레이션은 VM의 `vm.migrate`, 디스크 옮기기는 볼륨의 `storage.allocate`).
- 실행기: 1초마다 레이블을 보는 감시가 `watch`로 드라이버에 알린다. mirror(`wait_mirrors_ready`·`move_disk`)는 받으면 미러를 치우고
  `Migration("cancelled")` → 기존 실패 길(대상 사본 지움, 원본 계속). 복제본 따라잡기(`catch_up_disks`)는 한 패스가 끝난 뒤 본다.
  Task는 `failed`와 오류 "cancelled", 원인 코드 `task_cancelled`.

### 5.5 공유 디스크
- 만들기 `POST /volumes {…, shared: true}`, 바꾸기 `PUT /volumes/{key}/shared {shared}`(아무 VM·템플릿·스냅샷도 쓰지 않을 때만, 아니면 409
  `volume_in_use`). 조건: 공유 풀(`is_shared` — NFS, `--shared` 디렉터리, RBD, 공유 LVM), raw, 디스크, 암호화 아님, 연결 복제 아님(400).
- VM 쓰기(만들기·고치기·붙이기)마다 API가 디스크 줄의 `shared`를 볼륨에서 채운다(사용자가 준 값은 무시). 공유 볼륨은 `volume_in_use`
  검사를 건너뛴다. 상태 머신 `exclusive_values`는 `shared: true`인 디스크 줄을 뺀다.
- 노드: reconciler가 공유 디스크를 `share_volume`으로 켜고(공유 LVM은 `lvchange -asy`) `RuntimeDisk.shared = true`. QEMU: 파일 노드
  `cache.direct=on`, 장치 `share-rw=on`(명령줄과 핫플러그 둘 다). SELinux: 공유 디스크 fd는 범주 없는 라벨.
- 거절 409 `shared_disk`: VM 스냅샷, VM 백업(백업 작업은 그 VM을 건너뛰고 실행 기록에 까닭), VM 복제·템플릿 만들기·내보내기·암호화,
  볼륨 스냅샷, 켜진 쓰는 VM이 있는 공유 볼륨의 옮기기·크기 늘리기·복사. 꺼진 뒤에는 된다.
- 되는 것: 라이브 마이그레이션(공유 풀이라 그대로 — 두 노드가 잠시 함께 연다), HA 다시 켜기, 떼기(그 VM에서만), 지우기(아무도 안 쓸 때).
  VM 지우기는 지금처럼 볼륨을 지우지 않는다(볼륨은 독립 객체) — 공유 볼륨은 마지막 VM이 지워져도 남는다.
  복제(replication)는 노드 로컬 디스크만 다루므로 공유 디스크는 원래 빠진다.
- 권한: 공유 볼륨의 주인은 풀이다(붙은 VM이 아니라 — 여러 VM이 쓰므로). 붙이기는 VM의 `vm.disk` + 풀의 `storage.allocate`(지금 그대로).
- 디스크 serial 기본값은 볼륨에서 나오므로 모든 VM에서 같다(클러스터 파일 시스템이 같은 디스크로 안다).
- 웹: 볼륨 목록 "공유" 표시와 쓰는 VM들, 볼륨 만들기의 "여러 VM이 함께 쓰기"(공유 풀·raw일 때만 켜짐), 디스크 붙이기 대화상자에 다른 VM이
  쓰는 공유 볼륨도 보임.

### 5.6 VMware multi-writer
- 꺼서 이전(cold)에서만(multi-writer 디스크는 vSphere에서 스냅샷이 안 되어 따뜻한 이전 불가 — 그대로 `vmware_multi_writer` 막음).
- 같은 계획 안에서 같은 vmdk(`file`)를 가진 항목들의 그 디스크는 **공유 볼륨 하나**: 차례가 먼저인 항목(이름 순)이 복사해 `shared` 볼륨을
  만들고, 나머지 항목은 복사하지 않고 그 볼륨이 준비되기를 기다려 붙인다. 데이터스토어 매핑의 대상 풀이 공유 풀이 아니면 막음
  (`vmware_multi_writer_pool`). 계획 밖 VM과 함께 쓰는 디스크는 막음(`vmware_multi_writer_outside` — 다른 VM이 쓰는 중일 수 있다).
- 복사를 맡은 항목이 실패·취소되면 그 볼륨은 그 항목의 정리 규칙대로 지워지고(준비되지 않은 볼륨), 기다리던 항목의 전환은 다시 할 수 있는
  오류("shared disk … is not copied yet")로 실패한다 — 다시 하기(`retry`)에서 차례가 먼저인 남은 항목이 복사를 맡는다(맡는 항목은 늘
  "끝나지 않은 같은 디스크 항목 가운데 이름이 앞인 것"으로 매번 다시 정한다). 정리(`delete_target`)는 다른 항목·VM이 쓰지 않을 때만 공유 볼륨을
  지운다.

### 5.7 이동 입장 제어(계획 118)와의 관계
같은 노드 이동은 망을 쓰지 않으므로 줄(입장 제어)에 서지 않는다. 저장소 부하는 속도 상한(`bandwidth_mib`)과 VM 줄(VM마다 하나씩)로만
막는다. `migrations list`에는 나오지 않고 Task 목록·VM 상세에 진행률이 보인다. 디스크마다 풀을 준 마이그레이션과 취소는 입장 제어 그대로
(줄에서 기다리는 중에도 취소된다).

## 6. 화면
- VM 상세 하드웨어 › 디스크 줄 메뉴 "다른 풀로 옮기기"(켜져 있으면 "멈추지 않고", 꺼져 있으면 "복사해서"). 대화상자: 대상 풀 고르기 →
  미리보기(방식·노드·형식 바뀜·필요 공간/남은 공간·문제) → 옮기기. 진행률과 "취소"는 VM 상세의 작업 줄.
- 스토리지 › 볼륨 줄 메뉴 "다른 풀로 옮기기"(같은 대화상자), "공유" 배지, 쓰는 VM 목록, 공유 켜기/끄기.
- 마이그레이션 대화상자: 디스크마다 대상 풀 고르기(기본은 위의 대상 풀), 진행 중 "취소".
- 새 탭 없음(탭 막대 규칙).

## 7. 시험
- 단위: `disk_moves` 덮어쓰기, `plan_move` 거절·형식·공간, 정리 기록 `decide`의 `move` 규칙, `exclusive_values` 공유 줄, 드라이버
  `move_disk`(가짜 QMP — 명령 차례, 취소, 이름 번갈아), `disk_index`·`disk_nodes` 이름 둘, 명령줄 `share-rw`·`cache.direct`.
- API(FakeStorage·가짜 하이퍼바이저): 이동 라이브·오프라인·취소, 미리보기, 마이그레이션 `pools`, 공유 볼륨 만들기·두 VM 붙이기·거절들.
- 실험실(svc01·svc02): 같은 노드 풀 이동(켜진 VM, 게스트 쓰기 중), 꺼진 VM 이동, NFS 공유 볼륨을 두 노드의 두 VM이 동시에 쓰기(SELinux
  enforcing), 취소.

## 8. 남긴 것
- 공유 디스크를 VM 스냅샷·백업에서 빼고 찍기(VMware independent) — 첫 판은 거절.
- 암호화 볼륨 옮기기(같은 DEK로 대상 만들기), ISO 옮기기, 노드를 건너는 오프라인 이동.
- 옮긴 디스크의 dirty bitmap 이어 가기(다음 증분 전체를 피하기).
- 공유 볼륨 라이브 이동(모든 쓰는 VM을 함께 갈아타기).
- 볼륨 공유 표시 바꾸기와 VM 붙이기가 엇갈리는 좁은 경쟁(두 API 요청이 동시에): 볼륨 revision을 VM 쓰기와 묶지 않는다 — 섞이면 공유가 아닌
  QEMU가 파일 잠금으로 켜지지 못하는 것으로 드러난다.
