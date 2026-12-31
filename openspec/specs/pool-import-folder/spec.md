# pool-import-folder

> 기준 main `419a61f6` (2026-12-30) · 도메인 storage · 계보 계획 97, 116, 194 · 안내서 `docs/guide/storage.md#가져오기-폴더`

## Purpose

풀 가져오기 폴더는 파일 풀(디렉터리·NFS·CephFS)의 루트 아래 `import/`에 운영자가 직접 넣은 이미지 파일을 볼륨으로 만드는 길이다. 노드가 폴더를
읽어 파일과 형식을 알리고, 운영자는 API·CLI·웹에서 파일을 골라 디스크나 ISO 볼륨으로 가져온다. 큰 이미지를 브라우저로 올리지 않아도
되고, 같은 풀에 같은 형식으로 두면 복사 없이 파일을 옮기기만 한다.

## Requirements

### Requirement: 파일 풀마다 가져오기 폴더를 둔다

노드는 디렉터리·NFS·CephFS 풀의 쓰기 확인을 통과할 때 풀 루트에 `import`가 없으면 `<풀 루트>/import/`를 권한 0750으로 만들어야 한다(SHALL).

#### Scenario: 폴더가 없는 디렉터리 풀

- **GIVEN** 디렉터리 풀 `local`의 루트에 `import`가 없다
- **WHEN** 노드가 풀을 확인한다
- **THEN** `<풀 루트>/import/`가 권한 0750으로 생기고 알리는 파일은 없다

#### Scenario: 폴더가 이미 있다

- **GIVEN** 운영자가 `import/`를 다른 권한으로 미리 만들었다
- **WHEN** 노드가 풀을 확인한다
- **THEN** 폴더의 권한을 바꾸지 않고 안의 파일을 읽는다

#### Scenario: 폴더 자리에 파일이 있다

- **GIVEN** 풀 루트의 `import`가 폴더가 아니라 일반 파일이다
- **WHEN** 노드가 풀을 확인한다
- **THEN** 풀은 `ready`이고 알리는 파일은 없다

### Requirement: 풀을 확인할 때마다 폴더를 다시 읽어 알린다

노드는 풀을 확인할 때마다(설정 `[pools] refresh_secs`, 기본 15초) 가져오기 폴더의 파일을 노드 상태 `status.pools[<풀 이름>].import_files`에
`name`·`size_bytes`·`modified_ms`·`format`으로 알려야 한다(SHALL).

#### Scenario: 파일을 넣고 뺀다

- **GIVEN** `import/`에 `cloud.qcow2`를 넣었다
- **WHEN** 노드가 풀을 다시 확인한다
- **THEN** `import_files`에 이름 `cloud.qcow2`, 형식 `qcow2`인 항목이 하나 있다
- **AND** 파일을 지우면 그다음 확인에서 항목이 사라진다

#### Scenario: 풀이 준비되지 않았다

- **WHEN** 풀의 쓰기 확인이 실패하거나, 저장소가 멈춰 쓰기 확인이 10초 안에 끝나지 않는다
- **THEN** 풀 상태는 `ready`가 거짓이고 `import_files`는 비어 있다

### Requirement: 일반 파일만 이름 순으로 200개까지 알린다

노드는 가져오기 폴더에서 이름이 맞고 읽을 수 있는 일반 파일만 이름 순으로 최대 200개 알려야 한다(SHALL).

#### Scenario: 빼는 항목

- **GIVEN** `import/`에 `b.qcow2`, `a.img`, `c.qcow2.part`, `.hidden`, 하위 폴더 `sub`, 심볼릭 링크 `link.raw`가 있다
- **WHEN** 노드가 폴더를 읽는다
- **THEN** `a.img`, `b.qcow2` 차례로 둘만 알린다

#### Scenario: 맞지 않는 이름

- **WHEN** 이름이 255바이트를 넘거나, 역슬래시가 들었거나, UTF-8이 아닌 파일이 있다
- **THEN** 그 파일은 알리지 않는다

#### Scenario: 읽을 수 없는 파일

- **WHEN** 새로 넣었거나 바뀐 파일을 노드가 열거나 읽지 못한다(예: 노드에 읽기 권한이 없는 NFS 파일)
- **THEN** 그 파일은 알리지 않고 200개에도 세지 않는다

#### Scenario: 200개를 넘는다

- **GIVEN** 이름이 맞는 파일이 205개 있다
- **WHEN** 노드가 폴더를 읽는다
- **THEN** 이름 순으로 앞의 200개만 알린다

### Requirement: 폴더가 심볼릭 링크면 따라가지 않는다

노드는 풀 루트의 `import`가 심볼릭 링크면 가리키는 곳을 읽지 않고 빈 목록으로 다뤄야 한다(SHALL).

#### Scenario: 풀 밖을 가리키는 링크

- **GIVEN** `import`가 `x.img`가 든 다른 디렉터리를 가리키는 링크다
- **WHEN** 노드가 폴더를 읽는다
- **THEN** 알리는 파일이 없다

### Requirement: 형식은 파일 머리로, 머리로 모르면 확장자로 알아본다

노드는 파일의 앞 64 KiB로 `qcow2`·`vmdk`·`iso`를 알아보고, 어느 것도 아니면 확장자가 `.raw`·`.img`(대소문자 무시)일 때 `raw`, 아니면
`unknown`으로 알려야 한다(SHALL).

#### Scenario: 머리로 알아본다

- **WHEN** 파일이 `QFI\xfb`로 시작하거나, `KDMV`나 `# Disk DescriptorFile`로 시작하거나, 섹터(2 KiB) 16~31 가운데 하나에 `CD001`·`NSR02`·`NSR03`
  식별자가 있다
- **THEN** 이름과 상관없이 차례로 `qcow2`, `vmdk`, `iso`다

#### Scenario: 확장자로 알아본다

- **GIVEN** 머리가 모두 0이다
- **WHEN** 이름이 `disk.IMG`와 `disk.bin`이다
- **THEN** 차례로 `raw`, `unknown`이다

#### Scenario: ISO 머리가 없는 `.iso`

- **WHEN** 빈 파일의 이름이 `x.iso`다
- **THEN** `unknown`이다

#### Scenario: 바뀌지 않은 파일

- **GIVEN** 파일의 이름·크기·고친 시각이 지난 확인과 같다
- **WHEN** 노드가 폴더를 다시 읽는다
- **THEN** 머리를 다시 읽지 않고 지난번에 알아본 형식을 쓴다

### Requirement: 풀의 가져오기 폴더 목록을 API로 답한다

API는 `GET /storage-pools/{key}/import-files`에 파일마다 `name`·`size_bytes`·`modified_ms`·`format`과 파일을 보는 노드 이름 `nodes`를 200으로
답해야 한다(SHALL).

#### Scenario: 디렉터리 풀

- **GIVEN** 노드 `node1`이 풀 `local`에 8바이트 `noble.qcow2`와 `notes.bin`을 알렸다
- **WHEN** `GET /storage-pools/local/import-files`를 부른다
- **THEN** 200이고 두 항목이며, 첫 항목은 `name`이 `noble.qcow2`, `format`이 `qcow2`, `size_bytes`가 8, `nodes`가 `["node1"]`이다

#### Scenario: 두 노드가 같은 CephFS 파일을 본다

- **GIVEN** 온라인 노드 `a`와 `b`가 마운트한 CephFS 풀 `files`의 `import/boot.iso`를 알렸다
- **WHEN** 원본 풀에 할당 권한이 있는 사용자가 `GET /storage-pools/files/import-files`를 부른다
- **THEN** `boot.iso`는 한 항목으로 나오고 `nodes`에 두 노드의 이름이 있다

#### Scenario: 파일 풀이 아니다

