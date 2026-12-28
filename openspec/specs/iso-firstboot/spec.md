# iso-firstboot

> 기준 main `79184548` (2026-12-27) · 도메인 lifecycle · 계보 계획 155, 171 · 안내서 `docs/guide/getting-started.md#설치하면서-클러스터-만들기합류`

## Purpose

설치 ISO에서 클러스터를 만들거나 기존 클러스터에 합류할지 고른다. 설치기는 합류 URL을 화면에서만 받아 대상 노드로 옮긴다. 첫 부팅에 노드는 설치 때의 주소를 확인하고 선택한 작업을 한 번 처리한 뒤 로그인 화면에 결과를 알린다.

## Requirements

### Requirement: 응답 파일 설치와 시험 전용 설치를 구분한다

ISO 빌더는 `--answer-file`을 받으면 응답 파일 끝에 `orbivisor.cfg`를 포함시키고 시험 전용 초기화 유닛을 제외해야 한다(SHALL).

#### Scenario: 응답 파일로 부팅

- **WHEN** 운영자 응답 파일로 ISO를 만든다
- **THEN** BIOS와 UEFI 메뉴가 `priority=critical`로 `preseed/answer.cfg`를 읽게 한다
- **AND** 마지막 줄은 `d-i preseed/include string orbivisor.cfg`이고 `orbivisor-ci-init.service`는 없다

#### Scenario: 두 방식 혼용

- **WHEN** `--unattended`와 `--answer-file`을 함께 준다
- **THEN** 인자 검사에서 종료 코드 `2`로 거절한다

### Requirement: 응답 파일에 합류 URL을 허용하지 않는다

ISO 빌더는 응답 파일의 클러스터 선택을 `none`, `init`, `join`으로 제한하고 `orbivisor/join-url`이 있으면 생성을 거절해야 한다(SHALL).

#### Scenario: 합류 선택만 기록

- **WHEN** 다른 필수 항목이 유효한 응답 파일에 `orbivisor/cluster`를 `join`으로 적는다
- **THEN** URL 없이 검사를 통과한다

#### Scenario: 설치 질문 우회 금지

- **WHEN** `orbivisor/join-url` 또는 `preseed/early_command`를 응답 파일에 넣는다
- **THEN** 검사가 종료 코드 `1`로 실패한다

#### Scenario: 선택 값 오류

- **WHEN** `orbivisor/cluster`가 `yes`이거나 `orbivisor/sdn`이 `no`다
- **THEN** 검사가 종료 코드 `1`로 실패한다

### Requirement: 처음 질문에서 작업을 미룰 수 있다

설치기는 `preseed/early_command`에서 작업을 묻고 기본값 `none`을 고르거나 처음 질문에서 뒤로 가면 첫 부팅 작업을 예약하지 않아야 한다(SHALL).

#### Scenario: 설치만 진행

- **WHEN** `Set up later`를 선택한다
- **THEN** `/var/lib/orbivisor-setup/action`을 만들지 않고 설치가 계속된다
- **AND** 설치 대상에도 `/var/lib/orbivisor-firstboot`가 없다

#### Scenario: 합류 선택 취소

- **WHEN** 합류 URL 질문에서 뒤로 가고 새 클러스터와 이름 `prod`를 선택한다
- **THEN** 작업은 `join` 대신 `init`으로 저장된다

### Requirement: 새 클러스터 이름은 설치 전에 검증한다

설치기와 ISO 빌더는 `init`에 영문 소문자와 숫자 및 내부 붙임표로 이뤄진 1~63자 이름을 요구해야 한다(SHALL).

#### Scenario: 대화식 설치

- **WHEN** 이름 `Bad`를 넣고 다시 묻는 화면에서 `prod`를 넣는다
- **THEN** `name`은 `prod`이고 `sdn`은 기본값 `true`다

#### Scenario: 응답 파일 검사

- **WHEN** `init`에 이름을 생략하거나 `-a`, `a-`, 영문 64자를 넣는다
- **THEN** ISO 빌더가 종료 코드 `1`로 끝난다

#### Scenario: 미리 정한 값

- **WHEN** 응답 파일에서 `init`, 이름 `prod`, `orbivisor/sdn=false`를 지정한다
- **THEN** 설치기가 추가 입력 없이 `prod`와 `false`를 저장한다

### Requirement: 합류 URL은 입력 직후 debconf에서 지운다

