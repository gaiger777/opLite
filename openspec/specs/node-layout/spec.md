# node-layout

> 기준 main `6f633c4b` (2026-12-24) · 도메인 cluster · 계보 계획 74 · 안내서 `docs/guide/getting-started.md#이름-바꾸기-2-계획-74`

## Purpose

노드가 켜질 때 옛 이름(`opl`)의 디렉터리·설정을 새 이름(`orbivisor`)으로 옮기거나 잇고, 옛 이름으로 적은 경로·소켓·환경 변수도 계속 통하게 한다. 옛
판에서 올리는 운영자가 데이터를 손으로 옮기지 않게 하고, 옮기지도 잇지도 못한 노드가 빈 데이터 디렉터리로 켜지는 것과 두 데몬이 데이터 디렉터리 하나를
함께 쓰는 것을 막는다. 배치가 맞은 노드는 그것을 클러스터에 알리고, 다른 노드도 여는 경로는 모든 노드가 알린 뒤에만 새 이름으로 쓴다.

## Requirements

### Requirement: 옛 디렉터리를 끊김 없이 새 이름으로 옮긴다

노드는 root이고 `--config`가 없거나 기본 두 경로(`/etc/orbivisor/orbivisord.toml`, `/etc/opl/opld.toml`)일 때, 설정을 읽기 전에 옛 디렉터리(`/etc/opl`,
`/var/lib/opl`, `/run/opl`, `/var/log/opl`)를 새 이름(`orbivisor`)과 원자적으로 맞바꾸고 옛 이름을 새 이름으로의 링크로 남겨야 한다(SHALL).

#### Scenario: 옛 이름만 있는 노드

- **GIVEN** `/var/lib/opl`과 `/etc/opl/opld.toml`이 있고 새 이름은 없다
- **WHEN** 새 orbivisord를 켠다
- **THEN** `/var/lib/orbivisor`가 진짜 디렉터리이고 `/var/lib/opl`은 `orbivisor`로의 링크다
- **AND** 설정은 `/etc/orbivisor/orbivisord.toml`이 진짜 파일이고 `opld.toml`이 링크이며, 미리 열어 둔 파일은 그대로 쓸 수 있다

#### Scenario: 새로 설치한 노드

- **GIVEN** 새 이름의 디렉터리만 있다
- **WHEN** 켠다
- **THEN** 옛 이름의 링크를 만든다

#### Scenario: 데몬이 만든 디렉터리

- **GIVEN** 부팅 뒤 `/run`이 비어 있어 처음 맞출 때 `/run/orbivisor`가 없다
- **WHEN** 데몬이 시작하면서 `/run/orbivisor`를 만든다
- **THEN** 한 번 더 맞춰 `/run/opl`을 `orbivisor`로의 링크로 둔다

#### Scenario: 지난번에 도중에 멈췄다

- **GIVEN** 새 이름이 자기 자신을 가리키는 링크로 남아 있다
- **WHEN** 다시 켠다
- **THEN** 그 링크를 지우고 옮기기를 처음부터 다시 한다

### Requirement: 맞바꾸지 못하면 새 이름을 옛 디렉터리로 잇는다

노드는 옛 디렉터리를 맞바꾸지 못하거나 그것이 다른 곳으로의 링크이면 새 이름을 옛 이름으로의 링크로 만들고 까닭을 경고해야 한다(SHALL).

#### Scenario: 옛 디렉터리가 마운트 지점이다

- **GIVEN** `/var/lib/opl`이 마운트 지점이라 맞바꾸기가 실패한다
- **WHEN** 켠다
- **THEN** `/var/lib/orbivisor`는 `opl`로의 링크이고 데이터는 옛 자리에 그대로다
- **AND** 경고에 마운트를 새 이름으로 옮기는 절차가 있다

### Requirement: 데이터 디렉터리를 잇지 못하면 켜지 않는다

