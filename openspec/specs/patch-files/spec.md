# patch-files

> 기준 main `439f0bb0` (2026-12-31) · 도메인 lifecycle · 계보 계획 199 · 안내서 `docs/guide/patching.md#os-보안-패치호스트와-게스트-계획-199-기능-os-patching`

## Purpose

관리자는 같은 OS의 노드와 게스트에 필요한 패키지 이름을 모아 폐쇄망용 ISO를 만들고 노드들이 함께 쓸 원본을 지정한다.
노드는 로컬 풀이나 다른 노드에서 파일을 얻고, 게스트에는 작업 중에만 디스크로 제공한다.

## Requirements

### Requirement: 관리자는 보고에 나온 OS별로 스크립트를 받는다

API는 `GET /os-patches/script`에 루트 `cluster.admin`과 모든 노드의 `os-patching`을 요구하고 해당 OS와 패키지 관리자가 보고된 경우에 스크립트를 준비해야 한다(SHALL).

#### Scenario: OS 이름표가 있다

- **WHEN** 관리자가 `GET /os-patches/script?os=rocky-10-x86_64`를 요청하고 패키지 이름을 얻는다
- **THEN** 200 `text/x-shellscript; charset=utf-8`이고 첨부 파일 이름은 `orbivisor-patch-rocky-10-x86_64.sh`다. 이름표는 OS id, `VERSION_ID`의 첫 부분, 아키텍처를 잇는다

#### Scenario: 준비할 수 없다

- **WHEN** `os=x`를 보내거나 보고에 없는 이름표를 보낸다
- **THEN** 각각 400 `invalid_request`, 404 `not_found`다. operator는 403, 기능이 섞인 클러스터의 관리자는 409 `cluster_upgrading`이다

### Requirement: 설치된 이름을 얻을 수 있는 노드의 응답을 합친다

API는 해당 OS의 노드와 해당 OS로 보고한 VM의 배정 노드에 패키지 이름을 묻고 받은 이름이 하나도 없으면 503 `node_unreachable`을 반환해야 한다(SHALL).

#### Scenario: 게스트만 해당 OS를 쓴다

- **WHEN** `rocky-10-x86_64` 게스트의 저장소 연결이 실패했지만 노드에 OS와 패키지 이름이 남았다
- **THEN** 실행 중인 비컨테이너 VM의 기록에서 이름을 모아 `GUESTS=1`, `SERVERS=0`에 해당하는 스크립트를 만든다. 게스트만 있으면 더 많이 보고된 관리자를 쓰고 동수면 dnf다

#### Scenario: 일부 노드가 응답하지 않는다

- **WHEN** 해당 노드 중 하나가 오프라인이고 다른 노드는 이름을 보낸다
- **THEN** 원격 요청은 30초 한도로 병렬 처리하며 실패한 노드 수를 `SKIPPED`에 쓴다. 호스트 보고가 있으면 이름순 첫 호스트의 관리자를 쓴다. 노드 이름과 주소를 헤더에 넣지 않는다

### Requirement: 스크립트는 노드 패키지 이름을 우선한다

API는 서버마다 허용된 패키지 이름을 정렬해 중복을 뺀 뒤 최대 10,000개를 받아 노드의 패키지 목록 뒤에 게스트 전용 패키지를 실어야 한다(SHALL).

#### Scenario: 게스트가 많은 이름을 보낸다

- **WHEN** 노드가 `bash`와 `openssl`을 보냈고 여러 노드가 회신한 게스트 이름을 합쳐 노드 패키지와 중복을 제외한 결과가 50,001개다
- **THEN** 노드 패키지를 먼저 쓰고 게스트 전용 이름은 50,000개만 넣어 `CUT='1'`로 표시한다. 각 노드의 게스트 이름 합계도 회신 전에 50,000개로 자른다. 이 단계에서만 잘렸다면 `CUT`를 켜지 않는다
- **AND** 영숫자로 시작하고 ASCII 영숫자와 `._+-`만 쓰는 128바이트 이하 이름을 받되 `orbivisor` 접두사와 `gpg-pubkey`는 제외한다. 각 줄 앞에 `- `를 붙인다

