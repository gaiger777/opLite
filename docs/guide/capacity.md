# 용량 계획

"언제 가득 차나"(용량 예측), "노드 X가 죽으면?"(HA 대비, N+1), "이것을 더하면?"(시뮬레이션). 셋 다 읽기만 하고 클러스터를 바꾸지 않는다.
"노드에 vCPU·메모리를 얼마까지 내주나"는 [오버커밋(할당 배율)](#오버커밋할당-배율) 설정이 정한다 — 모든 "들어가나"가 그 한도를 본다.
웹은 **인프라 › 노드·클러스터 › 용량 계획**(`/capacity-planning`, 탭 예측·HA 대비·시뮬레이션, DPM을 쓰면 [전원](#전원dpm))과 홈 위젯 **용량 여유**, CLI는 `forecast`·`ha readiness`·
`simulate`다. 처음 보는 사람은 [README](../../README.md)의 빠른 시작부터, HA 자체는 [고가용성](ha.md), 지표 기록은 [클러스터 운영](cluster.md#지표)에.

- [쓸 수 있는 때와 권한](#쓸-수-있는-때와-권한)
- [용량 예측](#용량-예측)
- [HA 대비(N+1)](#ha-대비n1)
- [시뮬레이션](#시뮬레이션)
- [경보](#경보)
- [전원(DPM)](#전원dpm)
- [오버커밋(할당 배율)](#오버커밋할당-배율)
- [호스트 예약](#호스트-예약)
- [한계](#한계)

## 쓸 수 있는 때와 권한

- 셋 다 루트 `cluster.read`(viewer도 된다)가 있어야 한다. 폴더 사용자의 홈에는 용량 여유 위젯이 없다. HA 대비와 시뮬레이션의 답에서 요청자가 볼 수
  없는(폴더 권한) VM은 이름·id 없이 수(`hidden_vms` — "볼 수 없는 VM n개")로만 나온다. 경보 문구는 그대로다(경보는 루트 `alert.read`로 본다).
- 온라인 노드가 모두 이 판(기능 `capacity-forecast`)이어야 한다. 아니면 409 `cluster_upgrading`이고 웹은 위젯·탭 대신 "모든 노드를 업그레이드하면
  용량 예측과 HA 대비를 볼 수 있습니다"를 보인다. 노드 상세의 "이 노드가 죽으면" 칸과 비우기 미리 보기는 그때 그냥 보이지 않는다.
- 할당·프로비저닝 기록(아래)은 **이 판을 깐 날부터** 쌓인다. 깐 뒤 7일이 지나야 할당 vCPU·메모리 할당·풀 프로비저닝의 예측이 나온다(그전에는
  "자료 n일 더 필요"). 실제 사용(CPU·메모리 RSS·풀 사용)은 지난 1년 기록을 그대로 쓰므로 바로 나온다.

## 용량 예측

```bash
orbivisorctl forecast                    # 클러스터·노드·풀마다 자원별 한 줄
orbivisorctl forecast --window 56        # 창(직선을 맞추는 기간): 14 · 28(기본) · 56 · 91일
orbivisorctl forecast --vcpu-ratio 8     # "만약 이 비율이면": 할당 vCPU의 "가득" = 공유 스레드 × 8(없으면 설정 값, 설정도 없으면 4)
orbivisorctl -o json forecast            # 응답 그대로(하루 값 daily 포함)
# SCOPE      RESOURCE      NOW      CAPACITY  PER DAY    WARN        FULL (80% RANGE)                        STATUS
# cluster    cpu           1.40     8.00      +0.00      -           -                                       no_growth
# cluster    memory        10.0GiB  14.8GiB   +138.0MiB  2026-12-12  2027-01-03 (2026-12-24 ~ 2027-01-23)    ok
# cluster    vcpus_alloc   13       32        +0.05      -           -                                       insufficient_data (4 more days)
# pool ceph  used          93.2GiB  97.7GiB   +600.0MiB  -           2026-12-04 (2026-12-02 ~ 2026-12-05)    ok
```

**무엇을 보나.** 범위마다 자원 넷~다섯.

| 범위 | 자원 | 지금 값 | 기준(가득) |
|---|---|---|---|
| 클러스터 | CPU 사용 | 공유 CPU VM의 바쁜 vCPU 수(VM CPU % × 그 VM의 vCPU ÷ 100의 합) | 온라인 노드의 공유 스레드(스레드 − 예약 − 전용) 합 |
| | 메모리 사용 | VM RSS 합 + 노드마다 호스트 몫(지금 노드 사용 − VM RSS − hugepages 풀) | 온라인 노드의 메모리 − hugepages 풀 합 |
| | vCPU 할당 | 자리 잡은 공유 CPU VM의 vCPU 합(홈 노드 용량의 "공유"와 같다) | 공유 스레드 × `vcpu_ratio`(질의가 없으면 [오버커밋 설정](#오버커밋할당-배율)의 노드별 CPU 배율, 설정도 없으면 4 — 응답 `ratio_source: query\|settings\|default`) |
| | 메모리 할당 | 자리 잡은, hugepages를 쓰지 않는 VM의 할당 메모리 합 | 보통 메모리 × 메모리 배율(설정이 없으면 ×1.0 — 넘침의 시작, 응답 `memory_ratio`) |
| 노드 | 위 넷 + 데이터 디스크 | 그 노드의 기록. CPU는 노드 CPU %(전용 코어의 VM 포함)의 바쁜 스레드, 메모리는 노드 사용 − hugepages 풀 | CPU는 예약만 뺀 스레드(공유 + 전용), 나머지는 위와 같은 그 노드의 값, 데이터 디스크는 `fs_total` |
| 풀 | 사용·프로비저닝 | 풀 사용, 볼륨 크기 합 | `pool_total`(씬 프로비저닝은 넘쳐도 실패가 아니라 "넘침 시작") |

CPU는 논리 CPU(스레드)도 vCPU로 센다 — 1:1이면 스레드 하나가 vCPU 하나다(홈의 노드 용량과 같은 단위). 지금 값과 기준은 같은 몫끼리 견준다 —
hugepages 풀은 노드가 잰 사용 메모리에 늘 들어 있으므로 빼고, 전용 CPU VM은 공유 스레드를 쓰지 않으므로 클러스터 CPU·vCPU 할당에서 뺀다(전용·hugepages
여부는 지금 스펙으로 가른다 — 정책을 바꾼 VM의 과거도 지금 정책으로 센다).

**방법(손으로 검산할 수 있게).**

1. 하루 값: 지표 기록의 6시간 칸(1년 보관) 넷 가운데 **가장 바쁜 칸**. 사용(CPU·RSS·풀과 데이터 파일 시스템의 사용)은 칸 평균의 최대(몇 분의 튐에
   흔들리지 않게 — 빌드·백업이 디스크를 잠깐 채웠다 비워도 그 순간이 "현재 값"이 되지 않는다), 수준(할당·프로비저닝)은 칸 최대의 최대. 하루 4칸 가운데 2칸 이상 모르면 그날은 뺀다(0으로 채우지 않는다). 날은 UTC다.
2. 직선: 창(오늘 앞 14·28·56·91일, 끝나지 않은 오늘은 뺌)의 알려진 날에 보통 최소제곱.
3. 날짜: 직선이 주의 선(80 %)과 기준(100 %)에 닿는 날. **80 % 구간**(열에 여덟은 이 사이)은 예측 구간
   `ŷ ± t₀.₉₀(n−2)·s·√(1 + 1/n + (x−x̄)²/Sxx)`의 위 끝이 기준에 닿는 날("빠르면") ~ 아래 끝이 닿는 날("늦으면" — 앞날 안에 닿지 않으면 없음).
4. 클러스터는 **VM 수요의 합**이다. VM 기록은 VM을 따라 주인 노드로 옮겨 가므로 노드를 더하고 빼거나 VM을 옮겨도 추세에 계단이 없다. 노드
   단위는 그 노드의 기록이라 VM을 옮긴 날 계단이 생길 수 있다 — **결정은 클러스터와 풀 기준으로** 한다. 창 안에 더한 노드는 기록이 시작되기 전 칸을
   그 노드 수요 0으로 센다(그 노드에 VM이 없던 때). 기록이 시작된 뒤 빈 칸(노드가 꺼져 있던 때)은 모름이다.

**상태를 읽는 법.**

| 상태(웹) | 뜻 |
|---|---|
| `insufficient_data`(자료 모자람, "자료 n일 더 필요") | 창 안에 값이 있는 날이 7일보다 적다. 날짜를 말하지 않는다. |
| `low_confidence`(낮은 신뢰) | 7~13일. 날짜는 말하되 낮은 신뢰로 보이고 경보는 울리지 않는다. 답하지 않은 노드·옛 노드가 빠진 클러스터 예측도 이것이다. |
| `ok`(늘고 있음 · 30일 안이면 곧 가득) | 14일 이상, 앞날 안에 가득 찬다. |
| `no_growth`(늘지 않음) | 기울기가 0 이하이거나 앞날 동안 늘어도 기준의 1 %가 안 된다. |
| `already_full`(이미 가득) | 지금 값이 기준 이상. |
| `beyond_horizon`(당분간 여유) | 가득 차는 날이 앞날(관찰한 날의 세 배, 최대 365일)보다 뒤 — 말하지 않는다. |
| `no_baseline`(기준 없음) | 기준이 0이다(공유 스레드가 없는 클러스터·노드, 전체가 0인 풀). 견줄 것이 없어 날짜를 말하지 않고 경보도 울리지 않는다. |

R²(결정 계수, 0~1)가 0.3보다 낮으면 "추세 불안정"을 더한다. 직선은 사건(큰 이전·대량 삭제)을 모르므로 날짜만 보지 말고 R²·구간·차트를 같이 본다.

**웹.** 예측 탭은 범위(클러스터 전체·노드·풀)와 살펴볼 기간을 고르고(주소 `?scope=`·`?window=`), 자원마다 차트 — 하루 값 선, 직선(점선)과 앞날의 80 %
구간(옅은 면), 주의 선(점선)·가득 선 — 와 머리의 "가득: 약 21일 뒤 · 12월 22일(12월 15일 ~ 1월 9일)", 아래 표(자원·지금/기준·하루 증가·주의·가득·
가득 범위·R²·상태). GPU를 알린 노드가 있으면 클러스터 범위 아래에 **GPU 여유 용량** 표(풀·프로필·`남음/전체` — 풀 `status.capacity`, [GPU](gpu.md))도 있다. 홈 위젯 **용량 여유**(화면 구성에서 켜고 끔, "운영자"·"용량 계획" 프리셋에 켜짐)는 클러스터 CPU·메모리·가장 먼저 차는 풀·vCPU 할당
네 줄 — 줄마다 지금 막대, 언제 가득 차는지, 창의 하루 값 스파크라인 — 과 머리의 N+1 칩이다. 예측은 창마다 15분에 한 번 셈한다(서버 캐시 —
`vcpu_ratio`는 캐시 열쇠가 아니고 꺼낸 뒤 vCPU 할당 추세만 그 비율로 다시 맞춘다).

**API.** `GET /api/v1/forecast?window=28&vcpu_ratio=4` → `{generated_at, window_days, vcpu_ratio, revision, cluster: {cpu, memory, vcpus_alloc,
memory_alloc}, nodes: [{id, node, cpu, memory, vcpus_alloc, memory_alloc, data_fs}], pools: [{id, pool, node, shared, used, provisioned}],
partial: {unreachable, unsupported, unknown_pools}}`. 자원마다 `Trend{status, unit(cores|vcpus|mib), current, capacity, slope_per_day, intercept, r2,
unsteady, days_used, days_missing, days_needed, horizon_days, warn_at, full_at, full_range{early, late}, daily[{t, value}]}`(날은 UTC 자정 유닉스 ms).
볼 수 없는 풀은 빠진다. 노드 로컬 풀(공유가 아닌 dir·LVM-thin·ZFS)은 노드마다 디스크가 달라 **준비되고 켜진 노드마다 한 줄**(`node`가 그
노드)이고, 공유 풀은 한 줄이다. 한 노드라도 읽지 못한 풀은 `unknown_pools`에도 든다(읽은 노드의 줄은 있다). 400: 창이 넷 밖이거나
`vcpu_ratio`가 (0, 64] 밖.

## HA 대비(N+1)

리더는 10초마다 HA 가능 노드마다 "그 노드가 지금 죽으면 그 노드의 HA VM을 어디로" 미리 고른다(빠른 HA — [고가용성](ha.md)). 그 결과를 버리지 않고
**N+1 판정**으로 남긴다. 셈은 실제 HA 복구가 쓰는 **같은 함수**다(HA 그룹 우선순위·restricted·배치 규칙·`ha_may_violate`·전용 CPU·hugepages·NUMA·
로컬 디스크 복제본·TPM 사본·`state: stopped`·풀 접근을 모두 본다). GPU VM은 GPU 자리(풀·프로필)까지 세므로 GPU 노드의 N+1도 여기서 본다([GPU](gpu.md#옮기기-이동-정책과-콜드-마이그레이션)).

```bash
orbivisorctl ha readiness
# IF NODE FAILS  HA VMS  MOVES  CANNOT START  OVERCOMMITTED  SPARE MIB  LEVEL
# svc01          2       2      -             svc02          6144       degraded
# svc02          3       2      db1           -              3072       insufficient
# N+1: insufficient (spare 3072 MiB if svc02 fails) — if svc02 fails, 1 HA VM(s) cannot start
```

| 판정 | 뜻 |
|---|---|
| `ok`(충족) | 어느 노드 하나가 죽어도 못 켜는 HA VM이 없고, 받는 노드의 메모리도 넘치지 않으며 어기는 규칙도 없다. |
| `degraded`(주의) | 모두 켤 수 있지만 어떤 장애에서 받는 노드의 할당이 쓸 수 있는 메모리를 넘거나(`overcommitted`), 추정 사용이 95 %를 넘거나(`oom_risk`), `ha_may_violate` 규칙을 어긴다. |
| `insufficient`(부족) | 어떤 노드가 죽으면 켤 곳이 없는 HA VM이 있다(꺼진 채 두는 `state: stopped` VM은 세지 않는다). |

**메모리 넘침은 "못 켬"이 아니다.** 실제 HA 복구는 보통 메모리가 넘쳐도 VM을 켠다. 그래서 넘침은 `degraded`로 보이고, "시작 불가"는 노드 조건·hard 규칙·
전용 CPU·hugepages·NUMA·풀 접근·복제본·TPM으로 정말 안 되는 것뿐이다. "잔여 메모리"(`spare_mib`)는 가장 나쁜 단일 장애 뒤 받는 노드들의
`max(0, 쓸 수 있는 − 할당)` 합 — "이만큼의 HA VM을 더 놓아도 N+1"의 어림이다(조각남은 무시 — 정확한 답은 VM 더하기 시뮬레이션). 설정 `ha_reserve`가
있으면 그 예약이 지금 지켜지는지도 같이 보인다.

**웹.** HA 대비 탭: 판정 띠(칩·쉬운 말·남는 메모리·HA 예약), 계산한 때(오래됐으면 "오래된 결과"), 노드마다 한 줄(판정·HA VM·옮김·못 켬·넘치는 노드·
남는 메모리). 줄을 펼치면 그 노드의 장애를 한 단계 시뮬레이션해 VM → 옮겨 갈 곳(어기는 규칙·복제본 시점·켜지 않음), 못 켜는 VM과 까닭, 꺼진 채
남는 HA가 아닌 VM, 받는 노드의 메모리 할당 지금·뒤 막대(넘치면 빗금 "×1.3")를 보인다. 펼친 노드는 주소 `?node=`에 남는다. 노드 상세의 VM 탭
위 **이 노드 장애 시** 칸이 그 노드 줄이고 "용량 계획에서 상세 보기 →"가 그 줄을 펼쳐 연다.

**API.** `GET /api/v1/ha/readiness` → `{readiness?: {level, spare_mib, worst?, reserve?: {capacity_mib, reserve_mib, used_mib, ok},
nodes: [{node, name, level, ha_vms, moves, spare_mib, stranded[{vm, vm_name, from, from_name, reason, stays_stopped?}], broken_rules,
overcommitted_nodes, oom_risk_nodes, hidden_vms?}]}, computed_at?, stale}`. 리더가 아직 한 번도 계산하지 않았으면 `readiness`가 없고, 결과가 미리
고르는 간격의 세 배보다 오래됐으면 `stale: true`다. 리더가 복구하는 동안에는 대상 미리 고르기는 쉬지만 판정은 복구 틱 뒤의 자리로 계속 새로 센다(장애가
길어도 판정과 경보가 그 상태를 따라간다). 옛 리더면 409 `cluster_upgrading`.

## 시뮬레이션

단계를 차례로 쌓아 묻는다 — "노드를 하나 더한 뒤 VM 20개를 더하고 svc02가 죽으면?". 처음 상태는 지금 클러스터(같은 Raft 리비전)이고, 단계마다 그
사본을 고친 뒤 **지금 코드**(스케줄러·비우기 대상 고르기·HA 복구)를 부른다. 끝에 N+1을 다시 잰다.

```bash
orbivisorctl simulate fail svc02                         # 노드 장애(여럿이면 이어 적음)
orbivisorctl simulate fail --zone zone=rack-a            # 영역 장애: 그 레이블의 노드 모두
orbivisorctl simulate add-vms --count 20 --vcpus 4 --memory 8G --disk ceph:100G --ha-group web
orbivisorctl simulate add-node --like svc01 --count 2 --label zone=rack-b
orbivisorctl simulate drain svc03                        # 유지보수(비우기) 미리 보기
orbivisorctl simulate -f steps.yaml                      # 겹친 질문
orbivisorctl simulate fail svc02 --no-load               # 부하 점수 없이(완전히 결정적)
```

```yaml
# steps.yaml — 웹 "CLI로 보기"가 같은 모양을 만든다
- add_nodes: {"like":"svc01","count":1}
- add_vms: {"count":20,"vcpus":4,"memory_mib":8192,"disks":[{"pool":"ceph","size_bytes":107374182400}],"ha":{"group":"web"}}
- fail: {"nodes":["svc02"]}
```

| 단계 | 하는 일 | 결과 |
|---|---|---|
| `add_nodes {like, count, labels}` | `like` 노드(CPU·메모리·토폴로지·아키텍처·브리지·SDN·방화벽·펌웨어 능력·CPU 모델·HA 강제 차단)를 본뜬 가짜 노드 `sim-<like>-<n>`. 공유 풀만 따라온다. 위트니스는 본뜨지 못한다. | 더한 노드·CPU·메모리, 따라온 공유 풀 |
| `add_vms {count, vcpus, memory_mib, disks, ha, labels, cpu_policy, hugepages, gpus, placement}` | 가짜 VM `sim-vm-<n>`을 하나씩 스케줄러로 놓는다(앞 VM의 자리를 다음 VM이 센다). `gpus`·`placement`(노드 그룹)는 [GPU](gpu.md#vm에-gpu-주기) 청구와 같은 모양이다(수동 `device`는 400). HA VM은 `ha_reserve`도 본다. 디스크는 풀 프로비저닝에 더한다. | 놓은 노드, 못 놓은 VM과 까닭(`ha_capacity` = HA 예약 때문에 거절), 프로비저닝이 풀 전체를 넘는 풀 |
| `drain {node}` | 그 노드를 유지보수로 두고 비우기 Task와 같은 차례·대상 고르기로 옮긴다. 다음 단계는 그 노드가 없는 클러스터를 본다. | 옮김, 옮기지 못해 남는 VM과 까닭(비우기 Task가 남길 것과 같다) |
| `fail {nodes}` 또는 `{node_tag: "k=v"}` | 그 노드(들)가 죽는다 — HA 복구와 같은 함수. 여럿이면 노드 차례로, 앞 노드의 복구 자리를 뒤 노드가 센다. | 옮겨 갈 곳, 못 켜는 VM, 꺼진 채 남는 HA가 아닌 VM, 받는 노드의 뒤 상태 |

**웹.** 시뮬레이션 탭: 단추 넷(노드 장애·VM 더하기·노드 더하기·노드 비우기)으로 단계를 더하고 위·아래·빼기로 고친다(최대 16). "돌려 보기"는 단계마다
접는 결과와 "최종 상태의 N+1", 실제와 다를 수 있는 점(`warnings`)을 보인다. "CLI로 보기"는 같은 단계의 `simulate -f` 파일과 복사 단추다. 노드의 유지보수
대화상자("노드 비우기…")에는 **비우기 미리 보기**(어디로 옮기고 무엇이 남는지)가 붙는다.

**API.** `POST /api/v1/simulate {steps: [...], use_load: true, readiness: true}` → `{revision, scored, steps: [{add_nodes|add_vms|drain|fail: …}],
readiness?, capacity_after, warnings}`. 클러스터를 바꾸지 않지만(Raft 쓰기·Task 없음) 다른 `POST`처럼 감사 로그에 남는다. 한도: 단계 1~16, 더하는 VM 합
≤ 500, 노드 합 ≤ 32, VM 하나의 디스크 ≤ 16, 단계 하나의 레이블 ≤ 32(키 63자·값 256자), `fail`의 노드 이름 ≤ 128(넘으면 400), API 노드마다 동시에 2개
(429 `simulation_busy`), 30초(503 `simulation_timeout` — 뒤에서 돌던 계산은 다음 단계·VM 사이에서 멈춘다). 400: 모르는 노드·풀·HA 그룹, 레이블 모양,
위트니스를 본뜸. 같은 리비전에서 `use_load: false`로 두 번 물으면 같은 바이트다(가짜 id는 리비전·단계·순번에서 만든다). 볼 수 없는 VM은 장애의 `moves`·
`stranded`·`not_ha`, 비우기의 `moved`·`blocked`, 끝 판정의 `stranded`에서 빠지고 그 자리의 `hidden_vms`로 센다(시뮬레이션이 더한 `sim-vm-*`는 그대로).
남는 막힘 이유가 볼 수 없는 묶음 구성원을 말하면 이름 대신 "a VM you cannot see"로 적는다. 끝 판정의 노드는 리더의 N+1과 같다 — HA 상태를 낸 노드
모두(꺼진·유지보수 노드도). 그래서 단계 없이 물으면 HA 대비 탭과 같은 판정이다.

## 경보

조건 둘이 있고, 기본 안전 규칙으로 깔린다(모든 노드가 `capacity-forecast`를 알면 이미 기본 규칙이 깔린 클러스터에도 한 번 더해진다). 표와 옵션은
[클러스터 운영 — 알림](cluster.md#알림).

- `ha_capacity_insufficient {level: insufficient|degraded}`(기본 규칙 `default-ha-capacity-insufficient`, 300초 지속): 대상은 죽는 쪽 노드, 문구에 무엇이 왜
  못 켜지는지("If svc02 fails, 3 HA VMs cannot start (db1: …)"). 비우기·재시작 중 잠깐 모자란 것으로는 울리지 않는다.
- `capacity_runway {days: 30, resources}`(기본 규칙 `default-capacity-runway`): 80 % 구간 이른 끝이 `days`일 안이거나 이미 가득. 낮은 신뢰·자료 모자람·
  기준 없음은 울리지 않는다. 추세가 흔들리면(R² < 0.3) 지금 사용이 주의 선(80 %)을 넘었을 때만 울린다 — 시험·백업으로 오르내린 풀이
  18 %인데 "20일 뒤 가득"으로 울리지 않게. 대상 클러스터·노드·풀 — 웹 경보의 대상 링크는 용량 계획 화면이다. 예측에서 빠진 노드·풀의 경보, 그리고 노드가 빠진
  예측(클러스터 추세가 낮은 신뢰가 됨)의 클러스터 경보는 그대로 둔다(노드가 잠깐 답하지 않을 때마다 풀었다 다시 울리지 않게).

## 전원(DPM)

DPM(계획 93 — [에너지와 전원 관리](energy.md#dpm-모드와-설정))은 한가한 클러스터에서 노드 하나를 비워 대기로 끄고 필요하면 깨운다. 이 화면의 셈을 그대로 쓴다:

- **끄기 전 시뮬레이션.** 후보 노드를 [시뮬레이션](#시뮬레이션)의 비우기와 같은 함수로 비워 보고(못 옮기는 VM이 있으면 `unmovable_vm`), 그 끝 상태에서 **N+1을 다시
  잰다** — `ok`가 아니면(`ha_readiness`), HA 예약이 깨지면(`ha_reserve`), 남은 노드가 [오버커밋](#오버커밋할당-배율) 보통 입장에 들지 않으면(`overcommit`) 끄지 않는다.
  지금부터 `degraded`·`insufficient`인 클러스터는 아예 끄지 않는다.
- **대기 노드는 HA 대비에서 빠진다.** 대기 노드는 유지보수라 HA 대상·"잔여 메모리"에 없다. 그래서 대기 뒤 N+1이 `ok`가 아니게 되면(다른 노드가 죽거나 VM이 늘어)
  리더가 `ha_readiness` 까닭으로 대기 노드를 `ok`가 될 때까지 차례로 깨운다(노드마다 "깨우면 ok인가"를 시뮬레이션). 노드 장애도 곧 깨우기 신호다(`node_failure`).
  이 둘은 `recommend` 모드에서도 스스로 한다(설정 `auto_wake_for_ha`, 기본 켬). 깨어나는 데 걸리는 시간(깨우기 시험의 `secs`, 대개 몇 분) 동안은 N+1이 모자랄 수 있다.
- **자리 모자람.** VM 만들기·켜기가 자리 없음(`no_node`·HA 용량)으로 거절되면 리더가 5분 안에 대기 노드 하나를 깨운다 — 거절된 요청은 다시 해야 한다.
- **경보 `ha_capacity_insufficient`**(위)는 대기 중에도 그대로 본다 — DPM이 깨우는 동안 울릴 수 있다(기본 규칙은 5분 지속).

웹 **전원** 탭(`?tab=power` — 모든 노드가 `dpm`을 알 때만): 추천 카드("svc04 끄기"·"svc04 깨우기"·"되돌리기")와 **적용**(admin — 리더가 다시 확인,
낡았으면 "추천이 낡았습니다"), 마지막 판단(시각·클러스터 사용률·끄기를 멈춘 까닭), 전원 관리 설정이 있는 노드마다 단계·깨우기 시험·대기 수·아낌, 최근 행동.
설정은 **설정 › 일반 › 전원 관리(DPM)**의 미리 보기로 바꾸기 전에 본다. CLI `orbivisorctl dpm status|preview|apply`.

## 오버커밋(할당 배율)

**무엇인가.** 노드 하나가 VM에 내주는 vCPU·메모리의 상한이다. **할당 가능 = 물리 × 배율**이고 켜기로 된 VM(`spec.power: running` — 막 켜는
중 포함, 마이그레이션 중이면 원본·대상 둘 다)의 몫이 그 안이어야 새 켜기·옮겨 오기가 된다. 사용률(%)은 늘 물리 기준이다.
GPU VM은 vfio가 메모리를 모두 고정하므로 배율과 관계없이 그 VM의 메모리를 ×1.0(보통 메모리 − 이미 잡힌 몫)으로 센다 — 한도 설정이 없어도 본다([GPU](gpu.md#vm에-gpu-주기)).

| | 물리(분모) | 배율 범위 | 기본(새 클러스터) | VM 하나의 몫 |
|---|---|---|---|---|
| CPU | 공유 스레드 = 스레드 − 예약 − 전용 | ×1.0 ~ ×16.0 | ×4.0 | 공유 정책 VM의 vCPU(도는 VM은 스펙과 도는 수 중 큰 것), 전용 CPU VM은 0 |
| 메모리 | 보통 메모리 − [호스트 예약](#호스트-예약)(보통 메모리 = 노드 메모리 − hugepages 풀) | ×0.5 ~ ×1.5 | ×1.0 | 할당 메모리(핫플러그로 늘린 도는 크기 포함), hugepages VM은 0 |

값은 1 % 단위(`cpu_pct` 100~1600, `memory_pct` 50~150)로 저장하고 화면·CLI는 배수(×4.0)로 보인다. 전용 CPU·hugepages·예약 CPU는 오버커밋하지
않는다(제 자리를 정확히 센다).

**값의 근거.** OpenStack Nova는 `cpu_allocation_ratio`·`ram_allocation_ratio`를 오래 16.0·1.5로 두다가 Antelope(2023)에 **4.0·1.0**으로 내렸다 —
기본값은 이것을 따랐다. CPU 최대 ×16은 Nova의 옛 기본이자 ESXi의 코어당 vCPU 상한(32)의 절반이다. vSphere는 고정 비율 대신 DRS 고급 옵션
(`MaxVcpusPerClusterPct` 0~500 %, `MaxHostMemOvercommitPct`)과 HA 승인 제어로 **켜기를 막는다** — Orbivisor도 넘으면 켜기를 막는다. Proxmox VE는 비율이
없다(KSM·벌룬에 기대고, 넘치면 호스트 OOM). CPU가 넘치면 VM이 느려질 뿐 죽지 않지만, 메모리가 넘치면 커널이 VM을 죽인다.

**메모리 위험.** [메모리 회수](#메모리-회수)를 켜면 VM이 덜 쓰는 메모리를 보장 메모리까지 되찾지만, 모든 VM이 한꺼번에 메모리를 다 쓰면 되찾을 것이 없다. KSM은 부채널 때문에 기본으로 끈다. 그래서 메모리 ×1.0을 넘기려면 "넘치면 VM이 강제 종료될 수 있음"을 안다는
**명시 확인**이 있어야 하고 누가·언제·몇 %까지 확인했는지(`memory_ack`) 설정·감사 로그(`memory overcommit ×1.3 acknowledged by alice`)·설정 이력에
남는다. 확인한 %보다 더 올리면 다시 확인한다. 모두 ×1.0 이하로 내리면 확인이 지워진다. 호스트 OS·QEMU 몫은 배율이 아니라 [호스트 예약](#호스트-예약)이 남긴다.

**새 클러스터와 업그레이드한 클러스터.** 이 판으로 **새로 만든** 클러스터만 ×4.0·×1.0으로 시작한다(만들 때 한 번에 씀 — 설정 상태
`created_with_overcommit_defaults`). 업그레이드한 클러스터는 VM이 없어도 한도 없는 옛 동작 그대로이고, 설정 화면·홈 용량 카드가 "추천값을 넣고 미리 보기"를
권한다(닫을 수 있음). 사람이 끈 것(`overcommit: null`)은 다시 켜지지 않는다.

**어디서 막나(한도가 있을 때).** 모두 같은 셈 하나다.

- 만들기(켜진 채)·켜기: 자리가 있는 다른 노드를 고르고, 아무 데도 없으면 409 `no_node`(노드마다 까닭). 노드를 고정한 VM은 다른 노드로 켜고, 없으면
  409 `overcommit_cpu`·`overcommit_memory` — 웹은 "할당 가능한 vCPU가 모자랍니다(오버커밋 한도)…"처럼 쉬운 말로 보인다.
- 라이브 마이그레이션·vCPU·메모리 핫플러그·**도는 VM의 스펙 늘리기**(다음 껐다 켜기에 적용되는 것도)·껐다 켜기(그때 커질 크기): 409 `overcommit_*`.
  늘리지 않는 고치기는 넘친 노드에서도 받는다.
- 비우기·최적 배치·되돌아가기·권고 적용: 그 노드를 고르지 않는다. 비우기가 남긴 VM의 까닭은 "가장 여유 있는 노드"를 적는다(hard affinity 묶음은 합).
- 복제·복원·템플릿 배포 켜기, DR 실행의 켜기: 같은 길로 실패하고 까닭이 남는다. VMware 이전과 `/vm-checks`는 막지 않고 경고(`overcommit`)만 — 꺼진 채
  들여오므로 켤 때 막힌다.
- HA 용량 예약(`ha_reserve`)은 할당 가능 메모리 기준으로 센다.

**HA 비상 천장.** 죽은 노드의 HA VM을 다시 켤 때는 장애 중이므로 설정 비율보다 넓게 본다: **CPU는 ×16.0까지**(느리게라도 켜짐이 안 켜짐보다 낫다),
**메모리는 max(설정, ×1.0)까지** — 비상이 스스로 물리를 넘기지는 않되, 위험을 확인해 ×1.3을 쓰는 클러스터는 평소처럼 ×1.3까지. 들지 않는 VM은
"시작 불가"가고 까닭은 `no node has memory room even for a failover restart; most room: …`. 꺼진 채 두는 HA VM(`state: stopped`)은 자리를 잡지 않으므로
한도를 보지 않고 옮긴다. HA 대비(N+1)·`POST /simulate`·`ha_capacity_insufficient` 경보·미리 보기가 같은 함수라 장애 **전에** 같은 답이 보인다. 한도가
없으면 지금처럼 메모리가 넘쳐도 켠다.

**비율을 낮추기.** 지금 할당 아래로 낮춰도 받는다 — 도는 VM은 옮기지도 끄지도 않고 새 켜기·옮겨 오기만 막는다. 그 노드는 홈·노드 표에 "초과"
꼬리표, 용량 응답 `limits.over_cpu`·`over_memory`, 경보 조건 `overcommit_exceeded {resource: cpu|memory|any}`(기본 규칙 `default-overcommit-exceeded`,
warning, 5분 — 온라인 노드만, 내려간 노드는 노드 경보가 알린다)로 보인다. 초과 노드에서 VM을 빼내지는 않는다.

**미리 보기.** 저장하기 전에 `POST /overcommit/preview`(읽기 전용, viewer도 됨)가 노드마다 할당 가능 지금 → 제안, 바로 초과가 되는 노드, 더는 켜지
못하는 꺼진 VM(볼 수 없는 VM은 수만), HA N+1 지금 → 제안을 보인다. 웹 설정의 저장 막대("할당 가능 vCPU 24 → 96 · 바로 초과가 되는 노드 없음 · HA N+1
그대로")와 노드 배율 대화상자의 한 줄이 이것이다. 같은 클러스터 리비전·같은 제안은 5초 동안 다시 셈하지 않고, 한 사람이 셈하는 동안 그 사람의 다른
미리 보기는 429 `busy`다(웹은 잠시 뒤 다시 묻는다). 지운 노드에 남은 덮어쓰기는 무시한다.

**화면.** 설정 › 일반 › **오버커밋(할당 배율)**: 한도 켜고 끄기, CPU·메모리 배율, 메모리 위험 확인 체크(배율을 바꾸면 다시 체크), 노드별 덮어쓰기 목록.
노드 상세 ⋯ **노드 배율**: 이 노드만의 값(빈 칸 = 클러스터 값). 홈 노드 카드·노드 표: **할당 3 / 32 vCPU · 물리 8 × 4배**(덮어쓴 노드는 "물리 8 ·
이 노드 8배"), 꺼진 VM까지 더한 "만든 VM 전체"가 넘으면 "모두 켜면 넘음"(노드에 놓인 VM만 센다 — 노드를 정하지 않은 꺼진 VM은 켤 때 노드가 정해진다).
용량 예측·시뮬레이션 탭의 비율 기본값도 설정 값이다.

**CLI.**

```bash
orbivisorctl settings set overcommit.cpu=4 overcommit.memory=1.0     # 켜기·바꾸기(소수 둘째 자리까지 — 더 잘게 주면 거절)
orbivisorctl settings set overcommit.memory=1.3 --acknowledge-memory-risk
orbivisorctl settings set overcommit=off                              # 한도 없음(옛 동작)
orbivisorctl node overcommit svc02 --cpu 8                            # 노드 덮어쓰기(--memory, --reset)
orbivisorctl overcommit preview --cpu 2                               # 노드 표: 할당 / 할당 가능 지금 → 제안, 초과
orbivisorctl capacity                                                 # svc01: vCPU allocated 3 / 32 (8 threads × 4.0, cluster); …
orbivisorctl alert rule create … --condition overcommit_exceeded
```

선언형(`kind: Settings`)·Terraform은 `overcommit` 칸을 그대로 담는다. 메모리를 지금 확인한 %보다 올리는 적용은 문서에 주석
`orbivisor.io/acknowledge-memory-risk: "true"`가 있어야 하고(이력 되돌리기는 요청의 `acknowledge_memory_risk: true`), 없으면 그 단계가
`memory_risk_unacknowledged`로 막힌다 — 매니페스트에 적힌 `memory_ack`은 확인이 아니다.

**섞인 판.** 설정 쓰기와 미리 보기는 모든 노드가 기능 `overcommit`을 알 때만(409 `cluster_upgrading`). 설정을 쓴 뒤 앞 판으로 내려 깔기는 지원하지
않는다 — `overcommit=off`와 `default-overcommit-exceeded` 규칙 지우기 뒤에는 된다. 설정이 없는 클러스터의 결정(배치·막음·HA·최적 배치·비우기)은 이 판
앞과 같다(동치 시험 — 무작위 클러스터 200개의 결정 26,000여 줄). 응답에는 선택 칸(`limits`·`overcommit_suggested`·`ratio_source` 등)이 더해진다.

## 메모리 회수

**무엇인가.** 노드의 메모리가 부족해지기 전에 VM이 덜 쓰는 메모리를 노드가 되찾는다(계획 188). 새로 만든
클러스터는 켜져 있고, 업그레이드한 클러스터는 꺼져 있다. 모든 노드가 기능 `memory-reclaim`을 알 때만 켤 수 있다(409 `cluster_upgrading`).

- **언제.** 노드의 사용 가능한 메모리가 15 % 아래로 내려가면 시작하고 20 %가 되면 멈춘다.
- **어떻게.** 먼저 오래 쓰지 않은 메모리를 커널이 압축하거나(zswap) 노드 스왑으로 내린다. 그것으로 모자란 만큼만 게스트가 여유 있다고 알린
  메모리를 벌룬(virtio-balloon)으로 되찾고, 게스트나 노드에 여유가 생기면 돌려준다. 벌룬은 장치를 달고 켠 VM에만 쓰므로, 이미 돌던 VM은 껐다 켠
  뒤부터다.
- **보장 메모리.** VM마다 되찾지 않는 크기(`memory_guarantee_mib`)다. 비우면 메모리의 50 %, 메모리와 같으면 되찾지 않는다. 도는 VM에도 바로 적용된다. 한 노드의 보장 메모리 합은 VM에 줄 수 있는 메모리를 넘지 못한다. HA 비상 복구만은 이 합을 보지 않고 VM을 먼저 켠다.
- **되찾지 않는 VM.** 컨테이너, GPU·Huge Page·기밀·무중단 이중화·전용 CPU VM. 암호화 디스크나 vTPM이 있는 VM은 메모리가 노드 디스크에 남지
  않도록 벌룬으로만 되찾는다.

```bash
orbivisorctl settings set memory_reclaim=on                # 끄기: memory_reclaim=off
orbivisorctl vm set web --memory-guarantee 3072            # 3 GiB까지는 되찾지 않음
orbivisorctl vm set web --no-memory-guarantee              # 기본(50 %)으로
```

웹은 설정 › 리소스의 "메모리 회수"와 VM 수정 화면의 "보장 메모리 (MiB)" 칸이다. VM 지표의 "현재:" 줄에 압축된 메모리·스왑된 메모리·벌룬으로 회수·
되읽기가 보이고, 되읽기가 10 MiB/초를 5분 넘게 유지하면 기본 경보 `default-vm-memory-refault`가 울린다 — 보장 메모리를 높이거나 VM을 옮긴다.
노드의 메모리 사용이 1분 넘게 93 %를 넘으면 `default-node-memory-low`가 울린다. 스왑이 없는 노드는 압축을 쓰지 못해 벌룬으로만 되찾는다.

## 호스트 예약

**무엇인가.** 노드 메모리 가운데 VM에 주지 않고 호스트 OS·orbivisord(Raft·HA 리스·API)·sanlock·QEMU 덧몫(페이지 표·장치 버퍼)으로 남기는 몫이다.
예약이 없으면 스케줄러가 노드 메모리를 VM으로 다 채울 수 있고, 그러면 호스트가 메모리 부족에 빠져 orbivisord가 늦거나 죽어 HA 리스를 놓치고 노드가
펜싱된다. VM에 줄 수 있는 메모리 = **노드 메모리 − hugepages 풀 − 호스트 예약**이고 오버커밋 배율은 그 뒤에 곱한다.

**자동(기본).** 노드마다 **min(1 GiB + 노드 메모리의 5 %, 8 GiB, 노드 메모리의 25 %)** — 8 GiB 노드 1.4 GiB, 16 GiB 1.8 GiB, 64 GiB 4.2 GiB,
140 GiB부터 8 GiB. 1 GiB는 호스트와 Orbivisor 데몬 몫, 5 %는 VM 수와 함께 느는 QEMU 덧몫이다(VMware ESXi의 시스템 예약과 VM별 오버헤드, Kubernetes
kubelet의 단계별 예약과 같은 생각 — OpenStack Nova의 기본 `reserved_host_memory_mb` 512 MiB는 큰 노드에 모자라다). 25 % 상한은 작은 시험 노드에서 VM
자리가 없어지지 않게 한다.

**노드마다 정하기.** 노드 설정 `host_resources.reserved_memory_mib`(MiB, 0이면 남기지 않음, 빼면 자동)다. VM에 512 MiB는 남아야 한다(넘으면 **400**
`invalid_host_resources`). 바꾸는 권한은 노드 설정과 같은 루트 `cluster.admin`이고 감사 설명에 남는다(`node set n1 host_resources reserved_memory=4096MiB`).
메모리만 바꿀 때는 NUMA 토폴로지가 없어도 된다. 웹은 노드 상세 › NUMA 토폴로지 › **호스트 리소스 설정**의 "호스트 예약 메모리(MiB)" 칸(비우면 자동)이다.

```bash
orbivisorctl node resources svc01 --reserved-memory 4096   # 4 GiB
orbivisorctl node resources svc01 --reserved-memory auto   # 자동으로(칸을 뺀다)
orbivisorctl node resources svc01                          # reserved_memory=4096MiB(정하지 않았으면 보이지 않음 — 자동)
```

**어디에 걸리나.** 셈 하나(`overcommit::host_reserve`)를 스케줄러·HA 대비·시뮬레이션·예측(할당 메모리의 기준)·`GET /capacity`·진단이 모두 쓴다.
오버커밋 한도가 있으면(새 클러스터의 기본) 켜기·옮겨 오기·늘리기가 예약을 넘지 못하고 까닭은 `overcommit_memory`(`… ((16384 MiB normal memory − 1843 MiB
host reserve) × 1.0) …`)다. HA 비상 천장도 예약은 넘지 않는다. 한도가 없으면(업그레이드한 클러스터의 옛 동작) 켜기는 지금처럼 막지 않지만 라이브
마이그레이션·메모리 핫플러그(`no_capacity`, `… (after its 1843 MiB host reserve) …`)·HA 용량 예약·균형 조정은 예약을 뺀 메모리로 센다 — 예약을 켜기에도
걸려면 오버커밋 한도를 켠다. **도는 VM은 끄지도 옮기지도 않는다**: 예약을 늘려 넘친 노드는 새 켜기·옮겨 오기만 막고, 홈 자세히 판의 메모리 칸이
"호스트 예약 1.8 GiB(자동) — VM에 줄 수 있는 메모리 14.2 GiB"와 넘치면 경고를 보인다. 한도 줄은 "물리 16 GiB − 호스트 예약 1.8 GiB × 1배"다.

**데몬 보호(systemd).** 패키지의 `orbivisord.service`는 `OOMScoreAdjust=-900`(메모리가 모자라면 커널이 데몬 대신 VM을 고름 — QEMU는 데몬이 띄울 때 0으로
되돌린다), `CPUWeight=1000`(VM 스코프는 기본 100 — CPU가 붐벼도 데몬이 먼저 돈다), `MemoryMin=256M`·`MemoryLow=512M`(데몬 메모리를 회수에서 지킴)을
둔다. 패키지를 올리면 postinst가 `daemon-reload` 뒤 다시 시작한다. 패키지 없이 바이너리만 바꿔 까는 노드는 유닛 파일도 바꾸고 `systemctl daemon-reload`를 한다. 이 값들은 VM이 자기 스코프에서 도는 것(`[hypervisor] systemd_scope`, 리눅스 기본 켜짐)을
전제한다 — 끄면 QEMU가 데몬 유닛 안에 남아 `CPUWeight`·`MemoryMin`을 함께 나눠 데몬 보호가 약해진다.

**예약 CPU.** 메모리와 달리 CPU 예약(`reserved_cpus`)은 기본이 없다 — 예약 CPU는 orbivisord를 그 CPU에 묶고 공유 CPU에서 빼므로 작은 노드(CPU 2개)에서는
절반을 잃는다. 대신 위의 `CPUWeight`가 붐빌 때 데몬을 먼저 돌린다. CPU가 4개 이상인 노드에 예약 CPU가 없으면 NUMA 토폴로지 칸이 코어 하나(형제 스레드
포함)를 예약하라고 권한다([호스트 준비](cluster.md#호스트-준비-예약전용-cpu와-hugepages)).

**섞인 판.** 노드 설정에 이 칸을 쓰는 것은 모든 노드가 기능 `host-reserve`를 알 때만이다(409 `cluster_upgrading` — 옛 노드는 이 칸이 든 노드 설정을
풀지 못한다). 지우기(자동으로)는 늘 된다. 자동 예약 셈은 기능과 관계없이 새 판 노드에 늘 걸린다 — 올리는 동안 옛 판이 리더면 옛 셈(예약 없음)이다.
실제 굶김 시험 절차는 `scripts/starvation-lab.py`(CPU 바쁜 고리 + 메모리 한계 가까이 잡기 동안 데몬·리스·API를 잼)다.

## 한계

- **할당·프로비저닝 추세는 배포한 날부터.** 그 전 할당 vCPU·메모리 할당·풀 프로비저닝은 기록되지 않았다(실제 사용은 1년치 그대로). 할당·프로비저닝은
  기존 기록 파일과 따로 `{data_dir}/metrics/alloc/`(`node.rrd`, `vm/{id}.rrd`, `pool/{id}.rrd`)에 쌓인다 — 앞 판으로 내려 깔아도 기존 기록 파일은 그대로
  읽히고(데이터 형식 번호는 그대로) `alloc/`만 쉬다가 다시 올리면 이어진다. VM을 옮기면 할당 기록도 새 주인에 밀어 넘기되, 새 주인이 이 판(`capacity-forecast`)일
  때만이다(앞 판 노드로 옮긴 VM의 할당 기록은 옛 주인에 남았다가 그 노드가 올라오면 넘어간다).
- **지운 VM의 과거 수요는 클러스터 수요에서 사라진다.** 지운 VM의 기록 파일도 지우므로 추세가 조금 완만하게 보일 수 있다.
- **직선만.** 계절(요일·월말) 무늬·사건은 모른다 — 창을 주 단위로 잡고 하루 중 가장 바쁜 값을 써서 요일 무늬를 줄일 뿐이다. 기준(가득)은 지금 용량이다 —
  노드를 더하는 계획은 시뮬레이션으로 본다. IOPS·망 대역은 예측하지 않는다.
- **시뮬레이션은 클러스터 상태(Raft) 기준이다.** 실제 복구의 대상 조건은 리스(`ready`)·HA 검사 거르기·끄는 중 노드이지만 시뮬레이션은 Raft의 `online`·HA
  가능·유지보수 아님·종료 표시 없음을 본다(지금 실패 중인 HA 검사가 있으면 `warnings`에 적는다). 동시 시작 상한(`ha_start_concurrency`)은 시간만 바꾸고 자리는
  바꾸지 않아 셈하지 않는다. 부하 점수는 리더의 지금 부하라 시간이 지나면 순서가 바뀔 수 있다 — 결정적인 답은 `use_load: false`(`--no-load`).
- **가짜 노드는 공유 풀만 따라온다.** 로컬 풀 디스크 VM은 가짜 노드로 옮기지 못한다.
- **N+2 이상은 묻을 때만.** 리더가 상시 재는 것은 단일 노드 장애(N+1)뿐이다. 둘 이상은 `simulate fail a b`나 영역 장애로 묻는다.
- **추정 사용**(`oom_risk`)은 받는 노드의 지금 사용(hugepages 풀 예약은 뺌) + 옮겨 오는 VM의 지금 RSS(모르면 할당)를 보통 메모리와 견준다. 노드 부하를
  모르면 없다.
- 옛 노드가 섞이면(`capacity-forecast`를 모름) 셋 다 409다. 기본 규칙이 깔린 뒤 노드 하나를 앞 판으로 내려 깔면 그 노드는 새 조건을 풀지 못한다(계획 79와 같은 성질).
