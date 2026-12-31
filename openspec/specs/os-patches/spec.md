# os-patches

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 lifecycle · 계보 계획 199, 201 · 안내서 `docs/guide/patching.md#os-보안-패치호스트와-게스트-계획-199-기능-os-patching`

## Purpose

관리자는 노드에 남은 OS 보안 공지와 재부팅 필요 여부를 확인하고 롤링 업그레이드에서 패치할 범위를 고른다.
노드와 게스트는 배포판의 공지 해석과 설치할 패키지 선별 규칙을 공유한다.

## Requirements

### Requirement: 노드 확인은 관리자와 기능을 갖춘 클러스터에 한한다

API는 `POST /nodes/{key}/os-patches/check`에 루트의 `cluster.admin`을 요구하고 모든 노드가 `os-patching`을 알릴 때 온라인인 지원 노드만 확인해야 한다(SHALL).

#### Scenario: 확인할 수 없는 노드

- **WHEN** 관리자가 위트니스 또는 `status.os_patches`가 없는 노드를 지정한다
- **THEN** 400 `os_patches_unsupported`다. 보고가 있는 일반 노드가 오프라인이면 409 `node_offline`이다

#### Scenario: 권한과 기능

- **WHEN** operator가 확인을 요청한다
- **THEN** 403 `forbidden`이다. 관리자여도 기능을 모르는 노드가 남았으면 409 `cluster_upgrading`이다

### Requirement: 같은 노드의 확인 Task는 다시 쓴다

API는 해당 노드에서 끝나지 않은 확인·설치 중 먼저 찾은 Task가 확인이면 그 Task를 돌려주고 설치면 확인을 거절해야 한다(SHALL).

#### Scenario: 확인이 처음이거나 진행 중이다

- **WHEN** 다른 확인이나 설치가 없는 `node1`의 확인을 요청한다
- **THEN** 202이고 `node-os-patch-check`의 `node`와 `target`은 모두 그 노드 id다. 끝나기 전에 같은 요청을 하면 202로 앞 Task를 돌려준다

#### Scenario: 설치 중이다

- **WHEN** `node-os-patch`, `node-package-install` 또는 `node-upgrade`가 같은 노드에서 끝나지 않았다
- **THEN** 설치가 먼저 조회되면 409 `upgrade_in_progress`다

### Requirement: 노드는 시작할 때와 원본이 바뀔 때 보고를 갱신한다

노드는 Linux에서 업데이트를 명시적으로 끄지 않았고 패키지 관리자가 있으면 재부팅 필요 여부를 먼저 쓰고 주기와 원본의 변화에 맞춰 자동 확인해야 한다(SHALL).

#### Scenario: 기본 주기

- **WHEN** dnf와 apt-get이 모두 있는 일반 노드를 켠다
- **THEN** dnf를 우선 쓰며 시작 시 기존 관리자 정보가 없거나 `reboot_required`가 달라졌을 때 관리자 종류와 재부팅 여부를 기록한다. 기본 첫 확인은 60초 뒤, 다음 확인은 앞 확인이 끝나고 24시간 뒤다

#### Scenario: 원본 변경 감지

- **WHEN** 지난 보고가 사라지거나 보고의 `source`와 클러스터의 선택이 다르다
- **THEN** 5초마다 조건을 살피고 다음 시각 전이라도 확인한다. 결과를 쓰지 못하면 60초 쉰 뒤 다음 주기를 잡는다

### Requirement: 노드 확인은 명령 하나마다 시간과 출력량을 제한한다

노드는 확인과 설치 명령 실행을 직렬화하고 확인 명령마다 대기 시간과 받아들일 표준 출력 크기를 제한해야 한다(SHALL).

#### Scenario: 저장소가 응답하지 않는다

- **WHEN** `LANG=C`, `LC_ALL=C`로 실행한 확인 명령이 600초 안에 끝나지 않는다
- **THEN** 그 확인이 실패한다. 표준 출력이 32 MiB 이상이어도 실패하며, 성공한 명령의 출력은 손실 허용 UTF-8로 읽는다

### Requirement: dnf 보안 공지는 목록의 id로 묶는다

노드는 dnf의 보안 목록에서 공지별 패키지와 수정 버전을 읽고 같은 id의 상세 정보에서 제목·날짜·CVE를 채워야 한다(SHALL).

#### Scenario: 같은 공지가 여러 패키지를 고친다

