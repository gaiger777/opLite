# stored-secrets

> 기준 main `419a61f6` (2026-12-30) · 도메인 cluster · 계보 계획 172, 181, 178, 184, 185, 194 · 안내서 `docs/guide/cluster.md#저장된-비밀-잠그기`

## Purpose

클러스터는 리소스에 든 비밀번호와 키를 노드의 키 파일로 잠가 상태에 저장한다. 루트 `cluster.admin` 권한이 있는 관리자는 `cluster secrets` 명령으로 보호 상태를 보고, 기존 클러스터에서 잠그기를 켜거나 키를 교체하고, 노드 제거 뒤 바꿀 비밀번호와 토큰의 위치를 찾는다.

## Requirements

### Requirement: 새 클러스터는 처음부터 비밀을 잠근다

노드는 클러스터를 만들 때 비밀을 잠글 키를 로컬 키 고리에 만들고 클러스터 정보의 `secrets.current`에 그 키의 id를 기록해야 한다(SHALL).

#### Scenario: 초기화와 위트니스 합류

- **WHEN** 새 클러스터에 위트니스 한 대를 더하고 `cluster secrets status`를 전역 출력 옵션 `-o json`으로 실행한다
- **THEN** `sealed=true`이고 `plain_records=0`이며 위트니스에는 키 파일이 없다

### Requirement: 비밀은 지정한 칸에서만 잠근다

클러스터 저장소는 현재 키가 있으면 종류별로 지정한 비어 있지 않은 비밀 칸을 Raft에 쓰기 전에 AES-256-GCM으로 잠가야 한다(SHALL).

#### Scenario: CephFS 마운트 키의 세대

- **WHEN** Ceph 기록에 파일 시스템의 현재 키와 교체 중인 키 및 폐기 전 옛 키를 저장한다
- **THEN** `spec.keys.fs.key`와 `spec.keys.fs.next`, `spec.keys.fs.old` 각 원소의 `key`를 잠근다
- **AND** 다시 열면 세대별 값이 보존된다

#### Scenario: 노드에 배포할 인증서와 이웃 암호

- **WHEN** 올린 인증서와 라우터 또는 EVPN 영역의 이웃 암호를 저장한다
- **THEN** `tls-certificate`의 `/spec/key_pem`과 `router`·`network-zone`에서 `password` 키에 담긴 비어 있지 않은 값이 대상이다
- **AND** 인증서의 공개 체인이나 이웃 주소·AS 번호는 이 비밀 칸에 해당하지 않는다

#### Scenario: 양방향 인증을 쓰는 NVMe 공유 풀

- **GIVEN** 비밀 잠금이 켜져 있고 공유 풀의 NVMe 인증에 두 키가 들어 있다
- **WHEN** 풀 설정을 저장한다
- **THEN** `/spec/backend/nvme/auth/key`와 `/spec/backend/nvme/auth/mutual/key`를 각각 잠근다

#### Scenario: 설정과 상태에 들어 있는 비밀

- **WHEN** `remote`의 `/spec/token`과 `certificate`의 `/status/shared_key`를 저장한다
- **THEN** 원시 기록에는 `oplsec1:`로 시작하는 값이 있고 키를 가진 노드가 리소스를 읽으면 원래 값을 얻는다

#### Scenario: 제외한 값

- **WHEN** VM의 `user_data`와 이미 감싼 디스크 키, 비어 있는 비밀 칸을 쓴다
- **THEN** 이 값에는 `oplsec1:` 포장을 더하지 않는다

### Requirement: 비밀의 원래 자리를 검증한다

클러스터 저장소는 종류와 리소스 id, 칸 경로를 인증에 사용해 다른 자리에 복사되거나 변조된 비밀을 풀지 않아야 한다(SHALL).

#### Scenario: 다른 기록으로 옮긴 토큰

- **WHEN** 한 `remote`의 잠근 `/spec/token`을 다른 id의 같은 칸으로 옮긴다
- **THEN** 복호화에 실패하고 읽은 토큰은 빈 문자열이다

### Requirement: 비밀이 그대로면 이력에도 변경으로 남기지 않는다

클러스터 저장소는 같은 키로 잠근 같은 칸의 값이 그대로이면 기존 암호문을 다시 써야 한다(SHALL).

#### Scenario: 원격 연결의 주소만 변경

- **WHEN** 저장된 토큰을 유지하면서 `url`만 고친다
- **THEN** 이력의 `token.$secret`이 `same`이고 다음 쓰기에서 토큰을 바꾸면 `changed`다