설치기는 `join`일 때 미리 설정한 URL을 비우고 `critical` 우선순위의 비밀번호 칸으로 다시 받아 앞뒤 공백을 제거한 뒤 debconf 값을 지워야 한다(SHALL).

#### Scenario: 응답 파일로 합류 선택

- **WHEN** 미리 설정한 URL이 있는 상태에서 URL 질문을 빈칸으로 넘긴다
- **THEN** `action`을 저장하지 않고 debconf의 `orbivisor/join-url`도 비어 있다

#### Scenario: 직접 입력

- **WHEN** 앞뒤에 공백이 있는 올바른 URL을 입력한다
- **THEN** 설치 환경의 `0700` 디렉터리에 공백을 제거한 `join-url` 파일을 `0600`으로 쓴다

### Requirement: 합류 URL의 두 토큰 형식을 받는다

설치기는 한 줄의 `opl-join://` 주소에 숫자 포트, `token`, `ca` 순서의 인자와 선택적인 `&v=2`가 있는지 검사하고 형식이 틀리면 다시 물어야 한다(SHALL).

#### Scenario: 주소와 토큰

- **WHEN** 호스트가 `[fd00::1]` 또는 `node1.example`, 포트가 `8006`이고 CA 지문이 `sha256:` 뒤 소문자 16진수 64자리다
- **THEN** `oplj_`로 시작하는 기존 토큰이나 `oplk_`로 시작하고 URL 끝에 `&v=2`가 붙은 서명 토큰을 받는다

#### Scenario: 잘못된 값

- **WHEN** URL이 두 줄이거나 `&v=3`으로 끝난다
- **THEN** 형식 검사가 실패한다

#### Scenario: 다시 입력

- **WHEN** `nope` 다음에 유효한 합류 URL을 입력한다
- **THEN** 두 번째 URL만 저장하고 `action`에 `join`을 쓴다

### Requirement: 관리 브리지에 설치 때의 MAC 주소를 유지한다

설치기는 기본 경로 인터페이스의 MAC 주소를 읽을 수 있으면 `vmbr0`의 `hwaddress`로 설정해야 한다(SHALL).

#### Scenario: DHCP 예약 유지

- **WHEN** `ens3`의 주소가 `52:54:00:99:00:11`이고 IPv4 방식이 DHCP다
- **THEN** 설치 환경과 대상 양쪽의 `iface vmbr0 inet dhcp`에 `hwaddress 52:54:00:99:00:11`이 들어간다

#### Scenario: MAC 주소를 읽지 못함

- **WHEN** `ens3`의 `/sys/class/net/ens3/address`가 없다
- **THEN** `hwaddress` 없이 브리지를 만든다

### Requirement: 설치가 끝날 때 선택한 작업을 대상 노드로 옮긴다

설치기는 `action`이 있으면 답을 대상의 `/var/lib/orbivisor-firstboot`로 옮기고 실행 파일을 복사한 뒤 첫 부팅 유닛을 켜야 한다(SHALL).

#### Scenario: 합류 예약

- **WHEN** `preseed/late_command`의 `firstboot` 단계가 `join` 답을 발견한다
- **THEN** 대상 디렉터리는 `0700`, `join-url`은 `0600`이고 설치 환경의 답 디렉터리는 사라진다
- **AND** `run.sh`가 설치되고 `orbivisor-firstboot.service`가 활성화되며 설치 로그에는 토큰을 쓰지 않는다

### Requirement: 첫 부팅 유닛은 데몬 시작 뒤 작업을 시도한다

첫 부팅 유닛은 `action` 파일이 있을 때 `orbivisord.service` 시작 순서 뒤에 `oneshot`으로 실행해야 한다(SHALL).

#### Scenario: 데몬이 시작되지 않음

- **WHEN** `orbivisord.service` 시작에 실패한다
- **THEN** `Wants`와 `After`로 연결된 첫 부팅 유닛은 직접 제어 소켓을 기다린다
- **AND** `/run/orbivisor/orbivisord.sock`이 2초씩 60회 기다려도 없으면 CLI를 부르지 않고 실패한다

#### Scenario: 실행 시간 제한

- **WHEN** `/bin/sh /var/lib/orbivisor-firstboot/run.sh`가 끝나지 않는다
- **THEN** 유닛의 시작 제한 시간은 `20min`이다

### Requirement: 설치 때 기록한 주소를 확인한다

첫 부팅 스크립트는 제어 소켓이 생긴 뒤 설정의 `address`가 로컬 주소 목록에 있어야만 클러스터 명령을 실행해야 한다(SHALL).