### Requirement: 생성 스크립트는 같은 OS에서 ISO 한 개를 만든다

생성 스크립트는 대상 OS id·주 버전·아키텍처가 맞는 PC에서 root로 실행할 때 새 ISO를 만들어야 한다(SHALL).

#### Scenario: 실행 조건과 결과

- **WHEN** 같은 OS에서 필요한 도구와 패키지를 모두 얻었다
- **THEN** `orbivisor-patch`에 OS와 UTC 생성 시각을 쓰고 `xorriso`로 `ORBIVISOR_PATCH` ISO를 `.part`로 만든 뒤 `orbivisor-patch-rocky-10-x86_64-20261231.iso` 같은 이름으로 옮긴다. 이미 같은 최종 파일이 있으면 중단한다

#### Scenario: 배포판별 자료

- **WHEN** dnf 또는 apt로 ISO를 만든다
- **THEN** dnf는 빈 설치 루트에서 최신 후보와 의존성을 찾아 저장소별로 묶고 찾은 `updateinfo`를 추가한다. apt는 의존성 목록에서 패키지를 받고 `InRelease`와 패키지 색인을 담는다. 색인 해시가 `InRelease`에 없으면 중단한다

### Requirement: 노드 원본으로 준비된 ISO를 하나만 지정한다

API는 `PATCH /settings`에서 `os_patches.source`의 이름이나 id를 준비된 ISO 볼륨 id로 저장하고 빈 문자열이면 노드별 저장소로 돌려야 한다(SHALL).

#### Scenario: 파일 선택과 해제

- **WHEN** 모든 노드가 `os-patching`을 알리는 클러스터에서 관리자가 `{"os_patches":{"source":"patch.iso"}}`를 보낸다
- **THEN** 200이고 `spec.os_patches.source`에 볼륨 id를 쓴다. 공백을 제거한 결과가 빈 값이면 `spec.os_patches`를 없앤다. 감사 설명에는 요청한 원본이나 `repositories`를 쓴다

#### Scenario: 원본을 변경할 수 없다

- **WHEN** `scheduled`가 아닌 미완료 클러스터 업그레이드가 있다
- **THEN** 해제도 409 `upgrade_in_progress`다. `scheduled`만 있으면 이 제한을 적용하지 않는다. 변경 가능할 때 없는 볼륨은 404, ISO가 아니거나 `ready`가 아니면 400이다

### Requirement: 사용 중인 ISO는 삭제할 수 없다

API는 노드 원본이거나 미완료 게스트 패치 Task에 지정된 볼륨의 삭제를 409 `volume_in_use`로 거절해야 한다(SHALL).

#### Scenario: 게스트만 쓴다

- **WHEN** 노드 원본을 해제했으나 `vm-os-patch`가 `patch.iso`를 쓰고 있다
- **THEN** 삭제를 거절한다. `vm-os-patch-check`와 여러 대를 맡은 `vm-os-patch-many`의 원본도 같은 검사에 포함한다

### Requirement: 노드는 사용할 수 있는 풀에서 원본을 먼저 찾는다

노드는 사용 중인 준비된 원본에 한해 자신의 풀 경로를 먼저 확인하고 없으면 사본을 찾거나 풀을 쓸 수 있는 다른 온라인 노드에 요청해야 한다(SHALL).

#### Scenario: 다른 노드에만 파일이 있다

- **WHEN** 풀의 등록 노드와 루트 경로를 확인했으나 로컬 볼륨 파일을 얻지 못했다
- **THEN** 호스트는 `os-patch`, 게스트는 `os-patch-guests` 아래의 `{id}.iso` 사본을 재사용한다. 사본이 없으면 `UpdateBundleFile`에 파일명 `os-patch/iso`를 보내고 실패하면 다음 후보를 시도한다
- **AND** 제공 노드에 해당 로컬 파일이 없거나 사용 중인 준비된 원본이 아니면 404 `not_found`다

