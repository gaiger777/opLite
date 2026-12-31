# version-compat

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 cluster · 계보 계획 32, 74, 79, 88, 177, 179, 178, 182, 183, 184, 186, 185, 187, 188, 189, 190, 192, 193, 194, 199, 200, 195 · 안내서 `docs/guide/patching.md#스키마-판-규칙`

## Purpose

노드마다 orbivisord의 빌드 판과 아는 기능을 알리고, 옛 노드가 풀지 못할 쓰기를 모든 노드가 준비될 때까지 막아 판이 섞인 클러스터가 계속 돌게
한다. 노드 안에서는 더 새 판이 쓴 데이터를 옛 판이 여는 것을 막는다. 노드를 하나씩 올리는 운영자와, 서버가 필요한 기능을 갖췄는지 보는 바깥 구성
요소가 이 규칙에 기댄다.

## Requirements

### Requirement: 빌드 판은 어디서나 같은 값이다

노드는 빌드할 때 정한 판 하나(`ORBIVISOR_VERSION`, 없거나 비었으면 옛 이름 `OPL_VERSION`, 그것도 없으면 크레이트 판)를 `orbivisord --version`,
`orbivisorctl --version`, API, 자기 노드 상태의 `version`에 똑같이 써야 한다(SHALL).

#### Scenario: 명령과 API와 노드 상태

- **GIVEN** `ORBIVISOR_VERSION=1.4.0`으로 빌드한 orbivisord가 돈다
- **WHEN** `orbivisord --version`을 부르고 `GET /version`과 그 노드의 상태를 읽는다
- **THEN** 차례로 `orbivisord 1.4.0`, `{"version": "1.4.0"}`, `status.version` `1.4.0`이다
- **AND** 같은 판으로 빌드한 `orbivisorctl --version`은 `orbivisorctl 1.4.0`이다

### Requirement: 서버 판은 로그인 없이 읽는다

API는 `GET /version`에 인증을 요구하지 않고 요청을 받은 노드의 빌드 판만 담아 200으로 답해야 한다(SHALL).

#### Scenario: 로그인하지 않은 요청

- **WHEN** 인증 없이 `GET /version`을 부른다
- **THEN** 200이고 본문은 `version` 한 칸뿐이다

#### Scenario: 웹 로그인 화면

- **WHEN** 서버 판이 `0.9.0~ci7`인 노드의 로그인 화면을 연다
- **THEN** 화면에 `Orbivisor 0.9.0~ci7`이 보인다
- **AND** 판을 읽지 못하면 그 줄만 없고 로그인은 된다

### Requirement: 판은 Debian 규칙으로 견준다

API(합류의 거절, 이 빌드의 판으로 막기, 원격 요약의 가장 낮은 판)와 CLI의 `cluster status`와 웹 홈은 판 `[에포크:]업스트림[-리비전]`을 Debian 규칙으로
견주어, 숫자는 수로 보고 `~`는 끝보다 낮게 보아야 한다(SHALL).

#### Scenario: 낮은 판과 높은 판

- **WHEN** 두 판을 견준다
- **THEN** `0.10.0`은 `0.9.0`보다 높고, `1.0~rc1`은 `1.0`보다 낮고, `1:0.1`은 `2.0`보다 높다
- **AND** `1.0`과 `1.0-0`은 같다

#### Scenario: 꼴에 맞지 않는 글

- **WHEN** 빈 글이나 `a:b` 같은 글을 견준다
- **THEN** 멈추지 않고 같은 규칙으로 차례를 정한다

### Requirement: 노드는 등록할 때 판과 아는 기능을 알린다

노드는 클러스터에 자기를 등록할 때마다 위트니스를 포함해 `status.version`, `status.features`(빌드가 아는 기능 이름), `status.data_format`(데이터 형식
번호)을 이 빌드의 값으로 써야 한다(SHALL).

#### Scenario: 새 판으로 다시 켠다

- **GIVEN** 노드 상태의 `version`이 `0.0.1`이고 `features`가 비어 있다
- **WHEN** 이 빌드의 orbivisord가 그 노드를 등록한다
- **THEN** `version`은 이 빌드의 판이고 `features`는 이 빌드의 목록이다

#### Scenario: 위트니스

- **WHEN** 위트니스가 등록한다
- **THEN** VM을 돌리지 않아도 일반 노드와 같은 빌드 기능을 알리고 `data_format`은 1이다

### Requirement: 노드의 형편에 달린 기능은 그 노드만 알린다

노드는 `kernel-dhcp`를 Linux에서만, `http01`을 위트니스가 아니면서 `[api] http_listen`을 켰을 때만, `orbivisor-layout`을 디렉터리 배치가 맞을
때만 `features`에 넣어야 한다(SHALL).

#### Scenario: Linux가 아닌 노드

- **WHEN** macOS 노드가 등록한다
- **THEN** `features`에 `kernel-dhcp`가 없다

#### Scenario: HTTP-01 리스너를 켠 노드

- **GIVEN** 일반 노드의 설정에 `[api] http_listen`이 있다
- **WHEN** 등록한다
- **THEN** `features`에 `http01`이 있고, 같은 설정의 위트니스에는 없다

### Requirement: 지워진 기능 표시를 되살린다

노드는 60초마다 자기 상태의 `features`와 `cluster_addresses`를 지금 알릴 값과 함께 견주어, 하나라도 다르면 두 칸을 고쳐 쓰고 모두 같으면 쓰지 않아야
한다(SHALL).

#### Scenario: 옛 판 리더가 표시를 지웠다

- **GIVEN** 롤링 업그레이드 중 `features`를 모르는 옛 판 리더가 새 노드의 상태를 다시 써 `features`가 비었다
- **WHEN** 새 노드의 다음 주기가 돈다
- **THEN** `features`가 이 빌드의 목록으로 돌아온다

#### Scenario: 바뀐 것이 없다

- **WHEN** 두 칸의 기록이 지금 알릴 값과 같을 때 주기가 돈다
- **THEN** 노드의 `revision`은 그대로다

#### Scenario: 위트니스의 기능이 지워졌다

