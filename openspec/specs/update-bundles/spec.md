# update-bundles

> 기준 main `1100a375` (2026-12-31) · 도메인 lifecycle · 계보 계획 152, 169, 179, 199, 200 · 안내서 `docs/guide/patching.md#업데이트-파일로-올리기`

## Purpose

관리자는 서명한 업데이트 파일 하나를 올려 노드마다 설치할 패키지를 미리 준비한다. 클러스터는 묶음의 목록과 준비 결과를 보관하고, 각 노드는 실제 파일을 확인한 뒤 설치한다.

## Requirements

### Requirement: 조회와 쓰기에 필요한 권한이 다르다

API는 목록에 루트 `cluster.read`, 업로드·준비·삭제에 루트 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 인증과 권한

- **WHEN** 인증 없이 또는 관리 권한이 없는 사용자로 `POST /update-bundles`를 호출한다
- **THEN** 각각 401과 403이다

#### Scenario: 목록 확인

- **WHEN** 읽기 권한으로 `GET /update-bundles`를 호출한다
- **THEN** 200으로 릴리스 키 유무를 나타내는 `key`와 묶음 ID 내림차순의 `items`를 받는다

### Requirement: 업로드 전에 기능·키와 보관 수를 확인한다

API는 모든 노드의 `update-bundles` 지원과 릴리스 공개 키를 요구하고 한 노드에서 동시에 한 건만 받으며 클러스터에 이미 세 건이 있으면 업로드를 거절해야 한다(SHALL).

#### Scenario: 구버전 혼재

- **WHEN** 지원하지 않는 노드가 남아 있다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 검증 키 없음

- **WHEN** 기능은 지원하지만 릴리스 공개 키가 없다
- **THEN** 409 `no_release_key`다

#### Scenario: 동시 요청

- **WHEN** 같은 노드에서 다른 묶음을 받는 중이다
- **THEN** 409 `upload_busy`다

#### Scenario: 같은 판과 상한

- **WHEN** 이미 보관한 판을 다시 올린다
- **THEN** 세 건 미만이면 409 `name_taken`, 이미 세 건이면 409 `too_many_bundles`가 먼저다

### Requirement: 서명한 목록을 먼저 검사한다

API는 tar 앞의 `manifest.json`과 `manifest.sig`를 순서대로 읽고 서명과 형식이 맞는 목록만 받아야 한다(SHALL).

#### Scenario: 서명 불일치

- **WHEN** 서명한 뒤 목록의 판을 바꿨다
- **THEN** 400 `bad_signature`이고 묶음을 등록하지 않는다

#### Scenario: 목록 한도

- **WHEN** 형식 1 목록에 패키지가 17개이거나 패키지 크기 합이 2 GiB를 넘는다
- **THEN** 400 `invalid_bundle`이다

#### Scenario: 같은 이름

- **WHEN** 서로 다른 패키지 두 개의 파일명이 같다
- **THEN** 서명이 맞아도 400 `invalid_bundle`이다

#### Scenario: 목록과 이름의 길이

- **WHEN** 목록이 1 MiB를 넘거나 판이 64자 또는 파일 이름이 99자를 넘는다
- **THEN** 400 `invalid_bundle`이다
- **AND** 판과 이름은 첫 글자가 ASCII 영숫자이고 이후에도 ASCII 영숫자와 `._+~-`만 허용한다

#### Scenario: 패키지 항목 형식

- **WHEN** 패키지 크기가 0이거나 종류와 확장자가 다르거나 SHA-256이 소문자 16진수 64자와 다르다
- **THEN** 서명이 맞아도 400 `invalid_bundle`이다

### Requirement: 패키지 순서와 실제 내용이 목록과 일치해야 한다

API는 목록 순서대로 일반 파일의 이름·길이·SHA-256을 확인하고 파일 검증에 실패하면 임시 저장분을 치워야 한다(SHALL).

#### Scenario: 다른 파일

- **WHEN** 파일 크기를 유지한 채 패키지 내용이 바뀌었거나 파일 대신 심볼릭 링크가 있다
- **THEN** 400 `invalid_bundle`이고 등록된 묶음과 수신 디렉터리가 남지 않는다

