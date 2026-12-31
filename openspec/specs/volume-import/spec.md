# volume-import

> 기준 main `419a61f6` (2026-12-30) · 도메인 storage · 계보 계획 5, 57, 58, 77, 97, 175, 176, 194 · 안내서 `docs/guide/vms.md#이미지-업로드와-머신-종류`

## Purpose

볼륨 가져오기는 밖에 있는 이미지 파일(VMDK·qcow2·raw·ISO)로 새 볼륨을 만든다. 사용자가 파일을 노드에 올리거나(한 번에 올리기, 끊겨도
이어지는 조각 업로드) 노드가 http·https URL에서 받고, Task가 원본을 검사해 풀의 형식으로 바꾼다. 클라우드 이미지·설치 매체·다른
가상화의 디스크를 들여오려는 사용자가 API·CLI·웹으로 쓴다.

## Requirements

### Requirement: 사전 확인과 올리기는 같은 확인을 쓴다

API는 `POST /volumes/import/check`, `POST /volumes/import`, `POST /uploads`에서 이름·풀·형식·이름 겹침을 같은 확인으로 보고 볼륨을 만들기
전에 거절해야 한다(SHALL).

#### Scenario: 컨테이너의 루트는 가져올 수 없다

- **WHEN** `content=rootfs`로 사전 확인, 한 번 올리기, 조각 업로드 열기, URL 받기를 각각 요청한다
- **THEN** 대상 형식이 `raw`나 `qcow2`여도 네 요청 모두 400 `rootfs_volume`이다
- **AND** `content=guest-rootfs`에도 같은 검사를 적용한다

#### Scenario: 받을 수 있는 업로드의 사전 확인

- **WHEN** 관리자가 `POST /volumes/import/check?name=disk&pool=local&source_format=vmdk&size=1048576`을 부른다
- **THEN** 204이고 볼륨 `disk`는 만들어지지 않는다

#### Scenario: 이름이나 풀이 틀렸다

- **WHEN** 이름 `Bad_Name`이나 예약된 이름 `import`·`download`, 또는 없는 풀 `missing`을 적는다
- **THEN** 400 `invalid_request`다

#### Scenario: 풀을 접속한 노드에서 쓸 수 없다

- **WHEN** 접속한 노드가 풀의 노드 목록에 없거나, 목록에는 있지만 풀이 그 노드에서 준비되지 않았다
- **THEN** 앞은 409 `pool_not_on_node`, 뒤는 409 `pool_unavailable`이고 뒤의 문구에는 노드가 알린 오류가 든다

#### Scenario: 이름이 이미 쓰였다

- **GIVEN** 볼륨 `taken`이 있다
- **WHEN** 같은 이름으로 사전 확인·한 번 올리기·업로드 열기를 부른다
- **THEN** 409 `name_taken`이고, 공간도 모자라면 공간보다 이름을 먼저 알린다

### Requirement: 대상 풀의 할당 권한이 있어야 한다

API는 사전 확인, 한 번 올리기, 업로드 열기·조각 쓰기·끝내기, URL 받기에서 대상 풀의 `storage.allocate`를 요구해야 한다(SHALL).

#### Scenario: 읽기만 할 수 있는 사용자

- **GIVEN** 역할이 viewer인 사용자
- **WHEN** 풀 `local`로 사전 확인을 부르거나 업로드를 연다
- **THEN** 403이다

#### Scenario: 업로드를 연 뒤 권한을 거뒀다

- **GIVEN** 사용자가 업로드를 연 뒤 풀의 `storage.allocate`를 잃었지만 풀을 읽을 수는 있다
- **WHEN** 다음 조각을 보내거나 끝낸다
- **THEN** 403 `forbidden`이다

### Requirement: 만들 볼륨의 형식은 풀이 담는 형식이다

API는 `format`을 적지 않으면 파일 풀은 qcow2, LVM-thin·ZFS·RBD는 raw, 공유 LVM은 모든 노드가 `lvm-shared-qcow2`를 알릴 때 qcow2(아니면 raw)로
정하고, 풀이 담지 못하는 형식은 거절해야 한다(SHALL).

#### Scenario: 형식을 적지 않았다

- **WHEN** LVM-thin 풀 `vg`로 `POST /volumes/import?name=up&pool=vg&source_format=raw`를 부른다
- **THEN** 202이고 볼륨의 `spec.format`은 `raw`다

#### Scenario: 풀이 담지 못하는 형식

- **WHEN** LVM-thin 풀에 `format=qcow2`를 적는다
- **THEN** 400 `invalid_request`이고 문구는 `lvm-thin pools hold raw volumes`다

#### Scenario: 섞인 판의 공유 LVM

- **GIVEN** `lvm-shared-qcow2`를 알리지 않는 노드가 있다
- **WHEN** 공유 LVM 풀에 `format=qcow2`를 적는다
- **THEN** 409 `cluster_upgrading`이고, 형식을 적지 않으면 raw로 받는다

### Requirement: ISO는 디렉터리·NFS·CephFS 풀에 raw로만 둔다

API는 `content`가 `iso`인 올리기와 URL 받기를 모든 노드가 `install-media`를 알리고, 풀이 디렉터리·NFS·CephFS 가운데 하나이고, 원본과 볼륨의 형식이 raw일 때만
받아야 한다(SHALL).

#### Scenario: 블록 풀

- **WHEN** LVM-thin 풀에 `content=iso`로 올린다
- **THEN** 400이고 문구는 `ISO images can be kept only in dir, nfs or cephfs pools`다

#### Scenario: CephFS에 설치 매체 올리기

- **GIVEN** 모든 노드가 `install-media`를 알리고 접속한 노드에서 CephFS 풀 `files`를 쓸 수 있다
- **WHEN** 웹에서 ISO를 올릴 풀을 고른다
- **THEN** 쓸 수 있는 풀 가운데 `files`가 남고 RBD는 빠진다
- **AND** `content=iso`와 `source_format=raw`로 `files`를 지정하고 `format`을 비우면 서버가 raw로 정한다

#### Scenario: raw가 아닌 형식

- **WHEN** `content=iso`에 `format=qcow2`를 적거나 원본 형식을 raw가 아닌 것으로 적는다
- **THEN** 400이고 문구는 앞은 `ISO volumes are raw`, 뒤는 올리기면 `upload ISO images as raw`, URL 받기면 `download ISO images as raw`다

#### Scenario: 기능을 모르는 노드가 있다

- **GIVEN** `install-media`를 알리지 않는 노드가 있다
- **WHEN** `POST /volumes/import`에 `content=iso`를 적는다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 받을 자리에 파일과 1 GiB가 남을 때만 받는다

API는 받을 자리(한 번 올리기는 업로드 디렉터리, 조각 업로드는 그 업로드가 쓰는 디렉터리)의 빈 공간이 받을 크기에 1 GiB를 더한 것보다 적으면 507
`insufficient_storage`로 거절해야 한다(SHALL).

#### Scenario: 너무 큰 파일

- **WHEN** 빈 공간보다 큰 `size`로 사전 확인을 부르거나 업로드를 연다
- **THEN** 507 `insufficient_storage`이고 업로드 기록은 남지 않는다

#### Scenario: 같은 자리에 받는 중인 업로드가 있다

- **GIVEN** 풀에 바로 쓰는 업로드 `first`가 열려 있고, 그 남은 양을 빼면 1 GiB짜리가 더 들어가지 않는다
- **WHEN** 같은 풀에 바로 쓰는 1 GiB 업로드 `second`를 연다
- **THEN** 507 `insufficient_storage`다
- **AND** `first`를 버리면 `second`를 열 수 있고, 업로드 디렉터리에 받는 업로드는 이 예약과 상관없이 열린다

#### Scenario: 올리는 동안 공간이 줄었다

- **GIVEN** 업로드를 연 뒤 받는 자리의 빈 공간이 1 GiB 아래로 줄었다
- **WHEN** 다음 조각을 보낸다
- **THEN** 507 `insufficient_storage`이고 앞서 받은 것은 남는다

### Requirement: 한 번 올리기는 길이를 아는 본문을 받아 Task로 가져온다

API는 `POST /volumes/import`에 `Content-Length`가 있으면 본문을 접속한 노드에 받아 Task `volume-import`를 202로 돌려주고, 없으면 다른 확인보다 먼저
411 `length_required`로 거절해야 한다(SHALL).

#### Scenario: VMDK를 올린다

- **WHEN** 3 MiB 디스크의 VMDK를 `POST /volumes/import?name=imported&pool=local&source_format=vmdk`로 보낸다
- **THEN** 202이고 Task가 성공한 뒤 볼륨 `imported`의 `format`은 `qcow2`, `size_bytes`는 3145728이다
- **AND** 업로드 디렉터리에 올린 파일이 남지 않는다

#### Scenario: 길이를 모르는 본문

- **WHEN** `Content-Length` 없이 없는 풀 `missing`으로 올린다
- **THEN** 411 `length_required`다

### Requirement: 조각 업로드는 먼저 열고 받을 자리를 정한다

API는 `POST /uploads`가 확인을 지나면 업로드를 201로 열어 받은 데(`offset` 0), 권하는 조각 크기, 정해진 형식, 받는 노드, 버리는 시각을 알리고, 빈
파일이나 틀린 지문이나 이 노드에 이미 열린 이름은 거절해야 한다(SHALL).

#### Scenario: 업로드를 연다

- **WHEN** `{"name": "disk", "pool": "local", "source_format": "vmdk", "size": 10}`으로 `POST /uploads`를 부른다
- **THEN** 201이고 `offset`은 0, `format`은 `qcow2`, `direct`는 false, `chunk_size`는 16777216이다
- **AND** `node`는 받는 노드의 id이고 `expires_at`은 `created_at`에서 24시간 뒤다

#### Scenario: 같은 이름의 업로드가 열려 있다