### Requirement: 원격 사본은 예고한 크기를 다 받은 뒤에만 쓴다

노드는 수신 크기와 전송 완료를 확인하고 임시 파일을 동기화한 뒤에만 `.part`를 `.iso`로 바꿔야 한다(SHALL).

#### Scenario: 여유 공간 또는 전송이 부족하다

- **WHEN** 알려진 여유 공간이 파일 크기와 2 GiB의 합보다 작거나 상대가 크기를 주지 않는다
- **THEN** 복사하지 않는다. 첫 응답과 각 조각의 대기 한도는 60초다. 전송이 끊기거나 크기가 다르면 실패하고 임시 파일 삭제를 시도한다

#### Scenario: 다른 원본으로 전환한다

- **WHEN** 호스트가 새 원본을 열거나 저장소로 돌아가 확인한다
- **THEN** 원격 원본이면 그 사본만 남기고 로컬 파일이나 저장소를 쓰면 사본을 정리한다. 게스트용 폴더는 자동 확인 주기에 미완료 Task가 쓰는 사본과 이 노드에서 실행 중인 VM의 결과를 남긴다

### Requirement: 호스트는 ISO를 읽기 전용으로 열고 OS를 대조한다

노드는 `iso9660` 파일을 읽기 전용으로 마운트하고 OS가 맞는 패치 파일이나 설치 DVD에서만 저장소를 찾아야 한다(SHALL).

#### Scenario: 패치 파일의 OS가 다르다

- **WHEN** Rocky 10 노드가 Debian 13용 파일로 확인한다
- **THEN** `ro,loop,nosuid,nodev,noexec`로 열고 `orbivisor-patch`의 `os` 줄과 id·주 버전·아키텍처가 달라 실패한다. 확인이 끝나면 마운트 해제를 시도한다
- **AND** 표지 파일은 마운트 밖으로 향하는 링크를 읽지 않는다. `made`의 값은 숫자나 `-:TZ`로 이뤄진 20자일 때 `source_made`로 쓴다

#### Scenario: 설치 DVD

- **WHEN** 표지 대신 `.treeinfo`에 `version=10.4`, `arch=x86_64`가 있다
- **THEN** 주 버전 10과 아키텍처가 같으면 DVD 루트 아래 dnf 저장소를 찾는다. 표지와 DVD 정보가 모두 없으면 거절한다

### Requirement: dnf는 파일에 있는 저장소만 쓴다

노드는 dnf에 `--disablerepo=*`를 주고 파일에서 찾은 저장소와 로컬 키 파일을 지정해야 한다(SHALL).

#### Scenario: 저장소와 키가 여러 개다

- **WHEN** `repos` 아래 `baseos`와 `appstream`에 `repodata/repomd.xml`이 있다
- **THEN** 처음 256개 항목에서 허용된 이름과 메타데이터를 갖춘 폴더를 찾아 이름순 16개까지 `--repofrompath`로 지정한다. 어느 곳에도 `type="updateinfo"`가 없으면 공지 정보 없음으로 표시한다
- **AND** 키 파일 이름에 공백 또는 대소문자 구분 없이 `test`, `beta`, `debug`가 들어가면 제외한다

### Requirement: apt는 파일 전용 소스와 목록을 쓴다

노드는 `repos/apt-sources`에서 허용한 항목으로 전용 `sources.list`를 만들고 일반 소스와 분리해 서명 확인을 유지해야 한다(SHALL).

#### Scenario: Debian 보안 저장소