#### Scenario: 끝에 붙은 데이터

- **WHEN** 마지막 파일의 패딩 뒤에 0 이외의 바이트 또는 64 KiB를 넘는 데이터가 있다
- **THEN** 400 `invalid_bundle`이다

#### Scenario: 여유 공간

- **WHEN** 남은 공간을 확인할 수 있고 패키지 크기의 합에 1 GiB를 더한 값보다 작다
- **THEN** 저장 공간 부족으로 수신을 중단한다

### Requirement: 업로드와 노드별 준비는 따로 완료된다

API는 검증한 목록을 `update-bundle`로 등록한 뒤 자동 준비를 시도하고 노드별 결과를 기다리지 않고 201을 돌려줘야 한다(SHALL).

#### Scenario: 의존성이 모자람

- **WHEN** 등록 후 노드의 설치 시험이 실패한다
- **THEN** 업로드는 201이고 노드는 `failed`에 실패 이유가 남는다

#### Scenario: 준비 요청 생성 실패

- **WHEN** 묶음을 등록했으나 자동 준비 작업 생성이 실패한다
- **THEN** 등록을 유지하고 경고 로그를 남긴다. 작업을 만들지 못한 노드는 `failed`로 바꾸지 않고 `pending`에 남긴다

### Requirement: 다시 준비할 노드를 고른다

API는 온라인인 비위트니스 노드 중 `pending` 또는 `failed`인 노드에만 `node-update-prepare` 작업을 만들어야 한다(SHALL).

#### Scenario: 실패한 노드 재시도

- **WHEN** 관리자가 ID나 판으로 `POST /update-bundles/{key}/actions/prepare`를 호출한다
- **THEN** 202와 묶음 보기를 돌려주며 준비 중에는 해당 노드가 `preparing`이고 이전 오류는 숨긴다

#### Scenario: 모두 준비됨

- **WHEN** 모든 대상이 `ready`인 묶음을 다시 준비한다
- **THEN** 202로 답하지만 준비 작업을 추가하지 않는다

### Requirement: 노드가 설치할 파일을 직접 고른다

노드는 서명을 다시 확인하고 롤백 하한을 지키며 OS의 큰 판과 CPU 구조가 맞는 패키지만 선택해야 한다(SHALL).

#### Scenario: 호환 OS

- **GIVEN** `ID=rocky`, `ID_LIKE=rhel`, `VERSION_ID=10.3`인 x86_64 노드다
- **WHEN** 패키지를 고른다
- **THEN** `rocky:10` 또는 `rhel:10`과 일치하면서 구조가 `x86_64` 또는 `any`인 항목이 대상이다

#### Scenario: 사용할 수 없는 조합

- **WHEN** 선택한 파일이 없거나 같은 노드에 deb와 rpm이 함께 선택된다
- **THEN** 노드 준비가 실패한다

#### Scenario: 내려갈 수 있는 가장 낮은 판보다도 낮다

- **GIVEN** 노드의 실행 판이 `0.1.24`보다 높다
- **WHEN** `0.1.23` 묶음을 준비한다
- **THEN** 설치 시험 전에 `cannot go back below 0.1.24`를 담은 오류를 남기고 준비에 실패한다

### Requirement: 앞 판 묶음의 설치 시험과 실제로 내릴 권한을 구분한다

노드는 허용한 앞 판의 묶음을 준비할 때 내려 깔기 옵션으로 설치를 시험하고 일반 업그레이드의 설치 작업에서는 앞 판을 거절해야 한다(SHALL).

#### Scenario: 이미 설치한 판보다 낮은 RPM이나 deb를 준비한다

- **WHEN** 하한 이상이고 서명과 대상이 맞는 앞 판의 묶음을 준비한다
- **THEN** RPM 설치 시험에는 `--oldpackage`, deb 설치 시험에는 `--allow-downgrades`가 들어간다
- **AND** 준비가 성공하고 공통 기능 검사에서 `upgrade-rollback`을 쓸 수 있을 때만 앞 판을 자동으로 확인해 `rollback`에 결과를 따로 남긴다

