# backup-copies

> 기준 main `439f0bb0` (2026-12-31) · 도메인 protection · 계보 계획 38, 41, 68, 177, 194 · 안내서 `docs/guide/backup.md#원격-복제dr`

## Purpose

이미 만든 백업의 사본을 다른 곳에 둔다. 저장소 백업을 같은 클러스터의 다른 백업 저장소로 복사하고, 옛 풀 백업을 저장소로 옮기고,
백업을 등록한 원격 클러스터로 보내거나 다른 클러스터가 보내는 사본을 받는다. 운영자는 API·CLI·웹으로 쓰고, 받는 쪽 API는 보통 보내는
클러스터의 복제 Task가 부른다.

## Requirements

### Requirement: 원격으로 보내기는 루트의 관리 권한이 든다

API는 `POST /backups/{key}/actions/replicate`에서 백업의 `backup.create`에 더해 루트의 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 폴더 사용자

- **GIVEN** 사용자가 자기 폴더 VM의 백업 `bk-a1`을 만들고 볼 수 있지만 루트의 `cluster.admin`은 없다
- **WHEN** `{"remote": "dr", "pool": "dr-bk"}`로 보내기를 부른다
- **THEN** 403 `forbidden`이다

### Requirement: 준비된 백업만 등록된 원격으로 보낸다

API는 보내기 요청의 원격이 등록되어 있고 백업이 `ready`이며 지우는 중이 아니고 백업을 읽을 노드가 있을 때만 Task `backup-replicate`를
만들어 202로 답해야 한다(SHALL).

#### Scenario: 없는 원격과 잘못된 이름

- **WHEN** 등록하지 않은 원격 `nope`이나 풀 이름 `Bad Pool`로 부른다
- **THEN** 차례로 404 `not_found`, 400 `invalid_request`다

#### Scenario: 준비되지 않은 백업

- **GIVEN** 백업의 `status.phase`가 `failed`다
- **WHEN** 보내기를 부른다
- **THEN** 409 `backup_not_ready`다

#### Scenario: 파일을 쓴 노드가 꺼져 있다

- **GIVEN** 공유가 아닌 풀의 백업이고 `status.node`의 노드가 오프라인이다
- **WHEN** 보내기를 부른다
- **THEN** 409 `node_offline`이다

#### Scenario: 낮은 버전의 노드가 있다

- **GIVEN** 클러스터에 이 빌드보다 낮은 버전의 노드가 있다
- **WHEN** 보내기를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 지우는 중인 백업

- **GIVEN** 백업을 지우는 Task가 끝나지 않았다
- **WHEN** 보내기를 부른다
- **THEN** 409 `backup_busy`다

### Requirement: 같은 체인은 같은 원격으로 한 번에 하나만 보낸다

API는 같은 전체 백업에서 시작한 체인의 어느 백업이든 같은 원격으로 보내는 Task가 끝나지 않았으면 보내기를 409 `backup_busy`로 거절해야
한다(SHALL).

#### Scenario: 자식이 복제 중이다

- **GIVEN** 전체 백업 `full`의 증분 `incr`을 원격 `dr`로 보내는 Task가 끝나지 않았다
- **WHEN** `full`이나 형제 증분 `sibling`을 `dr`로 보낸다
- **THEN** 409 `backup_busy`이고 문구는 복제 중인 `incr`의 이름과 원격 `dr`을 적는다

### Requirement: 풀 백업의 복제는 파일마다 해시를 맞춰 보고 끝낸다

복제 Task는 풀 백업의 디스크 파일과 UEFI 변수·TPM 상태 파일을 원격에 차례로 보내고, 원격이 받은 SHA-256과 크기가 보낸 것과 모두 같을
때만 완료를 청해 사본을 `ready`로 만들어야 한다(SHALL).

#### Scenario: 사본이 만들어진다

- **WHEN** 작업 `nightly`가 만든 백업 `web-nightly`를 operator 토큰의 원격으로 보낸다
- **THEN** 원격에 같은 이름과 같은 파일의 `ready` 백업이 생기고 `spec.origin`에 보낸 클러스터의 표시 이름과 고정 식별자(각각 없으면 최초 이름과 현재 CA 지문), 원본 id, 작업 이름 `nightly`가 있다
- **AND** 원본의 `status.replicas`에 그 원격과 풀의 항목이 `ready`와 사본 id로 적힌다

#### Scenario: 원격이 다른 해시를 답한다

- **WHEN** 파일을 받은 원격이 보낸 것과 다른 `sha256`을 돌려준다
- **THEN** Task는 `SHA-256`이 든 오류로 실패하고 완료를 청하지 않아 원격 사본은 `receiving`으로 남는다

#### Scenario: 원격이 파일을 내려 쓰는 동안

- **WHEN** 파일 하나를 다 보냈는데 원격이 아직 답하지 않는다
- **THEN** Task는 답을 120초까지 기다리고, 그래도 없으면 실패한다

### Requirement: 증분 백업은 체인을 앞에서부터 보낸다

복제 Task는 증분 백업을 보낼 때 원격의 모든 노드가 `incremental-replication`을 알리는지 본 다음, 전체 백업부터 차례로 사본이 `ready`로
적히지 않은 앞 백업과 대상 백업을 보내야 한다(SHALL).

#### Scenario: 체인을 처음 보낸다

- **GIVEN** `full` → `incr-1` → `incr-2` 체인의 사본이 원격에 없다
- **WHEN** `incr-2`를 보낸다
- **THEN** 사본 셋이 전체부터 차례로 생기고 각 증분 사본의 `status.parent`는 앞 사본의 id다

#### Scenario: 앞 백업이 이미 갔다

- **GIVEN** `full`과 `incr-1`의 사본이 `ready`로 적혀 있다
- **WHEN** `incr-2`를 다시 보낸다
- **THEN** 앞 두 백업은 원격에 묻지 않고 건너뛰어 그 기록이 바뀌지 않는다

#### Scenario: 증분 받기를 모르는 원격

- **GIVEN** 원격에 `incremental-replication`을 알리지 않은 위트니스가 있다
- **WHEN** 증분 백업을 보낸다
- **THEN** Task는 `remote cluster "dr" does not support incremental backups; upgrade it`로 실패하고 아무것도 보내지 않는다
- **AND** 전체 백업은 그대로 보낸다

#### Scenario: 이 클러스터에서 체인이 끊겼다

- **GIVEN** 증분의 앞 백업 하나가 지워졌거나 `ready`가 아니다
- **WHEN** 그 증분을 보낸다
- **THEN** Task는 원격에 묻기 전에 `backup chain is broken:`으로 시작하는 오류로 실패한다

### Requirement: 원격에 부모 사본이 없으면 체인을 한 번 더 확인하며 보낸다

복제 Task는 원격이 409 `replica_parent_missing`으로 거절하면 부모의 사본 기록을 `failed`로 바꾸고, `ready`로 적힌 앞 백업도 원격에 물어
가며 체인을 처음부터 한 번만 더 보내야 한다(SHALL).

#### Scenario: 원격에서 체인의 사본을 모두 지웠다

- **GIVEN** 체인 네 백업의 사본이 모두 `ready`로 적혀 있는데 원격에서는 지워졌다
- **WHEN** 마지막 증분을 보낸다
- **THEN** 한 Task가 네 사본을 모두 새로 보내고 성공한다

#### Scenario: 두 번째에도 거절된다

- **WHEN** 다시 본 체인에서도 원격이 부모 사본을 받아들이지 않는다
- **THEN** Task는 실패하고 체인 중간 백업의 기록은 `failed`와 `send the parent first`가 든 이유다
- **AND** 부모의 기록도 `failed`가 되지만 사본 id는 남는다

### Requirement: 다시 보내기는 원격에 있는 이 백업의 사본으로 이어 간다

복제 Task는 적어 둔 사본이나 원격이 409 `replica_exists`로 알린 사본이 이 백업의 것이면 새로 만들지 않고 이어 가고, 원격이 404로 답하면
새 사본으로 보내야 한다(SHALL).

#### Scenario: 원격의 공유 폴더 참조 제거

- **WHEN** 다른 클러스터에서 백업을 받는다
- **THEN** 수신한 VM 설정에서 공유 폴더 목록을 비운다. 재전송 시 원격 사본에 공유가 없으면 비교할 원본에서도 공유를 제외한다

#### Scenario: 받다 멈춘 사본

- **GIVEN** 원격에 같은 원본의 `receiving` 사본이 있고 파일 하나가 다른 내용으로, 하나가 반쯤 받은 채 남아 있다
- **WHEN** 다시 보낸다
- **THEN** 파일을 모두 다시 보내 덮고 그 사본이 `ready`가 되며 원격의 사본은 하나다

#### Scenario: 원격에서 지운 사본

- **GIVEN** 사본이 `ready`로 적혀 있지만 원격에서 지워졌다
- **WHEN** 다시 보낸다
- **THEN** 새 id의 사본이 `ready`로 생긴다

#### Scenario: 다른 백업이 같은 원본이라고 한다

- **GIVEN** 원격에 같은 원본 id를 적었지만 VM 메모리가 다른 백업이 있다
- **WHEN** 보낸다
- **THEN** Task는 `a different backup claims to be the copy of`가 든 오류로 실패하고 사본 기록은 `failed`다

#### Scenario: 수신 사본에 USB 참조가 없다

- **WHEN** USB를 참조하던 VM의 백업을 다시 보내며 기존 원격 사본과 스펙을 대조한다
- **THEN** 사본의 USB 목록이 비었다면 비교할 원본에서도 그 목록을 비운다. 다른 차이가 없으면 USB 누락만으로 다른 백업으로 판정하지 않는다

#### Scenario: 저장소 사본이 이미 준비됐다