- **GIVEN** 섞인 판의 옛 리더가 위트니스의 `status.features`를 빼고 다시 썼다
- **WHEN** 다음 회차가 돈다
- **THEN** 위트니스가 `features`를 다시 쓴다

### Requirement: 새 기능은 모든 노드가 알릴 때만 받는다

API는 클러스터 전체를 보는 공통 기능 검사로 막는 요청에서 그 기능을 `features`에 적지 않은 노드가 위트니스와 오프라인 노드를 포함해 하나라도 있으면
409 `cluster_upgrading`으로 거절하고, 메시지에 그 노드의 이름을 이름 순으로 적어야 한다(SHALL).

#### Scenario: 게이트웨이와 버킷 기능을 따로 확인한다

- **WHEN** 이전 빌드의 노드와 섞여 `ceph-s3` 또는 `s3-buckets`를 모두 알리지 못한다
- **THEN** 게이트웨이 활성화와 버킷 생성을 해당 기능에 따라 409 `cluster_upgrading`으로 거절한다

#### Scenario: 역할별 메뉴를 지원하지 않는 노드가 남았다

- **WHEN** 순차 업그레이드 중 새 노드가 `role-menus`를 알리지만 아직 이 기능을 모르는 노드가 있다
- **THEN** 새 노드의 `PATCH /settings`에서 `hidden_menus`를 쓰면 409 `cluster_upgrading`으로 거절한다. 판 문자열이 같아도 기능 목록을 확인한다
- **AND** 숨김 설정이 없으면 이 필드를 기록하지 않는다. 기존 데이터 형식 번호 1을 유지하면서 기능 공지로 쓰기를 제어한다

#### Scenario: 공유 폴더와 OS 패치의 두 독립 기능

- **WHEN** `shared-folders` 또는 `os-patching`을 알리지 않은 노드가 남아 있다
- **THEN** 각각 VM 공유 폴더 생성 또는 OS 패치 경보와 여러 VM의 패치 요청을 `cluster_upgrading`으로 막는다
- **AND** 업그레이드로 두 기능이 공통이 된 뒤 새 항목을 쓸 수 있다. 데이터 형식 번호는 1을 유지한다

#### Scenario: CephFS를 모르는 노드가 있는 경우

- **WHEN** 공통 기능에 `ceph-fs`가 없는 동안 `cephfs` 풀을 만들려고 한다
- **THEN** 409 `cluster_upgrading`으로 거절한다. 모든 노드가 알리면 이 제한을 해제한다
- **AND** 새 풀 종류와 MDS·파일 시스템 상태 및 Task를 추가한 빌드도 데이터 형식 번호는 1이다

#### Scenario: 영역 기능을 모르는 노드가 남은 동안

- **GIVEN** 구판 `07e2fcaf`와 `saml-scim`을 알리는 신판이 섞여 있다
- **WHEN** 신판으로 SAML 영역 등록, SCIM 토큰 생성 또는 영역 자격 만료 규칙 저장을 요청한다
- **THEN** 기능이 공통이 될 때까지 409 `cluster_upgrading`이다. SAML 영역 등록과 변경은 먼저 `require_current`를 거친 뒤 `saml-scim` 지원 여부를 검사한다

#### Scenario: SAN과 디스크 관리는 판이 섞인 동안 기다린다

- **GIVEN** 이전 빌드는 `fc-san`, `volume-reclaim`, `storage-balance`를 알리지 않는다
- **WHEN** 일부만 교체한 상태에서 새 노드로 SAN 풀 늘리기, 볼륨 회수 또는 스토리지 균형 자동 모드 설정을 요청한다
- **THEN** API는 각 요청을 409 `cluster_upgrading`으로 거부한다. 일반적인 풀·볼륨 검증보다 이 검사가 앞선다

#### Scenario: 앞 판과 함께 운영하며 부하 분산기 이력을 읽는다

- **GIVEN** 일부 노드만 `lb-metrics`를 알린다
- **WHEN** 새 노드에서 부하 분산기의 `lb`·`lb_scale`·`lb_list` 기록을 요청한다
- **THEN** 위트니스를 건너뛰고 지원하는 노드에만 묻는다. `lb_scale`은 자동 확장이 설정되어 원본 VM을 볼 수 있을 때만 묻는다(지정한 원본이 삭제됐으면 루트 `system.read`). 상세 통신에 답한 노드와 통신 실패가 모두 없으면 409 `cluster_upgrading`이다
- **AND** 직접 새 경보 조건을 저장하는 공통 검사에서는 위트니스도 본다. SDN 권장 묶음은 이 기능이 빠지면 새 조건 둘을 빼고 만든다

#### Scenario: 기능을 모르는 위트니스가 남아 있다

- **GIVEN** 위트니스 `old`가 `node-drain`을 알리지 않고 나머지 노드는 알린다
- **WHEN** `POST /nodes/node1/drain`을 부른다
- **THEN** 409 `cluster_upgrading`이고 메시지는 `some nodes do not support node drain yet (old); upgrade them first`다
- **AND** 아무것도 바뀌지 않는다

#### Scenario: 꺼진 노드도 센다

- **GIVEN** 오프라인 노드의 마지막 기록에 그 기능이 없다
- **WHEN** 그 기능의 요청을 부른다
- **THEN** 온라인 노드가 모두 알려도 409 `cluster_upgrading`이다

#### Scenario: 마지막 노드까지 올렸다

- **WHEN** 앞 판 노드 셋을 하나씩 이 빌드로 바꾼다
- **THEN** 마지막 노드가 기능을 알리기 전에는 이미 올린 노드로 보낸 새 기능의 쓰기가 409 `cluster_upgrading`이다
- **AND** 롤백이 없고 모든 노드가 알린 뒤에는 어느 노드로 보내도 받는다

### Requirement: 기능으로 막을 때는 판을 보지 않는다

API는 공통 기능 검사로 막는 요청에서 노드의 `version`을 견주지 않고, 모든 노드가 그 기능을 알리고 롤백이 그 기능을 제한하지 않으면 판이 섞여 있어도 받아야 한다(SHALL).

#### Scenario: 판은 낮지만 기능을 안다