- **WHEN** `updateinfo list --security`에 같은 id가 여러 줄 있고 상세 정보의 `CVEs`에 CVE가 있다
- **THEN** 공지 한 건에 패키지를 모으고 `security_packages`는 서로 다른 이름 수로 센다. `Critical`, `Important`, `Moderate`, `Low`는 각각 `critical`, `high`, `medium`, `low`다
- **AND** `dbus-common-1:1.14.10-6.el10_3.1.noarch`의 수정 버전은 `1:1.14.10-6.el10_3.1`이다. 제목 앞의 알려진 심각도는 제거하고 `Updated`의 첫 낱말을 `issued`로 쓴다

#### Scenario: 전체 업데이트 수

- **WHEN** `--refresh`로 목록을 받았고 캐시의 `repoquery --upgrades`에 같은 이름이 두 번 나온다
- **THEN** `updates`에는 한 번만 센다. `orbivisor`로 시작하는 이름은 전체 업데이트 수에서 제외한다

### Requirement: dnf 목록을 읽지 못한 경우와 공지 자료가 없는 경우를 구분한다

노드는 dnf가 준 패키지 줄을 하나도 해석하지 못하면 오류를 남기고 보안 목록만 비어 있고 전체 업데이트가 있으면 설치한 것을 포함한 공지 유무도 확인해야 한다(SHALL).

#### Scenario: 지원하지 않는 출력

- **WHEN** 패키지 꼴의 낱말이 있지만 `Important/Sec.` 같은 형식의 공지를 한 건도 만들 수 없다
- **THEN** `cannot read the advisory list` 오류다. 저장소 목록을 갱신할 때는 `skip_if_unavailable=0`을 전체와 저장소별로 지정한다

#### Scenario: 공지 없는 미러

- **WHEN** 보안 목록이 비고 올릴 패키지 `bash`가 있다
- **THEN** `updateinfo list --all`도 비면 `advisories_missing=true`다. 전체 업데이트도 비었으면 추가 조회를 생략한다

### Requirement: 재부팅을 기다리는 dnf 패키지는 남은 공지에서 걸러 낸다

노드는 재부팅이 필요할 때 dnf 공지 줄의 패키지 이름이 전체 업데이트 후보에서 빠졌으면 그 줄을 집계에서 빼야 한다(SHALL).

#### Scenario: 새 커널 설치 직후

- **WHEN** `kernel-core`와 `vim-minimal`에 공지가 있고 `reboot_required=true`이며 `vim-minimal`만 더 올릴 수 있다
- **THEN** `vim-minimal`만 남는다. 더 새 `kernel-core`가 후보에 있으면 그 줄도 센다
- **AND** 재부팅 대기가 아니면 올릴 수 없는 패키지의 공지도 남긴다

### Requirement: apt 보안 업데이트는 패키지별로 센다

노드는 apt 목록을 갱신하고 `dist-upgrade` 모의 실행의 `Inst` 줄에서 보안 저장소 판을 골라 심각도 없는 공지로 만들어야 한다(SHALL).

#### Scenario: 여러 출처에 같은 판이 있다

- **WHEN** `openssl`의 수정 판 뒤에 `Debian-Security`가 있고 `libssl3t64`에는 일반 저장소와 `noble-security`가 함께 있으며 `vim`은 일반 저장소에만 있다
- **THEN** `unrated=2`이고 공지 id는 각 패키지 이름이다. 수정 판을 표시하고 `Conf` 줄을 세지 않는다
- **AND** 목록 갱신에는 `APT::Update::Error-Mode=any`, 잠금 대기에는 600초를 지정한다

### Requirement: 보고에는 심각도가 높은 공지부터 담는다

노드는 해석한 공지 전체의 심각도별 수를 먼저 세고 심각도와 id 내림차순으로 정렬한 앞 100건을 보고해야 한다(SHALL).

#### Scenario: 공지와 세부 목록이 길다

- **WHEN** 서로 다른 낮음 공지 500건을 읽는다
- **THEN** `counts.low=500`, `advisories`는 100건이고 `truncated=true`다. dnf에서 새로 받아들이는 공지 id는 최대 5,000개다
- **AND** dnf 공지 하나의 패키지와 CVE는 각각 12개까지 담고 자르기 전 수를 `packages_total`, `cves_total`로 준다. 표시할 항목의 글은 제어 문자를 빼고 160자로 제한한다

### Requirement: 노드는 설치 예상과 현재 재부팅 필요를 구분한다

노드는 설치 범위별 재부팅 예상인 `expect_reboot`와 지금 재부팅해야 하는지 나타내는 `reboot_required`를 따로 계산해야 한다(SHALL).

#### Scenario: 설치 전