노드는 `/var/lib/opl`이 있고 `/var/lib/orbivisor` 디렉터리가 없는데 새 이름으로 옮기지도 링크하지도 못하면, 빈 데이터 디렉터리로 새 노드가 되지 않도록
시작하지 않아야 한다(SHALL).

#### Scenario: 읽기 전용이라 링크도 만들지 못한다

- **WHEN** 맞바꾸기와 링크 만들기가 모두 실패한다
- **THEN** `not starting, so that this node does not come up with an empty data directory`가 든 오류로 끝난다

#### Scenario: 다른 디렉터리만 실패했다

- **WHEN** `/var/log/opl`만 옮기지도 링크하지도 못한다
- **THEN** 경고하고 옛 자리를 쓰며 켜진다

### Requirement: 두 이름이 모두 진짜 디렉터리면 합치지 않는다

노드는 옛 이름과 새 이름이 모두 진짜 디렉터리이면 둘 다 그대로 두고 손으로 합치라고 경고하되, 옛 것이 비었고 마운트 지점이 아니면 지우고 링크로
바꿔야 한다(SHALL).

#### Scenario: 둘 다 내용이 있다

- **GIVEN** `/var/lib/opl`과 `/var/lib/orbivisor`가 모두 진짜 디렉터리이고 저마다 데이터가 있다
- **WHEN** 켠다
- **THEN** 두 디렉터리를 바꾸지 않고 `both … exist; left them as they are`를 경고한다
- **AND** 설정에 `data_dir`이 없으면 새 이름 쪽을 쓴다

#### Scenario: 옛 것이 비었다

- **GIVEN** `/var/lib/opl`이 비었고 `/var/lib/orbivisor`에 데이터가 있다
- **WHEN** 켠다
- **THEN** `/var/lib/opl`은 `orbivisor`로의 링크가 된다

### Requirement: 배치를 맞추지 않은 노드의 기본 경로는 옛 자리다

노드는 새 디렉터리가 없고 옛 디렉터리가 있거나 런타임 짝(`/run/opl`, `/run/orbivisor`)이 모두 진짜 디렉터리이면 설정에 적지 않은 기본 경로를 옛 이름
아래로 정하고, 설정에 적은 경로는 바꾸지 않아야 한다(SHALL).

#### Scenario: 기본이 아닌 설정 파일로 켠다

- **GIVEN** 옛 배치의 노드를 root가 `--config /etc/opl/node.toml`로 켠다
- **WHEN** 설정에 `data_dir`이 없다
- **THEN** 디렉터리를 옮기지 않고 `/var/lib/opl`을 쓰며, `--config … is not a default path`가 든 경고를 남긴다

#### Scenario: 되돌렸다가 다시 올린 노드

- **GIVEN** `/run/opl`과 `/run/orbivisor`가 모두 진짜 디렉터리다
- **WHEN** 기본 런타임 경로를 정한다
- **THEN** 옛 데몬이 띄운 VM의 소켓이 있는 `/run/opl`을 쓴다

#### Scenario: 설정에 옛 경로를 적었다

- **GIVEN** 배치를 맞춘 노드의 설정에 `data_dir = "/var/lib/opl"`이 있다
- **WHEN** 켠다
- **THEN** 적은 경로를 그대로 쓰고(링크를 지나 `/var/lib/orbivisor`다), 설정이 옛 이름을 적었다고 시작 로그에 알린다

### Requirement: 데이터 디렉터리 하나는 데몬 하나만 쓴다

노드는 시작할 때 데이터 디렉터리의 `orbivisord.lock`과 옛 이름 `opld.lock`을 모두 배타적으로 잠그고, 하나라도 다른 프로세스가 쥐고 있으면 오류로 끝나야
한다(SHALL).

#### Scenario: 옛 판의 데몬이 아직 돈다

