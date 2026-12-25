# 용량 예측과 HA 시뮬레이션 — "언제 가득 차나"·"노드 X가 죽으면?"·"이것을 더하면?" (설계)

상위 설계: 계획 60 지표 기록(RRD 네 층)·경보, 계획 50 배치 규칙과 HA 정책, 계획 51 빠른 HA(미리 고르기), 계획 53 최적 배치(부하 점수), 계획 55 로컬 디스크 HA,
계획 64 NUMA·전용 CPU·hugepages, 계획 75 `GET /capacity`, 계획 80 대시보드(노드 카드·VM별 사용·`UsageMeter`·스파크라인).

로드맵(2026-11-25 차별화 분석): "capacity forecast + 'what if node X fails' HA simulation". VMware는 vROps(따로 파는 제품)의 용량 계획·What-If로, Proxmox VE는
없다(지표 그래프와 HA 그룹뿐). Orbivisor는 1년 지표 기록과 리더가 10초마다 "노드마다 그 노드가 죽으면 HA VM을 어디로" 미리 고르는 계산까지 이미 있지만
**사람에게 보이지 않는다** — 계산은 복구 때 쓰고 버린다.

목표: (1) 클러스터·노드·풀마다 CPU·메모리·스토리지(실제·프로비전)의 추세와 "언제 주의(80 %)·가득(100 %)이 되나"를 신뢰 구간과 함께, 설명할 수 있는 방법으로
보이고, (2) "노드 X(여럿·영역)가 죽으면" **실제 HA 복구 코드와 같은 함수로** 어느 VM이 어디로 가고 무엇이 못 켜지며 무엇이 넘치는지 보이고, N+1 여유를 늘 재서
모자라면 경보하며, (3) "VM n개를 더하면·노드를 더하면·노드를 빼면(유지보수)"을 같은 방식으로 미리 돌려 본다.

## 1. 지금 있는 것(조사 2026-12-01)

- **지표 기록**(`orbivisord/src/metrics/{rrd,history,store,sampler}.rs`, 형식 `orbivisor-types/src/metrics.rs`): 시리즈(노드·VM·풀)마다 고정 크기 RRD 파일
  (`{data_dir}/metrics/node.rrd`, `vm/{id}.rrd`, `pool/{id}.rrd`)에 네 층 — `Raw5s`(5초×720=1시간), `Min1`(1분×1440=1일), `Min30`(30분×336=7일),
  `Hour6`(6시간×1460=**1년**). 거친 층 칸은 `[AVG][MAX][MIN]`. 칸 목록은 머리에 있고 칸을 더하면 `Rrd::open`이 옮긴다(`Opened::Migrated` — 같은 칸 남고
  새 칸 NaN). 칸: 노드 `cpu`(%)·`mem_used`·`mem_total`·`disk_*`·`net_*`·`fs_used`·`fs_total`(MiB), VM `cpu`(vCPU 대비 %)·`mem_rss`·디스크·IOPS·망,
  풀 `pool_used`·`pool_total`(MiB, 그 노드가 잰 `PoolLevels`를 분마다 기록). **할당(vCPU·메모리)과 프로비전(볼륨 크기 합)은 기록하지 않는다** — 지금 값만 있다.
- 기록은 노드 로컬이다: 노드 기록은 그 노드, VM 기록은 VM의 주인 노드(옮기면 `PushMetricsHistory`로 새 주인에 밀어 넘김, 지운 VM은 파일도 지움), 풀 기록은
  풀이 `ready`인 노드마다(읽을 때 한 노드에 묻는다). 조회 `GET /{nodes|vms|storage-pools}/{key}/metrics/history?range=|from=&until=&points=`(최대 366일·1000점),
  클러스터 모으기 `GET /metrics/cluster`(peer 범위 `Digest` — 노드 열 AVG 합 `cluster_sum`, 10초 캐시)(`orbivisor-api/src/metrics_history.rs`).
- **용량**(`GET /capacity`, `orbivisor-api/src/dashboard.rs` → 순수 `orbivisor_types::capacity::build`): 노드마다 CPU(스레드·예약·전용·vCPU 할당·실행·공유·
  오버커밋·1분 사용률), 메모리(총·hugepages 예약·할당·사용·오버커밋), NUMA 노드별, 로컬 풀(총·사용·프로비전·볼륨 수), 공유 풀, 합. 루트 `cluster.read`,
  기능 `operator-dashboard`. 서버에 vCPU 오버커밋 한도 설정은 없고 웹 상수 `CPU_OVERCOMMIT_LIMIT = 4`(`web/src/physical/capacity.ts`)가 "정상" 선이다.
- **배치**(`orbivisor-api/src/{scheduler,placement,score}.rs`): `Inventory`(노드·VM·볼륨·풀·네트워크·규칙·HA 그룹·CPU 카탈로그·기준·숨김)를 Raft에서 읽고,
  노드 조건 `fits`(위트니스·온라인·유지보수·종료 중·HA 펜싱·아키텍처·풀 접근·브리지·SDN·physnet·방화벽·QoS·TPM·Secure Boot·CPU 모델·**전용 CPU·hugepages·NUMA**
  `numa_fits(…, assign)`), hard 규칙 `hard_violations`, 순서 `placement::compare`(HA 그룹 우선순위 → soft 벌점 → 부하 점수 → 남은 메모리 → id). `Assign`이
  "이 VM은 이 노드에 있다고 친다"를 덮어써 한 회차 안의 앞 결정을 다음 결정이 센다. **보통 메모리는 노드 조건이 아니다**: 처음 놓기·HA 복구는 메모리가
  넘쳐도 놓고(남은 메모리는 순서에만), 비우기(`tasks/drain.rs` `pick_target`)와 균형 조정(`balance::target_ok`)만 미할당 메모리를 막는 조건으로 본다.