- **WHEN** LVM-thin 풀의 목록을 부른다
- **THEN** 200이고 빈 배열이다

#### Scenario: 없는 풀

- **WHEN** 없는 풀 `nope`의 목록을 부른다
- **THEN** 404 `not_found`다

### Requirement: 준비된 온라인 노드가 알린 파일을 이름으로 합친다

API는 온라인이고 그 풀(id가 같은 상태)이 준비된 노드가 알린 파일만 세어 이름이 같은 파일을 한 항목으로 합치고 이름 순으로 늘어놓아야
한다(SHALL).

#### Scenario: 공유 풀

- **GIVEN** 노드 `node1`과 `node2`가 NFS 풀 `nas`의 `a.iso`를 함께 알렸다
- **WHEN** `nas`의 목록을 부른다
- **THEN** `a.iso`는 한 항목이고 `nodes`는 `["node1", "node2"]`다

#### Scenario: 세지 않는 노드

- **GIVEN** 오프라인 노드, 풀이 준비되지 않은 노드, 같은 이름으로 다시 만들기 전 풀의 상태를 남긴 노드가 있다
- **WHEN** 목록을 부른다
- **THEN** 그 노드들만 알린 파일은 목록에 없다

### Requirement: 풀의 할당 권한이 있어야 보고 가져온다

API는 목록에는 그 풀의 `storage.allocate`를, 가져오기에는 원본 풀과 대상 풀 둘 다의 `storage.allocate`를 요구해야 한다(SHALL).

#### Scenario: 보기만 하는 사용자

- **GIVEN** 사용자가 풀 `local`을 읽을 수 있지만 `storage.allocate`가 없다
- **WHEN** `local`의 목록과, `local`의 파일을 `local`로 가져오기를 부른다
- **THEN** 둘 다 403이다

#### Scenario: 대상 풀에만 권한이 없다

- **GIVEN** 사용자가 원본 풀의 `storage.allocate`를 가졌고 대상 풀은 읽기만 한다
- **WHEN** 가져오기를 부른다
- **THEN** 403 `forbidden`이다

#### Scenario: 읽을 수 없는 풀

- **WHEN** 사용자가 읽을 권한도 없는 풀의 목록을 부른다
- **THEN** 404 `not_found`다

### Requirement: 모든 노드가 기능을 알릴 때만 가져온다

API는 `pool-import-files`를 알리지 않은 노드가 하나라도 있으면 `POST /volumes/import/pool-file`을 409 `cluster_upgrading`으로 거절해야
한다(SHALL).

#### Scenario: 롤링 업그레이드 중

- **GIVEN** `pool-import-files`를 알리지 않은 노드가 남아 있다
- **WHEN** 새 노드에서 `orbivisorctl volume import pi-mixed --pool none --pool-file none/disk.qcow2`를 실행한다
- **THEN** 풀이 있는지 보기 전에 409 `cluster_upgrading`으로 거절된다

#### Scenario: 섞인 판의 목록

- **GIVEN** 같은 상태다
- **WHEN** `GET /storage-pools/{key}/import-files`를 부른다
- **THEN** 거절하지 않고 새 노드가 알린 파일만 답한다

### Requirement: 파일 풀의 목록에 있는 파일만 원본으로 받는다

API는 `source_pool`이 없는 풀이거나 파일 풀이 아니면 400 `invalid_request`로, `file`이 그 풀의 목록에 없으면 404 `import_file_not_found`로
거절해야 한다(SHALL).

#### Scenario: 목록에 없는 파일

- **GIVEN** 풀 `local`의 목록에는 `a.qcow2`만 있다
- **WHEN** `file`을 `b.qcow2`로 적어 가져오기를 부른다
- **THEN** 404 `import_file_not_found`다

#### Scenario: 방금 넣은 파일

- **GIVEN** 노드가 아직 풀을 다시 확인하지 않아 새 파일이 목록에 없다
- **WHEN** 그 파일로 가져오기를 부른다
- **THEN** 404 `import_file_not_found`다

#### Scenario: 블록 풀을 원본으로 적었다

- **WHEN** `source_pool`에 LVM-thin 풀을 적는다
- **THEN** 400 `invalid_request`다(`has no import folder: only directory, NFS and CephFS pools do`)

#### Scenario: 풀을 id로 적었다

- **WHEN** `source_pool`이나 `pool`에 풀의 이름 대신 id를 적는다
- **THEN** 400 `invalid_request`다
- **AND** 목록 API의 `{key}`와 가져오기의 `node`는 이름과 id를 모두 받는다

### Requirement: 파일을 보는 노드에서 실행한다

API는 `node`가 있으면 파일을 보는 온라인 노드 가운데 이름이나 id가 같은 노드를, 없으면 그 가운데 대상 풀을 쓸 수 있는 첫 노드(이름 순)를
Task를 실행할 노드로 골라야 한다(SHALL).

#### Scenario: 노드를 적지 않았다

- **GIVEN** 노드 `node1`과 `node2`가 파일을 보고, 대상 풀을 `node1`은 준비되지 않았다고, `node2`는 준비됐다고 알렸다
- **WHEN** `node` 없이 가져오기를 부른다
- **THEN** Task의 `spec.node`는 `node2`의 id다
- **AND** 대상이 디렉터리 풀이면 그 풀의 상태를 아직 알리지 않은 노드도 쓸 수 있는 노드로 센다

#### Scenario: 파일을 보지 않는 노드를 적었다

- **WHEN** `"node": "elsewhere"`로 가져오기를 부른다
- **THEN** 404 `import_file_not_found`다

#### Scenario: 대상 풀을 쓸 수 있는 노드가 없다

- **GIVEN** 파일을 보는 노드가 모두 대상 풀을 쓸 수 없다
- **WHEN** `node` 없이 가져오기를 부른다
- **THEN** 이름 순 첫 노드로 확인해, 대상 풀의 노드 목록에 그 노드가 없으면 409 `pool_not_on_node`, 있지만 준비되지 않았으면
  409 `pool_unavailable`이다

### Requirement: 원본 형식은 적은 값이 앞서고 모르면 적게 한다

API는 `source_format`이 있으면 그 값을, 없으면 노드가 알아본 형식(`iso`는 `raw`)을 원본 형식으로 쓰고, 알아본 형식이 `unknown`인데
`source_format`이 없으면 400으로 거절해야 한다(SHALL).

#### Scenario: 알아보지 못한 파일

- **GIVEN** 목록의 `notes.bin`은 `format`이 `unknown`이다
- **WHEN** `source_format` 없이 가져오기를 부른다
- **THEN** 400 `invalid_request`이고 문구가 `source_format`(`qcow2`, `raw`, `vmdk`)을 적으라고 한다

#### Scenario: 형식을 적었다

- **WHEN** 같은 파일을 `"source_format": "raw"`, `"format": "raw"`로 가져온다
- **THEN** 202이고 Task가 성공한다

#### Scenario: 알아본 형식과 다른 값을 적었다

- **GIVEN** 노드가 `local`의 `a.qcow2`를 `qcow2`로 알아봤다
- **WHEN** `"source_format": "raw"`, `"format": "raw"`로 `local`에 가져온다
- **THEN** 적은 값이 앞서므로 Task는 이미지 머리와 손상을 보지 않고 파일을 `<볼륨 id>.raw`로 옮긴다

### Requirement: 대상은 올리기와 같은 규칙으로 확인한다

API는 새 볼륨의 이름, 대상 풀, 만들 형식을 볼륨 올리기와 같은 확인으로 거절해야 한다(SHALL).

#### Scenario: 없는 대상 풀

- **WHEN** `pool`을 없는 풀 `nope`로 적는다
- **THEN** 400 `invalid_request`다

#### Scenario: 이미 있는 이름