#### Scenario: DHCP 주소 변경

- **WHEN** 설정은 `192.168.10.99`인데 `ip -o addr show`에는 `192.168.10.21/24`만 남는다
- **THEN** 기본 2초 간격으로 15회 기다린 뒤 CLI 호출 없이 종료 코드 `1`로 끝난다

#### Scenario: 접두 길이 제외

- **WHEN** 설정이 `192.168.10.21`이고 인터페이스에 `192.168.10.21/24`가 있다
- **THEN** 주소 검사를 통과한다

### Requirement: 새 클러스터의 초기화 출력은 root 전용 파일에 둔다

첫 부팅 스크립트는 저장한 이름으로 `orbivisorctl cluster init`을 실행하고 성공한 명령의 표준 출력을 `/root/orbivisor-cluster-init.txt`에만 남겨야 한다(SHALL).

#### Scenario: 기본 설정으로 생성

- **WHEN** `name=prod`, `sdn=true`로 첫 부팅한다
- **THEN** `cluster init --name prod`가 기본으로 CA 키를 잠그고 관리자 비밀번호, CA 지문, 복구 코드를 파일에 쓴다
- **AND** root로 처음 만들면 `umask 077`로 권한이 `0600`이 된다. 기존 파일을 덮어쓸 때 소유자와 권한을 다시 설정하지 않는다
- **AND** 로그인 화면은 파일 경로와 보관 후 삭제할 것을 안내한다

#### Scenario: SDN 제외

- **WHEN** 저장한 `sdn`이 `false`다
- **THEN** 명령에 `--no-sdn`을 추가한다

#### Scenario: 초기화 거절

- **WHEN** `cluster init`이 실패한다
- **THEN** 출력 파일을 지우고 재시도하지 않는다

### Requirement: 상대에 닿지 못할 때만 합류를 재시도한다

첫 부팅 스크립트는 `orbivisorctl cluster join`의 마지막 오류 줄에 `cannot reach `가 있을 때만 기본 30초 간격으로 첫 시도를 포함해 최대 10번 호출해야 한다(SHALL).

#### Scenario: 일시적인 연결 실패

- **WHEN** 상대에 연속 3번 닿지 못한 뒤 네 번째 시도에서 합류한다
- **THEN** 총 4번 호출하고 종료 코드 `0`으로 끝난다

#### Scenario: 계속된 연결 실패

- **WHEN** 같은 연결 실패가 10번 이어진다
- **THEN** 11번째 호출 없이 종료 코드 `1`로 끝난다

#### Scenario: 서명한 합류 URL

- **WHEN** 첫 노드에서 복구 코드로 발급한 URL을 둘째 노드 설치 화면에 넣고 첫 부팅한다
- **THEN** 합류에 성공하면 두 노드가 `online`이고 둘째 노드에는 초기화 출력 파일이 없다

#### Scenario: 즉시 거절

- **WHEN** 마지막 오류가 `invalid join URL`이다
- **THEN** 한 번만 호출하고 실패한다

### Requirement: 작업을 마치면 실패해도 예약을 지운다

첫 부팅 스크립트는 작업의 성공 여부가 정해지면 유닛을 끄고 답 디렉터리와 유닛 파일을 제거해야 한다(SHALL).

#### Scenario: 합류 성공

- **WHEN** `join`이 성공한다
- **THEN** `/var/lib/orbivisor-firstboot`와 `/etc/systemd/system/orbivisor-firstboot.service`가 남지 않는다

#### Scenario: 실패 후 재부팅

- **WHEN** 주소가 다르거나 합류가 거절된다
- **THEN** `join-url`을 포함한 답과 유닛이 지워져 다음 부팅에 다시 시도하지 않는다

### Requirement: 실패 안내에 합류 토큰을 노출하지 않는다

첫 부팅 스크립트는 실패하면 오류의 토큰 본문을 가리고 로그인 화면의 기존 수동 설정 안내 앞에 실패 표시와 저널 조회 명령을 붙여야 한다(SHALL).

#### Scenario: 두 토큰 형식 가림

- **WHEN** 마지막 오류 줄에 `oplj_` 또는 `oplk_`로 시작하는 토큰이 있다
- **THEN** 표준 오류에는 접두사 뒤를 `***`로 바꾼 마지막 줄만 사유로 쓴다

#### Scenario: 수동 설정 안내 유지

