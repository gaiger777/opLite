<!-- 상태: 완료 -->
# Orbivisor 계획 152: 패키지 파일을 올려 무중단 업그레이드

> **For agentic workers:** REQUIRED SUB-SKILL: superpowers:executing-plans. 단계는 `- [ ]`로 센다.

**Goal:** 서명된 묶음 파일 하나를 올려 deb·RPM 노드를 롤링 업그레이드한다.

**Spec:** [specs/2026-12-24-plan152-package-upload-design.md](../specs/2026-12-24-plan152-package-upload-design.md)

## Global Constraints

- 기능 `update-bundles`. 모르는 노드가 있으면 409 `cluster_upgrading`.
- 서명 앞말 `orbivisor-update-bundle-v1\n`. 서명을 확인하기 전에는 패키지를 디스크에 쓰지 않는다.
- 노드마다 준비 때와 설치 바로 앞에 서명·해시·판을 다시 본다. 무시하는 옵션은 없다.
- 의존성을 네트워크에서 받지 않는다.
- 기존 `apt`·`skip`의 동작과 저장 꼴은 바꾸지 않는다.

## 단계

- [x] **152-1 형식**: `orbivisor-types/src/update_bundle.rs`(목록·서명·고르기·판 견주기·리소스), `Kind::UpdateBundle`, 기능, Task `node-update-prepare`·`node-package-install`, `PackageStep::File`과 `bundle` → `cargo test -p orbivisor-types`
- [x] **152-2 받기와 나누기**: `orbivisor-api/src/update_bundles.rs`(tar 받기, API, 준비 Task, 치우기), RPC `UpdateBundleFile`, 권한 표 → `cargo test -p orbivisor-api update_bundle`
- [x] **152-3 설치와 조율**: `updates.rs`의 유닛을 명령만 바꿔 다시 쓰기, 점검, 실행기 → `cargo test -p orbivisor-api --test cluster_upgrades --test updates`
- [x] **152-4 패키징**: `packaging/rpm/`, `scripts/update-bundle.sh`, 시험 → `bash packaging/tests/*`, shellcheck, svc01의 실제 `rpmbuild`
- [x] **152-5 CLI·웹·안내서**: `orbivisorctl update-bundle …`, `upgrade --bundle`, 설정 › 업데이트 → `pnpm test`·`typecheck`·`lint`
- [x] **152-6 검토와 확인**: 보안 검토, svc01 전체 시험, main 합침, 실험실에서 실제 업그레이드, 그림

## 실행 기록

- **12-24 구현:** 92f3e0d0(문서)·cf9d969d(종류 그림)·be31fa4f(152 전체, 보안 검토 고침 포함)·c06d035e(시험 고침). main c06d035e로 푸시.
- **시험:** svc02 clippy·test-rest·starve·metrics, svc01 fmt·test-api·vsphere·scale·storage·deny(be31fa4f)와 web·shell(c06d035e) 모두 ok.
  GitHub CI는 돌리지 않음(수동 전용).
- **실험실(Rocky 10 aarch64 두 노드, SELinux Enforcing):** 손으로 깐 0.1.0(이 기능이 든 판)에 시험용 키를 넣고, svc02에서 빌드한 RPM을 묶은
  `orbivisor-0.1.1.orbu`로 올렸다.
  - 거절: 목록을 고친 파일 400 `bad_signature`, 패키지 한 바이트를 고친 파일과 잘린 파일 400 `invalid_bundle`, 로그인 없음 401. 노드에 남은 파일 없음.
  - 준비: 두 노드 모두 1초 안에 "준비됨".
  - 업그레이드(웹에서 시작): 71초에 두 노드 0.1.0 → 0.1.1. svc02의 `san-vm`은 라이브로 옮겼다가 되돌아왔고, svc01의 `test-vm`은 QEMU pid가
    그대로였다. `rpm -V` 깨끗함, SELinux 거부 없음. 게스트 안에서 끊긴 시간은 재지 않았다.
- **실험실에서 안 것:** "패키지"의 기본값은 `apt`라 RPM 노드에서는 올린 파일을 골라야 한다. 고르지 않았을 때 막는 문구가 올린 파일을 말하지 않아 고쳤다
  (실험실에 깐 0.1.1에는 들어 있지 않다).
- **확인하지 못한 것:** x86_64 RPM, deb의 실제 설치(장비 없음).
- **알고 두는 한계:** 끊긴 설치 뒤 업그레이드를 중단하고 새로 시작하면, 이미 새 판을 알리는 노드는 건너뛴다.
