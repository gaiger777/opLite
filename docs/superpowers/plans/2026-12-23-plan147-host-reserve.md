<!-- 상태: 진행 -->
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

- [ ] **147-1 셈(types·api):** `HostResources.reserved_memory_mib`, `overcommit::{auto_host_reserve_mib, host_reserve, vm_memory_mib, check_host_reserve}`,
  `Allocatable`·`NodeLimits.host_reserve_mib`, `MemoryCapacity.host_reserve_{mib,source}`, `forecast::Baseline.alloc_memory_mib`. 스케줄러
  `small_memory_mib`·`memory_less_reserve_mib`·`reserve_note`, `ha_room`·균형·배치 판·진단·시뮬레이션·예측, 까닭 글(`RoomRefusal.reserve`, 넘침 경보 글,
  `no_capacity` 글). 계획 147 앞의 셈을 보는 시험 고정 노드는 예약 0.
  - 확인: `cargo test -p orbivisor-types --lib`, `cargo test -p orbivisor-api --lib`.
- [ ] **147-2 설정 길(api·CLI·기능):** `host_resources_change`(메모리만이면 토폴로지 불필요, 512 MiB 경계 400, `host-reserve` 기능 409), 감사 `describe`,
  `HOST_RESERVE` 기능(목록·bootstrap·upgrade 시험), CLI `--reserved-memory MIB|auto`.
  - 확인: `cargo test -p orbivisor-api --test numa`, `cargo test -p orbivisorctl numa`, `cargo test -p orbivisor-types node`.
- [ ] **147-3 데몬 보호:** 유닛 `OOMScoreAdjust=-900`·`CPUWeight=1000`·`MemoryMin=256M`·`MemoryLow=512M`, 패키지 시험, QEMU `oom_score_adj` 0.
  - 확인: `cargo clippy -p orbivisor-driver`, `sh -n packaging/tests/build-deb-test.sh`.
- [ ] **147-4 웹:** 대화상자 칸, 예약 CPU 경고, 메모리 칸·한도 덧붙임, `pnpm gen:api`.
  - 확인: `npx tsc -b`, `pnpm vitest run src/numa src/dashboard`, `pnpm lint`.
- [ ] **147-5 굶김 시험 스크립트·문서:** `scripts/starvation-lab.py`, `docs/guide/capacity.md` "호스트 예약", `cluster.md` CLI 줄, `docs/index.md`.
  - 확인: `python3 -m py_compile`, `--help`.
- [ ] **147-6 데이터 형식·검토:** `cargo test -p orbivisord data_format`(지문 줄), fmt·clippy, 보안 검토(전체 diff).

## Global Constraints

- 한국어 글: 낱말 중간 줄바꿈 금지, 짧은 이름은 한 줄, 만든 말 금지(`ko-wrap-and-terms`) — "호스트 예약", "HA 리스", "펜싱"은 있는 말.
- 커밋은 경로를 지정해서(`git commit -a` 금지 — `web/tsconfig.tsbuildinfo`).
- 시험실(svc01/svc02)은 컨트롤러가: 전체 시험 묶음, 합치기, 배포(유닛 파일 포함 + `daemon-reload`), `scripts/starvation-lab.py`.

## Review Focus

1. 모든 소비자가 같은 예약을 보는가 — `normal_memory_mib`을 직접 부르는 남은 곳은 hugepages 계산·물리 표시뿐인가.
2. 한도 없는 클러스터의 켜기는 그대로(막지 않음)인가 — 동치 시험.
3. `host_resources_change`: 메모리만 바뀐 PUT이 CPU·hugepages 검사를 건너뛰고, CPU가 바뀌면 지금 검사를 모두 지나는가.
4. QEMU `pre_exec`의 `oom_score_adj` 쓰기가 할당 없는 시스템 호출뿐인가.