- **WHEN** `kernel-core`나 `libc6`가 보안 공지의 패키지에 있다
- **THEN** `expect_reboot=security`로 두 범위 모두 재부팅을 예상한다. 일반 후보에만 있으면 `all`에서만 예상한다. 이미 재부팅이 필요하면 설치 후보가 없어도 할 일이 있다

#### Scenario: dnf의 실행 커널

- **WHEN** `needs-restarting -r` 표준 출력에 `Reboot is required`가 있거나 RPM 목록에서 현재 갈래의 마지막 설치 커널이 실행 중인 판과 다르다
- **THEN** `reboot_required=true`다. 모듈을 제외하고 `+64k` 같은 꼬리표를 떼어 대조한다. 현재 커널이 목록에 없으면 커널 비교만으로 재부팅을 요구하지 않는다

#### Scenario: apt의 다음 커널

- **WHEN** `/run/reboot-required`가 있거나 `/vmlinuz`, `/boot/vmlinuz` 순서로 찾은 첫 `vmlinuz-` 링크의 판이 실행 중인 커널과 다르다
- **THEN** `reboot_required=true`다

### Requirement: 확인 실패가 앞선 공지를 지우지 않는다

노드는 수동 확인이 실패하면 Task를 실패로 끝내고 지난 보고에 이번 실패 원인과 새 재부팅 판단을 반영해야 한다(SHALL).

#### Scenario: 저장소 연결 실패

- **WHEN** 지난 공지 3건이 있는데 dnf가 메타데이터 다운로드에 실패한다
- **THEN** `problem=unreachable`, `error`와 이번 `source`를 쓰고 지난 공지 수와 기존 `checked_at`을 보존한다. 첫 실패면 이번 시각을 유닉스 초로 쓴다
- **AND** ISO 열기 실패는 `source`, rpmdb 열기 실패는 `failed`다. 표시 오류에서 URL의 계정 부분을 가리고 줄바꿈 외 제어 문자와 방향 제어 문자를 걸러 마지막 1,000자를 남긴다

### Requirement: 롤링 업그레이드는 선택한 범위의 패치만 노드에 맡긴다

리더는 `packages=os`의 패키지 단계에서 계획의 `os_scope`를 `node-os-patch`에 넘기고 생략한 범위는 `security`로 정해야 한다(SHALL).

#### Scenario: 보안 외 업데이트만 있다

- **WHEN** 보안 패키지와 재부팅 대기가 없고 `vim`만 올릴 수 있다
- **THEN** 기본 범위 계획은 `os_patches_none`으로 막힌다. `all`이면 전체 업데이트를 대상으로 삼아 설치 Task의 `scope`도 `all`이다

#### Scenario: 원본을 바꾼 뒤

- **WHEN** 보고의 원본이 새로 선택한 파일과 다르다
- **THEN** 계획에 `os_patches_source_changed`가 나온다. 새로 확인한 원본에 공지 정보가 없으면 보안 전용 범위가 `os_patches_no_advisories`로 막힌다

### Requirement: dnf 설치는 서명 검사를 켜고 제품 패키지를 제외한다

노드는 dnf 설치 명령에 전역·저장소별·로컬 패키지의 서명 확인과 `--exclude=orbivisor*`를 지정해야 한다(SHALL).

#### Scenario: 설치 범위가 다르다

- **WHEN** `security`로 설치한다
- **THEN** `gpgcheck=1`, `*.gpgcheck=1`, `localpkg_gpgcheck=1`을 지정하고 `upgrade --security`를 실행한다. `all`이면 `--security`를 뺀다

### Requirement: apt 설치에는 선별한 이름만 넘긴다

노드는 설치 직전에 apt를 다시 모의 실행해 범위에 해당하는 이름을 거르고 `install --only-upgrade`의 인자로 넘겨야 한다(SHALL).

#### Scenario: 후보가 섞였다

- **WHEN** `security`에서 보안 후보에 `openssl`, `libssl3t64:amd64`, `orbivisor`, 옵션 모양의 이름이 섞여 있다
- **THEN** 앞의 두 이름만 넘긴다. `all`도 제품 이름과 잘못된 이름을 거른다. 남는 이름이 없으면 설치 명령 대신 `true`로 끝낸다
- **AND** 설정 파일 처리는 `--force-confdef`와 `--force-confold`를 지정한다

### Requirement: 설치 중 데몬을 다시 켜면 기존 유닛을 확인한다

노드는 새 설치가 다른 업그레이드와 충돌하면 중단하고 이미 시작한 설치는 Task별 일시 유닛과 로그를 통해 이어서 확인해야 한다(SHALL).

