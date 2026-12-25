# 계획 169 호스트 신뢰 강화 2단계 — RPM과 실행 파일 서명

**설계:** [2026-12-26-plan169-rpm-signing-design.md](../specs/2026-12-26-plan169-rpm-signing-design.md). 한 세션에서 차례로 하고 Task마다
커밋한다. 시험은 실험실 서버에서 돌린다(GitHub CI를 시작하지 않음).

**지킬 것:** 비밀 키는 저장소·꾸러미·로그·컴파일하는 기계에 두지 않는다. 노드는 지금 깔린 판이 실어 온 키로만 확인한다. 키를 싣지 않은 판에서 올리는
길은 그대로 된다. 노드의 시스템 전체 RPM 정책은 바꾸지 않는다.

## Task

1. **서명 스크립트** — `packaging/rpm/sign-rpm.sh`, 시험 `packaging/tests/sign-rpm-test.sh`(실제 `rpmsign`이 있는 곳에서만 돎).
   - 시험: 서명 없음·다른 키·바뀐 바이트 거절, 키 둘, 파일마다 서명, `evmctl`로 파일 서명 확인.
2. **키 싣기** — `build-rpm.sh`(`ORBIVISOR_RPM_KEYS_DIR`), `orbivisor.spec`. 정식 빌드에는 필수, 비밀 키가 섞이면 거절.
3. **노드 확인** — `crates/orbivisor-api/src/update_bundles.rs`: 준비와 설치 직전에 임시 rpm DB와 `rpmkeys`로.
   - 시험(가짜 도구): 키가 없으면 부르지 않음, 서명이 틀리면 설치 시험도 하지 않음, 맞으면 준비됨, 임시 DB를 남기지 않음.
4. **안내서** — `docs/guide/security.md`("RPM과 실행 파일 서명"), `patching.md`.
5. **확인** — 보안 검토, 전체 시험, 병합, 시험용 키로 서명한 0.1.12 배포.
   - 실험실: 0.1.11(키 없음) → 0.1.12(키 있음) 업그레이드, 서명 없는 RPM이 든 묶음이 준비에서 거절됨, SELinux 거부 없음.

**놓치기 쉬운 것:** 데몬의 SELinux 영역에서 `rpmkeys`가 도는지(실험실에서만 보임), 설치 도중 끊긴 뒤 이어 보기에서는 다시 확인하지 않음(이미 확인한 설치),
키를 바꾸는 판을 건너뛴 노드.