### Requirement: 사용자가 입력한 문자열은 평문으로 해석한다

클러스터 저장소는 입력한 비밀이 저장 형식과 같은 모양이라도 평문으로 취급해야 한다(SHALL).

#### Scenario: 저장 형식과 같은 접두사

- **WHEN** 사용자가 `oplsec1:`로 시작하는 문자열을 비밀 칸에 넣는다
- **THEN** 키로 다시 열면 접두사를 포함한 문자열 전체가 돌아온다

### Requirement: 키가 없는 노드의 쓰기로 비밀을 지우지 않는다

클러스터 저장소는 키가 없어 풀지 못한 비밀을 빈 문자열로 읽고 그 빈 값으로 기존 비밀을 덮는 쓰기를 거절해야 한다(SHALL).

#### Scenario: 키를 받기 전 읽은 값으로 쓰기

- **GIVEN** 현재 키가 이 노드에 없을 때 원격 연결을 읽었다
- **WHEN** 노드가 빈 토큰을 읽고 키를 받은 뒤 그대로 되쓴다
- **THEN** `SecretsLocked`로 거절하고 원래 값이 남는다

#### Scenario: 비밀이 없는 기록

- **WHEN** 키가 없는 노드가 토큰이 빈 원격 연결을 만들고 토큰을 비워 둔 채 다시 갱신한다
- **THEN** `SecretsLocked`가 발생하지 않는다

### Requirement: 비밀을 잠글 수 없는 쓰기는 서비스 불가로 답한다

API는 저장소에서 `ClusterError::SecretsLocked`를 받으면 503 `secrets_locked`로 답해야 한다(SHALL).

#### Scenario: 현재 키를 받지 못한 노드

- **WHEN** 비밀이 있는 설정을 쓰다 현재 키가 없어 저장소가 `SecretsLocked`를 돌려준다
- **THEN** HTTP 503이고 `code=secrets_locked`다

### Requirement: 키는 등록된 일반 멤버에게만 준다

노드 간 서버는 `KekFetch`에서 현재 멤버십에 들고 노드 기록이 있으며 위트니스가 아닌 노드에게만 키를 줘야 한다(SHALL).

#### Scenario: 위트니스와 미등록 멤버

- **WHEN** 위트니스 또는 노드 기록이 없는 learner가 `KekFetch`를 부른다
- **THEN** `PermissionDenied`다

#### Scenario: 관찰 노드

- **WHEN** 노드 기록이 있는 일반 관찰 노드가 서버에 있는 키를 요청한다
- **THEN** 키를 받는다

### Requirement: 키를 잃은 노드는 다시 받는다

일반 노드는 현재 키·배포 중인 키·물러난 키 가운데 없는 키를 다른 노드에서 구하고 id가 맞는 키만 보관해야 한다(SHALL).

#### Scenario: 늦게 합류하거나 키 파일을 잃은 노드

- **WHEN** `node2`가 키 파일 없이 시작하고 다른 온라인 노드가 현재 키를 가지고 있다
- **THEN** `node2`에 해당 `.key` 파일이 생기고 저장된 웹훅 URL로 알림을 보낼 수 있다

### Requirement: 상태 조회는 배포와 보호 상태를 구별한다

API는 `GET /cluster/secrets`에서 현재 키 유무로 `sealed`를 정하고 배포 중이면 새 키 기준으로 `nodes_without_key`를, 현재 키 기준으로 `nodes_without_tpm`을 계산해야 한다(SHALL).

#### Scenario: 처음 키를 나눠 갖는 중

- **GIVEN** 아직 `current`가 없다
- **WHEN** 일반 노드 둘 중 `node2`만 `next`를 받지 못했고 위트니스도 한 대 있다
- **THEN** `sealed=false`이고 `nodes_without_key`에는 `node2`만 있다

#### Scenario: 키가 있으나 TPM으로 봉인하지 않음

- **WHEN** 일반 노드 두 대가 현재 키를 모두 갖고 어느 쪽도 `tpm_keks`에 그 id를 올리지 않았다
- **THEN** `nodes_without_tpm`에 두 일반 노드가 들어간다

### Requirement: 노출 목록은 비밀의 자리만 보여 준다

API는 `GET /cluster/secrets/exposure`에서 비밀마다 종류·이름·칸 경로만 알려야 한다(SHALL).

#### Scenario: 원격 연결의 토큰