- **HA**(`orbivisor-api/src/ha.rs`): 리더가 `plan_every`(10초)마다 `plan()` — HA 가능 노드마다 "그 노드가 지금 죽으면" 그 노드의 VM을 자리에서 빼고(`Assign::unplace`)
  옮길 VM을 복구 순서(`ha.priority` 큰 것 → 이름)로 `pick`해 앞 VM의 자리를 다음 VM에 센다. 결과(`Plans{targets}`)는 복구 때 대상이 아직 맞으면 쓰고, 아니면
  `recovery_pick`(TPM 사본 노드만·꺼진 채 두는 VM은 복제본 쓰지 않음)으로 다시 고른다. **놓지 못한 VM(`Pick::NoNode`·`Blocked`)은 `continue`로 버린다** —
  아무도 모른다. 대상은 `ready`(리스가 `fence_after`보다 새로움)·HA 검사 거르기(`Health::blocks`)·끄는 중 노드 빼기. 여러 노드가 죽으면 노드 차례로
  `recover_node`가 돌고 각자 새 `Inventory`를 읽으므로 앞 노드의 복구가 뒤 노드에 보인다. `ha_reserve`(가장 큰 노드 N대 또는 P %)는 HA VM **시작** 때만 메모리
  합으로 본다(`scheduler::ha_capacity` → 409 `ha_capacity`) — 조합·규칙은 보지 않는다.
- **HA 그룹**(`HaGroupSpec{nodes[{node, priority}], restricted, nofailback}`)·배치 규칙(`RuleKind` 8가지, `vm_tag`·`node_tag` — 노드 레이블 예 `zone=rack-a`,
  `ha_may_violate`)·`VmHa{state, group, priority, max_restart, max_relocate}`. 영역(장애 영역)은 노드 레이블로 표현한다(계획 70 지도의 판).
- **경보**(`orbivisor-api/src/alerts/engine.rs`, 조건 `orbivisor_types::alert::AlertCondition`): 노드 경보(지표·풀 사용률 `pool_usage{percent}` …)와 리더 경보(오프라인·
  SDN·DR·링크·`node_joined` …), `for_secs`·`repeat_secs`, 대상 없는 규칙(계획 79), 기본 안전 규칙 설치(설정 `status.alerts.defaults_installed`).
- **웹**(계획 80): 대시보드 위젯 목록 `web/src/dashboard/layout.ts`(`summary`·`nodes`·`vmUsage`·`alerts`·`tasks`·`map`·`pools`·`clusterCharts`·`favorites`,
  프리셋 `operator`·`capacity`·`minimal`), `UsageMeter`(값마다 한 줄, 주의 0.8·위험 0.95, 넘침 빗금·"×1.5"), `Sparkline`(SVG 경로, `--chart-cpu/mem/io`),
  긴 기간 차트 `charts/TimeChart`(uPlot, 늦게 받는 조각). 메뉴 인프라 › 가용성(HA 그룹·HA 검사·배치 규칙·최적 배치).

## 2. 고른 것과 견준 길

- **예측 방법: 일 단위 값에 최소제곱 직선 + 예측 구간(채택) vs Holt-Winters·ARIMA·Prophet vs Theil-Sen.** 용량 결정은 "몇 주 뒤냐 몇 달 뒤냐"의 크기가 중요하지,
  요일 무늬를 맞추는 것이 아니다. 계절 모형은 계절 두 번 넘는 자료(주 무늬면 몇 주, 연 무늬면 2년 — 기록은 1년뿐)와 맞춤 변수가 필요하고, 결과를 "왜 이 날짜냐"로
  설명하기 어렵다. 직선은 "하루에 평균 +1.2 GiB씩 늘어 왔고 이대로면 3월 14일(빠르면 3월 2일, 늦으면 4월 1일)"로 한 줄에 설명되고 운영자가 손으로 검산할 수 있다.
  주 무늬는 **창을 주 단위(14·28·56·91일)로** 잡고 **하루 대표값**을 써서 지운다. Theil-Sen(기울기 중앙값)은 튀는 값에 강하지만 구간 셈이 복잡하고 설명이 한 단계
  늘어 고르지 않는다 — 튀는 날은 결정 계수(R²)와 "추세가 흔들림" 표시로 드러낸다.
- **하루 대표값: 하루 4칸(6시간) 가운데 가장 큰 값(채택) vs 평균.** 가득 참은 바쁜 때 일어난다. 사용(CPU·메모리 RSS)은 "하루 중 가장 바쁜 6시간의 평균"(6시간 칸
  AVG의 최대 — 1분 튐에 흔들리지 않음), 수준값(할당·프로비전)은 6시간 칸 MAX의 최대(풀 사용·데이터 파일 시스템도 처음에는
  MAX였으나 2026-12-25에 AVG로 바꿈 — 시험 빌드가 몇 분 채운 디스크가 25 %인데 "6일 뒤 가득"으로 울렸다). 4칸 중 2칸 이상 모르면 그날은 뺀다(0으로 채우지 않는다).
- **자료 출처: 지금 RRD `Hour6` 층 그대로(채택) vs 일 단위 다운샘플 저장을 새로.** `Hour6`이 이미 1년(1460칸)을 AVG·MAX·MIN으로 들고 있어 가장 긴 창(91일)의
  네 배다. 새 저장은 만들지 않는다. 모자란 것은 **할당·프로비전이 기록되지 않는 것**뿐이라 RRD에 칸을 더한다(§3.1 — 파일 옮기기는 이미 있다).
