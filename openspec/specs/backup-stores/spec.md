# backup-stores

> 기준 main `419a61f6` (2026-12-30) · 도메인 protection · 계보 계획 68, 78, 79, 194 · 안내서 `docs/guide/backup.md#저장소-만들기`

## Purpose

백업 저장소는 VM 백업을 4 MiB 청크로 나눠 한 번만 두는 자리로, 백업 풀 안 디렉터리나 S3 호환 버킷의 한 접두사에 있다. 이 스펙은
스토리지 관리자가 저장소를 만들고 고치고 지우는 일, 저장소의 암호화 키와 복구 키를 다루는 규칙, 청크·암호화의 틀, S3 연결과 노드마다의
닿음 보고를 적는다.

## Requirements

### Requirement: 저장소의 자리는 백업 풀 하나나 S3 대상 하나다

API는 `POST /backup-stores`의 `spec.backend`를 `{"pool": <이름>}`이나 `{"s3": {…}}` 하나로만 받고, 해석한 본문의 풀이 `backups`를 켠 기존 스토리지 풀이 아니거나
S3 대상의 꼴이 틀리면 400 `invalid_backup_store`로 거절해야 한다(SHALL).

#### Scenario: 해석할 수 없는 백엔드

- **WHEN** 모르는 백엔드 종류를 적거나, `pool`과 `s3`를 함께 주거나, S3 대상의 필수 칸(`endpoint`·`bucket`·`access_key_id`·`secret_access_key`)을 빼거나, 모르는 칸을 적는다
- **THEN** 저마다 400 `invalid_request`다

#### Scenario: 끝점이 http(s)가 아니다

- **WHEN** `backend.s3.endpoint`를 `ftp://x`로 적어 만든다
- **THEN** 400 `invalid_backup_store`다

#### Scenario: S3 대상의 꼴

- **WHEN** 끝점에 경로·질의·사용자 정보가 있거나, 버킷이 3~63자의 소문자·숫자·`.`·`-`가 아니거나, 접두사가 `/`로 시작하거나 빈 조각·`.`·`..`이 있거나 512바이트를 넘거나, `ca_pem`이 64 KiB를 넘는다
- **THEN** 저마다 400 `invalid_backup_store`다
- **AND** 리전이 1~32자의 소문자·숫자·`-`가 아니거나, 접근 키 id가 1~128자, 비밀 키가 1~256자의 공백 없는 ASCII가 아니거나, `ca_pem`에 PEM 인증서 머리가 없어도 같다

#### Scenario: 리전과 주소

- **GIVEN** 버킷은 `bk`이고 끝점은 `https://s3.example.com`이다
- **WHEN** `region`과 `path_style`을 주지 않는다
- **THEN** 리전은 `us-east-1`이고 `https://bk.s3.example.com/…`으로 요청한다
- **AND** `path_style`이 참이면 `https://s3.example.com/bk/…`으로 요청한다

#### Scenario: http 끝점

- **WHEN** 끝점이 `http://minio:9000`이고 `insecure_http`가 없다
- **THEN** 400 `invalid_backup_store`이고, `insecure_http: true`를 함께 주면 받는다

#### Scenario: CephFS 풀 안에 저장소를 둔다

- **GIVEN** `backups`를 켠 CephFS 풀 `files`가 이 노드에서 준비됐고 마운트돼 있다
- **WHEN** `backend.pool`을 `files`로 정한 새 저장소를 연다
- **THEN** 마운트한 풀 아래 `store/<저장소 id>` 디렉터리를 쓴다
- **AND** 이 풀의 `backups`가 꺼져 있으면 저장소 만들기부터 400 `invalid_backup_store`로 거절한다

#### Scenario: 백업을 담지 않는 풀

- **WHEN** 없는 풀이나 `backups`가 꺼진 풀을 `backend.pool`에 적는다
- **THEN** 400 `invalid_backup_store`다

### Requirement: 일정과 한도는 기본값을 갖고 범위를 벗어나면 거절한다

API는 저장소의 `gc`를 주지 않으면 매일 05:00(UTC), `max_streams`를 주지 않으면 8, 예약 검증을 주지 않으면 없음으로 두고, 해석한 본문의 `max_streams`가 1~64를,
`verify.reverify_days`나 `immutability.days`가 1~3650을 벗어나면 400 `invalid_backup_store`로 거절해야 한다(SHALL).

#### Scenario: 자리만 적은 저장소

- **WHEN** `{"backend": {"pool": "bk"}}`만 준다
- **THEN** `gc`는 `{"at": "05:00", "days": []}`, `max_streams`는 8이고 `verify`와 `immutability`는 없다

#### Scenario: 예약 검증의 기본값

- **WHEN** `verify`에 `schedule`만 준다
- **THEN** `reverify_days`는 30, `mode`는 `full`이고 새 백업을 곧바로 검증하지 않는다

#### Scenario: 범위 밖

- **WHEN** `max_streams`가 0이나 65이거나, `reverify_days`가 0이거나, `immutability.days`가 3651이다
- **THEN** 400 `invalid_backup_store`다

#### Scenario: 칸의 타입을 벗어난 수

- **WHEN** `max_streams`가 256이거나 음수다
- **THEN** 본문을 해석하지 못해 400 `invalid_request`다

### Requirement: 모든 노드가 저장소 기능을 알릴 때만 만들고 바꾼다

API는 기능 `backup-store`를 알리지 않은 노드가 하나라도 있으면 저장소의 만들기·바꾸기·연결 확인·키 내보내기·escrow 쓰기를 본문 내용의 검증보다 먼저
409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 남은 클러스터

- **GIVEN** `backup-store`를 알리지 않은 노드가 있고 풀 `bk`는 없다
- **WHEN** `{"name": "x", "spec": {"backend": {"pool": "bk"}}}`로 만든다
- **THEN** 400이 아니라 409 `cluster_upgrading`이다

#### Scenario: 보기와 지우기

- **GIVEN** 같은 클러스터다
- **WHEN** 저장소를 읽거나 지운다
- **THEN** 이 까닭으로는 거절하지 않는다

### Requirement: 한 자리와 한 저장소에는 리소스가 하나다

클러스터는 같은 풀이나 같은 S3 자리(끝점 호스트와 포트·버킷·접두사)를 쓰는 저장소가 있으면 409 `store_target_in_use`로 만들기를 거절하고, `store.json`의 id가 같은 다른 저장소
리소스가 있으면 미리 보기나 `spec.store_id`로 그 id를 안 때는 409 `store_duplicate`로, 아니면 초기화 Task의 실패로 막아야 한다(SHALL).

#### Scenario: 같은 버킷과 접두사

- **GIVEN** 저장소 `s3`가 버킷 `bkt`의 `prod`를 쓴다
- **WHEN** 같은 끝점·버킷·접두사로 `s3b`를 만든다
- **THEN** 409 `store_target_in_use`다

#### Scenario: 같은 자리의 다른 표기

- **WHEN** 호스트의 대소문자, 기본 포트 `:443`, 접두사 끝의 `/`만 다르게 적는다
- **THEN** 같은 자리로 본다

#### Scenario: 별칭 주소

- **GIVEN** 저장소 `st`의 끝점은 IP 주소다
- **WHEN** 같은 서버를 호스트 이름으로 적어 읽기 전용으로 붙인다
- **THEN** 409 `store_duplicate`다

#### Scenario: 미리 알지 못한 별칭

- **GIVEN** 요청을 받은 노드가 그 별칭 주소의 저장소를 30초 안에 읽지 못한다
- **WHEN** 같은 저장소를 별칭으로 붙인다
- **THEN** 만들기는 201이고, 저장소를 읽은 초기화 Task가 `store_duplicate: …` 글로 실패해 새 저장소는 `failed`다

### Requirement: 만들기는 초기화 Task를 돌려준다

API는 저장소를 만들면 201로 비밀을 뺀 저장소(`store`), 새 키를 만들었을 때만 `recovery_key`, Task `backup-store-init`(`task`)을 답하고, 저장소를 쓸 수 있는
온라인 노드가 없으면 만든 리소스를 지우고 409 `no_node`로 거절해야 한다(SHALL).

#### Scenario: 받은 저장소

- **WHEN** 만들기가 201로 끝난다
- **THEN** 저장소의 `status.phase`는 `initializing`이고, Task가 `succeeded`로 끝나면 `ready`다

#### Scenario: 감사 설명

- **WHEN** 암호화한 저장소 `st`를 풀 `bk`에 만든다
- **THEN** 감사 설명은 `backup-store create st (pool bk, encrypted <지문>)`이고, 읽기 전용이면 `, read-only`가 붙는다

#### Scenario: 쓸 수 있는 노드가 없다

- **WHEN** 그 풀이 준비된 온라인 노드가 하나도 없다
- **THEN** 409 `no_node`이고 저장소 리소스는 남지 않는다

#### Scenario: 이미 있는 이름

- **WHEN** 다른 자리의 저장소를 이미 있는 저장소의 이름으로 만든다
- **THEN** 409 `name_taken`이다

### Requirement: 초기화는 저장소를 열고 결과를 상태에 적는다

