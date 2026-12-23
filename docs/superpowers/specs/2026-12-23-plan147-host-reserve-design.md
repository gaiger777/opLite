# 계획 147 설계: 호스트 예약(메모리 예약·데몬 보호)

## 1. 배경

- **메모리:** 배치 용량은 노드 메모리(`MemTotal`) − hugepages 풀 × 오버커밋 `memory_pct`(기본 100)다. 호스트 몫이 없어 스케줄러가 노드 메모리를
  VM으로 다 채울 수 있다 → 호스트 OOM, orbivisord·Raft·sanlock/wdmd가 굶거나 죽음 → HA 리스를 놓치고 노드가 펜싱된다.
- **CPU:** 예약 CPU(`host_resources.reserved_cpus`, 계획 64)는 있으나 기본이 비어 있다. 유닛에 `CPUWeight`가 없어 데몬(system.slice, 무게 100)과 VM
  스코프(`opl-vm-*.scope`, 무게 100)가 같은 무게다.
- **systemd:** `orbivisord.service`에 `OOMScoreAdjust`·`CPUWeight`·`MemoryMin`이 없다. QEMU는 데몬이 `systemd-run --scope`로 띄워 데몬 프로세스의
  자식이다(스코프는 exec 설정을 받지 못함 — `OOMScoreAdjust`를 스코프에 줄 수 없다).
- **셈의 자리:** 노드 메모리 기준은 `orbivisor_types::overcommit::normal_memory_mib`(hugepages 뺀 것) 하나에서 나온다. `allocatable`(한도),
  `scheduler::small_memory_mib`(한도 없을 때의 남은 자리·점수·균형), `forecast::with_limits`, `capacity.rs`가 그것을 쓴다. 한도가 없을 때 HA 여유
  (`ha_room`)·균형 조정·배치 판의 일부는 `NodeStatus.memory_mib`을 그대로 쓴다.

## 2. 결정

### 2.1 호스트 예약 메모리 — 노드 설정 하나, 기본은 자동

- **자리:** `HostResources.reserved_memory_mib: Option<u64>`(노드 설정 `host_resources`, 계획 64의 예약 CPU 옆). 없으면 **자동**, 0이면 남기지 않음.
  - 클러스터 설정 + 노드 덮어쓰기(오버커밋처럼)는 **하지 않았다**: 예약을 읽는 순수 함수들(`normal_memory_mib`을 부르는 10여 곳 — 스케줄러·점수·균형·
    배치 판·시뮬레이션·`capacity::build`·예측)은 `&Node`만 받는다. 클러스터 값을 넣으려면 모든 부르는 쪽에 설정을 실어야 하고, 하나라도 빠지면 소비자가
    서로 다른 값을 보게 된다(이 계획이 막으려는 것). "클러스터 정책"은 자동 셈이 맡고, 다른 값이 필요한 노드만 정한다(VMware ESXi도 호스트 예약은 자동 +
    호스트마다, Nova `reserved_host_memory_mb`도 노드마다).
- **자동 셈:** `auto = min(1024 + MemTotal × 5 %, 8192, MemTotal × 25 %)` MiB.
  - 1 GiB: 호스트 OS(systemd·journald·sshd)·orbivisord(Raft·API·웹, 상주 수백 MiB)·sanlock/wdmd·커널 슬랩.
  - 5 %: VM 수·메모리와 함께 느는 것 — QEMU 프로세스 덧몫(VM마다 수십~200 MiB), 게스트 페이지 표, vhost 버퍼, 페이지 캐시 최소.
  - 8 GiB 상한: 큰 노드(≥ 140 GiB)는 고정 몫이 늘지 않는다. 더 필요하면 노드마다.
  - 25 % 상한: 2~4 GiB 시험 노드에서 VM 자리가 없어지지 않게.
  - 값: 8 GiB(시험실 svc01/svc02, MemTotal ≈ 7.6 GiB) → 1.4 GiB(VM 몫 ≈ 6.2 GiB), 16 GiB → 1,843 MiB, 64 GiB → 4,300 MiB, 256 GiB → 8 GiB.
  - 견줌: Kubernetes kubelet 권장(25/20/10/6/2 % 단계)은 8 GiB에 1.8 GiB, 64 GiB에 5.5 GiB로 조금 크다. Nova 기본 512 MiB는 작다.
