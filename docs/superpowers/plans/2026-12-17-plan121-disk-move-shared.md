# 계획 121 — 디스크 옮기기(라이브·오프라인·마이그레이션 디스크별 풀·취소)와 공유 디스크(여러 VM이 붙이기)

설계 `../specs/2026-12-17-disk-move-shared-disk-design.md`. 가지 `feat/plan121`(작업 공간 `~/ai-pjt/opLite-wt/ws121`).

원칙: 미리보기(`/move/-preview`)는 옮기기와 **같은 판단**(`disk_move::plan_move`)을 부른다 — 웹은 그 답을 그대로 그린다(계획 116).
새 스펙 칸은 거짓·빈 값이면 적지 않고(옛 노드가 `deny_unknown_fields`로 거절하지 않게) 기능 상수 `disk-move`·`shared-disks`로 막는다.

## 단계

1. **자료형**: `TaskOp::VolumeMove{pool}`, `VmMigrate.pools`(디스크 볼륨 id → 풀), `CANCEL_LABEL`, 실패 코드 `task_cancelled`,
   `VolumeSpec.shared`·`DiskSpec.shared`·`RuntimeDisk.shared`, `shared_volume_problem`, 기능 상수 두 개(+ bootstrap 네 목록),
   배타 값에서 공유 디스크 빼기. 구조체 칸은 `tools/fill_fields.py`로 채움. 데이터 형식 지문. → `cargo test -p orbivisor-types -p orbivisor-cluster`
2. **드라이버**: 노드 이름 `disk{n}` ↔ `disk{n}-mv` 번갈기(`disk_index`·`disk_nodes`가 둘 다 앎, 떼기·fleecing·비트맵 이름 맞춤 —
   마이그레이션은 이름이 다르면 `block-bitmap-mapping`), `move_disk`(blockdev-add → mirror → ready → job-complete → 옛 노드 지우기,
   표시 파일 `disk-move.json`)·`settle_disk_move`, `MirrorOptions.cancel`, 공유 디스크 `share-rw=on`·`cache.direct=on`·SELinux
   `svirt_image_t:s0`. 가짜 하이퍼바이저도 같게. → `cargo test -p orbivisor-driver disk_move`
3. **API 옮기기**: `disk_move.rs`(계획·미리보기·옮기기·취소 끝점), Task `volume-move`(라이브·오프라인, 정리 기록 역할 `move`, 끊긴 뒤
   `settle`), 실행기가 취소 레이블을 봄, 마이그레이션 `pools`(디스크마다 대상 풀, `copying-disks` 취소). FakeStorage 시험.
4. **API 공유**: 볼륨 만들기 `shared`, `PUT /volumes/{key}/shared`, 붙이기에서 `DiskSpec.shared` 채우기·사용 중 검사 건너뛰기,
   reconciler `share_volume`, 거절(스냅샷·백업·복제·템플릿·내보내기·암호화·볼륨 스냅샷·라이브 옮기기 409 `shared_disk`, 켜진 VM이
   쓰는 동안 크기·복사), 권한 주인 = 풀, 백업 작업은 건너뜀, VMware multi-writer → 공유 볼륨 하나.
5. **CLI**: `volume move`, `vm disk move`, `vm migrate --disk-pool DISK=POOL`, `task cancel`, `volume create --shared`, `volume share`.
6. **웹**: 옮기기 창(미리보기 답 그대로), 볼륨 공유 표·쓰는 VM들·켜기 끄기, 붙이기 창에 공유 볼륨, 마이그레이션 창 디스크별 풀·취소,
   실패 i18n. `gen:api`, vitest.
7. **안내서**: vms.md(디스크 옮기기·공유 디스크), storage, web-ui.md.
8. **마무리**: svc01 전체 시험(`-j 1`), 실험실 배포·확인(같은 노드 풀 옮기기, 꺼진 VM 옮기기, 두 VM 공유 디스크 동시 쓰기, 취소),
   사진 `~/ai-pjt/opLite-wt/shots-p121/`, 합치기, CI.

## 결과

- 서버·드라이버·CLI·웹·안내서 구현, B5(VMware multi-writer → 공유 볼륨 하나)는 따로 가지에서 하고 합침.
- 실험실(svc01, TCG aarch64, 2026-12-17):
  - 같은 노드 라이브 옮기기: 게스트가 0.2초마다 쓰는 동안 `local`→`p121`(200 MiB qcow2, 0.27초)·3 GiB raw(약 1초). QEMU PID 그대로, fd가 새
    파일로, 옛 파일 지움. 끈 뒤 게스트 기록 0..1323 모두 있음(두 번의 옮기기를 가로질러 빠짐 없음).
  - 꺼진 VM 옮기기: `p121`→`local` 오프라인 복사, 표지 그대로.
  - 취소: 3 GiB 라이브 옮기기 0.5초 뒤 `task cancel` → `failed`/`task_cancelled`, 원본 fd 그대로, 대상 파일 없음. 복사가 1초 안에 끝나면
    취소 요청이 늦어 그대로 성공한다(실행기가 1초마다 봄 — 한계).
  - 공유 디스크: 공유 LVM(`labsan`) raw 1 GiB를 VM 둘에 붙여 함께 켬(`cache.direct=on`, `share-rw=on`). 두 게스트가 동시에 600개씩 써서
    LV에 A 600·B 600, 서로 상대의 마지막 기록을 읽음. 스냅샷·복제는 409 `shared_disk`, 노드 로컬 풀 공유 볼륨은 400.
  - 실험실에서 찾은 결함: 공유 디스크 fd가 O_DIRECT가 아니라 QEMU가 `cache.direct=on` fdset을 거절 → O_DIRECT로 염(3a81199d).
- 보안 검토(합치기 전): 공유 볼륨의 주인이 풀이라 풀의 `storage.allocate`만으로 다른 폴더·공간 VM의 공유 디스크를 붙이기·옮기기·공유
  끄기·늘리기·복원 세션 쓰기가 됐다 → 쓰는 VM마다 `vm.disk`/`vm.config`를 요구(`require_shared_users`), 취소는 옮기기와 같은 권한
  (볼륨이 없거나 다른 Task면 권한 확인 없이 레이블을 쓰지 않음). 시험 `a_shared_volume_needs_rights_on_the_vms_using_it`.
- 한계: 암호화 볼륨은 옮기지 않음(409 `volume_encrypted`), 공유 볼륨은 암호화 불가. 실행기 취소 확인 주기 1초.
