<!-- 상태: 완료 -->
# Orbivisor 계획 153: SBOM을 패키지 안에 넣기

**Goal:** 설치한 노드에서, 망이 끊겨 있어도, 그 판에 든 소프트웨어 목록을 바로 볼 수 있게 한다. 지금은 CI 산출물뿐이라(계획 127) 산출물이
지워지거나 다른 커밋의 것을 받으면 맞는 목록을 얻을 수 없다.

## 결정

- 자리는 `/usr/share/orbivisor/sbom/`. `/usr/share/doc`은 문서를 빼고 까는 노드(dpkg `path-exclude`, dnf `nodocs`)에서 사라진다.
- 배포하는 프로그램 다섯만 싣는다: `orbivisord`·`orbivisorctl`·`orbivisor-agent`·`orbivisor-restore`·`web`. 나머지 크레이트는 그 안에 든다.
  에이전트와 복원 도우미의 것도 본 패키지에 둔다(두 꾸러미가 같은 판의 `orbivisor`에 의존한다).
- `scripts/sbom.sh`가 판과 잠금 파일 해시를 적고, `packaging/stage-sbom.sh`(deb·RPM 공통)가 견준다. 다르면 멈춘다.
- 정식 빌드(`ORBIVISOR_LICENSE_KEYS`)는 SBOM이 없으면 만들지 않는다. 개발 패키지는 빼고 만든다.
- 웹·CLI 화면은 만들지 않는다(파일을 검사기에 넣는 것이 쓰임이다).

## 같이 고친 것 (계획 127의 SBOM)

- 만든 머신의 플랫폼 의존성만 적혔다(Mac에서 만들면 `security-framework`가 들고 Windows 에이전트의 `windows-*`가 빠짐) → `--target all`.
- 빌드한 머신의 절대 경로(사용자 이름)가 들어 있었다 → 지우고, 남으면 실패한다.

## 보안

- 무결성: 패키지 해시(`dpkg --verify`·`rpm -V`)와 저장소·업데이트 파일의 서명이 SBOM까지 덮는다. SBOM 파일을 따로 서명하지는 않는다.
- 바깥 도구 cdxgen은 패키지를 만드는 CI 작업에서 돌리지 않는다: 읽기 권한만 있는 `sbom` 작업의 산출물을 `package`가 받는다.
- 판·잠금 파일 견주기는 실수(옛 SBOM)를 막는 것이지 빌드하는 사람을 막는 것은 아니다. 출처 증명(SLSA)은 없다.
- 들어 있는 것은 의존성 목록뿐이다. 노드가 읽거나 실행하지 않는다.

## 실행 기록

- **12-24:** 시험 먼저(`build-deb-test.sh`·`update-bundle-test.sh`), 구현, 문서.
- 진짜 도구로 확인: Debian 13 컨테이너의 `dpkg-deb`로 만들어 깔고 `dpkg --verify` 통과, 한 바이트 더한 SBOM은 드러남(바이너리는 가짜).
  svc02의 `rpmbuild`로 0.1.1 바이너리의 RPM을 SBOM 있이·없이 만듦 — 다섯 파일 0644 root, 문서 표시 없음, 130 KB 늘어남.
- 확인 못 함: CI `package` 작업(손으로만 도는 CI), 실험실 노드에 실제 설치(다음 업데이트 파일 때 들어간다).