- **GIVEN** 노드 `old`의 `version`이 `0.0.1`이고 `features`에 `node-drain`이 있다
- **WHEN** `POST /nodes/node1/drain`을 부른다
- **THEN** 202다

### Requirement: 기능 이름이 없는 새 칸은 이 빌드보다 낮은 노드가 없을 때만 쓴다

API는 판으로 막는 쓰기에서 요청을 받은 노드의 빌드 판보다 낮은 노드나 판을 적지 않은 노드가 위트니스를 포함해 하나라도 있으면 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 낮은 판이 남아 있다

- **GIVEN** 위트니스 `old`는 `0.0.1~old`이고 노드 `ancient`는 판을 적지 않았다
- **WHEN** 올바른 키로 `PUT /subscription`을 부른다
- **THEN** 409 `cluster_upgrading`이고 메시지는 `some nodes run an older Orbivisor (ancient, old); finish the upgrade on every node first`다
- **AND** `GET /subscription`은 200이다

#### Scenario: 더 높은 판이 섞여 있다

- **GIVEN** 나머지 노드가 모두 요청을 받은 노드와 같거나 높은 판이다
- **WHEN** 같은 쓰기를 부른다
- **THEN** 이 까닭으로는 거절하지 않는다

### Requirement: 판의 유무로 막을 때는 판을 적지 않은 노드만 본다

API는 판의 유무로 막는 쓰기에서 `version`을 적지 않은 노드가 하나라도 있으면 409 `cluster_upgrading`으로 거절하고, 모두 적었으면 판이 낮아도 이
까닭으로는 거절하지 않아야 한다(SHALL).

#### Scenario: 판을 적지 않은 노드

- **GIVEN** 노드 `old`와 `ancient`가 판을 적지 않았다
- **WHEN** `{"updates": {"channel": "testing"}}`으로 `PATCH /settings`를 부른다
- **THEN** 409 `cluster_upgrading`이고 메시지에 `(ancient, old)`가 있다

#### Scenario: 낮아도 판을 적었다

- **GIVEN** 요청을 받은 노드보다 낮은 `0.0.1~old`를 적은 노드가 있고, 판을 적지 않은 노드는 없다
- **WHEN** 같은 요청을 부른다
- **THEN** 200이다

### Requirement: 롤백 시작부터 대상 판의 기능만 공통 기능에 남긴다

API는 끝나지 않은 롤백이 있으면 그 대상 판이 모르는 기능을 공통 목록에서 빼고 해당 기능을 요구하는 쓰기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 내린 노드가 아직 없다

- **GIVEN** 모든 노드는 `update-bundles`를 알지만 롤백 대상의 `spec.rollback.features`에는 없다
- **WHEN** 롤백을 시작하고 `GET /cluster/features`를 읽는다
- **THEN** `features`에서 `update-bundles`가 빠지고 `POST /update-bundles`는 409 `cluster_upgrading`이다

#### Scenario: 앞 판을 설치하기 전에 중단했다

- **WHEN** 같은 롤백이 `aborted`로 끝나고 모든 노드가 계속 `update-bundles`를 알린다
- **THEN** 공통 목록에 기능이 다시 보이고 유효한 묶음을 올리면 201이다

### Requirement: 클러스터가 쓸 수 있는 기능을 한 번에 읽는다

API는 `GET /cluster/features`에 클러스터의 최초 이름 `name`, 답한 노드의 판 `version`, 모든 노드가 알리고 진행 중인 롤백이 허용하는 기능만 이름 순으로 담은 `features`를 200으로
답해야 한다(SHALL).

#### Scenario: 한 노드가 기능 하나를 모른다

- **GIVEN** 모든 노드가 `volume-snapshots`를 알리고, 한 노드가 `disk-attach`를 알리지 않는다
- **WHEN** `GET /cluster/features`를 부른다
- **THEN** `features`에 `volume-snapshots`는 있고 `disk-attach`는 없다

### Requirement: 기능 목록은 로그인한 누구나 읽는다

API는 `GET /cluster/features`에 로그인만 요구하고 권한은 보지 않으며, 멤버와 주소를 답에 넣지 않아야 한다(SHALL).

#### Scenario: 범위가 좁은 토큰

- **GIVEN** 폴더 하나의 `system.read`만 가진 토큰이라 `GET /cluster`는 403이다
- **WHEN** 그 토큰으로 `GET /cluster/features`를 부른다
- **THEN** 200이고 `members` 칸이 없다

#### Scenario: 로그인하지 않았다

- **WHEN** 인증 없이 부른다
- **THEN** 401이다

#### Scenario: 클러스터 이름을 바꿨다

- **WHEN** 최초 이름이 `lab`인 클러스터의 표시 이름을 `east`로 바꾸고 로그인한 사용자가 `GET /cluster/features`를 부른다
- **THEN** `name`은 `lab`으로 남는다. 이 값으로 쿠버네티스의 `region`을 유지한다

### Requirement: 웹 홈은 판이 섞인 동안 경고한다

웹 홈은 노드들이 적은 판이 둘 이상이면 판을 낮은 것부터 한 번씩 적어 모든 노드의 업그레이드를 끝내라고 경고해야 한다(SHALL).

#### Scenario: 세 가지 판이 섞였다

- **GIVEN** 노드의 판이 `0.10.0`, `0.9.0`, `0.9.0`, `0.10.0~rc1`이고 한 노드는 판을 적지 않았다
- **WHEN** 웹 홈을 연다
- **THEN** 경고에 판이 `0.9.0, 0.10.0~rc1, 0.10.0` 차례로 있고, 판을 적지 않은 노드는 세지 않는다

#### Scenario: 판이 하나다

- **WHEN** 두 노드가 `0.10.0`이고 한 노드는 판을 적지 않았다
- **THEN** 이 경고가 없다

### Requirement: 판이 섞인 동안에도 앞 판의 자료와 읽기·쓰기가 그대로 된다

노드는 클러스터를 한 노드씩 이 빌드로 바꾸는 동안 켜져 있으면 앞 판이든 이 빌드든 앞 판에서 만든 자료를 같은 `id`와 `spec`으로 답하고, 앞 판에서 만든 API 토큰과
VM 만들기·지우기를 받아야 한다(SHALL).