- **GIVEN** 이 노드에 볼륨 이름 `disk`의 업로드가 열려 있다
- **WHEN** 같은 이름으로 다시 연다
- **THEN** 409 `name_taken`이다

#### Scenario: 파일 지문

- **WHEN** `fingerprint`에 `file_name`, `last_modified`, 64자 16진 `head_sha256`을 적어 연다
- **THEN** 201이고 `GET /uploads`가 그 지문을 그대로 돌려준다
- **AND** `size`가 0이거나 `head_sha256`이 16진 64자가 아니거나 `file_name`이 1024바이트를 넘으면 400이다

### Requirement: 형식이 같은 원본은 파일 풀에 바로 받는다

API는 원본과 볼륨의 형식이 같고(raw끼리, qcow2끼리) 풀이 이 노드에서 쓸 수 있는 디렉터리·NFS·CephFS 풀이면 조각을 풀 안의 임시 파일에 받고, 끝내면 변환 없이
그 파일을 볼륨 파일로 삼아야 한다(SHALL).

#### Scenario: raw를 raw 볼륨으로

- **WHEN** 디렉터리 풀에 `format`과 `source_format`이 모두 `raw`인 업로드를 연다
- **THEN** `direct`는 true이고, 받는 동안 풀에는 `.upload-<노드 id>.<업로드 id>.raw.part`만 생긴다
- **AND** 끝낸 뒤 풀에는 `<볼륨 id>.raw`만 있고 내용은 보낸 바이트와 같다

#### Scenario: qcow2를 qcow2 볼륨으로

- **WHEN** qcow2 이미지를 qcow2 볼륨으로 올려 끝낸다
- **THEN** Task는 원본 검사(`qemu-img info`)와 `qemu-img check`만 하고 `qemu-img convert`는 하지 않으며, 누수만 있으면 성공한다
- **AND** 이미지가 손상됐으면 Task는 원인 코드 `image_unsupported`로 실패하고 볼륨과 파일이 남지 않는다

#### Scenario: CephFS에서 형식을 유지하는 조각 업로드

- **GIVEN** 접속 노드의 풀 상태와 마운트 확인이 모두 성공한다
- **WHEN** CephFS에 raw ISO를 raw로 받는 조각 업로드를 연다
- **THEN** `direct`가 true이고 마운트된 풀 안에 `.raw.part`로 끝나는 파일을 쓴다

#### Scenario: 형식을 바꾸는 원본

- **WHEN** VMDK를 디렉터리 풀에 올린다
- **THEN** `direct`는 false이고 조각은 노드의 업로드 디렉터리에 받는다

### Requirement: 조각은 받은 데에서 이어지는 것만 받는다

API는 `PUT /uploads/{id}?offset=`의 `offset`이 받은 데와 같고 조각이 64 MiB와 업로드의 남은 크기를 넘지 않을 때만 이어 쓰고 새 `offset`을 200으로
돌려줘야 한다(SHALL).

#### Scenario: 차례대로 보낸다

- **GIVEN** 크기 10바이트의 업로드가 열려 있다
- **WHEN** `offset=0`으로 4바이트를 보낸다
- **THEN** 200이고 `offset`은 4다

#### Scenario: 같은 조각을 다시 보내거나 앞질러 보낸다

- **GIVEN** 4바이트를 받았다
- **WHEN** `offset=0`이나 `offset=8`로 보낸다
- **THEN** 409 `upload_offset_mismatch`이고 `details.offset`은 4다

#### Scenario: 업로드 크기를 넘는다

- **GIVEN** 크기 10바이트의 업로드가 4바이트를 받았다
- **WHEN** `offset=4`로 7바이트를 보낸다
- **THEN** 400 `invalid_request`다

#### Scenario: 너무 큰 조각

- **WHEN** 67108864바이트를 넘는 조각을 보낸다
- **THEN** 413 `chunk_too_large`다

#### Scenario: 조각의 길이가 없거나 맞지 않는다

- **WHEN** `Content-Length` 없이 조각을 보내거나, 본문이 `Content-Length`보다 짧게 끝난다
- **THEN** 앞은 411 `length_required`이고, 뒤는 400 `invalid_request`이며 그때까지 쓴 바이트는 남는다

### Requirement: 끊긴 조각은 닿은 데까지 남는다

API는 조각을 받다가 연결이 끊기면 그때까지 쓴 바이트를 남기고 `GET /uploads/{id}`의 `offset`으로 알려 거기서 이을 수 있게 해야 한다(SHALL).

#### Scenario: 8바이트 가운데 3바이트만 닿았다

- **GIVEN** 8바이트 조각을 보내다 3바이트 뒤에 연결이 끊겼다
- **WHEN** `GET /uploads/{id}`를 부르고 `offset=3`으로 나머지 5바이트를 보낸다
- **THEN** `GET`의 `offset`은 3이고, 나머지를 보낸 답은 200에 `offset` 8이다

#### Scenario: 노드를 다시 켰다

- **GIVEN** 업로드가 열린 노드의 orbivisord가 다시 시작했다
- **WHEN** 연 사람이 `GET /uploads`를 부른다
- **THEN** 24시간이 지나지 않은 업로드가 받은 데와 함께 보인다

### Requirement: 업로드는 연 사람만 다룬다

API는 `/uploads`의 읽기·쓰기·끝내기·버리기에서 부른 사람이 접속한 노드에 연 업로드만 다루고, 다른 요청이 쓰는 중이
아닌 남의 업로드는 없는 것과 같이 404로 답해야 한다(SHALL).

#### Scenario: 다른 관리자

- **GIVEN** 관리자 `admin`이 연 업로드가 있다
- **WHEN** 다른 관리자 `other`가 그 id로 `GET`이나 `PUT`을 부른다
- **THEN** 404이고, `other`의 `GET /uploads`는 빈 `items`다

#### Scenario: 다른 노드에 접속했다

- **GIVEN** 업로드를 노드 A에 열었다
- **WHEN** 같은 사람이 노드 B에 `GET /uploads/{id}`를 부른다
- **THEN** 404다

### Requirement: 한 업로드는 한 번에 한 요청만 쓰고 버리기는 기다리지 않는다

API는 조각을 쓰거나 끝내는 중인 업로드에 온 다른 조각·끝내기를 409 `upload_busy`로 거절하되, `DELETE /uploads/{id}`는 끝내는 중이 아니면 204로 받아
이름을 바로 풀고 받은 것을 지워야 한다(SHALL).

#### Scenario: 조각을 받는 중에 버린다

- **GIVEN** 업로드 `plain`이 8바이트 조각 가운데 3바이트를 받은 채 기다린다
- **WHEN** `DELETE /uploads/{id}`를 부르고 같은 이름으로 새 업로드를 연다
- **THEN** 앞은 204, 뒤는 201이다
- **AND** 받던 조각이 끝나면 그 요청은 404이고, 버린 업로드의 받은 파일과 기록은 남지 않는다

#### Scenario: 두 요청이 겹쳤다

- **GIVEN** 업로드가 조각을 받는 중이다
- **WHEN** 같은 업로드에 다른 조각이나 끝내기를 보낸다
- **THEN** 409 `upload_busy`다

#### Scenario: 끝내는 중에 버린다

- **GIVEN** 업로드가 볼륨과 Task를 만드는 중이다
- **WHEN** `DELETE /uploads/{id}`를 부른다
- **THEN** 409 `upload_busy`다

### Requirement: 다 받은 업로드만 끝내고 끝내지 못하면 받은 것을 남긴다

API는 `POST /uploads/{id}/complete`에서 다 받은 업로드로만 볼륨과 Task `volume-import`를 만들어 202로 답하고, 볼륨이나 Task를 만들지 못하면 받은 파일을 받은
자리에 둔 채 다시 끝낼 수 있게 해야 한다(SHALL).

#### Scenario: 덜 받았다

- **GIVEN** 10바이트 가운데 4바이트를 받았다
- **WHEN** 끝내기를 부른다
- **THEN** 409 `upload_incomplete`이고 `details.offset`은 4다

#### Scenario: 다 받았다

- **WHEN** 10바이트를 다 보내고 본문 없이 끝내기를 부른다
- **THEN** 202이고 Task의 `spec.op.kind`는 `volume-import`다
- **AND** Task가 성공하면 볼륨은 `ready`이고, 업로드 기록은 지워져 `GET /uploads/{id}`는 404다

#### Scenario: 그새 이름이 쓰였다

- **GIVEN** 업로드를 연 뒤 다른 요청이 같은 이름의 볼륨을 만들었다
- **WHEN** 끝내기를 부른다
- **THEN** 409 `name_taken`이고 업로드는 받은 것과 함께 남는다

#### Scenario: Task를 만들지 못했다

- **WHEN** 받은 파일을 볼륨 자리로 옮긴 뒤 Task 만들기가 실패한다
- **THEN** 만든 볼륨을 지우고 파일을 받은 자리로 되돌린다

### Requirement: 끝낼 때 준 SHA-256이 다르면 업로드를 버린다

API는 끝내기의 `sha256`이 받은 파일의 SHA-256과 대소문자를 가리지 않고 견줘 다르면 400 `upload_checksum_mismatch`로 거절하고 업로드를 버려야 한다(SHALL).

#### Scenario: 해시가 다르다

- **GIVEN** 4바이트 `abcd`를 다 받았다
- **WHEN** 다른 내용의 SHA-256으로 끝내기를 부른다
- **THEN** 400 `upload_checksum_mismatch`이고 볼륨은 없으며 `GET /uploads/{id}`는 404다

#### Scenario: 끊긴 뒤 이어 받은 파일

- **GIVEN** 조각이 3바이트에서 끊겨 나머지를 이어 받았다
- **WHEN** 파일 전체의 SHA-256을 대문자로 적어 끝낸다
- **THEN** 202다

### Requirement: 24시간 동안 조각이 오지 않은 업로드는 버린다