- **GIVEN** `opld.lock`만 잠그는 옛 판의 데몬이 같은 데이터 디렉터리로 돌고 있다
- **WHEN** orbivisord를 켠다
- **THEN** `opld.lock`의 경로와 `is locked; is another orbivisord running with this data directory?`가 든 오류로 끝난다

### Requirement: 설정 파일이 둘이면 늦게 고친 쪽을 읽는다

orbivisord는 `--config`가 없으면 `/etc/orbivisor/orbivisord.toml`을, 그것이 없으면 `/etc/opl/opld.toml`을, 둘이 서로 다른 진짜 파일이면 더 늦게 고친 쪽을
읽고, 데몬으로 켤 때는 옛 경로만 있거나 파일이 둘이면 경고해야 한다(SHALL).

#### Scenario: 도구가 옛 경로의 링크를 파일로 바꿨다

- **GIVEN** `sed -i`로 고친 `/etc/opl/opld.toml`이 링크가 아닌 파일이 되었고 새 경로의 파일보다 늦게 고쳐졌다
- **WHEN** orbivisord를 켠다
- **THEN** 옛 경로의 파일을 읽고, 어느 파일을 읽고 어느 파일을 무시하는지 경고한다

#### Scenario: 옛 설정만 있다

- **WHEN** 배치를 맞추지 않는 노드에 옛 경로의 파일만 있다
- **THEN** 그 파일을 읽고 새 경로로 옮기라고 경고한다

#### Scenario: 관리 명령

- **WHEN** `--config` 없이 `orbivisord recover-quorum`, `restore-state`, `lockdown`, `--release-vips`를 부른다
- **THEN** 같은 차례로 설정 파일을 고르되, 디렉터리 배치를 옮기지 않고 어느 파일을 읽는지 경고하지도 않는다

### Requirement: 배치가 맞은 노드만 새 배치를 알린다

노드는 `/etc`와 `/var/lib`의 짝마다 옛 이름이 없거나 두 이름이 같은 디렉터리로 풀릴 때만 기능 `orbivisor-layout`을 알려야 한다(SHALL).

#### Scenario: 맞춘 노드와 새로 설치한 노드

- **WHEN** 맞바꾼 노드, 새 이름을 옛 이름으로 이은 노드, 옛 이름이 없는 노드가 각각 등록한다
- **THEN** 셋 다 `features`에 `orbivisor-layout`이 있다

#### Scenario: 맞추지 못한 노드

- **WHEN** 옛 이름만 있거나 둘 다 진짜 디렉터리인 노드가 등록한다
- **THEN** `orbivisor-layout`이 없다

#### Scenario: 런타임 디렉터리만 어긋났다

- **WHEN** `/run/opl`만 진짜 디렉터리로 남아 있다
- **THEN** `orbivisor-layout`을 알린다

### Requirement: 관리 Ceph 설정의 경로는 모든 노드가 새 배치일 때까지 옛 이름으로 적는다

API는 `orbivisor-layout`을 알리지 않은 노드가 하나라도 있으면 클러스터 저장소에 적는 관리 Ceph 설정의 경로를 옛 이름으로 적어야 한다(SHALL).

#### Scenario: 새 배치를 알리지 않은 노드가 있다

- **GIVEN** 노드의 관리 설정은 `/etc/orbivisor/ceph/ceph.conf`다
- **WHEN** 한 노드가 `orbivisor-layout`을 알리지 않는 동안과 모두 알린 뒤에 적을 경로를 정한다
- **THEN** 앞에는 `/etc/opl/ceph/ceph.conf`, 뒤에는 `/etc/orbivisor/ceph/ceph.conf`다
- **AND** `/srv/ceph.conf`처럼 배치 밖의 경로는 늘 그대로다

### Requirement: 새 훅 디렉터리의 ACME 훅은 모든 노드가 새 배치일 때만 받는다

API는 `orbivisor-layout`을 알리지 않은 노드가 하나라도 있으면 훅 경로가 `/etc/orbivisor/acme-hooks/` 아래인 ACME DNS 공급자를 409 `cluster_upgrading`으로
거절해야 한다(SHALL).

