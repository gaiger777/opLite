# 계획 190 구현: 스냅샷 공간 회수(공유 LVM)

설계: `docs/superpowers/specs/2026-12-29-plan190-snapshot-space-reclaim-design.md`

- [x] **Task 1: 드라이버** — `LvmOps::reduce`, `Image::check`, `wipe::wipe_tail`, `Storage::reclaim_snapshot`(기본은 할 일 없음)과 공유 LVM 구현.
  확인: `cargo test -p orbivisor-driver --lib shared_reclaim wipe_tail`(크기 셈, 검사 실패·켜진 LV·다른 노드가 쥔 LV에서 줄이지 않음, 지운 뒤에만
  줄임), 실제 LVM은 `tests/lvm_shared_storage.rs`(노드에서).
- [x] **Task 2: 형식·기능·Task** — `TaskOp::VolumeReclaim { auto }`, 기능 `volume-reclaim`, 줄·시간 제한 없음·주인·컨테이너·이중화 표, reconciler는
  크기 늘리기처럼 기다린다. Task `tasks/volume_reclaim.rs`: 다시 확인 → 드라이버 → `allocated_bytes`. 스냅샷 삭제 뒤 저절로 만들기.
  확인: `cargo test -p orbivisor-api --test volume_reclaim`, reconciler `resolve`.
- [x] **Task 3: API·CLI** — `POST /volumes/{key}/reclaim`(202, 409 `vm_running`·`nothing_to_reclaim`·`cluster_upgrading`, 400),
  `orbivisorctl volume reclaim`. 확인: 같은 시험 파일, `openapi`·권한 표 시험, orbivisorctl 시험, `upgrade`의 섞인 버전 409.
- [x] **Task 4: 웹** — 볼륨 ⋯ 메뉴의 "스냅샷 공간 회수", Task·감사 글(ko·en). 확인: vitest, tsc, eslint.
- [x] **Task 5: 문서** — `docs/guide/storage.md`, `docs/index.md`, 코드 주석의 "줄이지 않는다".
- [x] **Task 6: 검토와 시험** — 보안·코드 검토(새 눈), svc01·svc02 전체 시험, 실험실(실제 iSCSI 공유 LVM, 평문·암호화).
  - 실험실 결과(0.1.49, 1 GiB 디스크, 스냅샷 둘): 평문은 꺼진 채 삭제하자 저절로 3,140 → 2,260 → 1,232 MiB, 암호화는 켜진 채 거절(409 `vm_running`)되고 끈 뒤 직접 회수로 3,140 → 1,236 MiB(0.8초). 다시 켜서 해시가 같았고, 디스크를 가득 채워도 멈추지 않았고, 새 스냅샷도 찍혔다.