노드는 켜질 때와 (켜진 뒤 업로드를 한 번이라도 열었으면) 10분마다 도는 정리에서 마지막 조각에서 24시간이 지난 업로드, 받은 파일이 사라진 기록, 기록
없는 받는 파일을 지우되, 받는 풀이 보이지 않는 업로드는 건드리지 않아야 한다(SHALL).

#### Scenario: 버려진 업로드

- **GIVEN** `expires_at`이 지난 업로드와 아직 지나지 않은 업로드가 있다
- **WHEN** 정리가 돈다
- **THEN** 지난 업로드만 받은 파일과 기록이 지워진다

#### Scenario: 받는 풀이 마운트되지 않았다

- **GIVEN** NFS 풀에 바로 받던 업로드의 시간이 지났고 풀이 마운트되지 않았다
- **WHEN** 정리가 돈다
- **THEN** 기록을 두고, 풀이 다시 보이면 지운다

#### Scenario: 방금 생긴 고아

- **GIVEN** 기록 없는 받는 파일이 생긴 지 10분이 되지 않았다
- **WHEN** 정리가 돈다
- **THEN** 지우지 않는다(여는 중일 수 있다)

#### Scenario: 정리가 돌기 전에 시간이 지난 업로드를 부른다

- **GIVEN** 업로드의 `expires_at`이 지났고 정리는 아직 돌지 않았다
- **WHEN** 연 사람이 `GET /uploads/{id}`를 부르거나 조각을 보내거나 끝낸다
- **THEN** 404이고 받은 파일과 기록을 그 자리에서 지운다
- **AND** `GET /uploads`에는 부르기 전에도 보이지 않고, 같은 이름의 업로드를 새로 열 수 있으며 남은 양을 공간 예약에 더하지 않는다

### Requirement: 받는 저장소가 응답하지 않으면 503으로 답한다

API는 업로드 하나를 읽거나 조각을 쓰거나 끝낼 때, 받는 파일 시스템의 호출(끝내며 받은 파일 전체를 다시 해시하는 읽기는 뺀다)이 30초 안에 끝나지 않으면
503 `pool_not_responding`으로, 받는 풀이 이 노드에서 보이지 않으면 503 `pool_unavailable`로 답해야 한다(SHALL).

#### Scenario: 멈춘 NFS

- **GIVEN** NFS 풀에 바로 받는 업로드가 있고 서버가 멈췄다
- **WHEN** 조각을 보낸다
- **THEN** 30초 뒤 503 `pool_not_responding`이다
- **AND** `GET /uploads`는 그 업로드를 빼고 200이다

#### Scenario: 마운트가 풀렸다

- **GIVEN** 바로 받던 풀이 이 노드에 마운트되지 않아 받는 파일이 보이지 않는다
- **WHEN** `GET /uploads/{id}`를 부른다
- **THEN** 503 `pool_unavailable`이고, 받은 데를 0으로 알리지 않는다
- **AND** `GET /uploads`는 그 업로드를 빼고 200이다

### Requirement: 원본은 다른 파일을 가리키지 않는 이미지 하나여야 한다

노드는 변환하기 전에 원본이 다른 파일을 가리키거나, 암호화됐거나, `content`가 `iso`인데 설치 매체가 아니면 Task를 원인 코드 `image_unsupported`로 실패시켜야
한다(SHALL).

#### Scenario: 기술자만 있는 VMDK

- **WHEN** `/etc/hosts`를 extent로 가리키는 텍스트 VMDK를 올린다
- **THEN** Task는 `descriptor-only VMDK cannot be imported`가 든 오류로 실패하고 볼륨과 풀 파일이 남지 않는다

#### Scenario: 기반 파일이 있는 qcow2

- **WHEN** 기반 파일이나 외부 데이터 파일이 있는 qcow2를 가져온다
- **THEN** Task는 `qcow2 image has a backing file`이나 `qcow2 image has an external data file`이 든 오류로 실패한다
- **AND** 암호화된 이미지면 `image is encrypted`가 든 오류로 실패한다

#### Scenario: ISO가 아닌 파일

- **WHEN** 32 KiB 뒤에 `CD001`도 `BEA01`도 없는 파일을 `content=iso`로 가져온다
- **THEN** Task는 `not an ISO 9660 or UDF image`로 실패하고 볼륨을 지운다

#### Scenario: 원본 형식을 잘못 적었다

- **WHEN** `source_format`에 `qcow2`나 `vmdk`를 적었는데 `qemu-img`가 원본을 그 형식으로 열지 못한다
- **THEN** Task는 `qemu-img failed: …`로 실패하고 원인 코드는 없다
- **AND** `raw`라고 적으면 형식을 알아보지 않으므로 qcow2 파일이어도 거절하지 않고 파일의 바이트를 그대로 디스크 내용으로 삼는다

### Requirement: 가져온 볼륨의 크기는 이미지가 정하고 진행을 단계로 알린다

노드는 가져오기를 `checking`, `converting`(변환할 때만), `finishing` 단계의 Task 진행률로 알리고, 끝나면 볼륨의 `size_bytes`를 이미지의 실제 크기로
바꾸고 `ready`로 표시해야 한다(SHALL).

#### Scenario: 변환하는 동안

- **GIVEN** 100바이트 VMDK를 qcow2로 바꾸는 중이고 `qemu-img`가 30%를 알렸다
- **WHEN** Task를 읽는다
- **THEN** `status.progress`는 `{"stage": "converting", "done_bytes": 30, "total_bytes": 100}`이다
- **AND** Task가 성공하면 `progress`는 없다

#### Scenario: 가져오는 동안의 볼륨

- **GIVEN** 가져오기 Task가 아직 끝나지 않았다
- **WHEN** 볼륨을 읽는다
- **THEN** `status.phase`는 `pending`이고 `size_bytes`는 0이다
- **AND** 볼륨 지우기는 409 `volume_not_ready`, `POST /tasks/{id}/cancel`은 409 `not_cancellable`이라 끝날 때까지 멈출 수 없다

### Requirement: 끝나지 못한 가져오기는 볼륨과 파일을 남기지 않는다

노드는 올리기가 중간에 끊기거나 `volume-import`·`volume-download` Task가 볼륨을 `ready`로 만들지 못하고 실패하면 만들던 볼륨, 풀의 파일, 받은 파일을
지워 이름을 다시 쓸 수 있게 해야 한다(SHALL).

#### Scenario: 받기가 실패했다

- **WHEN** URL이 404를 돌려준다
- **THEN** Task는 `GET <URL>: HTTP 404 Not Found`로 실패하고 원인 코드는 `download_failed`다
- **AND** `failure.params.url`은 가린 URL이고, 4xx면 `failure.retryable`이 없으며 5xx나 연결 실패면 `true`다
- **AND** 볼륨은 404이고 풀과 업로드 디렉터리에 파일이 없다

#### Scenario: 변환하다 풀이 찼다

- **WHEN** 원본을 변환해 풀에 쓰다가 공간이 바닥난다(변환해 넣을 풀의 공간은 미리 보지 않는다)
- **THEN** Task는 원인 코드 `pool_out_of_space`로 실패하고 `failure.params`에 `pool`과 `node`가 들며, 볼륨과 받은 파일을 지운다

#### Scenario: 한 번 올리기가 끊겼다

- **GIVEN** `POST /volumes/import`가 본문을 받는 중이다
- **WHEN** 클라이언트가 연결을 끊거나 본문이 `Content-Length`보다 짧거나 길다
- **THEN** 볼륨과 받은 파일을 지우고, 답할 수 있으면 400 `invalid_request`다

#### Scenario: Task가 도는 중에 orbivisord가 다시 시작했다

- **GIVEN** 풀이 이 노드에서 응답한다
- **WHEN** `volume-import`나 `volume-download`가 `running`일 때 orbivisord가 다시 시작한다
- **THEN** Task는 `interrupted: orbivisord restarted while the task was running`으로 실패하고 볼륨과 받은 파일을 지운다

#### Scenario: Task를 만들기 전에 orbivisord가 죽었다

- **GIVEN** 이 노드가 만들던 `pending` 볼륨에 끝나지 않은 Task가 없다
- **WHEN** orbivisord가 시작한다
- **THEN** 그 볼륨과 Task 없는 업로드 파일을 지우고, 끝나지 않은 받기 Task의 파일은 둔다
- **AND** 풀이 아직 마운트되지 않았거나 응답하지 않으면 볼륨을 두었다가 60초마다 다시 지운다

#### Scenario: 가져온 뒤 템플릿만 만들지 못했다

- **GIVEN** 템플릿 초안(`template`)이 있는 `volume-download`가 가져오기를 마쳐 볼륨 `kept`가 `ready`다
- **WHEN** 템플릿 VM을 만들지 못하거나 orbivisord가 다시 시작해 Task가 실패한다
- **THEN** 볼륨은 남고 오류는 `; volume "kept" is ready; create the template from it with vm create and template convert`로 끝난다
- **AND** 가져오기 전에 실패하면(체크섬 불일치 등) 초안이 있어도 볼륨을 지운다

### Requirement: URL 받기 요청은 만들기 전에 검사한다

API는 `POST /volumes/download`의 URL이 http·https이고, 확인 방법(`sha256`·`sha512`·`checksum_url`)이 많아야 하나이고 모양이 맞으며, 모든 노드가 필요한
기능을 알릴 때만 볼륨과 Task `volume-download`를 만들어 202로 답해야 한다(SHALL).

#### Scenario: 틀린 요청

- **WHEN** `url`에 `ftp://127.0.0.1/a.iso`를 적거나 `sha256`에 `abc`를 적는다
- **THEN** 400이고 문구는 앞은 `url must be an http or https URL`, 뒤는 `sha256 must be 64 hex digits`다

#### Scenario: 확인 방법을 둘 적었다

- **WHEN** `sha256`과 `checksum_url`을 함께 적는다
- **THEN** 400이고 문구는 `give only one of sha256, sha512 and checksum_url`이다

#### Scenario: 기능을 모르는 노드가 있다