#### Scenario: 새 설치와 다른 노드 작업

- **WHEN** 다른 노드의 패키지 설치나 `san-prepare`가 `running`인 것을 새 설치가 발견한다
- **THEN** `upgrade_in_progress`로 시작하는 오류로 실패한다

#### Scenario: 설치 중 재시작

- **WHEN** 실행 중이던 Task를 복구한다
- **THEN** 유닛이 돌고 있으면 기다린다. 유닛이 사라졌어도 로그에 시작 표시가 있으면 로그로 판정한다. 시작 표시도 없으면 설치를 시도한다

### Requirement: 설치가 끝나면 재부팅 판단을 기록한다

노드는 설치 성공 뒤 보고를 갱신하고 남은 심각·중요 공지 수를 성공 Task의 경고로 알려야 한다(SHALL).

#### Scenario: 중요 공지 하나가 남았다

- **WHEN** 유닛은 성공했으나 다시 확인한 보고에 `high=1`, `critical=0`이다
- **THEN** Task는 `succeeded`이며 `status.error`에 `1 critical or important`가 들어간다

#### Scenario: 갱신 실패

- **WHEN** 설치 후 확인 명령이 실패했으나 보고 쓰기에 성공했다
- **THEN** 로그에 경고를 남기며 그 실패만으로 설치 Task를 실패시키지 않는다. 보고 자체를 쓰지 못하면 Task가 실패한다

### Requirement: CLI는 노드와 게스트의 미확인 상태도 요약한다

CLI는 `patch status`에서 위트니스와 컨테이너를 빼고 노드와 VM 각각의 패치 필요·재부팅 필요·확인 불가 수와 노드 원본을 보여야 한다(SHALL).

#### Scenario: 확인할 수 없는 VM이 있다

- **WHEN** 노드 한 대에 공지가 있고 VM 한 대에 `agent_old` 오류가 있다
- **THEN** 노드 한 대는 패치 필요, VM 한 대는 `unknown`이다. 노드에 패치나 재부팅이 필요하면 `cluster upgrade preview --packages os`와 시작 명령을 안내한다
- **AND** `patch nodes`는 상태 표와 오류를, `patch nodes n1`은 공지별 심각도·CVE·수정 판을 더 보여 준다. 줄인 목록은 생략 수나 불완전 표시가 붙는다

### Requirement: CLI 수동 확인은 한 대상만 기다린다

CLI는 `patch check`에서 노드와 VM 중 하나만 받고 확인 Task가 성공하면 그 대상의 공지를 다시 조회해야 한다(SHALL).

#### Scenario: 원본 선택

- **WHEN** `patch check --vm web --source p`를 실행한다
- **THEN** 확인 본문에 `source`로 `p`를 보내고 최대 30분 기다린 뒤 VM 상세를 요청한다. `--node n1`은 빈 객체로 확인하고 노드 상세에서 보고를 읽는다
- **AND** 대상 생략, `--node`와 `--vm` 동시 지정, `--node`와 `--source` 조합은 인자 오류다

### Requirement: 보안 패치 화면은 볼 수 있는 대상과 작업을 가른다

웹은 `/patches`에서 클러스터 기능과 읽기·쓰기 권한에 따라 탭과 실행 버튼을 표시해야 한다(SHALL).

#### Scenario: 기능이나 권한이 부족하다

- **WHEN** 옛 노드가 있어 `os-patching`을 사용할 수 없다
- **THEN** 관리자는 업그레이드 안내를 본다. 관리자 권한이 없는 사용자는 화면 틀이 `/patches` 진입부터 막는다

#### Scenario: 노드 패치를 시작할 수 없다

- **WHEN** 모든 일반 노드가 확인 전이거나 확인 실패 상태다
- **THEN** 관리자에게도 노드 패치 버튼을 비활성화한다. 미완료 업그레이드가 있으면 새 패치를 막되 예약 중에는 노드별 수동 확인이 가능하다

### Requirement: 웹은 확인 실패와 공지 정보 누락을 구별한다

웹은 보고의 오류·확인 시각·공지 수·재부팅 필요·공지 정보 유무 순으로 상태를 판정하고 대표 보고와 다음 할 일을 표시해야 한다(SHALL).

#### Scenario: 공지가 남은 지난 보고

- **WHEN** 오류가 있는 보고에 지난 중요 공지가 하나 있다
- **THEN** 확인 실패로 표시한다. 오류가 없고 확인 시각이 있으면 공지 한 건 이상, 재부팅 필요, 공지 정보 없음, 최신 순으로 판정한다
- **AND** 대표 수는 확인 시각이 있는 보고 중 심각·중요 합이 가장 크고 다음으로 전체 수가 큰 한 보고에서 가져온다. 공지에서 CVE와 수정 판을, 확인 시각 아래에서 패치 파일의 생성일을 볼 수 있다