#### Scenario: 일반 업그레이드가 앞 판 파일을 설치하려 한다

- **WHEN** 앞 판 묶음을 준비한 뒤 롤백 표시 없이 설치 작업을 실행한다
- **THEN** 설치 작업이 실패하고 패키지 설치를 시작하지 않는다

### Requirement: 노드 사이에서 필요한 파일만 가져온다

노드는 로컬 파일이 없거나 무결성 확인에 실패하면 최초 수신 노드와 해당 파일을 준비한 다른 노드 순으로 가져오기를 시도해야 한다(SHALL).

#### Scenario: 패치 ISO의 노드 간 전송

- **WHEN** 풀을 사용하는 서비스에 패치 전용 파일 이름으로 다운로드 요청이 온다
- **THEN** 일반 업데이트 패키지 목록과 별개로 노드 패치 원본으로 선택했거나 미완료 게스트 패치 작업이 참조하는 `Ready` 볼륨만 찾아 이 노드에서 읽을 수 있는 ISO를 돌려준다. 볼륨을 찾지 못하거나 파일을 읽을 수 없으면 404를 돌려준다

#### Scenario: 수신 노드와 연결 끊김

- **WHEN** 최초 수신 노드가 응답하지 않고 다른 노드의 `ready` 목록에 해당 파일이 있다
- **THEN** 자기 자신을 제외하고 그 노드에서도 가져오기를 시도한다

#### Scenario: 같은 판의 준비

- **WHEN** 노드의 실행 판과 묶음의 판이 같다
- **THEN** 필요한 파일을 확인하고 설치 시험은 생략한다

### Requirement: 설치 시험에서는 실제로 설치하지 않는다

노드는 다른 판을 준비할 때 패키지 관리자의 모의 설치를 최대 180초 실행해 설치 가능 여부를 기록해야 한다(SHALL).

#### Scenario: RPM 준비

- **WHEN** `rpm -U --test --replacepkgs`가 성공한다
- **THEN** 노드가 `ready`가 되고 설치 유닛은 실행하지 않는다

#### Scenario: 추가 의존성

- **WHEN** apt 모의 설치 결과에 묶음에 없는 추가 패키지가 나온다
- **THEN** 필요한 패키지 이름을 알리고 준비에 실패한다

### Requirement: 설치된 판의 패키지 키로 RPM을 확인한다

노드는 설치된 판이 RPM 공개 키를 제공하면 설치 시험 때마다 그 키만 임시 키 저장소에 넣고 모든 RPM 서명을 검사해야 한다(SHALL).

#### Scenario: 다른 서명자

- **WHEN** 서명한 묶음 안에 기존 판의 패키지 키로 확인되지 않는 RPM이 있다
- **THEN** 설치 시험을 통과하지 못한다

#### Scenario: 형식 제한

- **WHEN** 설치한 판과 묶음의 판이 다르고 RPM 검증 키를 가진 노드에 deb가 선택됐다
- **THEN** 해당 노드의 준비가 실패한다

#### Scenario: 키를 싣지 않은 판

- **WHEN** 패키지 키 파일이 없다
- **THEN** 묶음 서명은 검사하고 RPM 추가 검사는 건너뛴다

### Requirement: 준비한 판과 노드 판을 비교해 시작을 제한한다

API는 롤백을 선택하지 않은 파일 방식에서 묶음을 지정받고 위트니스를 제외한 노드의 판과 준비 상태를 확인해 올릴 수 없는 경우 시작을 막아야 한다(SHALL).

#### Scenario: 잘못된 선택

- **WHEN** `packages=file`에 묶음을 빼거나 `packages=apt`에 묶음을 지정한다
- **THEN** 400이고 지정한 묶음이 없는 파일 방식은 404다

#### Scenario: 이미 같은 판이거나 높은 판

- **WHEN** 모두 같은 판이거나 하나라도 더 높은 판을 실행한다
- **THEN** 각각 `bundle_same` 또는 `bundle_older`로 시작을 막는다

#### Scenario: 준비 미완료