- **GIVEN** 볼륨 `taken`이 있다
- **WHEN** `name`을 `taken`으로 적는다
- **THEN** 409 `name_taken`이다

#### Scenario: 쓸 수 없는 이름

- **WHEN** `name`을 `import`나 `Noble`로 적는다
- **THEN** 400 `invalid_request`다

#### Scenario: 풀이 담지 못하는 형식

- **WHEN** 대상이 LVM-thin 풀인데 `"format": "qcow2"`로 적는다
- **THEN** 400 `invalid_request`다
- **AND** `format`을 생략하면 파일 풀은 `qcow2`, LVM-thin·ZFS·RBD 풀은 `raw`로 만든다

#### Scenario: 대상이 공유 LVM 풀이다

- **WHEN** 공유 LVM 풀로 `format` 없이 가져온다
- **THEN** 모든 노드가 `lvm-shared-qcow2`를 알리면 `qcow2`로, 알리지 않은 노드가 있으면 `raw`로 만든다
- **AND** 알리지 않은 노드가 있는데 `"format": "qcow2"`를 적으면 409 `cluster_upgrading`이다

### Requirement: 공간은 받을 때 보지 않고 Task가 알린다

API는 대상 풀의 남은 공간을 확인하지 않고 가져오기를 받고, 변환 명령이 공간 부족(`No space left on device` 또는 `ENOSPC`)을 알리면 Task가
원인 코드 `pool_out_of_space`로 실패해야 한다(SHALL).

#### Scenario: 변환하다 풀이 가득 찼다

- **GIVEN** 대상 디렉터리 풀 `fast`의 남은 공간이 변환한 이미지보다 작다
- **WHEN** 가져오기를 부른다
- **THEN** 202이고, Task는 `failed`이며 `status.failure`의 코드는 `pool_out_of_space`, 값은 `pool`이 `fast`, `node`가 실행한 노드의 이름이다

### Requirement: ISO는 파일 풀에 raw로만 가져온다

API와 Task는 `content`가 `iso`인 가져오기에서 대상이 디렉터리·NFS·CephFS 풀이고 형식과 원본 형식이 `raw`이며 내용이 설치 매체인 파일만 볼륨으로
만들어야 한다(SHALL).

#### Scenario: ISO 가져오기

- **GIVEN** `media.iso`는 ISO 9660 이미지다
- **WHEN** `"content": "iso"`로 가져온다
- **THEN** Task가 성공한다

#### Scenario: `content`를 적지 않은 ISO

- **GIVEN** 노드가 `alpine.iso`를 `iso`로 알아봤다
- **WHEN** `content` 없이(CLI는 `--iso` 없이) 파일 풀로 가져온다
- **THEN** 거절하지 않고 원본을 `raw`로 읽어 `qcow2` 디스크 볼륨으로 변환하며, 폴더에서 `alpine.iso`가 사라진다

#### Scenario: qcow2 원본

- **WHEN** 형식이 `qcow2`로 알아본 파일을 `"content": "iso"`로 가져온다
- **THEN** 400 `invalid_request`다

#### Scenario: 대상이 블록 풀이다

- **WHEN** 대상 풀을 LVM-thin으로 적고 `"content": "iso"`로 가져온다
- **THEN** 400 `invalid_request`다

#### Scenario: 설치 매체를 모르는 노드가 있다

- **GIVEN** `install-media`를 알리지 않은 노드가 남아 있다
- **WHEN** `"content": "iso"`로 가져온다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 내용이 ISO가 아니다

- **GIVEN** `fake.iso`의 내용은 `junk`이고 원본 형식은 `raw`로 정해졌다
- **WHEN** `"content": "iso"`로 가져온다
- **THEN** 202로 받고, 섹터 16에 `CD001`도 `BEA01`도 없으므로 Task가 원인 코드 `image_unsupported`로 실패한다

### Requirement: 받은 가져오기는 볼륨과 Task를 만든다

API는 확인을 통과한 가져오기에 평문 볼륨을 `pending`으로 만들고 그 볼륨이 대상인 Task `volume-import-pool-file`을 202로 답해야 한다(SHALL).

#### Scenario: 가져오기 요청

- **WHEN** `{"name": "noble", "pool": "local", "source_pool": "local", "file": "noble.qcow2"}`로 `POST /volumes/import/pool-file`을 부른다
- **THEN** 202이고 답은 `spec.op.kind`가 `volume-import-pool-file`인 Task다
- **AND** 감사 로그의 설명은 `volume noble imported from local/import/noble.qcow2 (8 bytes) to pool local on node node1` 꼴이다

#### Scenario: 이미지로 표시한다

- **WHEN** 디스크 볼륨을 `"image": true`로 가져온다
- **THEN** 볼륨에 레이블 `orbivisor.io/role=image`가 붙는다
- **AND** `"content": "iso"`면 `image`를 적어도 붙지 않는다

#### Scenario: Task를 만들지 못했다

- **WHEN** 볼륨을 만든 뒤 Task 만들기가 실패한다
- **THEN** API는 만든 볼륨을 지우고 그 오류로 답한다

### Requirement: 같은 풀에 같은 형식으로 두면 복사하지 않고 옮긴다

Task는 대상이 원본 풀과 같고 원본 형식과 만들 형식이 같으면(`qcow2`에서 `qcow2`, `raw`에서 `raw`) 변환하지 않고 파일을 볼륨 자리
`<풀 루트>/<볼륨 id>.<형식>`으로 이름만 바꿔야 한다(SHALL).

#### Scenario: qcow2 파일을 그 풀에 둔다

- **GIVEN** `local`의 `import/noble.qcow2`는 qcow2다
- **WHEN** `local`로 가져온다
- **THEN** 볼륨은 `ready`이고 `spec.format`은 `qcow2`이며, 볼륨 파일의 내용은 원본과 같다
- **AND** 변환을 부르지 않고 `import/`에서 `noble.qcow2`가 사라진다

#### Scenario: 이름을 바꿀 수 없다

- **GIVEN** `import/`가 풀 루트와 다른 파일 시스템의 마운트라 이름 바꾸기가 실패한다
- **WHEN** 같은 풀에 같은 형식으로 가져온다
- **THEN** 변환으로 넘어가지 않고 Task가 `cannot move <파일 경로> into the pool`로 시작하는 오류로 실패하며, 파일은 폴더에 남는다

### Requirement: 그 밖에는 변환한 뒤 원본을 지운다

Task는 대상 풀이 다르거나 형식이 바뀌면 원본을 대상 풀의 볼륨으로 변환하고, 변환이 끝나면 가져오기 폴더의 원본을 지워야 한다(SHALL).

#### Scenario: 다른 풀로

- **GIVEN** `local`의 `import/win.vmdk`를 노드가 `vmdk`로 알아봤다
- **WHEN** 디렉터리 풀 `fast`로 `format` 없이 가져온다
- **THEN** 볼륨은 풀 `fast`에 `qcow2`로 생기고 `local`의 `import/`에서 `win.vmdk`가 사라진다

#### Scenario: 같은 풀에서 형식을 바꾼다

- **WHEN** `local`의 `b.qcow2`를 `"format": "raw"`로 `local`에 가져온다
- **THEN** `<볼륨 id>.raw`가 생기고 `import/b.qcow2`는 사라진다

#### Scenario: raw 파일을 형식 없이 가져온다

- **GIVEN** `disk.img`를 노드가 `raw`로 알아봤다
- **WHEN** 같은 파일 풀로 `format` 없이 가져온다
- **THEN** 만들 형식이 `qcow2`이므로 옮기지 않고 변환한다

### Requirement: 실행하는 노드가 원본 파일을 다시 확인한다

