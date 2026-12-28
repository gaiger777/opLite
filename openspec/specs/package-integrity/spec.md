# package-integrity

> 기준 main `79184548` (2026-12-27) · 도메인 lifecycle · 계보 계획 127, 153, 169 · 안내서 `docs/guide/security.md#sbom소프트웨어-구성-목록`, `docs/guide/security.md#rpm과-실행-파일-서명`

## Purpose

배포 담당자는 프로그램별 소프트웨어 구성 목록(SBOM)을 정식 deb와 RPM에 싣는다. RPM은 빌드를 끝낸 뒤 패키지 전체와 일반 파일에 서명한다.
이때 패키지가 다음 업데이트용으로 제공하는 공개 키가 이번 서명과 일치하는지도 확인한다.

## Requirements

### Requirement: Rust 크레이트와 웹의 구성 목록을 따로 만든다

SBOM 생성기는 Rust 크레이트마다 모든 기능과 대상 플랫폼을 포함한 목록을 만들고 웹은 의존성 설치 없이 별도 목록을 만들어 각각 CycloneDX 1.5 JSON으로 출력해야 한다(SHALL).

#### Scenario: Rust 목록을 모은다

- **WHEN** 출력 디렉터리를 `dist/sbom`으로 정한다
- **THEN** `--all-features --target all`로 만든 각 크레이트의 목록을 `dist/sbom/<크레이트>.cdx.json`으로 옮긴다

#### Scenario: 웹 목록을 만든다

- **WHEN** `CDXGEN`을 따로 지정하지 않았다
- **THEN** `@cyclonedx/cdxgen@11.11.0`으로 `web`만 읽어 `web.cdx.json`을 만든다. 재귀 탐색과 의존성 설치는 끈다

### Requirement: 구성 목록에 패키지 판과 잠금 파일 해시를 기록한다

SBOM 생성기는 출력 디렉터리의 각 `.cdx.json`에 패키지 판과 대응하는 잠금 파일의 SHA-256을 기록하고 저장소 절대 경로를 지워야 한다(SHALL).

#### Scenario: 패키지 판을 지정한다

- **WHEN** 두 번째 인자가 `0.2.0~ci6`이다
- **THEN** `metadata.component.version`과 `metadata.properties`의 `orbivisor:version`이 `0.2.0~ci6`이다
- **AND** 기존 속성을 유지하며 `orbivisor:lock-sha256`에는 `web.cdx.json`만 `web/pnpm-lock.yaml`의 해시를 쓰고 나머지는 `Cargo.lock`의 해시를 쓴다

#### Scenario: 판을 생략한다

- **WHEN** 출력 디렉터리만 준다
- **THEN** 저장소 루트 `Cargo.toml`의 첫 `version` 값을 쓴다

#### Scenario: 경로가 남는다

- **WHEN** 파일 URL과 일반 경로에서 저장소 접두사를 제거한 뒤에도 직렬화한 JSON에 저장소 절대 경로가 남는다
- **THEN** 해당 파일 이름을 알리고 실패한다

### Requirement: CI 패키지 작업은 별도 작업이 올린 SBOM을 쓴다

CI가 시작되면 `sbom` 작업은 저장소 내용을 읽는 권한으로 SBOM을 만들어 올리고 `package` 작업은 이를 받아 패키지 입력으로 사용해야 한다(SHALL).

#### Scenario: 작업 간 산출물을 전달한다

- **WHEN** 작업 공간의 판이 `0.2.0`이고 수동 실행 번호가 6이다
- **THEN** 체크아웃 자격 증명을 남기지 않은 작업이 `0.2.0~ci6`용 목록을 `orbivisor-sbom`으로 올린다
- **AND** `package`는 그 작업 완료를 기다려 `dist/sbom`에 내려받고 `ORBIVISOR_SBOM_DIR`로 지정한다

### Requirement: 정식 패키지에는 SBOM이 필요하다

