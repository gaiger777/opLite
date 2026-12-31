# s3-buckets

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 storage · 계보 계획 195 · 안내서 `docs/guide/storage.md#s3-버킷계획-195-기능-ceph-s3s3-buckets`

## Purpose

스토리지 폴더의 운영자는 관리형 Ceph에 S3 버킷을 만들고 저장할 크기와 객체 수, 버전 관리, 객체 잠금과 자동 삭제를 정한다. 접근 키 관리자는 프로그램마다 버킷 하나에 쓸 키를 발급하고 권한·기한·허용 주소를 조정한다. 프로그램이 객체를 읽고 쓸 때는 게이트웨이가 버킷 정책을 적용한다.

## Requirements

### Requirement: 읽을 수 있는 버킷만 조회한다

API는 `GET /buckets`와 `GET /buckets/{key}` 및 `s3-bucket` 변경 사건에서 대상에 대한 `system.read`를 확인해야 한다(SHALL).

#### Scenario: 다른 폴더의 버킷을 읽을 수 없다

- **WHEN** 사용자가 자기 폴더의 `logs`·`media`와 다른 폴더의 `hidden`이 있는 클러스터에서 목록을 요청한다
- **THEN** 200으로 `revision`과 이름순 `items`를 주고 `logs`·`media`만 담는다
- **AND** `logs`의 이름이나 id로 조회하면 200과 버킷 하나를 주고 `hidden`은 404 `not_found`로 답한다

#### Scenario: 버킷을 보이지 않는 폴더로 옮긴다

- **WHEN** 목록에서 보이던 버킷을 구독 중인 사용자에게 읽기 권한이 없는 폴더로 옮긴다
- **THEN** 그 사용자에게 `Deleted` 사건을 보내며 옮긴 뒤의 `spec`·`status`는 `null`이다
- **AND** 버킷을 볼 수 있는 사용자의 인벤토리에는 `used_bytes`와 `quota_bytes`가 각각 사용량과 용량으로 들어간다

### Requirement: 버킷과 접근 키의 쓰기 권한을 나눈다

API는 버킷 생성 위치와 기존 버킷의 설정 변경·삭제에 `storage.allocate`를, 접근 키 생성·수정·교체·삭제에 해당 버킷의 `bucket.keys`를 요구해야 한다(SHALL).

#### Scenario: 할당만 위임받았다

- **GIVEN** 사용자가 `mine` 폴더에서만 `storage.allocate`와 `system.read`를 받았다
- **WHEN** 그 폴더에 `logs`를 만들고 준비된 뒤 접근 키를 요청한다
- **THEN** 버킷 생성은 202이고 키 생성은 403 `forbidden`이다
- **AND** 같은 사용자가 새 버킷을 둘 `folder`를 생략하면 400 `folder_required`다

#### Scenario: 기본 역할에 따라 허용되는 동작이 다르다

- **WHEN** 별도 권한을 주지 않은 `operator`와 `viewer`가 준비된 버킷을 본다
- **THEN** 둘 다 키 이름과 접근 키 ID를 볼 수 있고 `operator`만 두 쓰기 권한이 있다

### Requirement: S3 설정에서 접속 정보를 가져온다

API는 읽을 수 있는 버킷에 대한 `GET /buckets/{key}/connection`에 HTTPS 끝점과 리전, 클러스터 CA가 발급한 경우의 CA 인증서를 돌려줘야 한다(SHALL).

#### Scenario: 클러스터 CA와 기본 포트를 쓴다

- **WHEN** S3 호스트가 `s3.example.com`이고 포트가 443이며 별도 인증서를 지정하지 않았다
- **THEN** 200이고 `endpoint`는 `https://s3.example.com`, `region`은 `us-east-1`, `ca_pem`은 클러스터의 CA 인증서다

#### Scenario: 다른 포트나 공유 인증서를 쓴다

- **WHEN** 포트 8443과 별도 인증서를 설정한 버킷의 접속 정보를 읽는다
- **THEN** 끝점에는 `:8443`이 붙고 `ca_pem`은 빠진다. S3 설정 자체가 없으면 409 `s3_not_enabled`다

### Requirement: 버킷 작업은 기능을 확인하고 응답하는 게이트웨이에 맡긴다

API는 버킷 생성과 버킷 Task 등록에 모든 노드의 `s3-buckets` 지원을 요구하고 응답 가능한 게이트웨이 중 id가 가장 작은 노드에 작업을 배정해야 한다(SHALL).

#### Scenario: 기능 확인을 통과하지 못한다

- **WHEN** 한 노드가 기능을 알리지 않거나 진행 중인 롤백의 대상 판에 기능이 없을 때 `POST /buckets`를 호출한다
- **THEN** 409 `cluster_upgrading`이다. `bucket-create`·`bucket-apply`·`bucket-delete` Task를 등록할 때도 같은 기능을 확인한다

#### Scenario: S3가 꺼져 있거나 게이트웨이가 응답하지 않는다

- **WHEN** 다른 생성 조건을 충족한 요청에서 게이트웨이를 고른다
- **THEN** Ceph 또는 S3 설정이 없으면 409 `s3_not_enabled`다
- **AND** `status.rgw`에서 `rgw_down`인 노드와 온라인이 아닌 노드를 제외하고 하나도 남지 않으면 409 `s3_gateway_offline`이다

### Requirement: 버킷 이름과 설정값의 범위를 검사한다

API는 클러스터 안에서 유일한 버킷 이름과 허용 범위에 든 설정을 받고 버킷 생성 본문에 접근 키를 함께 넣으면 거절해야 한다(SHALL).

#### Scenario: 이름이 짧거나 중복이다

- **WHEN** `ab`, `a.b`, `Abc`, `-ab`, `ab-` 또는 64자 이름으로 생성을 요청한다
- **THEN** 400 `invalid_bucket`이다. 이름은 영문 소문자·숫자·하이픈으로 3~63자이며 양 끝은 소문자나 숫자여야 한다
- **AND** 다른 폴더에서 쓰는 이름이면 409 `name_taken`이며 그 폴더 id를 주지 않는다

#### Scenario: 크기·개수·기간의 경계를 넘는다

- **WHEN** `quota_bytes`가 1048576보다 작거나 `quota_objects`가 0이거나 `lock_days`·`lifecycle.expire_days`·`lifecycle.old_versions_days` 중 하나가 0 또는 3651이다
- **THEN** 400 `invalid_bucket`이다. 각각 1 MiB 이상, 1개 이상, 1~3650일이면 범위 검사를 통과한다

#### Scenario: 생성 본문에 키를 넣는다

- **WHEN** `spec.keys`에 형식이 맞는 키를 하나 이상 넣어 새 버킷을 요청한다
- **THEN** 400 `invalid_bucket`이다. 모르는 설정 칸처럼 본문을 해석할 수 없으면 400 `invalid_request`다

### Requirement: 폴더 디스크 할당량에는 버킷 크기 제한을 더한다

API와 클러스터는 디스크 할당량이 있는 폴더와 그 하위에서 `quota_bytes`를 요구하고 그 값을 VM 디스크와 공유 폴더가 쓰는 디스크 몫에 합산해야 한다(SHALL).

#### Scenario: 4 GiB 중 3 GiB를 예약했다

- **WHEN** 첫 버킷이 비어 있어도 같은 폴더에 2 GiB 제한의 버킷을 더 만든다
- **THEN** 409 `quota_exceeded`다. 크기 제한을 빼고 만들거나 기존 버킷의 제한을 `null`로 풀면 409 `bucket_limit_required`다

#### Scenario: 제한 없는 버킷에 뒤늦게 폴더 할당량이 적용된다

- **WHEN** 크기 제한 없는 버킷을 담은 폴더에 `disk_bytes`를 설정한다
- **THEN** 409 `bucket_limit_required`다. 할당량이 걸린 폴더로 버킷을 옮기는 검사에서도 같은 이유로 그 항목을 거절한다

### Requirement: 객체 잠금은 생성 때만 켜고 버전 관리를 유지한다

API는 버킷을 만들 때 `lock_days`가 있으면 버전 관리를 켜고 이후에는 잠금의 유무를 바꾸거나 잠근 채 버전 관리를 끄지 못하게 해야 한다(SHALL).

#### Scenario: 잠금을 켜서 만든다

- **WHEN** `lock_days=30`으로 만들고 준비된 뒤 7일로 바꾼다
- **THEN** `versioning=true`로 저장하고 게이트웨이의 기본 보존 설정을 `COMPLIANCE` 30일에서 7일로 바꾼다
- **AND** 변경 작업은 기존 객체별 보존 기간을 다시 쓰지 않는다