- **GIVEN** 저장소 백업의 사본이 원격 저장소에 `ready`로 있다
- **WHEN** 같은 원격과 저장소로 다시 보낸다
- **THEN** 사본의 원본 id·저장소·상태만 맞춰 보고 청크를 묻거나 보내지 않은 채 성공한다

### Requirement: 이미 준비된 풀 사본은 적힌 해시로만 확인한다

복제 Task는 원격 사본이 이미 `ready`인 풀 백업이면 디스크마다 원본에 적힌 SHA-256과 사본에 적힌 SHA-256을 견줘 모두 같을 때만 보내지 않고
성공해야 한다(SHALL).

#### Scenario: 해시가 같다

- **GIVEN** 원본 디스크 파일이 없어졌지만 원본 기록에 SHA-256이 있다
- **WHEN** 같은 원격과 풀로 다시 보낸다
- **THEN** 파일을 읽지 않고 성공하고 기록의 `at`만 새로 적힌다

#### Scenario: 해시가 적히지 않은 옛 백업

- **WHEN** 원본 디스크의 `sha256`이 비어 있다
- **THEN** 원본 파일을 읽어 계산하고 원본 기록에 적은 뒤 견준다

#### Scenario: 해시가 다르다

- **WHEN** 사본에 적힌 해시가 원본과 다르다
- **THEN** Task는 원격에서 지우고 다시 보내라는 오류(`delete it there`)로 실패하고 원격 사본은 그대로다
- **AND** 원본의 사본 기록은 `ready`였어도 `failed`가 된다

### Requirement: 보내기의 결과는 원본의 사본 기록에 남는다

복제 Task는 실패하거나 중단되면 원본 `status.replicas`의 그 원격·풀 항목을 `failed`와 이유로 바꾸되, `ready` 사본이 원격에 없거나 이 백업과
다르다는 것을 알기 전에 실패한 것이면 `ready`로 두고 이유만 적어야 한다(SHALL).

#### Scenario: 원격에 닿지 못한다

- **WHEN** 처음 보내는데 원격에 닿지 못한다
- **THEN** 기록은 `failed`이고 `error`는 Task의 오류와 같으며 사본 id는 없다

#### Scenario: 준비된 사본을 확인하다 닿지 못한다

- **GIVEN** 기록이 `ready`다
- **WHEN** 다시 보내는데 원격에 닿지 못한다
- **THEN** Task는 실패하고 기록은 줄곧 `ready`이며 `error`와 `at`만 바뀐다

#### Scenario: 준비된 사본이 없어졌거나 다르다

- **GIVEN** 기록이 `ready`다
- **WHEN** 다시 보내는데 원격의 사본이 이 백업의 것이 아니거나 해시가 다르거나 사본에 해시가 없다
- **THEN** Task는 실패하고 기록은 `failed`와 이유가 된다
- **AND** 원격이 404로 답하면 기록이 먼저 `copying`이 되므로, 새로 보내다 실패해도 `failed`가 된다

#### Scenario: 보내는 중에 orbivisord가 다시 뜬다

- **GIVEN** 체인 중간 백업의 파일을 보내는 중이다
- **WHEN** 실행기가 멈췄다 다시 뜬다
- **THEN** Task는 `interrupted`로 시작하는 오류로 실패하고, 대상과 체인에서 `copying`이던 기록이 모두 `failed`와 그 이유가 된다
- **AND** `ready`이던 앞 백업의 기록은 그대로다

### Requirement: 암호화된 디스크의 풀 백업은 원격으로 보내지 않는다

복제 Task는 풀 백업의 디스크 가운데 `encryption`이 적힌 것이 있으면 원격에 아무것도 보내지 않고 실패해야 한다(SHALL).

#### Scenario: 암호화 볼륨의 풀 백업

- **WHEN** 암호화 볼륨을 쓰는 VM의 풀 백업을 원격으로 보낸다
- **THEN** 요청은 202이고 Task가 `pool backups of encrypted disks cannot be replicated to another cluster`로 시작하는 오류로 실패한다

### Requirement: 저장소 백업은 원격에 없는 청크만 보낸다

복제 Task는 저장소 백업을 보낼 때 요청의 `pool`을 원격 백업 저장소의 이름으로 쓰고, 청크 id를 4096개씩 물어 원격 저장소에 없는 청크만
보내야 한다(SHALL).

#### Scenario: 둘째 백업은 바뀐 청크만 간다

- **GIVEN** 청크 셋짜리 `web-1`의 사본이 원격 저장소 `dr`에 있고 `web-2`는 청크 하나만 다르다
- **WHEN** `web-2`를 `{"remote": "dr", "pool": "dr"}`로 보낸다
- **THEN** 원격 저장소의 청크 객체는 셋에서 넷이 되고 사본은 `ready`다

#### Scenario: 저장소를 모르는 원격

- **GIVEN** 원격에 `backup-store`를 알리지 않은 노드가 있다
- **WHEN** 저장소 백업을 보낸다
- **THEN** Task는 `does not support backup stores; upgrade it`가 든 오류로 실패한다

#### Scenario: 완료할 때 청크가 빠져 있다

- **WHEN** 원격이 완료를 409 `backup_incomplete`와 `details.chunks`로 거절한다
- **THEN** Task는 그 청크를 다시 보내고 완료를 다시 청하며, 세 번까지 해도 빠진 청크가 남으면 실패한다

### Requirement: 원본을 지우면 원격 사본도 지우기를 청한다

백업을 지우는 Task는 원본 파일을 지운 다음 `status.replicas`에 사본 id가 있는 항목마다 원격에 지우기를 청하고, 지우지 못한 사본이 있어도
원본을 지운 채 성공하며 그 까닭을 Task의 경고로 남겨야 한다(SHALL).

#### Scenario: 사본이 함께 지워진다

- **WHEN** 원격에 사본이 있는 백업을 지운다
- **THEN** Task는 경고 없이 성공하고 원격 사본도 없어진다
- **AND** 원격에서 이미 지운 사본(404)이나 `failed`로 적힌 사본도 같다

#### Scenario: 원격이 자식 사본을 아직 지우는 중이다

- **WHEN** 원격이 부모 사본 지우기를 409 `backup_in_use`로 거절한다
- **THEN** Task는 60초까지 다시 청한다

#### Scenario: 원격 사본이 잠겨 있다

- **GIVEN** 원격의 받는 풀에 잠금 정책이 있다
- **WHEN** 원본을 지운다
- **THEN** 원본은 지워지고 Task의 `error`에 `remote copies may be left`와 `locked on remote "dr" until`이 있으며 사본은 남는다

#### Scenario: 원본 파일을 지우지 못한다

- **WHEN** 원본 파일을 지우지 못해 Task가 실패한다
- **THEN** 원격에는 지우기를 청하지 않는다

#### Scenario: 기록만 지운다

- **GIVEN** 원본 파일을 쓴 노드가 없어져 파일을 지울 수 없다
- **WHEN** `DELETE /backups/{key}?force=true`로 지운다
- **THEN** 200이고 원본 기록만 없어지며, 원격에 지우기를 청하지 않아 원격 사본은 `ready`로 남는다

#### Scenario: 같은 클러스터의 사본

- **GIVEN** 백업을 다른 저장소로 복사했거나 저장소로 옮겼다
- **WHEN** 원본을 지운다
- **THEN** 복사하거나 옮겨 만든 백업은 지워지지 않는다

### Requirement: 사본 받기는 루트의 백업 권한이 든다

API는 `POST /backups/receive`, `PUT /backups/{key}/files/{file}`, `POST /backups/{key}/chunks/missing`, `PUT /backups/{key}/chunks/{id}`,
`POST /backups/{key}/actions/complete`에서 루트의 `backup.create`를 요구해야 한다(SHALL).

#### Scenario: viewer와 operator

- **WHEN** viewer가 받기·파일·완료를 부른다
- **THEN** 셋 다 403 `forbidden`이고, operator는 201과 200을 받는다

### Requirement: 받기는 출처를 적은 받는 중 백업을 만든다

API는 `POST /backups/receive`를 받아들이면 매니페스트의 VM·스펙·디스크·만든 시각과 요청의 `origin`으로 `receiving` 백업을 만들고
201로 그 `id`와 `name`을 답해야 한다(SHALL).

#### Scenario: 이름을 주지 않았다

- **WHEN** VM `web`의 2026-10-27 05:07:09 UTC 백업을 이름 없이 두 번(원본이 다르다) 받는다
- **THEN** 이름은 `web-20261027-050709`와 `web-20261027-050709-2`다
- **AND** `spec.job`은 비고, 공유가 아닌 풀이면 `status.node`는 요청을 받은 노드다

#### Scenario: 준 이름이 겹친다

- **WHEN** 이미 있는 이름 `copy`로 받기를 부른다
- **THEN** 거절하지 않고 `copy-2`로 만든다

### Requirement: 받기는 이 노드가 쓸 풀이나 저장소와 올바른 매니페스트만 받는다

API는 받을 백업 풀이나 백업 저장소를 요청을 받은 노드가 쓸 수 있고, 매니페스트가 이 노드가 읽는 꼴이고, 풀이면 디스크 파일이 들어갈 자리가
있을 때만 사본을 받아야 한다(SHALL).

#### Scenario: 백업 풀이 아니다

- **WHEN** 백업을 두지 않는 풀이나 없는 풀을 적는다
- **THEN** 400 `invalid_request`다

#### Scenario: 풀이 다른 노드에 있다

- **WHEN** 요청을 받은 노드에 없는 디렉터리 풀을 적는다
- **THEN** 409 `pool_not_on_node`이고 문구는 풀이 있는 노드의 URL로 등록하거나 NFS 풀을 쓰라고 한다