#### Scenario: 여러 조치가 겹친다

- **WHEN** 일반 노드에 저장소 연결 실패와 패치할 노드가 함께 있고 진행할 업그레이드가 없다
- **THEN** 저장소 연결 안내를 먼저 한다. 이어 원본 문제, 노드 패치, 노드 재부팅, 설치 가능한 VM의 패치·재부팅, 노드 확인 실패, 공지 정보 없음, 확인 대기, 완료 순이다

### Requirement: 웹은 노드 패치의 중단 영향과 예약 시각을 확인한다

웹은 노드 패치 계획에서 멈출 VM을 구분하고 시작 가능한 계획에만 즉시 실행이나 예약을 허용해야 한다(SHALL).

#### Scenario: 같은 VM이 여러 노드에 나온다

- **WHEN** `POST /cluster-upgrades/preview`의 대상 중 `a`는 두 번 모두 `live`, `b`는 한 번 `live`이고 한 번 `cold`다
- **THEN** 정지 없는 이동은 한 대, 멈출 VM은 `b`다. `stay`도 정지에 넣고 건너뛸 노드의 VM은 빼며 이름 중복을 없앤다
- **AND** 기본값은 `packages=os`, `os_scope=security`, `restart=auto`, `move_back=true`, `allow_no_quorum_margin=false`, 빈 `vm_actions`다

#### Scenario: 다음 날 새벽을 예약한다

