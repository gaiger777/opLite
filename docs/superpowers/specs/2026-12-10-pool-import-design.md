# 계획 97 설계: 풀 가져오기 폴더와 볼륨에서 만들기(웹)

상태: 설계(2026-12-10). 주인 요청: "로컬에서 qcow2 파일을 올려 놓고 스토리지 만들 때 이미지 선택해서 만드는 방법" — 두 뜻 모두
("둘 다 진행해줘").

## 1. 범위
| | 내용 | 제외 |
|---|---|---|
| A | **풀 가져오기 폴더.** 파일 풀(디렉터리·NFS)의 `<풀 루트>/import/`에 운영자가 넣은(scp·rsync·NFS 서버에서 바로) qcow2·raw·vmdk·iso 파일을 노드가 찾아 알리고, 웹·CLI·API로 골라 볼륨(디스크·ISO)으로 가져온다 | 블록 풀(LVM·ZFS·RBD)의 가져오기 폴더(파일 시스템이 없다 — 대상 풀로는 고를 수 있다), 하위 폴더, 자동 가져오기 |
| B | **웹에서 볼륨으로 볼륨 만들기.** 볼륨 만들기 카드에 "원본" 칩: 빈 볼륨(기본) 또는 기존 볼륨 복사(계획 88 `source.volume` — 같은 풀, 크기 ≥ 원본) | 다른 풀로 복사(API가 400 — 그대로), 스냅샷 원본(CLI·API에 있음) |

## 2. A — 가져오기 폴더
### 2.1 노드
- 파일 풀이 준비되면(`pools.rs`의 확인) `import/`를 만든다(0750, 있으면 그대로). 만들지 못해도 풀은 준비됨(경고만).
- 풀 확인 때(§2.4) `import/`의 **일반 파일**만 본다(심볼릭 링크·하위 폴더·
  `.`으로 시작하는 이름·`.part`로 끝나는 이름은 뺀다). 이름 순 최대 200개, 이름은 UTF-8·255바이트 이하·`/` 없음.
- 형식 알아보기(앞 64 KiB): qcow2 매직 `QFI\xfb`, VMDK `KDMV` 또는 `# Disk DescriptorFile`, ISO `CD001`(32769)·UDF
  `BEA01`/`NSR0`, 그 밖은 확장자 `.raw`·`.img`면 raw, 아니면 `unknown`(목록에는 보이고 가져올 때 `source_format`을 주어야 한다).
- `PoolState.import_files: Vec<PoolImportFile { name, size_bytes, modified_ms, format }>`(비면 쓰지 않음 — 옛 노드는 버림).
  바뀐 때만 상태를 쓴다(이름·크기·시각이 같으면 그대로).
- 공유 풀(NFS·`--shared` 디렉터리)은 모든 노드가 같은 폴더를 본다 — API가 이름으로 합친다.

### 2.2 API
- `GET /pools/{key}/import-files` → `[{name, size_bytes, modified_ms, format, nodes: [node 이름]}]`(권한: 풀을 볼 수 있음).
  노드마다의 `PoolState`에서 모은다(풀 id가 같은 상태만). 기능 `pool-import-files`가 모든 노드에 없으면 빈 목록 + 머리
  설명 없음(옛 노드는 칸이 없을 뿐).
- `POST /volumes/import/pool-file {name, pool, source_pool, file, node?, source_format?, format?, content?}` → 202 Task
  (`VolumeImport`, 원본 = `<source_pool 루트>/import/<file>`). 검사:
  - 기능 `pool-import-files`(모든 노드) — 아니면 409 `feature_unavailable`.
  - 권한: 대상 풀 `storage.allocate`(기존 가져오기와 같음) + 원본 풀 `storage.allocate`(파일을 옮겨 가므로).
  - `file`은 목록에 있는 이름(그 노드의 `import_files`) — 아니면 404 `import_file_not_found`. `node`가 없으면 파일이 보이는
    온라인 노드 중 대상 풀을 쓸 수 있는 첫 노드, 없으면 409 `pool_not_ready`.
  - 이름·대상 풀·공간(파일 크기 + 1 GiB)은 업로드 사전 확인(`check_import_target`·`check_space`)과 같다.
  - `source_format`이 없으면 알아본 형식(`unknown`이면 400 `invalid_request`). `content: iso`는 `format` 무시(raw).