deb와 RPM 빌더는 정식 빌드에서 `ORBIVISOR_SBOM_DIR`이 비어 있으면 빌드를 중단하고 개발 패키지에서만 생략을 허용해야 한다(SHALL).

#### Scenario: 정식 빌드

- **WHEN** `ORBIVISOR_LICENSE_KEYS`가 비어 있지 않고 SBOM 디렉터리가 없다
- **THEN** `ORBIVISOR_SBOM_DIR is not set`을 알리고 실패한다
- **AND** deb는 이전 이름 `OPL_LICENSE_KEYS`를 대신 사용해도 같은 조건을 적용한다

#### Scenario: 개발 빌드

- **WHEN** 구독 키 없이 `ORBIVISOR_DEV_LICENSE=1`로 만들고 SBOM 디렉터리를 주지 않았다
- **THEN** SBOM 디렉터리 없이 패키지를 만든다. 지정했다면 개발 빌드도 제출한 목록을 검사한다

### Requirement: 목록마다 판과 잠금 파일 해시를 확인한다

패키지 빌더는 지정한 디렉터리에서 필요한 각 파일을 찾고 판과 잠금 파일 해시의 두 속성 문자열이 모두 현재 입력과 일치할 때만 그 파일을 복사해야 한다(SHALL).

#### Scenario: 판이 다르다

- **WHEN** `0.1.0`을 만들면서 `0.1.0~ci6`의 목록을 준다
- **THEN** `was not made for 0.1.0`을 알리고 실패한다

#### Scenario: 잠금 파일이 바뀌었다

- **WHEN** 웹 목록을 만든 뒤 `web/pnpm-lock.yaml` 내용이 바뀌었다
- **THEN** `was not made from this web/pnpm-lock.yaml`을 알리고 실패한다
- **AND** 나머지 네 파일은 현재 `Cargo.lock`과 견준다

#### Scenario: 파일이 하나 빠졌다

- **WHEN** `orbivisor-agent.cdx.json` 또는 `web.cdx.json`이 없다
- **THEN** `has no`와 빠진 파일 이름을 알리고 실패한다

### Requirement: 본 패키지는 다섯 프로그램의 목록을 일반 파일로 싣는다

deb와 RPM 빌더는 배포 프로그램 다섯 개의 `.cdx.json`만 본 패키지의 `/usr/share/orbivisor/sbom/`에 모드 `0644`로 넣어야 한다(SHALL).

#### Scenario: 다른 크레이트의 목록도 있다

- **WHEN** 배포 목록 외에 `orbivisor-api.cdx.json`이 있다
- **THEN** `orbivisord`, `orbivisorctl`, `orbivisor-agent`, `orbivisor-restore`, `web`의 파일만 원문 그대로 싣는다

#### Scenario: 패키지 파일 목록에 넣는다

- **WHEN** 다섯 파일을 복사한 뒤 패키지를 만든다
- **THEN** deb는 `DEBIAN/md5sums`에 넣고 RPM은 `%files`에 `sbom_files`로 넣는다. 문서 전용 경로에 두지 않는다

### Requirement: RPM 빌더는 패키지 판과 바이너리의 버전·구독 키를 확인한다

RPM 빌더는 허용된 판과 두 실행 파일의 버전 출력이 일치하고 정식 구독 키 확인 또는 개발 빌드 지정이 끝나야 패키지를 만들어야 한다(SHALL).

#### Scenario: 사용할 수 없는 판

- **WHEN** 판에 하이픈을 넣어 `0.2.0-rc1`을 주거나 실행 파일이 `0.2.0`인데 `0.3.0`을 준다
- **THEN** 두 경우 모두 거절한다. 판에는 영문자, 숫자와 `._+~`만 허용한다

#### Scenario: 바이너리를 확인한다

- **WHEN** `ORBIVISOR_BIN_DIR`을 생략하고 `0.2.0`을 요청한다
- **THEN** `target/release`의 `orbivisord`, `orbivisorctl`이 실행 가능하고 `--version` 출력이 각각 `<이름> 0.2.0`이어야 한다