- **클러스터 수요: VM 시리즈의 합(채택) vs 노드 시리즈의 합.** 노드 열을 더하면 노드를 지운 날 그 노드의 과거가 통째로 빠져(지운 노드는 묻지 못한다) 옮겨 온 VM 때문에
  가짜 증가 추세가 생긴다. VM 기록은 VM을 따라 주인 노드로 옮겨 가므로 노드를 더하고 빼거나 균형 조정이 옮겨도 VM 합은 계단이 없다. 그래서 클러스터 CPU·메모리
  수요는 "VM 수요의 합 + 노드마다 호스트 몫(지금 값, 상수)"이다. 꺼진 VM은 점이 없어 0이다(실제로 쓰지 않으니 맞다). 지운 VM의 과거는 사라진다(줄어든 수요를
  과거에서도 빼는 셈 — 추세가 조금 완만하게 보인다, 문서에 적음). 노드·풀 단위는 그 노드·풀의 시리즈 그대로다(노드 단위는 옮기기 계단이 있을 수 있어
  "결정은 클러스터·풀 기준"으로 안내).
- **HA 시뮬레이션: 복구 코드의 핵심을 순수 함수로 떼어 복구·미리 고르기·시뮬레이션이 같이 부름(채택) vs 시뮬레이션용 따로 셈.** 따로 흉내 내면 규칙이 하나 늘 때마다
  어긋난다(계획 64 NUMA·계획 59 TPM·계획 55 복제본이 그랬듯 조건은 계속 는다). `ha::plan()`이 이미 "노드가 죽으면"을 계산하므로 그 몸통을
  `failure_outcome(inv, failed, eligible, scorer)`로 떼고 **`recovery_pick`**(복구가 실제로 쓰는 최종 판단)을 쓰게 한다. 시뮬레이션은 `Inventory`의 **사본을 고쳐**
  (죽은 노드 오프라인, 가짜 노드·VM 더하기, 유지보수 표시) 같은 함수를 부른다 — 입력만 다르고 코드는 하나다.
- **N+1 점수: 리더의 미리 고르기 결과를 그대로 보임(채택) vs API가 요청마다 N번 시뮬레이션.** 리더가 이미 10초마다 노드 수만큼 계산한다. 버리던 "못 놓은 VM"과
  넘침을 결과에 남기면 N+1 판정은 공짜다. 요청마다 다시 돌리면 큰 클러스터에서 무겁다. 리더의 결과는 `ReadPlacement`(최적 배치 상태 RPC)에 실어 어느 노드의
  API에서도 읽는다.
- **메모리 넘침: 막지 않고 보임(채택).** 실제 HA 복구는 보통 메모리가 넘쳐도 켠다(§1). 시뮬레이션이 "못 켬"이라 하면 거짓이다. 그래서 결과는 **놓는 곳**(실제와 같음)과
  **놓은 뒤 노드 상태**(할당 ÷ 쓸 수 있는 메모리, 지금 사용 + 옮겨 온 VM의 RSS 추정)를 따로 보이고, 할당이 넘치면 `overcommitted`, 추정 사용이 넘치면 `oom_risk`로
  표시한다. "못 켬"은 노드 조건·hard 규칙·전용 CPU·hugepages·NUMA·풀 접근·복제본·TPM으로 정말 안 되는 것뿐이다.
- **"이것을 더하면?": 단계 목록 하나(채택) vs 끝점마다 따로.** "노드 하나 더하고 VM 20개 더한 뒤 svc02가 죽으면?"처럼 겹쳐 묻는 것이 실제 질문이라 `POST /simulate`
  하나가 `steps`(차례대로 적용)를 받고 끝에 N+1을 다시 잰다.

## 3. 서버

### 3.1 기록 칸 더하기 (계획 60 RRD, 형식 버전 그대로 — 따로 둔 파일)

| 시리즈 | 새 파일(새 칸) | 값(분마다 기록할 때 Raft에서 셈) |
|---|---|---|
| 노드 | `alloc/node.rrd`(`vcpus_alloc`, `mem_alloc` MiB) | 이 노드에 자리 잡은 공유 CPU VM의 vCPU(`capacity::build`의 `vcpus_shared`)·hugepages를 쓰지 않는 VM의 `hotplug::allocated_memory_mib` 합 — 예측 기준과 같은 몫(리뷰 1) |
| VM | `alloc/vm/{id}.rrd`(`vcpus_alloc`, `mem_alloc` MiB) | 이 노드에서 도는 동안 그 VM의 vCPU·할당 메모리(꺼지면 점 없음 = 0) |
| 풀 | `alloc/pool/{id}.rrd`(`pool_prov` MiB) | 그 풀 볼륨 `size` 합(공유 풀은 노드마다 같은 값) |

- `MetricField`에 `VcpusAlloc`·`MemAlloc`·`PoolProv`, 새 시리즈 종류 `NodeAlloc`·`VmAlloc`·`PoolProv`(칸 `ALLOC_FIELDS`·`PROV_FIELDS`). 기존
  `node.rrd`·`vm/{id}.rrd`·`pool/{id}.rrd`의 칸 목록(`NODE_FIELDS`·`VM_FIELDS`·`POOL_FIELDS`)은 **계획 80 그대로**다. 처음에는 기존 파일 뒤에 칸을 붙였으나
  (리뷰 1 전) 앞 판은 모르는 칸 id(15~17)가 든 머리를 깨진 것으로 보고 파일을 옆으로 옮기므로 되돌리면 기록을 잃었다 — 그래서 따로 둔다. 앞 판은
  `alloc/`을 보지 않는다(파일 찾기·정리는 `vm/`·`pool/`만).