#### Scenario: 매니페스트가 어긋난다

- **WHEN** 부모 없이 버전 2이거나, 디스크 수가 VM 스펙과 다르거나, 둘째 디스크의 파일이 `disk1.qcow2`가 아니다
- **THEN** 400 `invalid_request`이고 백업을 만들지 않는다

#### Scenario: 자리가 모자란다

- **WHEN** 디스크 `stored_bytes`의 합이 풀의 남은 공간보다 크다
- **THEN** 507 `insufficient_storage`다

#### Scenario: 저장소로 받는 요청이 어긋난다

- **WHEN** `store`와 함께 `pool`이나 `parent`를 적거나, `config`가 없거나, 매니페스트의 버전·디스크 수·디스크 이름이 맞지 않거나, 없는 저장소를 적는다
- **THEN** 400 `invalid_request`다

#### Scenario: 받는 저장소에 쓸 수 없다

- **WHEN** 받는 저장소가 준비되지 않았거나 읽기 전용이다
- **THEN** 차례로 409 `store_not_ready`, 409 `store_read_only`다

### Requirement: 같은 원본의 사본은 풀이나 저장소마다 하나다

API는 같은 출처 식별자(`origin.ca_fingerprint`)와 원본 id의 사본이 같은 풀(저장소 사본이면 같은 저장소)에 이미 있으면 받기를 409 `replica_exists`로 거절하고
`details.backup`에 그 사본의 id를 담아야 한다(SHALL).

#### Scenario: 두 번 받는다

- **WHEN** 같은 매니페스트와 출처로 풀 `dr`에 두 번 받기를 부른다
- **THEN** 둘째는 409 `replica_exists`다
- **AND** 다른 풀 `dr2`나 식별자가 다른 출처로는 새 사본을 받는다

#### Scenario: 원본 클러스터가 CA를 교체했다

- **WHEN** 같은 풀에 같은 원본의 사본이 있는 상태에서 보낸 쪽의 CA만 바뀌고 `origin.ca_fingerprint`에 실린 고정 식별자는 그대로다
- **THEN** 같은 사본으로 보아 409 `replica_exists`다

### Requirement: 클러스터의 노드가 모르는 백업은 받지 않는다

API는 낮은 버전의 노드가 있거나 백업에 든 증분 부모·TPM·Secure Boot·게스트 에이전트·게스트 도구 설정, 또는 받는 백업 저장소를 모르는
노드가 있으면 받기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 낮은 버전의 노드

- **GIVEN** 이 빌드보다 낮은 버전의 위트니스가 있다
- **WHEN** 받기를 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 증분 받기를 모르는 노드

- **GIVEN** `incremental-replication`을 알리지 않은 노드가 있다
- **WHEN** `parent`를 담아 받기를 부른다
- **THEN** 409 `cluster_upgrading`이고, `parent`가 없는 전체 백업은 받는다

#### Scenario: TPM 상태가 든 백업

- **GIVEN** `vtpm`을 알리지 않은 노드가 있다
- **WHEN** `tpm_state`가 참인 백업을 받는다
- **THEN** 409 `cluster_upgrading`이고 TPM 상태를 버린 채 받지 않는다

#### Scenario: 게스트 도구와 저장소

- **GIVEN** `guest-tools`나 `backup-store`를 알리지 않은 노드가 있다
- **WHEN** 앞의 경우 게스트 도구 자동 설치나 에이전트 종류가 든 백업을, 뒤의 경우 `store`를 적어 받기를 부른다
- **THEN** 둘 다 409 `cluster_upgrading`이다

#### Scenario: 다른 클러스터가 보낸 컨테이너 백업

- **WHEN** `containers`를 모르는 노드가 있을 때 컨테이너 백업을 받거나, `container-vm`을 모르는 노드가 있을 때 강한 격리 백업을 받는다
- **THEN** 409 `cluster_upgrading`이다
- **AND** 기능을 모두 아는 경우에도 노드와 커널을 공유하는 컨테이너의 백업은 409 `container_unsupported`다

### Requirement: 받은 VM 스펙은 이 클러스터에 맞게 고쳐 적는다

API는 다른 클러스터에서 백업을 받을 때 VM 스펙의 폴더·로컬 복제 대상·무중단 이중화 설정을 항상 지우고, HA 세부 설정·배치·핫플러그 상한·설치 매체·템플릿 표시는
해당 기능을 모르는 노드가 있을 때만 지워야 한다(SHALL).

#### Scenario: 폴더와 복제 대상

- **WHEN** `folder`와 `replication`이 있는 스펙의 백업을 받는다
- **THEN** 사본의 `spec.vm_spec`에는 둘 다 없다

#### Scenario: HA 정책을 모르는 노드

- **GIVEN** `ha-placement`를 알리지 않은 노드가 있다
- **WHEN** `group`이 `g`인 HA 정책의 백업을 받는다
- **THEN** HA는 켠 채 정책 세부만 기본값이 된다

#### Scenario: 설치 매체를 모르는 노드

- **GIVEN** `install-media`를 알리지 않은 노드가 있다
- **WHEN** CD-ROM과 cloud-init이 있는 백업을 받는다
- **THEN** 둘을 버리고, 디스크에 부팅 순서가 없으면 첫 디스크의 `boot_order`가 1이 된다

#### Scenario: 앱 감시 모드를 모르는 노드

- **WHEN** 모든 노드가 `ha-placement`와 `fast-ha`를 알리지만 `guest-watch-app`을 알리지 않은 노드가 있는 곳에서 `ha.guest_watch.mode`가 `app`인 백업을 받는다
- **THEN** 감시 모드를 기본값 `agent`로 바꾸고 감시 시간은 남긴다

#### Scenario: 받는 쪽도 이중화를 지원한다

- **GIVEN** 받는 클러스터의 모든 노드가 `vm-ft`를 알린다
- **WHEN** `vm_spec.ft`에 보조 노드를 지정한 백업을 풀이나 백업 저장소로 받는다
- **THEN** 두 경우 모두 사본의 `spec.vm_spec`에 `ft`가 없다

### Requirement: 증분 사본은 맞는 부모 사본이 있을 때만 받는다

API는 증분 사본을 받기 시작할 때와 완료할 때 부모 사본이 `ready`이고 지우는 중이 아닌지, 시작할 때는 풀·출처·파일이 있는 노드도 맞는지
보고, 아니면 409 `replica_parent_missing`과 `details.parent`로 거절해야 한다(SHALL).

#### Scenario: 부모가 맞지 않는다

- **WHEN** 부모가 없거나, 다른 풀에 있거나, 받는 중이거나, 부모 사본의 출처 식별자가 다르거나 원본 id가 매니페스트의 `parent`와 맞지 않는다
- **THEN** 409 `replica_parent_missing`이고 `details.parent`는 요청한 id다

#### Scenario: 받는 사이 부모가 없어졌다

- **WHEN** 파일을 모두 받은 뒤 부모 사본이 없어지고 완료를 부른다
- **THEN** 409 `replica_parent_missing`이고 사본은 `receiving`으로 남는다

### Requirement: 파일은 매니페스트의 이름과 크기로만 받는다

API는 풀 사본의 `PUT /backups/{key}/files/{file}`에서 매니페스트의 디스크 파일과, `uefi_vars`가 참이면 `vars.fd`, `tpm_state`가 참이면
`tpm2-00.permall`만 받아, 다 받은 뒤 제 이름으로 바꾸고 200으로 받은 SHA-256과 크기를 답해야 한다(SHALL).

#### Scenario: 이름과 크기

- **WHEN** 매니페스트에 없는 `manifest.json`이나 크기가 다른 `disk0.qcow2`, 64 MiB를 넘는 `vars.fd`, 4 MiB를 넘는 `tpm2-00.permall`을 보낸다
- **THEN** 400 `invalid_request`다

#### Scenario: UEFI 변수가 없는 백업

- **GIVEN** 매니페스트의 `uefi_vars`가 거짓이다
- **WHEN** `vars.fd`를 보낸다
- **THEN** 400 `invalid_request`다

#### Scenario: 길이가 없다

- **WHEN** `Content-Length` 없이 보낸다
- **THEN** 411 `length_required`다

#### Scenario: 같은 파일을 겹쳐 보낸다

- **WHEN** `disk0.qcow2`를 받는 중에 같은 파일을 또 보낸다
- **THEN** 409 `backup_busy`이고, 끝난 뒤 다시 보내면 덮는다

#### Scenario: 보내다 멈춘다

- **WHEN** 본문 조각이 60초 넘게 오지 않는다
- **THEN** 400 `the upload stalled`이고 받던 것을 버리며 같은 파일을 곧바로 다시 받을 수 있다

#### Scenario: 다른 노드가 받는 사본

- **WHEN** `status.node`가 아닌 노드로 파일이나 완료를 보낸다
- **THEN** 409 `backup_on_other_node`다

### Requirement: 풀 사본은 모든 파일이 있을 때만 준비된다

API는 풀 사본의 완료 요청에서 모든 파일이 매니페스트의 크기로 있으면 이 클러스터의 id로 `manifest.json`을 쓰고 `ready`로 바꿔 200으로
답하고, 아니면 409 `backup_incomplete`와 `details.files`로 거절해야 한다(SHALL).

#### Scenario: 빠진 파일

- **GIVEN** `disk0.qcow2`만 받았다
- **WHEN** 완료를 부른다
- **THEN** 409이고 `details.files`는 `["disk1.qcow2", "vars.fd"]`다

#### Scenario: 다 받았다

- **WHEN** 모든 파일을 받고 완료를 부른다
- **THEN** 200이고 매니페스트의 `backup`은 사본의 id, 증분이면 `parent`는 부모 사본의 id다
- **AND** 그 뒤의 파일과 완료는 409 `backup_not_receiving`이다