Task는 원본 경로를 실행하는 노드의 풀 루트에서 풀고, 옮기거나 변환하기 전에 심볼릭 링크를 따라가지 않고 열어 일반 파일이 아니면 실패해야
한다(SHALL).

#### Scenario: 받은 뒤 파일이 사라졌다

- **GIVEN** 가져오기를 받은 뒤 운영자가 파일을 지웠거나 같은 파일의 다른 가져오기가 먼저 가져갔다
- **WHEN** Task가 시작한다
- **THEN** Task는 `failed`이고 오류는 파일 경로와 열지 못한 까닭이다

#### Scenario: 링크로 바뀌었다

- **GIVEN** 목록에 오른 뒤 파일이 심볼릭 링크로 바뀌었다
- **WHEN** Task가 시작한다
- **THEN** Task는 링크가 가리키는 파일을 읽지 않고 실패한다

#### Scenario: 원본 풀이 지워졌다

- **WHEN** Task가 시작할 때 원본 풀이 없다
- **THEN** 원인 코드 `pool_not_found`로 실패한다

### Requirement: 홀로 서는 온전한 이미지만 볼륨이 된다

Task는 정해진 원본 형식으로 읽은 이미지가 암호화됐거나 다른 파일을 가리키면, 옮기기만 하는 qcow2는 손상됐을 때도 거절해야 한다(SHALL).

#### Scenario: 다른 파일을 가리키는 이미지

- **WHEN** 기반 파일이나 외부 데이터 파일이 있는 qcow2, 또는 기술자만 있는 VMDK를 가져온다
- **THEN** Task가 원인 코드 `image_unsupported`로 실패한다

#### Scenario: 암호화한 qcow2

- **WHEN** LUKS로 암호화한 qcow2를 가져온다
- **THEN** Task가 `image is encrypted`와 원인 코드 `image_unsupported`로 실패한다

#### Scenario: 옮기기만 하는 qcow2

- **WHEN** 같은 풀에 qcow2 그대로 가져온다
- **THEN** `qemu-img check`가 손상을 알리면 실패하고, 누수만 알리면 받는다

### Requirement: 볼륨은 이미지의 실제 크기로 준비된다

Task는 성공할 때 볼륨의 `status.phase`를 `ready`로 기록하고, 이미지의 가상 크기를 읽었으면 `spec.size_bytes`를 그 값으로 고쳐야 한다(SHALL).

#### Scenario: 8 MiB qcow2

- **GIVEN** 가상 크기 8 MiB인 `a.qcow2`를 가져오기 전 볼륨의 `size_bytes`는 0이다
- **WHEN** Task가 성공한다
- **THEN** 볼륨의 `spec.size_bytes`는 8388608이다

#### Scenario: 크기를 읽지 못했다

- **WHEN** 볼륨이 될 파일을 다 만든 뒤 이미지의 크기를 읽지 못한다
- **THEN** Task는 성공하고 볼륨은 `size_bytes`가 0인 채 `ready`가 된다

#### Scenario: 진행

- **WHEN** Task가 도는 동안 조회한다
- **THEN** `status.progress.stage`는 `checking`, `converting`(옮기기만 하면 없다), `finishing` 차례이고 `total_bytes`는 원본 파일의 크기다

### Requirement: 실패한 옮기기는 파일을 폴더로 돌려놓는다

Task는 실패하면 볼륨 자리로 옮긴 파일을, 원본 풀을 쓸 수 있고 폴더에 같은 이름이 없을 때 가져오기 폴더의 원래 이름으로 되돌리고, 만들던 볼륨을
지워야 한다(SHALL).

#### Scenario: 옮긴 뒤 확인에서 실패

- **GIVEN** `local`의 `import/fake.iso`(내용 `junk`)를 같은 풀의 ISO 볼륨 `fake`로 가져온다
- **WHEN** Task가 `image_unsupported`로 실패한다
- **THEN** `import/fake.iso`가 같은 내용으로 돌아와 있고 `GET /volumes/fake`는 404다

#### Scenario: 변환에 실패

- **WHEN** 다른 풀로 변환하다 실패한다
- **THEN** 원본은 옮긴 적이 없어 폴더에 그대로 있고 만들던 볼륨은 지워진다

#### Scenario: 옮긴 뒤 orbivisord가 다시 시작했다

- **GIVEN** 파일을 옮긴 뒤 확인하는 동안 orbivisord가 내려갔고 풀은 다시 시작할 때 쓸 수 있다
- **WHEN** orbivisord가 다시 뜬다
- **THEN** Task를 이어 하지 않고 원인 코드 `task_interrupted`로 끝내며 파일을 폴더로 되돌린다

### Requirement: 풀을 떼면 마운트 지점에 남은 빈 폴더를 치운다

노드는 더 쓰지 않는 NFS·CephFS 풀을 언마운트한 뒤 마운트 지점에 남은 빈 `import/`를 마운트 지점과 함께 지워야 한다(SHALL).

#### Scenario: 풀에서 노드를 뺐다

- **GIVEN** NFS 풀 `nas`의 노드 목록에서 이 노드를 뺐고 그 풀의 디스크를 쓰는 VM이 이 노드에 없다
- **WHEN** 노드가 풀을 언마운트한다
- **THEN** 마운트 지점 디렉터리가 남지 않는다

#### Scenario: 폴더가 비지 않았다

- **GIVEN** 언마운트한 마운트 지점의 `import/`에 파일이 있다
- **WHEN** 노드가 남은 마운트 지점을 치운다
- **THEN** 폴더와 파일을 지우지 않는다

### Requirement: CLI로 폴더를 보고 가져온다

CLI는 `orbivisorctl pool import-files <POOL>`로 폴더의 파일을 표로 보이고, `orbivisorctl volume import <NAME> --pool <P> --pool-file <POOL>/<FILE>`로
가져온 뒤 Task가 끝날 때까지 최대 15분 기다려야 한다(SHALL).

#### Scenario: 목록

- **WHEN** `orbivisorctl pool import-files local`을 실행한다
- **THEN** 열이 `NAME`, `SIZE`, `FORMAT`, `MODIFIED`, `NODES`인 표를 출력한다

#### Scenario: ISO를 노드를 골라 가져온다

- **WHEN** `volume import media --pool local --pool-file nas/ubuntu.iso --node node2 --iso`를 실행한다
- **THEN** 본문은 `name`이 `media`, `pool`이 `local`, `source_pool`이 `nas`, `file`이 `ubuntu.iso`, `node`가 `node2`, `content`가 `iso`다

#### Scenario: 함께 쓸 수 없는 인자

- **WHEN** `--pool-file`과 `--file`을 함께 주거나, 둘 다 주지 않거나, `--file`과 `--iso`를 함께 준다
- **THEN** 요청을 보내지 않고 인자 오류로 끝난다

#### Scenario: 풀 이름이 없는 값

- **WHEN** `--pool-file d.bin`이나 `--pool-file p/`를 준다
- **THEN** `--pool-file must be POOL/FILE`로 실패한다

#### Scenario: Task가 실패하거나 끝나지 않는다

- **WHEN** 기다리던 Task가 실패한다
- **THEN** CLI는 `task <id> failed: <오류>`로 실패한다
- **AND** 15분이 지나도 끝나지 않으면 `task <id> did not finish in 15 minutes`로 시작하는 오류로 실패한다

### Requirement: 웹은 폴더의 파일을 골라 가져오게 한다

웹 화면은 노드 목록을 읽을 수 있고 모든 노드가 `pool-import-files`를 알릴 때 이미지 더하기 카드에서 가져오기 폴더의 파일을 고르게 하고,
이름·풀·원본 형식을 고른 파일에서 채워야 한다(SHALL).

#### Scenario: 디스크 카드