- 5초 점(`NodeSample`·`VmSample`)은 바꾸지 않고 `History::flush`가 같은 시각으로 할당 파일에 쓴다(Raft를 읽지 못하면 쓰지 않음). 과거 할당은 모른다(업그레이드한
  날부터 쌓임, §3.2 자료 모자람). 조회(`Node`·`Vm`·`Pool` 범위)는 곁의 할당 파일 열을 붙여 낸다 — 열 이름은 snake_case 그대로(`vcpus_alloc`…), 옛 노드 답에는
  열이 없다.
- VM을 옮기면 할당 파일도 `PushMetricsHistory`로 밀어 넘긴다(받는 쪽은 머리의 종류로 가른다). 다만 새 주인이 `capacity-forecast`를 알 때만이다 — 앞 판은 종류
  코드를 몰라 거절한다. 지운 VM·풀의 할당 파일은 기록 파일과 같은 규칙으로 지운다.

### 3.2 예측 계산 (순수, `orbivisor-types/src/forecast.rs`)

```
fold_daily(cells: &[Hour6Cell], kind: Usage|Level) -> Vec<Day{day, value: Option<f64>}>   // UTC 날, 4칸 중 3칸 이상 알아야 값
fit(days, capacity, now, window_days, horizon_cap_days) -> Trend
Trend {
  status: ok | low_confidence | insufficient_data | no_growth | already_full | beyond_horizon,
  current, capacity, unit,                 // 지금 하루 값과 기준(가득) 값
  slope_per_day, r2, days_used, days_missing,
  warn_at?, full_at?,                      // 80 %·100 %에 닿는 날(직선)
  full_range?: {early, late?},             // 예측 구간(위 끝이 먼저 닿는 날 ~ 아래 끝이 닿는 날, 안 닿으면 없음)
  daily: [{day, value}]                    // 차트용(창 안)
}
```

- **직선**: 창 안의 알려진 날 `(x=날 번호, y)`에 보통 최소제곱. **구간**: 잔차 표준편차 `s`, `ŷ(x) ± t₀.₉₀(n−2)·s·√(1 + 1/n + (x−x̄)²/Sxx)`(양쪽 80 % 예측 구간 —
  90 %보다 좁아 쓸모 있고, "열에 여덟은 이 사이"로 설명). `t`는 작은 표(n−2 ≤ 30)와 1.282. 위 끝이 가득에 닿는 날 = `early`, 아래 끝 = `late`(기울기가 0 이하로
  떨어져 안 닿으면 `late` 없음 — "늦으면 1년 넘게").
- **기준(가득)**: 실제 메모리 = 노드 메모리 − hugepages 예약(보통 VM이 쓸 수 있는 몫), 실제 CPU = 공유 스레드(`threads − reserved − dedicated`)의 100 %, 할당 메모리 =
  같은 메모리의 100 %(서버는 메모리 오버커밋 한도가 없으므로 넘침 시작점), 할당 vCPU = 공유 스레드 × `vcpu_ratio`(질의, 기본 4 — 웹 `CPU_OVERCOMMIT_LIMIT`과 같은 값),
  풀 실제 = `pool_total`, 풀 프로비전 = `pool_total`(씬 프로비전이 전체를 넘는 날 — 실패가 아니라 "넘침 시작"으로 표시). 기준은 **지금 값**이다(노드를 더하는 계획은
  §3.4 시뮬레이션이 다룬다).
- **같은 몫끼리 견줌(리뷰 1)**: 노드가 잰 `mem_used`(`MemTotal − MemAvailable`)에는 hugepages 풀 예약이 들어 있으므로 노드 메모리 값과 클러스터 호스트 몫에서
  예약을 빼고 견준다. 클러스터 바쁜 코어·할당 vCPU는 공유 정책 VM만(전용 VM은 공유 스레드를 쓰지 않는다), 할당 메모리는 hugepages를 쓰지 않는 VM만
  (`Demand`가 지금 스펙으로 가른다). 노드 CPU %는 전용 코어의 VM도 들어 있어 노드 CPU 기준은 `threads − reserved`(공유 + 전용)다.