#### Scenario: 잠금을 켜거나 없애려 한다

- **WHEN** 잠금 없이 만든 버킷에 `lock_days=1`을 주거나 잠근 버킷에 `lock_days=null`을 준다
- **THEN** 409 `bucket_lock_at_creation`이다. 잠근 버킷에 `versioning=false`만 보내면 400 `invalid_bucket`이다

### Requirement: 생성 작업은 게이트웨이 설정까지 끝내야 준비 상태가 된다

API는 버킷을 준비 전 상태로 저장하고 202와 `bucket-create`를 반환하며 실행기는 버킷 생성과 설정 적용을 모두 마친 뒤에만 `ready=true`로 바꿔야 한다(SHALL).

#### Scenario: 새 버킷을 만든다

- **WHEN** `name=logs`와 `spec={}`로 요청하고 작업이 성공한다
- **THEN** 기본 위치는 루트이고 크기·객체 수 제한과 객체 잠금은 없으며 버전 관리는 꺼져 있다
- **AND** Task의 `spec.target`은 새 버킷 id이고 버킷의 `status.applied_at`에 적용 시각이 기록된다. 별도 `labels`를 주면 버킷에 보관한다

#### Scenario: 등록과 실행 중 서로 다른 시점에 실패한다

- **WHEN** 버킷을 저장한 직후 Task 등록이 실패한다
- **THEN** API는 버킷 기록 삭제를 시도하고 등록 오류를 반환한다
- **AND** 이미 접수된 작업이 크기 제한 적용에서 실패하면 버킷은 `ready=false`와 `error`를 남긴다. 이때 접근 키 생성은 409 `bucket_not_ready`다

#### Scenario: 생성을 재시도하는데 같은 이름이 있다

- **WHEN** 준비 전 버킷에 빈 본문 `{}`으로 `PATCH /buckets/{key}`를 보내서 다시 생성을 시작한다
- **THEN** 같은 이름의 게이트웨이 버킷에 객체가 있으면 그대로 두고 실패한다. 비어 있으면 잠금 유무가 같을 때 재사용하고 다를 때 삭제 후 다시 만든다
- **AND** 재시도가 성공하면 `ready=true`가 되고 오류가 사라진다

### Requirement: 버킷 설정은 전달한 항목만 바꾼다

API는 준비된 버킷의 `PATCH /buckets/{key}`에서 지정한 설정을 반영한 스펙 전체를 리비전으로 확인해 저장하고 202와 `bucket-apply`를 돌려줘야 한다(SHALL).

#### Scenario: 제한을 풀고 자동 삭제 규칙 한 쌍을 바꾼다

- **GIVEN** 디스크 할당량이 없는 버킷에 크기·객체 수 제한과 두 자동 삭제 기간이 있다
- **WHEN** `{"quota_bytes":null,"lifecycle":{"expire_days":90}}`을 보낸다
- **THEN** 크기 제한만 풀리고 객체 수 제한은 그대로다. `lifecycle`은 통째로 교체되어 이전 버전의 삭제 기간이 빠진다
- **AND** `quota_objects=null`은 객체 수 제한을 풀고 `lifecycle={}`는 두 삭제 기간을 모두 없앤다

#### Scenario: 저장 전에 다른 쓰기가 있었다

- **WHEN** 현재 리비전 8인 버킷에 `If-Match` 값 7로 설정을 바꾼다
- **THEN** 412 `revision_mismatch`다. 헤더를 생략하면 요청 처리 중 읽은 버킷 리비전을 쓰고 해석할 수 없는 헤더는 400 `invalid_request`다

#### Scenario: 생성 또는 삭제가 진행 중이다

- **WHEN** 삭제 표시된 버킷의 수정을 요청한다
- **THEN** 409 `bucket_gone`이다. 삭제 표시가 없고 준비 전이면 생성·삭제 Task가 끝나지 않은 동안 409 `bucket_busy`다
- **AND** 이미 진행 중인 적용 Task만 있으면 이 검사가 수정을 막지 않는다

### Requirement: 같은 노드에서 버킷별로 순서를 지키고 중단을 기록한다

Task 실행기는 같은 노드에서 버킷 id별로 생성·적용·삭제를 줄 세우고 실행 중 데몬이 재시작한 작업은 실패로 끝내야 한다(SHALL).

#### Scenario: 처리 시간이 길어지거나 취소를 요청한다

- **WHEN** 같은 노드가 한 버킷의 설정 적용에 이어 삭제를 처리한다
- **THEN** 앞 작업이 끝나야 뒤 작업이 실행된다. 세 종류 모두 실행기 공통 시간 제한은 없고 게이트웨이 호출의 제한은 한 번에 60초다
- **AND** 버킷 Task에 `POST /tasks/{key}/cancel`을 요청하면 409 `not_cancellable`이다

#### Scenario: 작업 도중 데몬이 재시작한다

- **WHEN** 실행기가 재시작 전에 실행 중이던 버킷 Task를 발견한다
- **THEN** Task는 `failed`와 `task_interrupted`를 기록한다
- **AND** 미완료 Task도 오류도 남아 있지 않은 준비 전 또는 삭제 중 버킷은 주기 점검에서 중단 오류를 남긴다. 운영자는 생성에 PATCH, 삭제에 DELETE를 다시 요청할 수 있다

### Requirement: 최신 스펙에 맞춰 게이트웨이와 Ceph 설정을 적용한다

실행기는 버킷 주인으로 로컬 게이트웨이에 설정을 적용하고 mon을 통해 사용자와 한도를 조정한 뒤 스펙이 달라졌으면 다시 적용해야 한다(SHALL).

#### Scenario: 첫 버킷과 다음 버킷을 만든다

- **WHEN** 버킷 주인 `orbivisor`가 없는 상태에서 버킷 두 개를 차례로 만든다
- **THEN** 첫 작업이 주인을 한 번 만들고 다음 작업은 주인의 키를 다시 읽는다. 게이트웨이에는 로컬 인증서와 일치할 때만 HTTPS로 연결한다
- **AND** 로컬 mon을 쓸 수 있으면 직접 명령을 실행한다. 그렇지 않으면 온라인 mon을 id 순으로 시도하고 S3 관리 RPC마다 60초를 둔다

#### Scenario: 버전 관리와 자동 삭제를 맞춘다

- **WHEN** 버전 관리를 켰다가 끄고 `expire_days=90`과 `old_versions_days=7`을 적용한다
- **THEN** 버전 관리는 `Enabled`에서 `Suspended`로 바뀐다. 한 번도 켜지 않은 버킷은 끈 상태를 따로 쓰지 않는다
- **AND** 수명 주기에 현재 버전 90일, 이전 버전 7일과 남은 삭제 표시 정리 규칙을 넣는다. 미완료 나눠 올리기 중단은 두 기간을 빼도 항상 7일이다

#### Scenario: 크기 제한만 두었다가 푼다

- **WHEN** 1 GiB 제한만 지정한다
- **THEN** mon에서 `--max-size=1073741824`와 `--max-objects=-1`을 함께 설정하고 제한을 켠다. 둘 다 없애면 제한을 끈다

#### Scenario: 반영하는 도중 스펙이 바뀐다

- **WHEN** 적용 시도 전후에 각각 최대 10초 동안 리더의 읽기 기준을 따라잡고 버킷을 재조회한다
- **THEN** 스펙이 달라졌으면 이전 시도가 실패했어도 새 스펙으로 반복한다. 삭제 중이면 적용을 중단하고 대상이 사라지면 실패한다
- **AND** 마지막 스펙을 반영하면 `applied_at`을 유닉스 밀리초로 적는다. 그대로인 마지막 스펙의 적용이 실패하면 Task와 버킷 상태에 오류를 남긴다

### Requirement: 삭제는 비어 있는 버킷을 기본으로 한다

API는 `DELETE /buckets/{key}`에서 객체 잠금과 `purge`의 조합을 확인한 뒤 삭제 표시를 하고 202와 `bucket-delete`를 반환하며 실행기는 기본 삭제 때 버킷이 비었는지 다시 확인해야 한다(SHALL).

#### Scenario: 잠긴 버킷에 객체가 남아 있다

- **WHEN** `purge=true`를 붙여 삭제한다
- **THEN** 버킷이 비었는지와 관계없이 409 `bucket_locked`다
- **AND** 같은 버킷을 기본 삭제하면 202로 접수한 뒤 Task가 `the bucket is not empty`로 실패한다. 준비된 버킷은 `deleting=false`로 돌아가고 기존 정책 재적용을 시도하며 삭제 실패 이유는 Task에만 남는다