- **WHEN** 초기화가 `port in use`로 실패한다
- **THEN** `/etc/issue.d/orbivisor.issue`에 `FAILED`, `journalctl -u orbivisor-firstboot`와 기존 `cluster init --name` 안내가 함께 남는다

### Requirement: 응답 파일은 설치 대상과 root 암호 해시를 명시한다

ISO 빌드는 응답 파일에서 설치 디스크·부트 로더 대상과 root 암호 해시를 확인하고 기본 설치 설정을 덮어쓰거나 외부 명령을 실행하는 항목을 거절해야 한다(SHALL).

#### Scenario: 설치 대상 누락

- **WHEN** `partman-auto/disk`와 `grub-installer/bootdev` 중 하나의 마지막 값이 `/dev/`로 시작하지 않거나 그 뒤가 비어 있다
- **THEN** 빌드를 거부한다

#### Scenario: 암호나 견본 값 오류

- **WHEN** `passwd/root-password-crypted`의 마지막 값이 `$`, 숫자 또는 영문 소문자 한 자 이상, `$`, 공백 없는 한 자 이상으로 구성되지 않는다
- **THEN** 빌드를 거부한다
- **AND** 해시가 있어도 평문 root·사용자 암호나 `CHANGE.ME` 견본 값이 남으면 거부한다

#### Scenario: 기본 설정 충돌

- **WHEN** `orbivisor.cfg`에 있는 키, `preseed/include`·`include_command`·`run`·`late_command` 중 하나 또는 줄 끝 역슬래시가 있다
- **THEN** 빌드를 거부한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 응답 파일 설치와 시험 전용 설치를 구분한다 | `packaging/iso/build-iso.sh::main` `packaging/iso/build-iso.sh::parse_args` `packaging/iso/build-iso.sh::write_answer` | `packaging/tests/iso-test.sh::run_answer` `packaging/tests/iso-test.sh::args_exit` | 시험 |
| 응답 파일에 합류 URL을 허용하지 않는다 | `packaging/iso/build-iso.sh::check_answer_file` | `packaging/tests/iso-test.sh::answer_exit` `packaging/tests/iso-test.sh::cluster_exit` | 시험 |
| 처음 질문에서 작업을 미룰 수 있다 | `packaging/iso/preseed/orbivisor.cfg` `packaging/iso/preseed/orbivisor.templates` `packaging/iso/preseed/orbivisor-ask.sh::main` `packaging/iso/preseed/orbivisor-setup.sh::enable_firstboot` | `packaging/tests/setup-test.sh::ask_main` `packaging/tests/setup-test.sh` | 시험 |
| 새 클러스터 이름은 설치 전에 검증한다 | `packaging/iso/preseed/orbivisor-ask.sh::valid_cluster_name` `packaging/iso/preseed/orbivisor-ask.sh::ask_name` `packaging/iso/preseed/orbivisor-ask.sh::main` `packaging/iso/build-iso.sh::check_answer_file` | `packaging/tests/setup-test.sh::ask_main` `packaging/tests/iso-test.sh::cluster_exit` | 시험 |
| 합류 URL은 입력 직후 debconf에서 지운다 | `packaging/iso/preseed/orbivisor.templates` `packaging/iso/preseed/orbivisor-ask.sh::ask_join_url` `packaging/iso/preseed/orbivisor-ask.sh::save` | `packaging/tests/setup-test.sh::ask_main` `packaging/tests/setup-test.sh` | 시험 (실기 미확인) |
| 합류 URL의 두 토큰 형식을 받는다 | `packaging/iso/preseed/orbivisor-ask.sh::valid_join_url` `packaging/iso/preseed/orbivisor-ask.sh::ask_join_url` | `packaging/tests/setup-test.sh::ask_lib` `packaging/tests/setup-test.sh::ask_main` | 시험 |
| 관리 브리지에 설치 때의 MAC 주소를 유지한다 | `packaging/iso/preseed/orbivisor-setup.sh::setup_network` `packaging/iso/preseed/orbivisor-setup.sh::convert_interfaces` | `packaging/tests/setup-test.sh::check_network` | 시험 (실기 미확인) |
| 설치가 끝날 때 선택한 작업을 대상 노드로 옮긴다 | `packaging/iso/preseed/orbivisor.cfg` `packaging/iso/preseed/orbivisor-setup.sh::enable_firstboot` | `packaging/tests/setup-test.sh` `packaging/tests/iso-cluster-e2e.sh::check_clean` | 시험 (실기 미확인) |
| 첫 부팅 유닛은 데몬 시작 뒤 작업을 시도한다 | `packaging/iso/preseed/orbivisor-firstboot.service` `packaging/iso/preseed/orbivisor-firstboot.sh::wait_ready` | — | 코드 (실기 미확인) |
| 설치 때 기록한 주소를 확인한다 | `packaging/iso/preseed/orbivisor-setup.sh::write_config` `packaging/iso/preseed/orbivisor-firstboot.sh::check_address` | `packaging/tests/setup-test.sh::firstboot` | 시험 (실기 미확인) |
| 새 클러스터의 초기화 출력은 root 전용 파일에 둔다 | `packaging/iso/preseed/orbivisor-firstboot.sh::create` `packaging/iso/preseed/orbivisor-firstboot.sh::write_result` `crates/orbivisorctl/src/cli.rs::cluster_local` | `packaging/tests/setup-test.sh::firstboot` `packaging/tests/iso-cluster-e2e.sh` `crates/orbivisorctl/src/cli.rs::cluster_init_and_status_sdn_lines` | 시험 (실기 미확인) |
| 상대에 닿지 못할 때만 합류를 재시도한다 | `packaging/iso/preseed/orbivisor-firstboot.sh::join` `packaging/iso/preseed/orbivisor-firstboot.sh::last_error` | `packaging/tests/setup-test.sh::firstboot` `packaging/tests/iso-cluster-e2e.sh::online` `packaging/tests/iso-cluster-e2e.sh` | 시험 (실기 미확인) |
| 작업을 마치면 실패해도 예약을 지운다 | `packaging/iso/preseed/orbivisor-firstboot.sh` | `packaging/tests/setup-test.sh::firstboot` `packaging/tests/iso-cluster-e2e.sh::check_clean` | 시험 (실기 미확인) |
| 실패 안내에 합류 토큰을 노출하지 않는다 | `packaging/iso/preseed/orbivisor-firstboot.sh::last_error` `packaging/iso/preseed/orbivisor-firstboot.sh::write_result` | `packaging/tests/setup-test.sh::firstboot` `packaging/tests/setup-test.sh` | 시험 (실기 미확인) |
| 응답 파일은 설치 대상과 root 암호 해시를 명시한다 | `packaging/iso/build-iso.sh::check_answer_file` `packaging/iso/build-iso.sh::answer_value` | `packaging/tests/iso-test.sh::answer_exit` | 시험 |