#### Scenario: 부하 분산 프록시와 TLS를 처음 포함하는 판으로 올린다

- **WHEN** 이전 판이 남아 있고 새 노드에서 프록시 부하 분산기 생성·인증서 등록 또는 `sdn_lb_server_errors`·`sdn_lb_certificate_expiring` 조건을 쓰려고 한다
- **THEN** 새 기능이 공통이 되기 전에는 409 `cluster_upgrading`이 우선한다. 앞 판이 이미 아는 기능은 신기능 거절 조건에서 뺀다

#### Scenario: 앞 판에 부하 분산기 지표 기능이 없다

- **WHEN** `lb-metrics`를 새로 알리는 노드로 순서대로 바꾸며 아직 앞 판이 남아 있는 동안 새 노드에 `sdn_lb_no_members`와 `sdn_lb_autoscale_max`를 각각 등록한다
- **THEN** 두 요청 모두 409 `cluster_upgrading`이다. 별도 디렉터리에 쓰는 부하 분산기 기록을 위해 자료 형식 번호를 올리지 않는다

#### Scenario: 노드 하나를 멈춘 동안

- **GIVEN** 앞 판 노드 셋에 사용자, API 토큰, 풀, 볼륨, VM, 백업, 경보 규칙이 있다
- **WHEN** 한 노드를 멈춘다
- **THEN** 멈춘 노드가 리더였으면 다른 노드가 리더가 된다
- **AND** 남은 두 노드가 저마다 그 자료를 그대로 답하고, VM을 만들고 지운다

#### Scenario: 이 빌드로 다시 켠 뒤

- **WHEN** 멈춘 노드를 이 빌드로 다시 켠다
- **THEN** 세 노드 모두 앞 판의 자료를 같은 `id`와 `spec`으로 답하고 앞 판의 토큰에 200으로 답한다
- **AND** 한 노드로 만든 VM이 다른 두 노드에서도 보인다

### Requirement: 더 새 판이 쓴 데이터 디렉터리로는 켜지 않는다

노드는 `{data_dir}/data-format`의 번호가 이 빌드의 데이터 형식 번호(지금 1)보다 크거나 숫자가 아니면 클러스터 저장소를 열기 전에 오류로 끝나야
한다(SHALL).

#### Scenario: 번호가 더 크다

- **GIVEN** `data-format`에 `2`가 적혀 있다
- **WHEN** 데이터 형식이 1인 orbivisord를 켠다
- **THEN** 실패로 끝나고 오류에 `was last used by a newer orbivisord (data format 2, this build reads up to 1); downgrading is not supported`와
  지울 파일의 경로가 있다
- **AND** 파일의 번호는 그대로다

#### Scenario: 숫자가 아니다

- **GIVEN** `data-format`의 내용이 `garbage`다
- **WHEN** orbivisord를 켠다
- **THEN** `is not a data format number`가 든 오류로 끝난다

#### Scenario: 위험을 알고 켠다

- **WHEN** 운영자가 `data-format`을 지우고 다시 켠다
- **THEN** 켜지고 이 빌드의 번호를 다시 적는다

### Requirement: 열 수 있는 데이터 디렉터리에는 이 빌드의 번호를 적는다

노드는 `data-format`이 없거나 번호가 이 빌드의 것보다 작으면 이 빌드의 번호를 적고 켜져야 한다(SHALL).

#### Scenario: 앞 판이 쓴 디렉터리

- **GIVEN** `data-format`이 없고 옛 빌드가 남긴 기능 목록 파일 `features`에 이 빌드가 모르는 이름이 있다
- **WHEN** orbivisord를 켠다
- **THEN** 켜지고 `data-format`에 `1`을 적으며 `features` 파일을 지운다

### Requirement: 데몬은 스키마 판이 다른 클러스터 저장소를 쓰지 않는다

데몬은 `cluster.redb`나 받은 Raft 스냅숏에 적힌 스키마 판이 이 빌드의 것(지금 1)과 다르면 열거나 적용하지 않고 오류를 내야 한다(SHALL).

#### Scenario: 저장소를 연다

- **GIVEN** `cluster.redb`에 적힌 스키마 판이 99다
- **WHEN** 데몬이 저장소를 연다
- **THEN** `unsupported schema version 99 (this build supports 1)`로 실패한다

#### Scenario: 스냅숏을 받는다

- **WHEN** 머리의 `schema_version`이 99인 스냅숏을 적용한다
- **THEN** 본문을 풀지 않고 같은 오류를 내며 지금 상태를 바꾸지 않는다

### Requirement: 모르는 저장소 파일 형식은 할 일과 함께 거절한다

데몬은 `cluster.redb`의 redb 파일 형식을 이 빌드가 열지 못하면 형식 번호와 앞 판을 다시 깔라는 안내가 든 오류로 거절해야 한다(SHALL).

#### Scenario: 다른 redb 판이 쓴 파일

- **GIVEN** 파일 머리의 형식 번호가 9다
- **WHEN** 데몬이 저장소를 연다
- **THEN** `this cluster store is in redb file format 9; this orbivisord cannot open it`로 시작하고 `docs/guide/patching.md`를 가리키는 오류다

### Requirement: USB와 메모리 회수의 전환 조건

혼합 버전에서 USB 할당과 메모리 회수 설정은 각각 해당 기능을 모든 노드가 알릴 때 허용해야 한다(SHALL).

#### Scenario: 새 기능을 알리지 않는 노드가 있다