- **WHEN** 더 높은 판인 노드가 없고 판을 바꿀 노드가 아직 `ready`가 아니다
- **THEN** `bundle_not_ready`에 해당 노드와 원인을 넣는다

### Requirement: 설치 직전에 다시 검사한다

노드는 새 `node-package-install` 실행을 시작할 때 파일과 설치 가능 여부를 다시 확인하고 성공한 경우에만 일시 유닛에서 설치해야 한다(SHALL).

#### Scenario: 준비 뒤 파일 손상

- **WHEN** 준비가 끝난 파일이 없어지거나 목록과 달라졌다
- **THEN** 설치 작업이 실패하고 준비 실패 상태를 기록해 다시 준비하도록 한다

#### Scenario: 다시 준비한 뒤 설치

- **WHEN** 정상 RPM으로 다시 준비해 설치한다
- **THEN** 모의 설치를 거쳐 일시 유닛으로 설치하고 작업이 성공한다

#### Scenario: 데몬 재시작

- **WHEN** 앞 데몬이 설치 유닛을 이미 시작했다
- **THEN** 기존 유닛의 결과를 이어 확인한다

### Requirement: 사용 중인 묶음은 삭제하지 않는다

API는 끝나지 않은 업그레이드가 참조하는 묶음을 보호하고 그 외에는 리소스를 지운 뒤 파일 정리를 시도해야 한다(SHALL).

#### Scenario: 진행 중인 업그레이드

- **WHEN** `DELETE /update-bundles/{key}`로 사용 중인 묶음을 지운다
- **THEN** 409 `bundle_in_use`다

#### Scenario: 사용하지 않는 묶음

- **WHEN** 관리자가 판으로 묶음을 지운다
- **THEN** 204이고 업로드와 삭제 감사 기록에는 목록의 SHA-256이 남는다

#### Scenario: 다른 노드의 파일

- **WHEN** 리소스를 지운 뒤 다른 노드에서 주기적 정리가 실행된다
- **THEN** 해당 ID의 디렉터리를 정리하며 수신 중이면 다음 회차로 미룬다

### Requirement: CLI는 묶음과 업그레이드를 구분해 요청한다

CLI는 묶음 관리 명령을 해당 API로 보내고 목록의 `ROLLBACK` 열에서 결과별 개수는 응답에 실린 `report.problems`로만 세며, 미리 보기와 시작에서
`--bundle`이 주어지면 파일 방식을 선택해야 한다(SHALL).

#### Scenario: 업로드와 목록

- **WHEN** `cluster upgrade upload`로 파일을 올리고 `cluster upgrade bundles`를 실행한다
- **THEN** 묶음을 올린 뒤 목록에서 각 노드의 준비 상태를 `VERSION NODE STATE ROLLBACK ERROR` 열로 확인한다
- **AND** `ROLLBACK`은 확인 중이면 `checking`, 결과가 없으면 `-`, 오류가 있으면 `check failed`다
- **AND** `report.problems`에서 읽을 수 없는 기록 수를 `2 unreadable`처럼 우선 표시한다. 손실만 있으면 `1 lossy`처럼 표시하고 두 수가 모두 0이면 `ok`다

#### Scenario: 준비와 삭제

- **WHEN** `cluster upgrade prepare-bundle` 또는 `cluster upgrade delete-bundle`에 판을 준다
- **THEN** 그 판을 경로 키로 준비 또는 삭제 요청을 보낸다

#### Scenario: 시작 옵션

- **WHEN** `cluster upgrade start --bundle 9.9.9`를 실행한다
- **THEN** `packages`는 `file`이고 `bundle`은 `9.9.9`다

#### Scenario: 목록에 반환된 문제만 센다

- **GIVEN** 확인이 끝났고 오류 없이 반환된 `rollback.report`에 `unreadable` 하나와 `lossy` 둘이 있으며 `more`는 4다
- **WHEN** `cluster upgrade bundles`로 목록을 본다
- **THEN** `ROLLBACK`은 `1 unreadable`이며 `more`를 읽을 수 없는 기록 수에 더하지 않는다

### Requirement: 되돌릴 수 있는 앞 판은 모두 롤백용으로 표시한다