- **WHEN** 계획 조회가 끝나고 `can_start=true`일 때 내일 현지 시각 02시로 예약한다
- **THEN** `POST /cluster-upgrades`에 유닉스 밀리초 `start_at`을 더한다. 빈 시각이나 현재 이하, 90일 뒤 이상은 화면에서 막는다. `upgrade_precheck_failed`면 계획을 다시 조회한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 노드 확인은 관리자와 기능을 갖춘 클러스터에 한한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/os_patches.rs::check_os_patches` `crates/orbivisor-api/src/os_patches.rs::check_supported` `crates/orbivisor-api/src/backups.rs::check_online` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-types/src/task.rs::needs_os_patching` `crates/orbivisor-types/src/node.rs::FEATURES` | `crates/orbivisor-api/tests/os_patches.rs::options_that_do_not_fit_are_refused` | 시험 |
| 같은 노드의 확인 Task는 다시 쓴다 | `crates/orbivisor-api/src/os_patches.rs::check_os_patches` `crates/orbivisor-types/src/task.rs::is_node_upgrade` `crates/orbivisor-api/src/tasks.rs::perform` | `crates/orbivisor-api/tests/os_patches.rs::the_check_task_records_the_advisories` `crates/orbivisor-api/tests/os_patches.rs::the_patch_task_runs_dnf_in_a_unit_and_reports_a_new_kernel` | 시험 |
| 노드는 시작할 때와 원본이 바뀔 때 보고를 갱신한다 | `crates/orbivisord/src/config.rs::os_patch_config` `crates/orbivisord/src/config.rs::default_check_interval` `crates/orbivisord/src/config.rs::default_first_check` `crates/orbivisord/src/member.rs::start_inner` `crates/orbivisor-api/src/os_patches.rs::manager` `crates/orbivisor-api/src/os_patches.rs::refresh_reboot` `crates/orbivisor-api/src/os_patches.rs::spawn` `crates/orbivisor-api/src/os_patches.rs::source_changed` | — | 코드 |
| 노드 확인은 명령 하나마다 시간과 출력량을 제한한다 | `crates/orbivisor-api/src/os_patches.rs::run` `crates/orbivisor-api/src/os_patches.rs::gather` `crates/orbivisor-api/src/os_patches.rs::text` `crates/orbivisor-api/src/os_patches.rs::check` `crates/orbivisor-api/src/os_patches.rs::install` | — | 코드 |
| dnf 보안 공지는 목록의 id로 묶는다 | `crates/orbivisor-api/src/os_patches.rs::check_dnf` `crates/orbivisor-types/src/os_patch_cmd.rs::DNF_LIST` `crates/orbivisor-types/src/os_patch_cmd.rs::DNF_INFO` `crates/orbivisor-types/src/os_patch_cmd.rs::DNF_UPGRADES` `crates/orbivisor-types/src/os_patch.rs::from_dnf` `crates/orbivisor-types/src/os_patch.rs::parse_dnf` `crates/orbivisor-types/src/os_patch.rs::nevra` `crates/orbivisor-types/src/os_patch.rs::severity` | `crates/orbivisor-types/src/os_patch.rs::dnf_advisories_carry_severity_cves_and_fixed_packages` `crates/orbivisor-types/src/os_patch.rs::names_with_dashes_and_epochs_are_split` `crates/orbivisor-api/tests/os_patches.rs::the_check_task_records_the_advisories` | 시험 |
| dnf 목록을 읽지 못한 경우와 공지 자료가 없는 경우를 구분한다 | `crates/orbivisor-api/src/os_patches.rs::check_dnf` `crates/orbivisor-types/src/os_patch_cmd.rs::DNF_LIST` `crates/orbivisor-types/src/os_patch_cmd.rs::dnf_without_advisories` `crates/orbivisor-types/src/os_patch_cmd.rs::DNF_ANY` `crates/orbivisor-types/src/os_patch.rs::from_dnf` | `crates/orbivisor-types/src/os_patch.rs::a_list_in_an_unknown_format_is_an_error_and_a_long_one_is_cut` `crates/orbivisor-types/src/os_patch_cmd.rs::a_repository_that_cannot_be_reached_is_never_skipped_silently` `crates/orbivisor-api/tests/os_patches.rs::what_cannot_be_known_is_never_shown_as_up_to_date` | 시험 |
| 재부팅을 기다리는 dnf 패키지는 남은 공지에서 걸러 낸다 | `crates/orbivisor-types/src/os_patch.rs::from_dnf` `crates/orbivisor-api/src/os_patches.rs::check_dnf` | `crates/orbivisor-types/src/os_patch.rs::an_installed_kernel_that_waits_for_the_restart_is_not_counted` `crates/orbivisor-api/tests/os_patches.rs::the_patch_task_runs_dnf_in_a_unit_and_reports_a_new_kernel` | 시험 |
| apt 보안 업데이트는 패키지별로 센다 | `crates/orbivisor-api/src/os_patches.rs::apt_simulate` `crates/orbivisor-api/src/os_patches.rs::check_apt` `crates/orbivisor-types/src/os_patch_cmd.rs::APT_UPDATE` `crates/orbivisor-types/src/os_patch_cmd.rs::APT_SIMULATE` `crates/orbivisor-types/src/os_patch_cmd.rs::apt_updates` `crates/orbivisor-types/src/os_patch.rs::parse_apt` `crates/orbivisor-types/src/os_patch.rs::from_apt` | `crates/orbivisor-types/src/os_patch.rs::apt_counts_only_the_security_archive` `crates/orbivisor-types/src/os_patch_cmd.rs::apt_updates_know_the_security_archive` `crates/orbivisor-types/src/os_patch_cmd.rs::a_repository_that_cannot_be_reached_is_never_skipped_silently` | 시험 |
| 보고에는 심각도가 높은 공지부터 담는다 | `crates/orbivisor-types/src/os_patch.rs::found` `crates/orbivisor-types/src/os_patch.rs::parse_dnf` `crates/orbivisor-types/src/os_patch.rs::clean` | `crates/orbivisor-types/src/os_patch.rs::a_hostile_list_is_cut_and_cleaned` `crates/orbivisor-types/src/os_patch.rs::dnf_advisories_carry_severity_cves_and_fixed_packages` `crates/orbivisor-types/src/os_patch.rs::a_list_in_an_unknown_format_is_an_error_and_a_long_one_is_cut` | 시험 |
| 노드는 설치 예상과 현재 재부팅 필요를 구분한다 | `crates/orbivisor-types/src/os_patch.rs::needs_reboot` `crates/orbivisor-types/src/os_patch.rs::found` `crates/orbivisor-types/src/os_patch.rs::assembled` `crates/orbivisor-types/src/os_patch.rs::expects_reboot` `crates/orbivisor-types/src/os_patch.rs::has_work` `crates/orbivisor-api/src/os_patches.rs::reboot_required` `crates/orbivisor-types/src/os_patch_cmd.rs::rpm_kernel_waits` `crates/orbivisor-types/src/os_patch_cmd.rs::linked_kernel_waits` `crates/orbivisor-types/src/os_patch_cmd.rs::says_reboot` `crates/orbivisord/src/config.rs::os_patch_config` | `crates/orbivisor-types/src/os_patch.rs::dnf_advisories_carry_severity_cves_and_fixed_packages` `crates/orbivisor-types/src/os_patch_cmd.rs::a_kernel_that_is_not_running_waits_for_a_reboot` `crates/orbivisor-api/tests/os_patches.rs::the_check_task_records_the_advisories` `crates/orbivisor-api/tests/os_patches.rs::the_patch_task_runs_dnf_in_a_unit_and_reports_a_new_kernel` | 시험 |
| 확인 실패가 앞선 공지를 지우지 않는다 | `crates/orbivisor-api/src/os_patches.rs::check` `crates/orbivisor-api/src/os_patches.rs::refresh` `crates/orbivisor-api/src/os_patches.rs::shown` `crates/orbivisor-types/src/os_patch.rs::followed_by` `crates/orbivisor-types/src/os_patch.rs::of` `crates/orbivisor-types/src/os_patch_cmd.rs::shown_error` `crates/orbivisor-api/src/tasks.rs::perform` | `crates/orbivisor-api/tests/os_patches.rs::an_unreachable_repository_keeps_the_last_advisories` `crates/orbivisor-api/tests/os_patches.rs::what_cannot_be_known_is_never_shown_as_up_to_date` `crates/orbivisor-types/src/os_patch_cmd.rs::errors_hide_accounts_and_control_characters` `crates/orbivisor-api/src/os_patches.rs::a_closed_network_is_told_apart_from_other_failures` | 시험 |
| 롤링 업그레이드는 선택한 범위의 패치만 노드에 맡긴다 | `crates/orbivisor-api/src/cluster_upgrades/mod.rs::os_checks` `crates/orbivisor-api/src/cluster_upgrades/mod.rs::build_plan` `crates/orbivisor-api/src/cluster_upgrades/manager.rs::package_op` `crates/orbivisor-types/src/os_patch.rs::packages` `crates/orbivisor-types/src/os_patch.rs::OsPatchScope` | `crates/orbivisor-api/src/cluster_upgrades/manager.rs::the_os_step_makes_a_patch_task_with_its_scope` `crates/orbivisor-api/tests/os_patches.rs::the_check_task_records_the_advisories` `crates/orbivisor-api/tests/os_patches.rs::a_chosen_patch_file_replaces_the_repositories` | 시험 |
| dnf 설치는 서명 검사를 켜고 제품 패키지를 제외한다 | `crates/orbivisor-api/src/os_patches.rs::install_script` `crates/orbivisor-api/src/os_patches.rs::dnf_script` `crates/orbivisor-types/src/os_patch_cmd.rs::dnf_upgrade_args` `crates/orbivisor-types/src/os_patch_cmd.rs::DNF_VERIFY` | `crates/orbivisor-api/src/os_patches.rs::the_dnf_command_always_checks_signatures_and_leaves_orbivisor_alone` `crates/orbivisor-api/tests/os_patches.rs::the_patch_task_runs_dnf_in_a_unit_and_reports_a_new_kernel` | 시험 |
| apt 설치에는 선별한 이름만 넘긴다 | `crates/orbivisor-api/src/os_patches.rs::install_script` `crates/orbivisor-api/src/os_patches.rs::apt_script` `crates/orbivisor-api/src/updates.rs::parse_simulate` `crates/orbivisor-types/src/os_patch.rs::parse_apt` `crates/orbivisor-types/src/os_patch_cmd.rs::apt_upgrade_args` | `crates/orbivisor-api/src/os_patches.rs::apt_names_cannot_become_options_or_shell` `crates/orbivisor-types/src/os_patch_cmd.rs::apt_updates_know_the_security_archive` | 시험 |
| 설치 중 데몬을 다시 켜면 기존 유닛을 확인한다 | `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/tasks.rs::perform` `crates/orbivisor-api/src/os_patches.rs::install` `crates/orbivisor-api/src/updates.rs::run_bundle` `crates/orbivisor-api/src/updates.rs::run_unit` `crates/orbivisor-api/src/updates.rs::other_upgrade` `crates/orbivisor-api/src/updates.rs::stops_node` `crates/orbivisor-api/src/updates.rs::start_unit` | — | 코드 |
| 설치가 끝나면 재부팅 판단을 기록한다 | `crates/orbivisor-api/src/os_patches.rs::install` `crates/orbivisor-api/src/os_patches.rs::refresh` `crates/orbivisor-api/src/tasks.rs::perform` `crates/orbivisor-types/src/os_patch.rs::urgent` | `crates/orbivisor-api/tests/os_patches.rs::the_patch_task_runs_dnf_in_a_unit_and_reports_a_new_kernel` | 시험 |
| CLI는 노드와 게스트의 미확인 상태도 요약한다 | `crates/orbivisorctl/src/patch.rs::PatchCmd` `crates/orbivisorctl/src/patch.rs::state` `crates/orbivisorctl/src/patch.rs::status` `crates/orbivisorctl/src/patch.rs::unknown` `crates/orbivisorctl/src/patch.rs::rows_of` `crates/orbivisorctl/src/patch.rs::detail` `crates/orbivisorctl/src/patch.rs::problems` | `crates/orbivisorctl/src/patch.rs::status_counts_what_needs_patches_and_says_what_to_do` `crates/orbivisorctl/src/patch.rs::what_was_not_checked_is_counted_as_unknown` `crates/orbivisorctl/src/patch.rs::the_lists_show_the_reason_and_the_advisories` | 시험 |
| CLI 수동 확인은 한 대상만 기다린다 | `crates/orbivisorctl/src/patch.rs::CheckArgs` `crates/orbivisorctl/src/patch.rs::patch` | `crates/orbivisorctl/src/patch.rs::check_source_and_script` | 시험 |
| 보안 패치 화면은 볼 수 있는 대상과 작업을 가른다 | `web/src/patches/PatchesPage.tsx::PatchesPage` `web/src/patches/model.ts::hosts` `web/src/patches/model.ts::guests` `web/src/layout/nav.ts::pageVisible` `web/src/layout/AppLayout.tsx` | `web/src/patches/patches.test.tsx` `web/src/layout/nav.test.ts` | 시험 |
| 웹은 확인 실패와 공지 정보 누락을 구별한다 | `web/src/patches/model.ts::reportState` `web/src/patches/model.ts::nextStep` `web/src/patches/PatchesPage.tsx::worst` `web/src/patches/PatchesPage.tsx::NextStep` `web/src/patches/PatchesPage.tsx::CheckedCell` `web/src/patches/parts.tsx::AdvisoriesSheet` `web/src/patches/parts.tsx::AdvisoryRow` | `web/src/patches/patches.test.tsx` | 시험 |
| 웹은 노드 패치의 중단 영향과 예약 시각을 확인한다 | `web/src/patches/NodePatchDialog.tsx::NodePatchDialog` `web/src/patches/model.ts::impact` | `web/src/patches/patches.test.tsx` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — 보안 패치 메뉴와 직접 주소의 관리자 조건을 반영했다. 화면 진입과 노드 점검 작업의 권한을 별도로 대조했다.