- **WHEN** 기능 하나가 없는 노드가 섞여 있다
- **THEN** 해당 기능을 요구하는 설정 또는 경보 쓰기를 거부한다. 회수 설정은 명시적으로 끄는 경우에도 검사한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 빌드 판은 어디서나 같은 값이다 | `crates/orbivisor-types/src/version.rs::BUILD` `crates/orbivisor-api/src/cluster.rs::get_version` `crates/orbivisord/src/bootstrap.rs::register_node` | `crates/orbivisord/tests/version.rs::version_flag_prints_build_version` `crates/orbivisorctl/tests/version.rs::version_flag_prints_build_version` `crates/orbivisor-types/src/version.rs::build_is_orbivisor_version_or_crate_version` `crates/orbivisor-api/tests/cluster.rs::version_is_served_without_login` | 시험 |
| 서버 판은 로그인 없이 읽는다 | `crates/orbivisor-api/src/cluster.rs::get_version` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `web/src/pages/LoginPage.tsx::LoginPage` | `crates/orbivisor-api/tests/cluster.rs::version_is_served_without_login` `web/src/App.test.tsx` | 시험 |
| 판은 Debian 규칙으로 견준다 | `crates/orbivisor-types/src/version.rs::compare` `crates/orbivisor-api/src/cluster.rs::check_version` `crates/orbivisor-api/src/cluster.rs::require_current` `crates/orbivisor-api/src/fleet.rs::cluster_part` `crates/orbivisorctl/src/cli.rs::print_cluster_status` `web/src/lib/version.ts::compareVersions` | `crates/orbivisor-types/src/version.rs::compares_like_dpkg` `crates/orbivisor-types/src/version.rs::odd_strings_do_not_panic` `web/src/lib/version.test.ts` | 시험 |
| 노드는 등록할 때 판과 아는 기능을 알린다 | `crates/orbivisord/src/bootstrap.rs::register_node` `crates/orbivisord/src/bootstrap.rs::register_witness` `crates/orbivisor-types/src/node.rs::FEATURES` | `crates/orbivisord/src/bootstrap.rs::registration_records_the_build_version` `crates/orbivisord/src/bootstrap.rs::witness_registration_records_only_the_role_and_architecture` | 시험 |
| 노드의 형편에 달린 기능은 그 노드만 알린다 | `crates/orbivisord/src/bootstrap.rs::feature_list` `crates/orbivisord/src/bootstrap.rs::node_features` | `crates/orbivisord/src/bootstrap.rs::the_layout_feature_follows_the_node_layout` `crates/orbivisord/src/bootstrap.rs::kernel_dhcp_is_announced_on_linux_only` | 시험 |
| 지워진 기능 표시를 되살린다 | `crates/orbivisord/src/bootstrap.rs::refresh_features` `crates/orbivisord/src/member.rs::BRIDGE_REFRESH` | `crates/orbivisord/src/bootstrap.rs::refresh_restores_features_erased_by_an_old_leader` | 시험 |
| 새 기능은 모든 노드가 알릴 때만 받는다 | `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/cluster.rs::missing_feature` `crates/orbivisor-api/src/cluster.rs::lacking_feature` `crates/orbivisor-types/src/node.rs::all_have` `crates/orbivisor-types/src/node.rs::LB_METRICS` `crates/orbivisor-api/src/load_balancers/metrics.rs::ask` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-api/src/alerts/mod.rs::create_sdn_default_rules` `crates/orbivisor-api/src/settings.rs::check_storage_balance` `crates/orbivisor-api/src/san.rs::grow_volume_group` `crates/orbivisor-api/src/volumes.rs::reclaim_volume` `crates/orbivisor-types/src/node.rs::SAML_SCIM` `crates/orbivisor-api/src/realms.rs::require_role_features` `crates/orbivisor-api/src/scim_tokens.rs::create_scim_token` `crates/orbivisor-types/src/node.rs::CEPH_FS` `crates/orbivisor-api/src/resources.rs::create_pool` `crates/orbivisor-types/src/node.rs::SHARED_FOLDERS` `crates/orbivisor-types/src/node.rs::OS_PATCHING` `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-types/src/node.rs::ROLE_MENUS` `crates/orbivisord/src/bootstrap.rs` `crates/orbivisord/src/data-format.txt` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-types/src/node.rs` | `crates/orbivisor-api/tests/drain.rs::drain_needs_every_node_to_support_it` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` `crates/orbivisor-types/src/node.rs::status_features_round_trip_and_are_omitted_when_empty` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade` `crates/orbivisor-api/tests/scim.rs::tokens_open_only_the_scim_paths_of_their_realm` `crates/orbivisor-api/tests/saml_login.rs::realms_are_checked_and_show_what_to_register` `crates/orbivisord/src/bootstrap.rs::registration_records_the_build_version` `crates/orbivisor-api/tests/pools.rs::cephfs_pools_are_always_shared` `crates/orbivisor-api/tests/settings.rs::hidden_menus_are_checked_admin_only_and_wait_for_the_feature` | 시험 |
| 기능으로 막을 때는 판을 보지 않는다 | `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-api/tests/drain.rs::drain_needs_every_node_to_support_it` | 시험 |
| 기능 이름이 없는 새 칸은 이 빌드보다 낮은 노드가 없을 때만 쓴다 | `crates/orbivisor-api/src/cluster.rs::require_current` `crates/orbivisor-api/src/cluster.rs::upgrading` | `crates/orbivisor-api/tests/subscription.rs::subscription_waits_until_every_node_runs_this_build` `crates/orbivisor-api/tests/telemetry.rs::telemetry_waits_until_every_node_runs_this_build` | 시험 |
| 판의 유무로 막을 때는 판을 적지 않은 노드만 본다 | `crates/orbivisor-api/src/cluster.rs::require_upgraded` `crates/orbivisor-api/src/updates.rs::refresh_updates` `crates/orbivisor-api/src/updates.rs::upgrade_node` `crates/orbivisor-api/src/settings.rs::patch_settings` | `crates/orbivisor-api/tests/settings.rs::settings_wait_until_every_node_is_upgraded` `crates/orbivisor-api/tests/telemetry.rs::telemetry_waits_until_every_node_runs_this_build` | 시험 |
| 롤백 시작부터 대상 판의 기능만 공통 기능에 남긴다 | `crates/orbivisor-api/src/cluster.rs::shared_features` `crates/orbivisor-api/src/cluster.rs::missing_feature` `crates/orbivisor-api/src/cluster.rs::rollback_features` | `crates/orbivisor-api/tests/update_bundles.rs::new_feature_writes_are_refused_from_the_start_of_a_rollback` | 시험 |
| 클러스터가 쓸 수 있는 기능을 한 번에 읽는다 | `crates/orbivisor-api/src/cluster.rs::get_cluster_features` | `crates/orbivisor-api/tests/cluster.rs::cluster_features_are_read_by_any_principal` | 시험 |
| 기능 목록은 로그인한 누구나 읽는다 | `crates/orbivisor-api/src/cluster.rs::get_cluster_features` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/cluster.rs::cluster_features_are_read_by_any_principal` | 시험 |
| 웹 홈은 판이 섞인 동안 경고한다 | `web/src/dashboard/HealthStrip.tsx::nodeVersions` `web/src/dashboard/HealthStrip.tsx::HealthStrip` | `web/src/pages/DashboardPage.test.tsx` | 시험 |
| 판이 섞인 동안에도 앞 판의 자료와 읽기·쓰기가 그대로 된다 | `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/cluster.rs::require_current` `crates/orbivisor-cluster/src/store.rs::init` `crates/orbivisord/src/data-format.txt` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-types/src/node.rs::FEATURES` | `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| 더 새 판이 쓴 데이터 디렉터리로는 켜지 않는다 | `crates/orbivisord/src/data_format.rs::check_and_record` `crates/orbivisord/src/data_format.rs::DATA_FORMAT` `crates/orbivisord/src/main.rs::run` | `crates/orbivisord/src/data_format.rs::records_this_build_and_refuses_a_newer_one` `crates/orbivisord/tests/upgrade.rs::a_data_directory_of_a_newer_build_is_refused` | 시험 |
| 열 수 있는 데이터 디렉터리에는 이 빌드의 번호를 적는다 | `crates/orbivisord/src/data_format.rs::check_and_record` | `crates/orbivisord/src/data_format.rs::records_this_build_and_refuses_a_newer_one` `crates/orbivisord/src/data_format.rs::an_older_directory_starts_even_with_the_legacy_feature_list` | 시험 |
| 데몬은 스키마 판이 다른 클러스터 저장소를 쓰지 않는다 | `crates/orbivisor-cluster/src/store.rs::init` `crates/orbivisor-cluster/src/store.rs::SCHEMA_VERSION` `crates/orbivisor-cluster/src/state_machine.rs::install` | `crates/orbivisor-cluster/src/store.rs::newer_schema_is_refused` `crates/orbivisor-cluster/src/state_machine.rs::snapshot_with_newer_schema_is_refused` | 시험 |
| 모르는 저장소 파일 형식은 할 일과 함께 거절한다 | `crates/orbivisor-cluster/src/store.rs::open_error` `crates/orbivisor-cluster/src/store.rs::file_format` | `crates/orbivisor-cluster/src/store.rs::unknown_file_format_is_explained` | 시험 |
| USB와 메모리 회수의 전환 조건 | `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-api/src/usb.rs::check` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` | — | 코드 |