- **WHEN** 관리자가 `cluster secrets exposure`로 원격 연결 `dr`을 확인한다
- **THEN** `kind=remote`, `name=dr`, `field=/spec/token`이며 응답에 평문이나 암호문이 없다

### Requirement: 기존 클러스터는 기능과 CA 잠금을 확인하고 켠다

API는 기존 클러스터에서 `POST /cluster/secrets/seal`로 잠그기를 켤 때 위트니스를 포함한 모든 노드의 `sealed-secrets` 지원과 평문 CA 개인 키가 없는지 확인해야 한다(SHALL).

#### Scenario: 기능이 없는 노드

- **WHEN** 한 노드가 `sealed-secrets`를 알리지 않았다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: CA 개인 키가 평문

- **WHEN** 모든 노드가 기능을 지원하지만 `ca_key_pem`이 비어 있지 않다
- **THEN** 409 `ca_key_not_locked`다

#### Scenario: 첫 배포와 중복 요청

- **WHEN** 조건을 갖춘 클러스터에서 `cluster secrets seal`을 실행한다
- **THEN** 200이고 `next`에 새 키 id가 생긴다
- **AND** 같은 배포가 정상 진행 중이면 다시 켜려는 요청은 409 `secrets_sealed`다

### Requirement: 키 교체는 배포를 중복해서 시작하지 않는다

API는 `POST /cluster/secrets/rotate`에서 잠그기 설정이 없거나 배포 중인 키를 계속 나눠 가질 수 있으면 교체를 거절해야 한다(SHALL).

#### Scenario: 아직 켜지 않음

- **WHEN** `secrets`가 없는 클러스터에서 `cluster secrets rotate`를 실행한다
- **THEN** 409 `secrets_not_sealed`다

#### Scenario: 두 번 교체

- **WHEN** 현재 키가 있고 배포 중인 키가 없어 교체를 시작한 뒤 바로 한 번 더 요청한다
- **THEN** 첫 응답은 200이며 새 `next`가 있고 두 번째는 409 `secrets_busy`다

### Requirement: 잃어버린 배포 키를 새 키로 교체한다

API는 배포 중인 키를 수신 노드가 갖지 않고 가진 것으로 보고한 온라인 노드도 없으면 `next_lost=true`로 알리고 다시 요청할 때 그 키를 교체해야 한다(SHALL).

#### Scenario: 배포 시작 노드를 잃음

- **WHEN** 잠그기 또는 교체 중 `next_lost=true`를 확인하고 같은 명령을 다시 실행한다
- **THEN** 200이며 이전 `next`는 `dropped`에 들어가고 다른 id로 배포를 이어 간다

### Requirement: 모든 일반 노드가 받은 뒤에만 새 키를 쓴다

리더는 위트니스를 제외한 모든 노드의 `ready_keks`에 `next`가 들어가면 그 키를 `current`로 올리고 이전 현재 키를 `retired`에 옮겨야 한다(SHALL).

#### Scenario: 오프라인 노드가 받지 못함

- **WHEN** `node2`가 새 키를 받기 전에 꺼진다
- **THEN** 기존 `current`를 계속 쓴다
- **AND** `node2` 복귀 뒤 모두가 새 키를 보고하면 `next`가 사라지고 옛 id가 `retired`에 남는다

### Requirement: 평문과 옛 키로 잠긴 기록을 다시 잠근다

리더는 현재 키로 잠기지 않은 기록을 다시 잠그되 설정 이력에는 새 변경으로 남기지 않아야 한다(SHALL).

#### Scenario: 첫 배포와 교체가 끝난 뒤

- **WHEN** 리더가 현재 키로 기존 기록을 다시 잠근다
- **THEN** 평문과 옛 키 기록이 모두 처리되면 `plain_records=0`, `old_key_records=0`이며 읽은 값은 같다
- **AND** 다음 회차에서 같은 상태를 다시 처리하면 쓰기 건수는 0이다

### Requirement: 옛 키는 한 시간 뒤 사용처가 없어야 버린다

리더는 물러난 지 3600초 이상이면서 그 키로 잠긴 기록이 남지 않은 키만 `retired`에서 `dropped`로 옮겨야 한다(SHALL).

#### Scenario: 늦게 도착한 쓰기