#### Scenario: 새 이름과 옛 이름의 훅

- **GIVEN** `orbivisor-layout`을 알리지 않은 노드가 있고 `acme`는 모두 알린다
- **WHEN** 훅 경로가 `/etc/orbivisor/acme-hooks/dns.sh`인 공급자로 `POST /acme-dns`를 부른다
- **THEN** 409 `cluster_upgrading`이다
- **AND** `/etc/opl/acme-hooks/dns.sh`이면 이 까닭으로는 거절하지 않는다

### Requirement: 저장된 옛 이름의 경로를 새 이름과 같은 파일로 본다

API 노드는 Ceph 상태 보고에서 관리 설정을 쓰는 RBD 풀을 찾을 때와 주인 없는 업로드를 치울 때, 저장된 옛 이름의 경로와 새 이름의 경로를 같은 파일로 보아야
한다(SHALL).

#### Scenario: 옛 이름으로 적힌 관리 풀

- **GIVEN** RBD 풀의 `conf`가 `/etc/opl/ceph/ceph.conf`이고 이 노드의 관리 설정은 `/etc/orbivisor/ceph/ceph.conf`다
- **WHEN** 이 노드가 Ceph 상태를 보고한다
- **THEN** 그 풀을 관리 설정의 풀로 보고 Ceph 풀에 잇는다

#### Scenario: 옛 경로를 든 끝나지 않은 가져오기

- **GIVEN** 이름을 바꾸기 앞에 쌓인 볼륨 가져오기 Task의 원본이 `/var/lib/opl/uploads/` 아래의 파일이고, 업로드 디렉터리는 `/var/lib/orbivisor/uploads`다
- **WHEN** 노드가 Task 없는 업로드를 치운다
- **THEN** 그 파일은 지우지 않는다

### Requirement: 제어 소켓의 옛 이름을 링크로 둔다

노드는 제어 소켓을 기본 자리에 열 때마다 그 옆에 옛 이름 `opld.sock`을 `orbivisord.sock`으로의 링크로 두어야 한다(SHALL).

#### Scenario: 옛 데몬이 남긴 소켓이 있다

- **GIVEN** 설정에 `control_socket`이 없고, 소켓 디렉터리에 옛 데몬의 `opld.sock`이 남아 있다
- **WHEN** orbivisord를 켠다
- **THEN** `opld.sock`은 `orbivisord.sock`으로의 링크로 바뀐다

#### Scenario: 소켓 경로를 손으로 정했다

- **WHEN** 설정에 `control_socket`을 적고 켠다
- **THEN** 옛 이름의 링크를 만들지 않는다

### Requirement: CLI와 Terraform 공급자는 옛 이름의 환경 변수를 경고와 함께 받는다

CLI(`CONFIG`, `SERVER`, `SOCKET`, `ESXI_PASSWORD`, `VMWARE_PASSWORD`, `ACME_DNS_SECRET`, `ACME_EAB_HMAC`)와 Terraform 공급자(`SERVER`, `TOKEN`, `CA_PEM`,
`CA_FINGERPRINT`)는 환경 변수 `ORBIVISOR_<이름>`이 없고 옛 `OPL_<이름>`이 있으면 옛 이름의 값을 쓰고 경고해야 한다(SHALL).

#### Scenario: 옛 환경 변수만 있다

- **GIVEN** `OPL_SERVER`가 있고 `ORBIVISOR_SERVER`가 없다
- **WHEN** `orbivisorctl`을 부른다
- **THEN** 그 값을 쓰고 stderr에 `warning: environment variable OPL_SERVER is deprecated; use ORBIVISOR_SERVER`를 낸다

#### Scenario: 둘 다 있다

- **WHEN** `ORBIVISOR_SERVER`와 `OPL_SERVER`가 모두 있다
- **THEN** 새 이름의 값을 쓰고 경고하지 않는다