- 노드에서: 대상 풀 = 원본 풀이고 원본을 그대로 둘 형식(`uploads::as_is`)이면 `import/<file>` → `<루트>/<id>.<형식>`으로
  **이름만 바꾸고**(같은 파일 시스템, 복사 없음) 가져오기 Task가 제자리 확인(`check_in_place`·`check_import_source`)만 한다.
  아니면 Task가 원본을 변환해 대상 풀에 쓰고 원본을 지운다(지금 가져오기와 같음 — "가져오면 폴더에서 빠진다").
  - 이름 바꾸기·변환 전에 `symlink_metadata`로 일반 파일인지 다시 본다(경로는 루트 아래 고정, 이름 검사).
  - Task가 실패하면: 이름을 바꿨으면 되돌린다(`import/<file>`), 변환이면 원본을 그대로 둔다.
- 감사: `volume import from pool file {source_pool}/import/{file} to pool {pool}`.

### 2.3 CLI·웹
- `orbivisorctl pool import-files POOL`(표: 이름·크기·형식·고친 때·노드), `orbivisorctl volume import NAME --pool P
  --pool-file SRC_POOL/FILE [--node N] [--source-format F] [--format F] [--iso]`(`--file`과 함께 쓰지 않음).
- 웹 이미지 카드(디스크·ISO 더하기): 원본 고르기에 셋째 길 **"풀 가져오기 폴더"** — 파일 풀마다 목록(ISO 카드는 iso만,
  디스크 카드는 iso가 아닌 것), 고르면 이름 칸을 파일 이름에서 채우고 원본 형식 칩을 알아본 형식으로. 목록이 비면 "풀의
  `import/` 폴더에 파일을 넣으면 여기 보입니다(5분마다, 풀 서랍의 다시 보기)" 안내.
- 풀 서랍(PoolSheet)에 "가져오기 폴더" 구획: 경로(`<루트>/import`)·파일 수·"가져오기" 버튼(이미지 카드를 그 파일로 연다).

### 2.4 언제 읽나
풀 확인(설정 `[pools] refresh_secs`, 기본 15초 — 디렉터리 확인과 같은 blocking 작업·시간 제한 안)마다 `import/` 목록을
읽는다. 머리(64 KiB)는 이름·크기·고친 시각이 바뀐 파일만 다시 읽는다(풀마다 캐시). 다시 보기 버튼·API는 두지 않는다(웹은
목록을 실시간 상태로 받는다). 복사 중인 파일을 가져오지 않게 운영자는 `.part`로 복사한 뒤 이름을 바꾼다(안내서) — 이름이
`.part`로 끝나면 목록에서 뺀다.

### 2.5 기능·호환
- 기능 `pool-import-files`(점검표: `node.rs` FEATURES·시험, bootstrap 네 목록, `upgrade.rs` MIXED_CHECKED). 섞인 판에서
  가져오기 API는 409, 목록은 새 노드의 것만.
- `data-format.txt`: `PoolState.import_files`(없으면 안 씀) → 같은 번호.

## 3. B — 웹 볼륨 카드의 원본
- 칩 "원본": `빈 볼륨`(기본) | 볼륨 하나(목록: 준비된 디스크 볼륨, 이름·풀·크기). 고르면 풀 칩은 원본의 풀로 고정(바꾸면
  안내 "복사는 같은 풀 안에서만"), 크기는 원본 크기(GiB 올림)를 기본으로, 더 작으면 문제 "원본보다 작을 수 없음".
- 본문 `{name, spec: {pool, size_bytes, format}, source: {volume: id}}`. 형식은 원본의 형식이 기본(바꿀 수 있음 — 서버가
  변환해 복사).
- 기능 `volume-snapshots`가 클러스터에 없으면 칩을 숨긴다.
- 이미지를 올린 뒤 "이 이미지로 VM 만들기" 옆에 "복사해 볼륨 만들기"(카드를 그 원본으로 연다)는 넣지 않는다(목록에서 고르면 된다).

## 4. 시험
- 드라이버: 가져오기 폴더 읽기(링크·하위 폴더·숨김·`.part` 뺌, 200 상한, 형식 알아보기 — 고정물 머리).
- API(FakeStorage): 목록 합치기(공유·로컬, 옛 풀 id 상태 무시), 가져오기 검사(권한 둘·기능·없는 파일·`unknown` 형식·이름
  충돌·공간), 제자리 이름 바꾸기와 실패 되돌림, 변환 길(원본 지움).
- CLI: 인자 충돌, 표.
- 웹: 이미지 카드 셋째 길(목록·형식 칩·이름 채우기·본문), 볼륨 카드 원본 칩(풀 고정·크기 문제·본문), 풀 서랍 구획.
- 탐침 `linux-kvm`: 실제 qcow2를 `import/`에 넣고 가져와 VM이 부팅(파일 풀 e2e에 한 단계).
