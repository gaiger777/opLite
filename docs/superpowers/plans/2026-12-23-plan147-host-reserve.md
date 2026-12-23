<!-- 상태: 완료 -->
# Orbivisor 계획 147: 호스트 예약(메모리 예약·데몬 보호)

> **For agentic workers:** REQUIRED SUB-SKILL: superpowers:executing-plans (Native). 단계는 `- [ ]`로 센다.

**Goal:** 스케줄러가 노드 메모리를 VM으로 다 채우지 못하게 노드마다 **호스트 예약 메모리**(기본 자동)를 빼고, orbivisord가 메모리·CPU가 모자랄 때
먼저 죽거나 굶지 않게 systemd로 지킨다. 예약 CPU가 없으면 권한다.

**배경(12-23):** 배치 용량 = (MemTotal − hugepages) × `memory_pct`. 호스트 몫이 없어 호스트 OOM → 데몬·Raft·sanlock 굶음 → HA 리스 끊김·펜싱 위험.
유닛에 `OOMScoreAdjust`·`CPUWeight`·`MemoryMin`이 없다.

**Architecture:** 예약은 노드 설정 `host_resources.reserved_memory_mib`(없으면 자동) 하나이고, 셈은 `orbivisor_types::overcommit::host_reserve`·
`vm_memory_mib` 한 곳 — 스케줄러·HA·시뮬레이션·예측·용량·진단이 모두 그것을 부른다. 설계: [specs/2026-12-23-plan147-host-reserve-design.md](../specs/2026-12-23-plan147-host-reserve-design.md).

**Tech Stack:** Rust(orbivisor-types·orbivisor-api·orbivisor-driver·orbivisorctl·orbivisord), systemd 유닛, React/TS(web), Python(실험실 스크립트).

## 단계

- [x] **147-1 셈(types·api):** `HostResources.reserved_memory_mib`, `overcommit::{auto_host_reserve_mib, host_reserve, vm_memory_mib, check_host_reserve}`,
  `Allocatable`·`NodeLimits.host_reserve_mib`, `MemoryCapacity.host_reserve_{mib,source}`, `forecast::Baseline.alloc_memory_mib`. 스케줄러
  `small_memory_mib`·`memory_less_reserve_mib`·`reserve_note`, `ha_room`·균형·배치 판·진단·시뮬레이션·예측, 까닭 글(`RoomRefusal.reserve`, 넘침 경보 글,
  `no_capacity` 글). 계획 147 앞의 셈을 보는 시험 고정 노드는 예약 0.
  - 확인: `cargo test -p orbivisor-types --lib`, `cargo test -p orbivisor-api --lib`.
- [x] **147-2 설정 길(api·CLI·기능):** `host_resources_change`(메모리만이면 토폴로지 불필요, 512 MiB 경계 400, `host-reserve` 기능 409), 감사 `describe`,
  `HOST_RESERVE` 기능(목록·bootstrap·upgrade 시험), CLI `--reserved-memory MIB|auto`.
  - 확인: `cargo test -p orbivisor-api --test numa`, `cargo test -p orbivisorctl numa`, `cargo test -p orbivisor-types node`.
- [x] **147-3 데몬 보호:** 유닛 `OOMScoreAdjust=-900`·`CPUWeight=1000`·`MemoryMin=256M`·`MemoryLow=512M`, 패키지 시험, QEMU `oom_score_adj` 0.
  - 확인: `cargo clippy -p orbivisor-driver`, `sh -n packaging/tests/build-deb-test.sh`.
- [x] **147-4 웹:** 대화상자 칸, 예약 CPU 경고, 메모리 칸·한도 덧붙임, `pnpm gen:api`.
  - 확인: `npx tsc -b`, `pnpm vitest run src/numa src/dashboard`, `pnpm lint`.
- [x] **147-5 굶김 시험 스크립트·문서:** `scripts/starvation-lab.py`, `docs/guide/capacity.md` "호스트 예약", `cluster.md` CLI 줄, `docs/index.md`.
  - 확인: `python3 -m py_compile`, `--help`.
- [x] **147-6 데이터 형식·검토:** `cargo test -p orbivisord data_format`(지문 줄), fmt·clippy, 보안 검토(전체 diff).

## Global Constraints