- **WHEN** `0 trixie-security main`과 옵션이 섞인 잘못된 줄이 있다
- **THEN** 앞 세 필드만 읽어 번호가 `u16`이고 배포명과 구성 이름이 유효한 줄만 64개까지 쓴다. Debian·Ubuntu는 각각 배포판 보관 키링을 `signed-by`에 넣고 `-security`로 끝나는 배포명이 없으면 공지 정보 없음으로 표시한다
- **AND** `sourceparts=-`로 다른 소스를 끄고 색인 만료일 확인과 추천 패키지 설치를 끈다. 인증되지 않은 설치와 안전하지 않은 저장소는 허용하지 않는다

### Requirement: CLI는 원본 조회와 변경을 구분한다

CLI는 `patch source`에 인수가 없으면 조회만 하고 파일이나 `--repositories`가 있으면 원본을 변경한 뒤 조회해야 한다(SHALL).

#### Scenario: 파일 지정과 해제

- **WHEN** `patch source patch.iso` 뒤 `patch source --repositories`를 실행한다
- **THEN** 각각 파일명과 빈 문자열을 `PATCH /settings`로 보낸다. 원본 볼륨 조회가 실패하면 id와 `not found`를 표시한다

#### Scenario: 스크립트 저장

- **WHEN** `patch script --os rocky-10-x86_64 -O patch.sh`를 실행한다
- **THEN** 스크립트를 파일에 쓰고 실행·업로드 순서를 안내한다. `-O`가 없으면 스크립트를 그대로 표준 출력에 쓴다

### Requirement: 웹은 준비된 원본과 OS별 스크립트를 보여 준다

웹은 패치 파일 탭에서 노드와 VM이 보고한 OS를 중복 없이 표시하고 관리자에게 스크립트 다운로드와 원본 선택을 제공해야 한다(SHALL).

#### Scenario: 이름이 다른 설치 DVD