노드는 Task `backup-store-init`에서 쓰기 저장소면 `store.json`과 주인 표식 `owner.json`을 쓰고 읽기 전용이면 있는 `store.json`을 키로 연 뒤 저장소를
`ready`로 바꾸며, 실패하면 `failed`와 까닭(`status.error`)을 적어야 한다(SHALL).

#### Scenario: 백업 풀 안의 새 저장소

- **GIVEN** 공유가 아닌 디렉터리 풀 `bk`의 저장소다
- **WHEN** 초기화가 끝난다
- **THEN** `status.phase`는 `ready`, `store_id`는 리소스 id, `node`는 초기화한 노드, `owner.cluster`는 이 클러스터의 이름이고 `next_gc`가 있다
- **AND** 저장소 디렉터리는 `{풀 루트}/store/{저장소 id}/`다

#### Scenario: 자리에 다른 저장소가 있다

- **GIVEN** S3 자리에 id가 다른 `store.json`이 있다
- **WHEN** 쓰기 저장소로 초기화한다
- **THEN** 있는 `store.json`을 덮어쓰지 않고 `the location already holds another backup store`로 실패한다

#### Scenario: 다시 돌린다

- **WHEN** 같은 id로 만들다 만 자리를 다시 초기화한다
- **THEN** 있는 `store.json`으로 이어서 연다

#### Scenario: 모르는 형식

- **GIVEN** 자리에 `version`이 2인 `store.json`이 있다
- **WHEN** 초기화한다
- **THEN** 열지 않고 `store.json: unsupported store version 2`로 실패한다
- **AND** 형식 이름·청크 크기·압축이 이 판이 아는 것과 달라도 열지 않는다

#### Scenario: 실패한 초기화

- **WHEN** 끝점의 인증서를 믿을 수 없어 실패한다
- **THEN** 저장소는 `failed`이고 `status.error`에 까닭이 남는다

### Requirement: 만들기는 닿는 저장소의 키와 주인을 먼저 본다

API는 요청을 받은 노드가 저장소에 닿으면 만들기 전에 `store.json`과 `owner.json`을 읽어 키가 없거나 다르거나 다른 클러스터가 주인인 쓰기 저장소면 거절하고,
30초 안에 읽지 못하거나 읽다가 오류가 나면 이 확인을 초기화 Task에 맡겨야 한다(SHALL).

#### Scenario: 암호화 저장소에 키가 없다

- **GIVEN** 자리에 암호화 저장소가 있다
- **WHEN** 암호화 없이 읽기 전용으로 붙인다
- **THEN** 400 `store_key_required`다

#### Scenario: 다른 키

- **WHEN** 다른 저장소의 복구 키로 붙인다
- **THEN** 400 `store_key_mismatch`다

#### Scenario: 다른 클러스터의 저장소

- **GIVEN** `owner.json`의 CA 지문이 이 클러스터와 다르다
- **WHEN** 쓰기 저장소로 만든다
- **THEN** 409 `store_owned_elsewhere`다

#### Scenario: 붙일 저장소가 없다

- **WHEN** 빈 자리를 읽기 전용으로 붙인다
- **THEN** 400 `invalid_backup_store`다

#### Scenario: 읽다가 오류가 났다

- **WHEN** 비밀 키가 틀려 미리 읽기가 403을 받는다
- **THEN** 만들기는 201이고, 초기화가 `the backup store denied access`로 실패해 저장소는 `failed`다

### Requirement: 암호화 키는 만들 때 한 가지 길로만 정한다

API는 만들기의 `encryption`에서 `generate`, `recovery_key`, `escrow_passphrase` 가운데 하나만 받아 저장소의 키를 정하고, 하나도 없으면 평문 저장소로 만들며, 둘 이상이거나 읽기
전용에 `generate`를 주면 400 `invalid_backup_store`로 거절해야 한다(SHALL).

#### Scenario: 새 키

- **WHEN** `{"generate": true}`로 만든다
- **THEN** 무작위 32바이트 주 키를 만들고 답의 `spec.encryption`에는 지문(16바이트, `ab:cd:…`)만 있다

#### Scenario: 읽기 전용에 새 키

- **WHEN** `read_only: true`와 `{"generate": true}`를 함께 준다
- **THEN** 400 `invalid_backup_store`다

#### Scenario: escrow로 연다

- **GIVEN** 저장소 안에 escrow가 있다
- **WHEN** 맞는 암호 문구를 `escrow_passphrase`로 준다
- **THEN** 저장소의 지문이 원래 저장소와 같고 답에 `recovery_key`는 없다
- **AND** 틀린 암호 문구면 400 `store_key_mismatch`, escrow가 없으면 400 `store_key_required`다
- **AND** 요청을 받은 노드가 저장소를 쓸 수 없으면 409 `store_not_on_node`, 30초 안에 닿지 못하면 503 `store_unavailable`이다

#### Scenario: 오타가 난 복구 키

- **WHEN** 한 글자가 틀린 복구 키를 준다
- **THEN** 체크섬이 맞지 않아 400 `invalid_request`다(대소문자·공백·`-`는 가리지 않는다)

### Requirement: 복구 키는 만들 때와 내보내기에서만 답한다

API는 복구 키를 새 키를 만든 만들기의 답과 `POST /backup-stores/{key}/key/export`의 답에만 싣고, 내보내기를 감사 설명 `backup-store key export <이름>`으로 남겨야 한다(SHALL).

#### Scenario: 다시 보기

- **GIVEN** 새 키로 저장소 `s3`를 만들며 복구 키 `<복구 키>`를 받았다
- **WHEN** 루트 `cluster.admin`을 가진 사용자가 `POST /backup-stores/s3/key/export`를 부른다
- **THEN** 200이고 `recovery_key`는 만들 때와 같다

#### Scenario: 평문 저장소

- **WHEN** 평문 저장소의 키를 내보낸다
- **THEN** 400 `invalid_request`다

#### Scenario: 저장소에 닿지 않아도 된다

- **WHEN** 저장소가 `failed`이거나 읽기 전용이거나 다른 노드의 로컬 풀에 있는데 키를 내보낸다
- **THEN** 저장소를 읽지 않고 클러스터가 가진 키로 200을 답한다

### Requirement: escrow는 확인 없이 덮어쓰지 않는다

API는 만들기 본문 맨 위의 `escrow_passphrase`나 `POST /backup-stores/{key}/key/escrow`의 `passphrase`로 주 키를 감싸 저장소 안 `keys/<지문>.json`에 쓰고, 다른 암호 문구로 감싼 파일이 이미
있으면 `key/escrow`에 `force`와 저장소 이름을 적은 `confirm`이 있을 때만 덮어써야 한다(SHALL).

#### Scenario: 만들 때 함께 쓴다

- **WHEN** `"encryption": {"generate": true}`와 `"escrow_passphrase": "<암호 문구>"`로 저장소를 만든다
- **THEN** 리소스를 만들기 전에 `keys/<지문>.json`을 쓰고 201을 답하며, 나중에 그 암호 문구로 저장소를 열 수 있다
- **AND** 있는 escrow를 푸는 칸은 이것이 아니라 `encryption.escrow_passphrase`다

#### Scenario: 만들 때 쓸 수 없다

- **WHEN** 만들기에 `escrow_passphrase`를 주었는데 평문 저장소거나, 읽기 전용이거나, 요청을 받은 노드가 저장소를 쓸 수 없다
- **THEN** 차례로 400 `invalid_backup_store`, 400 `invalid_backup_store`, 409 `store_not_on_node`이고 저장소를 만들지 않는다
- **AND** 다른 암호 문구로 감싼 파일이 이미 있으면 409 `escrow_exists`이고, 글은 `escrow_passphrase` 없이 만든 뒤 `key/escrow`로 덮어쓰라고 안내한다

#### Scenario: 같은 암호 문구

- **WHEN** 이미 쓴 것과 같은 암호 문구로 다시 부른다
- **THEN** 204이고 저장소 안 파일은 바뀌지 않는다

#### Scenario: 다른 암호 문구

- **WHEN** 다른 암호 문구로 `force` 없이 부른다
- **THEN** 409 `escrow_exists`이고 파일은 그대로다

#### Scenario: 덮어쓰기

- **WHEN** `force: true`와 맞는 `confirm`으로 부른다
- **THEN** 204이고 새 암호 문구로 같은 주 키가 열린다
- **AND** `confirm`이 저장소 이름과 다르면 400 `escrow_confirm_mismatch`다
- **AND** 감사 설명은 `backup-store key escrow <이름> (force)`이고, `force`가 없으면 ` (force)`가 붙지 않는다

#### Scenario: 받지 않는 요청

- **WHEN** 암호 문구가 8바이트보다 짧거나 평문 저장소거나 읽기 전용 저장소다
- **THEN** 차례로 400 `invalid_request`, 400 `invalid_request`, 409 `store_read_only`다

#### Scenario: 저장소를 열지 못한다

- **WHEN** `key/escrow`를 받은 노드가 30초 안에 저장소에 닿지 못한다
- **THEN** 503 `store_unavailable`이고 파일을 쓰지 않는다
- **AND** 저장소가 `ready`가 아니면 409 `store_not_ready`, 클러스터가 가진 키가 저장소의 것이 아니면 400 `store_key_mismatch`다

