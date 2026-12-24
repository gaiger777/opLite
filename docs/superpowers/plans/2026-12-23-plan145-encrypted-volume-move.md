<!-- 상태: 완료(2026-12-23, main 766d6ac5, 실험실 확인) — 크기 기록은 계획 150 -->
# Orbivisor 계획 145: 암호화 볼륨을 다른 풀로 옮기기

**Goal:** 볼륨 옮기기(`volume move`, 계획 121)가 암호화 볼륨(계획 103)도 받는다. 켜진 VM의 디스크와 꺼진 디스크 모두 새 사본이
같은 DEK로 암호화되고 대상 풀에 평문이 닿지 않는다.

**배경(12-23):** `plan_move`가 암호화 볼륨을 409 `volume_encrypted`("cannot be moved yet")로 막았다. 꺼진 복사는 드라이버가 이미
볼륨 id로 키를 찾아(`luks::volume_key`) LUKS를 거쳐 쓰고, 블록 풀로의 복사도 계획 144에서 됐다. 켜진 디스크 경로만 새 사본을
평문(`create_volume`)으로 만들고 QEMU에 문구 없이 열었다.

## 설계

1. **API(`disk_move.rs`):** `volume_encrypted` 막기를 빼고, 암호화 볼륨이면 기능 `encrypted-disk-move`를 모든 노드가 알릴 때만
   받는다(미리보기의 문제 줄, 옮기기 409 `cluster_upgrading`).
2. **실행기(`tasks/volume_move.rs`):** 켜진 디스크는 볼륨 기록의 감싼 DEK를 이 노드의 KEK로 풀어(`volume_secret`)
   `create_encrypted_volume`으로 LUKS 머리를 쓴 사본을 만들고, `RuntimeDisk.secrets.image`로 넘겨 QEMU가 `{node}-sec` secret으로
   연다(핫플러그와 같은 `open_disk_nodes`). 꺼진 디스크는 바꾸지 않는다(드라이버가 같은 id의 키로 원본을 읽고 대상을 암호화).
3. **볼륨 기록:** id·감싼 DEK·`shared_from`은 그대로다(DEK가 같으므로). 연결 복제는 평탄화되며 `base`만 지운다.
4. **크기 맞추기(드라이버 `fit_target`, 보안 검토 뒤 추가):** mirror는 원본과 대상 크기가 같아야 한다(QEMU 5.1부터, 다르면
   "Source and target image have different sizes"). 블록 풀의 raw LUKS는 장치가 익스텐트·블록 단위로 커지고 LUKS 머리(약 2 MiB)만큼
   빠져 보이는 크기가 명세와 다르다. 대상을 연 뒤 크기를 비교해 작으면 `block_resize`로 키우고, 크면 raw 대상의 파일 노드 위에
   `{node}-cap`(raw `size`)을 끼워 원본 크기만 보이게 다시 연다. 다음 켜기에는 장치 전체가 보여 게스트 디스크가 몇 MiB 커질 수
   있다(꺼진 복사와 같다). 평문 raw 볼륨의 512 B 단위 크기도 같은 길로 맞는다.
5. **원본 사본:** 지금처럼 원본 풀의 `wipe_on_delete`대로 지운 뒤 지운다(암호화 볼륨은 LUKS 머리를 지우는 암호 지우기).

## 보안

- **평문이 닿지 않음:** 켜진 디스크의 새 사본은 만들 때부터 LUKS 머리가 있고 QEMU 미러가 LUKS 층을 거쳐 쓴다. 꺼진 복사는 계획 103-3·144의
  `qemu-img convert` 암호화 대상 경로다. 문구는 secret 파일·QMP secret 객체로만 넘기고 명령줄·로그에 남기지 않는다.
- **섞인 판:** 옛 실행기는 API 검사만 믿고 켜진 디스크의 사본을 평문으로 만든다 — 그래서 새 기능을 모든 노드가 알릴 때만 받는다
  (`upgrade.rs` 섞인 판 단언).
- **권한:** 바뀌지 않음 — 대상 풀의 `storage.allocate`와 공유 볼륨이면 쓰는 VM들의 디스크 권한(계획 121).
- **KEK 없는 노드:** 문구를 풀지 못하면 사본을 만들기 전에 실패하고 정리 기록을 지운다(평문으로 물러나지 않는다).
- 보안 검토: 아래 실행 기록.

## 시험

- `orbivisor-api/tests/disk_move.rs`: 켜진 암호화 디스크 옮기기 — 사본을 같은 문구로 만들고 QEMU에 그 문구를 넘김, 기록의 감싼 DEK
  그대로, 꺼서 되돌리기(복사). 기능을 모르는 노드가 있으면 미리보기 문제 줄·409, 평문 볼륨은 그대로.
- 시험 하네스: VM 맞추기가 API의 KEK 고리를 쓴다(opld와 같다 — 시험에서 암호화 디스크 VM을 켤 수 있게).
- 실험실: 암호화 볼륨을 단 VM을 켠 채 `local` → `labsan`(공유 LVM, raw LUKS)로, 꺼서 되돌리기. LV에 표시 문자열이 평문으로 없고
  게스트 안 파일 해시가 같음.

## 실행 기록

- 12-23 구현: API·실행기·기능 이름·섞인 판 단언·문서. `orbivisor-api` `disk_move` 7/7(실행기 고침 없이는 새 시험이 실패함을 확인).
- 12-23 보안 검토(서브에이전트): 높음 없음, 평문 노출 없음(꺼진 복사 모든 백엔드 조합·연결 복제·secret 객체·실패/취소/재시작·섞인 판 확인).
  - 중간 — 켜진 옮기기의 크기 불일치: Mac QEMU 11.1로 재현("different sizes") → 설계 4 `fit_target`으로 고침. 실제 QEMU 시험
    `qemu_driver` `a_running_disk_moves_onto_a_larger_encrypted_copy`(고침 없이 실패 확인)·`…_smaller_qcow2_copy`.
  - 낮음 — 옛 노드를 닫을 때 backing 층 secret `{node}-b{k}-sec`가 남음 → `close_disk_nodes`가 QOM `/objects`에서 찾아 지운다.
  - 낮음(남김) — 파일 풀 암호화 연결 복제의 꺼진 옮기기는 qemu-img에 backing 문구를 주지 않아 실패한다(평문 노출 없이 정리됨).
    켜진 옮기기는 된다. 실패한 사본·지우기에 실패한 원본의 암호문은 같은 DEK로 풀린다(평문 볼륨과 같은 동작). 꺼진 복사를 거듭하면
    볼륨이 반올림만큼 조금씩 커진다.
  - 사소 — 시험 하네스 주석 위치 고침.
- 12-24 낮음 고침: 꺼진 복사·백업 내보내기(qcow2·VMDK)·NBD 쓰기·백엔드 사이 복사가 암호화 연결 복제의 기반 층 문구를
  `sec2`(`storage::BackingKey`)로 넘긴다 — `dir_storage` `an_encrypted_linked_clone_copies_and_exports_with_both_keys`(고침 없이
  "Parameter 'encrypt.key-secret' is required for cipher"로 실패 확인). 꺼진 복사가 LV 반올림만큼 커지는 것은 남김(드라이버가 볼륨
  기록의 크기를 모른다 — 복사 인터페이스에 크기를 넘겨야 함, 한 번에 LV extent 이하, 데이터 손실 없음).
  → 계획 150에서 옮긴 뒤 기록이 실제 크기를 따르게 고침(커지는 것은 한 번뿐임을 시험으로 확인).