#### Scenario: 구독 키를 확인한다

- **WHEN** 정식 키에 개발 키가 섞였거나 그 설정 문자열을 데몬 바이너리에서 찾지 못한다
- **THEN** 빌드에 실패한다. 구독 키를 지정하지 않으면 `ORBIVISOR_DEV_LICENSE=1`이 필요하다

### Requirement: 정식 RPM은 읽을 수 있는 공개 키 두 파일을 싣는다

RPM 빌더는 정식 빌드에서 `ORBIVISOR_RPM_KEYS_DIR`을 요구하고 이 경로를 지정한 모든 빌드에서 OpenPGP 공개 키와 IMA 인증서를 확인한 뒤 두 파일만 키 디렉터리에 넣어야 한다(SHALL).

#### Scenario: 공개 키를 준비했다

- **WHEN** `RPM-GPG-KEY-orbivisor`가 ASCII로 인코딩한 공개 키(`BEGIN PGP PUBLIC KEY BLOCK`)이고 격리한 RPM DB가 읽을 수 있으며 `ima-orbivisor.der`가 DER 형식 X.509 인증서다
- **THEN** 두 파일을 `/usr/share/orbivisor/keys/`에 `0644`로 싣는다. 빌드 단계에서는 서명하지 않는다

#### Scenario: 파일을 실을 수 없다

- **WHEN** 한 파일이라도 빠졌거나 `PRIVATE KEY` 문구가 있거나 RPM 키 가져오기나 인증서 해석이 실패한다
- **THEN** 패키지를 내보내지 않는다

#### Scenario: 키 폴더를 생략한다

- **WHEN** `ORBIVISOR_RPM_KEYS_DIR`이 비어 있다
- **THEN** 정식 빌드는 실패하고 개발 빌드는 키 파일 없이 진행한다

### Requirement: RPM 서명기는 서명할 입력과 두 키를 확인한다

서명기는 RPM 경로를 하나 이상 받고 `ORBIVISOR_RPM_GPG_KEY_ID`로 내보낼 수 있는 GPG 키와 `ORBIVISOR_IMA_KEY`가 가리키는 암호 없는 P-256 개인 키를 확인해야 한다(SHALL).

#### Scenario: 입력이 없다

- **WHEN** 인자 없이 실행한다
- **THEN** 사용법을 출력하고 종료 코드 2로 끝난다

#### Scenario: 키를 사용할 수 없다

- **WHEN** GPG 키 식별자를 생략하거나 해당 키를 찾지 못하거나 IMA 키에 다른 곡선을 지정한다
- **THEN** 해당 RPM을 변경하지 않고 실패한다

### Requirement: 패키지 서명과 일반 파일 서명을 함께 확인한다

서명기는 RPM 사본에 GPG 서명과 IMA 파일 서명을 추가하고 지정한 공개 키만 든 임시 RPM DB에서 패키지 서명을 확인한 뒤 일반 파일의 서명 누락을 검사해야 한다(SHALL).

#### Scenario: 파일별 서명을 추가한다

- **WHEN** 일반 파일 두 개와 심볼릭 링크 하나를 담은 RPM에 서명한다
- **THEN** `rpmsign --addsign --signfiles`로 서명하고 RPM 질의 결과에서 `-`로 시작하고 공백으로 구분한 필드가 세 개 미만인 줄을 일반 파일의 `FILESIGNATURES` 누락으로 판정해 실패한다. 링크는 이 조건에 들지 않는다

#### Scenario: 서명이 맞지 않는다

- **WHEN** `rpmkeys`에 `_pkgverify_level all`을 지정해 서명하지 않은 RPM, 다른 키로 서명한 RPM, 서명 후 바뀐 RPM을 확인한다
- **THEN** 모두 거절하고 해당 키로 올바르게 서명한 RPM만 통과시킨다

#### Scenario: 파일 서명의 검증 범위