#### Scenario: 지우는 중이다

- **WHEN** 지우는 Task가 끝나지 않은 사본의 완료를 부른다
- **THEN** 409 `backup_busy`다

### Requirement: 저장소 사본은 같은 키로 풀리는 것만 받는다

API는 `store`를 적은 받기에서 보내는 저장소와 받는 저장소의 키 지문이 같거나 둘 다 평문이 아니면 409 `store_key_mismatch`로 거절하고, 받은
청크와 블롭은 받는 저장소의 키로 풀어 맞춘 뒤에만 써야 한다(SHALL).

#### Scenario: 키가 다른 저장소

- **WHEN** 키가 다른 원격 저장소 `other`로 저장소 백업을 보낸다
- **THEN** 받기가 409 `store_key_mismatch`이고 복제 Task는 실패한다

#### Scenario: 청크 하나

- **WHEN** `PUT /backups/{key}/chunks/{id}`로 내용이 id와 맞지 않는 객체를 보낸다
- **THEN** 400이고, 맞는 객체면 204다

#### Scenario: 한 번에 묻는 청크 수

- **WHEN** `POST /backups/{key}/chunks/missing`에 id 4097개를 담는다
- **THEN** 400이고, 4096개까지는 200과 받는 저장소에 없는 id의 `missing`이다

#### Scenario: 저장소에 닿지 않는다

- **WHEN** 받는 노드가 저장소에 닿지 못한다
- **THEN** 503 `store_unavailable`이고, 그 노드가 저장소를 쓸 수 없는 노드면 409 `store_not_on_node`다

#### Scenario: 저장소 사본의 파일과 크기

- **WHEN** `disk{i}.fidx`·`config`와 백업에 있는 UEFI 변수·TPM 블롭이 아닌 파일, 4 MiB에 64바이트를 더한 것보다 큰 청크, 64 MiB에 64바이트를 더한 것보다 큰 블롭, 1 GiB보다 큰 인덱스를 보낸다
- **THEN** 모두 400이다. 인덱스의 한도는 블롭의 한도와 디스크 크기에 맞춘 값(4 MiB마다 32바이트에 4096바이트를 더함) 가운데 큰 쪽이고 1 GiB를 넘지 않는다

#### Scenario: 인덱스가 매니페스트와 다르다

- **WHEN** 인덱스의 가상 크기나 암호화 여부가 매니페스트·받는 저장소와 다르다
- **THEN** 400이고, 맞는 인덱스는 이 사본의 백업 id로 바꿔 쓴다

### Requirement: 저장소 사본은 청크가 모두 있을 때만 준비된다

API는 저장소 사본의 완료 요청에서 받는 저장소의 쓸기나 깨진 청크 옮기기와 겹치지 않게 기다린 다음, 인덱스가 가리키는 청크가 모두 있을
때만 매니페스트를 쓰고 `ready`로 바꿔야 한다(SHALL).

#### Scenario: 검증이 청크를 옮기는 중이다

- **GIVEN** 받는 저장소의 `status.quarantining`이 차 있다
- **WHEN** 완료를 부른다
- **THEN** 사본은 `receiving`으로 기다리고, 풀리면 `ready`가 되며 `status.received_at`은 받기를 마친 때다

#### Scenario: 오래 바쁘다

- **WHEN** 60초가 지나도 쓸기나 옮기기가 끝나지 않는다
- **THEN** 409 `store_busy`다

#### Scenario: 빠진 것이 있다

- **WHEN** 인덱스나 블롭, 또는 인덱스가 가리키는 청크가 없다
- **THEN** 409 `backup_incomplete`이고 `details.files`나 `details.chunks`에 빠진 것이 있다

### Requirement: 받은 때의 기록이 하루를 넘은 받는 중 사본은 지운다

리더의 정리 작업은 만든 지, 그리고 `status.received_at`부터 24시간이 넘은 `receiving` 백업을 파일과 함께 지워야 한다(SHALL).

#### Scenario: 보내던 클러스터가 사라졌다

- **GIVEN** 만든 지 25시간 된 `receiving` 백업에 받은 파일이 없다
- **WHEN** 정리 작업이 돈다
- **THEN** 지우는 Task가 그 백업과 디렉터리를 지운다
- **AND** 만든 지 이틀이어도 한 시간 전에 파일을 받은 백업은 남는다

### Requirement: 저장소 백업은 두 저장소를 함께 쓰는 노드에서 복사한다

API는 `POST /backups/{key}/actions/copy`에서 저장소의 `ready` 백업과 쓸 수 있는 다른 저장소를 받아, 두 저장소를 모두 쓸 수 있는 온라인
노드에서 도는 Task `backup-copy`를 만들어 202로 답해야 한다(SHALL).

#### Scenario: 같은 저장소나 풀 백업

- **WHEN** 백업이 든 저장소 `plain`을 대상으로 적거나 풀 백업을 복사한다
- **THEN** 400 `invalid_request`다

#### Scenario: 이미 복사했다

- **GIVEN** 저장소 `enc`에 이 백업을 복사한, `failed`가 아닌 백업이 있다
- **WHEN** `enc`로 다시 복사한다
- **THEN** 409 `backup_exists`다

#### Scenario: 대상이나 노드가 맞지 않는다

- **WHEN** 대상이 읽기 전용이거나, 준비되지 않았거나, 두 저장소를 함께 쓰는 온라인 노드가 없다
- **THEN** 차례로 409 `store_read_only`, 409 `store_not_ready`, 409 `no_node`다

#### Scenario: 원본이 준비되지 않았거나 쓰이는 중이다

- **WHEN** `ready`가 아닌 백업이나 지우는 중인 백업을 복사한다
- **THEN** 차례로 409 `backup_not_ready`, 409 `backup_busy`다
- **AND** 복원·원격 복제·검증 Task가 도는 백업의 복사는 202로 받는다

#### Scenario: 폴더 사용자가 복사하거나 옮긴다

- **GIVEN** 사용자가 자기 폴더 VM의 백업에 `backup.create`를 가졌고 루트 권한은 없다
- **WHEN** 그 백업의 복사나 옮기기를 부른다
- **THEN** 원격 보내기와 달리 202로 받고, 대상 저장소의 권한은 따로 보지 않는다

### Requirement: 풀 백업은 파일이 있는 노드에서 저장소로 옮긴다

API는 `POST /backups/{key}/actions/convert`에서 걸린 Task가 없는 풀의 `ready` 백업을 받아, 파일이 있는 노드가 대상 저장소를 쓸 수 있을 때만
Task `backup-convert`를 만들어 202로 답해야 한다(SHALL).

#### Scenario: 저장소 백업

- **WHEN** 이미 저장소에 있는 백업을 옮긴다
- **THEN** 400 `invalid_request`이고 문구는 copy를 쓰라고 한다

#### Scenario: 이미 옮겼거나 다른 일이 걸렸다

- **WHEN** 같은 저장소로 옮긴 백업이 있거나, 이 백업을 복원하거나 복제하는 Task가 끝나지 않았다
- **THEN** 차례로 409 `backup_exists`, 409 `backup_busy`다

#### Scenario: 노드가 저장소를 쓰지 못한다

- **WHEN** 백업 파일이 있는 노드가 대상 저장소를 쓸 수 없다
- **THEN** 409 `store_not_on_node`다

### Requirement: 복사와 옮기기는 원본을 남기고 새 백업을 만든다

복사·옮기기 Task는 원본의 VM·VM 스펙·작업·레이블·만든 시각을 가진 새 백업을 `spec.source`에 원본 id와 `copy`나 `convert`를 적어 만들고
원본은 그대로 두어야 한다(SHALL).

#### Scenario: 키가 다른 저장소로 복사

- **GIVEN** 평문 저장소 `plain`의 `web-1`은 데이터 청크 둘과 빈 청크 하나다
- **WHEN** 암호화 저장소 `enc`로 복사한다
- **THEN** 새 백업은 `ready`이고 `store_stats.new_chunks`는 2, `zero_chunks`는 1이며 `enc`의 키로 읽은 내용이 원본과 같다
- **AND** 이름은 `web-1-enc`다(겹치면 `web-1-enc2`)

#### Scenario: 풀 백업을 옮긴다

- **WHEN** 풀 백업 `old`를 저장소 `st`로 옮긴다
- **THEN** 같은 `created_at`의 `old-st`가 `ready`로 생기고 `old`는 `ready`로 남는다
- **AND** 증분 백업이면 체인을 이어 읽어 새 백업 하나로 쓴다

#### Scenario: 쓰다가 실패한다

- **WHEN** 새 백업을 만든 뒤 Task가 실패하거나 orbivisord가 다시 떠 끊긴다
- **THEN** 새 백업은 `failed`와 이유가 되고 저장소에 쓴 스냅샷 객체는 지워지며, 같은 저장소로 다시 시도할 수 있다

#### Scenario: 원본의 상태는 물려받지 않는다

- **GIVEN** 원본에 손 잠금, 검증 결과, 원격 사본 기록이 있다
- **WHEN** 복사하거나 옮긴다
- **THEN** 새 백업의 `status`에는 `locked_until`·`verify`·`replicas`가 없다

### Requirement: 작업의 사본은 리더가 간격마다 만든다

리더의 스케줄러는 `[backup] tick_secs`(기본 60초)마다 켜 둔 작업의 `ready` 백업 가운데 보존 규칙이 지우지 않을 것을 만든 차례로 보아, `replicate`의
원격·풀이나 `copy_to.store`에 사본이 없으면 `backup-replicate`나 `backup-copy` Task를 만들고, `failed`로 적힌 사본은 실행마다 한 번 다시 해야
한다(SHALL).