- **GIVEN** `install-media`를 알리지 않는 노드가 있다
- **WHEN** 디스크 이미지 받기를 부른다
- **THEN** 409 `cluster_upgrading`이다
- **AND** `sha512`나 `checksum_url`을 쓰면 모든 노드가 `templates`도 알려야 한다

#### Scenario: 원본 형식을 적지 않았다

- **WHEN** 디스크 받기에서 `source_format`을 뺀다
- **THEN** 202이고 Task의 `source_format`은 `raw`다

#### Scenario: 받을 이름이나 풀이 틀렸다

- **WHEN** 이름 `Bad_Name`이나 예약된 이름 `import`·`download`, 또는 없는 풀 `nowhere`로 받는다
- **THEN** 400 `invalid_request`이고 볼륨은 만들어지지 않는다
- **AND** 이미 쓰인 이름이면 409 `name_taken`이다

### Requirement: URL 받기는 풀을 쓸 수 있는 노드가 한다

API는 받기 Task를 풀을 쓸 수 있는 온라인 노드 중 접속한 노드에 우선 맡기되 RBD·공유 LVM이거나 접속 노드가 부적합하면 id가 가장 작은 후보를 쓰고, 첫 확인 대기 뒤에도 후보가 없으면
409 `pool_unavailable`로 거절해야 한다(SHALL).

#### Scenario: 접속한 노드에 풀이 없다

- **GIVEN** 풀이 접속한 노드에는 없고 다른 온라인 노드에 준비돼 있다
- **WHEN** 받기를 부른다
- **THEN** 202이고 Task의 `spec.node`는 그 다른 노드다(올리기는 같은 때 409 `pool_not_on_node`다)

#### Scenario: Ceph RBD나 공유 LVM 풀

- **WHEN** RBD나 공유 LVM 풀로 받는다
- **THEN** 접속한 노드를 앞세우지 않고 늘 id가 가장 작은 쓸 수 있는 노드가 받는다

### Requirement: 받은 파일을 준 체크섬과 맞춰 본다

노드는 받은 파일의 해시가 요청의 `sha256`·`sha512`나 체크섬 파일에서 찾은 값과 다르면 가져오지 않고 Task를 실패시켜야 한다(SHALL).

#### Scenario: 해시가 다르다

- **WHEN** `sha256`에 틀린 값을 적어 받는다
- **THEN** Task는 `checksum mismatch: expected <준 값>, got <받은 값>`으로 실패하고 원인 코드는 `upload_checksum`이다

#### Scenario: 체크섬 파일

- **WHEN** `checksum_url`에 GNU 꼴 `SHA256SUMS`나 BSD 꼴 `SHA512SUMS`의 URL을 적는다
- **THEN** 이미지 URL의 마지막 경로 조각과 이름이 같은 줄의 해시로 확인하고, 맞으면 볼륨은 `ready`다

#### Scenario: 체크섬 파일에 줄이 없거나 파일이 크다

- **WHEN** 줄이 여럿인 체크섬 파일에 이미지 이름의 줄이 없거나 파일이 1 MiB를 넘는다
- **THEN** 이미지를 받기 전에 `checksum file <URL> has no entry for <이름>`이나 `checksum file <URL> is larger than 1024 KiB`로 실패한다

#### Scenario: 해시 하나뿐인 체크섬 파일

- **WHEN** `checksum_url`의 파일 전체가 16진 64자나 128자 해시 하나다
- **THEN** 이미지 이름을 보지 않고 그 값을 64자면 SHA-256, 128자면 SHA-512로 써서 확인한다

#### Scenario: 확인 방법을 적지 않았다

- **WHEN** `sha256`·`sha512`·`checksum_url`을 모두 빼고 받는다
- **THEN** 해시를 맞춰 보지 않고 가져온다

### Requirement: 허용하지 않으면 사설 주소에서 받지 않는다

노드는 설정 `[download] allow_private`가 꺼져 있으면(기본) URL과 리디렉션에 적힌 IP나 노드가 직접 해석한 주소가 루프백·지정 안 함(`0.0.0.0/8`, `::`)·
사설망·링크 로컬·공유 주소(`100.64.0.0/10`)·시험망(`198.18.0.0/15`)·멀티캐스트·예약(`240.0.0.0/4`) 대역이면 거기서 받지 않아야 한다(SHALL).

#### Scenario: IP나 이름이 루프백이다

- **GIVEN** `allow_private`가 꺼져 있다
- **WHEN** `http://127.0.0.1:<포트>/a.iso`나 `http://localhost:<포트>/a.iso`에서 받는다
- **THEN** Task는 `is loopback, link-local or private`가 든 오류로 실패하고 볼륨을 남기지 않으며, 원인 코드는 없다

#### Scenario: 클라우드 메타데이터와 IPv4를 담은 IPv6

- **WHEN** 받을 주소가 `169.254.169.254`, `100.64.0.0/10`, `198.18.0.0/15`, `::ffff:10.0.0.1`, `64:ff9b::a9fe:a9fe` 가운데 하나다
- **THEN** 막는 주소로 본다
- **AND** 문서용 `2001:db8::1`처럼 위 대역에 들지 않는 주소는 막지 않는다

#### Scenario: 리디렉션

- **GIVEN** 공인 주소의 서버가 사설 IP를 적은 URL로 리디렉션한다
- **WHEN** 그 URL에서 받는다
- **THEN** 리디렉션을 따르지 않고 같은 문구로 실패한다

#### Scenario: 프록시로 받는다

- **GIVEN** 노드의 `HTTPS_PROXY`·`HTTP_PROXY`·`ALL_PROXY`가 받을 URL에 쓰인다
- **WHEN** 사설 주소로 풀리는 이름의 URL에서 받는다
- **THEN** 대상 이름은 프록시가 풀므로 막지 않고, 프록시 자신의 이름은 사설 주소로 풀려도 쓴다
- **AND** URL에 사설 IP를 바로 적었으면 프록시가 있어도 막는다

### Requirement: 받기 URL의 비밀은 가려서 내보낸다

API는 받기 URL과 체크섬 파일 URL의 사용자 정보를 `***@`로, 쿼리 문자열을 `?***`로 가려 응답·감사 로그·오류 문구에 내보내야 한다(SHALL).

#### Scenario: 사용자 정보와 쿼리가 든 URL

- **WHEN** 사용자 정보와 쿼리가 든 `http://…/a.iso` URL로 이름 `installer`인 ISO를 받는다
- **THEN** 202의 답과 `GET /tasks`의 `spec.op.url`은 `http://***@<호스트>/a.iso?***`다
- **AND** 감사 설명은 `volume download installer from http://***@<호스트>/a.iso?*** (sha256 <앞 4자>…)`이고, 저장소의 Task에는 원래 URL이 남는다

### Requirement: URL 받기는 전체 시간 한도 없이 멈춤과 공간만 본다

노드는 받기를 전체 시간으로 끊지 않고, 연결 30초·본문 멈춤 120초를 한도로 하며, 받는 동안 진행률을 Task에 쓰고 업로드 디렉터리에 1 GiB가 남는지 64 MiB를
받을 때마다 다시 봐야 한다(SHALL).

#### Scenario: 받는 동안의 진행률

- **GIVEN** 서버가 `Content-Length`를 알리고 천천히 보낸다
- **WHEN** Task를 읽는다
- **THEN** `status.progress`의 `stage`는 `downloading`이고 `done_bytes`는 받은 양, `total_bytes`는 전체 길이다

#### Scenario: 길이를 알리지 않는 서버

- **WHEN** 응답에 `Content-Length`가 없다
- **THEN** 끝까지 받아 가져오고 볼륨의 `size_bytes`는 받은 이미지의 크기다

#### Scenario: 업로드 디렉터리가 찼다

- **WHEN** 받기 전에 받을 길이 + 1 GiB가 비어 있지 않거나, 받는 중에 다시 볼 때 남은 양(64 MiB보다 적거나 길이를 모르면 64 MiB) + 1 GiB가 비어 있지 않다
- **THEN** Task는 원인 코드 `upload_dir_full`로 실패하고 `failure.params`에 `node`, `dir`과 1 GiB를 뺀 필요한 양 `need_bytes`가 든다
- **AND** 100 MiB 가운데 64 MiB를 받았고 1 GiB + 50 MiB가 비어 있으면 실패하고 `need_bytes`는 67108864다

#### Scenario: 받기의 단계

- **WHEN** `checksum_url`을 적은 디스크 이미지를 받아 변환한다
- **THEN** `status.progress.stage`는 `checksum`, `downloading`, `verifying`, `importing`, `checking`, `converting`, `finishing` 차례로 바뀐다
- **AND** `checksum_url`이 없으면 `checksum`이 없고, 템플릿 초안이 있으면 끝에 `template`이 온다

### Requirement: 업로드는 열기·끝내기·버리기만 감사 로그에 남긴다

API는 `POST /uploads`, `POST /uploads/{id}/complete`, `DELETE /uploads/{id}`를 감사 로그에 남기고 조각 쓰기 `PUT /uploads/{id}`는 남기지 않아야 한다(SHALL).

#### Scenario: 열고 조각 둘을 보내고 버린다

- **WHEN** 업로드를 열어 조각 둘을 보낸 뒤 버린다
- **THEN** 감사 로그에 `POST /uploads`와 `DELETE /uploads/{id}`가 있고 `PUT`으로 시작하는 항목은 없다

#### Scenario: 감사 설명

- **WHEN** 4바이트 업로드 `disk`를 풀 `local`에 열고, `sha256`을 실어 끝낸다
- **THEN** 설명은 열 때 `volume upload disk to pool local (4 bytes)`, 끝낼 때 `volume upload disk to pool local complete (4 bytes, sha256 <값>)`이다
- **AND** 버리면 `volume upload disk discarded`이고, `POST /volumes/import`와 `POST /volumes/import/check`는 설명 없이 남는다