### Requirement: escrow 파일은 암호 문구 없이는 열리지 않는다

노드는 escrow를 argon2id(메모리 64 MiB, 3번, 병렬 1)로 얻은 키와 AES-256-GCM으로 감싸 키 지문에 묶고, 풀 때 비용이 메모리 1 GiB·16번·병렬 16을 넘는 파일은 풀지 않고 거절해야 한다(SHALL).

#### Scenario: 틀린 암호 문구

- **WHEN** 다른 암호 문구로 푼다
- **THEN** 풀리지 않고 `the passphrase does not unlock the stored key` 오류다

#### Scenario: 지문을 바꾼 파일

- **WHEN** 파일의 지문을 다른 키의 것으로 바꿔 놓고 맞는 암호 문구로 푼다
- **THEN** 풀리지 않는다

#### Scenario: 비용이 너무 큰 파일

- **WHEN** 파일의 메모리 비용이 한도를 넘는다
- **THEN** 키를 얻는 셈을 하지 않고 거절한다

### Requirement: 비밀은 보기·watch·이력·로그에 나가지 않는다

API는 저장소를 내보내는 응답·목록·watch 이벤트에서 `encryption.key`와 `backend.s3.secret_access_key`를 빼고 설정 이력에서는 그 자리를 가림 표시로 바꾸며, 저장소 스펙과
만들기·바꾸기 본문의 디버그 글에서 두 값·복구 키·암호 문구를 가려야 한다(SHALL).

#### Scenario: 저장소 읽기

- **WHEN** 암호화한 S3 저장소를 `GET /backup-stores/{key}`나 `GET /backup-stores`로 읽는다
- **THEN** 키 지문과 `access_key_id`는 있고 비밀 키와 주 키는 없다

#### Scenario: watch 이벤트

- **WHEN** 저장소가 만들어지거나 바뀌거나 지워진다
- **THEN** 이벤트의 `spec`은 보기와 같은 함수로 비밀을 뺀 모양이다

#### Scenario: 설정 이력

- **WHEN** 저장소의 이력 기록을 쓴다
- **THEN** 두 비밀 자리는 가림 표시이고 `access_key_id`는 그대로다

### Requirement: 청크는 내용으로 이름 붙여 한 번만 둔다

노드는 디스크를 4 MiB 고정 청크로 나눠 평문 저장소면 SHA-256, 암호화 저장소면 저장소 키의 HMAC-SHA256을 청크 id로 삼아 `chunks/<id 앞 4자>/<id>`에 두고, 모두 0인 청크는
저장하지 않아야 한다(SHALL).

#### Scenario: 압축

- **WHEN** lz4로 줄인 청크가 원본보다 8분의 1 이상 작다
- **THEN** 압축한 것을 두고, 아니면 원본을 그대로 둔다

#### Scenario: 저장소마다 다른 id

- **WHEN** 같은 내용을 키가 다른 두 암호화 저장소에 둔다
- **THEN** 청크 id가 서로 다르고, 어느 것도 내용의 SHA-256이 아니다

#### Scenario: 이름과 내용이 다르다

- **WHEN** 읽은 청크의 id를 다시 계산해 이름과 다르다
- **THEN** 깨진 청크로 보고 내용을 돌려주지 않는다

### Requirement: 암호화 저장소의 청크와 블롭은 올리기 전에 인증 암호화한다

노드는 암호화 저장소에 청크와 블롭(VM 설정 `config`, UEFI 변수 `vars.fd`, TPM 상태)을 주 키에서 나눈 데이터 키로 AES-256-GCM 암호화해 올리되 nonce를 내용에서 정해 같은 청크가 같은 바이트가
되게 하고, 청크는 자기 id에 블롭은 자기 이름에 묶으며, 매니페스트는 주 키에서 나눈 인증 키의 HMAC-SHA256(`auth`)으로 인증해야 한다(SHALL).

#### Scenario: 같은 청크

- **WHEN** 같은 내용을 같은 저장소 키로 두 번 인코딩한다
- **THEN** id와 바이트가 모두 같다

#### Scenario: 고치거나 옮긴 청크

- **WHEN** 객체의 한 비트를 바꾸거나 머리의 압축 표시를 바꾸거나 다른 청크의 이름으로 옮긴다
- **THEN** 풀지 못하고 오류다

#### Scenario: 암호화 여부가 다른 객체

- **WHEN** 암호화 저장소에서 평문 청크를, 또는 그 반대로 읽는다
- **THEN** 오류다

#### Scenario: 고치거나 옮긴 블롭

- **WHEN** `config` 블롭의 한 바이트를 바꾸거나 `config` 블롭을 `vars.fd`로 읽는다
- **THEN** 풀지 못하고 오류다

#### Scenario: 고친 매니페스트

- **WHEN** 암호화 저장소의 매니페스트에서 칸 하나(이 판이 모르는 칸도)를 바꾸거나 `auth`를 지운다
- **THEN** `manifest: authentication failed`나 `manifest: authentication is missing` 오류로 읽지 않는다
- **AND** 평문 저장소의 매니페스트에는 `auth`가 없다

#### Scenario: 평문으로 남는 것

- **WHEN** 키 없이 암호화 저장소 안의 객체만 읽는다
- **THEN** `store.json`, `owner.json`, 경로의 VM id와 백업 id, 매니페스트의 시각·디스크 크기·청크 수, 인덱스의 청크 id 차례는 보인다
- **AND** 디스크 내용, VM 이름과 스펙, UEFI 변수, TPM 상태는 보이지 않는다

### Requirement: 저장소는 그 자리를 쓸 수 있는 노드에서만 다룬다

API는 풀 안 저장소면 풀이 준비된 노드 가운데 공유 풀이거나 저장소를 만든 노드(`status.node`)만, S3 저장소면 위트니스가 아닌 모든 노드를 쓸 수 있는 노드로 보고, 저장소에 곧바로 닿아야 하는
요청을 그렇지 않은 노드가 받으면 409 `store_not_on_node`로 거절해야 한다(SHALL).

#### Scenario: 다른 노드의 로컬 저장소에 escrow를 쓴다

- **GIVEN** 저장소 `st`는 공유가 아닌 풀에 있고 `status.node`는 노드 `a`다
- **WHEN** 노드 `b`에 `POST /backup-stores/st/key/escrow`를 보낸다
- **THEN** 409 `store_not_on_node`다

#### Scenario: Task를 돌릴 노드

- **WHEN** 저장소 Task의 노드를 고른다
- **THEN** 요청을 받은 노드가 쓸 수 있는 온라인 노드면 그 노드이고, 아니면 저장소에 닿는다고 보고한 노드, 끝나지 않은 백업·저장소 Task가 적은 노드, 이름 차례로 고른다

### Requirement: 바꾸기는 일정·동시 요청 수·S3 자격 증명·CA·잠금 정책만 받는다

API는 `PATCH /backup-stores/{key}`에서 `gc`, `verify`, `max_streams`, `s3_credentials`, `ca_pem`, `immutability`만 받고, 백엔드·암호화·읽기 전용을 바꾸는 칸이 있으면 400으로 거절해야 한다(SHALL).

#### Scenario: 백엔드를 바꾸려 한다

- **WHEN** `{"backend": {"pool": "bk"}}`를 보낸다
- **THEN** 400이다

#### Scenario: 일정과 동시 요청 수

- **WHEN** `max_streams` 2와 일요일 06:00의 `verify`를 보낸다
- **THEN** 200이고 `reverify_days`는 30으로 채워진다
- **AND** `gc`나 `verify`가 바뀌면 `next_gc`와 `next_verify`를 지워 스케줄러가 새 일정으로 다시 고르게 한다

#### Scenario: 풀 저장소에 S3 칸

- **WHEN** 풀 안 저장소에 `s3_credentials`나 `ca_pem`을 보낸다
- **THEN** 400 `invalid_backup_store`다

#### Scenario: 끄기

- **WHEN** `verify`나 `ca_pem`을 `null`로 보낸다
- **THEN** 예약 검증이 꺼지고, CA는 시스템 루트로 돌아간다

### Requirement: 지우기는 리소스만 지운다

API는 `DELETE /backup-stores/{key}`에서 저장소의 백업이 남아 있으면 409 `store_in_use`로, 저장소를 쓰는 끝나지 않은 Task가 있으면 409 `store_busy`로 거절하고, 지울 때는 리소스만 지우고 저장소 안
데이터는 그대로 두어야 한다(SHALL).

#### Scenario: 백업이 남은 저장소

- **WHEN** 백업 하나가 남은 저장소를 지운다
- **THEN** 409 `store_in_use`다

#### Scenario: 빈 저장소

- **WHEN** 백업이 없는 S3 저장소를 지운다
- **THEN** 200이고 버킷의 `store.json`은 남는다

#### Scenario: Task가 쓰는 저장소

- **WHEN** 이 저장소를 대상으로 한 Task나 이 저장소로 옮기고 복사하는 Task가 끝나지 않았다
- **THEN** 409 `store_busy`다

### Requirement: S3의 일시 장애는 60초까지 다시 한다