- **WHEN** 시험에서 `FILESIGNATURES`로부터 한 파일의 서명을 읽어 IMA 인증서로 확인한다
- **THEN** 원래 내용은 검증되고 내용이 바뀌면 실패한다. `evmctl`로 대조하는 절차는 시험에서만 수행한다

### Requirement: 실은 공개 키가 실제 서명과 맞아야 한다

서명기는 RPM에 키 디렉터리가 있으면 그 디렉터리의 공개 키만으로 RPM 서명을 다시 확인하고 IMA 인증서의 공개 키도 사용한 서명 키와 대조해야 한다(SHALL).

#### Scenario: 동봉한 키가 다르다

- **WHEN** 다른 GPG 공개 키만 실었거나 IMA 인증서와 개인 키에서 읽은 공개 키가 다르다
- **THEN** 앞은 `does not carry the key`, 뒤는 `does not match`를 알리고 실패한다

#### Scenario: 키를 교체하고 있다

- **WHEN** 기존 키와 새 키를 같은 공개 키 파일에 넣고 기존 키로 서명한다
- **THEN** 동봉한 키로 재검증할 수 있어 경고 없이 통과한다. 두 키를 가져온 RPM DB는 새 키로 서명한 RPM도 인정한다

#### Scenario: 키 디렉터리가 없다

- **WHEN** 개발 패키지에 공개 키 디렉터리 없이 서명한다
- **THEN** `carries no public keys` 경고를 남기고 서명한 RPM을 내보낸다

### Requirement: 검증을 마친 RPM만 파일별로 교체한다

서명기는 각 RPM의 검사를 마친 뒤에만 사본을 `<원래 경로>.part`로 복사해 원본 자리에 옮기고 그 경로를 출력해야 한다(SHALL).

#### Scenario: 성공한 파일

- **WHEN** 입력한 `node.rpm`이 모든 검사를 통과했다
- **THEN** 해당 파일이 서명본으로 바뀌고 표준 출력에 `node.rpm`이 나온다

#### Scenario: 여러 파일 중 뒤에서 실패한다

- **WHEN** 첫 RPM이 검사를 마쳤지만 두 번째 RPM이 서명 검사에서 실패했다
- **THEN** 첫 파일은 이미 바뀐 채 남고 두 번째 원본은 바꾸지 않는다. 뒤에 남은 파일은 처리하지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| Rust 크레이트와 웹의 구성 목록을 따로 만든다 | `scripts/sbom.sh` | — | 코드 |
| 구성 목록에 패키지 판과 잠금 파일 해시를 기록한다 | `scripts/sbom.sh::locks` `scripts/sbom.sh::sha` | — | 코드 |
| CI 패키지 작업은 별도 작업이 올린 SBOM을 쓴다 | `.github/workflows/ci.yml::sbom` `.github/workflows/ci.yml::package` | — | 코드 (실기 미확인) |
| 정식 패키지에는 SBOM이 필요하다 | `packaging/stage-sbom.sh` `packaging/deb/build-deb.sh` `packaging/rpm/build-rpm.sh` | `packaging/tests/build-deb-test.sh` `packaging/tests/update-bundle-test.sh` | 시험 |
| 목록마다 판과 잠금 파일 해시를 확인한다 | `packaging/stage-sbom.sh` `packaging/stage-sbom.sh::sha256` | `packaging/tests/build-deb-test.sh::check_sbom_error` `packaging/tests/update-bundle-test.sh` | 시험 |
| 본 패키지는 다섯 프로그램의 목록을 일반 파일로 싣는다 | `packaging/stage-sbom.sh` `packaging/deb/build-deb.sh::debian_dir` `packaging/rpm/orbivisor.spec` | `packaging/tests/build-deb-test.sh` `packaging/tests/update-bundle-test.sh` `packaging/tests/deb-test.sh` | 시험 (실기 미확인) |
| RPM 빌더는 패키지 판과 바이너리의 버전·구독 키를 확인한다 | `packaging/rpm/build-rpm.sh` | `packaging/tests/update-bundle-test.sh::build` | 시험 |
| 정식 RPM은 읽을 수 있는 공개 키 두 파일을 싣는다 | `packaging/rpm/build-rpm.sh` `packaging/rpm/orbivisor.spec` | `packaging/tests/update-bundle-test.sh::build` | 시험 |
| RPM 서명기는 서명할 입력과 두 키를 확인한다 | `packaging/rpm/sign-rpm.sh` | `packaging/tests/sign-rpm-test.sh::unchanged` | 시험 |
| 패키지 서명과 일반 파일 서명을 함께 확인한다 | `packaging/rpm/sign-rpm.sh` | `packaging/tests/sign-rpm-test.sh::sign` `packaging/tests/sign-rpm-test.sh::checks` `packaging/tests/sign-rpm-test.sh` | 시험 (실기 미확인) |
| 실은 공개 키가 실제 서명과 맞아야 한다 | `packaging/rpm/sign-rpm.sh` | `packaging/tests/sign-rpm-test.sh::mismatch` `packaging/tests/sign-rpm-test.sh::signs` `packaging/tests/sign-rpm-test.sh::accepts` | 시험 (실기 미확인) |
| 검증을 마친 RPM만 파일별로 교체한다 | `packaging/rpm/sign-rpm.sh` | `packaging/tests/sign-rpm-test.sh::sign` `packaging/tests/sign-rpm-test.sh::unchanged` | 시험 |