웹은 위트니스를 뺀 노드에서 보고한 최고 판을 기준으로 하한 이상인 앞 판에 같은 롤백 표시와 삭제 경고를 붙여야 한다(SHALL).

#### Scenario: 보관된 묶음이 여러 판이다

- **GIVEN** 노드 중 최고 판이 3이고 하한은 1이며 3·2·1·하한 미만의 묶음이 있다
- **WHEN** 목록을 열고 묶음의 쓰임을 계산한다
- **THEN** 3은 현재, 2는 `rollback`, 1은 `older`이며 2와 1 모두 롤백용으로 표시하고 쓰기 권한과 동작이 있으면 되돌리기 버튼을 제공한다
- **AND** 둘 다 삭제할 때 경고한다. 공간 확보 후보에서 제외하는 것은 현재와 바로 앞 판이다. 보고된 판이 없으면 쓰임을 지정하지 않는다

### Requirement: 묶음을 만들 때 대상 판의 릴리스 노트를 넣는다

묶음 제작 도구는 서명할 목록의 `notes`에 지정한 글이나 대상 판까지의 릴리스 노트를 포함해야 한다(SHALL).

#### Scenario: 직접 쓴 글로 묶는다

- **WHEN** 비어 있지 않은 `NOTES`를 지정한다
- **THEN** 판별 파일이 없어도 그 글을 사용한다. 제작 도구는 글의 제목과 언어 형식을 검증하지 않는다

#### Scenario: 대상 판 파일이 있다

- **WHEN** `NOTES`를 비워 둔 채 판 번호로 묶음을 만든다
- **THEN** `web/src/releases/notes`에서 숫자와 점으로 된 판 이름의 Markdown 파일을 찾는다. 대상 파일이 없으면 중단한다
- **AND** 번호의 각 부분을 숫자로 비교하여 대상 이하를 큰 순서로 최대 10개까지 합친다. 더 새 판은 빼고 빈자리를 억지로 채우지 않는다

### Requirement: 업데이트와 되돌리기에서 달라지는 판의 글을 보인다

웹은 업데이트 파일과 내장 글을 화면 언어와 판별로 합치고 실행 중인 가장 새 판부터 선택한 판까지 달라지는 내용을 표시해야 한다(SHALL).

#### Scenario: 실행 중인 판과 같은 파일이 없다

- **WHEN** 위트니스를 제외한 노드의 가장 높은 실행 판에 해당하는 파일이 목록에 없다
- **THEN** 실행 판 옆에도 노트 단추를 둔다. 현재 판 모드에서는 첫 글만 펼치고 업그레이드와 되돌리기에서는 범위 안의 글을 모두 펼친다

#### Scenario: 중간 판을 건너뛴다

- **WHEN** 0.1.58에서 0.1.60으로 올리거나 반대로 되돌린다
- **THEN** 양쪽 모두 낮은 판을 제외하고 높은 판을 포함해 0.1.60, 0.1.59 순으로 있는 글만 보인다. 되돌릴 때 도착 판의 글이 없다는 이유만으로 누락을 알리지 않는다
- **AND** 같은 판이거나 실행 판을 모르면 선택한 판 이하를 보인다. 목록이 비거나 되돌리기 이외에 선택한 판의 글이 빠지면 누락을 알린다

#### Scenario: 노트의 출처와 언어가 겹친다