노드는 S3 요청이 501을 뺀 5xx·429·연결 오류·시간 초과(요청 120초, 연결 10초)로 실패하면 0.2초에서 시작해 두 배씩 30초까지 늘리는 간격으로 다시 하되 첫 시도부터 지난 시간에 다음 간격을 더해 60초를
넘으면 그만두고, 그 밖의 4xx와 인증서 검증 실패는 다시 하지 않아야 한다(SHALL).

#### Scenario: 잠깐의 503

- **WHEN** 503이 두 번 온 뒤 성공한다
- **THEN** 올리기는 성공한다

#### Scenario: 이어지는 장애

- **WHEN** 요청마다 곧바로 503이 온다
- **THEN** 여덟 번 다시 한 뒤(기다린 시간의 합 51초) `the backup store is unreachable`로 실패한다

#### Scenario: 틀린 자격 증명

- **WHEN** 비밀 키가 틀려 403이 온다
- **THEN** 곧바로 `the backup store denied access`로 실패한다

### Requirement: S3 인증서는 준 CA로, 없으면 시스템 루트로 확인한다

노드는 `https` 끝점의 인증서를 저장소의 `ca_pem`이 있으면 그 CA만으로, 없으면 시스템 루트로 확인해야 한다(SHALL).

#### Scenario: 사설 CA

- **GIVEN** 끝점의 인증서를 사설 CA가 서명했다
- **WHEN** 그 CA를 `ca_pem`으로 준다
- **THEN** 읽고 쓸 수 있다

#### Scenario: 다른 CA

- **WHEN** 다른 CA를 준다
- **THEN** TLS 오류로 닿지 않음이 된다

### Requirement: 조건부 쓰기를 모르는 S3에서도 주인은 하나다

노드는 `store.json`과 `owner.json`을 없을 때만 쓰고, S3가 조건부 쓰기를 모르거나 무시하면 있음을 확인한 뒤 쓰며, 주인 표식을 새로 썼으면 2초 뒤 다시 읽어 다른 클러스터의 것이면 주인으로 나서지 않아야 한다(SHALL).

#### Scenario: 조건부 쓰기의 세 가지

- **WHEN** 조건부 쓰기를 하는 S3, 무시하는 S3, 501로 답하는 S3에 같은 이름을 두 번 없을 때만 쓴다
- **THEN** 셋 모두 첫 쓰기만 남는다

#### Scenario: 같은 때 덮어쓴 다른 클러스터

- **WHEN** 이 클러스터가 `owner.json`을 쓴 직후 다른 클러스터가 덮어썼다
- **THEN** 다른 클러스터를 주인으로 보고 초기화가 실패한다

### Requirement: S3 버킷의 보호 상태를 읽어 약한 곳을 알린다

노드는 S3 저장소의 버전 관리와 객체 잠금 기본 보존을 초기화 때, 연결 확인 때, 하루에 한 번 읽어 `status.protection`에 적고 약한 곳을 `warnings` 코드로 알려야 한다(SHALL).

#### Scenario: 약한 버킷

- **WHEN** 버전 관리를 켠 적이 없고 기본 보존도 없는 버킷을 읽는다
- **THEN** `versioning`은 `disabled`이고 `warnings`는 `versioning_off`, `no_object_lock`이다

#### Scenario: 정책보다 짧은 보존

- **GIVEN** 저장소의 `immutability.days`는 30이다
- **WHEN** 버킷이 COMPLIANCE 29일이다
- **THEN** `warnings`는 `retention_shorter`다

#### Scenario: 읽을 권한이 없다

- **WHEN** 키가 버킷 설정을 읽지 못해 403을 받는다
- **THEN** 실패가 아니라 `unknown`으로 적고 줄 권한의 이름을 `warning`에 적는다

#### Scenario: 옛 노드가 있다

- **GIVEN** 기능 `store-recover`를 알리지 않은 노드가 있다
- **WHEN** 연결 확인을 부른다
- **THEN** 답의 `protection`에는 있지만 `status.protection`에는 쓰지 않는다

### Requirement: 노드는 저장소에 닿는지 60초마다 보고한다

노드는 자기가 쓸 수 있는 `ready` 저장소마다 60초에 한 번 `store.json`을 읽어 그 저장소의 id인지 보고(한도 75초), 닿음이나 까닭이 바뀌었을 때만 `NodeStatus.backup_stores`에 써야 한다(SHALL).

#### Scenario: store.json이 없다

- **WHEN** 저장소 디렉터리에 `store.json`이 없다
- **THEN** `ok`는 거짓이고 `error`는 `store.json is missing`이다

#### Scenario: 바뀐 것이 없다

- **WHEN** 앞 확인과 결과가 같다
- **THEN** 노드 상태를 쓰지 않아 리비전이 그대로다

#### Scenario: 준비되지 않은 저장소

- **WHEN** 저장소가 `initializing`이다
- **THEN** 보고에 넣지 않는다

### Requirement: 주인의 하트비트는 한 시간마다 새로 쓴다

리더인 노드는 닿음을 확인한 쓰기 저장소의 `owner.json`이 이 클러스터(CA 지문과 저장소 리소스 id)의 것이고 하트비트를 쓴 지 3600초 이상 지났으면 지금 시각으로 새로 써야 한다(SHALL).

#### Scenario: 오래된 우리 표식

- **WHEN** 우리 표식의 하트비트를 쓴 지 3600초가 지났다
- **THEN** 하트비트만 지금으로 바뀐다

#### Scenario: 남의 표식

- **WHEN** 표식의 CA 지문이나 리소스 id가 다르다
- **THEN** 쓰지 않는다

### Requirement: 연결 확인은 이 노드의 결과와 노드마다의 보고를 함께 답한다

API는 `POST /backup-stores/{key}/actions/check`에서 요청을 받은 노드가 저장소를 쓸 수 있으면 30초 안에 키로 열어 본 결과(`ok`, `error`)를, 아니면 `checked_here: false`를 답하고, 노드마다의 보고를 `nodes`에 담아 200으로 답해야 한다(SHALL).

#### Scenario: 닿는 저장소

- **WHEN** 준비된 S3 저장소를 확인한다
- **THEN** 200이고 `ok`는 참이며 `protection`이 있다

#### Scenario: 이 노드가 쓰지 않는 저장소

- **WHEN** 다른 노드의 로컬 저장소를 확인한다
- **THEN** 200이고 `ok`와 `checked_here`는 거짓, `error`는 없으며 만든 노드의 보고가 `nodes`에 있다

### Requirement: 닿지 못하는 온라인 노드가 있으면 경보한다

리더는 조건이 `backup_store_unavailable`인 경보 규칙을 저장소마다, 그 저장소에 닿지 않는다고 보고한 온라인 노드가 하나라도 있으면 참으로 판정하고 상세에 노드와 까닭을 적어야 한다(SHALL).

#### Scenario: 한 노드가 닿지 않는다

- **GIVEN** 노드가 저장소 `st`를 `connection refused`로 보고했다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 저장소 `st`의 경보가 켜지고 알림에 `connection refused`가 있다

#### Scenario: 다시 닿는다

- **WHEN** 노드가 다시 닿는다고 보고하거나 저장소를 지운다
- **THEN** 경보가 풀린다

### Requirement: 저장소를 바꾸는 권한과 키를 다루는 권한은 다르다

API는 저장소 읽기에 루트 `system.read`를, 만들기·바꾸기·지우기·연결 확인에 루트 `storage.config`를, 키 내보내기와 escrow 쓰기에 루트 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: viewer와 operator

- **WHEN** viewer가 저장소를 읽고 operator가 `max_streams`를 바꾸고 키를 내보낸다
- **THEN** 차례로 200, 403, 403이다

#### Scenario: 스토리지 관리자

- **GIVEN** 루트 `storage.config`만 가진 사용자다
- **WHEN** 저장소를 만들고 그 키를 내보낸다
- **THEN** 만들기는 되고(새 키면 복구 키를 답에서 받는다) 내보내기는 403이다

### Requirement: 매니페스트로 선언한 저장소도 같은 규칙을 따른다

선언형 적용과 Terraform 리소스 `orbivisor_backup_store`는 종류 `BackupStore`(리소스 종류 `backup-store`)의 만들기·바꾸기·지우기를 저장소 API와 같은 처리기로 하고, 바꿀 수 없는 백엔드 칸이 다르면 `immutable`로 막으며, 계획과 내보내기에 비밀을 싣지 않아야 한다(SHALL).

#### Scenario: 같은 선언을 다시 적용한다

- **GIVEN** S3 저장소를 적용하고 내보냈다
- **WHEN** 비밀이 참조로만 적힌 그 문서를 다시 적용한다
- **THEN** 저장한 주 키와 비밀 키가 그대로다

#### Scenario: 버킷을 바꾼다

- **WHEN** 선언의 버킷을 다른 이름으로 바꾼다
- **THEN** 계획이 `immutable`로 막힌다

#### Scenario: 끝점이 바뀐 비밀 참조

- **WHEN** 끝점·CA·접근 키 id·`insecure_http`가 바뀌었는데 비밀 키는 참조로만 적었다
- **THEN** 저장한 비밀 키를 채우지 않고 `secret_target_changed`로 막는다