- **GIVEN** 풀 `local`이 `Noble Server.qcow2`, `mystery.bin`(형식 `unknown`), `alpine.iso`를 알렸다
- **WHEN** 디스크 카드에서 `Noble Server.qcow2`를 고른다
- **THEN** 고를 수 있는 파일에 `alpine.iso`는 없고, 이름은 `noble-server`, 풀은 `local`, 원본 형식은 `qcow2`로 채워진다
- **AND** 만들기를 누르면 그 값으로 `POST /volumes/import/pool-file`을 보낸다

#### Scenario: ISO 카드

- **WHEN** ISO 카드를 연다
- **THEN** 형식이 `iso`인 파일만 고를 수 있고, 보내는 본문에는 `content`가 `iso`이고 `source_format`과 `format`이 없다

#### Scenario: 형식을 모르는 파일

- **WHEN** `mystery.bin`을 고르고 원본 형식을 고르지 않은 채 만들기를 누른다
- **THEN** 요청을 보내지 않고 원본 형식을 고르라고 알린다

#### Scenario: 고를 파일이 없다

- **GIVEN** 모든 노드가 `pool-import-files`를 알리지만 카드에 맞는 파일이 없다
- **WHEN** 카드를 연다
- **THEN** 고르는 칸은 꺼져 있고, `import/` 폴더에 파일을 넣으면 15초 안에 보인다고 안내한다

#### Scenario: 이미지 화면

- **WHEN** 이미지 화면(`/images`)의 카드에서 폴더 파일을 골라 만든다
- **THEN** 보내는 본문에 `"image": true`가 더 있다

#### Scenario: 풀 서랍