### Requirement: CLI는 같은 API로 가져오고 Task가 끝나기를 기다린다

CLI는 `volume import --file`이면 사전 확인을 지난 뒤에만 파일을 한 번 올리기로 보내고, `volume download`이면 받기를 요청한 뒤, 각각 Task가 끝날 때까지
기다려 실패하면 그 오류로 끝나야 한다(SHALL).

#### Scenario: 파일을 가져온다

- **WHEN** `orbivisorctl volume import root --pool fast --file a.vmdk`를 돌린다
- **THEN** `POST /volumes/import/check`가 거절하면 파일을 보내지 않고, 받으면 `POST /volumes/import`로 보낸 뒤 Task를 많아야 15분 기다린다
- **AND** `--source-format`을 주지 않으면 `vmdk`이고, `--format`을 주지 않으면 풀을 읽어 풀 종류의 기본 형식을 쓴다

#### Scenario: URL에서 받는다

- **WHEN** `orbivisorctl volume download noble --pool local --url https://example.com/noble.img --source-format qcow2`를 돌린다
- **THEN** 많아야 24시간 기다리며 표준 오류에 단계가 바뀔 때와 5%마다 `volume noble: downloading 1.0 GiB / 10.0 GiB` 꼴로 쓴다
- **AND** `--no-wait`이면 Task id만 알리고 끝난다

#### Scenario: 함께 쓸 수 없는 인자와 읽지 못한 풀

- **WHEN** `--sha256`·`--sha512`·`--checksum-url` 가운데 둘을 함께 주거나, `volume import`에 `--file`과 `--pool-file`을 함께 주거나 둘 다 뺀다
- **THEN** 요청을 보내지 않고 인자 오류로 끝난다
- **AND** `--format` 없이 풀 `fast`를 읽지 못하면 `cannot read storage pool "fast" to choose a volume format; pass --format`이 든 오류로 끝나고 파일을 보내지 않는다

### Requirement: 웹은 접속한 노드가 알릴 때만 조각 업로드를 쓴다

웹 화면은 접속한 노드가 기능 `chunked-uploads`를 알리면 조각 업로드로, 아니면 한 번 올리기로 이미지를 올려야 한다(SHALL).

#### Scenario: 기능을 아는 노드

- **GIVEN** 접속한 노드의 `status.features`에 `chunked-uploads`가 있다
- **WHEN** 이미지를 올린다
- **THEN** 업로드를 열어 서버가 권한 크기의 조각을 차례로 보내고, 파일 전체의 SHA-256을 실어 끝낸다
- **AND** 연결 오류나 507이 아닌 5xx면 서버에 받은 데를 물어 잇고, 성공한 조각 없이 이어서 6번째 실패하면 멈춘다(받은 데가 늘었어도 이어서 센다)

#### Scenario: 끝내기의 응답을 잃었다

- **GIVEN** 서버가 끝내기를 받아 Task를 만들었지만 응답이 끊겼다
- **WHEN** 웹이 끝내기를 다시 보내 404를 받는다
- **THEN** 그 이름의 볼륨이 대상인 `volume-import` Task를 찾아 이어서 지켜본다

#### Scenario: 다른 노드만 안다

- **GIVEN** 다른 노드는 `chunked-uploads`를 알리지만 접속한 노드는 알리지 않는다
- **WHEN** 이미지를 올린다
- **THEN** `POST /volumes/import/check` 뒤 `POST /volumes/import`로 한 번에 올린다
- **AND** 본문을 다 보낸 뒤 2분 동안 답이 없으면 알림만 바꾸고 요청은 끊지 않는다

### Requirement: 웹은 지문이 같은 파일로만 업로드를 잇는다

웹 화면은 사용자가 고른 파일의 크기, 이름, 고친 시각, 앞 1 MiB의 SHA-256이 업로드를 열 때 적은 것과 모두 같을 때만 그 업로드를 받은 데부터 이어 올려야
한다(SHALL).

#### Scenario: 탭을 닫았다 와서 같은 파일을 고른다

- **GIVEN** 10바이트 가운데 6바이트를 받은 업로드가 서버에 있다
- **WHEN** 다시 연 화면이 `GET /uploads`로 그 업로드를 "파일을 다시 고르기"로 보이고 사용자가 같은 파일을 고른다
- **THEN** 새 업로드를 열지 않고 `offset=6`부터 보낸다

#### Scenario: 다른 파일을 고른다

- **WHEN** 크기·이름·고친 시각은 같고 앞부분의 내용이 다른 파일을 고르거나, 지문 없이 연 업로드를 이으려 한다
- **THEN** 그 업로드를 잇지 않고 조각을 보내지 않는다

#### Scenario: 대상을 바꿨다

- **GIVEN** 이을 수 있는 업로드 `disk`가 있다
- **WHEN** 같은 파일을 볼륨 이름 `disk-2`로 올린다(풀·내용·형식을 바꿔도 같다)
- **THEN** 앞 업로드를 `DELETE /uploads/{id}`로 버리고 새 업로드를 연다

#### Scenario: 일시정지·취소·로그아웃

- **WHEN** 보내는 중에 일시정지하거나, 취소하거나, 로그아웃한다
- **THEN** 셋 다 보내던 조각을 끊고, 일시정지와 로그아웃은 서버의 업로드를 남기며 취소는 `DELETE /uploads/{id}`로 지운다
- **AND** 취소가 서버의 업로드를 지우지 못하면 항목을 "버리지 못함"으로 남겨 다시 버릴 수 있게 한다

### Requirement: 새 풀의 첫 확인이 남았을 때만 다시 검사한다

API는 가져오기 대상 검사나 다운로드 노드 선택에서 `pool_unavailable`이 나고 검사 직전에 첫 확인을 기다리던 온라인 노드가 있으면 100밀리초마다 다시 검사하되 10초 기한에 도달하면 마지막 검사 결과를 반환해야 한다(SHALL).

#### Scenario: 준비 여부가 검사 직후에 바뀐다

- **GIVEN** 풀에 지정된 온라인 노드 중 위트니스가 아닌 노드가 아직 해당 풀의 상태를 보고하지 않았거나 `ready=false`에 `mount in progress`를 보고했다
- **WHEN** `POST /volumes/download`에서 첫 검사 직후 또는 500밀리초 뒤 풀이 준비된다
- **THEN** 첫 409를 그대로 반환하지 않고 다시 검사하여 202로 작업을 받는다

#### Scenario: 첫 확인이 끝났거나 다른 오류가 났다