## 확인 메모

- **8c7a58b3 대조** — 직전 병합 `488de2aed`와의 롤링 업그레이드에서 혼합 중 S3 활성화와 버킷 생성이 `cluster_upgrading`으로 거절되는 것을 확인했다. 실제 Ceph 데이터를 사용한 업그레이드는 제외했다.

- **1100a375 대조** — 역할별 메뉴 지원을 알리지 않은 노드가 있을 때의 거절 조건을 대조했다. 혼합 판 시험에서 role-menus가 새 기능으로 감지됐고 이전 빌드가 남아 있을 때 409를 확인했다.

- **439f0bb0 대조** — 노드에 등록하는 두 기능과 저장 형식 번호를 대조했다. 혼용 시험은 구버전과 새 빌드의 기능 차이에 따라 거절을 검사한다. 실제 운영 클러스터의 전환은 미확인이다.

- **419a61f6 대조** — `data-format.txt`의 계획 194 항목, 노드 등록과 갱신 시점의 기능 목록, 풀 생성 거절을 대조했다. 새 기능을 허용한 뒤의 실제 마운트는 별개다.

- **369fe894 대조** — `07e2fcaf` 이후 기능 목록에는 `saml-scim` 한 건이 추가됐다. 혼용 시험은 SAML 영역 등록 CLI의 오류 코드를 확인한다. 구체적으로 어느 검사에서 거절했는지까지 단언하지 않는다. 기능 하나를 뺀 별도 SAML 시험은 HTTP 409와 오류 코드를 모두 확인한다. SCIM 토큰 생성의 기능 누락 시험은 오류 코드가 대상이다. HTTP 409는 `crates/orbivisor-api/src/cluster.rs::lacking_feature`에서 확인한다. 영역 만료 경보의 혼용 거절은 코드로 대조했다.

- **혼합 판 재검증** — `Q-1991`. `MIXED_CHECKED`에 USB·메모리 회수와 FC·볼륨 회수·스토리지 균형이 포함됐다. 앞 판이 이미 아는 기능은 혼합 판 거부를 시험하지 않는다. [시작 판별 결과](../../reviews/a4202cbb/reproduction.md).

- **이번 증분** — 계획 177의 `vm-ft`와 계획 179의 `upgrade-rollback`이 새 기능에 포함된다. `upgrade-rollback`은 앞 판의 기능 목록을 정하고, 이 문서는 공통 검사와 조회를 다룬다.

- **계보**:
  - 계획 32가 노드 상태의 판, `GET /version`, Debian 규칙의 비교, 판을 적지 않은 노드가 있을 때의 409 `cluster_upgrading`을 만들었다.
  - 설계 `docs/superpowers/specs/2026-11-26-naming-orbivisor-design.md` §3.4와 계획 74가 디렉터리 배치 맞추기, 옛 이름 받기, 기능
    `orbivisor-layout`을 더했다.
  - 계획 79가 앞 판에서 올리는 시험과 데이터 형식 번호를, 계획 88이 `GET /cluster/features`를 더했다. redb 파일 형식의 안내 문구는 코드 주석이
    계획 143을 가리킨다.
  - 지도가 적은 계획 12와 그 설계(`2026-10-27-robustness-design.md`)는 Task 정리와 전달 재시도의 문서이고, 이 스펙의 규칙은 찾지 못했다. 그래서
    머리의 계보에서 뺐다.