#### Scenario: 삭제를 등록하지 못한다

- **WHEN** 생성·삭제 Task가 남은 버킷에 기본 삭제를 요청한다
- **THEN** 409 `bucket_busy`다. 미완료 적용 Task만으로는 막지 않는다
- **AND** 등록 가능한 경우 처음 `deleting=true`를 쓸 때 `If-Match` 또는 조회 리비전을 확인하고 기존 오류를 지운다. 이후 등록이 실패하면 이번에 붙인 삭제 표시를 풀려고 한다

#### Scenario: 미완성 버킷의 기록을 없앤다

- **WHEN** 생성이 실패한 잠금 없는 버킷을 `purge=true`로 지운다
- **THEN** 게이트웨이에서 같은 이름으로 확인된 빈 버킷은 함께 지운다. 객체가 있거나 존재 확인을 거절당하면 그 버킷을 건드리지 않고 관리 기록을 정리한다

### Requirement: 객체까지 지울 때는 게이트웨이에서 비운 뒤 관리 기록을 지운다

실행기는 준비된 잠금 없는 버킷의 `purge=true` 요청에서 접근 키로 새 요청을 하지 못하게 정책을 바꾸고 버킷을 비운 뒤 버킷·키 사용자·관리 기록 순으로 삭제해야 한다(SHALL).

#### Scenario: 객체가 한 번에 지울 수 있는 수보다 많다

- **WHEN** 객체 버전 1502개와 미완료 나눠 올리기 1개가 남아 있다
- **THEN** 작업 진행 단계는 `deleting-bucket`이다. 한 회에 나눠 올리기와 버전 목록을 각각 최대 1000개씩 처음부터 읽어 나눠 올리기 중단과 버전·삭제 표시 제거를 반복한다
- **AND** XML로 나타낼 수 없는 키는 개별 삭제한다. 잠긴 버전을 게이트웨이가 거절하면 실패한다

#### Scenario: 버킷을 비우지 못한다

- **WHEN** 지운 목록과 똑같은 비어 있지 않은 목록을 연이어 받는다
- **THEN** 반복을 멈추고 `deleting=true`와 `error`를 남긴다. 원인을 없애고 같은 삭제를 재요청할 수 있다
- **AND** 비운 뒤에도 `BucketNotEmpty`를 받으면 비우기와 버킷 삭제를 총 3회까지 진행한다

#### Scenario: 버킷이 이미 없어졌다

- **WHEN** 재시도에서 S3 버킷은 없고 접근 키와 관리 기록만 남아 있다
- **THEN** 남은 키 사용자를 지우고 버킷 기록을 삭제한 뒤 주인이 없어진 권한 부여를 정리한다. 관리 기록까지 없으면 삭제 작업을 성공으로 끝낸다

### Requirement: 접근 키의 이름과 수와 기한을 검사한다

API는 `POST /buckets/{key}/keys`에서 버킷마다 고유한 키 이름과 키 50개·허용 주소 8개 한도 및 선택한 만료 시각을 확인해야 한다(SHALL).

#### Scenario: 기본 설정과 이름 길이

- **WHEN** 준비된 버킷에 `{"name":"app"}`을 보낸다
- **THEN** 기본 권한은 `read_write`이고 만료와 주소 제한이 없다. `created_by`와 `created_at`에 요청자 이름과 생성 시각을 기록한다
- **AND** 이름은 영문 소문자·숫자·내부 하이픈으로 1~59자다. UUID 모양 등 공통 이름 검사 실패는 400 `invalid_request`, 공통 검사를 통과한 60~63자 이름은 400 `invalid_bucket`이다

#### Scenario: 미완성 키까지 50개 있다

- **WHEN** 이미 사용 중인 이름을 다시 요청한다
- **THEN** 생성 중인 키와 이름이 같아도 409 `bucket_key_exists`다. 다른 이름으로 51번째 키를 요청하면 400 `invalid_bucket`이다

#### Scenario: 만료와 허용 주소를 지정한다

- **WHEN** `expires_at`에 현재 이하의 유닉스 밀리초를 넣거나 `sources`에 유효한 주소 9개를 넣는다
- **THEN** 생성·수정 모두 400 `invalid_bucket`이다. 빈 주소 목록은 제한을 두지 않는다

### Requirement: 접근 키를 만들기 전에 전용 사용자 이름을 예약한다

API는 버킷에 접근 키 ID가 없는 키를 먼저 기록하고 전용 RGW 사용자를 만든 뒤 같은 사용자에 접근 키 ID를 연결해야 한다(SHALL).

#### Scenario: 두 사용자가 다른 키를 요청한다

- **WHEN** 동시에 들어온 키 생성이 같은 버킷 리비전을 읽는다
- **THEN** 각 키에 `ork-` 뒤 32자리 소문자 16진수가 오는 새 uid를 정한다. 저장 중 리비전 충돌이 나면 최신 스펙에서 다시 검사하고 수정한다
- **AND** mon은 키 사용자에 `--max-buckets=-1`을, 버킷 주인에 `--max-buckets=0`을 지정한다

#### Scenario: 사용자 생성 응답을 받지 못한다

- **WHEN** 사용자 생성 명령이 실패한다
- **THEN** 같은 uid로 키를 다시 조회한다. 끝내 키를 받지 못하면 사용자와 예약 기록 삭제를 시도한다
- **AND** Ceph에 계속 닿지 않으면 503 `ceph_unreachable`이고 정리하지 못한 예약에는 `access_key`가 없다. 키 이름으로 수정·교체·삭제하면 404다

### Requirement: 비밀 키를 생성과 교체 응답에서 한 번만 전달한다

API는 키 생성이나 교체가 저장되면 적용 작업의 결과와 함께 비밀 키를 `Cache-Control: no-store`인 201 응답에 한 번만 넣어야 한다(SHALL).

#### Scenario: 적용이 20초 안에 성공한다

- **WHEN** `bucket-apply`를 등록하고 기다리는 동안 성공을 확인한다
- **THEN** 응답에 `name`, `access_key`, `secret_key`, `applied=true`, `task` id가 있다. 버킷에는 접근 키 ID만 기록하고 비밀 키는 기록하지 않는다
- **AND** 이후 목록·단건·Task·이력·감사·매니페스트 조회와 사용자 생성 명령줄에는 비밀 키가 없다

#### Scenario: 적용 성공을 확인하지 못한다

- **WHEN** 적용 Task가 실패하거나 등록 후 20초가 지나도 성공을 확인하지 못한다
- **THEN** 201과 비밀을 주되 `applied=false`와 작업 id를 돌려준다. 작업을 등록하지 못한 경우에도 비밀을 주고 `task`는 생략한다

### Requirement: 버킷 정책에 키별 허용과 거절을 구분해 적는다

정책 생성기는 버킷과 그 객체에 대해 주인과 유효한 키 사용자만 전체 거절 대상에서 빼고 키마다 권한·만료·주소 조건을 반영해야 한다(SHALL).

#### Scenario: 꺼진 키와 미완성 키와 만료된 키가 있다

- **WHEN** 사용할 수 있는 키가 하나도 없는 버킷의 정책을 만든다
- **THEN** `NotPrincipal`에 주인만 넣은 `Deny`·`s3:*` 문장 하나가 남는다. 게이트웨이는 `BlockPublicAcls`와 `IgnorePublicAcls`를 켜고 `BlockPublicPolicy`와 `RestrictPublicBuckets`는 끈다

#### Scenario: 세 가지 접근 권한을 함께 쓴다

- **WHEN** `read_write`·`read_only`·`write_only` 키를 각각 발급한다
- **THEN** 읽기·쓰기는 목록·읽기·업로드·이전 버전 삭제까지 허용한다. 읽기 전용은 객체 쓰기·삭제와 나눠 올리기 중단을 거절한다
- **AND** 쓰기 전용은 `PutObject`·`AbortMultipartUpload`를 허용하고 읽기·목록·삭제는 거절한다. 어느 키에도 ACL 변경·버킷 설정 변경·버킷 삭제·보존 우회를 허용하지 않는다

#### Scenario: 기한과 출발지 제한이 모두 있다

- **WHEN** 만료가 UTC `03:04:05.999`이고 주소 대역을 지정한 유효한 키를 정책에 넣는다
- **THEN** 해당 키의 `DateGreaterThanEquals`는 `aws:CurrentTime`을 초 단위로 내린 `03:04:05Z`부터, `NotIpAddress`는 `aws:SourceIp`가 허용 대역 밖일 때부터 따로 `s3:*`를 거절한다