### Requirement: CLI는 비밀을 파일로만 받는다

CLI는 `backup-store` 명령에서 S3 비밀 키·복구 키·암호 문구를 명령줄 값이 아니라 파일의 첫 줄로 받고, `backup-store create`는 새 복구 키를 초기화를 기다리기 전에 보여야 한다(SHALL).

#### Scenario: 만들기

- **WHEN** `backup-store create s3 --s3-endpoint … --bucket … --access-key-id … --secret-key-file F --encrypt`를 부른다
- **THEN** 파일의 비밀 키로 요청하고 `recovery key:` 줄을 찍은 뒤 `backup-store-init`이 끝나기를 기다린다
- **AND** `--encrypt`, `--recovery-key-file`, `--escrow-unlock-file`은 하나만 받는다

#### Scenario: 일부만 바꾸기

- **GIVEN** 저장소 `st`의 예약 검증이 켜져 있다
- **WHEN** `backup-store set st --verify-days sat,sun`을 부른다
- **THEN** 주지 않은 시각·날 수·모드는 지금 값으로 채워 보낸다
- **AND** 예약 검증이 꺼져 있으면 요청하지 않고 `scheduled verification is off; give --verify-at` 오류다

#### Scenario: escrow 덮어쓰기

- **WHEN** `backup-store key escrow st --passphrase-file F --force`를 `--confirm` 없이 부른다
- **THEN** 요청하지 않고 사용법 오류다

#### Scenario: 보기

- **WHEN** `backup-store list`를 부른다
- **THEN** 백엔드, 지문 앞 11자, 스냅샷 수, 저장 크기, 논리 ÷ 저장 배율, 마지막 GC·검증, 잠금 날 수, 버킷 보호를 보인다
- **AND** `backup-store get`, `backup-store check`, `backup-store delete`, `backup-store key export`는 같은 이름의 API를 부른다

### Requirement: 웹은 복구 키를 보관했다고 확인한 뒤에만 닫는다

웹 화면 `/backup-stores`의 만들기는 답에 복구 키가 있으면 그것을 보이고 보관했다는 확인을 받기 전에는 닫지 않아야 한다(SHALL).

#### Scenario: 확인 없이 닫기

- **WHEN** 복구 키가 보이는 동안 Esc를 누른다
- **THEN** 닫히지 않고, 확인 칸을 고른 뒤에만 끝낼 수 있다

#### Scenario: 비슷하게 만들기

- **WHEN** S3 저장소에서 비슷하게 만들기를 고른다
- **THEN** 이름과 접두사는 새것으로 채워지고 S3 비밀은 비어 있다

#### Scenario: 권한이 없다

- **WHEN** operator가 저장소 서랍을 연다
- **THEN** 만들기·지우기·복구 키 보기 단추가 없다

#### Scenario: 웹의 끝점

- **WHEN** `http://` 끝점을 적는다
- **THEN** 웹은 요청을 보내지 않는다

#### Scenario: 웹의 기본 일정

- **WHEN** 웹에서 만들기를 연다
- **THEN** GC는 매일 05:00, 예약 검증은 일요일 06:00으로 켜진 채 시작한다(API와 CLI는 주지 않으면 예약 검증이 없다)

#### Scenario: 웹에서 지우기