- **실효 값(`overcommit::host_reserve(node)`):** 노드 값이 있으면 그것(보통 메모리를 넘지 않게 자름), 없으면 자동, 위트니스는 0. `vm_memory_mib(node) =
  normal_memory_mib − host_reserve`. **모든 소비자는 이 둘만 부른다.**
- **적용:**
  - 한도가 있을 때: `allocatable.memory_mib = (보통 메모리 − 예약) × memory_pct`, HA 비상 천장 `failover()`도 `(보통 − 예약) × max(pct, 100)`.
    `Allocatable`·`NodeLimits`에 `host_reserve_mib`(serde default — 옛 서버 답은 0).
  - 한도가 없을 때: `scheduler::small_memory_mib` = `vm_memory_mib`(남은 자리 `small_free`, 라이브 마이그레이션·핫플러그의 `no_capacity`, 점수·균형
    분모), `memory_less_reserve_mib = MemTotal − 예약`(HA 여유 `ha_room`, 균형 조정의 대상 여유, 배치 판, 진단의 메모리 여유). 켜기는 지금처럼 막지
    않는다(한도 없는 옛 동작 — 켜기에도 걸려면 오버커밋 한도를 켠다. 새 클러스터는 한도 ×1.0이 기본이다).
  - 예측: `Baseline.alloc_memory_mib`(할당 메모리 추세의 100 %)는 예약을 뺀다. 실제 사용 추세의 기준은 그대로(잰 사용에 호스트 몫이 들어 있다).
  - 시뮬레이션: `mem_usable_mib`는 예약을 뺀다. `oom_risk`(잰 사용 추정)는 예약을 빼지 않은 보통 메모리와 견준다.
  - `GET /capacity`: `memory.host_reserve_mib`·`host_reserve_source`(auto/node), 합은 온라인 노드 합.
- **도는 VM은 건드리지 않는다:** 예약을 늘려 넘친 노드는 `room`이 음수 → 새 켜기·옮겨 오기만 막힘(한도가 있으면 `overcommit_memory`, 넘침 경보
  `overcommit_exceeded`도 같은 셈). 까닭 글에 예약이 들어간다: `((16384 MiB normal memory − 1843 MiB host reserve) × 1.0)`, 한도 없으면
  `(after its 1843 MiB host reserve)`. 코드는 그대로(`overcommit_memory`·`no_capacity` — 웹이 이미 번역한다).
- **검증:** 정한 값은 VM에 512 MiB(`MIN_VM_MEMORY_MIB`)는 남겨야 한다: `mib + 512 ≤ 보통 메모리`, 아니면 400 `invalid_host_resources`. 노드가
  메모리를 알리지 않았으면(0) 보지 않는다(그 노드에는 어차피 VM이 놓이지 않는다). 위트니스는 지금처럼 400.
- **토폴로지:** 메모리만 바꾸면 NUMA 토폴로지·`numa` 기능을 보지 않는다(CPU·hugepages 칸이 그대로면 그 검사들을 건너뜀).

### 2.2 데몬 보호(systemd)

- `orbivisord.service`: `OOMScoreAdjust=-900`(−1000은 커널이 절대 고르지 않음 — 데몬 메모리 누수 때 호스트가 멈추므로 −900), `CPUWeight=1000`
  (VM 스코프 100의 10배 — VM 20개가 모두 바빠도 데몬은 1/3 몫), `MemoryMin=256M`, `MemoryLow=512M`(cgroup v2 `memory_recursiveprot`로 system.slice
  밑에서도 효력 — Rocky 10·Debian 13 systemd 기본).
- **QEMU는 0으로:** 자식은 −900을 물려받는다. QEMU를 띄우는 `spawn_detached`의 `pre_exec`(fork 뒤)에서 `/proc/self/oom_score_adj`에 `0`을 쓴다
  (올리는 것이라 권한 불필요, 메모리 할당 없는 시스템 호출만). swtpm·qemu-img 같은 다른 자식은 작거나 짧아 그대로 둔다(한계 §7).