#### Scenario: 켜기 전에 만든 백업

- **GIVEN** 작업 `nightly`가 만든 `ready` 백업 `web-old`·`web-new`와 손으로 만든 `web-manual`이 있다
- **WHEN** `nightly`에 `replicate`를 켠다
- **THEN** `web-old`, `web-new`의 차례로 사본이 `ready`가 되고 `web-manual`은 보내지 않는다

#### Scenario: 저장소로 복사한다

- **GIVEN** 저장소 `local`로 백업하고 `copy_to.store`가 `s3`인 작업의 `ready` 백업 `a`·`b`가 있고, `a`의 사본만 `s3`에 있다
- **WHEN** 스케줄러가 돈다
- **THEN** `b`의 복사 Task만 만들고, 그 Task가 끝나지 않은 동안에는 다시 만들지 않는다

#### Scenario: 실패한 사본

- **GIVEN** 사본 하나는 마지막 실행을 시작하기 1초 전에, 하나는 1초 뒤에 `failed`로 적혔다
- **WHEN** 스케줄러가 돈다
- **THEN** 앞의 것만 다시 보내거나 복사하고, 뒤의 것은 다음 실행이 시작될 때까지 그대로 둔다

#### Scenario: 준비된 사본

- **WHEN** 새 실행이 시작됐고 원격 사본의 기록이 그 전의 `ready`다
- **THEN** 복제 Task를 한 번 만들어 원격에 있는지 확인하고, 원격에서 지운 사본이면 다시 보낸다
- **AND** `copy_to`의 `ready` 사본은 다시 확인하지 않는다

#### Scenario: 원격 복제의 동시 수

- **GIVEN** `[backup] max_concurrent`가 2다
- **WHEN** 노드 하나에 보낼 백업이 셋 있다
- **THEN** 그 노드에는 복제 Task를 한 번에 하나만 만들고, 그 노드의 백업·저장소 복사 Task가 이미 둘이면 만들지 않는다

#### Scenario: 만들지 않는 때

- **WHEN** 작업을 꺼 두었다
- **THEN** 보내지도 복사하지도 않는다
- **AND** 이 빌드보다 낮은 버전의 노드가 있으면 켜 둔 작업도 원격 복제 Task를 만들지 않고 모두 올라온 뒤에 만든다

### Requirement: CLI는 세 명령으로 사본을 만든다

CLI는 `backup replicate`와 `backup copy`에서 Task를 만들고 `--wait`가 있을 때만 끝날 때까지 기다리며, `backup convert`에서는 늘 기다려야
한다(SHALL).

#### Scenario: 기다리지 않는 복제

- **WHEN** `backup replicate web-1 --remote dr --pool bk`를 돌린다
- **THEN** `{"remote": "dr", "pool": "bk"}`를 보내고 Task id와 `orbivisorctl task get`으로 따라가는 방법을 찍고 끝난다

#### Scenario: 풀 전체를 옮긴다

- **WHEN** `backup convert --all-in-pool bk --store st`를 돌린다
- **THEN** 풀 `bk`의 `ready` 백업을 만든 차례로 하나씩 옮기고 이미 옮긴 것은 건너뛴다
- **AND** 실패한 백업이 있어도 나머지를 계속하고, 끝에 실패한 수를 알리며 오류로 끝난다

### Requirement: 웹은 받을 수 있는 대상만 고르게 한다

웹 화면은 복사·옮기기 대상으로 준비됐고 읽기 전용이 아닌 저장소만 보이고, 저장소 백업을 원격으로 보낼 때 키 지문이 다른 원격 저장소는
고를 수 없게 보여야 한다(SHALL).

#### Scenario: 키가 다른 원격 저장소

- **GIVEN** 원격에 같은 키의 저장소와 다른 키의 저장소가 있다
- **WHEN** 저장소 백업의 복제 대화상자에서 그 원격을 고른다
- **THEN** 다른 키의 저장소는 고를 수 없는 항목으로 보인다

#### Scenario: 관리 권한이 없다