- 한국어 글: 낱말 중간 줄바꿈 금지, 짧은 이름은 한 줄, 만든 말 금지(`ko-wrap-and-terms`) — "호스트 예약", "HA 리스", "펜싱"은 있는 말.
- 커밋은 경로를 지정해서(`git commit -a` 금지 — `web/tsconfig.tsbuildinfo`).
- 시험실(svc01/svc02)은 컨트롤러가: 전체 시험 묶음, 합치기, 배포(유닛 파일 포함 + `daemon-reload`), `scripts/starvation-lab.py`.

## Review Focus

1. 모든 소비자가 같은 예약을 보는가 — `normal_memory_mib`을 직접 부르는 남은 곳은 hugepages 계산·물리 표시뿐인가.
2. 한도 없는 클러스터의 켜기는 그대로(막지 않음)인가 — 동치 시험.
3. `host_resources_change`: 메모리만 바뀐 PUT이 CPU·hugepages 검사를 건너뛰고, CPU가 바뀌면 지금 검사를 모두 지나는가.
4. QEMU `pre_exec`의 `oom_score_adj` 쓰기가 할당 없는 시스템 호출뿐인가.

## 실행 기록

- 12-23 ws147(`feat/plan147-host-reserve`, origin/main 9b1e87c0에서): 커밋 ff196131(설계·계획) → 4ee2ba79(셈) → 34c6b541(설정 길·기능)
  → 968eacdf(유닛·QEMU) → f6ec9cf0(CLI) → f68102ab(웹) → b9a5e18a(문서·스크립트) → a573a4fb(보안 검토 고침) → 78ad9710(데이터 형식).
- 결정(추천대로): 예약은 노드 설정 칸 하나(클러스터 값 없음 — 자동 셈이 정책), 자동 min(1 GiB + 5 %, 8 GiB, 25 %), VM 몫 512 MiB 경계,
  거절 코드는 그대로(글에 예약), 예약 CPU 기본은 그대로(웹 권고 + `CPUWeight=1000`), 유닛 −900/1000/256M/512M.
- 예약을 기본으로 걸자 예약 앞 셈을 보는 시험(types 4, api lib 약 25, api 통합 overcommit 6·forecast·ha·two_nodes·hotplug·vms 각 1)이 깨졌다 →
  고정 노드에 예약 0을 주거나(뜻이 비율·HA 예약 셈) 기대 값을 예약을 뺀 값으로(배치 판 `mem_total_mib` 6759, 예측 3379.5·6759).
  `simulate.rs`의 hugepages를 `memory − usable`로 셈하던 것은 예약까지 hugepages로 세므로 `normal_memory_mib`에서 셈하게 고쳤다.
- Mac 확인: `cargo fmt --check`, `cargo clippy --workspace --all-targets -D warnings`(+ `orbivisord --features upgrade-it --tests`),
  `cargo test -p orbivisor-types --lib`(1442), `-p orbivisor-api --lib`(1021) + `--tests` 전체(고친 6묶음 다시 통과),
  `-p orbivisord --bin`(556, data_format 포함), `-p orbivisorctl -p orbivisor-driver -p orbivisor-reconciler`, 웹 `tsc -b`·`vitest`(403 파일
  4557)·`lint`. `upgrade.rs`는 앞 판 바이너리가 있어야 해서(CI `upgrade`) 컴파일만.
- 보안 검토(`git diff origin/main...HEAD`): 새 권한·끝점 없음(노드 PUT 그대로, viewer 403 시험). 찾은 것 1건(낮음) — 경계 검사 `mib + 512`가
  릴리스 빌드에서 `u64::MAX` 근처 값으로 돌아 감겨 통과(셈은 `min`으로 잘려 그 노드 VM 자리가 0이 될 뿐) → 포화 덧셈 + 시험(a573a4fb).
  남은 낮은 것: 데몬의 다른 자식(swtpm·qemu-img·virtiofsd)은 −900을 물려받는다(작거나 짧다 — 설계 §6).
- 남은 일(컨트롤러): svc01 전체 시험 묶음, 합치기, 배포 때 `/etc/systemd/system`(또는 `/usr/lib/systemd/system`)의 orbivisord 유닛에 네 줄 +
  `systemctl daemon-reload`(RPM 패키지가 없음), `scripts/starvation-lab.py` 실행.