- **WHEN** 저장소 지우기를 고른다
- **THEN** 저장소 이름을 다시 쳐야 지우기 요청을 보낸다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 저장소의 자리는 백업 풀 하나나 S3 대상 하나다 | `crates/orbivisor-types/src/backup_store.rs::validate` `crates/orbivisor-types/src/backup_store.rs::StoreBackend` `crates/orbivisor-api/src/backup_stores.rs::create_store` `crates/orbivisor-store/src/backend/s3.rs::parse_endpoint` `crates/orbivisor-api/src/stores.rs::open_backend` `crates/orbivisor-api/src/stores.rs::store_dir` `crates/orbivisor-driver/src/storage.rs::check_pool_root_with` `crates/orbivisor-types/src/storage.rs::StoragePoolSpec` | `crates/orbivisor-types/src/backup_store.rs::validates_specs` `crates/orbivisor-api/tests/backup_stores.rs::stores_are_created_redacted_and_their_keys_guarded` `crates/orbivisor-store/src/backend/s3.rs::endpoints` | 시험 |
| 일정과 한도는 기본값을 갖고 범위를 벗어나면 거절한다 | `crates/orbivisor-types/src/backup_store.rs::BackupStoreSpec` `crates/orbivisor-types/src/backup_store.rs::validate` | `crates/orbivisor-types/src/backup_store.rs::spec_defaults_and_round_trips` `crates/orbivisor-types/src/backup_store.rs::validates_specs` `crates/orbivisor-types/src/backup_store.rs::immutability_days_are_checked` | 시험 |
| 모든 노드가 저장소 기능을 알릴 때만 만들고 바꾼다 | `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/backup_stores.rs::create_store` `crates/orbivisor-types/src/node.rs::BACKUP_STORE` | `crates/orbivisor-api/tests/backup_store_types.rs::backup_store_fields_need_the_feature` | 시험 |
| 한 자리와 한 저장소에는 리소스가 하나다 | `crates/orbivisor-types/src/backup_store.rs::store_target_key` `crates/orbivisor-cluster/src/exclusive.rs::values` `crates/orbivisor-api/src/backup_stores.rs::check_duplicate` `crates/orbivisor-api/src/tasks/store_tasks.rs::init` | `crates/orbivisor-cluster/src/folders.rs::a_store_location_holds_one_store` `crates/orbivisor-types/src/backup_store.rs::target_keys_name_one_place` `crates/orbivisor-api/tests/backup_store_recover.rs::an_alias_of_a_store_is_refused` | 시험 |
| 만들기는 초기화 Task를 돌려준다 | `crates/orbivisor-api/src/backup_stores.rs::create_store` `crates/orbivisor-api/src/backup_stores.rs::task_node` | `crates/orbivisor-api/tests/backup_stores.rs::stores_are_created_redacted_and_their_keys_guarded` | 시험 |
| 초기화는 저장소를 열고 결과를 상태에 적는다 | `crates/orbivisor-api/src/tasks/store_tasks.rs::init` `crates/orbivisor-api/src/tasks/store_tasks.rs::init_failed` `crates/orbivisor-store/src/store.rs::init` `crates/orbivisor-store/src/format/mod.rs::StoreInfo` `crates/orbivisor-api/src/stores.rs::store_dir` | `crates/orbivisor-api/tests/backup_store_tasks.rs::init_writes_the_store_and_claims_ownership` `crates/orbivisor-store/src/store.rs::init_open_and_keys` `crates/orbivisor-store/src/format/mod.rs::store_info_roundtrip` | 시험 |
| 만들기는 닿는 저장소의 키와 주인을 먼저 본다 | `crates/orbivisor-api/src/backup_stores.rs::create_store` `crates/orbivisor-api/src/backup_stores.rs::PROBE_TIMEOUT` | `crates/orbivisor-api/tests/backup_stores.rs::stores_are_created_redacted_and_their_keys_guarded` `crates/orbivisor-api/tests/backup_stores.rs::take_over_follows_the_heartbeat_rule` | 시험 |
| 암호화 키는 만들 때 한 가지 길로만 정한다 | `crates/orbivisor-api/src/backup_stores.rs::create_store` `crates/orbivisor-api/src/backup_stores.rs::unlock_escrow` `crates/orbivisor-store/src/crypto.rs::from_recovery_key` | `crates/orbivisor-api/tests/backup_stores.rs::stores_are_created_redacted_and_their_keys_guarded` `crates/orbivisor-store/src/crypto.rs::recovery_key_roundtrip_and_checksum` | 시험 |
| 복구 키는 만들 때와 내보내기에서만 답한다 | `crates/orbivisor-api/src/backup_stores.rs::export_key` `crates/orbivisor-api/src/backup_stores.rs::CreatedStore` | `crates/orbivisor-api/tests/backup_stores.rs::stores_are_created_redacted_and_their_keys_guarded` | 시험 |
| escrow는 확인 없이 덮어쓰지 않는다 | `crates/orbivisor-api/src/backup_stores.rs::escrow_key_handler` `crates/orbivisor-api/src/backup_stores.rs::write_escrow` `crates/orbivisor-api/src/backup_stores.rs::create_store` `crates/orbivisor-api/src/backup_stores.rs::store_failed` | `crates/orbivisor-api/tests/backup_stores.rs::stores_are_created_redacted_and_their_keys_guarded` | 시험 |
| escrow 파일은 암호 문구 없이는 열리지 않는다 | `crates/orbivisor-store/src/crypto.rs::escrow_wrap` `crates/orbivisor-store/src/crypto.rs::escrow_unwrap` | `crates/orbivisor-store/src/crypto.rs::escrow_roundtrip_wrong_passphrase_and_swap` | 시험 |
| 비밀은 보기·watch·이력·로그에 나가지 않는다 | `crates/orbivisor-api/src/backup_stores.rs::redact_json` `crates/orbivisor-api/src/backup_stores.rs::view` `crates/orbivisor-api/src/watch.rs` `crates/orbivisor-types/src/history.rs::history_mask` `crates/orbivisor-types/src/backup_store.rs::S3Target` `crates/orbivisor-api/src/backup_stores.rs::EncryptionRequest` | `crates/orbivisor-api/src/backup_stores.rs::views_and_watch_events_drop_the_secrets` `crates/orbivisor-api/src/backup_stores.rs::history_masks_what_views_drop` `crates/orbivisor-types/src/backup_store.rs::debug_hides_secrets` | 시험 |
| 청크는 내용으로 이름 붙여 한 번만 둔다 | `crates/orbivisor-store/src/format/chunk.rs::chunk_id` `crates/orbivisor-store/src/format/chunk.rs::seal` `crates/orbivisor-store/src/format/chunk.rs::is_zero` `crates/orbivisor-store/src/format/mod.rs::chunk_key` `crates/orbivisor-api/src/tasks/backup_store.rs::write_disk` | `crates/orbivisor-store/src/format/chunk.rs::plain_roundtrip_compressed_and_not` `crates/orbivisor-store/src/format/chunk.rs::rejects_moved_and_tampered` `crates/orbivisor-store/src/crypto.rs::derivation_is_stable` `crates/orbivisor-store/src/format/mod.rs::keys` `crates/orbivisor-api/tests/backup_store_tasks.rs::stopped_vm_backup_restores_and_deletes` | 시험 |
| 암호화 저장소의 청크와 블롭은 올리기 전에 인증 암호화한다 | `crates/orbivisor-store/src/format/chunk.rs::encode` `crates/orbivisor-store/src/format/chunk.rs::encode_blob` `crates/orbivisor-store/src/crypto.rs::nonce_for` `crates/orbivisor-store/src/crypto.rs::StoreKeys` `crates/orbivisor-store/src/store.rs::put_blob` `crates/orbivisor-store/src/store.rs::read_manifest` `crates/orbivisor-store/src/format/manifest.rs::Manifest` | `crates/orbivisor-store/src/format/chunk.rs::encrypted_roundtrip_deterministic` `crates/orbivisor-store/src/format/chunk.rs::rejects_moved_and_tampered` `crates/orbivisor-store/src/format/chunk.rs::blobs_bind_to_name` `crates/orbivisor-store/src/format/manifest.rs::encrypted_manifest_auth` `crates/orbivisor-store/src/format/manifest.rs::unknown_fields_are_kept_and_authenticated` `crates/orbivisor-store/src/store.rs::snapshot_write_read_delete` | 시험 |
| 저장소는 그 자리를 쓸 수 있는 노드에서만 다룬다 | `crates/orbivisor-api/src/stores.rs::usable_on` `crates/orbivisor-api/src/stores.rs::open_backend` `crates/orbivisor-api/src/stores.rs::task_node` `crates/orbivisor-api/src/backup_stores.rs::backend_here` | — | 코드 |
| 바꾸기는 일정·동시 요청 수·S3 자격 증명·CA·잠금 정책만 받는다 | `crates/orbivisor-api/src/backup_stores.rs::patch_store` `crates/orbivisor-api/src/backup_stores.rs::reset_schedule` `crates/orbivisor-api/src/backup_stores.rs::StorePatch` | `crates/orbivisor-api/tests/backup_stores.rs::stores_are_created_redacted_and_their_keys_guarded` | 시험 |
| 지우기는 리소스만 지운다 | `crates/orbivisor-api/src/backup_stores.rs::delete_store` | `crates/orbivisor-api/tests/backup_stores.rs::stores_are_created_redacted_and_their_keys_guarded` | 시험 |
| S3의 일시 장애는 60초까지 다시 한다 | `crates/orbivisor-store/src/backend/s3.rs::request` `crates/orbivisor-store/src/backend/s3.rs::attempt` `crates/orbivisor-store/src/backend/s3.rs::RETRY_BUDGET` | `crates/orbivisor-store/src/backend/suite.rs::s3_retries_then_gives_up` `crates/orbivisor-store/src/backend/suite.rs::s3_client_errors_fail_at_once` | 시험 |
| S3 인증서는 준 CA로, 없으면 시스템 루트로 확인한다 | `crates/orbivisor-store/src/backend/s3.rs::tls_config` | `crates/orbivisor-store/src/backend/suite.rs::s3_https_with_user_ca` `crates/orbivisord/tests/backup_s3.rs::s3_https_with_a_user_ca` | 시험 |
| 조건부 쓰기를 모르는 S3에서도 주인은 하나다 | `crates/orbivisor-store/src/backend/s3.rs::put_if_absent` `crates/orbivisor-store/src/store.rs::claim_owner` `crates/orbivisor-store/src/store.rs::CLAIM_SETTLE` | `crates/orbivisor-store/src/backend/suite.rs::s3_conditional_write_modes` `crates/orbivisor-store/src/store.rs::a_claim_overwritten_right_after_writing_is_not_ours` | 시험 |
| S3 버킷의 보호 상태를 읽어 약한 곳을 알린다 | `crates/orbivisor-api/src/stores.rs::refresh_protection` `crates/orbivisor-api/src/stores.rs::protection_due` `crates/orbivisor-types/src/backup_store.rs::protection_warnings` `crates/orbivisor-store/src/backend/s3.rs::protection` | `crates/orbivisor-types/src/backup_store.rs::protection_warns_about_weak_buckets` `crates/orbivisor-store/src/backend/suite.rs::s3_protection_reads_versioning_and_object_lock` | 시험 |
| 노드는 저장소에 닿는지 60초마다 보고한다 | `crates/orbivisord/src/store_watch.rs::check_once` `crates/orbivisord/src/store_watch.rs::reach` `crates/orbivisord/src/store_watch.rs::write` | `crates/orbivisord/src/store_watch.rs::reports_reachable_and_missing_stores_only_on_change` | 시험 |
| 주인의 하트비트는 한 시간마다 새로 쓴다 | `crates/orbivisord/src/store_watch.rs::heartbeat` `crates/orbivisor-store/src/store.rs::refresh_heartbeat` `crates/orbivisor-api/src/stores.rs::HEARTBEAT_EVERY` | `crates/orbivisor-store/src/store.rs::heartbeats_refresh_only_our_old_owner_file` | 시험 |
| 연결 확인은 이 노드의 결과와 노드마다의 보고를 함께 답한다 | `crates/orbivisor-api/src/backup_stores.rs::check_store` `crates/orbivisor-api/src/backup_stores.rs::check_protection` | — | 코드 |
| 닿지 못하는 온라인 노드가 있으면 경보한다 | `crates/orbivisor-api/src/alerts/engine.rs::store_findings` | `crates/orbivisor-api/tests/alerts.rs::backup_verify_and_store_alerts_follow_backup_and_node_state` | 시험 |
| 저장소를 바꾸는 권한과 키를 다루는 권한은 다르다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/backup_stores.rs::stores_are_created_redacted_and_their_keys_guarded` | 시험 |
| 매니페스트로 선언한 저장소도 같은 규칙을 따른다 | `crates/orbivisor-api/src/declarative/kinds/backup_store.rs::StoreAdapter` `terraform/internal/resources/kinds.go` | `crates/orbivisor-api/tests/declarative_kinds_a.rs::backup_stores_and_jobs_apply_round_trip_without_secrets` `crates/orbivisor-api/src/declarative/kinds/backup_store.rs::the_s3_secret_is_kept_only_for_the_same_target` | 시험 |
| CLI는 비밀을 파일로만 받는다 | `crates/orbivisorctl/src/backup_store.rs::create_body` `crates/orbivisorctl/src/backup_store.rs::set_body` `crates/orbivisorctl/src/backup_store.rs::backup_store` | `crates/orbivisorctl/src/backup_store.rs::create_reads_secrets_from_files_and_builds_the_schedule` `crates/orbivisorctl/src/backup_store.rs::escrow_force_needs_a_confirm` `crates/orbivisorctl/src/backup_store.rs::set_keeps_the_schedule_parts_not_given` | 시험 |
| 웹은 복구 키를 보관했다고 확인한 뒤에만 닫는다 | `web/src/backupStores/RecoveryKey.tsx` `web/src/backupStores/BackupStoresPage.tsx::BackupStoresPage` `web/src/backupStores/stores.ts::validEndpoint` `web/src/backupStores/stores.ts::emptyStoreForm` | `web/src/backupStores/BackupStoresPage.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 계획 194 1부에서 백업 표시를 켠 CephFS의 마운트 경로도 풀 안 저장소로 쓸 수 있게 됐다.
  - 설계 `docs/superpowers/specs/2026-11-23-backup-store2-design.md`(§6 타입, §7 형식과 S3, §9 암호화, §12.6 주인 표식)와 계획 68이 저장소를 만들었다.
  - 계획 78이 잠금 정책(`immutability`)과 버킷 보호 상태, 같은 저장소의 둘째 리소스 막기(`store_duplicate`)를 더했다.
  - 계획 79가 escrow를 확인 없이 덮어쓰지 않게 했다(계획 문서의 단계 1 "escrow 덮어쓰기 막기").