- **WHEN** 업데이트 파일들과 웹에 같은 판의 노트가 있다
- **THEN** 언어가 `ko`로 시작하면 한국어, 그 밖에는 영문 머리글을 고른다. 같은 판은 파일 목록 순으로 먼저 읽은 것을 쓰고 내장 노트로 없는 판을 채운다
- **AND** 추가·변경·수정·제거 항목을 나눠 요약과 개수를 보인다. 해당 판의 글을 찾을 수 없고 파일에 글이 있으면 목록의 요약 자리에 원문을 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 조회와 쓰기에 필요한 권한이 다르다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/update_bundles.rs::list_bundles` `crates/orbivisor-api/src/update_bundles.rs::upload_bundle` `crates/orbivisor-api/src/update_bundles.rs::prepare_bundle` `crates/orbivisor-api/src/update_bundles.rs::delete_bundle` | `crates/orbivisor-api/tests/update_bundles.rs::only_administrators_upload_and_mixed_or_keyless_clusters_refuse` | 시험 |
| 업로드 전에 기능·키와 보관 수를 확인한다 | `crates/orbivisor-api/src/update_bundles.rs::receive` `crates/orbivisor-api/src/update_bundles.rs::release_key` | `crates/orbivisor-api/tests/update_bundles.rs::only_administrators_upload_and_mixed_or_keyless_clusters_refuse` `crates/orbivisor-api/tests/update_bundles.rs::bundles_in_use_stay_and_the_cluster_keeps_three` `crates/orbivisor-api/tests/update_bundles.rs::a_signed_bundle_is_stored_prepared_and_deleted` | 시험 |
| 서명한 목록을 먼저 검사한다 | `crates/orbivisor-api/src/update_bundles.rs::receive` `crates/orbivisor-api/src/update_bundles.rs::bundle_error` `crates/orbivisor-types/src/update_bundle.rs::verify` `crates/orbivisor-types/src/update_bundle.rs::parse` `crates/orbivisor-types/src/update_bundle.rs::plain` | `crates/orbivisor-api/tests/update_bundles.rs::broken_or_unsigned_bundles_leave_nothing_behind` `crates/orbivisor-types/src/update_bundle.rs::edited_or_foreign_signatures_are_refused_before_parsing` `crates/orbivisor-types/src/update_bundle.rs::bad_names_sizes_and_formats_are_refused_even_when_signed` | 시험 |
| 패키지 순서와 실제 내용이 목록과 일치해야 한다 | `crates/orbivisor-api/src/update_bundles.rs::receive` `crates/orbivisor-api/src/update_bundles.rs::entry` `crates/orbivisor-api/src/update_bundles.rs::finish` `crates/orbivisor-api/src/update_bundles.rs::Part` | `crates/orbivisor-api/tests/update_bundles.rs::broken_or_unsigned_bundles_leave_nothing_behind` | 시험 |
| 업로드와 노드별 준비는 따로 완료된다 | `crates/orbivisor-api/src/update_bundles.rs::receive` `crates/orbivisor-api/src/update_bundles.rs::prepare_all` `crates/orbivisor-api/src/update_bundles.rs::prepare` `crates/orbivisor-api/src/update_bundles.rs::view` | `crates/orbivisor-api/tests/update_bundles.rs::a_signed_bundle_is_stored_prepared_and_deleted` `crates/orbivisor-api/tests/update_bundles.rs::a_node_that_cannot_install_says_why_and_can_prepare_again` | 시험 |
| 다시 준비할 노드를 고른다 | `crates/orbivisor-api/src/update_bundles.rs::prepare_bundle` `crates/orbivisor-api/src/update_bundles.rs::prepare_all` `crates/orbivisor-api/src/update_bundles.rs::view` | `crates/orbivisor-api/tests/update_bundles.rs::a_node_that_cannot_install_says_why_and_can_prepare_again` | 시험 |
| 노드가 설치할 파일을 직접 고른다 | `crates/orbivisor-api/src/update_bundles.rs::plan` `crates/orbivisor-types/src/update_bundle.rs::os_targets` `crates/orbivisor-types/src/update_bundle.rs::pick` `crates/orbivisor-types/src/update_bundle.rs::verified` `crates/orbivisor-types/src/update_bundle.rs::ROLLBACK_FLOOR` | `crates/orbivisor-types/src/update_bundle.rs::a_signed_manifest_is_read_and_picks_the_nodes_packages` `crates/orbivisor-api/tests/update_bundles.rs::a_bundle_for_another_os_does_not_fit` `crates/orbivisor-api/tests/update_bundles.rs::older_and_equal_bundles_do_not_start_an_upgrade` `crates/orbivisor-api/tests/update_bundles.rs::a_bundle_below_the_floor_is_refused` | 시험 |
| 앞 판 묶음의 설치 시험과 실제로 내릴 권한을 구분한다 | `crates/orbivisor-api/src/update_bundles.rs::test_install` `crates/orbivisor-api/src/update_bundles.rs::prepare` `crates/orbivisor-api/src/update_bundles.rs::install_script` `crates/orbivisor-api/src/update_bundles.rs::downgrade_flag` | `crates/orbivisor-api/tests/update_bundles.rs::an_older_bundle_is_prepared_and_checked_with_its_own_binary` `crates/orbivisor-api/tests/update_bundles.rs::an_older_deb_is_tested_as_a_downgrade` `crates/orbivisor-api/tests/update_bundles.rs::a_plain_upgrade_never_downgrades` | 시험 |
| 노드 사이에서 필요한 파일만 가져온다 | `crates/orbivisor-api/src/update_bundles.rs::prepare_files` `crates/orbivisor-api/src/update_bundles.rs::intact` `crates/orbivisor-api/src/update_bundles.rs::fetch` `crates/orbivisor-api/src/update_bundles.rs::fetch_from` `crates/orbivisor-api/src/update_bundles.rs::file` `crates/orbivisor-api/src/os_patch_files.rs::serve` `crates/orbivisor-api/src/os_patch_files.rs::volume_of` | — | 코드 |
| 설치 시험에서는 실제로 설치하지 않는다 | `crates/orbivisor-api/src/update_bundles.rs::prepare_files` `crates/orbivisor-api/src/update_bundles.rs::test_install` | `crates/orbivisor-api/tests/update_bundles.rs::a_signed_bundle_is_stored_prepared_and_deleted` `crates/orbivisor-api/tests/update_bundles.rs::a_node_that_cannot_install_says_why_and_can_prepare_again` | 시험 |
| 설치된 판의 패키지 키로 RPM을 확인한다 | `crates/orbivisor-api/src/update_bundles.rs::check_signatures` `crates/orbivisor-api/src/update_bundles.rs::rpmkeys` `crates/orbivisor-api/src/update_bundles.rs::test_install` `crates/orbivisor-api/src/update_bundles.rs::install_script` | `crates/orbivisor-api/tests/update_bundles.rs::a_package_that_the_installed_key_did_not_sign_is_refused` `crates/orbivisor-api/tests/update_bundles.rs::a_node_with_a_package_key_takes_no_deb` | 시험 |
| 준비한 판과 노드 판을 비교해 시작을 제한한다 | `crates/orbivisor-api/src/cluster_upgrades/mod.rs::chosen_bundle` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::bundle_checks` `crates/orbivisor-api/src/update_bundles.rs::choose` | `crates/orbivisor-api/tests/update_bundles.rs::older_and_equal_bundles_do_not_start_an_upgrade` `crates/orbivisor-api/tests/update_bundles.rs::a_node_that_cannot_install_says_why_and_can_prepare_again` | 시험 |
| 설치 직전에 다시 검사한다 | `crates/orbivisor-api/src/cluster_upgrades/manager.rs::act` `crates/orbivisor-api/src/update_bundles.rs::install` `crates/orbivisor-api/src/update_bundles.rs::install_script` `crates/orbivisor-api/src/updates.rs::run_bundle` | `crates/orbivisor-api/tests/update_bundles.rs::the_install_task_rechecks_the_files_and_runs_rpm_in_a_unit` | 시험 |
| 사용 중인 묶음은 삭제하지 않는다 | `crates/orbivisor-api/src/update_bundles.rs::delete_bundle` `crates/orbivisor-api/src/update_bundles.rs::sweep` `crates/orbivisor-api/src/update_bundles.rs::sweep_every` | `crates/orbivisor-api/tests/update_bundles.rs::bundles_in_use_stay_and_the_cluster_keeps_three` `crates/orbivisor-api/tests/update_bundles.rs::a_signed_bundle_is_stored_prepared_and_deleted` | 시험 |
| CLI는 묶음과 업그레이드를 구분해 요청한다 | `crates/orbivisorctl/src/upgrade.rs::upgrade` `crates/orbivisorctl/src/upgrade.rs::body` `crates/orbivisorctl/src/upgrade.rs::rollback_cell` `crates/orbivisorctl/src/upgrade.rs::count` `crates/orbivisor-api/src/update_bundles.rs::list_bundles` `crates/orbivisor-api/src/rollback_check.rs::sees_names` | — | 코드 |
| 되돌릴 수 있는 앞 판은 모두 롤백용으로 표시한다 | `web/src/settings/UpdateBundles.tsx::useRunningVersions` `web/src/settings/UpdateBundles.tsx::bundleUse` `web/src/settings/UpdateBundles.tsx::BundleList` | `web/src/settings/ClusterUpgradeSection.test.tsx` | 시험 |
| 묶음을 만들 때 대상 판의 릴리스 노트를 넣는다 | `scripts/update-bundle.sh` | `packaging/tests/update-bundle-test.sh` | 시험 |
| 업데이트와 되돌리기에서 달라지는 판의 글을 보인다 | `web/src/releases/notes.ts::parseNotes` `web/src/releases/notes.ts::mergeNotes` `web/src/releases/notes.ts::between` `web/src/releases/ReleaseNotes.tsx::useReleaseNotes` `web/src/releases/ReleaseNotes.tsx::ReleaseNotesButton` `web/src/settings/UpdateBundles.tsx::BundleNotes` | `web/src/releases/notes.test.ts` `web/src/settings/ClusterUpgradeSection.test.tsx` | 시험 |