- **문서와 코드의 차이**:
  - `docs/architecture.md` 12.8절 "기록 칸" — 데이터 형식 번호를 2로 올렸다 — `DATA_FORMAT`은 1이다. 한 번 2로 올렸다가 되돌렸고, 새 칸은 앞 판이 보지
    않는 따로 둔 파일에 쓴다. 같은 문서의 뒤쪽 절은 "1 그대로"라고 적었다. 앵커 — `crates/orbivisord/src/data_format.rs::DATA_FORMAT`.
  - `crates/orbivisor-api/src/cluster.rs`의 `get_version` 주석 — `orbivisorctl`도 서버 판을 이 끝점으로 본다 — `orbivisorctl`에서 `/version`을
    부르는 곳을 찾지 못했다. 웹 로그인 화면과 쿠버네티스 구성 요소가 부른다.
  - `crates/orbivisor-api/src/cluster.rs`의 `ClusterFeatures.features` 설명 — 목록에 없는 기능의 끝점은 409 `cluster_upgrading`이다 — 설정의 `lockdown`과
    `host_trust`는 409 `feature_unavailable`, 노드 하나에 묻는 로그 읽기는 409 `node_too_old`, HTTP-01 인증서는 400 `http01_unavailable`이고, 조각
    업로드는 기능으로 막지 않는다(Q-52).
  - `docs/support-policy.md` 업그레이드 경로 표 — 되돌리기는 안 되고 근거는 데이터 형식 번호다 — 번호가 같은 앞 판은 이 검사로 막히지 않는다.
    지금 번호는 1이라, 이 검사가 있는 모든 앞 판이 여기에 든다. `docs/guide/patching.md` "되돌리기"는 저장소 형식이 같으면 그대로 열린다고 적어 두
    문서끼리도 다르다. 앵커 — `crates/orbivisord/src/data_format.rs::check_and_record`.
  - `docs/guide/patching.md` "되돌리기" — 데이터 형식 번호가 막으면 `cluster.redb`를 업그레이드 앞의 사본으로 되돌리고 옛 판으로 켠다 — 그것만으로는
    켜지지 않는다. 번호는 저장소를 열기 전에 `{data_dir}/data-format`에서 보고, 사본에는 그 파일이 없다. 오류 글대로 그 파일을 지워야 한다. 앵커 —
    `crates/orbivisord/src/main.rs::run`, `crates/orbivisord/src/upgrade_copy.rs::copy_store`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 롤링 업그레이드 시험은 두 경보의 직접 등록 거절을 본다. 혼합 판의 기록 수집, 묶음 설치와 실제 경보 발생까지 시험하지 않는다.
  - 서버 판은 로그인 없이 읽는다: "웹 로그인 화면"의 판을 읽지 못한 때.
  - 노드는 등록할 때 판과 아는 기능을 알린다: 일반 노드의 `data_format`(시험은 위트니스만 본다).
  - 노드의 형편에 달린 기능은…: "HTTP-01 리스너를 켠 노드".
  - 지워진 기능 표시를 되살린다: 60초 주기(시험은 갱신 함수를 바로 부른다), "위트니스의 기능이 지워졌다"(같은 함수의 시험은 일반 노드로만 있다).
  - 새 기능은 모든 노드가 알릴 때만 받는다: "꺼진 노드도 센다". "마지막 노드까지 올렸다"는 앞 판 바이너리를 준 `upgrade-it` 시험에서만 돌고, 앞 판이
    모르는 기능이 있을 때만 단언한다. CI의 기본 앞 판(직전 커밋)은 기능을 더한 커밋이 아니면 이 빌드의 기능을 모두 알아 단언하지 않는다(대장 `Q-1791`). `docs/support-policy.md`와 `docs/reliability.md`는 이 시험이 PR·push마다 돈다고 적었지만 CI는 2026-12-20부터 손으로만 돈다(대장 `D-1281`).
    모두 올린 뒤에는 기능 몇 개만 둘째·셋째 노드로 불러 본다.
  - 기능 이름이 없는 새 칸은…: "더 높은 판이 섞여 있다".
  - 클러스터가 쓸 수 있는 기능을 한 번에 읽는다: 이름 순(시험은 들었는지만 본다).
  - 판이 섞인 동안에도 앞 판의 자료와…: 이 시험도 앞 판 바이너리를 준 `upgrade-it`에서만 돈다. 앞 판은 CI가 고른 직전 main이다.
  - 더 새 판이 쓴 데이터 디렉터리로는 켜지 않는다: 저장소를 열기 전이라는 차례, 숫자가 아닐 때 데몬이 끝나는 것(시험은 함수까지 본다). 데몬을 켜는 시험은
    `upgrade-it` 기능에서만 빌드되고 앞 판은 없어도 된다.
  - 데몬은 스키마 판이 다른 클러스터 저장소를…: 시험은 오류의 종류와 번호만 보고 글은 보지 않는다. 지금 상태를 바꾸지 않는 것도 코드로 확인했다.
- **세 가지 409 판정**: 공통 기능 검사(`crates/orbivisor-api/src/cluster.rs::require_feature`), 이 빌드의 판(`require_current`), 판의 유무(`require_upgraded`)는
  노드가 적은 `features`와 `version`만 본다. 클러스터 업그레이드 조율이 도는지는 보지 않는다. 어느 쓰기가 어느 판정을 쓰는지는 그 쓰기의 주인이 적는다.
