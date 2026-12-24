<!-- 상태: 진행 -->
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

- [ ] **152-1 형식**: `orbivisor-types/src/update_bundle.rs`(목록·서명·고르기·판 견주기·리소스), `Kind::UpdateBundle`, 기능, Task `node-update-prepare`·`node-package-install`, `PackageStep::File`과 `bundle` → `cargo test -p orbivisor-types`
- [ ] **152-2 받기와 나누기**: `orbivisor-api/src/update_bundles.rs`(tar 받기, API, 준비 Task, 치우기), RPC `UpdateBundleFile`, 권한 표 → `cargo test -p orbivisor-api update_bundle`
- [ ] **152-3 설치와 조율**: `updates.rs`의 유닛을 명령만 바꿔 다시 쓰기, 점검, 실행기 → `cargo test -p orbivisor-api --test cluster_upgrades --test updates`
- [ ] **152-4 패키징**: `packaging/rpm/`, `scripts/update-bundle.sh`, 시험 → `bash packaging/tests/*`, shellcheck, svc01의 실제 `rpmbuild`
- [ ] **152-5 CLI·웹·안내서**: `orbivisorctl update-bundle …`, `upgrade --bundle`, 설정 › 업데이트 → `pnpm test`·`typecheck`·`lint`
- [ ] **152-6 검토와 확인**: 보안 검토, svc01 전체 시험, main 합침, 실험실에서 실제 업그레이드, 그림
