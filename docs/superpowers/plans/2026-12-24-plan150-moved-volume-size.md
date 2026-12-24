<!-- 상태: 완료 -->
# Orbivisor 계획 150: 옮긴 볼륨의 크기 기록

**Goal:** 디스크 옮기기(계획 121·145) 뒤 볼륨 기록의 크기가 새 사본의 실제 크기(게스트가 다음 켜기에 보는 크기)와 같다.

**배경(12-24, 계획 145 실행 기록의 남은 낮음):** 블록 풀(LVM-thin·공유 LVM·ZFS)은 사본을 익스텐트·블록 단위로 올려 만들고, raw LUKS는
머리(약 2 MiB)만큼 더 큰 장치를 만든다. 그래서 64 MiB 암호화 raw 볼륨을 LV로 옮기면 보이는 크기가 66 MiB가 되고, 다시 파일 풀로
꺼서 옮기면 파일도 66 MiB다. 그런데 옮기기는 기록의 크기를 고치지 않아 기록은 64 MiB로 남았다. 볼륨을 만들 때(`mark_ready`)와
늘릴 때(`record_grown_size`)는 이미 실제 크기를 기록한다 — 옮기기만 빠졌다.

## 설계

1. **실행기(`tasks/volume_move.rs`):** 옮기기를 확정한 뒤(`move_volume`) 원본을 지우기 전에 새 사본의 `volume_info`를 읽어 기록보다
   크면 `record_grown_size`로 적는다(상태 `disk_bytes` 허가를 먼저 써서 폴더 할당량에 막히지 않고, 적은 뒤 지운다). 재시작으로 끊긴
   옮기기를 맞추는 `settle`도 같다. 옮기기는 이미 확정됐으므로 읽기·쓰기 실패는 경고만 남긴다.
2. **줄이지 않는다:** 원본 크기로 자르는 길(복사 API에 크기 넘기기)은 택하지 않았다. 블록 풀의 VM은 장치 전체를 보므로 게스트가 이미
   남는 부분까지 썼을 수 있다(cloud-init growpart, GPT 뒤 머리) — 자르면 데이터를 잃는다. 대신 반올림은 한 번뿐임을 시험으로 보인다:
   LV 크기 = 올림(보이는 크기 + 머리, 익스텐트)이므로 보이는 크기가 한 번 올라간 뒤에는 같은 값으로 돌아온다.

## 보안

- **할당량:** 허가(`disk_bytes`)는 저장소가 실제로 가진 크기까지만이고 한 번 쓰면 지운다(늘리기와 같은 길). 사용자가 고를 수 있는 값이
  아니다 — 사용량을 적게 세지 않게 하는 쪽이다.
- **평문·키:** 바뀌지 않음(크기만 읽는다). 권한·감사도 바뀌지 않음.

## 시험

- `orbivisor-api/tests/disk_move.rs` `a_moved_volume_records_the_size_of_its_new_copy`: 가짜 저장소가 복사·만들기를 4 MiB로 올릴 때
  꺼진 옮기기·켜진 옮기기 뒤 기록이 4 MiB, 허가는 지워짐, 되돌려 옮겨도 그대로(고침 없이 1 MiB로 실패 확인).
- `orbivisor-driver/tests/lvm_storage.rs` `an_encrypted_raw_volume_grows_once_when_moved_back_and_forth`: 실제 LVM-thin과 디렉터리
  풀 사이로 암호화 raw 64 MiB를 네 번 옮겨 크기가 처음 한 번만 커지고 내용이 같음.

## 실행 기록

- **12-24 구현:** `volume_move.rs` `record_moved_size` — 옮긴 뒤(옛 사본을 지우기 전)와 재시작 정리(`settle`)에서 대상 사본의
  `volume_info` 크기가 기록보다 크면 `record_grown_size`로 적는다(실패는 경고만).
- **시험:** Mac `disk_move` 8/8(고침 전 새 시험은 1 MiB로 실패). svc01 루프 VG `lvm_storage` 7/7 — 암호화 raw 64 MiB가 처음 한 번만
  66 MiB로 커지고 이후 오가도 그대로, 내용 같음(루프 VG는 지움). svc01 전체 묶음 s1224b fmt·clippy·test-api 모두 ok.
- **보안 검토:** 사용자 입력 없음, 할당량 허가는 실제 크기까지·한 번 쓰고 지움, 키·평문 길 변화 없음 — 문제 없음.