- **실기 확인**: 안내서 S3 호환 저장소 절은 CI가 SeaweedFS로 HTTP와 사설 CA HTTPS를 시험하고, AWS·Wasabi·Ceph RGW는 쓰기 전에 손으로 확인하라고 적었다.
  흐름은 실제 S3 구현 하나로 시험되므로 `(실기 미확인)`을 붙이지 않았다.
- **문서와 코드의 차이**:
  - `docs/guide/backup.md`의 풀 안 저장소 설명은 `backups`를 켠 dir·NFS로 한정한다. `create_store`와 `open_backend`는 이 표시가 켜진 CephFS에도 저장소를 허용한다.
  - `docs/guide/backup.md` 저장소 만들기 — 연결 확인은 "늘 200" — 없는 저장소는 404, 옛 노드가 있으면 409 `cluster_upgrading`이다.
  - `docs/guide/backup.md` S3 호환 저장소 "다시 하기" — 5xx를 다시 한다 — 501은 다시 하지 않는다.
  - `docs/guide/backup.md` S3 호환 저장소 "다시 하기" — 시간 넘김(요청 120초)을 60초 동안 다시 한다 — 첫 요청이 120초를 다 쓰고 실패하면 이미 60초를 넘어 한 번도 다시 하지 않는다(`crates/orbivisor-store/src/backend/s3.rs`의 머리 주석도 안내서와 같게 적었다).
  - `docs/guide/backup.md` 저장소 만들기 "노드마다 닿음" — 온라인 노드 하나라도 닿지 않으면 경보가 참이다 — 백업 풀이 준비되지 않은 노드는 보고에서 빠지므로 그 노드 때문에는 참이 되지 않는다.
  - `docs/guide/backup.md` 저장소 만들기의 명령 예시(CLI 도움말도 같다) — `backup-store set`은 일정·동시 요청 수·S3 자격 증명·CA만 바꾼다 — `--immutable-days`로 잠금 정책도 바꾼다.
  - `docs/guide/backup.md` 저장소 만들기의 `backup-store list` 출력 — 칸이 9개다 — `IMMUTABLE`과 `PROTECTION`이 더 있어 11개다.
  - `docs/guide/backup.md` 암호화와 복구 키 — escrow 암호 문구는 8자 이상이다 — 서버는 글자가 아니라 UTF-8 바이트로 8을 세고, 웹은 글자로 센다.
  - `web/src/i18n/ko.json`의 `backupStores.key.escrowDescription`(영문도 같다) — 앞의 escrow는 바뀐다 — 다른 암호 문구의 escrow가 있으면 409 `escrow_exists`로 거절되고, 웹의 창에는 `force`와 `confirm`을 줄 칸이 없다.
  - `terraform/internal/resources/kinds.go`의 `backend` 설명 — `{ kind = "dir", path = … }` 꼴 — 매니페스트의 백엔드는 `{"pool": <이름>}`이나 `{"s3": {…}}`이고 `kind`·`path`는 받지 않는다.
  - `docs/guide/backup.md` 저장소 만들기 — 미리 보기가 막는 것으로 세 코드만 든다 — 읽기 전용으로 붙일 저장소가 없으면 400 `invalid_backup_store`, 별칭이면 409 `store_duplicate`도 미리 준다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - CephFS를 지정한 저장소 만들기 검사와 저장소 디렉터리를 여는 동작은 코드로 확인했다.
  - 저장소의 자리는 백업 풀 하나나 S3 대상 하나다: "해석할 수 없는 백엔드", "백업을 담지 않는 풀". 꼴의 시험은 타입의 오류를 보고, API의 400과 코드는 `ftp` 끝점으로만 본다.
  - 일정과 한도는 기본값을 갖고 범위를 벗어나면 거절한다: "칸의 타입을 벗어난 수".
  - 한 자리와 한 저장소에는 리소스가 하나다: "미리 알지 못한 별칭".
  - 모든 노드가 저장소 기능을 알릴 때만 만들고 바꾼다: 시험은 만들기만 본다. "보기와 지우기", 바꾸기·확인·키 요청은 코드로 확인했다.
  - 만들기는 초기화 Task를 돌려준다: "감사 설명", "쓸 수 있는 노드가 없다", "이미 있는 이름".
  - 초기화는 저장소를 열고 결과를 상태에 적는다: "실패한 초기화"(종단 시험은 CLI의 실패 글만 본다), 저장소 디렉터리의 자리, "모르는 형식"을 초기화가 만나는 것(시험은 `store.json`을 읽는 함수만 본다).
    "다시 돌린다"는 형식 코드의 시험이 본다. 제품에서 같은 저장소의 초기화 Task를 또 만드는 자리는 찾지 못했다(아래 남은 의문).
  - 만들기는 닿는 저장소의 키와 주인을 먼저 본다: "붙일 저장소가 없다", "읽다가 오류가 났다", 30초를 넘으면 Task에 맡기는 것.
  - 암호화 키는 만들 때 한 가지 길로만 정한다: 둘 이상 준 요청, escrow가 없는 저장소의 `store_key_required`, escrow를 풀 때의 409·503, API가 오타를 400으로 답하는 것(시험은 키 풀기만 본다).
  - 복구 키는 만들 때와 내보내기에서만 답한다: "평문 저장소", "저장소에 닿지 않아도 된다", 감사 설명.
  - escrow는 확인 없이 덮어쓰지 않는다: "만들 때 쓸 수 없다", "받지 않는 요청", "저장소를 열지 못한다", 감사 설명.
  - 비밀은 보기·watch·이력·로그에 나가지 않는다: 복구 키·암호 문구·요청 본문의 디버그 글(시험은 저장소 스펙의 두 값만 본다).
  - 암호화 저장소의 청크와 블롭은 올리기 전에 인증 암호화한다: "평문으로 남는 것"의 목록(경로·매니페스트·인덱스에 무엇이 있는지는 형식 코드로 확인했다).
  - 바꾸기는 …만 받는다: "풀 저장소에 S3 칸", "끄기", 다음 실행 시각을 지우는 것.
  - 지우기는 리소스만 지운다: "Task가 쓰는 저장소".
  - S3의 일시 장애는 60초까지 다시 한다: 501, 연결·요청의 시간 초과 값. S3 인증서: 시스템 루트.
  - S3 버킷의 보호 상태를 읽어 약한 곳을 알린다: 하루에 한 번 읽는 것, "옛 노드가 있다".
  - 노드는 저장소에 닿는지 60초마다 보고한다: 간격과 한도 75초, id가 다른 `store.json`.
  - 주인의 하트비트는 한 시간마다 새로 쓴다: 리더만 쓰는 것과 간격 3600초(시험은 다른 간격으로 쓰기 규칙만 본다).
  - 저장소를 바꾸는 권한과 키를 다루는 권한은 다르다: "스토리지 관리자".
  - CLI는 비밀을 파일로만 받는다: 복구 키를 초기화 앞에 찍는 차례, 예약 검증이 꺼져 있을 때의 오류.
  - 웹은 복구 키를 보관했다고 확인한 뒤에만 닫는다: "웹에서 지우기".