- sanlock·wdmd는 제 유닛이라 영향이 없다(기본 무게 100·OOM 0). 패키지 업그레이드는 postinst가 이미 `daemon-reload` 뒤 `restart`한다. 패키지 시험
  (`packaging/tests/build-deb-test.sh`)이 네 줄을 확인한다. RPM 패키지는 저장소에 없다 — 시험실(Rocky)은 배포 때 유닛 파일을 함께 바꾼다.

### 2.3 예약 CPU 권고

- 기본은 바꾸지 않는다: 예약 CPU는 orbivisord를 그 CPU에 묶고(친화) 공유 CPU에서 빼며, 토폴로지가 있어야 하고, CPU 2개 노드에서는 절반이다. 붐빌
  때의 보호는 §2.2의 `CPUWeight`가 한다.
- 웹 NUMA 토폴로지 칸: 예약 CPU가 비었고 온라인 CPU가 4개 이상이면 경고 "예약 CPU가 없습니다… 코어 하나(형제 스레드 포함)를 예약 CPU로 두기를
  권합니다." (경고 띠에 다른 호스트 경고와 함께.)

### 2.4 설정 길

- API: `PUT /nodes/{key}`의 `host_resources.reserved_memory_mib`(지금 노드 설정과 같은 권한 `Action::Write` on node — 루트 `cluster.admin`).
  감사 설명 `describe()`에 `reserved_memory=4096MiB`.
- CLI: `orbivisorctl node resources NODE --reserved-memory MIB|auto`(auto는 칸을 뺌), 보기 줄에 `reserved_memory=…MiB`.
- 웹: 호스트 자원 설정 대화상자의 "호스트 예약 메모리(MiB)" 칸(비우면 자동, 도움말에 자동 값), 홈 자세히 판 메모리 칸에 "호스트 예약 1.8 GiB(자동) — VM에
  줄 수 있는 메모리 14.2 GiB"와 넘침 경고, 한도 덧붙임 "물리 16 GiB − 호스트 예약 1.8 GiB × 1배".
- 선언형: 노드 종류가 없다(설정 `Settings`에 넣지 않았으므로 바뀌지 않음).

### 2.5 섞인 판

- 새 기능 `host-reserve`. 노드 설정에 새 칸을 쓰는 것은 모든 노드가 알 때만(409 `cluster_upgrading` — `HostResources`는 `deny_unknown_fields`라 옛
  노드가 Node를 풀지 못한다). 지우기는 늘 된다. 자동 예약 셈은 기능과 관계없이 새 판에 늘 걸린다(옛 판 리더가 고르는 동안은 옛 셈).
- 응답 타입의 새 칸(`NodeLimits.host_reserve_mib`, `MemoryCapacity.host_reserve_*`, `Allocatable.host_reserve_mib`)은 선택/기본값 — 옛 서버의 답도 읽힌다.
- `orbivisord/tests/upgrade.rs`의 `MIXED_CHECKED`에 넣고 섞인 판 PUT이 409인지 본다.

## 3. 보안

- **새 권한 없음:** 예약은 노드 설정의 한 칸이다 — 지금 `PUT /nodes/{key}`와 같은 권한 검사(`authorize(Write, node)`, 루트 `cluster.admin`)를 지난다.
  viewer는 403(통합 시험). 읽기(`GET /capacity`)는 지금처럼 루트 `cluster.read`.
- **경계 검사:** `u64` 칸 — VM 몫 512 MiB를 남겨야 하고(`mib + 512 ≤ 보통 메모리`, 덧셈은 보통 메모리 이하 값에서만 — `u64::MAX/2`도 400), 저장된 값이
  메모리보다 커도(메모리가 줄어든 노드) 셈은 보통 메모리에서 잘린다(`min`, `saturating_sub`). 자동 셈은 `memory × 5 / 100`(MemTotal은 노드가 알린 값 —
  u64 넘침 없음). 웹·CLI는 숫자 형식만 보고 판정은 서버가 한다.