- **WHEN** 루트의 `cluster.admin`이 없는 사용자가 백업 표의 동작을 연다
- **THEN** 원격으로 복제 항목이 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 원격으로 보내기는 루트의 관리 권한이 든다 | `crates/orbivisor-api/src/backups.rs::replicate_backup` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/permissions.rs::replica_pools_remote_backups_and_shared_pools_are_checked` | 시험 |
| 준비된 백업만 등록된 원격으로 보낸다 | `crates/orbivisor-api/src/backups.rs::replicate_backup` `crates/orbivisor-api/src/backups.rs::start_backup_replicate` `crates/orbivisor-api/src/backups.rs::replicate_node` `crates/orbivisor-api/src/backups.rs::files_node` `crates/orbivisor-api/src/backups.rs::backup_tasks` | `crates/orbivisor-api/tests/backup_replicate.rs::replicate_requests_are_checked` | 시험 |
| 같은 체인은 같은 원격으로 한 번에 하나만 보낸다 | `crates/orbivisor-api/src/backups.rs::start_backup_replicate` `crates/orbivisor-api/src/backups.rs::chain_root` | `crates/orbivisor-api/tests/backup_replicate.rs::a_chain_being_replicated_is_busy` | 시험 |
| 풀 백업의 복제는 파일마다 해시를 맞춰 보고 끝낸다 | `crates/orbivisor-api/src/tasks/replicate.rs::send` `crates/orbivisor-api/src/tasks/replicate.rs::send_file` `crates/orbivisor-api/src/tasks/replicate.rs::origin` `crates/orbivisor-api/src/tasks/replicate.rs::FILE_ANSWER_TIMEOUT` `crates/orbivisor-types/src/cluster.rs::shown_name` | `crates/orbivisor-api/tests/backup_replicate.rs::replication_makes_a_ready_copy_on_the_remote` `crates/orbivisor-api/tests/backup_replicate.rs::a_different_hash_from_the_remote_fails_the_copy` | 시험 |
| 증분 백업은 체인을 앞에서부터 보낸다 | `crates/orbivisor-api/src/tasks/replicate.rs::replicate_chain` `crates/orbivisor-api/src/tasks/replicate.rs::read_chain` `crates/orbivisor-api/src/tasks/replicate.rs::check_remote_features` | `crates/orbivisor-api/tests/backup_replicate.rs::an_incremental_backup_is_replicated_with_its_chain` `crates/orbivisor-api/tests/backup_replicate.rs::incremental_backups_need_a_remote_that_knows_them` | 시험 |
| 원격에 부모 사본이 없으면 체인을 한 번 더 확인하며 보낸다 | `crates/orbivisor-api/src/tasks/replicate.rs::replicate` `crates/orbivisor-api/src/tasks/replicate.rs::replicate_chain` `crates/orbivisor-api/src/tasks/replicate.rs::fail_missing` | `crates/orbivisor-api/tests/backup_replicate.rs::a_missing_parent_copy_is_sent_again` `crates/orbivisor-api/tests/backup_replicate.rs::a_middle_backup_that_cannot_be_sent_is_failed` `crates/orbivisor-api/tests/backup_replicate.rs::a_missing_parent_copy_at_completion_is_retried` | 시험 |
| 다시 보내기는 원격에 있는 이 백업의 사본으로 이어 간다 | `crates/orbivisor-api/src/tasks/replicate.rs::expected_spec` `crates/orbivisor-api/src/tasks/replicate.rs::send` `crates/orbivisor-api/src/tasks/replicate.rs::send_store` `crates/orbivisor-api/src/tasks/replicate.rs::check_copy` `crates/orbivisor-api/src/backup_receive.rs::adapt_spec` | `crates/orbivisor-api/tests/backup_replicate.rs::replicating_again_continues_with_the_existing_copy` `crates/orbivisor-api/tests/backup_replicate.rs::a_copy_deleted_on_the_remote_is_sent_again` `crates/orbivisor-api/tests/backup_replicate.rs::a_different_backup_claiming_the_origin_fails_the_copy` | 시험 |
| 이미 준비된 풀 사본은 적힌 해시로만 확인한다 | `crates/orbivisor-api/src/tasks/replicate.rs::same_files` `crates/orbivisor-api/src/tasks/replicate.rs::record_hash` | `crates/orbivisor-api/tests/backup_replicate.rs::a_ready_copy_is_checked_by_the_recorded_hashes` `crates/orbivisor-api/tests/backup_replicate.rs::replicating_again_continues_with_the_existing_copy` | 시험 |
| 보내기의 결과는 원본의 사본 기록에 남는다 | `crates/orbivisor-api/src/tasks/replicate.rs::discard` `crates/orbivisor-api/src/tasks/replicate.rs::discard_chain` `crates/orbivisor-api/src/tasks/replicate.rs::replicate_one` `crates/orbivisor-api/src/tasks/replicate.rs::mismatch` | `crates/orbivisor-api/tests/backup_replicate.rs::an_unreachable_remote_fails_the_copy` `crates/orbivisor-api/tests/backup_replicate.rs::checking_a_ready_copy_keeps_it_ready` `crates/orbivisor-api/tests/backup_replicate.rs::an_interrupted_task_fails_the_copying_records_of_its_chain` `crates/orbivisor-api/tests/backup_replicate.rs::replicating_again_continues_with_the_existing_copy` | 시험 |
| 암호화된 디스크의 풀 백업은 원격으로 보내지 않는다 | `crates/orbivisor-api/src/tasks/replicate.rs::replicate` | — | 코드 |
| 저장소 백업은 원격에 없는 청크만 보낸다 | `crates/orbivisor-api/src/tasks/replicate.rs::replicate_store` `crates/orbivisor-api/src/tasks/replicate.rs::send_store` `crates/orbivisor-api/src/tasks/replicate.rs::send_chunks` `crates/orbivisor-api/src/backup_receive.rs::MISSING_BATCH` | `crates/orbivisor-api/tests/backup_stores.rs::store_backups_replicate_only_missing_chunks` | 시험 |
| 원본을 지우면 원격 사본도 지우기를 청한다 | `crates/orbivisor-api/src/tasks/replicate.rs::delete_copies` `crates/orbivisor-api/src/tasks/replicate.rs::delete_copy` `crates/orbivisor-api/src/tasks/backup_store.rs::delete` `crates/orbivisor-api/src/backups.rs::delete_backup` | `crates/orbivisor-api/tests/backup_replicate.rs::deleting_a_backup_deletes_its_remote_copy` `crates/orbivisor-api/tests/backup_replicate.rs::deleting_a_chain_waits_for_the_child_copy_on_the_remote` `crates/orbivisor-api/tests/backup_replicate.rs::deleting_a_backup_deletes_a_failed_copy_too` `crates/orbivisor-api/tests/backup_replicate.rs::remote_copies_are_deleted_after_the_local_files` `crates/orbivisor-api/tests/backup_replicate.rs::a_locked_copy_on_the_remote_outlives_its_source` `crates/orbivisor-api/tests/backup_replicate.rs::force_deleting_leaves_the_remote_copy` | 시험 |
| 사본 받기는 루트의 백업 권한이 든다 | `crates/orbivisor-api/src/backup_receive.rs::receive_backup` `crates/orbivisor-api/src/backup_receive.rs::put_backup_file` `crates/orbivisor-api/src/backup_receive.rs::missing_chunks` `crates/orbivisor-api/src/backup_receive.rs::put_chunk` `crates/orbivisor-api/src/backup_receive.rs::complete_backup` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/backup_receive.rs::receiving_needs_backup_write` | 시험 |
| 받기는 출처를 적은 받는 중 백업을 만든다 | `crates/orbivisor-api/src/backup_receive.rs::receive_backup` `crates/orbivisor-api/src/backup_receive.rs::free_name` | `crates/orbivisor-api/tests/backup_receive.rs::receive_records_a_receiving_backup_with_its_origin` | 시험 |
| 받기는 이 노드가 쓸 풀이나 저장소와 올바른 매니페스트만 받는다 | `crates/orbivisor-api/src/backup_receive.rs::receive_backup` `crates/orbivisor-api/src/backup_receive.rs::pool_root` `crates/orbivisor-api/src/backup_receive.rs::check_manifest` `crates/orbivisor-api/src/backup_receive.rs::check_space` `crates/orbivisor-api/src/backup_receive.rs::receive_store` `crates/orbivisor-api/src/backups.rs::check_store` | `crates/orbivisor-api/tests/backup_receive.rs::receive_checks_the_pool_and_the_manifest` `crates/orbivisor-api/tests/backup_receive.rs::sizes_are_limited_by_the_manifest_and_the_pool` | 시험 |
| 같은 원본의 사본은 풀이나 저장소마다 하나다 | `crates/orbivisor-api/src/backup_receive.rs::receive_backup` `crates/orbivisor-api/src/backup_receive.rs::receive_store` `crates/orbivisor-api/src/tasks/replicate.rs::origin` | `crates/orbivisor-api/tests/backup_receive.rs::a_second_copy_of_the_same_origin_is_refused` | 시험 |
| 클러스터의 노드가 모르는 백업은 받지 않는다 | `crates/orbivisor-api/src/backup_receive.rs::receive_backup` `crates/orbivisor-api/src/backup_receive.rs::adapt_spec` `crates/orbivisor-api/src/cluster.rs::require_current` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/backup_receive.rs::receive_store` `crates/orbivisor-api/src/containers.rs::require_containers` | `crates/orbivisor-api/tests/backup_receive.rs::receive_waits_for_every_node_to_run_this_build` `crates/orbivisor-api/tests/backup_receive.rs::incremental_copies_wait_for_every_node_to_know_incremental_replication` `crates/orbivisor-api/tests/backup_receive.rs::tpm_backups_wait_for_vtpm_and_keep_the_tpm_state` `crates/orbivisor-api/tests/containers.rs::containers_are_not_received_from_other_clusters` | 시험 |
| 받은 VM 스펙은 이 클러스터에 맞게 고쳐 적는다 | `crates/orbivisor-api/src/backup_receive.rs::adapt_spec` `crates/orbivisor-api/src/backup_receive.rs::drop_install_media` `crates/orbivisor-api/src/backup_receive.rs::drop_templates` `crates/orbivisor-types/src/vm.rs::GuestWatchMode` `crates/orbivisor-api/src/backup_receive.rs::receive_backup` `crates/orbivisor-api/src/backup_receive.rs::receive_store` | `crates/orbivisor-api/tests/backup_receive.rs::the_folder_of_the_sending_cluster_is_dropped` `crates/orbivisor-api/tests/backup_receive.rs::received_copies_drop_the_replication_targets` `crates/orbivisor-api/tests/backup_receive.rs::an_ha_policy_object_is_kept_only_when_every_node_knows_it` `crates/orbivisor-api/tests/backup_receive.rs::install_media_is_kept_only_when_every_node_knows_it` | 시험 |
| 증분 사본은 맞는 부모 사본이 있을 때만 받는다 | `crates/orbivisor-api/src/backup_receive.rs::check_parent_copy` `crates/orbivisor-api/src/backup_receive.rs::complete_backup` | `crates/orbivisor-api/tests/backup_receive.rs::an_incremental_copy_needs_a_matching_parent_copy` `crates/orbivisor-api/tests/backup_receive.rs::completing_an_incremental_copy_checks_its_parent_copy_again` | 시험 |
| 파일은 매니페스트의 이름과 크기로만 받는다 | `crates/orbivisor-api/src/backup_receive.rs::put_backup_file` `crates/orbivisor-api/src/backup_receive.rs::receive_file` `crates/orbivisor-api/src/backup_receive.rs::ReceivingFile` `crates/orbivisor-api/src/backup_receive.rs::receiving_dir` `crates/orbivisor-api/src/state.rs::receive_idle_timeout` `crates/orbivisor-api/src/backup_receive.rs::expected_files` | `crates/orbivisor-api/tests/backup_receive.rs::files_are_hashed_and_overwritten_and_limited_to_the_manifest` `crates/orbivisor-api/tests/backup_receive.rs::sizes_are_limited_by_the_manifest_and_the_pool` `crates/orbivisor-api/tests/backup_receive.rs::the_same_file_is_received_once_at_a_time` `crates/orbivisor-api/tests/backup_receive.rs::a_stalled_upload_is_cut_off` `crates/orbivisor-api/tests/backup_receive.rs::files_of_a_backup_on_another_node_are_refused` | 시험 |
| 풀 사본은 모든 파일이 있을 때만 준비된다 | `crates/orbivisor-api/src/backup_receive.rs::complete_backup` `crates/orbivisor-api/src/backups.rs::check_not_deleting` | `crates/orbivisor-api/tests/backup_receive.rs::complete_needs_every_file_and_writes_the_manifest_with_the_local_id` `crates/orbivisor-api/tests/backup_receive.rs::a_backup_being_deleted_is_not_completed` `crates/orbivisor-api/tests/backup_receive.rs::an_incremental_copy_records_its_parent_copy` | 시험 |
| 저장소 사본은 같은 키로 풀리는 것만 받는다 | `crates/orbivisor-api/src/backup_receive.rs::receive_store` `crates/orbivisor-api/src/backup_receive.rs::put_store_file` `crates/orbivisor-api/src/backup_receive.rs::put_chunk` `crates/orbivisor-api/src/backup_receive.rs::missing_chunks` `crates/orbivisor-api/src/backup_receive.rs::open_store_here` `crates/orbivisor-store/src/store.rs::put_chunk_object` `crates/orbivisor-api/src/backup_receive.rs::expected_store_files` `crates/orbivisor-api/src/backup_receive.rs::index_limit` `crates/orbivisor-api/src/backup_receive.rs::MAX_CHUNK_OBJECT` `crates/orbivisor-store/src/store.rs::put_blob_object` | `crates/orbivisor-api/tests/backup_stores.rs::store_backups_replicate_only_missing_chunks` `crates/orbivisor-store/src/store.rs::raw_objects_copy_between_stores_with_the_same_key` | 시험 |
| 저장소 사본은 청크가 모두 있을 때만 준비된다 | `crates/orbivisor-api/src/backup_receive.rs::complete_store` `crates/orbivisor-api/src/backup_receive.rs::COMMIT_WAIT` | — | 코드 |
| 받은 때의 기록이 하루를 넘은 받는 중 사본은 지운다 | `crates/orbivisor-api/src/janitor.rs::stale_receiving` | `crates/orbivisor-api/src/janitor.rs::backups_receiving_for_too_long_are_deleted_once` `crates/orbivisor-api/tests/janitor.rs::backups_left_receiving_are_deleted_with_their_files` | 시험 |
| 저장소 백업은 두 저장소를 함께 쓰는 노드에서 복사한다 | `crates/orbivisor-api/src/backups.rs::copy_backup` `crates/orbivisor-api/src/backups.rs::start_backup_copy` `crates/orbivisor-api/src/backups.rs::check_no_copy` `crates/orbivisor-api/src/backups.rs::check_store` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/backup_stores.rs::store_backup_requests_copy_and_cancel` | 시험 |
| 풀 백업은 파일이 있는 노드에서 저장소로 옮긴다 | `crates/orbivisor-api/src/backups.rs::convert_backup` `crates/orbivisor-api/src/backups.rs::check_backup_idle` `crates/orbivisor-api/src/backups.rs::check_no_copy` `crates/orbivisor-api/src/backups.rs::check_store_on` | — | 코드 |
| 복사와 옮기기는 원본을 남기고 새 백업을 만든다 | `crates/orbivisor-api/src/tasks/backup_store.rs::copy` `crates/orbivisor-api/src/tasks/backup_store.rs::convert` `crates/orbivisor-api/src/tasks/backup_store.rs::copy_name` `crates/orbivisor-api/src/tasks/backup_store.rs::convert_name` `crates/orbivisor-api/src/tasks/backup_store.rs::discard_copy` `crates/orbivisor-api/src/tasks/backup_store.rs::discard_convert` `crates/orbivisor-api/src/tasks/backup_store.rs::discard` `crates/orbivisor-api/src/tasks/backup_store.rs::mark_backup` | `crates/orbivisor-api/tests/backup_stores.rs::store_backup_requests_copy_and_cancel` `crates/orbivisor-api/tests/backup_store_tasks.rs::an_old_pool_backup_moves_to_the_store` | 시험 |
| 작업의 사본은 리더가 간격마다 만든다 | `crates/orbivisor-api/src/backup_jobs.rs::tick` `crates/orbivisor-api/src/backup_jobs.rs::replicate` `crates/orbivisor-api/src/backup_jobs.rs::to_replicate` `crates/orbivisor-api/src/backup_jobs.rs::copy` `crates/orbivisor-api/src/backup_jobs.rs::to_copy` `crates/orbivisor-api/src/backup_jobs.rs::occupies` | `crates/orbivisor-api/tests/backup_replicate.rs::a_job_replicates_its_backups_and_pruning_deletes_the_copies` `crates/orbivisor-api/tests/backup_replicate.rs::a_job_retries_copies_that_failed_before_its_last_run` `crates/orbivisor-api/src/backup_jobs.rs::replication_picks_ready_backups_without_a_copy_and_retries_failures_once_a_run` `crates/orbivisor-api/src/backup_jobs.rs::copies_pick_backups_without_a_copy_and_keep_their_own_retention` | 시험 |
| CLI는 세 명령으로 사본을 만든다 | `crates/orbivisorctl/src/cli.rs::backup_replicate` `crates/orbivisorctl/src/backup_store.rs::backup_copy` `crates/orbivisorctl/src/backup_store.rs::backup_convert` | — | 코드 |
| 웹은 받을 수 있는 대상만 고르게 한다 | `web/src/backups/BackupTable.tsx::BackupTable` `web/src/backups/RemoteTargetFields.tsx::RemoteTargetFields` | `web/src/backups/storeReplicate.test.tsx` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 원격의 공유 폴더 참조 제거 조건을 반영했다. 해당 경계는 코드 대조다.