- **WHEN** 모든 대상 노드가 첫 확인을 마쳤고 유일한 노드의 오류가 `no such export`이거나, 검사 결과가 `pool_not_on_node`다
- **THEN** 첫 경우는 409 `pool_unavailable`, 둘째는 409 `pool_not_on_node`를 대기 없이 반환한다
- **AND** 사전 확인, 한 번 올리기, 조각 업로드 열기와 끝내기의 대상 풀 검사에도 같은 대기 조건을 쓴다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 사전 확인과 올리기는 같은 확인을 쓴다 | `crates/orbivisor-api/src/volumes.rs::once_pool_checked` `crates/orbivisor-api/src/volumes.rs::check_import_target_on`, `crates/orbivisor-api/src/volumes.rs::check_import_volume` `crates/orbivisor-api/src/containers.rs::check_new_content` `crates/orbivisor-api/src/volumes.rs::download_volume` | `crates/orbivisor-api/tests/import_check.rs::check_rejects_with_the_upload_codes`, `crates/orbivisor-api/tests/uploads.rs::opening_checks_like_the_one_shot_upload` `crates/orbivisor-api/tests/containers.rs::root_volumes_are_only_for_containers` | 시험 |
| 대상 풀의 할당 권한이 있어야 한다 | `crates/orbivisor-api/src/volumes.rs::check_import_target_on`, `crates/orbivisor-api/src/volumes.rs::download_volume`, `crates/orbivisor-api/src/uploads.rs::write_chunk` | `crates/orbivisor-api/tests/import_check.rs::check_rejects_with_the_upload_codes`, `crates/orbivisor-api/tests/uploads.rs::opening_checks_like_the_one_shot_upload` | 시험 |
| 만들 볼륨의 형식은 풀이 담는 형식이다 | `crates/orbivisor-api/src/volumes.rs::new_volume_format`, `crates/orbivisor-api/src/volumes.rs::check_volume_format` | `crates/orbivisor-api/tests/pools.rs::lvm_thin_pools_are_node_local_and_hold_raw_volumes`, `crates/orbivisor-api/tests/pools.rs::zfs_pools_are_node_local_and_hold_raw_volumes`, `crates/orbivisor-api/tests/pools.rs::lvm_shared_pools_are_always_shared_and_hold_qcow2_or_raw_volumes` | 시험 |
| ISO는 디렉터리·NFS·CephFS 풀에 raw로만 둔다 | `crates/orbivisor-api/src/volumes.rs::check_iso`, `crates/orbivisor-api/src/volumes.rs::check_import_target_on` `crates/orbivisor-types/src/storage.rs::pool_holds_isos` `web/src/isos/isos.ts::isoPools` `web/src/storage/pools.ts::holdsFiles` `web/src/storage/create/ImageCard.tsx::ImageCard` | `crates/orbivisor-api/tests/volumes.rs::iso_volumes_follow_the_iso_rules`, `crates/orbivisor-api/tests/downloads.rs::download_requests_are_checked` `crates/orbivisor-types/src/storage.rs::cephfs_is_a_shared_file_pool` | 시험 |
| 받을 자리에 파일과 1 GiB가 남을 때만 받는다 | `crates/orbivisor-api/src/volumes.rs::check_space`, `crates/orbivisor-api/src/uploads.rs::create_upload`, `crates/orbivisor-api/src/uploads.rs::write_chunk` | `crates/orbivisor-api/tests/uploads.rs::open_uploads_reserve_their_space_on_the_pool`, `crates/orbivisor-api/tests/import_check.rs::check_rejects_with_the_upload_codes` | 시험 |
| 한 번 올리기는 길이를 아는 본문을 받아 Task로 가져온다 | `crates/orbivisor-api/src/volumes.rs::import_volume`, `crates/orbivisor-api/src/volumes.rs::content_length` | `crates/orbivisor-api/tests/volumes.rs::imports_uploaded_vmdk`, `crates/orbivisor-api/tests/import_check.rs::upload_without_content_length_is_rejected_before_other_checks` | 시험 |
| 조각 업로드는 먼저 열고 받을 자리를 정한다 | `crates/orbivisor-api/src/uploads.rs::create_upload` | `crates/orbivisor-api/tests/uploads.rs::chunks_go_in_order_resume_and_complete_into_a_converted_volume`, `crates/orbivisor-api/tests/uploads.rs::uploads_keep_the_fingerprint_and_audit_only_open_complete_discard` | 시험 |
| 형식이 같은 원본은 파일 풀에 바로 받는다 | `crates/orbivisor-api/src/uploads.rs::direct_root`, `crates/orbivisor-api/src/uploads.rs::as_is`, `crates/orbivisor-api/src/tasks.rs::import_volume` `crates/orbivisor-driver/src/storage.rs::check_pool_root_with` `crates/orbivisor-driver/src/storage.rs::pool_root` | `crates/orbivisor-api/tests/uploads.rs::raw_uploads_write_straight_into_the_pool`, `crates/orbivisor-api/tests/uploads.rs::qcow2_uploads_write_straight_into_the_pool_and_are_checked` | 시험 |
| 조각은 받은 데에서 이어지는 것만 받는다 | `crates/orbivisor-api/src/uploads.rs::write_chunk` | `crates/orbivisor-api/tests/uploads.rs::chunks_go_in_order_resume_and_complete_into_a_converted_volume` | 시험 |
| 끊긴 조각은 닿은 데까지 남는다 | `crates/orbivisor-api/src/uploads.rs::write_chunk`, `crates/orbivisor-api/src/uploads.rs::received` | `crates/orbivisor-api/tests/uploads.rs::an_interrupted_chunk_keeps_what_arrived` | 시험 |
| 업로드는 연 사람만 다룬다 | `crates/orbivisor-api/src/uploads.rs::own`, `crates/orbivisor-api/src/uploads.rs::list_uploads`, `crates/orbivisor-api/src/uploads.rs::delete_upload` | `crates/orbivisor-api/tests/uploads.rs::opening_checks_like_the_one_shot_upload` | 시험 |
| 한 업로드는 한 번에 한 요청만 쓰고 버리기는 기다리지 않는다 | `crates/orbivisor-api/src/uploads.rs::Busy`, `crates/orbivisor-api/src/uploads.rs::delete_upload` | `crates/orbivisor-api/tests/uploads.rs::discarding_while_a_chunk_arrives_removes_it_after_the_chunk` | 시험 |
| 다 받은 업로드만 끝내고 끝내지 못하면 받은 것을 남긴다 | `crates/orbivisor-api/src/uploads.rs::complete_upload`, `crates/orbivisor-api/src/uploads.rs::hand_over`, `crates/orbivisor-api/src/volumes.rs::UploadGuard` | `crates/orbivisor-api/tests/uploads.rs::chunks_go_in_order_resume_and_complete_into_a_converted_volume`, `crates/orbivisor-api/src/uploads.rs::completing_puts_the_file_back_when_the_task_fails` | 시험 |
| 끝낼 때 준 SHA-256이 다르면 업로드를 버린다 | `crates/orbivisor-api/src/uploads.rs::complete_upload`, `crates/orbivisor-api/src/uploads.rs::hash_file` | `crates/orbivisor-api/tests/uploads.rs::completing_checks_the_sha256` | 시험 |
| 24시간 동안 조각이 오지 않은 업로드는 버린다 | `crates/orbivisor-api/src/uploads.rs::sweep`, `crates/orbivisor-api/src/uploads.rs::start_sweeper`, `crates/orbivisor-api/src/uploads.rs::own`, `crates/orbivisor-api/src/uploads.rs::live_records`, `crates/orbivisor-api/src/tasks.rs::sweep_orphans` | `crates/orbivisor-api/src/uploads.rs::sweep_removes_abandoned_uploads`, `crates/orbivisor-api/src/uploads.rs::sweep_leaves_uploads_on_a_pool_it_cannot_see` | 시험 |
| 받는 저장소가 응답하지 않으면 503으로 답한다 | `crates/orbivisor-api/src/uploads.rs::fs_error`, `crates/orbivisor-api/src/uploads.rs::received`, `crates/orbivisor-api/src/uploads.rs::on_fs` | `crates/orbivisor-api/src/uploads.rs::filesystem_calls_time_out` | 시험 |
| 원본은 다른 파일을 가리키지 않는 이미지 하나여야 한다 | `crates/orbivisor-driver/src/storage.rs::check_image`, `crates/orbivisor-driver/src/storage.rs::check_source_header`, `crates/orbivisor-api/src/tasks.rs::check_iso_source` | `crates/orbivisor-api/tests/volumes.rs::rejects_images_that_refer_to_other_files`, `crates/orbivisor-api/tests/volumes.rs::rejects_iso_uploads_that_are_not_install_media`, `crates/orbivisor-driver/tests/dir_storage.rs::import_source_must_be_a_single_file` | 시험 |
| 가져온 볼륨의 크기는 이미지가 정하고 진행을 단계로 알린다 | `crates/orbivisor-api/src/tasks.rs::import_volume`, `crates/orbivisor-api/src/tasks.rs::mark_ready` | `crates/orbivisor-api/tests/uploads.rs::conversion_progress_shows_on_the_task`, `crates/orbivisor-api/tests/volumes.rs::imports_uploaded_vmdk` | 시험 |
| 끝나지 못한 가져오기는 볼륨과 파일을 남기지 않는다 | `crates/orbivisor-api/src/tasks.rs::cleanup`, `crates/orbivisor-api/src/tasks.rs::sweep_orphans`, `crates/orbivisor-api/src/tasks.rs::retry_orphans`, `crates/orbivisor-api/src/tasks.rs::keeps_downloaded`, `crates/orbivisor-api/src/volumes.rs::undo_upload` | `crates/orbivisor-api/tests/downloads.rs::failed_downloads_leave_nothing_behind`, `crates/orbivisor-api/tests/tasks.rs::orphans_of_a_previous_opld_are_removed`, `crates/orbivisor-api/tests/tasks.rs::orphans_on_an_unmounted_pool_are_removed_later`, `crates/orbivisor-api/tests/downloads.rs::startup_sweep_keeps_files_of_unfinished_downloads`, `crates/orbivisor-api/tests/downloads.rs::a_failed_template_keeps_the_downloaded_volume`, `crates/orbivisor-api/tests/downloads.rs::an_interrupted_download_to_a_template_tells_how_to_finish` | 시험 |
| URL 받기 요청은 만들기 전에 검사한다 | `crates/orbivisor-api/src/volumes.rs::download_volume`, `crates/orbivisor-api/src/volumes.rs::DownloadCheck` | `crates/orbivisor-api/tests/downloads.rs::download_requests_are_checked`, `crates/orbivisor-api/tests/downloads.rs::downloads_an_iso_and_checks_its_sha256`, `crates/orbivisor-api/src/volumes.rs::a_download_is_checked_one_way_at_most` | 시험 |
| URL 받기는 풀을 쓸 수 있는 노드가 한다 | `crates/orbivisor-api/src/volumes.rs::start_download`, `crates/orbivisor-api/src/volumes.rs::pool_node` | — | 코드 |
| 받은 파일을 준 체크섬과 맞춰 본다 | `crates/orbivisor-api/src/tasks/download.rs::download`, `crates/orbivisor-api/src/tasks/download.rs::want_from_file`, `crates/orbivisor-types/src/image_catalog.rs::parse_checksums` | `crates/orbivisor-types/src/image_catalog.rs::alpine_sha512_file_is_a_single_hash`, `crates/orbivisor-api/tests/downloads.rs::checksum_files_and_sha512_check_downloads`, `crates/orbivisor-api/tests/downloads.rs::bad_checksum_files_fail_downloads`, `crates/orbivisor-api/tests/downloads.rs::failed_downloads_leave_nothing_behind` | 시험 |
| 허용하지 않으면 사설 주소에서 받지 않는다 | `crates/orbivisor-api/src/tasks/download.rs::client`, `crates/orbivisor-api/src/tasks/download.rs::public_ip`, `crates/orbivisor-api/src/tasks/download.rs::PublicResolver`, `crates/orbivisor-api/src/tasks/download.rs::proxy_hosts`, `crates/orbivisord/src/config.rs::DownloadSection` | `crates/orbivisor-api/tests/downloads.rs::private_addresses_are_refused_unless_allowed`, `crates/orbivisor-api/src/tasks/download.rs::private_and_local_addresses_are_not_public`, `crates/orbivisor-api/src/tasks/download.rs::the_resolver_drops_private_addresses`, `crates/orbivisord/src/config.rs::download_section` | 시험 |
| 받기 URL의 비밀은 가려서 내보낸다 | `crates/orbivisor-api/src/volumes.rs::public_task`, `crates/orbivisor-api/src/volumes.rs::download_volume` | `crates/orbivisor-api/tests/downloads.rs::downloads_an_iso_and_checks_its_sha256`, `crates/orbivisor-api/src/volumes.rs::redact_url_hides_user_info_only` | 시험 |
| URL 받기는 전체 시간 한도 없이 멈춤과 공간만 본다 | `crates/orbivisor-api/src/tasks/download.rs::fetch`, `crates/orbivisor-api/src/tasks/download.rs::client`, `crates/orbivisor-api/src/tasks/download.rs::space_to_check`, `crates/orbivisor-api/src/tasks/download.rs::download`, `crates/orbivisor-api/src/tasks.rs::execute` | `crates/orbivisor-api/tests/downloads.rs::shows_download_progress_and_takes_bodies_without_a_length`, `crates/orbivisor-api/src/tasks/download.rs::space_is_checked_every_64_mib` | 시험 |
| 업로드는 열기·끝내기·버리기만 감사 로그에 남긴다 | `crates/orbivisor-api/src/audit.rs::layer`, `crates/orbivisor-api/src/audit.rs::QUIET_CHUNK`, `crates/orbivisor-api/src/uploads.rs::complete_upload` | `crates/orbivisor-api/tests/uploads.rs::uploads_keep_the_fingerprint_and_audit_only_open_complete_discard` | 시험 |
| CLI는 같은 API로 가져오고 Task가 끝나기를 기다린다 | `crates/orbivisorctl/src/cli.rs::upload_volume`, `crates/orbivisorctl/src/cli.rs::volume_format`, `crates/orbivisorctl/src/media.rs::watch_download`, `crates/orbivisorctl/src/client.rs::wait_task` | `crates/orbivisord/tests/e2e.rs::cli_creates_vm_opens_console_and_survives_kill_9`, `crates/orbivisord/tests/templates.rs::image_catalog_downloads_a_template`, `crates/orbivisorctl/src/media.rs::download_progress_lines`, `crates/orbivisorctl/src/cli.rs::volume_format_explains_an_unreadable_pool` | 시험 |
| 웹은 접속한 노드가 알릴 때만 조각 업로드를 쓴다 | `web/src/storage/chunked.ts::chunkedSupported`, `web/src/storage/chunked.ts::pump`, `web/src/storage/chunked.ts::findImportTask`, `web/src/storage/upload.ts::startUpload` | `web/src/storage/chunked.test.ts`, `web/src/storage/upload.test.tsx` | 시험 |
| 웹은 지문이 같은 파일로만 업로드를 잇는다 | `web/src/storage/chunked.ts::sameFile`, `web/src/storage/chunked.ts::sameTarget`, `web/src/storage/chunked.ts::startChunked`, `web/src/storage/chunked.ts::resumeChunked`, `web/src/storage/chunked.ts::cancelChunked` | `web/src/storage/chunked.test.ts` | 시험 |
| 새 풀의 첫 확인이 남았을 때만 다시 검사한다 | `crates/orbivisor-api/src/volumes.rs::once_pool_checked` `crates/orbivisor-api/src/volumes.rs::wait_checked` `crates/orbivisor-api/src/volumes.rs::check_pending` `crates/orbivisor-api/src/volumes.rs::check_import` `crates/orbivisor-api/src/volumes.rs::start_download` `crates/orbivisor-api/src/uploads.rs::create_upload` `crates/orbivisor-api/src/uploads.rs::complete_upload` `crates/orbivisor-types/src/storage.rs::pool_check_pending` | `crates/orbivisor-api/tests/pools.rs::volumes_wait_for_the_first_check_of_a_new_pool` `crates/orbivisor-api/src/volumes.rs::a_pool_that_becomes_ready_right_after_the_check_is_checked_again` | 시험 |