- **WHEN** 3600초가 지난 회차에 옛 키를 쓰는 기록이 한 건 있다
- **THEN** 그 회차에는 키를 유지하고 기록부터 다시 잠근다
- **AND** 다음 검사에서 사용 건수가 0이면 폐기 대상으로 옮기고 노드 동기화 때 옛 키만 지워 디스크용 키는 남는다

### Requirement: TPM 봉인은 복구할 사본이 있는 키만 대상으로 한다

노드는 다른 온라인 노드가 가진 키 또는 상태 백업의 `secret_keys`에 든 키에 한해 TPM 봉인을 시도해야 한다(SHALL).

#### Scenario: 키를 가진 노드가 하나뿐임

- **WHEN** 다른 온라인 노드의 `ready_keks`에도 마지막 상태 백업의 `secret_keys`에도 해당 키가 없다
- **THEN** 자동 봉인 대상에서 빠지고 `.key`가 남는다

### Requirement: TPM 봉인 결과를 확인한 뒤 원래 파일을 지운다

노드는 TPM으로 봉인한 키를 다시 풀어 확인하고 `.cred` 파일 쓰기에 성공한 뒤에만 `.key` 파일을 지워야 한다(SHALL).

#### Scenario: 봉인 성공

- **WHEN** TPM으로 키를 봉인한 뒤 같은 id로 다시 풀 수 있다
- **THEN** `.cred`가 남고 `.key`는 지워지며 다시 열어 키를 얻을 수 있다

### Requirement: 현재 키가 없는 온라인 노드를 경보 대상으로 한다

리더는 규칙에 맞는 온라인 일반 노드의 `ready_keks`에 현재 키가 없으면 `node_secrets_locked` 조건을 참으로 평가해야 한다(SHALL).

#### Scenario: 키를 뒤늦게 받음

- **WHEN** 현재 키가 없던 `node2`가 `ready_keks`에 현재 키 id를 보고한다
- **THEN** `node_secrets_locked` 조건이 거짓이 된다

### Requirement: CLI는 잠금과 키 교체 전에 승인을 받는다

CLI는 `seal`이나 `rotate`에서 `--yes`를 주지 않으면 승인 후에만 변경 요청을 보내야 한다(SHALL).

#### Scenario: 성공한 상태 백업이 없다

- **WHEN** `seal`이 `GET /cluster/state-backup`을 조회해 `status.last_ok`가 없고 대화형으로 진행한다
- **THEN** 모든 노드를 잃을 경우 키도 잃는다는 경고를 확인 문구에 넣는다

#### Scenario: 잠금이나 교체를 취소한다

- **WHEN** 관리자가 확인을 거부한다
- **THEN** 변경 POST를 보내지 않고 오류로 끝낸다

### Requirement: 웹에서 배포 중인 키를 잃어버렸을 때만 교체를 다시 제안한다

웹은 `next`가 있으면 `next_lost`가 참일 때만 키 교체 버튼을 보여야 한다(SHALL).

#### Scenario: 분배 중 유실