### Requirement: 키 수정과 삭제를 정책과 사용자 양쪽에 반영한다

API는 키 수정·삭제 후 202와 `bucket-apply`를 반환하며 실행기는 꺼진 키와 만료된 키를 정책에서 빼고 해당 사용자를 정지시켜야 한다(SHALL).

#### Scenario: 키를 끄고 다시 켠다

- **WHEN** `PATCH /buckets/{key}/keys/{name}`으로 `disabled=true`를 보낸다
- **THEN** 작업이 성공하면 정책에서 그 사용자가 빠지고 RGW 사용자도 정지된다. 사용자 정지 시도가 실패해도 정책 반영은 시도한다
- **AND** 만료되지 않은 키에 `disabled=false`와 `access=read_only`를 보내면 사용자를 다시 켜고 정책에 읽기 전용으로 넣는다

#### Scenario: 제한을 풀거나 주소를 바꾼다

- **WHEN** `expires_at=null`과 `sources=[]`를 보낸다
- **THEN** 일반 키의 기한과 주소 제한은 없어지고 생략한 권한은 유지된다. 주소를 지정하면 이전 목록을 통째로 교체한다

#### Scenario: 키를 삭제한다

- **WHEN** `DELETE /buckets/{key}/keys/{name}`을 호출한다
- **THEN** RGW 사용자를 먼저 제거하고 해당 uid를 스펙에서 뺀 뒤 정책 작업을 등록한다. 이미 없는 RGW 사용자는 제거된 것으로 본다
- **AND** 객체 삭제를 요청하지 않는다. 버킷이 삭제 중이면 키 수정·삭제는 409 `bucket_gone`이다

### Requirement: 교체한 키는 기존 기한과 겹침 종료 중 이른 때에 만료한다

API는 `POST /buckets/{key}/keys/{name}/rotate`에서 새 키에 원래 이름과 기존 설정을 주고 물러난 키에 `-old`를 붙여 겹침 종료 시각을 넘기지 않게 기한을 정해야 한다(SHALL).

#### Scenario: 기존 기한이 더 짧다

- **WHEN** 처음 발급한 지 2일 지나 1시간 뒤 만료될 키를 `overlap_hours` 없이 교체한다
- **THEN** 기본 겹침은 24시간이어도 옛 키의 기한은 1시간 뒤다. 새 키에는 교체 시작부터 원래 유효 기간인 2일 1시간을 부여한다
- **AND** 원래 기한이 없으면 새 키도 기한이 없다. 물러난 키는 `replaced=true`다

#### Scenario: 겹침을 없애거나 범위를 벗어난다

- **WHEN** `overlap_hours=0`으로 교체하고 정책 적용에 성공한다
- **THEN** 옛 키는 정책에서 빠지고 사용자는 정지된다. 겹침은 0~168시간이고 169는 400 `invalid_bucket`이다

#### Scenario: 교체 중 설정을 변경한다

- **WHEN** `app-new`로 임시 사용자를 만드는 동안 `app`을 비활성화한다
- **THEN** 새 키와 옛 키 모두 비활성 상태가 된다. 기존 키가 삭제됐다면 409 `conflict`로 끝나고 새 사용자를 정리하려고 한다

#### Scenario: 재교체하거나 물러난 키의 기한을 바꾼다

- **WHEN** `app-old`가 남은 채 `app`이나 물러난 키를 다시 교체한다
- **THEN** 409 `bucket_key_replacing`이다. 임시 이름 `app-new`와 충돌하면 409 `bucket_key_exists`다
- **AND** 물러난 키의 기한을 없애거나 수정 시점부터 168시간을 초과하게 바꾸면 409 `bucket_key_replaced`다

### Requirement: 대표 게이트웨이가 사용량을 갱신한다

버킷 관리자는 작업 배정과 같은 기준으로 고른 노드에서 5분마다 준비되고 삭제 중이 아닌 버킷의 사용량을 읽어 바뀐 값만 기록해야 한다(SHALL).

#### Scenario: 여러 종류의 객체를 보관한다

- **WHEN** 주인의 `bucket stats`에서 한 버킷의 두 사용량 항목이 각각 `size_actual=4096`이고 `num_objects`가 2와 1이다
- **THEN** `status.used_bytes=8192`, `status.objects=3`으로 합산한다. 결과에 없는 버킷의 기존 사용량은 그대로 둔다

#### Scenario: 점검할 노드가 없다

- **WHEN** 게이트웨이가 모두 응답하지 않거나 클러스터 복구로 작업이 보류 중이다
- **THEN** 그 회차에는 사용량 조회와 설정 복구 모두 실행하지 않는다

### Requirement: 주기 점검에서 남은 키를 정리하고 설정을 복구한다

버킷 관리자는 첫 회차부터 두 회차마다 미완료 버킷 Task가 없는 준비된 버킷에서 정리할 키를 지우고 게이트웨이 설정을 다시 맞춰야 한다(SHALL).

#### Scenario: 생성이 끝나지 않았거나 교체 기한이 지났다

- **WHEN** 10분 간격의 설정 점검 시 `access_key` 없이 생성 후 600000 ms가 지났거나 `replaced=true`인 키의 기한이 지났다
- **THEN** 사용자와 키 기록을 차례로 지우고 키마다 `bucket.key-removed`를 감사에 기록한다
- **AND** 일반 만료 키의 기록은 남겨 기한을 다시 설정할 수 있게 하고 정책에서는 뺀다

#### Scenario: 운영자가 게이트웨이의 정책과 제한을 따로 바꿨다

- **GIVEN** 이전 적용 시각이 있고 그 뒤 만료된 키나 버킷 오류가 없으며 점검 전후 스펙이 같다
- **WHEN** 점검이 정책과 크기 제한을 원래 값으로 되돌린다
- **THEN** `bucket.put-back` 감사 한 건에 `policy, quota`를 기록한다. 바뀐 설정이 없으면 기록하지 않는다
- **AND** 설정을 맞출 수 없으면 삭제 중이 아닌 버킷의 `error`에 이유를 적는다. 이후 성공하면 오류를 지운다

### Requirement: 제한 초과 임박과 키 만료 임박을 버킷마다 평가한다

리더는 `bucket_nearly_full`과 `bucket_key_expiring`을 버킷별로 평가하며 두 기본 규칙 모두 경고 등급과 지속 시간 0초를 사용해야 한다(SHALL).

#### Scenario: 크기는 10%지만 객체 수는 91%다

- **WHEN** 객체 수 제한 100개인 두 버킷에서 각각 90개와 91개를 사용한다
- **THEN** 사용량과 양수 제한을 둘 다 아는 항목 중 더 높은 비율이 90%를 넘은 두 번째 버킷만 `default-bucket-nearly-full` 조건이 참이다

#### Scenario: 기한이 다른 여러 키가 있다

- **WHEN** 일반 키가 6일과 8일 뒤에 만료되고 비활성 키와 교체로 물러난 키도 하루 뒤 만료된다
- **THEN** `default-bucket-key-expiring`은 6일 뒤 만료되는 키 이름만 담는다. 지금 유효하고 물러나지 않은 키가 정확히 7일 뒤 만료되어도 포함한다
- **AND** 두 조건 모두 노드 필터를 받지 않으며 기본 규칙 설치에는 전체 노드의 `s3-buckets` 지원이 필요하다

### Requirement: 선언형 버킷은 설정만 관리한다

선언형 적용기는 `S3Bucket`의 스토리지 폴더를 `metadata.folder` 경로로 다루고 접근 키를 비교·변경·내보내기 대상에서 제외해야 한다(SHALL).

#### Scenario: 키가 있는 버킷을 다시 적용한다

- **WHEN** `/team`에 `lock_days=7`로 만든 버킷에 키를 추가하고 같은 문서로 `POST /apply?dry_run=true`를 호출한다
- **THEN** 잠금에 따른 버전 관리를 반영하고 키는 비교에서 빼므로 `unchanged`다. 잠금 기간을 9일로 바꿔 적용해도 기존 키는 남는다
- **AND** `spec.keys`를 직접 적으면 어댑터가 거절한다. `GET /manifests?kinds=S3Bucket`에도 키나 uid가 없고 CLI의 종류별 파일 이름은 `330-s3-buckets.yaml`이다

#### Scenario: 변경 계획과 실행을 구분한다