## 확인 메모

- **계보**: `docs/superpowers/plans/2026-12-24-plan155-iso-cluster.md`의 설치 질문·첫 부팅과 `docs/superpowers/plans/2026-12-26-plan171-ca-key.md`의 서명 토큰·복구 코드 출력을 대조했다. `U-158` 계획 155의 두 노드 응답 파일 설치는 TCG 통과 기록만 있고 KVM과 실서버는 미실행으로 명시됐다. 해당 설치·부팅 흐름에 실기 미확인을 표시했다.
- **문서와 코드의 차이**: `D-1341` `docs/guide/getting-started.md`의 설치 한계에는 설치 후 수동 명령과 `--unattended` 전용 설치 CI가 남아 있다. 현재 설치기는 작업을 예약하고 `.github/workflows/iso.yml`의 `cluster-e2e`는 응답 파일로 두 노드를 설치한다. `orbivisor.templates`의 오류 예시는 기존 토큰만 보여 주지만 검사기는 서명 토큰도 받는다.
- **시험이 없는 시나리오**: 질문의 우선순위와 가림 표시, 실제 대기 간격, 성공 안내의 삭제 문구, 오류의 정확한 대체 문자와 저널 명령은 코드로 확인했다. `setup-test.sh`의 모의 시험은 대기 시간을 0으로 바꾼다. 셸 시험에서 함수 바깥에 있는 단언은 파일 경로로 표시했다.
- **다루지 않는 것**: 합류 승인과 토큰 소비는 `cluster-membership`, CA 서명과 복구 코드는 `cluster-ca`, SDN 구성은 `sdn-setup`에서 다룬다. 시험 전용 `--unattended`의 직렬 콘솔 출력은 이 초기화 흐름 밖이다.
- **남은 의문**: 계획 155에 명시된 대로 합류 명령이 실행되는 동안 URL은 프로세스 인자에 있다. 강제 종료나 전원 중단 뒤의 정리와 재실행 여부는 확인하지 않았다.