- **WHEN** 새 키가 배포 중이고 `next_lost`가 거짓에서 참으로 바뀐다
- **THEN** 숨겼던 교체 버튼을 다시 표시한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 새 클러스터는 처음부터 비밀을 잠근다 | `crates/orbivisord/src/member.rs::start_inner` `crates/orbivisord/src/bootstrap.rs::write_new_cluster` | `crates/orbivisord/tests/secrets.rs::stored_secrets_are_sealed_with_a_key_that_only_nodes_hold` | 시험 |
| 비밀은 지정한 칸에서만 잠근다 | `crates/orbivisor-cluster/src/secrets.rs::seal` `crates/orbivisor-types/src/sealed.rs::fields` `crates/orbivisor-types/src/sealed.rs::seal_text` `crates/orbivisor-cluster/src/secrets.rs::opened` `crates/orbivisor-types/src/sealed.rs::fields` | `crates/orbivisor-cluster/tests/secrets.rs::the_store_file_has_no_plain_secret` `crates/orbivisor-types/src/sealed.rs::every_secret_is_sealed_and_opens_again` `crates/orbivisor-types/src/sealed.rs::a_kind_without_secrets_is_left_alone` `crates/orbivisor-types/src/sealed.rs::missing_and_empty_secrets_stay` `crates/orbivisor-types/src/sealed.rs::every_secret_is_sealed_and_opens_again` | 시험 |
| 비밀의 원래 자리를 검증한다 | `crates/orbivisor-types/src/sealed.rs::aad` `crates/orbivisor-types/src/sealed.rs::open` | `crates/orbivisor-types/src/sealed.rs::a_value_moved_elsewhere_or_changed_does_not_open` | 시험 |
| 비밀이 그대로면 이력에도 변경으로 남기지 않는다 | `crates/orbivisor-types/src/sealed.rs::seal` | `crates/orbivisor-types/src/sealed.rs::an_unchanged_secret_keeps_its_ciphertext` `crates/orbivisor-cluster/tests/secrets.rs::history_tells_a_changed_secret_from_an_unchanged_one` | 시험 |
| 사용자가 입력한 문자열은 평문으로 해석한다 | `crates/orbivisor-types/src/sealed.rs::seal` | `crates/orbivisor-types/src/sealed.rs::what_a_user_types_is_plain_text` | 시험 |
| 키가 없는 노드의 쓰기로 비밀을 지우지 않는다 | `crates/orbivisor-cluster/src/secrets.rs::opened` `crates/orbivisor-cluster/src/secrets.rs::seal` `crates/orbivisor-types/src/sealed.rs::blanks` | `crates/orbivisor-cluster/tests/secrets.rs::a_node_without_the_key_cannot_wipe_a_secret` `crates/orbivisor-cluster/tests/secrets.rs::a_blank_read_before_the_key_came_is_not_written_back` `crates/orbivisor-cluster/tests/secrets.rs::a_record_without_secrets_needs_no_key` | 시험 |
| 비밀을 잠글 수 없는 쓰기는 서비스 불가로 답한다 | `crates/orbivisor-api/src/error.rs::from` | — | 코드 |
| 키는 등록된 일반 멤버에게만 준다 | `crates/orbivisor-peer/src/server.rs::authorize_keys` `crates/orbivisor-peer/src/server.rs::kek_fetch` | `crates/orbivisor-peer/tests/grpc.rs::keys_go_only_to_registered_members_that_are_not_witnesses` | 시험 |
| 키를 잃은 노드는 다시 받는다 | `crates/orbivisor-api/src/key_ring.rs::sync_secret_keys` `crates/orbivisor-api/src/key_ring.rs::kek` | `crates/orbivisord/tests/secrets.rs::stored_secrets_are_sealed_with_a_key_that_only_nodes_hold` | 시험 |
| 상태 조회는 배포와 보호 상태를 구별한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/stored_secrets.rs::view` `crates/orbivisor-api/src/stored_secrets.rs::nodes_where` `crates/orbivisorctl/src/secrets.rs::print_status` | `crates/orbivisor-api/tests/stored_secrets.rs::sealing_waits_for_every_node_and_rotation_drops_the_old_key` `crates/orbivisorctl/src/secrets.rs::status_names_what_is_left` | 시험 |
| 노출 목록은 비밀의 자리만 보여 준다 | `crates/orbivisor-api/src/stored_secrets.rs::list_stored_secrets` `crates/orbivisor-cluster/src/secrets.rs::stored_secrets` `crates/orbivisorctl/src/secrets.rs::run` | `crates/orbivisor-api/tests/stored_secrets.rs::sealing_waits_for_every_node_and_rotation_drops_the_old_key` | 시험 |
| 기존 클러스터는 기능과 CA 잠금을 확인하고 켠다 | `crates/orbivisor-api/src/stored_secrets.rs::seal_secrets` `crates/orbivisor-api/src/stored_secrets.rs::add_next` `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-api/tests/stored_secrets.rs::sealing_waits_for_every_node_and_rotation_drops_the_old_key` | 시험 |
| 키 교체는 배포를 중복해서 시작하지 않는다 | `crates/orbivisor-api/src/stored_secrets.rs::rotate_secrets` `crates/orbivisor-api/src/stored_secrets.rs::add_next` | `crates/orbivisor-api/tests/stored_secrets.rs::sealing_waits_for_every_node_and_rotation_drops_the_old_key` | 시험 |
| 잃어버린 배포 키를 새 키로 교체한다 | `crates/orbivisor-api/src/stored_secrets.rs::next_lost` `crates/orbivisor-api/src/stored_secrets.rs::add_next` | `crates/orbivisor-api/tests/stored_secrets.rs::a_new_key_that_no_node_has_is_replaced` | 시험 |
| 모든 일반 노드가 받은 뒤에만 새 키를 쓴다 | `crates/orbivisor-api/src/stored_secrets.rs::tick` `crates/orbivisor-api/src/stored_secrets.rs::nodes_where` | `crates/orbivisor-api/tests/stored_secrets.rs::sealing_waits_for_every_node_and_rotation_drops_the_old_key` `crates/orbivisord/tests/secrets.rs::stored_secrets_are_sealed_with_a_key_that_only_nodes_hold` | 시험 |
| 평문과 옛 키로 잠긴 기록을 다시 잠근다 | `crates/orbivisor-api/src/stored_secrets.rs::tick` `crates/orbivisor-cluster/src/secrets.rs::reseal` | `crates/orbivisor-cluster/tests/secrets.rs::resealing_covers_every_record_and_leaves_no_history` `crates/orbivisor-api/tests/stored_secrets.rs::sealing_waits_for_every_node_and_rotation_drops_the_old_key` | 시험 |
| 옛 키는 한 시간 뒤 사용처가 없어야 버린다 | `crates/orbivisor-api/src/stored_secrets.rs::tick` `crates/orbivisor-api/src/key_ring.rs::sync_secret_keys` | `crates/orbivisor-api/tests/stored_secrets.rs::sealing_waits_for_every_node_and_rotation_drops_the_old_key` | 시험 |
| TPM 봉인은 복구할 사본이 있는 키만 대상으로 한다 | `crates/orbivisor-api/src/key_ring.rs::kept_elsewhere` `crates/orbivisor-api/src/key_ring.rs::sync_once` | — | 코드 |
| TPM 봉인 결과를 확인한 뒤 원래 파일을 지운다 | `crates/orbivisor-api/src/key_ring.rs::seal` `crates/orbivisor-api/src/key_ring.rs::unseal` | `crates/orbivisor-api/src/key_ring.rs::key_files_are_sealed_with_the_tpm_and_replaced_after_a_tpm_reset` | 시험 |
| 현재 키가 없는 온라인 노드를 경보 대상으로 한다 | `crates/orbivisor-api/src/alerts/engine.rs::secrets_locked_findings` | `crates/orbivisor-api/tests/alerts.rs::a_node_without_the_secrets_key_raises_node_secrets_locked` | 시험 |
| CLI는 잠금과 키 교체 전에 승인을 받는다 | `crates/orbivisorctl/src/secrets.rs::run` | — | 코드 |
| 웹에서 배포 중인 키를 잃어버렸을 때만 교체를 다시 제안한다 | `web/src/settings/StoredSecretsSection.tsx::StoredSecretsSection` | `web/src/settings/StoredSecretsSection.test.tsx` | 시험 |

## 확인 메모

- **419a61f6 대조** — 기존 `key` 필드 처리와 별도로 `/spec/keys/fs/next`를 지정한다. 합성 데이터로 저장과 복원을 확인하는 시험을 대조했다.

- **NVMe 키** 두 경로는 `crates/orbivisor-types/src/sealed.rs::fields`에서 확인했다. 풀 API의 응답 가림 시험은 Raft의 원시 값까지 확인하지 않는다.

- **계보**: `docs/superpowers/specs/2026-12-26-plan172-stored-secrets-design.md`의 보호 대상·키 배포·복구 범위를 대조했다. 계획 103의 노드 키 고리와 `KekFetch`를 함께 쓴다.
- **문서와 코드의 차이**: `D-1336` 설계 172 §4의 종류 목록에 더해 `crates/orbivisor-types/src/sealed.rs::fields`는 Ceph의 서비스 키와 옛 클라이언트 키도 다룬다. `D-1335` `docs/guide/cluster.md`의 한 시간 뒤 삭제는 해당 키를 쓰는 기록이 없어야 한다. `seal`의 평문 CA 차단은 기존 클러스터에서 켜는 경로에 적용된다. 새 클러스터는 `--unlocked-ca`를 사용해도 저장된 비밀은 잠근다.
- **시험이 없는 시나리오**: 제외 대상 중 VM `user_data`와 감싼 디스크 키, 키 변경 중 상태 조회의 `nodes_without_tpm` 기준은 코드로 확인했다. TPM 파일 시험은 모의 명령을 쓴다.
- **다루지 않는 것**: CA 잠금은 `cluster-ca`, 상태 백업에 키를 담고 복원하는 절차는 `state-backup`과 `cluster-restore`, 점검 결과는 `security-baseline`, 디스크 KEK는 `key-providers`가 다룬다.
- **남은 의문**: TPM 장비에서의 봉인과 초기화, 여러 노드가 동시에 키를 잃은 상황은 이번 정적 대조에서 실행하지 않았다.