- **GIVEN** 디렉터리 풀 `local`의 폴더에 디스크 파일 하나와 ISO 하나가 있다
- **WHEN** 풀 `local`의 서랍을 연다
- **THEN** 개요에 폴더 경로 `<풀 경로>/import`와 파일 수 2가 보인다
- **AND** NFS·CephFS 풀이면 경로 대신 `import/`와 파일 수가 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 파일 풀마다 가져오기 폴더를 둔다 | `crates/orbivisor-driver/src/import_dir.rs::scan` `crates/orbivisord/src/pools.rs::check_all` `crates/orbivisord/src/pools.rs::step` | `crates/orbivisor-driver/src/import_dir.rs::the_folder_is_made_and_only_regular_files_are_listed` `crates/orbivisord/src/pools.rs::dir_pools_list_their_import_folder` | 시험 |
| 풀을 확인할 때마다 폴더를 다시 읽어 알린다 | `crates/orbivisord/src/pools.rs::check_all` `crates/orbivisord/src/pools.rs::tick` `crates/orbivisor-types/src/node.rs::PoolImportFile` `crates/orbivisord/src/config.rs::default_pools_refresh_secs` | `crates/orbivisord/src/pools.rs::dir_pools_list_their_import_folder` | 시험 |
| 일반 파일만 이름 순으로 200개까지 알린다 | `crates/orbivisor-driver/src/import_dir.rs::scan` `crates/orbivisor-driver/src/import_dir.rs::valid_name` `crates/orbivisor-types/src/node.rs::MAX_IMPORT_FILES` | `crates/orbivisor-driver/src/import_dir.rs::the_folder_is_made_and_only_regular_files_are_listed` `crates/orbivisor-driver/src/import_dir.rs::at_most_the_cap_is_listed` `crates/orbivisor-driver/src/import_dir.rs::names_are_checked` | 시험 |
| 폴더가 심볼릭 링크면 따라가지 않는다 | `crates/orbivisor-driver/src/import_dir.rs::scan` | `crates/orbivisor-driver/src/import_dir.rs::a_linked_folder_is_not_followed` | 시험 |
| 형식은 파일 머리로, 머리로 모르면 확장자로 알아본다 | `crates/orbivisor-driver/src/import_dir.rs::detect` `crates/orbivisor-driver/src/import_dir.rs::scan` | `crates/orbivisor-driver/src/import_dir.rs::formats_are_detected_from_the_header_then_the_name` `crates/orbivisor-driver/src/import_dir.rs::the_folder_is_made_and_only_regular_files_are_listed` | 시험 |
| 풀의 가져오기 폴더 목록을 API로 답한다 | `crates/orbivisor-api/src/pool_import.rs::list_import_files` `crates/orbivisor-api/src/pool_import.rs::ImportFileView` `crates/orbivisor-api/src/pool_import.rs::is_file_pool` `crates/orbivisor-api/src/pool_import.rs::gather` | `crates/orbivisor-api/tests/pool_import.rs::the_folder_is_listed_and_a_same_format_file_becomes_the_volume_without_a_copy` | 시험 |
| 준비된 온라인 노드가 알린 파일을 이름으로 합친다 | `crates/orbivisor-api/src/pool_import.rs::gather` `crates/orbivisor-types/src/storage.rs::pool_state_on` | — | 코드 |
| 풀의 할당 권한이 있어야 보고 가져온다 | `crates/orbivisor-api/src/pool_import.rs::list_import_files` `crates/orbivisor-api/src/pool_import.rs::import_pool_file` `crates/orbivisor-api/src/volumes.rs::check_import_target_on` `crates/orbivisor-api/src/authz/mod.rs::require` | `crates/orbivisor-api/tests/pool_import.rs::imports_are_checked` | 시험 |
| 모든 노드가 기능을 알릴 때만 가져온다 | `crates/orbivisor-api/src/pool_import.rs::import_pool_file` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::POOL_IMPORT_FILES` | `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| 파일 풀의 목록에 있는 파일만 원본으로 받는다 | `crates/orbivisor-api/src/pool_import.rs::import_pool_file` `crates/orbivisor-api/src/pool_import.rs::is_file_pool` `crates/orbivisor-api/src/volumes.rs::find_pool` | `crates/orbivisor-api/tests/pool_import.rs::imports_are_checked` | 시험 |
| 파일을 보는 노드에서 실행한다 | `crates/orbivisor-api/src/pool_import.rs::import_pool_file` `crates/orbivisor-types/src/storage.rs::pool_usable_on` `crates/orbivisor-api/src/volumes.rs::check_pool_on` | — | 코드 |
| 원본 형식은 적은 값이 앞서고 모르면 적게 한다 | `crates/orbivisor-api/src/pool_import.rs::import_pool_file` | `crates/orbivisor-api/tests/pool_import.rs::the_folder_is_listed_and_a_same_format_file_becomes_the_volume_without_a_copy` | 시험 |
| 대상은 올리기와 같은 규칙으로 확인한다 | `crates/orbivisor-api/src/volumes.rs::check_import_target_on` `crates/orbivisor-api/src/volumes.rs::check_volume_name` `crates/orbivisor-api/src/volumes.rs::new_volume_format` `crates/orbivisor-api/src/volumes.rs::pool_default` `crates/orbivisor-api/src/volumes.rs::check_volume_format` | `crates/orbivisor-api/tests/pool_import.rs::imports_are_checked` | 시험 |
| 공간은 받을 때 보지 않고 Task가 알린다 | `crates/orbivisor-api/src/pool_import.rs::import_pool_file` `crates/orbivisor-api/src/tasks.rs::import_volume` `crates/orbivisor-api/src/tasks/failure.rs::if_no_space` `crates/orbivisor-types/src/task_failure.rs::is_no_space` | — | 코드 |
| ISO는 파일 풀에 raw로만 가져온다 | `crates/orbivisor-api/src/volumes.rs::check_iso` `crates/orbivisor-api/src/tasks.rs::check_iso_source` `crates/orbivisor-driver/src/storage.rs::is_iso_image` `crates/orbivisor-types/src/storage.rs::pool_holds_isos` | `crates/orbivisor-api/tests/pool_import.rs::a_failed_move_gives_the_file_back` `crates/orbivisor-api/tests/pool_import.rs::imports_are_checked` | 시험 |
| 받은 가져오기는 볼륨과 Task를 만든다 | `crates/orbivisor-api/src/pool_import.rs::import_pool_file` `crates/orbivisor-types/src/task.rs::VolumeImportPoolFile` `crates/orbivisor-types/src/storage.rs::set_image` | `crates/orbivisor-api/tests/pool_import.rs::the_folder_is_listed_and_a_same_format_file_becomes_the_volume_without_a_copy` | 시험 |
| 같은 풀에 같은 형식으로 두면 복사하지 않고 옮긴다 | `crates/orbivisor-api/src/tasks/pool_file.rs::import` `crates/orbivisor-api/src/uploads.rs::as_is` | `crates/orbivisor-api/tests/pool_import.rs::the_folder_is_listed_and_a_same_format_file_becomes_the_volume_without_a_copy` `crates/orbivisor-api/tests/volumes.rs::pool_import_folder_files_become_volumes` | 시험 |
| 그 밖에는 변환한 뒤 원본을 지운다 | `crates/orbivisor-api/src/tasks/pool_file.rs::import` `crates/orbivisor-api/src/tasks.rs::import_volume` | `crates/orbivisor-api/tests/pool_import.rs::another_pool_converts_and_removes_the_original` `crates/orbivisor-api/tests/volumes.rs::pool_import_folder_files_become_volumes` | 시험 |
| 실행하는 노드가 원본 파일을 다시 확인한다 | `crates/orbivisor-api/src/tasks/pool_file.rs::source_path` `crates/orbivisor-api/src/tasks/pool_file.rs::check_regular` `crates/orbivisor-driver/src/import_dir.rs::open_regular` | — | 코드 |
| 홀로 서는 온전한 이미지만 볼륨이 된다 | `crates/orbivisor-api/src/tasks.rs::import_volume` `crates/orbivisor-driver/src/storage.rs::check_source_header` `crates/orbivisor-driver/src/storage.rs::check_image` `crates/orbivisor-driver/src/storage.rs::check_qcow2` | `crates/orbivisor-driver/tests/dir_storage.rs::import_source_must_be_a_single_file` `crates/orbivisor-driver/tests/dir_storage.rs::in_place_qcow2_is_checked_and_encrypted_images_are_refused` | 시험 |
| 볼륨은 이미지의 실제 크기로 준비된다 | `crates/orbivisor-api/src/tasks.rs::mark_ready` `crates/orbivisor-api/src/tasks.rs::import_volume` | `crates/orbivisor-api/tests/volumes.rs::pool_import_folder_files_become_volumes` | 시험 |
| 실패한 옮기기는 파일을 폴더로 돌려놓는다 | `crates/orbivisor-api/src/tasks/pool_file.rs::give_back` `crates/orbivisor-api/src/tasks.rs::cleanup` `crates/orbivisor-api/src/tasks.rs::remove_volume` | `crates/orbivisor-api/tests/pool_import.rs::a_failed_move_gives_the_file_back` | 시험 |
| 풀을 떼면 마운트 지점에 남은 빈 폴더를 치운다 | `crates/orbivisord/src/pools.rs::unmount_unused` | `crates/orbivisord/src/pools.rs::unmounts_nfs_pools_no_longer_usable_unless_a_running_vm_uses_them` | 시험 |
| CLI로 폴더를 보고 가져온다 | `crates/orbivisorctl/src/cli.rs::pool_file_body` `crates/orbivisorctl/src/cli.rs::import_file_rows` `crates/orbivisorctl/src/cli.rs::IMPORT_FILE_HEADERS` `crates/orbivisorctl/src/client.rs::wait_task` | `crates/orbivisorctl/src/cli.rs::volume_import_from_a_pool_file` | 시험 |
| 웹은 폴더의 파일을 골라 가져오게 한다 | `web/src/storage/importFolder.ts::importFiles` `web/src/storage/importFolder.ts::poolFileBody` `web/src/storage/create/ImageCard.tsx::ImageCard` `web/src/storage/usePoolNodes.ts::usePoolNodes` `web/src/images/DiskImagesView.tsx::DiskImagesView` `web/src/storage/PoolSheet.tsx::PoolOverview` `web/src/storage/importFolder.ts::hasImportFolder` `web/src/storage/pools.ts::holdsFiles` | `web/src/storage/VolumesPage.test.tsx` `web/src/storage/importFolder.test.ts` `web/src/storage/PoolsPage.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 계획 194 1부에서 CephFS에도 마운트 뒤 가져오기 폴더를 읽고 파일을 가져오게 했다.
  - 설계 `docs/superpowers/specs/2026-12-10-pool-import-design.md`와 계획 97이 폴더·목록·가져오기·CLI·웹과 기능 `pool-import-files`를 만들었다.
    계획 97의 실행 기록이 설계와 달라진 점(새 Task 종류, 풀 확인마다 읽기, 공간을 미리 보지 않음)을 밝힌다.
  - 계획 116이 요청에 `image`(이미지 라이브러리 표시)를 더했다.
- **실기 확인**: 계획 97은 탐침 `linux-kvm`과 main CI를 통과했다고 적었고, 실험실 장애 주입 스크립트 `scripts/fault-lab.py`가 부팅 디스크를 이
  길로 만든다. "실기 미확인"이라고 밝힌 동작은 두 계획에서 찾지 못했다.
- **문서와 코드의 차이**:
  - `docs/guide/storage.md`의 가져오기 폴더 절은 디렉터리·NFS만 언급한다. CephFS 절과 `pool_import.rs::is_file_pool`에는 CephFS도 포함된다.
  - `docs/guide/storage.md` 가져오기 폴더 — 요청 본문에 `image`가 없다 — 코드는 `image`를 받는다(`docs/guide/vms.md` 이미지 라이브러리는
    가져오기 폴더 요청의 `image: true`를 적는다).
  - 같은 절 — `node`를 생략하면 "대상 풀을 쓸 수 있는 첫 노드"에서 돈다 — 그런 노드가 없으면 파일을 보는 첫 노드로 확인해 409로 거절한다.
  - 같은 절 — 목록에서 빼는 것이 링크·하위 폴더·숨김·`.part`뿐이다 — 코드는 255바이트를 넘거나 역슬래시가 들었거나 UTF-8이 아닌 이름과
    노드가 읽지 못하는 파일도 뺀다.
  - 같은 절 — Task가 실패하면 옮긴 파일은 원래 이름으로 돌아온다 — 돌아오지 않는 때가 있다(아래 결함 의심).
  - 같은 절 "웹" — 풀 서랍 개요에 폴더 경로가 보인다 — NFS·CephFS 풀은 경로 없이 `import/`만 보인다.
  - 설계 §2.2 — `GET /pools/{key}/import-files`, 권한은 풀 보기 — 경로는 `/storage-pools/{key}/import-files`이고 `storage.allocate`가 있어야 한다.
  - 설계 §2.2 — 기능이 없으면 409 `feature_unavailable`, 쓸 노드가 없으면 409 `pool_not_ready` — 코드는 `cluster_upgrading`과
    `pool_not_on_node`·`pool_unavailable`이다.
  - 설계 §2.2 — Task는 `VolumeImport`이고 공간(파일 크기 + 1 GiB)을 미리 본다 — 코드는 Task `volume-import-pool-file`이고 공간을 보지 않는다.
  - 설계 §2.2 — `content: iso`면 `format`을 무시한다 — 코드는 `raw`가 아닌 `format`을 400(`ISO volumes are raw`)으로 거절한다.
  - 설계 §2.2 — 감사 설명은 `volume import from pool file <풀>/import/<파일> to pool <풀>` — 코드는 볼륨 이름·바이트 수·노드까지 적는 다른 문구다
    ("가져오기 요청" 시나리오).
  - 설계 §2.1 — ISO·UDF를 32769바이트의 `CD001`과 `BEA01`·`NSR0`로 알아본다 — 목록은 섹터 16~31의 `CD001`·`NSR02`·`NSR03`을 보고 `BEA01`은 보지
    않으며, Task의 확인은 섹터 16의 `CD001`·`BEA01`만 본다. 두 판단이 달라 목록에서 `iso`인 파일을 Task가 거절할 수 있다.
  - 설계 §2.1 — 폴더를 만들지 못하면 경고한다 — 코드는 아무 기록도 남기지 않는다.
  - 설계 §2.3 — 풀 서랍에 "가져오기" 버튼, 빈 목록 안내는 "5분마다" — 서랍에는 경로와 파일 수만 있고 안내는 15초다.
  - CLI `volume import --format`의 도움말 — 생략하면 공유 LVM은 raw — `--pool-file`이면 형식을 서버가 정하므로 모든 노드가 `lvm-shared-qcow2`를
    알리면 qcow2다.
  - `crates/orbivisor-api/src/tasks/pool_file.rs::import`의 주석 — 다시 시작한 Task는 이미 옮겼을 수 있다 — 도는 중에 끊긴 이 Task는 이어 하지
    않고 실패로 끝난다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - CephFS의 폴더 만들기·두 노드 목록 합치기·파일 및 ISO 가져오기·언마운트 뒤 빈 폴더 정리와 웹 표시를 코드로 확인했다.
  - 파일 풀마다 가져오기 폴더를 둔다: 권한 0750, "폴더가 이미 있다"의 권한, "폴더 자리에 파일이 있다".
  - 풀을 확인할 때마다 폴더를 다시 읽어 알린다: 기본 15초, "풀이 준비되지 않았다"의 빈 목록.
  - 일반 파일만 이름 순으로 200개까지 알린다: UTF-8이 아닌 이름, "읽을 수 없는 파일".
  - 형식은 파일 머리로, 머리로 모르면 확장자로 알아본다: 식별자 `NSR03`.
  - 풀의 가져오기 폴더 목록을 API로 답한다: "파일 풀이 아니다", "없는 풀".
  - 풀의 할당 권한이 있어야 보고 가져온다: "대상 풀에만 권한이 없다", "읽을 수 없는 풀". 시험은 원본과 대상이 같은
    풀이라 둘 다 요구하는지는 가르지 못하고, 상태 403만 본다.
  - 모든 노드가 기능을 알릴 때만 가져온다: 시험의 단언은 앞 판이 `pool-import-files`를 모를 때만 돈다. "섞인 판의 목록"은 시험이 없다.
    CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않고, 이 요구사항의 시험 근거는 이 단언뿐이다(대장 `Q-1791`).
  - 파일 풀의 목록에 있는 파일만 원본으로 받는다: "방금 넣은 파일", "블록 풀을 원본으로 적었다", "풀을 id로 적었다", 없는 원본 풀.
    시험은 목록에 없는 파일의 404만 본다.
  - 원본 형식은 적은 값이 앞서고 모르면 적게 한다: "알아본 형식과 다른 값을 적었다". 시험은 형식이 `unknown`인 파일에만 값을 적는다.
  - 대상은 올리기와 같은 규칙으로 확인한다: 이 경로에서는 "쓸 수 없는 이름", "풀이 담지 못하는 형식", "대상이 공유 LVM 풀이다"의
    시험이 없다. "없는 대상 풀"은 400만 본다.
  - ISO는 파일 풀에 raw로만 가져온다: "`content`를 적지 않은 ISO", "대상이 블록 풀이다", "설치 매체를 모르는 노드가 있다". "qcow2 원본"은 400만 본다.
  - 받은 가져오기는 볼륨과 Task를 만든다: 감사 설명, "이미지로 표시한다", "Task를 만들지 못했다".
  - 같은 풀에 같은 형식으로 두면 복사하지 않고 옮긴다: "이름을 바꿀 수 없다".
  - 그 밖에는 변환한 뒤 원본을 지운다: "raw 파일을 형식 없이 가져온다".
  - 홀로 서는 온전한 이미지만 볼륨이 된다: 시험은 드라이버의 거절을 단언한다. 이 Task가 `image_unsupported`로 끝나는 것은 ISO가 아닌 내용만
    시험이 있다. 누수만 있는 qcow2를 받는 것도 코드로만 봤다.
  - 볼륨은 이미지의 실제 크기로 준비된다: "진행", "크기를 읽지 못했다"(가짜 저장소로 도는 시험이 이 길로 성공하지만 크기를 단언하지 않는다).
  - 실패한 옮기기는 파일을 폴더로 돌려놓는다: "변환에 실패", "옮긴 뒤 orbivisord가 다시 시작했다".
  - 풀을 떼면 마운트 지점에 남은 빈 폴더를 치운다: "폴더가 비지 않았다".
  - CLI로 폴더를 보고 가져온다: 표의 머리 글, "Task가 실패하거나 끝나지 않는다".
  - 웹은 폴더의 파일을 골라 가져오게 한다: 기능을 모르는 노드가 있을 때 숨기는 것, "고를 파일이 없다", "이미지 화면", NFS 풀의 서랍. ISO 카드는
    목록 거르기와 본문만 함수 시험이 있다.
- **다루지 않는 것**:
  - 브라우저·CLI로 파일 올리기(`volume import --file`)와 URL 받기, 올리기 전 확인 — `volume-import`
  - 풀 만들기·마운트·준비 상태와 `refresh_secs`의 다른 쓰임 — `storage-pools`
  - 볼륨 이름·형식의 공통 규칙, 볼륨 지우기 — `volumes`, 출처 볼륨을 복사해 만들기(계획 97의 둘째 부분) — `volume-snapshots`
  - 가져온 ISO를 VM에 꽂기 — `install-media`, 이미지 표시의 쓰임 — `image-library`
  - 볼륨 암호화 — `disk-encryption`, Task의 조회·실패 기록·노드가 빠졌을 때의 공통 처리 — `tasks`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 폴더로 돌려놓지 못한 파일을 볼륨 정리가 지운다. 지금 동작 — `give_back`은 폴더에 같은 이름의 파일이 새로 있거나, 이름 바꾸기가
    실패하거나 30초를 넘기거나, 풀 루트를 확인하지 못하면 알리지 않거나 경고만 남기고 돌아오고, 이어서 `remove_volume`이 볼륨 자리의 파일을
    지운다. 노드가 다시 켜져 NFS가 아직 마운트되지 않았으면 그 자리에서는 지우기도 실패하지만, `pending`으로 남은 볼륨을 다음 시작의 정리가
    지운다. 의심하는 까닭 — 그 파일은 운영자가 넣은 원본의 하나뿐인 사본이고, 안내서와 API 설명은 실패하면 돌아온다고 약속한다. 앵커 —
    `crates/orbivisor-api/src/tasks/pool_file.rs::give_back`, `crates/orbivisor-api/src/tasks.rs::cleanup`,
    `crates/orbivisor-api/src/tasks.rs::sweep_orphans`, `crates/orbivisor-api/src/tasks.rs::retry_orphans`.
  - 결함 의심: 변환이 끝난 직후 끊기면 원본과 볼륨을 모두 잃는다. 지금 동작 — 원본을 지운 뒤에 볼륨을 `ready`로 기록하므로, 그 사이에
    재시작이나 시간 초과로 Task가 실패하면 정리가 변환한 볼륨을 지운다. 대상이 같은 풀이면 `give_back`이 변환한 파일을 원래 이름으로 폴더에
    돌려놓는다(내용의 형식은 바뀌어 있다). 과반수를 잃어 기록이 늦어지면 그 사이가 길어진다. 의심하는 까닭 — `give_back`의 주석은 변환했으면
    원본이 그대로 있다고 본다. 앵커 — `crates/orbivisor-api/src/tasks.rs::import_volume`, `crates/orbivisor-api/src/tasks.rs::mark_ready`,
    `crates/orbivisor-api/src/tasks/pool_file.rs::give_back`.
  - 결함 의심: 가져오기가 10분을 넘으면 실패한다. 지금 동작 — 이 Task는 시간 제한을 두지 않는 목록에 없어 기본 600초가 지나면
    `task_timeout`으로 끝난다. 의심하는 까닭 — 디스크 크기만큼 걸리는 다른 Task(받기·복사·VM 가져오기)는 목록에 있고, 제자리 확인의
    `qemu-img check`는 30분까지 기다리게 되어 있으며, 폴더는 큰 이미지를 위한 길이다. 올리기 Task `volume-import`도 같다. 앵커 —
    `crates/orbivisor-api/src/tasks.rs::execute`, `crates/orbivisor-api/src/tasks.rs::TaskRunnerConfig`,
    `crates/orbivisor-driver/src/storage.rs::CHECK_TIMEOUT`.
  - 결함 의심: 노드마다 다른 파일이 같은 이름이면 다른 노드의 형식으로 가져온다. 지금 동작 — 공유하지 않는 디렉터리 풀에서 `node1`과 `node2`의
    `disk.img`가 서로 달라도 목록은 하나로 합치고 형식·크기는 이름 순 첫 노드의 것이다. `node`로 `node2`를 골라도 `node1`이 알아본 형식을 쓴다.
    `node2`의 qcow2를 `raw`로 읽으면 오류 없이 내용이 틀린 볼륨이 된다. 의심하는 까닭 — `gather`의 주석은 표시할 값을 고르는 규칙만 말하고,
    실행 노드의 형식을 따로 보는 곳이 없다. 앵커 — `crates/orbivisor-api/src/pool_import.rs::gather`,
    `crates/orbivisor-api/src/pool_import.rs::import_pool_file`.
  - 결함 의심: 정리가 볼륨이 이미 `ready`인지 보지 않는다. 지금 동작 — `ready`를 기록한 뒤 Task의 성공을 기록하기 전에 orbivisord가 내려가면,
    다시 뜰 때 `give_back`이 쓸 수 있게 된 볼륨의 파일을 폴더로 옮긴다. 그 짧은 사이에 VM에 붙었으면 볼륨 기록은 남고 파일만 사라진다.
    의심하는 까닭 — 볼륨을 지우는 `remove_volume`은 쓰는 VM이 있으면 멈추는데 `give_back`은 보지 않는다. 앵커 —
    `crates/orbivisor-api/src/tasks/pool_file.rs::give_back`, `crates/orbivisor-api/src/tasks.rs::check_unused`.
  - 결함 의심: 가져오는 사이 같은 이름으로 바뀐 파일을 알아채지 못한다. 지금 동작 — Task는 경로로만 다루고 목록에 오른 크기·시각과 같은지, 처음 연
    파일과 같은지 보지 않는다. 그래서 받은 뒤 바뀐 파일을 앞서 알아본 형식으로 가져오고, 변환하는 동안 운영자가 새 파일로 바꾸면(안내서가 권하는
    `.part` 뒤 `mv`) 변환이 끝난 뒤 가져오지 않은 새 파일을 지운다. 의심하는 까닭 — 지우는 파일이 볼륨에 담기지 않은 운영자의 파일이다. 앵커 —
    `crates/orbivisor-api/src/tasks.rs::import_volume`, `crates/orbivisor-api/src/tasks/pool_file.rs::import`.
  - 결함 의심: 변환한 뒤 원본을 지우지 못한 것을 알리지 않는다. 지금 동작 — 지우기의 결과를 버리므로 경고 없이 Task가 성공하고 원본은 폴더와 목록에
    남는다. 의심하는 까닭 — 안내서와 API 설명은 폴더에서 지운다고 하고, 성공한 Task가 경고를 남기는 길이 있는데 쓰지 않는다. 앵커 —
    `crates/orbivisor-api/src/tasks.rs::import_volume`, `crates/orbivisor-api/src/tasks.rs::perform`.
  - 결함 의심: 가져오기 폴더를 읽는 것이 느리면 풀 전체가 준비되지 않음이 된다. 지금 동작 — 쓰기 확인과 폴더 읽기가 한 작업으로 10초 한도를 함께 쓰므로,
    쓰기 확인이 바로 끝나도 폴더 읽기가 늦으면 `ready`가 거짓이다. 늦게 끝난 목록은 버려서 다음 확인이 파일 머리를 처음부터 다시 읽는다. 의심하는 까닭 —
    주석은 멈춘 NFS가 쓰기 확인에서 걸리는 경우만 말하고, 설계 §2.1은 폴더를 만들지 못해도 풀은 준비됨이라고 한다. 10초를 넘기는 조건은 재지 않았다.
    앵커 — `crates/orbivisord/src/pools.rs::check_all`, `crates/orbivisord/src/pools.rs::tick`.
  - 결함 의심: 폴더의 파일을 볼 수 있는 권한이 길마다 다르다. 지금 동작 — 목록 API는 그 풀의 `storage.allocate`가 없으면 403인데, 같은 파일 이름과
    크기가 노드 상태의 `import_files`에 있어 루트 `cluster.read`만 있어도 노드 조회로 보인다. 거꾸로 풀의 `storage.allocate`만 있고 노드를 읽을 수
    없는 사용자는 API·CLI로는 보고 가져오지만 웹에는 고르는 칸이 없다. 의심하는 까닭 — `importFolder.ts`의 주석은 서버의 목록과 같은 셈이라고 한다.
    앵커 — `crates/orbivisor-types/src/node.rs::PoolState`, `web/src/storage/usePoolNodes.ts::usePoolNodes`,
    `web/src/storage/create/ImageCard.tsx::ImageCard`.
  - 결함 의심: 공유 LVM 풀의 공간 부족에는 원인 코드가 없다. 지금 동작 — 변환 전에 `lvcreate`로 LV를 만들다 VG 공간이 모자라 실패하면, 오류 원문에
    `No space left on device`나 `ENOSPC`가 있을 때만 `pool_out_of_space`를 단다. `lvcreate`의 실제 문구는 돌려 보지 않았다. 의심하는 까닭 — 안내서와 API
    설명은 풀 종류를 가리지 않고 모자라면 `pool_out_of_space`라고 한다. 앵커 — `crates/orbivisor-types/src/task_failure.rs::is_no_space`,
    `crates/orbivisor-driver/src/storage/lvm.rs::create_linear`.
  - 같은 파일을 겹쳐 가져오는 것을 API가 막지 않는다. 같은 풀에 둘을 옮기면 나중 Task가 파일을 찾지 못해 실패한다. 하나가 변환하며 읽는 동안
    다른 하나가 그 파일을 볼륨으로 옮겨 VM이 쓰기 시작하면 변환한 내용이 어떻게 되는지는 확인하지 못했다.
  - 없는 풀은 400, 읽을 수 없는 풀은 404로 답해 둘이 구별되고, 원본이 파일 풀인지는 권한을 보기 전에 답한다. 볼륨 만들기와 올리기도 없는
    풀을 400으로 답하므로 의도인지 정하지 못했다.
  - Task를 맡은 노드가 클러스터에서 제거되면 리더는 Task만 실패로 끝내고 파일을 되돌리지 않는다. 공유 풀이면 옮긴 파일이
    `<볼륨 id>.<형식>`으로 남는데, 그것을 치우는 곳은 찾지 못했다. 볼륨도 `pending`으로 남고 볼륨 지우기는 409 `volume_not_ready`다.