- **WHEN** 기존 버킷에 다른 폴더나 잠금 유무 변경을 선언한다
- **THEN** 폴더 변경은 `immutable`, 잠금 유무 변경은 `bucket_lock_at_creation`으로 막힌다
- **AND** 한도·버전 관리·잠금 기간·자동 삭제 설정은 수정 대상이다. 같은 의존 단계에서 버킷은 `SharedFolder` 다음, `Vm` 전에 처리한다. 생성·수정·삭제 모두 해당 Task의 결과를 기다린다

#### Scenario: 가지치기하거나 삭제한 버킷을 이력에서 되살린다

- **WHEN** 데이터 보호가 켜진 적용 묶음에서 `prune_data` 없이 버킷을 가지치기한다
- **THEN** `protected`로 막힌다. 삭제에 동의해도 선언형 삭제는 `purge=false`다
- **AND** 삭제된 버킷의 이력 복원 계획은 객체와 접근 키가 복원되지 않는다는 `objects_not_restored` 경고를 준다

### Requirement: 버킷 명령은 지정한 설정을 바꾸고 작업 완료를 기다린다

CLI의 `bucket` 명령은 조회 결과를 출력하고 생성·변경·삭제를 접수하면 해당 Task를 기다려야 한다(SHALL).

#### Scenario: 목록과 접속 정보를 읽는다

- **WHEN** `bucket list`, `bucket get logs`, `bucket connection logs --ca-file ca.pem`을 차례로 실행한다
- **THEN** 목록에는 이름·사용량·크기 제한·객체 수·버전 관리·잠금 일수·키 수·상태가 나오고 단건은 JSON이다. 연결 명령은 끝점과 리전을 보이고 CA 인증서를 저장한다
- **AND** `ca_pem`이 없는 응답에 `--ca-file`을 지정하면 오류다

#### Scenario: 두 자동 삭제 기간 중 하나를 바꾼다

- **WHEN** `bucket create logs --quota 1G --expire-days 90` 뒤 `bucket set logs --old-versions-days 7 --no-quota`를 실행한다
- **THEN** 생성 시 1 GiB로 설정하고 수정 시 기존 기간을 조회해 90일과 7일을 함께 보내며 `quota_bytes=null`로 크기 제한만 푼다
- **AND** `--no-max-objects`는 객체 수 제한을 풀고 `--no-expire`는 두 기간을 지운다. 설정 인자가 하나도 없으면 수정 요청을 보내지 않는다

#### Scenario: 비어 있지 않은 버킷을 삭제한다

- **WHEN** `bucket delete logs --purge`를 실행한다
- **THEN** `--yes`가 없으면 요청하지 않는다. 확인하면 `purge=true`로 삭제하고 Task를 기다린다. `--purge`를 생략하면 기본 삭제 요청이다

### Requirement: 키 명령은 비밀을 화면 또는 새 파일 한 곳으로 보낸다

CLI의 `bucket key` 명령은 생성·교체 직후 비밀을 한 번 출력하며 `--out`을 지정하면 대신 새 자격 증명 파일에만 써야 한다(SHALL).

#### Scenario: 새 키를 파일로 받는다

- **WHEN** `bucket key create logs app --access read-only --expires-in 90 --out app.credentials`를 실행한다
- **THEN** 요청 전에 권한 0600으로 새 파일을 열며 이미 있는 파일이면 요청하지 않는다. 성공하면 AWS 자격 증명 형식으로 기록하고 표준 출력에서 비밀은 뺀다
- **AND** 요청이 실패하면 빈 파일 제거를 시도한다. 발급 뒤 파일 쓰기가 실패하면 교체를 안내한다

#### Scenario: 키를 교체하고 목록을 읽는다

- **WHEN** `bucket key rotate logs app --overlap 2` 후 `bucket key list logs`를 실행한다
- **THEN** 교체 응답의 비밀은 첫 명령에만 나온다. `applied=false`이면 아직 적용되지 않았다고 경고한다. 목록은 버킷의 키를 읽어 접근 키 ID·권한·기한·허용 주소와 상태를 보인다

#### Scenario: 키 제한을 바꾸거나 삭제한다

- **WHEN** `bucket key set logs app --any-source --disable --no-expiry`를 실행한다
- **THEN** `sources=[]`·`disabled=true`·`expires_at=null`만 보내고 Task를 기다린다. `--expires-in`은 1~3650일이고 `--source`는 쉼표로 나눈다
- **AND** `bucket key delete logs app`은 `--yes`가 있어야 요청하고 Task를 기다린다

### Requirement: 웹은 버킷 상태에 맞춰 생성과 재시도와 삭제를 제공한다

웹은 `/buckets`와 `/buckets/:name`에서 버킷 목록을 5초마다 다시 읽고 권한과 생성·적용·삭제 상태에 따라 동작을 구분해야 한다(SHALL).

#### Scenario: 아직 버킷을 만들 수 없다

- **WHEN** 목록에서 기능 미지원이 확인되거나 Ceph를 읽을 수 있는 사용자가 S3가 꺼진 빈 목록을 연다
- **THEN** 전자는 업그레이드 안내를, 후자는 Ceph 화면으로 가는 링크를 보인다. 둘 다 생성 단추를 숨긴다
- **AND** 그 밖에는 어딘가에 `storage.allocate`가 있어야 생성 단추를 보인다

#### Scenario: 생성하다 실패한 버킷을 다시 저장한다

- **WHEN** 생성 시 잠금을 선택하고 기본 기간을 유지한다
- **THEN** 버전 관리가 선택된 채 잠기고 30일을 보낸다. 생성 실패 시 키 추가는 비활성이고 변경 없이 저장하면 빈 객체 `{}`를 PATCH하여 생성에 다시 도전한다
- **AND** 수정 시 바뀐 설정만 보내고 `If-Match`를 붙이지 않는다. 입력한 크기의 단위는 GiB다

#### Scenario: 버킷을 삭제하거나 삭제를 재시도한다

- **WHEN** 할당 권한이 있는 사용자가 삭제를 연다
- **THEN** 이름을 다시 입력해야 한다. 생성 실패 상태이거나 잠긴 버킷에는 객체까지 지우는 선택을 보이지 않는다
- **AND** 잠금 없는 준비된 버킷에서 선택하면 `purge=true`를 보낸다. 삭제 실패 상태에서는 수정은 숨기고 삭제를 다시 할 수 있게 한다

### Requirement: 웹은 발급 직후에만 비밀과 연결 설정을 함께 보여 준다

웹은 `bucket.keys`를 가진 사용자의 키 생성·교체가 성공하면 별도 창에 비밀과 연결 설정을 표시하고 사용자가 보관을 확인하면 창의 비밀을 없애야 한다(SHALL).

#### Scenario: 접근 키 추가와 교체를 선택한다

- **WHEN** 권한이 있는 사용자가 삭제 중이 아닌 준비된 버킷을 연다
- **THEN** 키가 50개면 추가를 막는다. 추가 화면은 중복 이름과 허용 주소 9개를 전송 전에 막고 기한은 무기한·30일·90일·365일 중에서 받는다
- **AND** 교체 선택은 기본 24시간이고 0·1·24·72·168시간을 제공한다. 물러난 키의 교체는 막는다. 기본 `viewer`도 이름·접근 키 ID·상태·권한·기한·허용 주소를 볼 수 있으나 비밀 키와 관리 동작은 보이지 않는다

#### Scenario: 쓰기 전용 키를 받았다

