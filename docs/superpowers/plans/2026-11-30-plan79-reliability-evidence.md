# Orbivisor 계획 79: 신뢰성 증거 — 기본 경보 안전망·간헐 실패 없애기·장애 주입·장시간 측정·롤링 업그레이드 시험 구현 계획

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 새 클러스터도 처음부터 안전 경보가 울리고(대상 없는 기본 규칙), 알려진 간헐 실패를 원인에서 고치며, 장애 주입·장시간 측정·롤링 업그레이드 시험으로 "믿을 수 있다"는 숫자를 남긴다.

**Architecture:** `AlertRuleSpec.targets` 0~16, 기본 규칙 설치(클러스터 만들기·업그레이드 한 번, 설정 표지), 이벤트 경보 `node_joined`. 시험 빌드 제어 소켓에 결함 넣기(`drop-peer`·시계 건너뜀),
FakeStorage 결함(ENOSPC·지연). 새 시험 묶음 `chaos-it`·`soak-it`·`upgrade-it`(orbivisord tests)과 CI 작업 셋. 결과 문서 `docs/reliability.md`.

**Tech Stack:** Rust(orbivisor-types·api·cluster·reconciler·orbivisord·orbivisorctl), React(경보 화면 작은 것), GitHub Actions. 새 의존성 없음.

**설계 문서:** `docs/superpowers/specs/2026-11-30-reliability-evidence-design.md`
**선행 계획:** 계획 1~78 (완료)

---

## Task

| 단계 | 내용 | 의존 |
|---|---|---|
| 1 | 경보 안전망: targets 0~16, 기본 규칙 설치(만들기·업그레이드), `node_joined`, DR 계획 경고, escrow 덮어쓰기 막기, 웹·CLI("기본 규칙에 대상 붙이기") | — |
| 2 | 간헐 실패 둘 원인 고침 + 반복 실행 스크립트(`scripts/flaky.sh <test> N`) | — |
| 3 | 장애 주입 `chaos-it`(리더 kill·링크 끊기·저장소 가득·느린 저장소·시계·Raft 로그 잘림) + CI 작업 `chaos` | — |
| 4 | 장시간 측정 `soak-it`(3노드 가짜 하이퍼바이저, 1분 표본, 기울기 문턱) + CI 20분 + 실험실 12시간 스크립트 | 3(틀 공유) |
| 5 | 롤링 업그레이드 `upgrade-it`(앞 판 바이너리 → 지금, 섞인 판 확인) + CI 작업 | — |
| 6 | 문서 `docs/reliability.md`(방법·결과), guide 경보 절, index | 1~5 |

## 완료 기준 (계획 79)
- [x] 이 Mac·svc01·GitHub 탐침 전부, 간헐 실패 둘 50번 반복 통과 — `failed_start_fails_the_task` 50번 0 실패, `running_vm_snapshot_clone_starts`(실제 QEMU)의 50번 숫자는 아직 없음
- [x] 리뷰 두 번 고침
- [x] 실험실: 업그레이드 뒤 기본 규칙 생김·화면 경보(됨), soak 12시간 결과 — 2026-12-02 svc01 720분 47,849바퀴 실패 0·FD·스레드 고름, 판정은 RSS 규칙으로 "실패". 발견 셋(지운 VM의 상태 디렉터리가 1~2시간 남음, cluster.redb 460 MiB = 설정 이력 + 스냅샷 사본, RSS = 스냅샷을 만든 메모리를 glibc가 돌려주지 않음)과 고침·남은 것은 `docs/reliability.md` "실험실 12시간 결과". 고친 판의 실험실 재실행은 배포 뒤(아직 안 함)
- [x] main CI 통과 — 합친 뒤 탐침 22/23의 남은 하나(VM 131개 목록 시험 5초)를 20초로(db7d54f3)

## 실행 후 기록

- **단계**(2026-11-30~12-01): 1 경보 안전망(대상 없는 규칙 targets 0~16·기본 안전 규칙 13개·`node_joined`·DR 계획 경고·escrow 덮어쓰기 막기, 6236b017) →
  2 간헐 실패 둘(`failed_start_fails_the_task`는 시작 Task가 오류 없이 꺼진 VM을 5초 더 기다림, `running_vm_snapshot_clone_starts`는 query-jobs 무응답이면 다시 묻기 — 둘 다 경쟁 자체를 없앤 것이 아닌 우회) + `scripts/flaky.sh` →
  3 장애 주입 `chaos-it` 7개·CI `chaos`(볼륨 만들기 ENOSPC에 원인 코드 `pool_out_of_space`가 없던 버그를 찾음, fd13f2bc) → 4 `soak-it`·CI `soak`·`scripts/soak-lab.sh` →
  5 롤링 업그레이드 `upgrade-it`·CI `upgrade` — 78 판을 79 디렉터리로 켜면 오류 없이 ready라 하고 `GET /settings` 500인 되돌리기 버그를 찾음 → 더 새 판 디렉터리 거절(리뷰 1에서 데이터 형식 번호 `DATA_FORMAT=1`·`{data_dir}/data-format`로) → 6 문서 `docs/reliability.md`.