## 확인 메모

- **계보**:
  - 계획 194 1부에서 CephFS를 ISO 대상과 같은 형식의 조각을 직접 받는 풀에 포함했다.
  - 계획 5가 본문을 스트리밍하는 `POST /volumes/import`와 Task `volume-import`를 만들었다.
  - 계획 57(설계 `docs/superpowers/specs/2026-11-17-install-media-cloud-init-design.md`)이 `content=iso`와 `POST /volumes/download`, Task
    `volume-download`를 더했다. 계획 58이 SHA-512와 체크섬 파일을 더했다.
  - 계획 77-8(설계 `docs/superpowers/specs/2026-11-27-ux-overhaul-design.md`)이 `/uploads`와 기능 `chunked-uploads`를 더하고 한 번 올리기는 남겼다.
    qcow2를 풀에 바로 받는 것은 그 뒤 2차 고도화에서 더해졌다(코드 주석).
  - 계획 97이 `volume import --pool-file`을 더했다.
- **실기 확인**: 계획 77은 조각 업로드의 이어 올리기, 자리 어긋남, 틀린 해시, 버리기, 브라우저의 멈춤·이어 올리기를 실험실에서 확인했다고 적었다.
  "실기 미확인"이라고 밝힌 동작은 찾지 못했다.
  - 계획 175·176의 루트 종류와 커밋 `bff4fd58`·`af573f7f`의 첫 풀 확인 대기 조건을 대조했다.