- 계보: 계획 38(원격 복제, `docs/superpowers/specs/2026-11-06-enterprise-design.md`), 계획 41(증분 복제), 계획 68(저장소 사본,
  `docs/superpowers/specs/2026-11-23-backup-store2-design.md` §12.2·§12.4·§12.5). 설계는 이 절들과 엔터프라이즈 설계 §6, 증분 백업 설계
  (`docs/superpowers/specs/2026-11-09-incremental-backup-design.md`) §4·§9를 읽었고 계획 문서는 통독하지 않았다. 증분 설계 §4가 코드와 다른 셋(부모 기록 지우기, 원격 기능 이름, 진행
  메시지)은 같은 문서 §9가 바로잡아 차이로 세지 않았다. 안내서의 원격 복제·저장소 복제·옮기기 절과 설계 문서 셋에서 실제 장비로 확인하지 못했다는 표시는 찾지 못했다.
- 문서와 코드의 차이:
  - `docs/guide/backup.md` 원격 복제(DR)의 받기 API, 엔터프라이즈 설계 §6.1 — 받는 파일은 매니페스트의 디스크 파일과 `vars.fd`뿐이라고 적었지만 코드는 TPM 상태가 있으면
    `tpm2-00.permall`(4 MiB까지)도 받고 완료 때 있어야 한다. `crates/orbivisor-api/src/backup_receive.rs::expected_files`
  - 같은 절은 받기 요청의 `store`·`config`와 청크 경로 둘을 적지 않았다. `crates/orbivisor-api/src/backup_receive.rs::receive_store`
  - 설계 §12.4 — 암호화 저장소가 받는 청크는 풀지 않고 형식과 크기만 본다고 적었지만 코드는 받는 키로 풀어 id를 맞춘다(안내서는 코드와 같다).
    `crates/orbivisor-store/src/store.rs::put_chunk_object`
  - 설계 §12.5 — 키가 같으면 객체를 그대로 옮긴다고 적었지만 코드는 키와 관계없이 원본을 NBD로 읽어 다시 쓴다(있는 청크는 올리지 않는다).
    같은 문서 §18의 스테이지 6 보고는 코드와 같다. `crates/orbivisor-api/src/tasks/backup_store.rs::copy`
  - 설계 §12.4 — 받는 쪽이 이름으로 풀인지 저장소인지 가린다고 적었지만 보내는 쪽이 원본의 종류에 따라 `pool`이나 `store` 칸을 골라 보낸다.
    `crates/orbivisor-api/src/tasks/replicate.rs::send_store`, `crates/orbivisor-api/src/backup_receive.rs::receive_backup`
  - 설계 §12.4 — 받은 사본은 `pending`으로 시작한다고 적었지만 `receiving`으로 시작한다. `crates/orbivisor-api/src/backup_receive.rs::receive_store`
  - 설계 §12.2 — CLI와 웹이 원본 지우기를 따로 묻는다고 적었지만 묻지 않는다. CLI는 원본이 남았다고 찍고 웹은 대화상자 설명으로 알린다.
    `crates/orbivisorctl/src/backup_store.rs::backup_convert`, `web/src/backups/BackupTable.tsx`
  - 엔터프라이즈 설계 §6.2·§6.6 — 손으로 보내기는 백업 쓰기 권한이면 된다고 적었지만 루트의 `cluster.admin`도 든다(안내서는 코드와 같다).
    `crates/orbivisor-api/src/backups.rs::replicate_backup`
- 시험이 없는 시나리오(코드로만 확인):
  - 보내기: 지우는 중인 백업, 이 클러스터에서 끊긴 체인, 이미 준비된 저장소 사본, 준비된 사본이 없어진 뒤 새로 보내다 실패하는 것.
  - 원본 지우기: `backup_in_use`를 다시 청하는 60초의 한도(시험은 거절된 뒤 성공하는 것만 본다), 같은 클러스터의 사본이 남는 것.
  - 작업의 사본: 스케줄러가 복사 Task를 실제로 만드는 것(시험은 고르기만 본다), 노드마다 복제 Task 하나와 `max_concurrent`, 꺼 둔 작업, 낮은 버전의 노드.
  - 풀 백업의 복제: 답을 120초까지 기다리는 것. 저장소 백업의 복제: `backup-store`를 모르는 원격, 완료 때 빠진 청크 다시 보내기.
  - 사본 받기의 권한: 청크 경로 둘, 폴더에서만 `backup.create`를 가진 사용자의 거절. 같은 원본의 사본: 저장소 쪽. 노드가 모르는 백업: Secure Boot, 게스트 에이전트, 게스트 도구, `backup-store`.
  - 받은 VM 스펙에서 이중화 설정을 지우는 두 경로와 앱 감시 모드를 `agent`로 바꾸는 경우는 코드로 확인했다.
  - 저장소로 받기: 어긋난 요청의 400, 409 `store_not_ready`·`store_read_only`.
  - 저장소 사본: 청크 하나의 400과 204라는 상태 코드(다른 키나 깨진 객체를 거절하는 것은 저장소의 단위 시험이 있다), 4097개의 400, 503과 409
    `store_not_on_node`, 파일 이름과 크기의 400, 매니페스트와 다른 인덱스의 400(한도의 셈은 `index_limits_follow_the_disk_size`가 본다).
  - 받는 60초 쉼 한도의 값(시험은 줄인 값을 쓴다).
  - 저장소 복사: 읽기 전용·준비되지 않은 대상, `no_node`, 풀 백업의 400, 준비되지 않았거나 쓰이는 중인 원본, 폴더 사용자의 권한. 물려받지 않는 상태. 복사·옮기기: 이름 `web-1-enc`, 증분 체인 옮기기, 실패 뒤 정리.
  - 웹: 복제 항목이 없는 경우, 옮기기 대상 거르기.
- 다루지 않는 것:
  - 백업 만들기·지우기 API와 백업의 상태 — `backups`. 복원 — `backup-restore`. 라이브 복원 — `live-restore`. 잠금과 받은 때부터 세는 기간 — `backup-locks`.
  - 저장소 만들기와 키 — `backup-stores`, GC·검증·쓰기 잠금 — `backup-store-upkeep`, 읽기 전용으로 붙여 읽기와 넘겨받기 — `backup-store-dr`.
  - 백업 작업의 `replicate`·`copy_to` 칸의 검사와 바꾸기, 사본 저장소의 보존 — `backup-jobs`. 원본의 의심 판정 — `backup-suspicion`. 받은 사본으로 하는 복구 — `dr-plans`, `dr-runs`, `dr-failover`.
  - 원격 등록, 토큰, 원격 요청의 공통 시간 제한 — `remotes`, 웹이 원격 풀을 읽는 중계 — `remote-proxy`. VM을 다른 클러스터로 옮기기 — `fleet-receive`, `fleet-incoming`.
  - 백업 상한 `backup_bytes`를 세는 법과 확인 — `folder-quotas`(`Q-709`, `Q-710`). Task의 중단과 읽기 권한 — `tasks`.
