<!-- 상태: 설계·계획(가지 feat/plan97-pool-import) -->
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
- [ ] 웹 볼륨 카드에서 기존 볼륨을 복사해 만듦 — 97-5
- [ ] fmt·clippy·전체 Rust·웹 tsc·lint·vitest·svc01 일반 시험·탐침 `linux-kvm`·main CI

## 실행 후 기록