- **기준 없음**: 기준이 0(공유 스레드가 없음, 풀 전체 0)이면 `no_baseline` — 가득이 아니다(날짜 없음, 경보 없음).
- **상태**: 알려진 날 < 7 → `insufficient_data`(`days_used`와 "N일 더 필요"); 7~13 → 계산하되 `low_confidence`; 기울기 ≤ 0 또는 `slope·horizon`이 기준의 1 % 미만 →
  `no_growth`(날짜 없음); 기준이 0 → `no_baseline`; 지금 이미 기준 이상 → `already_full`; 닿는 날이 `min(365일, 3 × days_used)`보다 뒤 → `beyond_horizon`("관찰한 기간의 세 배보다 먼 앞날은
  말하지 않음"). R² < 0.3이면 `ok`여도 "추세가 흔들림" 표시(`r2`를 그대로 보인다).
- 결정성: 입력(칸·지금 시각·창)만으로 정해지고 시계를 읽지 않는다.

### 3.3 `GET /forecast` (루트 `cluster.read`, 기능 `capacity-forecast`)

```
GET /forecast?window=28&vcpu_ratio=4      # window: 14|28|56|91(기본 28)
→ { generated_at, window_days, revision,
    cluster: { cpu, memory, vcpus_alloc, memory_alloc },            // Trend 넷
    nodes:   [{ id, node, cpu, memory, vcpus_alloc, memory_alloc, data_fs }],
    pools:   [{ id, pool, shared, used, provisioned }],
    partial: { unreachable: [노드], unsupported: [노드], unknown_pools: [풀] } }
```

- **클러스터**: 새 peer 범위 `HistoryScope::Demand { from, until }` — 노드가 자기 VM 파일의 `Hour6` 칸을 칸마다 더해(`cpu × vcpus_alloc ÷ 100` = 바쁜 코어, `mem_rss`,
  `vcpus_alloc`, `mem_alloc`) 열 넷과 "이 노드 기록이 살아 있던 칸"(`node.rrd`에 값이 있는 칸)을 돌려준다. API가 노드 답을 칸끼리 더하고 날로 접는다. 한 노드라도
  기록이 없던 칸은 모름(그날 3칸 규칙) — 다만 그 노드 기록이 시작되기 전 칸(창 안에 더한 노드)은 그 노드 수요 0으로 안다(리뷰 1). 실제 메모리는
  `Σ VM RSS + Σ 노드 호스트 몫`(호스트 몫 = 지금 `mem_used − 그 노드 VM RSS 합 − hugepages 풀`, 0 이상)을 기준과 견준다. VM 파일 하나를 읽지 못하면 그 VM만
  빼고 경고한다. 기록을 끈 노드는 `Disabled`(→ `partial.unreachable`).
  `Digest`처럼 위트니스를 뺀 노드에 `fan_out::gather`(동시 32), 노드당 5초.
- **노드**: 그 노드 `HistoryScope::Node`(`Hour6`, 창 + 하루) — `cpu`(% → 바쁜 스레드, `threads − reserved` 대비), `mem_used`(− hugepages 풀), `vcpus_alloc`, `mem_alloc`, `fs_used/fs_total`(데이터 디렉터리).
- **풀**: 풀마다 `ready`인 노드 하나(`get_pool_history`와 같은 고르기)의 `HistoryScope::Pool` — `pool_used`, `pool_prov`, `pool_total`. 볼 수 있는 풀만(권한 거르기,
  `/metrics/cluster`와 같은 방식).
- 캐시: 같은 `window`는 이 API 노드에서 **15분**(자료가 6시간 칸이라 그보다 자주 셀 이유가 없다), 채우는 동안 온 요청은 기다린다(`cached_digest`와 같은 틀).
  캐시는 비율 1의 답이고 `vcpu_ratio`는 꺼낸 뒤 할당 vCPU 추세만 그 기준으로 다시 맞춘다(리뷰 1 — 비율이 열쇠면 비율마다 캐시가 는다).
- 오류: 기능 모름 409 `cluster_upgrading`(온라인 노드 모두), 옛 노드는 `partial.unsupported`(그 노드 VM은 클러스터 수요에서 빠짐 → 클러스터 Trend `low_confidence`).

### 3.4 HA 시뮬레이션 핵심 (`orbivisor-api/src/simulate.rs`, `ha.rs`에서 떼어냄)

```rust
/// 노드 집합 `failed`가 죽었을 때 HA 복구가 할 일. 복구·미리 고르기·시뮬레이션이 함께 쓴다.
pub(crate) fn failure_outcome(inv: &Inventory, failed: &[Uuid], eligible: impl Fn(&Node, &Vm) -> bool,
                              scorer: &Scorer) -> FailureOutcome
FailureOutcome {
  moves:    [{vm, from, to, broken_rules: Vec<String> /* ha_may_violate로 어긴 규칙 */, replica_at? /* 복제본으로 켬, 그 시점 */, stays_stopped}],
  stranded: [{vm, from, reason /* NoNode 문구·Blocked 규칙·TPM 사본 없음·복제본 없음 */}],
  not_ha:   [{vm, from}],                              // HA가 아닌 켜진 VM — 꺼진 채 남음
  nodes_after: [{node, vcpus_alloc, mem_alloc_mib, mem_usable_mib, mem_used_est_mib?, dedicated_used, hugepages_used, overcommitted, oom_risk}],
}
```

- **차례**: `failed`를 `inv.nodes` 차례로(복구 틱이 도는 차례), 노드마다 `recoverable` VM을 `recovery_order`로 `recovery_pick`(TPM 사본·복제본·꺼진 채 두는 VM 규칙
  그대로). 고른 VM은 `Assign::place`로 다음 VM·다음 노드가 센다(실제로는 다음 노드가 새 `Inventory`를 읽어 보는 것과 같다). `failed`의 VM은 모두 `unplace`.
- **대상 조건 `eligible`**: 복구는 `ready(리스)` ∧ `!health.blocks` ∧ 끄는 중 아님, 미리 고르기는 지금과 같이 `ready`, 시뮬레이션은 `online ∧ ha_capable ∧
  !maintenance ∧ shutdown 없음 ∧ failed 밖`(리스 대신 Raft 상태 — 리더 메모리를 읽지 않으려고). 시뮬레이션은 HA 검사 거르기를 넣지 않고, 지금 실패 중인 검사가
  있는 노드를 `warnings`에 적는다.
- **미리 고르기**: `plan()`은 노드마다 `failure_outcome(inv, [node], ready…)`를 부르고 `Plans`에 `targets`와 함께 `stranded`·`nodes_after` 요약을 남긴다.
  행동 변화는 하나 — 지금 `plan()`은 `pick`이라 TPM 사본 조건을 보지 않는데 `recovery_pick`으로 바뀐다(복구가 어차피 다시 고르던 것을 미리 맞춤). 시험이 같은
  입력에서 지금 `targets`와 같음을 확인한다(TPM VM 빼고).
- **노드 뒤 상태**: `allocated_mib`·`small_memory_mib`(보통 메모리)·`numa`의 전용·hugepages 셈을 그대로 쓰고, 추정 사용은 대상 노드 지금 `mem_used` + 옮겨 온 VM의 지금
  RSS(부하 요약 `VmLoad`, 없으면 할당). `overcommitted` = 할당 > 쓸 수 있는 메모리, `oom_risk` = 추정 사용 > 쓸 수 있는 메모리 × 0.95.
- **N+1 판정**(`HaReadiness`): 리더가 미리 고를 때마다 노드마다 결과로 —
  `ok`(모든 단일 노드 장애에서 못 켜는 HA VM 0, 넘침 0, 어긴 규칙 0), `degraded`(못 켜는 것은 없지만 `overcommitted`·`oom_risk`·`ha_may_violate` 위반이 있음),
  `insufficient`(어떤 노드가 죽으면 못 켜는 HA VM이 있음). 여유 `spare_mib` = 가장 나쁜 단일 장애 뒤 대상 노드들 `max(0, 쓸 수 있는 − 할당)` 합의 최솟값
  ("이만큼의 HA VM을 더해도 N+1" — 조각남은 무시한 근사, 정확한 답은 VM 더하기 시뮬레이션). 설정 `ha_reserve`가 있으면 그 예약이 지금 지켜지는지도 함께
  (`ha_capacity`와 같은 메모리 합).
- **N+2 이상**은 요청 때만(시뮬레이션 `fail` 단계에 노드 둘), 자동으로 조합을 돌지 않는다(16노드면 120가지 — 리더 10초 주기에 넣지 않음).

### 3.5 `POST /simulate` (루트 `cluster.read`, 기능 `capacity-forecast`) — 읽기 전용

```
POST /simulate
{ "steps": [
    {"add_nodes": {"like": "svc01", "count": 1, "labels": {"zone": "rack-b"}}},
    {"add_vms":   {"count": 20, "vcpus": 4, "memory_mib": 8192,
                   "disks": [{"pool": "ceph", "size": "100G"}], "ha": {"group": "web", "priority": 50},
                   "labels": {"app": "web"}, "cpu": {"policy": "dedicated"}?, "hugepages"?: …}},
    {"drain":     {"node": "svc03"}},                         // 유지보수(노드 빼기)
    {"fail":      {"nodes": ["svc02"]} | {"node_tag": "zone=rack-a"}}
  ],
  "use_load": true,           // false면 부하 점수 없이(할당 메모리만) — 완전히 결정적
  "readiness": true }          // 끝 상태에서 N+1 다시 잼(기본 true)
→ { revision, scored, steps: [StepResult…], readiness?: HaReadiness, capacity_after: Capacity, warnings }
```

- 처음 상태 = 지금 `Inventory`(같은 Raft 리비전) + 부하(`score::scorer` — 리더에 묻고 못 물으면 `scored: false`). 단계마다 사본을 고친 뒤 **지금 함수**를 부른다:
  - `add_nodes`: `like` 노드의 `NodeStatus`(CPU·메모리·토폴로지·아키텍처·브리지·SDN·physnet·방화벽·펌웨어 능력·CPU 모델·HA 펜싱)를 본뜬 가짜 노드(이름
    `sim-<like>-<n>`, 레이블 덮어쓰기). 공유 풀은 그 노드를 목록에 더하고 `ready`로, 로컬 풀은 따라오지 않는다(결과에 적음). 결과: 더한 용량.
  - `add_vms`: 가짜 VM(이름 `sim-vm-<n>`, 규칙의 `vm_tag`는 레이블로 맞음)을 하나씩 `scheduler::schedule_with`로 놓고 놓은 자리를 사본에 쓴다(다음 VM이 센다).
    HA VM은 `ha_capacity`도 본다(409 `ha_capacity`가 날 것을 `refused: ha_capacity`로). 디스크는 풀 프로비전에 더하고 풀 공간(씬이면 프로비전만) 넘침을 적는다.
    결과: VM마다 노드 또는 못 놓은 이유(`ScheduleError` 문구 그대로).
  - `drain`: 그 노드를 유지보수로 표시하고 비우기 Task의 차례(이름 순, `bundle` 묶음)대로 `pick_target`(지금 순수 함수 — `pub(crate)`로)으로 대상, 옮긴 자리를 사본에.
    결과: 옮김·막힘(이유)·남는 VM. 그 뒤 단계는 그 노드가 없는 클러스터를 본다.
  - `fail`: `failure_outcome`. `node_tag`면 그 레이블의 노드 모두(영역 장애).
- 가짜 id는 `Uuid::new_v5(리비전·단계 번호·n)` — 같은 입력이면 같은 답. 목록은 이름 순(BTreeMap만, HashMap 차례 없음).
- 한도: 단계 1~16, `add_vms.count` 합 ≤ 500, `add_nodes.count` 합 ≤ 32, VM 하나의 디스크 ≤ 16(가짜 볼륨 id 자리 — VM n의 디스크 j는 `count + n·16 + j`),
  단계 하나의 레이블 ≤ 32(키 63자·값 256자), `fail.nodes` ≤ 128, 클러스터 VM이 많아도 `spawn_blocking` 안에서 30초(넘으면 503 `simulation_timeout` — 뒤의 계산은
  멈춤 표지를 보고 단계·VM·노드 사이에서 멈춘다). API 노드마다 동시에 2개(넘으면 429 `simulation_busy`). 400: 모르는 노드·풀·HA 그룹·레이블 모양·수·길이,
  `like`가 위트니스.
- **쓰지 않는다**: Raft 쓰기·Task 없음(읽기). 감사 로그는 **남긴다** — 다른 `POST`처럼 감사 미들웨어를 거친다(누가 무엇을 물었는지 남는 것이 해롭지 않고, 예외를
  두지 않는 편이 단순하다).
- **권한(리뷰 1)**: 답에서 요청자가 볼 수 없는(폴더 권한 — VM의 `system.read`) 실제 VM은 이름·id 없이 빼고 그 자리의 `hidden_vms`로 센다(장애 `moves`·
  `stranded`·`not_ha`, 비우기 `moved`·`blocked`, 판정 `stranded`). 가짜 VM은 그대로. `GET /ha/readiness`도 같다. 경보 문구는 그대로(루트 `alert.read`).

### 3.6 `GET /ha/readiness` (루트 `cluster.read`)

- 리더의 마지막 미리 고르기 결과(`HaReadiness` + 노드마다 `{node, ha_vms, moves, stranded[], broken_rules, overcommitted_nodes[]}` + `computed_at`)를 `ReadPlacement` 답에
  실어(새 칸, 옛 리더면 409 `cluster_upgrading`) 돌려준다. 결과가 `3 × plan_every`보다 오래됐으면 `stale: true`. 리더가 복구하는 동안 대상 미리 고르기는
  쉬지만 판정만은 복구 틱 뒤의 자리로 `plan_every`마다 다시 센다(리뷰 1 — 처음에는 복구 중이면 `stale`로 두었는데, 놓지 못한 VM이 남으면 복구가 끝나지 않아
  판정과 경보가 영원히 낡았다).

### 3.7 경보 (리더 경보, 기능 `capacity-forecast`를 모든 노드가 알 때만 규칙 받음)

- `ha_capacity_insufficient { level: insufficient | degraded }`(기본 `insufficient`, 대상 노드 — "이 노드가 죽으면"): 리더가 미리 고를 때마다 판정. 문구
  `if svc02 fails, 3 HA VMs cannot start (db1: no node can run this VM …; web4: placement rules leave no node: web-spread)`, `degraded`면
  `if svc02 fails, svc01 memory is allocated ×1.3`. 기본 `for_secs: 300`(비우기·재시작 중 잠깐 모자란 것으로 울리지 않게).
- `capacity_runway { days: 30, resources: [] }`(대상 클러스터·노드·풀): 리더가 1시간마다 `/forecast` 계산(기본 창)으로 `full_range.early`가 `days`일 안이거나
  `already_full`이면. `resources`: `cpu`·`memory`·`vcpus_alloc`·`memory_alloc`·`pool_used`·`pool_provisioned`(비면 실제 셋 — `cpu`·`memory`·`pool_used`, 할당·
  프로비전은 넘쳐도 실패가 아니라서). `low_confidence`·`insufficient_data`·`no_baseline`은 울리지 않는다. 문구 `pool ceph used may be full in 21 days (2026-12-22; 80 % range 12-15 ~ 01-09)`.
  예측에서 빠진 노드·풀의 경보, 노드가 빠진 예측(`partial`)의 클러스터 경보는 그대로 둔다(리뷰 1 — 클러스터 추세가 `low_confidence`로 낮춰져 풀렸다 다시 울리지 않게).
- `SubjectKind::Cluster`(클러스터 전체 Trend의 경보) 새로. 기본 안전 규칙(계획 79)에 둘 다 더한다: 새 클러스터는 처음부터, 있는 클러스터는 모든 노드가
  `capacity-forecast`를 알게 된 뒤 리더가 한 번(설정 `status.alerts.capacity_defaults_installed`).

## 4. CLI·웹

- CLI(`orbivisorctl`): `forecast [--window 28] [--vcpu-ratio 4] [--json]`(표: 자원·지금·기준·하루 증가·주의·가득(범위)·상태), `ha readiness [--json]`(노드마다 못 켜는 VM·넘침),
  `simulate fail <node>… | --zone zone=rack-a`, `simulate add-vms --count 20 --vcpus 4 --memory 8G --disk ceph:100G [--ha-group web]`, `simulate add-node --like svc01 [--count 2]`,
  `simulate drain <node>`, 그리고 겹친 질문은 `simulate -f steps.yaml`. 끝에 N+1 줄. `alert rule add …`에 새 조건 둘.
- 웹(계획 80 시각 언어, **그림 없이 표·막대·차트**):
  - 대시보드 위젯 `capacity`(용량 여유, 자리 `main`, 프리셋 `capacity`·`operator`에 켬): 클러스터 CPU·메모리·스토리지(가장 먼저 차는 풀)·vCPU 할당 네 줄 — 줄마다
    `UsageMeter`(지금)와 "가득: 약 21일 뒤 · 12월 22일(12-15 ~ 01-09)" 글, 오른쪽에 창의 하루 값 `Sparkline`(자원 색, 끝점). 머리에 HA 칩 "N+1 충족"·"N+1 부족 —
    svc02가 죽으면 3개 못 켬"(누르면 용량 화면 HA 탭). 자료 모자람이면 "자료 N일 더 필요"(빈 상태 문구).
  - 새 화면 **인프라 › 호스트 › 용량 계획**(`/capacity-planning`, 사이드바 새 묶음 없음 — 호스트 묶음의 페이지 탭): 탭 셋.
    - **예측**: 범위(클러스터·노드·풀)와 창 고르기, 자원마다 `TimeChart`(uPlot, 늦게 받는 조각) — 하루 값 선 + 직선 연장 점선 + 80 % 구간 면 + 기준 가로선 + 주의 선,
      표(자원·지금·하루 증가·주의·가득·범위·R²·상태). 색은 `--chart-cpu/mem/io`, 기준선 `--alloc`.
    - **HA 대비**: N+1 판정 띠, 노드마다 한 줄("이 노드가 죽으면": HA VM 수·옮김·못 켬·넘치는 노드), 줄을 펼치면 VM → 대상 표와 대상 노드의 전·후 `UsageMeter`
      (할당, 넘침은 빗금). 못 켜는 VM은 위험 색과 이유 글.
    - **시뮬레이션**: 단계 목록 편집(더하기 단추 넷 — 노드 더하기·VM 더하기·노드 빼기·노드 장애, 위·아래 단추, 끌어 놓기 없음 — 계획 76 DR 그룹 편집과 같은 방식),
      "돌려 보기", 결과는 단계마다 접는 칸(놓은 곳 표·못 놓은 VM·전·후 막대)과 끝의 N+1 판정, "CLI로 보기"(같은 단계의 `simulate -f` YAML).
  - 노드 상세: "이 노드가 죽으면" 작은 칸(리더 결과에서 그 노드 줄), 유지보수 단추 대화상자에 "비우기 미리 보기"(`drain` 시뮬레이션 한 단계).
  - 기능 게이트: 접속 노드가 아니라 클러스터 기능(`capacity-forecast`를 모든 노드가 알 때) — 아니면 위젯·탭 대신 "업그레이드 뒤 쓸 수 있음".

## 5. 섞인 판·호환

- 기능 상수 `capacity-forecast`: peer 범위 `Demand`, `ReadPlacement`의 새 칸, 새 경보 조건·`SubjectKind::Cluster`, `/forecast`·`/simulate`·`/ha/readiness`.
  끝점은 온라인 노드 모두 알 때만(409 `cluster_upgrading`). `/simulate`는 Raft 읽기뿐이라 리더가 옛 판이어도 되지만 부하 점수 없이(`scored: false`).
- 할당·프로비전 기록은 기능과 상관없이 새 판이 쓴다(옛 판 노드는 없음 — 예측이 그 노드 몫을 `unsupported`로). 따로 둔 파일(`metrics/alloc/`)이라 앞 판으로
  되돌려도 기존 기록 파일은 그대로 읽힌다(§3.1). 데이터 형식 번호는 그대로 1, 지문 새 줄
  (새 경보 조건은 기능 상수로 막힘 — 계획 79 `node_joined`와 같은 판단. 다만 기본 규칙 설치 뒤 노드 하나를 내려 깔면 그 노드가 규칙을 풀지 못하는 것도 같다 — 문서).

## 6. 시험

- 타입(`forecast.rs`): 알려진 직선(정확한 날), 잡음 직선(구간이 참값을 덮음 — 고정 씨앗 잡음 1000번 중 ≥ 75 %), 계단·튀는 날(R² 낮음 표시), 자료 6·7·13·14일
  경계, 4칸 중 2칸 모르는 날 빼기, 줄어듦 `no_growth`, 이미 가득, 지평선(3배·365일), NaN·빈 입력, 같은 입력 같은 답.
- 기록(orbivisord): 옛 칸 목록 파일 → 새 칸 NaN으로 옮김, 할당·프로비전 칸이 분마다 기록됨, `Demand` 범위 — VM 셋(옮겨 온 것 하나 포함)의 합과 노드 기록 없는 칸.
- 시뮬레이션(api, FakeStorage·순수 `Inventory`):
  - **같은 함수 확인**: 같은 입력에서 `plan()`의 `targets` == `failure_outcome([node]).moves`, 실제 복구(`recover_node` 시험 틀)가 옮긴 자리 == 시뮬레이션 예측
    (HA 그룹 우선순위·`restricted`·anti-affinity·`ha_may_violate`·전용 CPU·hugepages·NUMA·로컬 디스크 복제본·TPM 사본·`state: stopped`·풀 접근 각각 한 경우).
  - 여러 노드·영역 장애(뒤 노드 VM이 앞 노드 복구 자리를 셈), 메모리 넘침은 놓고 `overcommitted`, `add_vms`가 `ha_capacity`를 거절로, `drain` 막힘 이유가 비우기 Task와 같음,
    `add_nodes` 뒤 못 켜던 VM이 켜짐.
  - **결정성**: 같은 리비전·`use_load: false`로 두 번 → JSON 바이트 같음, 노드·VM 목록 차례를 섞은 `Inventory`로도 같음.
  - **성능**(`#[ignore]`, svc01 release에서): 64노드 × 3000 VM(HA 1500, 규칙 50, 그룹 10) — 단일 장애 시뮬레이션 < 300 ms, 미리 고르기 64가지 < 5 s, `add_vms` 500개 < 10 s.
    넘으면 `free_mib`·`allocated_mib`의 VM 전체 훑기(후보마다 O(V))를 노드별 합 캐시로 바꾼다 — 먼저 재고 고친다.
  - API: 권한(viewer 됨·없는 주체 403), 409 `cluster_upgrading`, 429·503·400들, `/forecast` 옛 노드 `unsupported`·끊긴 노드 `unreachable`, 풀 권한 거르기, OpenAPI.
- 경보: `ha_capacity_insufficient` 울림·풀림(`for_secs`), `capacity_runway`가 `low_confidence`에 안 울림, 기본 규칙 한 번 설치.
- 웹: 위젯(자료 모자람·가득·N+1 부족), 예측 표·차트 자료 변환, HA 탭 펼치기, 시뮬레이션 단계 편집 → 요청 몸, axe.

## 7. 범위 밖

- 계절 모형·기계 학습 예측, 비용(돈) 계산, 구매 권고(어떤 서버를 살지).
- 디스크 IOPS·망 대역 예측(용량이 아니라 성능 — 기록은 있으니 나중에 같은 틀로).
- 자동 대응(예측대로 노드 더하기·VM 옮기기). 시뮬레이션 결과를 그대로 적용하는 단추(배치 추천 적용은 계획 53 최적 배치가 한다).
- 클러스터 사이(원격) 용량 합치기, 시간대별(업무 시간) 기준.
- N+2 이상의 자동 상시 계산.
