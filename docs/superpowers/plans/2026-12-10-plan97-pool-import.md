<!-- 상태: 완료·main 합침 -->
# Orbivisor 계획 97: 풀 가져오기 폴더와 볼륨에서 만들기(웹)

**Goal:** 운영자가 파일 풀의 `import/` 폴더에 넣은 qcow2·raw·vmdk·iso를 골라 볼륨으로 가져오고(A), 웹 볼륨 만들기에서 기존
볼륨을 원본으로 고른다(B).

**설계:** `docs/superpowers/specs/2026-12-10-pool-import-design.md`.

## 단계 (가지 `feat/plan97-pool-import`)
| 단계 | 내용 | 시험 |
|---|---|---|
| 97-1 | 타입 `PoolImportFile`·`PoolState.import_files`, 기능 `pool-import-files`(점검표 전부), `data-format.txt` | 타입 직렬화, 기능 목록 시험 |
| 97-2 | 노드: 파일 풀 확인 때 `import/` 만들기·읽기(일반 파일만, 숨김·`.part` 뺌, 200 상한), 형식 알아보기(머리, 캐시) | 드라이버/데몬 단위(임시 디렉터리·고정물 머리) |
| 97-3 | API `GET /pools/{key}/import-files`, `POST /volumes/import/pool-file`(검사, 제자리 이름 바꾸기·되돌림, 변환), 감사 | API 시험(FakeStorage) |
| 97-4 | CLI `pool import-files`, `volume import --pool-file` | CLI 단위 |
| 97-5 | 웹: 이미지 카드 셋째 길, 풀 서랍 구획, 볼륨 카드 원본 칩, ko/en, `schema.d.ts` | vitest |
| 97-6 | 안내서(storage.md·vms.md), 탐침 `linux-kvm` 한 단계, 색인 | 탐침 |

## 완료 기준
- [ ] `import/`에 넣은 qcow2가 15초 안에 목록에 보이고, 같은 풀·qcow2면 복사 없이 볼륨이 됨, 다른 풀이면 변환됨 — 97-2·97-3
- [ ] ISO 카드가 `import/`의 iso를 고름 — 97-5
- [x] 웹 볼륨 카드에서 기존 볼륨을 복사해 만듦 — 97-5
- [x] fmt·clippy·전체 Rust·웹 tsc·lint·vitest·svc01 일반 시험·탐침 `linux-kvm`·main CI

## 실행 후 기록
### 97-1~97-6 (2026-12-10, 가지 `feat/plan97-pool-import`)
- **한 것**: 기능 `pool-import-files`(점검표·섞인 판 단언 `volume import --pool-file`), `PoolState.import_files`·`PoolImportFile`·
  `ImportFileFormat`, 드라이버 `import_dir`(폴더 만들기·일반 파일만·형식 알아보기·캐시·`open_regular` O_NOFOLLOW), 노드 풀 확인이
  읽음(같은 blocking 작업·시간 제한), Task `volume-import-pool-file`(`tasks/pool_file.rs` — 같은 풀·같은 형식은 rename 뒤 제자리
  확인, 아니면 변환 후 원본 지움, 실패하면 `give_back`), API `GET /storage-pools/{key}/import-files`·`POST /volumes/import/pool-file`
  (`check_import_target_on` — Task 노드 기준), CLI `pool import-files`·`volume import --pool-file`, 웹 이미지 카드 셋째 원본·볼륨 카드
  원본 칩·풀 서랍 폴더 줄, 안내서 `storage.md#가져오기-폴더`.
- **설계와 다른 점**: ① 원본 경로는 API가 아니라 Task 노드가 원본 풀 루트로 푼다(NFS 마운트 지점은 노드마다 다를 수 있음) — 그래서
  새 Task 종류. ② 폴더 읽기는 디렉터리 mtime 30초 대신 풀 확인(15초)마다, 머리는 캐시. ③ 웹 목록은 API를 묻지 않고 노드 실시간
  상태에서 셈(서버와 같은 규칙). ④ NFS 마운트 지점에 남은 빈 `import/`는 언마운트 정리가 지운다(시험의 가짜 마운트에서 드러남).
  ⑤ 공간은 미리 보지 않음(원격 노드의 풀 — Task가 `pool_out_of_space`).
- **확인에서 고친 것**: ① `data-format.txt`에 97-3(TaskOp·API 자료형) 지문을 빠뜨림(탐침 `linux-kvm`). ② 노드가 만든 `import/` 때문에
  "풀 디렉터리가 비었나"를 보는 데몬 시험(declarative·e2e·templates·install_media·web)이 풀 확인 시점에 따라 실패 — `common::pool_left`가
  `import/`를 뺀다(svc01 declarative-qemu에서 드러남).