- **WHEN** 현재 원본은 DVD이고 `orbivisor-patch`로 시작하는 준비된 ISO도 있다
- **THEN** 두 파일을 모두 표시한다. 다른 준비된 ISO는 전체 보기를 켜야 나온다. 선택하면 이름을 보내고 성공 뒤 설정을 다시 읽는다
- **AND** 업로드 버튼은 노드 쓰기와 한 곳 이상의 `storage.allocate` 권한이 있어야 표시한다. 스크립트 링크는 `os` 쿼리를 붙이고 실행할 `sudo sh` 명령을 함께 표시한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 관리자는 보고에 나온 OS별로 스크립트를 받는다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/os_patches.rs::get_patch_script` `crates/orbivisor-types/src/os_patch_cmd.rs::parse` `crates/orbivisor-types/src/os_patch_cmd.rs::from_slug` `crates/orbivisor-types/src/os_patch_cmd.rs::plain` | `crates/orbivisor-api/tests/os_patches.rs::the_script_lists_the_installed_packages` `crates/orbivisor-types/src/os_patch_cmd.rs::os_release_is_read_and_strange_names_are_refused` | 시험 |
| 설치된 이름을 얻을 수 있는 노드의 응답을 합친다 | `crates/orbivisor-api/src/os_patches.rs::get_patch_script` `crates/orbivisor-api/src/os_patches.rs::node_names` `crates/orbivisor-api/src/os_patches.rs::package_names` `crates/orbivisor-api/src/guest_patches.rs::OsPackageNames` `crates/orbivisor-api/src/guest_patches.rs::names` `crates/orbivisor-api/src/guest_patches.rs::running` `crates/orbivisor-api/src/guest_patches.rs::keep_names` | `crates/orbivisor-api/tests/guest_patches.rs::a_guest_without_a_repository_still_counts_for_the_script` `crates/orbivisor-api/tests/guest_patches.rs::a_check_records_the_counts_and_keeps_the_list_on_the_node` | 시험 |
| 스크립트는 노드 패키지 이름을 우선한다 | `crates/orbivisor-types/src/os_patch.rs::plain_names` `crates/orbivisor-api/src/os_patches.rs::add` `crates/orbivisor-api/src/os_patches.rs::script` `crates/orbivisor-api/src/guest_patches.rs::names` `crates/orbivisor-peer/src/os_packages.rs::OsPackagesSource` | `crates/orbivisor-types/src/os_patch.rs::names_that_are_not_names_never_reach_the_script` `crates/orbivisor-types/src/os_patch.rs::repeated_names_do_not_push_out_others` `crates/orbivisor-api/src/os_patches.rs::the_script_carries_only_plain_names` | 시험 |
| 생성 스크립트는 같은 OS에서 ISO 한 개를 만든다 | `crates/orbivisor-api/src/os_patches.rs::script` `crates/orbivisor-api/assets/patch-iso.sh` | — | 코드 |
| 노드 원본으로 준비된 ISO를 하나만 지정한다 | `crates/orbivisor-api/src/settings.rs::check_os_patches` `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-types/src/upgrade.rs::is_active` `crates/orbivisor-types/src/os_patch.rs::OsPatchSettings` | `crates/orbivisor-api/tests/os_patches.rs::a_chosen_patch_file_replaces_the_repositories` | 시험 |
| 사용 중인 ISO는 삭제할 수 없다 | `crates/orbivisor-api/src/volumes.rs::delete_volume` `crates/orbivisor-api/src/os_patch_files.rs::chosen` `crates/orbivisor-api/src/guest_patches.rs::in_use` `crates/orbivisor-api/src/guest_patches.rs::source_of` | `crates/orbivisor-api/tests/os_patches.rs::a_chosen_patch_file_replaces_the_repositories` `crates/orbivisor-api/tests/guest_patches.rs::an_interrupted_install_keeps_the_disk_until_the_guest_ends` | 시험 |
| 노드는 사용할 수 있는 풀에서 원본을 먼저 찾는다 | `crates/orbivisor-api/src/os_patch_files.rs::volume_of` `crates/orbivisor-api/src/os_patch_files.rs::local_path` `crates/orbivisor-api/src/os_patch_files.rs::open` `crates/orbivisor-api/src/os_patch_files.rs::path` `crates/orbivisor-api/src/os_patch_files.rs::copy` `crates/orbivisor-api/src/os_patch_files.rs::serve` `crates/orbivisor-api/src/update_bundles.rs::file` `crates/orbivisord/src/member.rs::start_inner` | — | 코드 |
| 원격 사본은 예고한 크기를 다 받은 뒤에만 쓴다 | `crates/orbivisor-api/src/os_patch_files.rs::fetch` `crates/orbivisor-api/src/os_patch_files.rs::keep_only` `crates/orbivisor-api/src/os_patch_files.rs::forget` `crates/orbivisor-api/src/guest_patches.rs::forget_others` | — | 코드 |
| 호스트는 ISO를 읽기 전용으로 열고 OS를 대조한다 | `crates/orbivisor-api/src/os_patch_files.rs::open` `crates/orbivisor-api/src/os_patch_files.rs::close` `crates/orbivisor-api/src/os_patch_files.rs::command` `crates/orbivisor-api/src/os_patch_files.rs::repositories` `crates/orbivisor-types/src/os_patch_cmd.rs::mount_args` `crates/orbivisor-types/src/os_patch_cmd.rs::find_repos` `crates/orbivisor-types/src/os_patch_cmd.rs::read_inside` `crates/orbivisor-types/src/os_patch_cmd.rs::made_at` `crates/orbivisor-api/src/os_patches.rs::check` `crates/orbivisor-api/src/os_patches.rs::install` | `crates/orbivisor-api/tests/os_patches.rs::a_chosen_patch_file_replaces_the_repositories` `crates/orbivisor-types/src/os_patch_cmd.rs::a_patch_file_for_another_os_is_refused` `crates/orbivisor-types/src/os_patch_cmd.rs::links_inside_the_image_cannot_reach_the_host` `crates/orbivisor-types/src/os_patch_cmd.rs::values_of_the_image_are_short_in_errors_and_its_date_is_read` | 시험 |
| dnf는 파일에 있는 저장소만 쓴다 | `crates/orbivisor-types/src/os_patch_cmd.rs::dnf_dirs` `crates/orbivisor-types/src/os_patch_cmd.rs::has_advisories` `crates/orbivisor-types/src/os_patch_cmd.rs::dnf_source_args` `crates/orbivisor-types/src/os_patch_cmd.rs::rpm_keys` `crates/orbivisor-api/src/os_patch_files.rs::repositories` | `crates/orbivisor-types/src/os_patch_cmd.rs::repositories_are_found_and_only_plain_names_are_used` `crates/orbivisor-api/tests/os_patches.rs::a_chosen_patch_file_replaces_the_repositories` | 시험 |
| apt는 파일 전용 소스와 목록을 쓴다 | `crates/orbivisor-types/src/os_patch_cmd.rs::find_repos` `crates/orbivisor-types/src/os_patch_cmd.rs::word` `crates/orbivisor-types/src/os_patch_cmd.rs::apt_sources` `crates/orbivisor-types/src/os_patch_cmd.rs::apt_source_args` `crates/orbivisor-types/src/os_patch_cmd.rs::apt_keyring` `crates/orbivisor-api/src/os_patch_files.rs::repositories` | `crates/orbivisor-types/src/os_patch_cmd.rs::apt_sources_cannot_carry_options` `crates/orbivisor-agent/src/patch.rs::a_debian_guest_uses_only_the_attached_disk` | 시험 |
| CLI는 원본 조회와 변경을 구분한다 | `crates/orbivisorctl/src/patch.rs::PatchCmd` `crates/orbivisorctl/src/patch.rs::patch` `crates/orbivisorctl/src/patch.rs::source_line` | `crates/orbivisorctl/src/patch.rs::check_source_and_script` `crates/orbivisorctl/src/patch.rs::status_counts_what_needs_patches_and_says_what_to_do` | 시험 |
| 웹은 준비된 원본과 OS별 스크립트를 보여 준다 | `web/src/patches/PatchesPage.tsx::PatchesPage` `web/src/patches/FilesTab.tsx::FilesTab` `web/src/patches/model.ts::isPatchFile` `web/src/patches/model.ts::osSlugs` | `web/src/patches/patches.test.tsx` | 시험 |

## 확인 메모

- **계보** — `docs/superpowers/specs/2026-12-30-plan199-os-patching-design.md` 3-1·3-2·4절, `docs/guide/patching.md`의 폐쇄망 절, `scripts/test-patch-iso.sh`의 배포판별 시험 범위를 대조했다.
- **문서와 코드의 차이** — 안내서의 생성 파일 예시는 `x86-64`를 쓴다. `crates/orbivisor-api/assets/patch-iso.sh`는 파일명에 `x86_64`를 넣는다. 업로드할 때 정하는 볼륨 이름은 별개다.
- **시험이 없는 시나리오** — 혼합 버전, 원격 노드 응답 실패·관리자 결정, 노드별 게스트 이름 합계 제한, 예약 중 변경·감사·준비 전 ISO, 다중 Task 삭제 차단, 저장소 수 상한, apt 색인 만료와 웹 업로드 권한, CLI 파일 지정·조회 실패다.
- **다루지 않는 것** — 공통 설정 변경은 `cluster-settings`, 볼륨 수명은 `volumes`, ISO 등록은 `install-media`와 `volume-import`, 노드 실행은 `os-patches`, 게스트 연결은 `guest-patches`가 맡는다.
- **남은 의문** — 실제 노드 간 복사와 배포판별 ISO 생성·오프라인 설치는 재현하지 않았다. `scripts/test-patch-iso.sh`는 외부 저장소와 컨테이너가 필요한 별도 시험이다.