- **다루지 않는 것**:
  - 디렉터리를 새 이름으로 옮기고 잇기, 옛 이름의 경로·소켓·실행 환경 변수, 설정 파일 고르기, 데이터 디렉터리 잠금, 디렉터리 배치가 맞았는지 가리는 조건과
    `orbivisor-layout`을 기다리는 관리 Ceph 경로·ACME 훅 — `node-layout`
  - 기능마다 무엇을 막는지는 그 기능을 가진 capability가 적는다. 공통 검사와 다르게 세거나 답하는 곳: 온라인 노드만 세는 용량 예측 — `capacity`,
    시뮬레이션과 장애 미리보기 — `ha-simulation`, `GET /capacity`와 `GET /topology/physical` — `capacity`·`physical-network`; 합류하는 노드 자신을 빼는 여러 링크의 합류 — `cluster-membership`; 409
    `feature_unavailable`인 설정의 `lockdown`(`off`가 아닌 값)과 `host_trust`(위트니스를 세지 않는다) — `cluster-settings`; 노드 하나만 보는 409
    `node_too_old` — `system-logs`; 기능이 없으면 옛 동작을 하는 리더 루프.
  - 이 빌드의 판이나 판의 유무로 막는 쓰기의 목록 — 설정 `cluster-settings`, 투표 멤버 상한 `raft-voters`, 노드 업데이트 작업 `node-updates`, 구독 키
    `license`, 텔레메트리 `telemetry`, 원격 `remotes`, 원격을 모으는 허브 `fleet-view`, 영역 `auth-realms`, 백업 사본 보내기와 받기 `backup-copies`, 사본
    대상이 있는 백업 작업 `backup-jobs`. 위 요구사항의 `PATCH /settings`와 `PUT /subscription`은 공통 규칙의 예다.
  - LDAP 및 SCIM을 쓰지 않는 OIDC·SAML 로그인도 사용자를 만들거나 맞추기 앞에 이 빌드의 판을 본다. 낮은 판의 노드가 남은 동안 올린 노드로 하는 로그인은 LDAP이면 409
    `cluster_upgrading`(시험 `crates/orbivisor-api/tests/ldap_login.rs::realm_logins_wait_until_every_node_runs_this_build`)이고, SCIM을 쓰지 않는 OIDC면 302
    `/login?error=sso_failed`다. SCIM을 쓰는 OIDC·SAML은 `crates/orbivisor-api/src/users.rs::external_login`에서 먼저 `scim_sync::login`으로 보낸다 — `auth-realms`, `oidc-sso`, `saml-sso`, `scim-provisioning`
  - CLI의 `cluster status`가 내는 섞인 판 경고, 낮은 판의 합류를 막는 409 `version_too_old`, `GET /cluster` 멤버의 `version` —
    `cluster-membership`
  - 노드를 차례로 올리는 조율, 데이터 형식이 섞였다는 사전 점검, 업그레이드 앞의 저장소 사본(`last-version`) — `cluster-upgrade`. 그 계획의 지금 판과 새
    판은 Debian 규칙으로 고르지 않는다. 새 판은 글자 순(그 스펙의 결함 의심), 지금 판은 주·부 번호 다음에 글자 순이다.
  - 상태 백업 머리에 적는 스키마 판 — `state-backup`, 그 판의 확인과 `orbivisord restore-state` — `cluster-restore`, `orbivisord recover-quorum` — `raft-voters`
  - 빠진 등록과 바뀐 브리지를 1분마다 바로잡는 것 — `nodes`, 알릴 클러스터 링크를 고르는 것 — `multi-link`
  - 노드 하나의 패키지 업데이트와 채널 — `node-updates`, 구성 요소 판과 권고 — `security-advisories`
  - 라이브 마이그레이션의 QEMU 판과 `migrate-machine-pin` — `live-migration`
  - 내장 DHCP의 배치 조건 — `ipam-dhcp`
  - 원격 클러스터의 기능 확인과 가장 낮은 판 — `fleet-view`·`fleet-move`·`remotes`, 쿠버네티스 구성 요소의 기능 확인 — `kubernetes`
- **대장 Q-30에 대해 확인한 것**: `kernel-dhcp`와 `http01`은 클러스터 전체를 막는 데 쓰이지 않는다. `kernel-dhcp`는 노드를 거르거나 VM을 켤 그 노드 하나를 볼
  때(`crates/orbivisor-api/src/scheduler.rs::no_kernel_dhcp`), `http01`은 인증서가 덮는 노드만 볼 때
  (`crates/orbivisor-api/src/acme/api.rs::check_certificate`) 쓴다.
- **남은 의문**(코드로만 확인, 재현하지 않음):
  - 의문: `orbivisord recover-quorum`과 `orbivisord restore-state`는 이 노드의 저장소가 이 빌드의 것인지 보지 않는다. 두 명령은 데이터 형식 번호를 보지 않는다.
    `recover-quorum`은 저장소의 스키마 판도 읽지 않고 `--yes`면 멤버십 항목을 쓰며, 파일 형식을 열지 못하면 할 일 대신 데몬을 멈추라는 안내를 낸다.
    `restore-state`는 백업 머리의 스키마 판만 본다. 의도인지는 문서에서 찾지 못했다. 앵커 — `crates/orbivisord/src/main.rs::recover_quorum`,
    `crates/orbivisor-cluster/src/recover.rs::force_single_voter`, `crates/orbivisord/src/restore_state.rs::ensure_not_open`.
  - 결함 의심: 옛 판 리더가 지운 `data_format`이 되살아나지 않는다. 지금 동작 — 주기 갱신은 `features`와 `cluster_addresses`만 고치므로 `data_format`과
    `started_at`은 다음 등록까지 비어 있을 수 있다. 의심하는 까닭 — 갱신 함수의 주석은 옛 판 리더가 모르는 칸을 빼고 상태를 다시 쓰는 것을 고치려 한다고 했고, 이
    칸을 더하기 앞의 `NodeStatus`는 모르는 칸을 버린다. 비면 업그레이드 사전 점검이 형식이 섞였다고 경고한다(막지는 않는다). 앵커 —
    `crates/orbivisord/src/bootstrap.rs::refresh_features`, `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan`.
- **이번 증분** — `lb-proxy`·`lb-tls`·`wire-encryption`·`port-mirror`·`router-bgp`·`sdn-failover`·`evpn-zone`이 새로 공지된다. `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build`의 위 사례는 이 중 첫 두 기능만 직접 다룬다.
- **과거 시험 중단** — `Q-1991`. `dd3d6195`에서 올리는 격리 시험은 `a4cb899c`와 `93aabc94`에서 각각 앞 판 노드 셋을 시작한 뒤 `MIXED_CHECKED`에 빠진 기능을 확인하는 단계에서 중단했다. 뒤의 프록시·TLS 조건과 노드별 교체는 이 실행으로 검증되지 않았다. [시험 기록](../../reviews/93aabc94/reproduction.md).