- **다루지 않는 것**:
  - 가비지 수집, 저장소·백업의 검증, 예약된 GC·검증의 실행 — `backup-store-upkeep`
  - 읽기 전용 저장소의 scan, 넘겨받기와 24시간 규칙, 시점 되돌리기(`last_recover`), 없어진 주인 표식을 다시 쓰지 않는 것(대장 `Q-1003`) — `backup-store-dr`
  - 저장소로 백업하는 흐름: 청크·블롭·인덱스·매니페스트를 쓰는 차례, 있는 청크 건너뛰기, 백업마다의 통계 — `backups`(무엇을 암호화하고 인증하는지는 이 스펙이 적는다). 증분 — `incremental-backups`, 복원 — `backup-restore`, 라이브 복원 — `live-restore`
  - 저장소 사이 복사·옮기기·원격 복제 — `backup-copies`, 백업 작업의 `store`·`copy_to` — `backup-jobs`
  - 잠금 정책을 늘리기만 되게 하는 규칙과 그 권한 `backup.lock` — `backup-locks`
  - 저장소가 든 풀을 지우거나 `backups`를 끄지 못하게 하는 것(`pool_in_use`) — `storage-pools`
  - 클러스터 상태 백업이 저장소를 쓰는 것 — `state-backup`, 클러스터 복원 — `cluster-restore`
  - 감사 줄이 요청 본문을 적지 않는 공통 규칙 — `audit-recording`, watch의 공통 규칙 — `watch-stream`, 권한 계산 — `permissions`
  - 이미 대장에 있는 결함 의심: 지우기가 상태 백업의 저장소인지 보지 않는 것은 `Q-603`, 권한 플러그인을 쓸 때 루트 권한 확인은 `Q-777`이다.
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 대장 `Q-1681`(`declarative-compare`): 비밀 칸을 적지 않은 매니페스트가 S3 비밀 키와 함께 쓰는 `access_key_id`만 바꾸면 막히지 않는다.
  - 결함 의심: 만들기가 실패해도 저장소 자리에 escrow 파일이 남는다. 지금 동작 — 만들기의 escrow는 리소스를 만들기 전에 저장소에 쓰므로, 이름이 겹치거나(409 `name_taken`) 드물게 쓸 노드가 없어(409 `no_node`)
    만들기가 실패해도 `keys/<지문>.json`이 남는다. 새 키였으면 그 키는 응답으로도 나가지 않아 쓸모없는 파일이다. 의심하는 까닭 — `no_node`일 때 리소스는 되돌리는데 escrow는 되돌리지 않는다. 앵커 —
    `crates/orbivisor-api/src/backup_stores.rs::create_store`, `crates/orbivisor-api/src/backup_stores.rs::write_escrow`.
  - 결함 의심: 초기화 Task를 만들지 못하면 저장소가 `initializing`으로 남는다. 지금 동작 — 리소스를 만든 뒤 Task 쓰기가 오류로 끝나면 오류로 답하고 리소스를 지우지 않으며 새 키의 복구 키도 답에 없다. 같은 자리로 다시
    만들면 409 `store_target_in_use`라 먼저 지워야 한다. 키는 리소스에 있으므로 `cluster.admin`은 키 내보내기로 복구 키를 볼 수 있다. 의심하는 까닭 — 바로 앞의 `no_node`는 리소스를 지운다. 앵커 —
    `crates/orbivisor-api/src/backup_stores.rs::create_store`.
  - 결함 의심: 리더가 저장소를 쓸 수 없으면 하트비트가 한 시간마다 새로 써지지 않는다. 지금 동작 — 하트비트는 리더이면서 그 저장소에 닿은 노드만 쓴다. 리더가 다른 노드의 로컬 저장소이거나 S3에 닿지 못하는 노드면 GC가
    끝날 때만 새로 써서, GC가 드문 저장소는 산 주인의 하트비트가 24시간을 넘길 수 있다. 의심하는 까닭 — 코드 주석은 산 주인이 `force` 없이 넘겨받히지 않게 하려는 것이라고 적었다. 앵커 —
    `crates/orbivisord/src/store_watch.rs::check_once`, `crates/orbivisor-api/src/tasks/store_tasks.rs::gc`.
  - 결함 의심: 백업 풀이 준비되지 않으면 저장소가 닿음 보고에서 빠져 경보가 울리지 않는다. 지금 동작 — NFS 마운트가 끊기는 등으로 풀이 그 노드에서 준비되지 않으면 그 저장소를 확인하지 않고 보고에서 뺀다. 그래서
    `backup_store_unavailable`이 켜지지 않고, 켜져 있었으면 풀린다. 의심하는 까닭 — 저장소에 닿지 못하는 대표적인 경우인데 경보가 반대로 움직이고, 안내서는 온라인 노드 하나라도 닿지 않으면 참이라고 적었다. 설계 문서는 쓸 수
    있는 노드만 보고한다고만 적었다. 풀이 준비되지 않은 것을 알리는 다른 경보 조건은 찾지 못했다. 앵커 — `crates/orbivisord/src/store_watch.rs::check_once`, `crates/orbivisor-api/src/stores.rs::usable_on`,
    `crates/orbivisor-api/src/alerts/engine.rs::store_findings`.
  - 결함 의심: 연결 확인이 이 노드에서 저장소를 열지 못한 까닭을 버린다. 지금 동작 — 이 노드의 풀이 준비되지 않았거나 S3의 CA를 읽을 수 없거나 시스템 루트 인증서가 없어도 `checked_here`가 거짓이고 `error`가 없다. CLI는
    `this node: does not use the store`라고 찍는다. 의심하는 까닭 — 응답 타입의 주석은 다른 노드의 로컬 풀일 때만 확인하지 않는다고 적었고, 쓰지 않는 노드와 고장 난 노드를 가릴 수 없다. 앵커 —
    `crates/orbivisor-api/src/backup_stores.rs::check_store`, `crates/orbivisor-api/src/stores.rs::open_backend`.
  - 결함 의심: CLI가 새 S3 비밀 키를 조용히 버릴 수 있다. 지금 동작 — `backup-store set`에 `--secret-key-file`을 `--access-key-id` 없이 다른 칸과 함께 주면 비밀 키를 보내지 않고 나머지만 바꾼 뒤 성공으로 끝난다. 의심하는
    까닭 — `--access-key-id`는 비밀 키 파일을 요구하는데 거꾸로는 요구하지 않는다. 앵커 — `crates/orbivisorctl/src/backup_store.rs::StoreSet`, `crates/orbivisorctl/src/backup_store.rs::set_body`.
  - 결함 의심: 거절한 끝점의 오류 글에 끝점 전체가 담긴다. 지금 동작 — 끝점의 꼴이 틀리면 400 글이 받은 URL을 그대로 되돌리므로, 거기 비밀번호를 적었으면 요청한 사람에게 되돌아간다(선언형 계획의 문제 글도 같다). 감사 설명에는
    들어가지 않는다. 의심하는 까닭 — 같은 검증의 접근 키 id·비밀 키·CA 오류는 값을 싣지 않는다. 앵커 — `crates/orbivisor-types/src/backup_store.rs::BackupStoreError`,
    `crates/orbivisor-api/src/declarative/kinds/backup_store.rs::precheck`.
  - 결함 의심: 만들기의 답 타입은 디버그 글에서 복구 키를 가리지 않는다. 지금 동작 — `CreatedStore`는 `Debug`를 그대로 얻어 `recovery_key`가 글에 나온다. 지금 이 값을 디버그로 찍는 자리는 찾지 못했으므로 새고 있는 것은
    아니다. 의심하는 까닭 — 같은 파일의 요청 타입들은 손으로 짠 `Debug`로 가리고, 키 내보내기의 답 타입에는 `Debug`가 없다. 앵커 — `crates/orbivisor-api/src/backup_stores.rs::CreatedStore`.
  - 의문: S3 자리에 앞 저장소의 `store.json`이 남아 있으면 이 클러스터가 그 자리에 쓰기 저장소를 다시 만들 수 없다. 저장소를 지운 뒤나 초기화가 `store.json`을 쓴 뒤 실패한 뒤(초기화 중 데몬이 다시 떠도 Task는 이어지지
    않고 실패한다)가 그렇다. 새 저장소의 id가 달라, 키 지문이 같으면(둘 다 평문이거나 같은 키) 201 뒤 초기화가 `the location already holds another backup store`로 실패하고, 다르면 미리 보기가 400으로 막는다. 읽기 전용으로
    붙여 넘겨받거나 자리를 손으로 비우는 길은 있지만 의도한 차례인지 문서에서 찾지 못했다. 앵커 — `crates/orbivisor-store/src/store.rs::init`, `crates/orbivisor-api/src/backup_stores.rs::create_store`.
  - 의문: 저장소가 `failed`가 되면(다른 클러스터가 넘겨받음) 노드 보고에서 빠지므로 켜져 있던 `backup_store_unavailable`이 풀린다. 의도인지 확인하지 못했다. 앵커 — `crates/orbivisord/src/store_watch.rs::check_once`.
  - 의문: 암호화 저장소를 지우면 클러스터가 가진 주 키도 리소스와 함께 없어지는데 알리지 않는다. 남은 데이터를 다시 열려면 복구 키나 escrow가 있어야 한다. 지우기의 답에는 키가 없고 웹의 확인 글은 데이터가 남는다고만 적는다.
    등록된 백업이 없어야 지울 수 있으므로 닿는 범위는 클러스터가 모르는 스냅샷이 남은 저장소다. 앵커 — `crates/orbivisor-api/src/backup_stores.rs::delete_store`.
  - 의문: 바꾸기는 새 S3 자격 증명과 CA를 저장소에 닿아 보지 않고 200으로 받는다. 틀린 값이면 그때부터 저장소에 닿지 못하고, 다음 닿음 보고에서야 드러난다. 의도인지 문서에서 찾지 못했다. 앵커 —
    `crates/orbivisor-api/src/backup_stores.rs::patch_store`.
  - 의문: 지우기는 백업 작업의 `store`·`copy_to`가 그 저장소를 가리키는지 보지 않는다. 그 뒤 `store`가 가리킨 작업은 VM마다 `backup store "…" not found`로 거절되고, `copy_to`의 복사는 시작하지 않고 로그만 남긴다. 풀 지우기도 백업 작업을
    보지 않는다. 같은 이름의 새 저장소를 만들면 작업은 그리로 간다. 작업 쪽의 뒷일은 `backup-jobs`가 적는다. 앵커 — `crates/orbivisor-api/src/backup_stores.rs::delete_store`, `crates/orbivisor-api/src/backup_jobs.rs::dispatch`.
  - 의문: 요청 본문의 칸 타입이 틀리면 400의 오류 글은 본문 해석기의 글 그대로다. 해석기의 글에는 타입이 틀린 자리의 값이 담길 수 있으므로, 비밀을 틀린 자리에 적으면 그 값이 요청한 사람에게 되돌아갈 수 있다. 감사 설명에는
    처리기가 남긴 글만 들어간다. 모든 API가 같은 추출기를 쓰므로 이 저장소만의 일은 아니다. 앵커 — `crates/orbivisor-api/src/error.rs::Json`.