- **감사:** 바뀔 때 `node set <n> host_resources … reserved_memory=4096MiB`(지금 감사 길 그대로).
- **서비스 거부:** 예약을 아주 크게 하면 그 노드에 새 VM이 놓이지 않을 뿐 도는 VM은 그대로다(관리자 권한). 예약을 0으로 하면 옛 동작.
- **systemd:** `OOMScoreAdjust=-900`은 데몬을 거의 OOM에서 빼지만 −1000(면제)은 아니다 — 데몬이 새면 커널이 결국 고른다. QEMU의 0 되돌리기는 값을
  올리는 것뿐이라 새 권한이 필요 없다. 새 특권·새 setuid·새 열린 포트 없음.
- **굶김 시험 스크립트:** 실험실 전용, 임시 유닛 둘과 `sl-<실행>` VM만 만들고 끝·멈춤(SIGINT·SIGTERM)에 지운다. 암호는 파일에서 읽고 명령줄에 두지 않는다.

## 4. 시험

- types 단위: 자동 셈 값표, 실효 값(자동·노드·0·잘림·위트니스·hugepages), 할당 가능·HA 비상 천장·`NodeLimits`, 검증 경계(512 MiB).
- api 단위: `the_host_reserve_comes_out_of_the_room_and_refusals_name_it`(한도의 남은 자리·거절 글·비상 천장·넘친 노드·한도 없는 남은 메모리·0). 계획 147
  앞의 셈을 보는 시험들은 고정 노드에 `reserved_memory_mib: 0`을 주어 뜻을 그대로 둔다(동치 시험 `overcommit_equivalence`도 0).
- api 통합(`tests/numa.rs`): 토폴로지 없이 메모리만 쓰기, viewer 403, 400 경계, 감사, `GET /capacity` 예약·출처·합, 섞인 판 409, 지우기.
- CLI 단위: `--reserved-memory` MiB·auto·0·틀린 값·`--clear`와 함께 못 씀.
- 웹: 자동 셈(서버와 같은 값표), 대화상자 칸(빈 칸 → 자동, 숫자 → `reserved_memory_mib`, 틀린 값), 예약 CPU 경고(영·한), 한도 덧붙임·메모리 칸 셈.
- 패키지: `build-deb-test.sh`가 유닛 네 줄을 본다.
- 데이터 형식 지문(`orbivisord data_format`)을 새로 적는다.

## 5. 실험실 굶김 시험(`scripts/starvation-lab.py`, 컨트롤러가 돌림)

1. 준비: 대상 orbivisord 유닛 값, 데몬 `oom_score_adj` = −900, 도는 QEMU 모두 ≥ 0, `GET /capacity`에 예약이 보임.
2. 예약 거절(한도가 있을 때): 모든 노드의 남은 자리 + 1 MiB인 VM을 대상에 고정해 켜기 → 409 `overcommit_memory`, 글에 `host reserve`.
3. 굶김(`--secs`, 기본 600): 대상에 CPU 수 × 2 바쁜 고리(`CPUWeight=100` 임시 유닛)와 `MemAvailable − 256 MiB`를 잡는 임시 유닛. 2초마다 대상 API와
   다른 노드에서 본 대상의 `online`·`lease_losses`.
4. 판정: 데몬 MainPID·NRestarts 그대로, 새 리스 끊김 없음, 늘 online, API 실패 없음·가장 느린 답 < 5초, 커널 OOM 기록에 orbivisord 없음.

## 6. 한계·남은 일

- 한도가 없는 클러스터(업그레이드한 옛 클러스터)는 켜기를 메모리로 막지 않는다 — 예약은 옮기기·늘리기·HA·균형에만 걸린다. 오버커밋 한도를 켜라고
  문서·홈 카드가 이미 권한다.
- swtpm·qemu-img·virtiofsd 같은 데몬의 다른 자식은 −900을 물려받는다(작거나 짧다).
- 자동 셈은 VM 수를 보지 않는다(QEMU 덧몫을 메모리 비율로 어림). VM이 아주 많은 작은 노드는 노드마다 늘린다.
- 클러스터 전체 기본값(자동 대신 고정 값)은 없다 — 필요하면 CLI로 노드마다 정한다.