## 확인 메모

- **계보** — 계획 127의 목록 생성에 `docs/superpowers/plans/2026-12-24-plan153-sbom-in-package.md`가 패키지 수록을 더했다. RPM 서명은 `docs/superpowers/specs/2026-12-26-plan169-rpm-signing-design.md`와 `docs/superpowers/plans/2026-12-26-plan169-rpm-signing.md`에 따른다.
- **문서와 코드의 차이** — 안내서 SBOM 절(`D-1342`)에는 CI가 커밋마다 목록을 만든다고 적혀 있다. `.github/workflows/ci.yml`의 `on`에는 `workflow_dispatch`만 있다.
- **시험이 없는 시나리오** — 이전 구독 키 변수 전달, Rust 잠금 파일 변경, 실제 RPM 파일 목록의 문서 표시, RPM의 개발 키 혼입·바이너리 키 불일치, DER 해석 실패, 인자 누락, 일반 파일 서명 누락, 여러 RPM 중간 실패는 코드를 읽어 확인했다.
- **시험 범위** — `build-deb-test.sh`의 SBOM 절은 판과 해시만 담은 입력을 쓴다. `update-bundle-test.sh`의 빌드 절은 `rpmbuild`와 `rpmkeys`를 대체한다. `sign-rpm-test.sh`의 파일 서명 단언은 본문에 있고 `rpmsign`이 없으면 시험을 건너뛴다. 생성기와 서명기는 각각 `scripts/sbom.sh`의 크레이트 순회와 JSON 후처리, `packaging/rpm/sign-rpm.sh`의 `for rpm` 본문이 근거다.
- **실기 미확인** — 계획 153(`U-159`)은 CI 패키지 작업과 실험실 노드에 SBOM을 넣은 패키지의 실제 설치를 확인하지 못했다고 기록했다. 계획 169(`U-160`)의 시험용 키 배포와 구분해 정식 키, x86_64 RPM과 실험실의 키 교체 업그레이드에 표시했다.
- **다루지 않는 것** — 업데이트 묶음 서명과 설치된 판의 공개 키로 노드가 다음 RPM을 확인하는 동작은 `update-bundles`, 실행 중 IMA 기록과 RPM 파일 해시 대조는 `host-trust`가 다룬다.
- **남은 의문** — 별도 의문은 없다. `stage-sbom.sh`는 두 속성의 연속된 문자열을 찾는다. JSON 스키마나 의존성 목록의 정확성, 생성자의 신원을 검증하지 않으며 계획 153도 이를 오래된 목록의 혼입을 막는 검사로 한정한다.