- **WHEN** 키 발급 뒤 설정 예를 열고 Esc를 누른다
- **THEN** 비밀 창은 닫히지 않는다. 바깥 클릭도 막는다. AWS CLI 예에서 목록 조회 명령을 빼고 `rclone`과 환경 변수 예도 제공한다
- **AND** 보관을 확인하면 창이 닫히고 일반 연결 안내에는 키 입력 자리만 남는다. CA가 있으면 `orbivisor-ca.pem`을 내려받을 수 있다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 읽을 수 있는 버킷만 조회한다 | `crates/orbivisor-api/src/buckets.rs::list_buckets` `crates/orbivisor-api/src/buckets.rs::get_bucket` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/authz/mod.rs::require` `crates/orbivisor-api/src/watch.rs::judge` `crates/orbivisor-api/src/authz/owners.rs::of_event` `crates/orbivisor-api/src/inventory.rs::entry_of` | `crates/orbivisor-api/tests/buckets.rs::buckets_follow_their_folder` | 시험 |
| 버킷과 접근 키의 쓰기 권한을 나눈다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/buckets.rs::create_bucket` `crates/orbivisor-api/src/authz/mod.rs::require_new` `crates/orbivisor-api/src/authz/mod.rs::require_in_folder` `crates/orbivisor-types/src/authz.rs::builtin_privileges` | `crates/orbivisor-api/tests/buckets.rs::buckets_follow_their_folder` | 시험 |
| S3 설정에서 접속 정보를 가져온다 | `crates/orbivisor-api/src/buckets.rs::get_bucket_connection` `crates/orbivisor-api/src/buckets.rs::enabled` | `crates/orbivisor-api/tests/buckets.rs::buckets_follow_their_folder` | 시험 |
| 버킷 작업은 기능을 확인하고 응답하는 게이트웨이에 맡긴다 | `crates/orbivisor-api/src/buckets.rs::create_bucket` `crates/orbivisor-api/src/buckets.rs::gateway_node` `crates/orbivisor-api/src/cluster.rs::missing_feature` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` | `crates/orbivisor-api/tests/buckets.rs::bad_requests_are_refused` | 시험 |
| 버킷 이름과 설정값의 범위를 검사한다 | `crates/orbivisor-api/src/buckets.rs::check_new` `crates/orbivisor-types/src/bucket.rs::validate_name` `crates/orbivisor-types/src/bucket.rs::BucketSpec::validate` `crates/orbivisor-api/src/error.rs::from` | `crates/orbivisor-types/src/bucket.rs::bucket_names_follow_s3_without_dots` `crates/orbivisor-types/src/bucket.rs::bucket_settings_are_checked` `crates/orbivisor-api/tests/buckets.rs::bad_requests_are_refused` `crates/orbivisor-api/tests/buckets.rs::buckets_follow_their_folder` | 시험 |
| 폴더 디스크 할당량에는 버킷 크기 제한을 더한다 | `crates/orbivisor-api/src/buckets.rs::check_limit` `crates/orbivisor-api/src/buckets.rs::check_folder` `crates/orbivisor-api/src/folders.rs::patch_folder` `crates/orbivisor-api/src/folders.rs::move_one` `crates/orbivisor-cluster/src/folders.rs::quota_check` `crates/orbivisor-types/src/quota.rs::of_member_value` | `crates/orbivisor-api/tests/buckets.rs::a_quota_folder_needs_a_size` `crates/orbivisor-cluster/src/folders.rs::disk_quota_counts_bucket_limits_with_vm_disks` | 시험 |
| 객체 잠금은 생성 때만 켜고 버전 관리를 유지한다 | `crates/orbivisor-api/src/buckets.rs::check_new` `crates/orbivisor-api/src/buckets.rs::patch_bucket` `crates/orbivisor-types/src/bucket.rs::BucketSpec::validate` `crates/orbivisor-store/src/backend/s3_admin.rs::sync` | `crates/orbivisor-api/tests/buckets.rs::a_locked_bucket_that_is_not_empty_is_kept` `crates/orbivisor-api/tests/buckets.rs::buckets_are_declared_without_their_keys` `crates/orbivisor-store/src/backend/s3_admin.rs::settings_are_written_once_and_put_back` | 시험 |
| 생성 작업은 게이트웨이 설정까지 끝내야 준비 상태가 된다 | `crates/orbivisor-api/src/buckets.rs::create_bucket` `crates/orbivisor-api/src/buckets.rs::patch_bucket` `crates/orbivisor-api/src/tasks/bucket.rs::create` `crates/orbivisor-api/src/tasks/bucket.rs::perform` `crates/orbivisor-store/src/backend/s3_admin.rs::exists` | `crates/orbivisor-api/tests/buckets.rs::a_bucket_is_made_and_kept_as_declared` `crates/orbivisor-api/tests/buckets.rs::creating_again_goes_on` `crates/orbivisor-api/tests/buckets.rs::an_unmade_bucket_leaves_the_objects_alone` `crates/orbivisor-types/src/bucket.rs::bucket_storage_format_is_stable` | 시험 |
| 버킷 설정은 전달한 항목만 바꾼다 | `crates/orbivisor-api/src/buckets.rs::BucketPatch` `crates/orbivisor-api/src/buckets.rs::patch_bucket` `crates/orbivisor-api/src/buckets.rs::check_idle` `crates/orbivisor-api/src/resources.rs::if_match` `crates/orbivisor-api/src/error.rs::from` | — | 코드 |
| 같은 노드에서 버킷별로 순서를 지키고 중단을 기록한다 | `crates/orbivisor-api/src/tasks.rs::queue` `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-api/src/tasks/failure.rs::resolve` `crates/orbivisor-api/src/disk_move.rs::cancel_task` `crates/orbivisor-store/src/backend/s3_admin.rs::LIMIT` `crates/orbivisor-api/src/bucket_keeper.rs::keep` | — | 코드 |
| 최신 스펙에 맞춰 게이트웨이와 Ceph 설정을 적용한다 | `crates/orbivisor-api/src/tasks/bucket.rs::owner` `crates/orbivisor-api/src/tasks/bucket.rs::apply` `crates/orbivisor-api/src/tasks/bucket.rs::apply_once` `crates/orbivisor-api/src/ceph.rs::run_admin` `crates/orbivisor-api/src/s3_agent.rs::bucket` `crates/orbivisor-store/src/backend/s3_admin.rs::sync` `crates/orbivisor-types/src/bucket.rs::lifecycle_xml` `crates/orbivisor-driver/src/ceph/s3_users.rs::set_s3_quota` | `crates/orbivisor-api/tests/buckets.rs::a_bucket_is_made_and_kept_as_declared` `crates/orbivisor-store/src/backend/s3_admin.rs::the_client_refuses_another_certificate` `crates/orbivisor-store/src/backend/s3_admin.rs::versioning_that_was_never_on_is_left_alone` `crates/orbivisor-types/src/bucket.rs::lifecycle_always_ends_unfinished_uploads` `crates/orbivisor-driver/src/ceph/s3_users.rs::limits_are_set_together_and_turned_off_together` | 시험 |
| 삭제는 비어 있는 버킷을 기본으로 한다 | `crates/orbivisor-api/src/buckets.rs::delete_bucket` `crates/orbivisor-api/src/buckets.rs::check_idle` `crates/orbivisor-api/src/tasks/bucket.rs::check_delete` `crates/orbivisor-api/src/tasks/bucket.rs::check_unready` `crates/orbivisor-api/src/tasks/bucket.rs::release` `crates/orbivisor-store/src/backend/s3_admin.rs::is_empty` | `crates/orbivisor-api/tests/buckets.rs::a_locked_bucket_that_is_not_empty_is_kept` `crates/orbivisor-api/tests/buckets.rs::an_unmade_bucket_leaves_the_objects_alone` | 시험 |
| 객체까지 지울 때는 게이트웨이에서 비운 뒤 관리 기록을 지운다 | `crates/orbivisor-api/src/tasks/bucket.rs::run` `crates/orbivisor-api/src/tasks/bucket.rs::delete` `crates/orbivisor-api/src/tasks/bucket.rs::empty_out` `crates/orbivisor-store/src/backend/s3_admin.rs::clear_page` `crates/orbivisor-store/src/backend/s3_admin.rs::delete` `crates/orbivisor-api/src/permissions.rs::drop_orphans` | `crates/orbivisor-api/tests/buckets.rs::deleting_with_objects_empties_the_bucket_first` `crates/orbivisor-api/tests/buckets.rs::clearing_stops_when_objects_do_not_go_away` `crates/orbivisor-store/src/backend/s3_admin.rs::clearing_takes_versions_markers_and_uploads` `crates/orbivisor-store/src/backend/s3_admin.rs::a_locked_version_stops_the_clearing` | 시험 |
| 접근 키의 이름과 수와 기한을 검사한다 | `crates/orbivisor-api/src/buckets.rs::create_bucket_key` `crates/orbivisor-api/src/buckets.rs::check_key_name` `crates/orbivisor-api/src/buckets.rs::check_expiry` `crates/orbivisor-api/src/resources.rs::check_name` `crates/orbivisor-types/src/bucket.rs::BucketSpec::validate` | `crates/orbivisor-api/tests/buckets.rs::a_key_that_cannot_be_made_has_no_power` `crates/orbivisor-api/tests/buckets.rs::a_disabled_key_is_stopped_twice` `crates/orbivisor-types/src/bucket.rs::bucket_settings_are_checked` | 시험 |
| 접근 키를 만들기 전에 전용 사용자 이름을 예약한다 | `crates/orbivisor-api/src/buckets.rs::make_user` `crates/orbivisor-api/src/buckets.rs::change` `crates/orbivisor-api/src/buckets.rs::finish` `crates/orbivisor-api/src/buckets.rs::discard` `crates/orbivisor-api/src/buckets.rs::find_key` `crates/orbivisor-types/src/bucket.rs::new_uid` `crates/orbivisor-driver/src/ceph/s3_users.rs::create_s3_user` | `crates/orbivisor-api/tests/buckets.rs::a_key_that_cannot_be_made_has_no_power` `crates/orbivisor-api/tests/buckets.rs::rotating_follows_what_happened_meanwhile` `crates/orbivisor-driver/src/ceph/s3_users.rs::key_users_cannot_make_buckets_and_the_owner_has_no_limit` `crates/orbivisor-types/src/bucket.rs::a_key_lives_until_it_expires` | 시험 |
| 비밀 키를 생성과 교체 응답에서 한 번만 전달한다 | `crates/orbivisor-api/src/buckets.rs::hand_over` `crates/orbivisor-api/src/buckets.rs::BucketKeyCreated` `crates/orbivisor-api/src/buckets.rs::create_bucket_key` `crates/orbivisor-api/src/buckets.rs::rotate_bucket_key` `crates/orbivisor-types/src/bucket.rs::BucketKey` | `crates/orbivisor-api/tests/buckets.rs::the_secret_is_returned_once` `crates/orbivisor-api/tests/buckets.rs::rotating_keeps_the_old_key_for_the_overlap` `crates/orbivisor-driver/src/ceph/s3_users.rs::a_secret_never_shows_in_debug_or_errors` | 시험 |
| 버킷 정책에 키별 허용과 거절을 구분해 적는다 | `crates/orbivisor-types/src/bucket_policy.rs::bucket_policy` `crates/orbivisor-types/src/bucket_policy.rs::actions` `crates/orbivisor-types/src/bucket_policy.rs::time` `crates/orbivisor-types/src/bucket.rs::live` `crates/orbivisor-store/src/backend/s3_admin.rs::PUBLIC_ACCESS` `crates/orbivisor-store/src/backend/s3_admin.rs::sync` | `crates/orbivisor-types/src/bucket_policy.rs::the_wall_names_only_the_owner_and_live_keys` `crates/orbivisor-types/src/bucket_policy.rs::every_access_denies_what_it_does_not_allow` `crates/orbivisor-types/src/bucket_policy.rs::expiry_and_sources_are_separate_denies` `crates/orbivisor-store/src/backend/s3_admin.rs::settings_are_written_once_and_put_back` | 시험 |
| 키 수정과 삭제를 정책과 사용자 양쪽에 반영한다 | `crates/orbivisor-api/src/buckets.rs::patch_bucket_key` `crates/orbivisor-api/src/buckets.rs::delete_bucket_key` `crates/orbivisor-api/src/tasks/bucket.rs::switch_users` `crates/orbivisor-api/src/tasks/bucket.rs::apply_once` `crates/orbivisor-driver/src/ceph/s3_users.rs::enable_s3_user` `crates/orbivisor-driver/src/ceph/s3_users.rs::remove_s3_user` | `crates/orbivisor-api/tests/buckets.rs::a_disabled_key_is_stopped_twice` `crates/orbivisor-driver/src/ceph/s3_users.rs::a_missing_user_is_only_an_error_when_it_is_needed` | 시험 |
| 교체한 키는 기존 기한과 겹침 종료 중 이른 때에 만료한다 | `crates/orbivisor-api/src/buckets.rs::rotate_bucket_key` `crates/orbivisor-api/src/buckets.rs::patch_bucket_key` `crates/orbivisor-api/src/buckets.rs::finish` `crates/orbivisor-api/src/buckets.rs::make_user` | `crates/orbivisor-api/tests/buckets.rs::rotating_keeps_the_old_key_for_the_overlap` `crates/orbivisor-api/tests/buckets.rs::rotating_follows_what_happened_meanwhile` | 시험 |
| 대표 게이트웨이가 사용량을 갱신한다 | `crates/orbivisor-api/src/bucket_keeper.rs::BUCKET_KEEPER_INTERVAL` `crates/orbivisor-api/src/bucket_keeper.rs::run` `crates/orbivisor-api/src/bucket_keeper.rs::keep` `crates/orbivisor-api/src/buckets.rs::gateway_node` `crates/orbivisor-driver/src/ceph/s3_users.rs::s3_usage` | `crates/orbivisor-api/tests/buckets.rs::drift_is_put_back_and_recorded` `crates/orbivisor-api/tests/buckets.rs::only_the_first_answering_gateway_reconciles` `crates/orbivisor-driver/src/ceph/s3_users.rs::usage_counts_every_kind_of_object` | 시험 |
| 주기 점검에서 남은 키를 정리하고 설정을 복구한다 | `crates/orbivisor-api/src/bucket_keeper.rs::keep` `crates/orbivisor-api/src/bucket_keeper.rs::finished` `crates/orbivisor-api/src/bucket_keeper.rs::moved_on` `crates/orbivisor-api/src/bucket_keeper.rs::settle` `crates/orbivisor-api/src/tasks/bucket.rs::apply` | `crates/orbivisor-api/tests/buckets.rs::finished_keys_are_removed` `crates/orbivisor-api/tests/buckets.rs::drift_is_put_back_and_recorded` `crates/orbivisor-api/tests/buckets.rs::only_the_first_answering_gateway_reconciles` `crates/orbivisor-api/src/bucket_keeper.rs::only_unfinished_and_rotated_keys_are_removed` `crates/orbivisor-api/src/bucket_keeper.rs::an_expired_key_is_not_a_change_from_outside` | 시험 |
| 제한 초과 임박과 키 만료 임박을 버킷마다 평가한다 | `crates/orbivisor-api/src/alerts/engine.rs::bucket_full_findings` `crates/orbivisor-api/src/alerts/engine.rs::bucket_key_findings` `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` `crates/orbivisor-types/src/alert.rs::default_safety_rules` | `crates/orbivisor-api/tests/alerts.rs::buckets_raise_alerts` `crates/orbivisor-types/src/alert.rs::bucket_conditions` | 시험 |
| 선언형 버킷은 설정만 관리한다 | `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::to_manifest` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::to_store` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::normalize` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::precheck` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::update` `crates/orbivisor-api/src/declarative/kinds/s3_bucket.rs::delete` `crates/orbivisor-api/src/declarative/kinds/mod.rs::ORDER` `crates/orbivisor-api/src/declarative/plan.rs::plan_doc` `crates/orbivisor-api/src/declarative/plan.rs::delete_step` `crates/orbivisor-api/src/declarative/apply.rs::run_step` `crates/orbivisor-api/src/history.rs::restore_doc` `crates/orbivisor-types/src/manifest.rs::holds_data` `crates/orbivisorctl/src/declarative.rs::export_file` | `crates/orbivisor-api/tests/buckets.rs::buckets_are_declared_without_their_keys` | 시험 |
| 버킷 명령은 지정한 설정을 바꾸고 작업 완료를 기다린다 | `crates/orbivisorctl/src/bucket.rs::bucket` `crates/orbivisorctl/src/bucket.rs::BucketCmd` `crates/orbivisorctl/src/client.rs::wait_task` | `crates/orbivisorctl/src/bucket.rs::lists_buckets_and_their_keys` `crates/orbivisorctl/src/bucket.rs::a_change_sends_only_what_was_given` `crates/orbivisorctl/src/bucket.rs::deleting_needs_yes` | 시험 |
| 키 명령은 비밀을 화면 또는 새 파일 한 곳으로 보낸다 | `crates/orbivisorctl/src/bucket.rs::key` `crates/orbivisorctl/src/bucket.rs::SecretFile::open` `crates/orbivisorctl/src/bucket.rs::SecretFile::keep` `crates/orbivisorctl/src/bucket.rs::show` `crates/orbivisorctl/src/bucket.rs::KeyCmd` | `crates/orbivisorctl/src/bucket.rs::the_secret_goes_to_one_place` `crates/orbivisorctl/src/bucket.rs::lists_buckets_and_their_keys` `crates/orbivisorctl/src/bucket.rs::a_change_sends_only_what_was_given` `crates/orbivisorctl/src/bucket.rs::deleting_needs_yes` | 시험 |
| 웹은 버킷 상태에 맞춰 생성과 재시도와 삭제를 제공한다 | `web/src/buckets/BucketsPage.tsx::BucketsPage` `web/src/buckets/BucketPage.tsx::BucketView` `web/src/buckets/BucketForm.tsx::BucketSheet` `web/src/buckets/DeleteBucket.tsx::DeleteBucketDialog` `web/src/buckets/buckets.ts::useBuckets` `web/src/buckets/buckets.ts::bucketState` `web/src/buckets/buckets.ts::changedSettings` | `web/src/buckets/buckets.test.tsx` | 시험 |
| 웹은 발급 직후에만 비밀과 연결 설정을 함께 보여 준다 | `web/src/buckets/BucketPage.tsx::BucketView` `web/src/buckets/keys.tsx::KeysTable` `web/src/buckets/keys.tsx::KeySheet` `web/src/buckets/SecretDialog.tsx::SecretDialog` `web/src/buckets/ConnectionGuide.tsx::ConnectionGuide` `web/src/buckets/buckets.ts::snippet` `web/src/buckets/buckets.ts::keyErrors` | `web/src/buckets/buckets.test.tsx` | 시험 |

## 확인 메모

- **계보** — `docs/superpowers/specs/2026-12-30-plan195-s3-design.md` §3~§8이 버킷과 키 모델, 자동 복구 및 Ceph 19.2.9 컨테이너 실험을 설명한다. `docs/superpowers/plans/2026-12-30-plan195-s3-2-buckets.md` 작업 3~7은 구현·시험 범위를 정한다. `crates/orbivisor-api/tests/buckets.rs`는 모의 HTTPS 게이트웨이와 mon 명령 실행기를 쓴다. 설계의 컨테이너 실험과 제품 전체의 실장비 검증은 구분한다.
- **문서와 코드의 차이**
  - `docs/guide/storage.md` S3 버킷 절의 잠금 삭제 오류 409 `bucket_locked`는 `purge=true`에 한한다. 일반 삭제는 접수 후 비어 있지 않으면 작업이 실패한다. 같은 절의 90% 경보는 크기·개수 중 높은 비율이 정확히 90%일 때는 울리지 않는다.
  - 같은 절의 교체 예시는 옛 키가 24시간 더 유효하다고 설명한다. 실제로는 앞선 만료가 우선이고, 겹침이 끝나면 정책에서 막아도 이름과 사용자는 주기 점검까지 남을 수 있다.
  - 설계 §3은 잠긴 빈 버킷을 관리 명령으로 지운다고 설명한다. 실행기는 S3의 삭제 요청을 보낸다. 설계 §4는 정책의 권한별 허용 목록에 주인도 넣지만 `bucket_policy`는 주인을 전체 거절의 예외에만 넣는다. 계획 2부 작업 6의 파일 옵션은 `--output`이고 구현과 안내서는 `--out`이다.
  - `docs/guide/declarative.md`의 종류·내보내기 표에 `S3Bucket`이 없고 가지치기 설명의 데이터 보호 대상에도 빠져 있다. 구현은 두 곳 모두 포함한다.
- **시험이 없는 시나리오** — 근거에 시험을 든 요구사항 중 아래 조건은 소스에서만 확인했다.
  - 조회·접수에서 목록 정렬과 폴더 이동 사건, 인벤토리 요약, 루트 생략, 별도 인증서·기본 포트, S3 미설정, 롤백과 다중 게이트웨이 선택, 잘못된 본문 형식, 버킷 이동 시 제한 검사와 Task 등록 실패 정리.
  - 작업에서 mon 간 재시도와 시간 제한, 기존 객체의 보존 기간, 적용 중 스펙 변경, 삭제 표시의 리비전 충돌·등록 실패, 존재 확인 거절, 삭제 3회 제한, 사라진 버킷의 사용자·권한 정리.
  - 키에서 긴 이름과 UUID 거절, 동시 생성 리비전 재시도, 생성 응답 유실 후 재조회, 미완성 키의 단건 조작, 적용 미확인 응답, 정책의 공개 차단 네 값, 정지 실패 뒤 정책 적용, 주소와 기한 해제, 임시 이름 충돌.
  - 주기 점검의 실제 간격·복구 보류, 점검 응답에 없는 버킷의 사용량 보존, 정확히 7일인 경보와 기본 규칙 설치 조건. 선언형 종류 순서·파일명, 잠금·폴더 변경 거절과 가지치기 보호는 코드로 확인했다. 선언형 시험의 `blocked <= 1`은 잠금 해제 차단을 직접 단언하지 않는다.
  - CLI의 생성 옵션, CA 저장 실패, `--no-max-objects`·`--no-expire`, 기한 인자 범위, 요청·파일 쓰기 오류와 미적용 경고. 웹의 5초 갱신, 기능 미지원, 50개 제한과 전체 선택지, 잠긴 버킷의 삭제 선택, 비밀 창 바깥 클릭과 CA 다운로드.
- **다루지 않는 것** — S3 게이트웨이 구성·인증서·가상 IP는 `s3-gateway`, 공통 실행기는 `tasks`, 폴더 이동·할당량·권한은 `folder-members`·`folder-quotas`·`permissions`, 공통 구독·목록은 `watch-stream`·`inventory-view`, 경보 설치·평가는 `alert-defaults`·`alert-rules`, 선언형 실행·내보내기·가지치기·이력은 `declarative-apply`·`manifest-export`·`apply-sets`·`config-history`, 백업 저장소로 연결하는 일은 `backup-stores`에서 다룬다.
- **남은 의문**
  - 결함 의심 `Q-2069` — 폴더에만 권한을 받은 사용자는 버킷 Task 목록을 보더라도 단건 조회가 404가 되어 CLI의 완료 대기가 실패할 수 있다. 목록용 `crates/orbivisor-api/src/authz/owners.rs::load`는 버킷의 폴더를 읽지만 단건용 `crates/orbivisor-api/src/authz/owners.rs::around_task`는 읽지 않아 `crates/orbivisor-api/src/authz/owners.rs::task`가 폴더 없는 대상으로 처리한다. `crates/orbivisorctl/src/client.rs::poll_task`는 단건을 조회한다. 폴더 시험은 관리자 계정으로 기다린다. 코드로만 확인, 재현하지 않음.
  - 결함 의심 `Q-2070` — 존재하지 않는 버킷의 연결 조회가 S3 설정만 있으면 200이 될 수 있다. `crates/orbivisor-api/src/authz_routes.rs::check`는 없는 객체의 404를 핸들러에 맡기는데 `crates/orbivisor-api/src/buckets.rs::get_bucket_connection`은 버킷을 조회하지 않는다. 코드로만 확인, 재현하지 않음.
  - 결함 의심 `Q-2071` — `crates/orbivisor-api/src/buckets.rs::check_new`는 UUID 모양도 버킷 이름 규칙에 맞으면 받지만 `crates/orbivisor-api/src/resources.rs::lookup`은 이를 id로만 찾고 `crates/orbivisor-api/src/declarative/plan.rs::check_documents`는 이런 이름을 거절한다. 이름으로 관리하거나 내보낸 문서를 다시 적용하기 어렵다. 코드로만 확인, 재현하지 않음.
  - 결함 의심 `Q-2072` — 기존 키가 1시간 뒤 만료돼도 24시간 교체를 선택하면 `web/src/buckets/SecretDialog.tsx::SecretDialog`와 `crates/orbivisorctl/src/bucket.rs::key`는 24시간 쓸 수 있다고 안내한다. `crates/orbivisor-api/src/buckets.rs::rotate_bucket_key`는 더 이른 시각을 유지하므로 프로그램 전환 전에 접속이 끊길 수 있다. 안내 차이는 코드로만 확인, 재현하지 않음.
  - 결함 의심 — `Q-2058` 모의 재현. 객체 수만 제한했을 때 `web/src/buckets/BucketPage.tsx::BucketView`는 크기 제한이 있어야 객체 수 제한도 그리므로 현재 개수만 보이고 사용량에 ‘제한 없음’이 표시된다. `crates/orbivisor-api/src/alerts/engine.rs::bucket_full_findings`는 두 한도를 따로 본다.
  - 결함 의심 `Q-2073` — `web/src/buckets/SecretDialog.tsx::SecretDialog`와 `web/src/buckets/buckets.ts::snippet`은 읽기 전용 키에도 AWS CLI와 rclone의 업로드 예를 보여 준다. `crates/orbivisor-types/src/bucket_policy.rs::actions`에서 읽기 전용은 객체 쓰기를 거절한다. 목록을 포함한 예시 문자열은 모의 생성했고 읽기 전용도 같은 인수로 호출하는 경로는 코드로 확인했다.