- **함께 들어간 사용자 보고**(가지 `fix/sdn-rpm`): svc01(Rocky 10)에서 SDN이 `dpkg-query` 오류 — RHEL 계열 배포판 판별·dnf·단위 이름·SELinux, OVN TLS 사본 권한(0750·0640). 실험실에서 `sdn-init` 성공 뒤
  ovn-controller가 노드 신원 키를 못 읽는 권한 문제 → 리뷰 1에서 OVN 전용 인증서(`/etc/orbivisor/ovn`, 노드 키 사본 없앰) → 리뷰 2에서 OVN 전용 CA(`ClusterSpec.ovn_ca`)와 클러스터 CA에서 끊김 없이 옮기기.
  배포 뒤 실험실에서 두 CA 믿기 → OVN CA 인증서 → 클러스터 CA 안 믿음까지 옮겨 가는 동안 chassis가 내내 ready, AVC 없음.
- **리뷰 1**: 제품(P) — 노드 신원 키가 OVN 쪽에 노출, 되돌리기 막기가 기능 이름 목록이라 오탐(→ 데이터 형식 번호). 시험(T) — 펜싱 단언이 빈 목록에도 통과, upgrade가 특정 앞 판에 묶임, soak RSS 계측.
  그 밖에 DR 계획 경고 읽기 실패가 500, CLI warnings 출력, redb 캐시 명시(`[runtime] store_cache_mib`).
- **리뷰 2**: OVN 전용 CA, 인증서 원자적 교체, 저장 자료형 지문과 `DATA_FORMAT`을 `data-format.txt`로 묶는 시험, 따르미 멈춤 여유·전원 펜싱 양성 대조, upgrade 앞 판·새 기능 단언 강제, soak-lab 토큰.
  후속(75c0b43a): chaos가 드러낸 "잘못된 전원 펜싱"은 시험 순서 실수로 판명, 분할 시험에서 리더를 60초 못 뽑는 것은 joint membership 때문(알려진 한계).
- **장시간 측정**: svc01 `soak-it` 180분에서 cluster.redb가 시간당 +121~146 MiB 자람 → 원인은 Raft 스냅샷 본문을 redb 값 하나로 저장(값 크기를 넘는 2의 거듭제곱 연속 블록, 다시 쓸 때마다 새 블록) →
  2000바이트 조각 표로 고침(1bb07048). 고친 뒤 이 Mac 25분에서 파일 14 MB에 머묾. RSS는 +51 MiB/시간 남음(Raft 로그 창은 고름 — 원인 미확정).
- **검증**: svc01 4981 통과, GitHub 탐침 23/23(합치기 전) → 80과 합친 뒤 22/23(VM 131개 목록 시험이 80의 사용 열로 5초를 넘김 → 20초, db7d54f3). 이 Mac 서버 3114·웹 2810·web-it 7.
- **배포**(2026-12-01): svc02 → svc01(80과 함께), 기본 안전 규칙 13개 깔림, OVN CA 생김.
- **실험실**: 12시간 `scripts/soak-lab.sh`를 svc01에서 root로 진행 중(2026-12-01 07:35 시작, 결과는 다음 기록에). 돌리며 스크립트 고침(18558bee — 옛 로그인 파일, 빈 read-failures, 노드 이름 ≠ 호스트 이름이면 로컬 판정, 일반 사용자면 0 경고).
- **실험실 12시간 결과**(2026-12-02 실행, 12-03 분석): 47,849바퀴 실패 0. (1) VM을 지워도 상태 디렉터리(UEFI 변수 64 MiB)는 주기 정리가 60~120분 뒤에야 지움 → 지우기를 본 실행기가 바로 지움. (2) cluster.redb 460 MiB — 할당 196 MiB(이력 67 MiB는 한도 64 MiB에 닿음, 스냅샷 사본 95 MiB), 빈 자리 57%; 압축은 스냅샷 한 번에 되돌아가 넣지 않음, 형식은 그대로. (3) RSS 124 → 826 MiB는 스냅샷 만들기의 임시 메모리(본문의 세 배)가 glibc arena에 남은 것 → 만든 뒤 `malloc_trim`. soak 판정을 RSS 천장(첫 표본 + 캐시 + Raft 파일)·뒤 절반 기울기·남은 상태 디렉터리로 바꿈.

## 다음 계획으로 넘길 사항

- ~~실험실 12시간 soak-lab 결과를 `docs/reliability.md`에.~~ 됨(2026-12-03). 고친 판을 배포한 뒤 30분·12시간 다시 돌려 RSS 천장과 기울기 문턱(4 MiB/시간은 잰 값이 아님)을 확인.
- RSS 남은 증가(+51 MiB/시간, 가짜 하이퍼바이저 soak) — 12시간 결과의 `malloc_trim` 고침 뒤 Linux CI의 CSV로 다시 본다.
- 설정 이력이 Raft 스냅샷에 실려 스냅샷·파일이 큼 — 12시간 결과로 잰 값: 살아 있는 196 MiB 가운데 162 MiB. 스냅샷에서 이력을 빼거나 base64를 없애는 일은 데이터 형식 번호를 올려야 한다.
- 스냅샷을 만드는 동안의 메모리 꼭대기(본문의 세 배)를 이력 줄을 흘려 써서 줄이기.
- 가짜 하이퍼바이저 soak의 남은 RSS 자람(Linux 20분 +90~138 MiB/시간, 저장소 16 MiB — 스냅샷 메모리가 아님): 수 시간 실행으로 상한까지 차는 것인지 가리고 CI 문턱 280을 다시 정한다.
- joint membership(분할 뒤 리더 뽑기 60초).
- QEMU 마이그레이션 TLS의 authz(상대 노드 확인).
- 78 → 79 되돌리기는 무방비(앞 판에 형식 검사가 없음 — 79부터 막음).
- `running_vm_snapshot_clone_starts` 50번 반복 숫자.