- 남은 의문:
  - 대장에 있는 것: `Q-709`(옮길 때 백업한 때의 폴더로 상한을 본다), `Q-710`(복사가 상한을 보지 않는다), `Q-918`(받은 스펙의 강화·기밀 표시는 기능을
    보지 않는다), `Q-955`(의심 백업의 사본에 의심 판정이 실리지 않는다), `Q-967`(사본 보내기를 끄거나 사본 저장소를 바꾸면 이미 만든 사본이 작업의
    `keep`으로 지워진다), `Q-968`(작업의 저장소 사본은 동시 수를 클러스터 전체로 센다). 요구사항으로 쓰지 않았다.
  - 결함 의심: 폴더에 든 VM의 풀 백업을 다시 보내면 다른 백업의 사본으로 판정한다. 지금 동작 — 받는 쪽은 폴더를 늘 버리는데 보내는 쪽의 견주기는
    폴더를 버리지 않아, 두 번째 보내기·이어 가기·`ready` 확인이 `a different backup claims to be the copy`로 실패하고 기록이 `failed`가 된다. 처음 보내기는
    견주지 않아 성공한다. `replicate`가 있는 작업은 실행마다 `ready` 사본을 다시 확인하므로 손대지 않아도 다음 실행부터 멀쩡한 사본의 기록이 `failed`가 되고,
    전체 백업의 기록이 `failed`면 새 증분도 전체 백업의 확인에서 실패해 새 전체 백업을 만들 때까지 원격으로 가지 못한다. 오류 문구는 멀쩡한 사본을 원격에서 지우라고
    한다. 저장소 백업은 VM 스펙을 견주지 않아 해당하지 않는다. 받는 쪽이 기능이 모자라 버린 배치·HA 세부도 같은 견주기에서 빠져 있다. 의심하는 까닭 — 주석은 받는 쪽이 늘 버리는 것을 같은 규칙으로 버린다고 하고 복제 대상은 그렇게 한다. 폴더가 든 시험은 없다.
    `crates/orbivisor-api/src/backup_jobs.rs::to_replicate`,
    `crates/orbivisor-api/src/tasks/replicate.rs::expected_spec`, `crates/orbivisor-api/src/backup_receive.rs::adapt_spec`. 코드로만 확인, 재현하지 않음
  - 결함 의심: 저장소 사본의 완료를 보내는 쪽이 10초만 기다린다. 지금 동작 — 받는 쪽은 커밋 구간을 60초까지 기다리고 모든 청크가 있는지 묻는데
    완료와 `chunks/missing`은 파일 보내기와 달리 원격 요청의 기본 한도 10초를 쓴다. 의심하는 까닭 — 받는 쪽의 기다림이 보내는 쪽 한도보다 길어 409
    `store_busy`가 닿을 수 없고 큰 디스크는 확인만으로 넘을 수 있다. `crates/orbivisor-api/src/tasks/replicate.rs::call`,
    `crates/orbivisor-api/src/backup_receive.rs::complete_store`. 코드로만 확인, 재현하지 않음
  - 결함 의심: 청크를 받아도 받은 때를 적지 않는다. 지금 동작 — `received_at`은 받기 시작, 인덱스·블롭, 완료에서만 적고 청크는 이들보다 먼저 모두 가므로,
    청크 보내기가 24시간을 넘으면 받는 중에도 정리 작업이 사본을 지운다. 의심하는 까닭 — 정리는 멈춘 받기를 지우려는 것이고 안내서의 한계는 파일 하나가 24시간을
    넘는 때만 말한다. `crates/orbivisor-api/src/backup_receive.rs::put_chunk`, `crates/orbivisor-api/src/janitor.rs::stale_receiving`. 코드로만 확인, 재현하지 않음
  - 결함 의심(대장 `Q-1018`): 복사와 옮기기를 시작한 폴더 사용자가 그 Task를 읽지 못한다. 지금 동작 — 두 Task가 주인 표에 없어 루트 `cluster.read`로 본다. 늘 기다리는
    `backup convert`는 Task를 만든 뒤 조회에서 실패한다. 의심하는 까닭 — `BackupDelete`와 `BackupReplicate`는 백업의 주인을 따른다. `Q-17`·`Q-170`과 같은 뿌리다.
    `crates/orbivisor-api/src/authz/owners.rs::task`. 코드로만 확인, 재현하지 않음
  - 결함 의심: 작업의 저장소 복사가 새 백업을 만들기 전에 실패하면 간격마다 Task를 다시 만든다. 지금 동작 — 복사 Task는 두 저장소를 열고 원본 매니페스트를 읽은 뒤에
    새 백업을 만든다. 그 전에 실패하면(저장소에 닿지 않음, 매니페스트를 읽지 못함) `failed` 기록이 없고, 스케줄러는 그 기록으로만 이번 실행에 실패했는지 알아 다음 간격(기본
    60초)에 또 만든다. 의심하는 까닭 — 주석과 안내서(옛 백업 옮기기와 저장소 사이 복사)는 실행마다 한 번이라고 하고 원격 복제는 닿지 못해도 원본에 `failed`를 적는다.
    `crates/orbivisor-api/src/backup_jobs.rs::to_copy`, `crates/orbivisor-api/src/tasks/backup_store.rs::copy`,
    `crates/orbivisor-api/src/tasks/backup_store.rs::discard_copy`. 코드로만 확인, 재현하지 않음
  - 결함 의심: 작업의 원격 복제가 `copy_to` 사본과 옛 대상의 백업까지 보낸다. 지금 동작 — 보낼 백업을 작업과 상태로만 고르고 사본인지, 지금 대상에 있는지는 보지 않는다.
    `replicate`와 `copy_to`를 함께 쓰면 원격에 백업마다 사본이 둘 생기고, 사본 저장소의 키가 원격과 다르면 그 Task는 실행마다 실패한다. 작업의 대상을 풀에서 저장소로 바꾸면 옛 풀
    백업을 원격 저장소 이름의 풀로 보내려다 실행마다 실패한다(원격에 같은 이름의 백업 풀이 없을 때). 의심하는 까닭 — 저장소 복사는 작업의 지금 저장소에 있고 사본이 아닌 것만
    고르고, 안내서의 작업 복제는 그 작업이 만든 백업을 보낸다고만 한다. 의도인지는 정하지 못했다. `crates/orbivisor-api/src/backup_jobs.rs::to_replicate`,
    `crates/orbivisor-types/src/backup_job.rs::validate`. 코드로만 확인, 재현하지 않음
  - 결함 의심: 겹친 복사 Task의 정리가 다른 Task가 쓰는 중인 사본을 치운다. 지금 동작 — 요청은 만들어진 사본만 보고 기다리는 복사 Task는 보지 않아, 같은 백업을 같은 저장소로
    복사하는 Task 둘이 서로 다른 노드에 생길 수 있다. 늦은 Task는 이미 복사했다며 실패하고, 그 정리가 원본과 저장소가 같은 `pending` 백업의 스냅샷 객체를 지우고 `failed`로
    적는다. 먼저 쓰던 Task는 계속 써서 대개 다시 `ready`가 되지만, 인덱스·블롭을 쓴 뒤 매니페스트를 쓰기 전에 겹치면 빠진 객체를 가리키는 `ready` 백업이 될 수 있다. 의심하는
    까닭 — 정리 함수의 주석은 실패한 복사가 만든 백업을 치운다고 하고, 옮기기는 요청 때 걸린 Task를 본다. `crates/orbivisor-api/src/tasks/backup_store.rs::discard_copy`,
    `crates/orbivisor-api/src/backups.rs::start_backup_copy`. 코드로만 확인, 재현하지 않음
  - 의문: 암호화된 디스크의 풀 백업을 저장소로 옮기는 요청은 202를 받고 Task가 `image is encrypted`로 실패하며, 시도마다 `failed` 백업이 하나 남는다. 요청 때 거절하지 않고 안내서에도 없다.
    `crates/orbivisor-api/src/tasks/backup_store.rs::convert`, `crates/orbivisor-driver/src/storage.rs::check_image`. 코드로만 확인
  - 의문: 사본 받기는 `backup_bytes`를 보지 않는다. 받은 풀 사본은 폴더가 없지만 같은 id의 VM이 이 클러스터에 있으면 그 VM 폴더의 사용량에 든다. 저장소 사본은 처음 쓴 바이트를 0으로 적어 0으로 든다. 의도인지
    적은 곳을 찾지 못했다. `crates/orbivisor-api/src/backup_receive.rs::receive_backup`, `crates/orbivisor-api/src/quota.rs::backup_bytes`. 코드로만 확인
  - 의문: 옮기기는 원본의 `spec.origin`을 물려받고 복사는 비운다. 다른 클러스터에서 받은 풀 사본을 옮기면 새 백업도 받은 사본으로 보이고 DR이 고르는 사본의 후보가 된다(대장 `Q-1024`). 두 길 모두 받은 때를 잃어
    잠금 셈이 달라지는 것은 대장 `Q-1040`이다. 의도인지 적은 곳을 찾지 못했다. `crates/orbivisor-api/src/tasks/backup_store.rs::convert`, `crates/orbivisor-api/src/tasks/backup_store.rs::copy`. 코드로만 확인
  - 의문: 받는 클러스터는 청크 `PUT`마다 감사 줄을 하나 남긴다. 1 TiB를 처음 보내면 청크가 약 26만 개다. 안내서는 받기 요청이 감사에 남는다고만 하고 양은 적지 않았다. 감사의
    보관과 한도는 `audit-recording`의 몫이라 따라가지 않았다. `crates/orbivisor-api/src/audit.rs`, `crates/orbivisor-api/src/backup_receive.rs::put_chunk`. 코드로만 확인