- **계보** — `docs/superpowers/specs/2026-12-30-plan199-os-patching-design.md` 3-3·3-5·4·5절과 `docs/guide/patching.md`의 확인·노드 패치 절을 대조했다.
- **문서와 코드의 차이**
  - 설계 4절은 노드 보고의 공지 300건과 패키지 500개를 적었다. `crates/orbivisor-types/src/os_patch.rs::found`와 `crates/orbivisor-types/src/os_patch.rs::parse_dnf`는 보고 100건, dnf 공지당 패키지와 CVE 각각 12개를 둔다.
  - 안내서 노드 패치 절은 Debian·Ubuntu의 재부팅 표시 파일을 설명한다. `crates/orbivisor-api/src/os_patches.rs::reboot_required`는 다음 커널 링크도 비교한다.
  - 안내서 폐쇄망 절은 공지 없는 미러를 공지 정보 없음으로 표시한다고 적었다. `crates/orbivisor-types/src/os_patch_cmd.rs::dnf_without_advisories`는 보안 목록과 전체 업데이트가 모두 비면 추가 공지 조회를 생략한다.
- **시험이 없는 시나리오**
  - 권한·확인에서 위트니스, 혼합 버전, 오프라인, 중복 Task 선택과 목록 순서, 보고 오류의 첫 시각·원본, 명령 오류의 1,000자 한도다.
  - 공지와 설치에서 같은 심각도의 id 순서, 전체 후보에만 있는 재부팅 예상, apt 노드의 명령 실행과 링크 순서, 설치 후 보고 조회·기록 실패다.
  - CLI의 노드 확인 전송과 대기 시간, 웹의 일부 권한·대표 수·예약 중 확인·90일 경계·계획 재조회다.
- **다루지 않는 것** — 예약 시작과 재점검·노드 비우기·재부팅·복귀는 `cluster-upgrade`, 게스트 실행은 `guest-patches`, 원본 설정·ISO 준비는 `patch-files`, 경보 `os_security_updates`는 `alert-rules`, 공통 Task 실행은 `tasks`가 맡는다.
- **남은 의문** — 실노드의 일시 유닛 복구와 커널 교체는 재현하지 않았다. 시험 근거는 시험 본문의 단언을 뜻한다.