## 확인 메모

- **1100a375 대조** — 서명 목록의 글 선택과 화면의 언어·중복·판 범위를 확인했다. 묶음 생성 시험과 웹 코드를 대조했다. 실제 노드에 설치하지 않았다.

- **439f0bb0 대조** — 패치 ISO의 노드 간 전송 조건을 반영했다. 해당 경계는 코드 대조다.

- **이번 증분** — 계획 179에서 파일 준비와 롤백 가능 여부는 별개다. `upgrade-rollback`이 공통 기능이 아니면 자동 확인을 생략하는 분기는 코드로 확인했다. `upgrade-rollback`에서 상태를 다시 읽는 절차, 손실 동의, 시작 조건과 설치 직전 검사를 다룬다.

- **계보** — 계획 152에서 업로드와 준비·설치를 도입하고 계획 169에서 설치된 판의 RPM 키 확인을 더했다.
- **문서와 코드의 차이** (D-1332) — `docs/guide/patching.md`는 업데이트 파일당 2 GiB로 안내한다. `crates/orbivisor-types/src/update_bundle.rs::parse`가 2 GiB로 제한하는 값은 패키지 크기의 합이다. 목록과 tar 헤더는 이 합에 포함되지 않는다.
- **시험이 없는 시나리오** — 목록 정렬, 동시 요청, 여유 공간, 준비 요청 생성 실패, 모두 준비됨, deb와 rpm 동시 선택, 추가 의존성, 키를 싣지 않은 판의 분기, 데몬 재시작과 다른 노드의 정리는 코드로 확인했다.
- **다루지 않는 것** — 노드별 비우기와 재시작, 설치 뒤 건강 확인은 `cluster-upgrade`, 저장소를 쓰는 일반 업데이트는 `node-updates`가 다룬다.
- **목록 표시의 한계** — 루트 `cluster.admin`이 없는 사용자에게는 `list_bundles`가 `report.problems`를 비우고 그 수를 `more`에 더한다.
  확인 중이 아니고 오류도 없으면 `rollback_cell`은 `problems=[]`, `more=2`에도 `ok`를 표시한다. 이 값만으로 손실이나 차단 사유가 없다고 판정할 수 없다.
  근거는 `crates/orbivisor-api/src/update_bundles.rs::list_bundles`와 `crates/orbivisorctl/src/upgrade.rs::count`다.
- **남은 의문** — 실제 배포판에서 설치·재부팅은 실행하지 않았다.
- **검증 한계** — 묶음 분류는 [모의 입력](../../reviews/93aabc94/reproduction.md)으로 확인했다. 오래된 묶음의 삭제 경고와 우선 삭제 후보는 `ClusterUpgradeSection.test.tsx`에서도 확인한다.