#### Scenario: 새 이름이 빈 값이다

- **WHEN** `ORBIVISOR_TOKEN`이 빈 값이고 `OPL_TOKEN`에 값이 있다
- **THEN** 빈 값을 쓰고 옛 이름은 보지 않는다

#### Scenario: Terraform 공급자

- **GIVEN** 공급자 설정에 `endpoint`가 없고 환경에 `OPL_SERVER`만 있다
- **WHEN** 공급자를 설정한다
- **THEN** 그 값을 쓰고 `environment variable OPL_SERVER is deprecated; use ORBIVISOR_SERVER`를 경고로 낸다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 옛 디렉터리를 끊김 없이 새 이름으로 옮긴다 | `crates/orbivisord/src/layout.rs::migrate` `crates/orbivisord/src/layout.rs::align` `crates/orbivisord/src/layout.rs::exchange` `crates/orbivisord/src/layout.rs::should_migrate` `crates/orbivisord/src/main.rs::run` | `crates/orbivisord/src/layout.rs::moves_the_old_layout_and_leaves_links` `crates/orbivisord/src/layout.rs::a_new_install_gets_old_name_links` `crates/orbivisord/src/layout.rs::removes_a_self_link_left_by_an_interrupted_run` `crates/orbivisord/src/layout.rs::migrates_only_as_root_with_a_default_config` | 시험 |
| 맞바꾸지 못하면 새 이름을 옛 디렉터리로 잇는다 | `crates/orbivisord/src/layout.rs::align` `crates/orbivisord/src/layout.rs::is_mount_point` | `crates/orbivisord/src/layout.rs::a_failed_swap_links_the_new_name_to_the_old_directory` `crates/orbivisord/src/layout.rs::an_old_directory_that_is_a_link_gets_a_new_name_link` `crates/orbivisord/src/layout.rs::the_mount_point_advice_moves_the_mount_and_says_why_fstab_alone_is_not_enough` | 시험 |
| 데이터 디렉터리를 잇지 못하면 켜지 않는다 | `crates/orbivisord/src/layout.rs::fatal` `crates/orbivisord/src/main.rs::main` | `crates/orbivisord/src/layout.rs::a_data_directory_that_cannot_be_moved_or_linked_stops_the_daemon` | 시험 |
| 두 이름이 모두 진짜 디렉터리면 합치지 않는다 | `crates/orbivisord/src/layout.rs::align` `crates/orbivisord/src/layout.rs::is_empty_dir` `crates/orbivisord/src/layout.rs::existing_in` | `crates/orbivisord/src/layout.rs::leaves_two_real_directories_alone` `crates/orbivisord/src/layout.rs::runtime_paths_stay_in_the_old_directory_when_both_are_real` `crates/orbivisord/src/layout.rs::an_empty_old_directory_next_to_a_real_new_one_becomes_a_link` | 시험 |
| 배치를 맞추지 않은 노드의 기본 경로는 옛 자리다 | `crates/orbivisord/src/layout.rs::existing` `crates/orbivisord/src/layout.rs::existing_in` `crates/orbivisord/src/layout.rs::not_migrated_warning` `crates/orbivisord/src/layout.rs::legacy_paths_in` | `crates/orbivisord/src/layout.rs::default_paths_fall_back_to_old_directories_only_when_the_new_one_is_missing` `crates/orbivisord/src/layout.rs::runtime_paths_stay_in_the_old_directory_when_both_are_real` `crates/orbivisord/src/layout.rs::warns_when_a_custom_config_keeps_the_old_layout` `crates/orbivisord/src/layout.rs::finds_old_paths_in_the_config` | 시험 |
| 데이터 디렉터리 하나는 데몬 하나만 쓴다 | `crates/orbivisord/src/main.rs::lock_data_dir` `crates/orbivisord/src/main.rs::lock_file` `crates/orbivisord/src/main.rs::run` | — | 코드 |
| 설정 파일이 둘이면 늦게 고친 쪽을 읽는다 | `crates/orbivisord/src/layout.rs::config_path` `crates/orbivisord/src/main.rs::main` | `crates/orbivisord/src/layout.rs::picks_the_config_file` | 시험 |
| 배치가 맞은 노드만 새 배치를 알린다 | `crates/orbivisord/src/layout.rs::aligned` `crates/orbivisord/src/bootstrap.rs::feature_list` | `crates/orbivisord/src/layout.rs::the_layout_feature_needs_both_names_in_one_place` `crates/orbivisord/src/bootstrap.rs::the_layout_feature_follows_the_node_layout` | 시험 |
| 관리 Ceph 설정의 경로는 모든 노드가 새 배치일 때까지 옛 이름으로 적는다 | `crates/orbivisor-types/src/layout.rs::stored` `crates/orbivisor-api/src/ceph.rs::stored_conf` | `crates/orbivisor-types/src/layout.rs::stores_old_names_until_every_node_has_the_new_layout` | 시험 |
| 새 훅 디렉터리의 ACME 훅은 모든 노드가 새 배치일 때만 받는다 | `crates/orbivisor-api/src/acme/api.rs::check_dns` | — | 코드 |
| 저장된 옛 이름의 경로를 새 이름과 같은 파일로 본다 | `crates/orbivisor-types/src/layout.rs::same_path` `crates/orbivisor-api/src/ceph.rs::local_report` `crates/orbivisor-api/src/tasks.rs::sweep_orphans` | — | 코드 |
| 제어 소켓의 옛 이름을 링크로 둔다 | `crates/orbivisord/src/layout.rs::link_legacy_socket` `crates/orbivisord/src/main.rs::run` | `crates/orbivisord/src/layout.rs::links_the_old_socket_name` | 시험 |
| CLI와 Terraform 공급자는 옛 이름의 환경 변수를 경고와 함께 받는다 | `crates/orbivisor-types/src/legacy.rs::env` `crates/orbivisor-types/src/legacy.rs::pick` `crates/orbivisor-types/src/legacy.rs::promotions` `crates/orbivisorctl/src/main.rs::main` `terraform/internal/provider/provider.go::legacyEnv` | `crates/orbivisor-types/src/legacy.rs::old_name_only_warns` `crates/orbivisor-types/src/legacy.rs::both_names_new_wins_without_warning` `crates/orbivisor-types/src/legacy.rs::promotions_cover_only_old_names_of_runtime_vars` `crates/orbivisor-types/src/legacy.rs::empty_value_is_kept` `terraform/internal/provider/provider_test.go::TestLegacyEnv` `terraform/internal/provider/provider_test.go::TestEnvOr` | 시험 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-26-naming-orbivisor-design.md` §3.4와 계획 74가 디렉터리 배치 맞추기, 옛 이름 받기, 기능
    `orbivisor-layout`을 더했다.
- **실기 확인**: 계획 74는 실험실 두 노드에서 배치 옮기기와 `orbivisor-layout` 알림을 확인했다고 적었다. 실험실에 `/var/log/opl`이 없어 그 짝은
  패키지·단위 시험이 맡았다고 했다. 같은 요구사항의 나머지 짝은 확인했으므로 `(실기 미확인)`을 붙이지 않았다.
- **문서와 코드의 차이**:
  - `docs/guide/getting-started.md` "옛 이름은 언제까지" — `OPL_TOKEN`, `OPL_CA_PEM`, `OPL_CA_FINGERPRINT`도 `orbivisorctl`이 받는 이름에 넣었다 —
    `orbivisorctl`은 이 셋을 새 이름으로도 읽지 않고 Terraform 공급자만 읽는다. 앵커 — `crates/orbivisor-types/src/legacy.rs::CLAP_ENV`,
    `terraform/internal/provider/provider.go::envOr`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 옛 디렉터리를 끊김 없이…: "데몬이 만든 디렉터리".
  - 맞바꾸지 못하면…: 진짜 마운트 지점(시험은 실패를 흉내 내고 안내 글을 따로 본다).
  - 데이터 디렉터리를 잇지 못하면…: 오류로 끝나는 것 자체(시험은 멈출지 정하는 함수까지 본다).
  - 배치를 맞추지 않은 노드의…: 설정에 적은 경로를 바꾸지 않는 것(시험은 옛 이름을 찾아내는 것까지 본다).
  - 설정 파일이 둘이면…: "관리 명령".
  - 제어 소켓의 옛 이름을 링크로 둔다: 켤 때 링크를 만드는 것(시험은 만드는 함수만 부른다), "소켓 경로를 손으로 정했다".
  - CLI와 Terraform 공급자는…: 경고가 stderr로 나가는 것(시험은 고른 값과 경고 글을 본다).
- **근거가 `코드`인 요구사항의 가까운 시험**: `crates/orbivisord/tests/release_vips.rs`는 `opld.lock`을 쥔 동안 `--release-vips`가 `is locked`를 적고
  아무것도 하지 않는 것을 본다. 데몬이 켜지지 않는 것을 보는 시험은 없다. `crates/orbivisor-types/src/layout.rs`의 시험은 경로를 견주는 함수만 본다.
- **다루지 않는 것**:
  - `orbivisor-layout`을 다른 기능과 함께 등록할 때 알리고 60초마다 되살리는 것, 모든 노드가 알릴 때만 받는 공통 기능 검사와 409 `cluster_upgrading`, 빌드
    판의 옛 이름 `OPL_VERSION`, 데이터 형식 번호 `data-format` — `version-compat`
  - 새 소켓이 없을 때 CLI가 옛 자리의 소켓을 여는 것 — `cluster-membership`
  - 설정 파일을 고른 뒤 관리 명령이 하는 일: `orbivisord recover-quorum` — `raft-voters`, `orbivisord restore-state` — `cluster-restore`, `orbivisord lockdown` —
    `lockdown`
  - 데이터 디렉터리 잠금이 잡혀 있을 때의 `orbivisord --release-vips` — `api-availability`
  - `GET /ceph`의 `managed_conf` — `ceph-setup`, RBD 풀에 적는 conf — `ceph-pools`, 저장된 옛 경로를 글자로 견주는 키 교체의 결함 의심(Q-100) —
    `ceph-keys`, ACME 훅의 나머지 — `acme-certificates`
  - OVN 유닛의 이름 바꾸기 — `sdn-setup`, 두 이름의 세션 쿠키와 CLI의 옛 로그인 파일 — `login-sessions`
- **남은 의문**(코드로만 확인, 재현하지 않음):
  - 결함 의심: 옛 데이터 디렉터리에 데이터가 있고 새 디렉터리가 비어 있으면 빈 쪽으로 켜진다. 지금 동작 — `/var/lib/opl`에 `node-id`가 있고
    `/var/lib/orbivisor`가 빈 진짜 디렉터리이면 경고만 하고, 설정에 `data_dir`이 없으면 빈 새 디렉터리에 새 노드 id를 만들어 클러스터에 속하지 않은 노드로 뜬다.
    의심하는 까닭 — 설계 §3.4와 멈추는 검사의 주석이 막으려는 결과("빈 새 디렉터리로 새 노드가 되지 않게")와 같고, 반대쪽(빈 옛 디렉터리)은 따로 다룬다. 다만 같은 절은
    둘 다 진짜면 손대지 않고 경고한다고만 정했고, 새 쪽이 빈 때를 따로 말하지 않는다. 앵커 — `crates/orbivisord/src/layout.rs::align`,
    `crates/orbivisord/src/layout.rs::fatal`, `crates/orbivisord/src/layout.rs::existing_in`, `crates/orbivisord/src/bootstrap.rs::node_id`.