- **문서와 코드의 차이**:
  - `docs/guide/vms.md`의 ISO 이미지 절은 디렉터리·NFS에만 둔다고 하고 이미지 업로드 절도 두 종류만 열거한다. `check_iso`와 `direct_root`는 CephFS도 파일 풀로 처리한다.
  - `docs/guide/vms.md` 설치 매체와 cloud-init "넣지 않은 것" — 이어 받기 업로드가 없다 — 조각 업로드가 이어 받는다(같은 안내서의 뒤 절은 맞다).
  - 같은 절 — 받기는 "볼륨 쓰기 권한(operator 이상)"이 있어야 한다 — 코드는 역할 이름이 아니라 대상 풀의 `storage.allocate`를 본다.
  - `docs/guide/vms.md` 이미지 라이브러리 — URL 받기 경로를 `POST /volumes/-download`로 적었다 — 코드는 `POST /volumes/download`다.
  - `docs/guide/vms.md` 이미지 업로드 — 웹이 보내기 전에 `/volumes/import/check`를 부른다 — 조각 업로드를 쓰는 웹은 부르지 않고 `POST /uploads`가 같은 확인을 한다.
  - 설계(2026-11-17) — 받기의 단계는 `downloading`·`verifying`·`importing`이다 — 코드는 `checksum`(체크섬 파일을 쓸 때)이 앞에 있고, `importing` 바로 뒤에
    가져오기의 `checking`·`converting`·`finishing`이 이어진다.
  - 설계(2026-11-17) — orbivisord 설정에 새 절은 없다 — `[download] allow_private`가 있다.
  - `POST /uploads`의 `format` 설명(`crates/orbivisor-api/src/uploads.rs::UploadRequest`) — lvm-thin·zfs만 raw이고 그 밖은 qcow2다 — RBD도 raw이고 공유 LVM은
    모든 노드의 기능에 달렸다.
  - `Upload.direct`의 설명(같은 파일) — raw·ISO만 풀에 바로 쓴다 — qcow2를 qcow2로 두는 것도 바로 쓴다.
  - `docs/guide/storage.md`의 풀 종류와 볼륨 형식 — `/volumes/import`에서 `format`을 빼면 LVM-thin은 raw, 그 밖은 qcow2다 — ZFS·RBD도 raw이고 공유 LVM은 모든
    노드가 `lvm-shared-qcow2`를 알릴 때만 qcow2다(`crates/orbivisor-api/src/volumes.rs::pool_default`).
  - CLI 도움말 `volume import --format`·`volume download --format` — 공유 LVM은 raw다 — 모든 노드가 `lvm-shared-qcow2`를 알리면 qcow2다
    (`crates/orbivisorctl/src/cli.rs::pool_volume_format`).
  - 설계(2026-11-27) 업로드(77-8) — qcow2는 임시로 받은 뒤 변환한다 — qcow2를 qcow2 볼륨으로 파일 풀에 두면 풀에 바로 받고 변환하지 않는다
    (`crates/orbivisor-api/src/uploads.rs::as_is`).
  - Task `volume-import`의 설명(`crates/orbivisor-types/src/task.rs::TaskOp`) — `source`를 변환하고 끝나면 지운다 — 풀에 바로 받은 업로드는 `source`가 곧 볼륨
    파일이라 변환하지도 지우지도 않는다(`crates/orbivisor-api/src/tasks.rs::import_volume`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - CephFS는 `pool_holds_isos`가 참인 것과 블록 풀 거절 문구까지 시험한다. CephFS를 웹에서 고르고 ISO 형식을 생략하거나 조각을 풀에 직접 받는 흐름은 코드로 확인했다.
  - 사전 확인과 올리기는 같은 확인을 쓴다: 예약된 이름은 `import`만 시험하고 `download`는 코드로 확인했다.
  - 대상 풀의 할당 권한이 있어야 한다: "업로드를 연 뒤 권한을 거뒀다", URL 받기의 권한.
  - 받을 자리에 파일과 1 GiB가 남을 때만 받는다: "올리는 동안 공간이 줄었다". 예약 시험은 빈 공간이 4 GiB보다 적으면 건너뛴다.
  - 조각 업로드는 먼저 열고 받을 자리를 정한다: `chunk_size`의 값(시험은 1 MiB 이상인지만 본다), `expires_at`, `file_name`의 길이.
  - 조각은 받은 데에서 이어지는 것만 받는다: "너무 큰 조각", "조각의 길이가 없거나 맞지 않는다"(끊긴 조각이 남는 것은 다른 요구사항의 시험이 있다).
  - 끊긴 조각은 닿은 데까지 남는다: "노드를 다시 켰다".
  - 업로드는 연 사람만 다룬다: "다른 노드에 접속했다", 남의 업로드의 끝내기·버리기.
  - 한 업로드는 한 번에 한 요청만 쓰고 버리기는 기다리지 않는다: "두 요청이 겹쳤다"(시험은 이 코드가 오면 다시 보낼 뿐 단언하지 않는다), "끝내는 중에 버린다".
  - 다 받은 업로드만 끝내고 끝내지 못하면 받은 것을 남긴다: "그새 이름이 쓰였다". "Task를 만들지 못했다"는 파일을 되돌리는 것만 시험이 있다.
  - 24시간 동안 조각이 오지 않은 업로드는 버린다: 24시간과 10분마다라는 값, "정리가 돌기 전에 시간이 지난 업로드를 부른다".
  - 받는 저장소가 응답하지 않으면 503으로 답한다: "마운트가 풀렸다". 시험은 시간 초과가 503이 되는 것만 보고 30초는 상수로 확인했다.
  - 원본은 다른 파일을 가리키지 않는 이미지 하나여야 한다: VMDK·qcow2가 `image_unsupported`로 끝나는 것(시험은 오류 문구를 본다), 암호화된 이미지,
    "원본 형식을 잘못 적었다"(`qemu-img`를 돌려 보지 않았다).
  - 가져온 볼륨의 크기는 이미지가 정하고 진행을 단계로 알린다: "가져오는 동안의 볼륨"(취소 거절 포함), `checking`·`finishing` 단계.
  - 끝나지 못한 가져오기는 볼륨과 파일을 남기지 않는다: "한 번 올리기가 끊겼다", "Task가 도는 중에 orbivisord가 다시 시작했다"의 볼륨과 파일 지우기,
    "변환하다 풀이 찼다"(볼륨 만들기의 같은 코드만 시험이 있다), 5xx·연결 실패의 `retryable`.
  - URL 받기 요청은 만들기 전에 검사한다: `templates` 기능 검사, 틀린·예약된 이름.
  - 받은 파일을 준 체크섬과 맞춰 본다: 64자 해시 하나뿐인 파일(시험은 128자를 본다).
  - 허용하지 않으면 사설 주소에서 받지 않는다: "리디렉션", "프록시로 받는다"(프록시 이름을 사설 주소로 푸는 것만 시험이 있다), 원인 코드가 없는 것.
  - URL 받기는 전체 시간 한도 없이 멈춤과 공간만 본다: 연결 30초·멈춤 120초와 전체 한도가 없는 것(상수와 `execute`로 확인), "업로드 디렉터리가 찼다"의 Task
    실패(시험은 다시 볼 때와 양의 셈만 본다), "받기의 단계"의 차례.
  - 업로드는 열기·끝내기·버리기만 감사 로그에 남긴다: "감사 설명".
  - CLI는 같은 API로 가져오고 Task가 끝나기를 기다린다: 사전 확인이 거절하면 파일을 보내지 않는 것, 15분·24시간, `--no-wait`, 인자 배타.
  - 웹은 접속한 노드가 알릴 때만 조각 업로드를 쓴다: "다른 노드만 안다"의 한 번 올리기로 가는 갈래(시험은 판정 함수를 본다), 6번째 실패에서 멈추는 것.
  - 웹은 지문이 같은 파일로만 업로드를 잇는다: 풀·내용·형식만 바꾼 경우(시험은 이름을 바꾼다), 로그아웃 뒤 서버의 업로드가 남는 것.
  - 첫 확인의 100밀리초 간격·10초 기한, 업로드 사전 확인·열기·끝내기에 같은 대기를 적용하는 것, `guest-rootfs` 가져오기 거절은 코드로 확인했다.
- **다루지 않는 것**:
  - `volume import --pool-file`, `POST /volumes/import/pool-file`, 가져오기 폴더 — `pool-import-folder`
  - `iso upload`·`iso download`·CD-ROM·cloud-init — `install-media`
  - 이미지 표시(`POST /uploads`·`POST /volumes/import`·`POST /volumes/download`의 `image` 칸이 디스크 볼륨에 붙이는 레이블 `orbivisor.io/role=image`. ISO면
    무시하고 사전 확인에는 이 칸이 없다)와 카탈로그 받기, 받은 뒤 템플릿 만들기(`template` 초안) — `image-library`
  - 볼륨 지우기와 준비되지 않은 볼륨의 규칙 — `volumes`, OVA·ESXi 가져오기 — `vm-import`
  - 공유 LVM의 qcow2 — `shared-lvm`, Task의 줄·시간 제한·조회의 공통 규칙 — `tasks`, 감사 기록의 공통 규칙 — `audit-recording`
  - 컨테이너 생성·격리 기준은 `containers`에 둔다.
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: URL 받기에서 Task를 만들지 못하면 `pending` 볼륨이 남는다. 지금 동작 — 볼륨을 만든 뒤 Task 쓰기가 실패하면(과반수 상실 등) 오류만 돌려주고
    볼륨을 지우지 않는다. 그 이름은 409 `name_taken`이고 지우기는 409 `volume_not_ready`라, 볼륨의 노드에서 orbivisord가 다시 시작할 때까지 남는다.
    의심하는 까닭 — 한 번 올리기와 조각 업로드의 끝내기는 같은 실패에서 볼륨을 지운다. 앵커 — `crates/orbivisor-api/src/volumes.rs::start_download`,
    `crates/orbivisor-api/src/volumes.rs::UploadGuard`, `crates/orbivisor-api/src/tasks.rs::sweep_orphans`.
  - 결함 의심: 변환이 10분을 넘는 `volume-import`는 실패한다. 지금 동작 — 이 Task에는 실행기의 기본 한도(10분)가 걸려, 넘으면 `timed out after 600s`로 실패하고
    올린 파일까지 지워 처음부터 다시 올려야 한다. 의심하는 까닭 — 같은 변환을 하는 `volume-download`(한도 없음)와 디스크 크기만큼 복사하는 다른 Task는 한도를 두지 않고,
    `execute`의 주석은 디스크 크기만큼 걸리는 일에 한도를 두지 않는다고 한다. 바로 받은 qcow2의 `qemu-img check`는 30분까지 기다리게 되어 있지만 10분에 먼저 걸린다. CLI가 이 Task를 15분만 기다리는 것은 한도가 있다는 전제와 맞으므로 의도일 수도 있다.
    앵커 — `crates/orbivisor-api/src/tasks.rs::execute`, `crates/orbivisorctl/src/client.rs::wait_task`.
  - 결함 의심: 실패한 가져오기의 볼륨 지우기를 한 번만 시도한다. 지금 동작 — orbivisord가 다시 시작해 `running`이던 Task를 실패시킬 때 풀이 아직 마운트되지
    않았거나 응답하지 않으면 경고만 남기고, `pending` 볼륨이 다음에 켜질 때까지 남아 이름을 쓸 수 없고 지울 수도 없다. 의심하는 까닭 — 같은 때 Task 없는
    `pending` 볼륨은 `retry_orphans`가 60초마다 다시 지운다. 앵커 — `crates/orbivisor-api/src/tasks.rs::cleanup`,
    `crates/orbivisor-api/src/tasks.rs::sweep_orphans`, `crates/orbivisor-api/src/tasks.rs::retry_orphans`.
  - 결함 의심: 쓰는 중인 남의 업로드에 404가 아니라 409를 준다. 지금 동작 — 조각 쓰기와 끝내기는 주인을 보기 전에 `Busy::take`를 불러, 주인이 조각을 보내는
    동안 남이 그 id로 부르면 409 `upload_busy`다(`GET`·`DELETE`는 늘 404). 의심하는 까닭 — 파일 머리 주석은 남의 업로드를 404라고 하고 `delete_upload`는 주인을
    먼저 본다. id가 UUID라 영향은 작다. 앵커 — `crates/orbivisor-api/src/uploads.rs::put_upload_chunk`, `crates/orbivisor-api/src/uploads.rs::complete_upload`.
  - 결함 의심: 웹에서 이름은 두고 풀·형식만 바꿔 다시 올리면 409 `name_taken`이 날 수 있다. 지금 동작 — 앞 업로드의 `DELETE`를 기다리지 않고 `POST /uploads`를
    보내, 서버가 앞 기록을 지우기 전이면 같은 이름이라 거절된다. 의심하는 까닭 — 안내서는 이름·풀·형식을 바꾸면 앞 업로드를 버리고 새로 연다고 한다. 앵커 —
    `web/src/storage/chunked.ts::startChunked`, `web/src/storage/chunked.ts::cancelChunked`, `crates/orbivisor-api/src/uploads.rs::create_upload`.
  - 결함 의심: 리디렉션 한도가 설정에 따라 다르다. 지금 동작 — `allow_private`가 꺼져 있으면(기본) 9번까지 따르고 10번째에서 `too many redirects`로 실패하고, 켜면
    `reqwest` 0.13.5의 기본 정책이라 10번까지 따른다. 의심하는 까닭 — 앞의 정책은 처음 URL까지 세어 10과 견주므로 하나 적고, 다르게 둔다는 근거가 없다. 앵커 —
    `crates/orbivisor-api/src/tasks/download.rs::client`.
  - 의문: 이미지 크기를 읽거나 쓰지 못해도 가져오기는 성공하고 볼륨의 `size_bytes`가 0으로 남는다. 주석은 크기 기록이 실패해도 넘어간다고 밝히지만, 크기가 0에서
    시작하는 가져오기까지 생각한 것인지는 알 수 없다(`crates/orbivisor-api/src/tasks.rs::mark_ready`).
  - 한 번 올리기는 공간을 처음에 한 번만 보고 열린 조각 업로드의 예약을 더하지 않는다. 받다가 공간이 바닥나면 507이 아니라 500이다
    (`crates/orbivisor-api/src/volumes.rs::receive`). 의도인지 정하지 못했다.
  - 계획 77은 공유 NFS에서 노드를 건너는 공간 예약과 끝낼 때 전체를 다시 해시하는 시간 제한을 남은 것으로 적었다. 코드에서도 예약은 노드마다 따로이고
    `crates/orbivisor-api/src/uploads.rs::hash_file`에는 시간 제한이 없다.
  - 10분마다 도는 정리는 orbivisord가 켜진 뒤 처음 `POST /uploads`를 받을 때 시작한다. 다시 켠 뒤 아무도 업로드를 열지 않으면 시간이 지난 업로드의 파일은 누가
    그 업로드를 읽거나 다음에 켜질 때까지 남는다(`crates/orbivisor-api/src/uploads.rs::start_sweeper`).
  - 접속한 노드가 `chunked-uploads`를 알리지 않아도 서버가 `/uploads`를 막는 검사는 찾지 못했다. 이 기능 이름은 웹의 갈래에만 쓰인다.
