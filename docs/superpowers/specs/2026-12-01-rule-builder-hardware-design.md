# 규칙 빌더와 하드웨어 감시 — 다중 조건(AND/OR/NOT) 경보·HA 검사, 그림 편집기, PSU·팬·온도·디스크·메모리·BMC (설계)

상위 설계: 계획 60 경보·알림(§8·§9), 계획 52 HA 상태 검사, 계획 51 빠른 HA·전원 끄기 펜싱, 계획 75 물리 관계·링크 경보, 계획 71 끌어 놓기 틀(`web/src/dnd`),
계획 79 경보 안전망(대상 없는 규칙·기본 안전 규칙), 계획 80 시각 언어, 계획 81 용량 예측(다른 가지 — 새 경보 조건 `ha_capacity_insufficient`·`capacity_runway`,
`SubjectKind::Cluster`).

## 사용자 요청 (2026-12-01, 원문)

> 경보 규칙 만들기 … 규칙을 정할때도 그림으로 사용자가 쉽게 설정 할 수 있고 and or 조건 멀티로 가능했으면 좋겠고 cpu 메모리 디스크 네트워크 뿐 아니라
> 하드웨어 장치 예를 들어 파워서플라이, 포트 등등 경보도 포함되어야 할 거 같은데. HA 검사 만들기에서도 파워 오프 or 네트워크 상태, 스토리지 상태 등 다중
> 조건 허용하게

(선택 상자 모양·대화상자 스크롤바 두 개는 다른 작업(`fix/select-dialog`)이 고친다 — 여기서 다루지 않는다.)

네 갈래로 나눈다: (A) 경보 규칙의 **조건 트리**(서버·API·CLI·선언형), (B) 웹 **그림 빌더**(경보·HA 검사가 같이 씀), (C) **하드웨어 감시**(수집·요약·경보),
(D) **HA 검사 다중 조건**(펜싱 안전 규칙 포함).

## 1. 지금 있는 것 (조사 2026-12-01, main 50a81126)

### 1.1 경보

- 규칙 `AlertRuleSpec`(`orbivisor-types/src/alert.rs`): `condition: AlertCondition` **하나**, `for_secs`(0~86400, 규칙 전체), `severity`, `targets`(0~16 — 0이면 화면만,
  계획 79), `repeat_secs`, `send_resolved`, `nodes`·`vms` 거르기(이름, 256개까지). `deny_unknown_fields`.
- 조건 `AlertCondition`(`#[serde(tag = "kind")]`, `deny_unknown_fields`) 28가지: `node_metric{metric: cpu|mem_percent|fs_percent|disk_read|disk_write|net_rx|net_tx, op: gt|lt, value}`,
  `vm_metric{metric: cpu|mem_rss|disk_*|disk_*_iops|net_*, …}`, `pool_usage{percent}`, `node_offline`, `vm_failed`, `task_failed{ops}`(이벤트), `ha_recovery`(이벤트),
  `backup_job_failed`(이벤트), SDN 여덟(계획 67), `backup_verify_failed`·`backup_store_unavailable`(계획 68), `backup_suspicious`(계획 78), `certificate_expiring{days}`·
  `certificate_renew_failed{failures}`·`apply_set_drift`(계획 73), `node_link_down{ports, role}`·`bond_degraded`(계획 75), `dr_rpo_exceeded`·`dr_run_failed`·
  `dr_source_returned`(계획 76), `node_joined`(계획 79).
- 조건마다 정해진 것: `kind()`, `is_event()`(이벤트 다섯 — 지속·해제 없음), `evaluator()`(`Node` = 그 일이 일어난 노드가 5초 tick에 평가·상태는 노드 장부
  `alerts/state.json`, `Leader` = 리더가 평가·상태는 `AlertRule.status.active`(Raft)), `subject_kind()`(노드·VM·풀·Task·백업 작업·SDN·라우터·LB·백업·저장소·인증서·
  적용 묶음·복구 계획 — 13가지), 거르기 허용(`about_vms`, 노드 거르기 금지 목록).
- 평가 단계 `advance()`: 대상(subject)마다 `Observation{holds, value}` → pending → `for_secs` 지나 firing(알림) → `repeat_secs`마다 다시 → 거짓인 채 60초
  (`RESOLVE_AFTER_MS`) → 해제. `seen: None`(값을 모름)이면 단계를 바꾸지 않는다. 경보 키 = 규칙 id + 대상 종류·id(+ 링크 경보의 포트).
- 엔진 `orbivisor-api/src/alerts/engine.rs`(2201줄): 노드 경보는 `observe_node(&NodeSample)`·`observe_vm(&VmSample)`·`observe_pool(total, avail)`, 리더 경보는 Raft·
  리더 메모리(SDN 관찰)로. 링크 경보는 리더가 순수 함수 `physical::link_faults(node, …)`·`bond_faults(node)`로 노드 상태(`interfaces`·`known_ports`)를 본다.
- 알림 문구 `alerts/send.rs` `Notification::title/text`: `[Orbivisor c] FIRING critical: 규칙 on 대상`, 본문 `Rule: 이름 (kind)`·`Subject`·`Value: v (threshold t)`·
  `Since`·`At`·`detail`. **어느 조건이 맞았는지**는 조건이 하나라 따로 없다.
- 기본 안전 규칙 `default_safety_rules()` 13개(계획 79, 라벨 `orbivisor.io/default`), 리더가 한 번 깐다(설정 `status.alerts.defaults_installed` — 참/거짓 하나).
- 기능 상수(`node.rs`): 새 조건을 더할 때마다 "모든 노드가 알 때만 쓴다"(`link-alerts`·`dr-plans`·`alert-safety` …). 데이터 형식 번호(`orbivisord/src/data_format.rs`
  `DATA_FORMAT = 1`)는 기능 상수로 막힌 새 자료면 올리지 않고 `data-format.txt`에 같은 번호의 새 지문을 더한다(계획 79·81의 판단).
- 웹(`web/src/alerts/AlertRulesTab.tsx` 690줄·`rules.ts`): 목록 탭 + `FormDialog` 하나(조건 종류 선택 → 종류별 칸, `max-h-[60svh]` 스크롤). 조건 문장
  `conditionText()`는 한 조건만. CLI `orbivisorctl alert rule add --node-metric … --gt …`(조건 하나 고르기 `ArgGroup`). Terraform 공급자에는 경보 규칙·HA 검사
  종류가 **없다**(`terraform/internal/resources/kinds.go` — folder·network·…·certificate). 선언형(`declarative/kinds/alert_rule.rs`·`ha_check.rs`)은 있다.

### 1.2 HA 검사

- `HaCheckSpec`(`orbivisor-types/src/ha_check.rs`): `role: management|storage|vm`, `target`(하나): `link{iface}`·`ping{addresses, via, need}`·`pool{name}`,
  `on_fail: warn|migrate|restart_elsewhere|fence`(역할의 기본·허용표 `HaCheckRole::allows`), `grace_secs`(10~600), `nodes`(노드별 대상 덮기 — 종류 같아야 함), `enabled`.
  클러스터에 64개까지. 자동 검사 `cluster-link-<n>`(리소스 없음, 경고만).
- 노드(`orbivisord/src/checks.rs`)가 5초마다 검사해 `CheckReport{name, state: ok|degraded|failing|unknown, error, since}`를 **리스 갱신에 실어** 리더에 보내고
  (`Leases.checks`), 바뀔 때만 `NodeStatus.checks`(화면용)에 쓴다.
- 리더(`orbivisor-api/src/ha_health.rs`): (노드, 검사)마다 리더 시계로 grace를 잰다(리더·임기가 바뀌면 처음부터 — 안전한 쪽). **보고한 노드의 과반이 실패하면
  공유 장비 문제로 보고 경고만**(`Health::shared`). `unknown`은 세지 않는다. 대응: `migrate`(영향받는 HA VM 라이브 마이그레이션), `restart_elsewhere`(끄기 요청
  `ha.evict` → 20초 안에 안 거두면 노드마다 한 번 전원 끄기로 넘김), `fence`(`NodeFence`가 있으면 `PowerFencing::request`, 리더 자신은 끄지 못함, 없으면 경고).
  `Health::blocks`: 실패한 `storage`·`vm` 검사가 있는 노드로는 VM을 옮기지 않는다.
- 노드가 통째로 죽는 경우(리스 잃음)는 검사가 아니라 빠른 HA 경로(계획 51)가 맡는다: `fence_after` 뒤 전원 끄기 → 꺼짐 확인 → HA VM 복구.

### 1.3 노드가 아는 물리·하드웨어 정보

- 계획 75: `NodeStatus.interfaces`(포트·본딩·VLAN·브리지, carrier·속도·`lldp` 이웃·본딩 구성 포트 상태), `known_ports`(기억한 포트), `NodeSample.interfaces`
  (5초 표본의 인터페이스별 bps·`rx/tx_errors`·`dropped` — 기록하지 않음). `lldpcli`가 있으면 LLDP 이웃.
- **하드웨어 센서는 없다**: 코드 전체에 `hwmon`·`thermal`·`edac`·`smartctl`·`ipmitool sdr`·Redfish 센서 읽기가 없다(검색 결과 0). `NodeDisksDialog`는 디스크 목록뿐.
- 펜싱(`orbivisor-types/src/fence.rs`·`orbivisor-api/src/power_fence.rs`·`node_fence.rs`): 노드마다 `NodeFence{methods: [ipmi|redfish|command]}`(1~4개) — IPMI
  (`ipmitool -I lanplus … chassis power off|status`, 비밀번호는 `IPMI_PASSWORD` 환경 변수), Redfish(Basic 인증, `ComputerSystem.Reset` `ForceOff`, `PowerState`
  읽기, `ca_pem`·`insecure`). 비밀번호는 Raft에 있고 API는 `has_password`만, watch로 내보내지 않는다(admin만). 이웃 노드가 한 시간마다 전원을 읽어 본
  결과가 `NodeStatus.fence_check`(`orbivisord/src/fence_watch.rs`). 시험에 **가짜 Redfish 서버**(axum, `tests/power_fence.rs` `Bmc`)가 이미 있다.

### 1.4 그대로 쓸 수 있는 것

- 순수 함수로 된 링크 판정(`physical::link_faults`·`bond_faults`) — 노드 레코드 하나만 있으면 어느 노드에서나 같은 답.
- 모든 노드가 Raft 사본을 가진다 — 노드 평가자도 자기 `Node` 레코드(링크·하드웨어 요약)를 읽을 수 있다.
- 웹 끌어 놓기 틀 `web/src/dnd`(포인터·키보드·알림 줄, 계획 71 VM 빌더), `FormDialog`, `UsageMeter`, 계획 80 토큰.

## 2. 고른 것과 견준 길

- **트리를 `AlertCondition` 안에 둠(채택) vs 규칙에 새 칸 `when`.** 조건 종류 `all`·`any`·`not`을 더하면 단일 조건 규칙의 JSON은 한 글자도 바뀌지 않고, 선언형·
  Terraform(`condition`을 Dynamic으로)·CLI `-f`가 그대로 트리를 싣는다. 새 칸을 두면 `condition`과 `when` 중 하나만이라는 규칙과 옛 규칙 옮기기가 생긴다.
- **잎마다 지속 시간(채택) vs 규칙 전체만.** "CPU가 5분 동안 90 % 넘고 그리고 메모리가 지금 95 % 넘음"이 사용자가 말하는 모양이다. 잎(과 묶음)에 `for_secs`를
  두고, 규칙의 `for_secs`는 맨 위 묶음의 것으로 그대로 둔다. 잎 타이머는 **메모리에만** 둔다 — 노드 재시작·리더 교체 때 처음부터 다시 재므로 늦게 울릴 뿐
  두 번 울리지 않는다(규칙 단계 pending/firing은 지금처럼 파일·Raft에 남는다).
- **3값 논리(참·거짓·모름, Kleene)(채택) vs 모름을 거짓으로.** 지금 `seen: None`은 "단계를 바꾸지 않음"이다. 모름을 거짓으로 보면 지표가 한 번 빠질 때마다 해제
  쪽으로 흐르고, NOT 아래에서는 거짓 경보가 된다. AND(참, 모름) = 모름, OR(참, 모름) = 참, NOT(모름) = 모름. 맨 위가 모름이면 `seen: None`.
- **한 규칙 = 한 대상 종류(채택) vs 아무 대상이나 섞기.** 경보는 대상마다 하나다(키·해제·반복·화면이 모두 대상 단위). 그래서 트리 안의 잎은 **같은 대상**을 본다.
  다른 대상과의 결합은 정해진 관계로만 연다: VM 규칙의 잎이 `on: host`(그 VM이 도는 노드)를 볼 수 있다. "svc01과 svc02가 둘 다"·"노드 두 대 이상" 같은 대상 사이
  셈은 이번에 하지 않는다(§11 — 계획 81의 `SubjectKind::Cluster` 위에 셈 잎으로 나중에).
- **평가 자리: 잎의 자리로 정함(채택) vs 모든 트리를 리더에서.** 노드 지표(5초 표본)는 그 노드에만 있고 리더로 보내면 리스 갱신이 커진다. 잎마다 자리를
  `node`·`leader`·`either`(노드 레코드만 보는 순수 판정 — 링크·하드웨어)로 매겨, 트리의 잎이 모두 `node|either`면 노드가, 모두 `leader|either`면 리더가 평가하고,
  섞이면 400으로 둘로 나누라고 안내한다. `node_offline`과 CPU를 AND하는 것은 뜻이 없으니(꺼진 노드는 표본이 없다) 잃는 것이 거의 없다.
- **하드웨어 수집: 노드 에이전트가 자기 것을 읽음(채택) vs 리더가 모든 BMC를 돎.** 로컬 원천(hwmon·EDAC·SMART·mdraid·in-band IPMI)은 노드 안에서만 읽힌다.
  BMC(Redfish·IPMI over LAN)도 그 노드가 읽으면 부하가 노드 수로 나뉘고 리더 교체와 무관하다. 노드가 죽었을 때의 "전원 꺼짐"만 리더(이웃)가 펜싱 방법으로
  읽는다(§8.3).
- **Raft에는 상태만, 값은 그때그때(채택) vs 센서 값을 상태에.** 온도·RPM·W는 늘 바뀐다. Raft의 `NodeStatus.hardware`에는 부품별 **건강 단계**(ok·warning·
  critical·unknown)와 바뀔 때만 바뀌는 수(ECC 누적 등)만 쓰고, 값은 `GET /nodes/{key}/hardware`(노드에 묻기)와 5초 표본의 `temp_max_c` 하나로 본다.
- **BMC 자격 증명: 새 리소스 `NodeHardware`(채택, 펜싱 설정 재사용 선택지) vs 펜싱 설정만.** 감시에는 읽기 전용 BMC 계정이 맞다(펜싱 계정은 전원 권한).
  그래도 따로 넣기 귀찮은 운영자를 위해 `bmc: {from_fence: true}`로 펜싱 방법을 그대로 쓸 수 있게 한다. 비밀은 펜싱과 같은 길(Raft, API·watch에서 뺌, admin만).
- **HA 검사 트리: 노드가 잎 결과를 보내고 리더가 셈(채택) vs 노드가 트리를 셈.** 리더만 아는 신호(BMC 전원 읽기, 리스 나이)가 잎에 들어오고, 과반 공유 실패
  판정도 리더가 한다. 노드는 잎 결과 목록만 `CheckReport.parts`로 보낸다(리스 갱신 크기 — 잎 8개 × 1바이트 남짓).
- **편집기: 전용 쪽(채택) vs 지금 대화상자 넓히기.** 트리는 세로로 길어져 대화상자 안 스크롤(지금도 60svh)이 된다. `/alerts/rules/-new`·`/alerts/rules/{name}`
  전용 쪽에 왼쪽 부품 상자·가운데 트리·오른쪽 문장·미리 평가를 둔다. 단일 조건도 같은 편집기(카드 하나)다.
- **CLI: 짧은 식 언어 `--when`(채택) + `-f` vs JSON만.** 셸에서 트리 JSON은 쓰기 어렵다. 작은 문법(§5.3)을 Rust 한 곳에 두고, 출력(`alert rule list`·웹
  "CLI로 보기")은 같은 문법으로 찍는다.

## 3. 조건 트리 (서버 타입, `orbivisor-types/src/alert.rs` + `alert/tree.rs`)

### 3.1 모양

```jsonc
"condition": {                       // 맨 위도 항(Term)이다. 규칙의 for_secs는 맨 위 항의 for_secs와 같은 뜻(둘 다 주면 400)
  "kind": "all",                     // all(그리고) | any(또는) | not(아님)
  "of": [
    { "kind": "node_metric", "metric": "cpu", "op": "gt", "value": 90, "for_secs": 300 },
    { "kind": "any", "of": [
      { "kind": "node_metric", "metric": "mem_percent", "op": "gt", "value": 95 },
      { "kind": "hw_psu_redundancy_lost" } ] } ] }
```

- 항(Term) = 기존 `AlertCondition` 하나 + 덧붙임 칸: `for_secs`(0~86400, 상태 잎과 묶음), `on`(`self` 기본 | `host` — VM 규칙에서 노드 잎만), `within_secs`
  (이벤트 잎, 1~3600, 기본 300 — "지난 N초 안에 일어났음"). `not`은 `{"kind":"not","of":[항 하나]}`(배열 한 칸 — 모양을 `all`·`any`와 맞춤).
- 구현: `AlertCondition`에 `All{of: Vec<Term>}`·`Any{of}`·`Not{of}`를 더하고 `Term`은 손으로 쓴 `Deserialize`(맵에서 `for_secs`·`on`·`within_secs`를 꺼낸 뒤 나머지를
  `AlertCondition`으로 — serde `flatten`은 `deny_unknown_fields`와 같이 못 씀). 모르는 칸 거절은 그대로다.
- **한도**: 잎 16개, 깊이 4(맨 위 묶음 → 묶음 → 묶음 → 잎; `not`도 한 단), 묶음 하나에 항 2~16개(`not`은 1개), `not` 아래 `not` 금지, 묶음 아래 묶음이 같은
  종류(`all` 안의 `all`)면 400 "펴서 쓰세요"(편집기가 알아서 편다). 전체 JSON 16 KiB.
- **검증**(`AlertRuleSpec::validate` 넓힘):
  1. 대상 종류 하나: 잎들의 `subject_kind()`(`on: host`면 `Node`를 VM으로 읽음)가 모두 같아야 한다. 이벤트 잎은 대상을 그 일의 노드·VM으로 바꿔 읽는다
     (`task_failed`·`ha_recovery` → 같은 대상에 "그 노드/VM에서 일어남").
  2. 평가 자리 하나(§3.3).
  3. 트리에 이벤트 잎만 있고 묶음이 없으면 지금과 같은 이벤트 규칙. 트리 안의 이벤트 잎은 `within_secs`로 상태가 된다(규칙은 상태 규칙 — 해제 있음).
  4. 잎 형식은 기존 검사 그대로(문턱 유한, 퍼센트 범위, 글롭 …). `nodes`·`vms` 거르기는 **규칙 단위**(대상 거르기)로만 — 허용 여부는 잎 가운데 하나라도
     금지면 금지.
  5. 긍정 잎 하나 이상: 트리 전체가 `not`만으로 참이 될 수 있으면(예: `not(node_offline)`) 400 "적어도 하나는 '…이면'이어야 합니다" — 모든 노드에 늘 울리는 규칙을 막는다.
- **단일 조건 규칙은 그대로**다: `{"kind":"node_metric",…}` 하나는 잎 하나짜리 트리로 읽고, 쓰기·평가·키·문구가 지금과 바이트 단위로 같다(시험으로 묶음).

### 3.2 평가 (순수, 결정적)

```
eval(term, subject, ctx, timers, now) -> Verdict { truth: True|False|Unknown, value: Option<f64>, matched: Vec<Match> }
Match { path: "0.1", text: "mem_percent 96.1 > 95", value: Some(96.1) }
```

- 잎: 기존 `observe_*`(값을 모르면 `Unknown`), 링크·하드웨어는 노드 레코드의 순수 판정(§7.4), 이벤트 잎은 `ctx.events`(대상의 최근 이벤트 시각)로 `now - t ≤ within`.
- `for_secs`: (규칙, 대상, 경로)마다 "처음 참이 된 때" 타이머. 안이 참이면 타이머 시작(없으면) — `now - since ≥ for`일 때만 참, 거짓이면 타이머 지움·거짓,
  모름이면 타이머를 그대로 두고 모름. 타이머는 메모리(`HashMap<(Uuid, String, String), i64>`)만 — 대상·규칙이 사라지면 지운다.
- 묶음: Kleene. 짧게 끊지 않는다(모든 잎을 본다 — `matched`와 미리 보기 때문, 잎 16개라 싸다).
- 규칙 단계: 맨 위 `truth`를 `Observation{holds, value}`로(모름 → `None`) 바꿔 지금 `advance()`에 넣는다. **상태 기계는 바꾸지 않는다.** `value`는 잎이 하나면 그
  값, 아니면 없음(대신 `matched`).
- `matched`는 참인 잎만(any는 참인 가지만), 8개·한 줄 120바이트까지. `ActiveAlert`에 `matched: Vec<String>`(새 칸, 비면 안 씀 — `ActiveAlert`는 모르는 칸을 받는
  구조라 옛 노드도 읽는다)으로 남기고 firing·반복 때 알림 본문에 싣는다.

### 3.3 평가 자리 (`Locality`)

| 자리 | 잎 |
|---|---|
| `node` | `node_metric`, `vm_metric`, 로컬 풀 `pool_usage`, `vm_failed`, `certificate_expiring`, 이벤트 `task_failed`·`ha_recovery` |
| `leader` | `node_offline`, `node_joined`, `node_power_off`(§7.4), 공유 풀 `pool_usage`*, 백업·SDN·DR·인증서 갱신·적용 묶음, 계획 81의 클러스터 조건 |
| `either` | `node_link_down`, `bond_degraded`, 하드웨어 상태 잎(`hw_*`) — 노드 레코드 하나로 정해지는 순수 판정 |

- 잎이 모두 `node|either` → 노드 평가(5초 tick, 노드 장부). `either` 잎은 노드가 Raft 사본의 **자기** 레코드로 본다.
- 잎이 모두 `leader|either` → 리더 평가(`AlertRule.status.active`). 하나짜리 링크·하드웨어 규칙은 지금처럼 리더(포트·부품마다 경보).
- 섞이면 400 `{"error": "…cpu is evaluated on each node and node_offline on the leader; split them into two rules"}`.
- *공유 풀 `pool_usage`는 지금 "ready인 온라인 노드 가운데 id가 가장 작은 노드"가 본다 — 트리에서도 그 규칙(노드 자리, 평가 노드 하나)을 그대로 쓴다.

### 3.4 포트·부품 단위 경보와 트리

- 하나짜리 `node_link_down`·`hw_*` 규칙은 지금처럼 **포트·부품마다** 경보(키에 `port` — 하드웨어는 `AlertSubject.component` 새 칸, 예 `PSU2`·`nvme0n1`).
- 트리 안에서는 대상이 노드 하나로 접힌다: 잎은 "맞는 포트/부품이 하나라도 있으면 참"이고 그 이름들이 `matched`로 간다(`eno1 down, eno2 down`).

### 3.5 섞인 판·데이터 형식

- 기능 상수 **`rule-builder`**: `all`·`any`·`not`과 덧붙임 칸, `ActiveAlert.matched`, HA 검사의 `when`(§8). 옛 노드는 새 `kind`를 풀지 못하므로 모든 노드가 알릴
  때만 받는다(409 `cluster_upgrading`). 웹은 클러스터 기능이 없으면 편집기를 "카드 하나" 모드로 두고 묶음 단추를 숨긴다.
- 기능 상수 **`hardware-health`**: `NodeStatus.hardware`, `NodeHardware` 종류, `hw_*`·`node_power_off` 조건, `NodeAlertMetric::{TempMax, NetErrors}`, `GET /nodes/{key}/hardware`.
- 데이터 형식 번호는 **그대로 1**(계획 79 `node_joined`·계획 81과 같은 판단 — 새 자료는 기능 상수로 막혀 섞인 판에서 쓰이지 않음). `data-format.txt`에 새 지문 한 줄.
  알고 받아들이는 것: 트리 규칙·하드웨어 규칙을 만든 뒤 노드 하나를 앞 판으로 내려 깔면 그 노드가 규칙을 풀지 못한다(계획 79·81과 같음 — 업그레이드 안내서에
  "되돌리기 전 새 규칙 지우기"를 적는다).
- 기본 안전 규칙 추가(§7.5)를 위해 `status.alerts.defaults_installed: bool`을 **깐 이름 목록** `defaults: [name]`으로 바꾼다(참이면 계획 79의 13개를 깐 것으로 읽음).
  계획 81도 기본 규칙을 더하므로 먼저 main에 들어가는 쪽이 이 장치를 만들고 다른 쪽이 따른다.

## 4. 경보 문구

- 제목은 그대로(`[Orbivisor c] FIRING warning: node-overload on svc01`).
- 본문에 `Condition:`(식 언어 한 줄 — §5.3)과 `Matched:` 줄(참인 잎, 값과 문턱)을 더한다:

```
Rule: node-overload (all)
Condition: node.cpu > 90 for 5m and (node.mem_percent > 95 or hw.psu_redundancy_lost)
Matched: cpu 93.4 > 90 (for 6m 10s); PSU redundancy lost (PSU2: no input)
Subject: node svc01
```

- webhook JSON에 `matched: [{path, text, value}]`(배열), Slack·Teams·ntfy·Gotify는 본문 글에 같은 줄. 웹 경보 목록은 행 아래 작은 글로 `matched`를 보인다.

## 5. API·CLI·선언형·Terraform

### 5.1 API

- `POST/PUT /alert-rules` — 몸 그대로(`condition`이 트리일 수 있음). 400 문구는 문제의 **경로**를 붙인다(`condition.of[1].of[0]: value must be finite`) — 편집기가 그
  카드에 오류를 단다.
- **`POST /alert-rules/-preview`** (루트 `alerts.read`, 기능 `rule-builder`): 몸 `{spec}`(저장 안 함) → 
  `{evaluator, subjects: [{subject, truth, matched, tree: TermResult}], truncated, notes}`. `TermResult`는 트리와 같은 모양에 잎마다 `truth`·`value`·`threshold`.
  - 노드 자리: API가 온라인 노드마다 peer 범위 `AlertPreview{spec}`로 묻는다(노드는 최신 표본·자기 레코드로 평가, 지속 시간은 따지지 않음). 3초 시한, 답하지 않은
    노드는 `unreachable`, 옛 노드는 `unsupported`.
  - 리더 자리: 받은 API가 Raft 사본으로 그 자리에서(리더 메모리의 SDN 관찰이 필요한 잎은 받은 노드가 리더가 아니면 `unknown` + `notes`).
  - 대상 200개까지(`truncated`), 요청 5초에 하나(사용자별, 429).
  - 지속 시간: "지금 참인가"만 본다. `notes`에 "지속 시간(5분)은 따지지 않았습니다"를 넣고, 이미 저장된 같은 규칙이면 노드의 잎 타이머로 "지금 참인 채 3분 10초"를 덧붙인다.
- `GET /alert-rules`의 각 규칙에 계산 칸 `evaluator`(웹 배지)와 `expression`(식 언어 한 줄)을 응답에만 더한다(저장 안 함).

### 5.2 선언형·Terraform

- 선언형 `AlertRule`·`HaCheck` 매니페스트는 그대로 트리를 싣는다(검증·plan 차이 비교는 spec 통째).
- Terraform: `orbivisor_alert_rule`(필드 `condition` Dynamic 필수, `for_secs`·`severity`·`targets`·`repeat_secs`·`send_resolved`·`nodes`·`vms`·`enabled`),
  `orbivisor_ha_check`(`role`·`target` Dynamic·`when` Dynamic·`on_fail`·`grace_secs`·`nodes` Dynamic·`enabled`·`observe`), `orbivisor_node_hardware`(`node` 이름 =
  키, `bmc` Dynamic, 비밀은 write-only `bmc_password_wo` — 기존 `Secret` 장치). 공급자 판 올림·`docs/` 예제.

### 5.3 CLI 식 언어 (`orbivisor-types/src/alert/expr.rs` — 파서·프린터 한 곳)

```
expr   := or
or     := and ("or" and)*
and    := unary ("and" unary)*
unary  := "not" unary | "(" expr ")" [for] | leaf [for] [within]
leaf   := subject "." metric op number unit?        # node.cpu > 90, vm.mem_rss > 4GiB, host.cpu > 80, pool.usage > 85
        | name "(" args? ")" | name                   # node_offline, link_down(ports="eno*", role=any), hw.psu_redundancy_lost
for    := "for" duration                              # for 5m, for 90s
within := "within" duration                           # task_failed(ops=vm-start) within 10m
```

- `orbivisorctl alert rule add node-overload --when 'node.cpu > 90 for 5m and (node.mem_percent > 95 or hw.psu_redundancy_lost)' --severity warning --target ops`
- `alert rule add -f rule.yaml`(spec 통째), `alert rule preview --when '…'`(= `-preview`, 대상·참/거짓/모름·matched 표), `alert rule list`의 조건 열이 식 한 줄.
- 기존 플래그(`--node-metric cpu --gt 90` …)는 그대로(잎 하나를 만든다). `--when`과 함께 주면 오류.
- 프린터는 웹에도 있다(`web/src/rules/expr.ts` — "CLI로 보기"). 같은 시험 표(`crates/orbivisor-types/tests/fixtures/rule-expr.json` — 트리 JSON ↔ 식)로 Rust·TS가 같은 글을 내는지 묶는다.
- `ha-check add … --when 'power_off or (link(bond0) and pool(ceph))'`(같은 문법, HA 잎 이름은 §9.2).

## 6. 웹 그림 빌더 (`web/src/rules/` — 경보·HA 검사가 같이 씀)

### 6.1 쪽 배치

```
┌ 경보 › 규칙 › 새 규칙 ───────────────────────────────────────────────────────────────────────────────┐
│ 이름 [node-overload        ]  심각도 (●경고)  대상 [ops ▾]  ☐ 화면에만        [취소] [저장]            │
├──────────────┬─────────────────────────────────────────────────────┬──────────────────────────────────┤
│ 부품 상자     │  대상: ( 노드 ▾ )   노드: 모두 ▾                      │ 문장으로                          │
│ 🔎 찾기       │  ┌ 모두 맞으면 [그리고 ▾] ─────────────────────────┐  │ "모든 노드에서 CPU가 5분 동안     │
│ 자원          │  │ ▣ CPU  [ > ] [ 90 ] %   [5분 ▾ 동안]      ⋮ ✕  │  │  90%를 넘고, 그리고 메모리가     │
│  CPU·메모리   │  │   ──── 그리고 ────                              │  │  95%를 넘거나 전원 공급 장치     │
│  디스크·망    │  │ ┌ 하나라도 맞으면 [또는 ▾] ─────────────────┐  │  │  이중화가 깨지면 경고합니다."     │
│ 상태          │  │ │ ▣ 메모리 [ > ] [ 95 ] %             ⋮ ✕ │  │  │                                  │
│ 하드웨어 ★    │  │ │   ──── 또는 ────                          │  │  │ 지금 이 규칙이면?  [다시 보기]    │
│  전원·팬·온도 │  │ │ ▣ 전원 공급 장치 이중화 상실          ⋮ ✕ │  │  │  svc01  ● 참   CPU 93 · PSU2     │
│  디스크·메모리│  │ │ [+ 조건]                                  │  │  │  svc02  ○ 거짓 CPU 41            │
│ 네트워크      │  │ └───────────────────────────────────────────┘  │  │  svc03  ? 모름 (응답 없음)       │
│ 백업·DR·SDN   │  │ [+ 조건]  [+ 묶음]                              │  │  ⓘ 지속 시간은 따지지 않음        │
│ 템플릿 ▸      │  └────────────────────────────────────────────────┘  │ CLI로 보기 ▸                      │
└──────────────┴─────────────────────────────────────────────────────┴──────────────────────────────────┘
```

- **대상 먼저**: 맨 위에서 대상 종류(노드·VM·스토리지 풀·백업 …)를 고르면 부품 상자가 그 대상에 맞는 잎만 보인다(VM이면 "호스트 노드의 …" 묶음이 더 나옴).
  평가 자리가 섞이는 잎은 흐리게 하고 ⓘ에 이유("이 규칙은 노드에서 평가됩니다 — 노드 오프라인은 리더가 봅니다")를 단다. 400을 미리 막는다.
- **카드** = 잎 하나. 카드 안은 한 줄 문장처럼: 아이콘·이름 · 비교(`>`/`<`) · 값(단위 고르기 %·MiB/s·°C·개) · "N분 동안"(선택, 이벤트 잎은 "지난 N분 안에").
  잎 고유 칸(포트 글롭·역할·부품 종류·SMART 마모 % …)은 카드를 펼쳐 보인다. 카드 오른쪽 `⋮`: 위로·아래로·묶음으로 감싸기·"아님"으로 바꾸기·복제·지우기.
- **묶음** = 테두리 상자 + 머리 단추 "그리고/또는" 토글(누르면 바뀜 — 모든 연결 글자가 같이 바뀜). 카드 사이에 연결 글자 띠(`그리고`·`또는`)를 그려 읽는 순서
  그대로 보이게 한다. "아님"은 카드·묶음 머리의 빨간 `아님` 칩. 깊이 4·잎 16 한도에 닿으면 단추를 끄고 이유를 보인다.
- **넣기**: 부품 상자에서 끌어 카드 사이·묶음 안에 놓거나(계획 71 `dnd` — 키보드 Space로 잡고 화살표로 칸 고르기·알림 줄), 묶음 안 `[+ 조건]`을 눌러 고르기 상자에서
  고른다(끌기가 어려운 사람·휴대폰). 카드를 끌어 다른 묶음으로 옮긴다. 같은 종류 묶음이 겹치면 편집기가 편다.
- **문장 미리 보기**: `describeTree(tree, t)`(순수, i18n)로 사람 말 한 단락. 한국어는 "…을 넘고, 그리고 …" / "…이거나, 또는 …", 묶음은 괄호 대신 "다음 중 하나라도:"
  들여 쓴 줄로. 영어도 같은 틀. 문장은 저장하지 않는다(서버 `expression`은 식 언어).
- **지금 평가**: 바꿀 때마다 800 ms 늦춰 `POST /alert-rules/-preview`(같은 몸이면 다시 묻지 않음, 429면 기다림). 대상마다 ● 참·○ 거짓·? 모름과 `matched` 한 줄,
  대상 줄을 누르면 트리 카드마다 그 대상의 값·참거짓 점이 붙는다(카드 왼쪽 띠 색). "울릴 대상 N개"가 많으면(> 20 또는 전체의 절반) 노란 띠 "너무 많이 울릴 수 있음".
- **템플릿**(서랍): 고르면 트리를 채움 — 노드 과부하(CPU 5분 > 90 그리고 메모리 > 90), VM 자원 부족(VM CPU 5분 > 95 그리고 호스트 CPU > 85), 하드웨어 위험(PSU 이중화
  상실 또는 팬 고장 또는 온도 위험), 디스크 고장 징후(SMART 실패 또는 재할당·대기 섹터 증가 또는 NVMe 마모 > 90 %), 메모리 오류(정정 불가 ECC 또는 정정 ECC 시간당
  > 10), 업링크 이중화 상실(본딩 저하 또는 업링크 끊김), 스토리지 위험(로컬 풀 > 85 그리고 디스크 쓰기 5분 > N). 템플릿은 `web/src/rules/templates.ts`(정적 자료).
- **오른쪽 아래 "CLI로 보기"**: 식 언어 한 줄 + `orbivisorctl alert rule add …` + YAML(복사 단추).
- 목록 탭: 조건 열은 식 대신 짧은 문장(`describeTree` 첫 줄), 평가 자리 배지(노드·리더), 기본 규칙 배지(그대로). 단일 조건 규칙 편집도 같은 쪽(카드 하나).
- 휴대폰(390): 부품 상자는 `[+ 조건]` 고르기 상자로만, 오른쪽 칸은 아래로 접힌 "문장·지금 평가" 칸.
- 접근성: 트리는 `role="tree"`가 아니라 제목 있는 목록(`ul`/`li`)과 `aria-describedby`로 연결 글자를 읽힘, 토글은 `aria-pressed`, axe 0.

### 6.2 HA 검사 편집기

같은 트리 부품(`RuleTree`)을 HA 잎 팔레트와 다른 머리로 쓴다(`/ha-checks/-new`·`/ha-checks/{name}`, 지금 대화상자는 한 대상 검사 빠른 만들기로 남김):
머리에 역할·실패하면(경고·옮기기·다른 노드에서 켜기·전원 끄기)·grace·**관찰 모드**(§9.4), 오른쪽에 문장("다음이면 svc01의 HA VM을 다른 노드에서 다시 켭니다: …"),
지금 평가(노드마다 참·거짓·모름 — 노드의 최근 `parts`로), 안전 검사 결과(§9.3 — 어긴 가지에 빨간 테두리·이유).

## 7. 하드웨어 감시

### 7.1 원천과 읽는 법 (노드 에이전트 `orbivisord/src/hardware/`)

| 원천 | 읽는 것 | 방법 | 간격 | 없을 때 |
|---|---|---|---|---|
| hwmon | 온도(`temp*_input`·`_crit`·`_max`·`_label`), 팬(`fan*_input`·`_min`·`_alarm`), 전압(`in*_input`·`_alarm`), 전력(`power*`) | `/sys/class/hwmon/hwmon*/` 파일 읽기(밀리 단위). 칩 이름 `name`(coretemp·k10temp·nvme·acpitz …) | 10초(값 캐시) | 소스 `unavailable` |
| EDAC | 메모리 정정(CE)·정정 불가(UE) 오류 수, DIMM 이름 | `/sys/devices/system/edac/mc/mc*/{ce_count,ue_count}`, `dimm*/{dimm_ce_count,dimm_ue_count,dimm_label}` | 60초 | 소스 `unavailable`(모듈 없음·VM) |
| SMART | 전체 판정, ATA 5·187·197·198, 온도, NVMe `critical_warning`·`percentage_used`·`media_errors` | `smartctl --scan-open --json`, `smartctl --json=c -a -n standby /dev/X`(smartmontools ≥ 7.0), RAID 뒤 디스크는 `--scan-open`이 준 `-d megaraid,N` 등 | 30분(바뀌면 화면 "지금 읽기"로 앞당김) | 명령 없음 → `unavailable`, 장치 지원 안 함 → 그 디스크 `unknown` |
| mdraid | 소프트웨어 RAID 저하·재구성 | `/proc/mdstat`, `/sys/block/md*/md/{degraded,sync_action}` | 30초 | 없음(부품 없음) |
| in-band IPMI | 센서(PSU·팬·온도·전압·이중화) 상태와 값, SEL | `/dev/ipmi0`가 있으면 `ipmitool sdr elist full`·`ipmitool sel elist`(자격 증명 없음, KCS) | 센서 60초, SEL 5분(마지막 번호 뒤만) | 장치 없음 → 건너뜀 |
| BMC Redfish | 시스템·섀시 `Status.HealthRollup`, PSU(`Power.PowerSupplies`·`Redundancy` 또는 `PowerSubsystem/PowerSupplies`), 팬·온도(`Thermal` 또는 `ThermalSubsystem`), 메모리(`Systems/{id}/Memory` 상태), 저장 장치(`Storage` 드라이브 상태), 로그(`LogServices/{Sel,Log}/Entries`) | HTTPS Basic(펜싱과 같은 클라이언트·`ca_pem`·`insecure`) | 롤업 60초, 상세는 10분 또는 롤업이 바뀔 때, 로그 5분 | `NodeHardware.bmc` 없음 → 건너뜀 |
| BMC IPMI over LAN | in-band와 같음 | `ipmitool -I lanplus -H … -E sdr elist full` | 60초 | 같음 |
| 네트워크 포트 | 링크·속도·본딩(있음), 오류율(5초 표본 `rx/tx_errors` 있음) | 그대로 + 속도 낮아짐(기억한 속도보다 낮음) 판정 | 5초 | — |

- in-band IPMI와 BMC 센서가 둘 다 있으면 BMC Redfish를 먼저 쓰고 IPMI는 Redfish가 없는 부품만(같은 부품을 두 번 세지 않게 이름으로 맞춤 — 맞추기 어려우면 Redfish만).
- 명령은 `PATH`가 아니라 찾은 절대 경로로, 시한(ipmitool 30초, smartctl 디스크마다 30초), 출력 상한 1 MiB, 동시에 하나(원천마다 한 작업자). 실패는 같은 이유를
  회차마다 적지 않는다(계획 75 `lldpcli`와 같음).
- 위트니스 노드·macOS 노드는 수집하지 않는다(`hardware: None`).

### 7.2 노드 상태 요약 (`NodeStatus.hardware`, Raft — 바뀔 때만 쓰기)

```rust
pub struct NodeHardware {
    pub overall: Health,                     // ok | warning | critical | unknown — 부품의 가장 나쁜 것
    pub sources: Vec<SourceState>,           // {kind: hwmon|edac|smart|mdraid|ipmi|redfish, state: ok|unavailable|error, error?(120B)}
    pub components: Vec<Component>,          // 128개까지(나쁜 것 먼저, 같은 단계는 이름 순)
    pub psu_redundancy: Option<Redundancy>,  // ok | lost | unknown (BMC·IPMI가 알릴 때만)
    pub memory: Option<MemoryErrors>,        // {corrected_total, uncorrected_total, corrected_1h}
    pub bmc: Option<BmcState>,               // {reachable: bool, kind, since?, error?}
}
pub struct Component {
    pub kind: ComponentKind,                 // psu | fan | temperature | voltage | memory | disk | raid | bmc | chassis
    pub id: String,                          // "PSU2", "Fan3", "CPU1 Temp", "nvme0n1", "md0", "DIMM_A1" (64B)
    pub health: Health,
    pub reason: Option<String>,              // "no input power", "below lower critical", "SMART overall-health FAILED", "wear 93 %" (120B)
    pub source: SourceKind,
}
```

- **쓰기 규칙**: 건강 단계·이유·`sources` 상태·이중화·`bmc.reachable`이 바뀌면 바로, 메모리 오류 수는 바뀌면 많아야 1분에 한 번(폭풍 때 Raft 쓰기 묶음), 그밖엔 쓰지
  않는다. 온도·RPM 값은 Raft에 없다.
- **건강 단계 정하기**: BMC·IPMI가 주는 상태(Redfish `Health: OK|Warning|Critical`, IPMI `ok|nc|cr|nr`)를 그대로 따른다. hwmon은 `_crit`·`_alarm`·`_min`이 있을 때만
  (`input ≥ crit` → critical, `≥ max` → warning, 팬 `alarm` 또는 `input < min` → critical, RPM 0인데 `min` 없음 → `unknown`이 아니라 무시 — 꽂히지 않은 팬 헤더가 많다).
  SMART: 전체 판정 실패 → critical, ATA 5·197·198 > 0이 **늘어남**(노드가 마지막 값을 로컬 파일에 기억) 또는 NVMe `critical_warning ≠ 0` → warning, NVMe `percentage_used ≥ 100` → critical.
  EDAC: `uncorrected_total` 늘어남 → critical(그 DIMM), `corrected_1h > 0` → warning(DIMM, 문턱은 경보 규칙이 정함).
- `NodeHardware.ignore`(§7.3)에 든 부품 id는 단계 `ok`로 적고 `reason: "ignored"`(빈 PSU 슬롯·센서 오류로 늘 빨간 것).

### 7.3 BMC 연결과 비밀 (`NodeHardware` 리소스 — 노드마다 하나, id·이름 = 노드)

```jsonc
// PUT /nodes/{key}/hardware-settings   (admin, If-Match)
{ "bmc": { "kind": "redfish", "url": "https://10.0.9.11", "user": "monitor", "password": "…", "system_id": null, "ca_pem": null, "insecure": true },
  // 또는 { "kind": "ipmi", "address": "10.0.9.11", "port": 623, "user": "monitor", "password": "…", "lanplus": true }
  // 또는 { "kind": "from_fence" }  — 이 노드 NodeFence의 첫 redfish/ipmi 방법을 그대로 읽기에 씀
  "inband_ipmi": true,     // /dev/ipmi0가 있으면 씀(기본 참)
  "smart": true,           // 기본 참
  "ignore": ["PSU3"] }     // 부품 id 32개까지
```

- `NodeSpec`은 `deny_unknown_fields`라 `NodeFence`처럼 따로 둔다. 비밀번호는 Raft에 두고 응답은 `has_password`, watch에서 뺌, `Debug`는 `***`(펜싱과 같은 틀 —
  `node_fence.rs`를 본뜸). 비밀번호를 비워 PUT하면 그대로 둔다(펜싱과 같음).
- 권장: BMC에 **읽기 전용 계정**(Redfish `ReadOnly` 역할, IPMI `USER` 권한)을 만들어 쓰라고 화면·안내서에 적는다. `from_fence`를 고르면 노란 글 "전원 권한이 있는 계정으로
  센서를 읽습니다".
- 읽는 쪽은 **그 노드 자신**이다(자기 BMC를 관리망으로). 설정이 있어도 `GET /nodes/{key}/hardware`의 `sources`에 연결 결과를 보이고, "연결 시험" 단추
  (`POST /nodes/{key}/hardware-settings/test` — 롤업 한 번 읽기, 오류는 일반 이유만 — 펜싱 시험과 같은 가림).
- BMC 부하 줄이기: 한 BMC에 동시에 요청 하나, 롤업 60초·상세 10분, 실패하면 1분 → 2 → 4 … 10분까지 물러남, IPMI LAN 세션은 명령마다 닫음(세션 수가 4~8개뿐인 BMC가
  많다), 펜싱(리더가 같은 BMC에 전원 명령)과 겹쳐도 감시는 요청 하나라 세션을 다 먹지 않는다. 화면의 "지금 읽기"는 노드마다 30초에 한 번.

### 7.4 새 경보 조건 (`hw_*` — 평가 자리 `either`, 대상 노드, 하나짜리면 부품마다 경보)

| 조건 | 참일 때 | 칸 |
|---|---|---|
| `hw_psu_redundancy_lost` | `psu_redundancy == lost`, 또는 PSU 부품 둘 이상인데 `ok`가 하나 이하 | — |
| `hw_psu_failed` | PSU 부품 하나라도 `critical` | — |
| `hw_fan_failed` | 팬 부품 `critical` | — |
| `hw_temperature` | 온도 부품이 `level` 이상(BMC·칩의 문턱) | `level: warning|critical`(기본 critical) |
| `hw_disk_failing` | 디스크 부품이 `level` 이상(SMART 실패·섹터 증가·NVMe 경고·마모) | `level`, `wear_percent`(1~100, 기본 90 — NVMe 마모 이 값 이상도 참) |
| `hw_memory_errors` | `uncorrected_total` 늘어남(1시간 안), 또는 `corrected_1h ≥ corrected_per_hour` | `corrected_per_hour`(0~100000, 기본 10, 0이면 정정 불가만) |
| `hw_raid_degraded` | RAID 부품(mdraid·BMC 저장 장치) `warning` 이상 | — |
| `hw_bmc_unreachable` | 설정한 BMC를 3번 이어 읽지 못함 | — |
| `hw_sensor` | 그밖 센서(전압·섀시 침입 …) `level` 이상 | `kinds: [voltage, chassis, …]`, `level` |
| `hw_event` (이벤트) | SEL·Redfish 로그에 `level` 이상 새 항목 | `level`(기본 critical) — 문구에 항목 글(120B) |
| `node_power_off` | (리더) 리스를 잃은 노드의 BMC가 전원 `Off`라고 답함 | — 평가 자리 `leader` |

- 노드 지표 둘을 더한다(5초 표본, 평가 자리 `node`): `NodeAlertMetric::TempMax`(°C — hwmon CPU·보드 온도의 최댓값, 캐시 값), `NetErrors`(물리 포트 `rx+tx errors`
  합/초, 계획 75 표본에서). `node_link_down`에 `speed_drop: bool`(기억한 속도보다 낮게 붙은 포트도 참)을 더한다 — 사용자가 말한 "포트" 경보의 나머지.
- `NodeOffline` 알림의 `detail`에 리더가 아는 전원 상태(이웃 확인·펜싱 결과)를 붙인다: "power: off (BMC)" / "power: on — network or OS problem" / "power: unknown".
  리더는 오프라인이 된 노드에 `NodeFence`가 있으면 한 번 전원을 읽는다(펜싱 경로가 이미 읽으면 그 결과).

### 7.5 기본 안전 규칙 추가 (대상 없음 — 화면에만, 계획 79 틀)

`default-hw-psu-redundancy-lost`(warning), `default-hw-disk-failing`(warning, `level: warning`), `default-hw-memory-errors`(critical, `corrected_per_hour: 0` — 정정 불가만),
`default-hw-raid-degraded`(warning). 하드웨어 원천이 없는 노드에서는 늘 거짓이라 시끄럽지 않다. 온도·팬은 BMC마다 문턱 품질이 달라 기본에서 뺀다(템플릿으로).

### 7.6 웹·CLI

- 노드 상세 새 탭 **하드웨어**: 위에 전체 칩(정상·주의·위험·모름)과 원천 줄("hwmon ✓ · EDAC ✓ · SMART 4개 ✓ · BMC Redfish ✓ 12초 전 · IPMI 없음"), 아래 부품 묶음 카드
  (전원·팬·온도·메모리·디스크·RAID) — 줄마다 이름·단계 칩·값(라이브, `GET /nodes/{key}/hardware`, 10초 폴링, 보일 때만)·이유. PSU는 "2개 중 1개 정상 · 이중화 상실" 띠.
  디스크 줄에 SMART 요약(마모·재할당·온도), "지금 읽기"(admin). 머리 오른쪽 "BMC 설정"(admin 대화상자 — 방법·주소·계정·비밀번호·`from_fence`·무시 목록·연결 시험).
  하드웨어 부품에서 "이 부품 경보 만들기" → 규칙 편집기를 그 잎으로 채워 연다.
- 대시보드: 노드 카드 머리에 하드웨어 칩(주의 이상일 때만), KPI 줄 "하드웨어 이상 n"(0이면 숨김), 인프라 맵 노드 블록에 작은 표(계획 75 지도), 경보 위젯은 그대로.
- 물리 관계(계획 75 포트 칸)에 포트 오류율·속도 낮아짐 표시.
- CLI: `orbivisorctl node hardware <node> [--json]`(원천·부품 표), `node hardware set <node> --redfish URL --user U --password-stdin [--insecure] | --ipmi ADDR … | --from-fence`,
  `node hardware test <node>`, `node hardware ignore <node> PSU3`.

### 7.7 실험실(UTM VM — BMC·센서 없음)에서 시험하기

- 시험 설정 `[test] hardware_root = "/var/lib/orbivisor-test/hw"`: 수집기가 `/sys`·`/proc`·`/dev/ipmi0` 대신 이 아래의 같은 경로를 읽는다(시험 빌드만, 계획 79
  `[test]`와 같음). `scripts/fakehw/`에 시나리오 묶음: `ok/`(coretemp 두 개·팬 셋·EDAC mc0·mdstat 정상), `fan-fail/`(`fan2_input 0`·`fan2_alarm 1`), `hot/`(`temp1_input`
  ≥ `_crit`), `ecc/`(`ce_count` 증가 스크립트), `md-degraded/`. `scripts/fakehw/switch.sh <시나리오>`가 심볼릭 링크를 바꾼다.
- 가짜 명령 `scripts/fakehw/bin/{smartctl,ipmitool}`: 시나리오 디렉터리의 JSON·글을 내보내는 셸 스크립트(`[test] hardware_path`가 `PATH` 앞에 둠).
  SMART 실패·NVMe 마모 93 %·IPMI PSU2 `cr`.
- 가짜 Redfish 서버 `scripts/fake-redfish.py`(표준 라이브러리만, HTTPS 자체 서명): `/redfish/v1/{Systems,Chassis,Managers}`, `Power`·`Thermal`·`Memory`·`Storage`·
  `LogServices`, Basic 인증, `POST /_scenario {psu2: "absent"|"fail", fan3: "fail", log: "…"}`로 상태 바꾸기, 요청 수 세기(`GET /_stats` — 부하 시험). 이 Mac이나
  svc01에서 띄우고 svc01·svc02의 `NodeHardware.bmc`가 가리키게 한다. Rust 시험은 이미 있는 axum `Bmc`를 넓혀 쓴다.
- 실제 기계 확인: 가능하면 x86 서버 한 대(실제 iDRAC·iLO·XCC 또는 `ipmi_sim`)에서 Redfish 경로 차이를 한 번 본다 — 없으면 DMTF 공개 목업(Redfish Mockup Bundle)의 JSON을
  가짜 서버에 넣어 iLO·iDRAC 모양을 시험한다.

## 8. HA 검사 다중 조건

### 8.1 모양

```jsonc
// HaCheckSpec — target 또는 when 하나(둘 다·둘 다 없음 400)
{ "role": "node",                      // 새 역할: 노드 전체(영향받는 VM = 그 노드의 모든 HA VM)
  "on_fail": "fence",
  "grace_secs": 30,
  "observe": true,                     // 관찰 모드(§8.4) — 대응 대신 "했을 일"만 기록
  "when": { "kind": "any", "of": [
    { "kind": "power_off" },
    { "kind": "all", "of": [
      { "kind": "link", "iface": "bond0" },             // 이 링크가 실패하면 참
      { "kind": "pool", "name": "ceph-rbd" } ] } ] } }
```

- 잎(참 = "실패"): 노드가 재는 것 `link{iface}`·`ping{addresses, via, need}`·`pool{name}`(지금 대상 셋 그대로, `degraded`는 거짓 — `degraded: true`를 주면 참),
  `cluster_link{n}`(자동 클러스터 링크 검사), 노드 레코드로 정하는 것 `hardware{component: psu_redundancy|psu|fan|temperature|disk|memory|raid, level}`, 리더가 정하는 것
  `power_off`(§8.3). 묶음 `all`·`any`·`not` — 잎 8개, 깊이 3.
- 역할 `node` 더함: 허용 대응 `warn|migrate|fence`(VM 네트워크·스토리지 하나가 아니라 노드가 위험할 때 — 예: "PSU 이중화 상실 그리고 팬 고장이면 노드를 비움(migrate)").
  지금 역할(`management`·`storage`·`vm`)과 허용표·영향받는 VM 계산(`affects`)은 그대로. 트리 잎의 `pool`은 역할 `storage`·`node`에서만.
- 노드별 덮기 `nodes`는 `when`과 같이 쓰지 못한다(이번 판 — 인터페이스 이름이 노드마다 다르면 검사를 노드마다 나누거나 이름을 맞추라고 안내).

### 8.2 평가

- 노드: `when`의 노드 잎을 5초마다 재서 `CheckReport{name, state: unknown, parts: [ok|degraded|failing|unknown …]}`로 보낸다(잎 순서 = 트리의 노드 잎 깊이 우선 순서,
  spec 리비전 `rev`를 함께 실어 리더가 다른 판의 보고를 버림). 화면용 `NodeStatus.checks`도 같은 칸.
- 리더(`ha_health.rs`): (노드, 검사)마다 `parts`·노드 레코드(`hardware`)·리더 신호(`power_off`)로 트리를 Kleene 평가. **참**이면 grace 재기 시작(지금 `Episode`),
  거짓·모름이면 지움. 리스가 오래된 노드(갱신 두 번 놓침)의 노드 잎은 모름. 그 뒤 대응·`shared`·`blocks`는 지금 길을 그대로 탄다(트리 결과를 지금의 "failing"으로 봄).
- `power_off` 잎: 트리에 이 잎이 있는 검사가 걸린 노드의 리스가 오래되면 리더가 그 노드 `NodeFence` 방법으로 **전원만 읽는다**(5초에 한 번, 시한 15초, 펜싱
  실행기의 `status`). `Off`면 참, `On`이면 거짓, 읽지 못하면 모름. `NodeFence`가 없으면 늘 모름. 전원이 꺼졌음이 확인된 노드의 대응은 끄기 명령 없이 바로 복구
  (펜싱이 꺼짐을 확인한 뒤와 같은 믿음 수준 — 지금 빠른 HA도 BMC의 `Off`를 믿는다).
- 리스를 잃은 노드 전체의 처리(빠른 HA 경로)는 바꾸지 않는다. 다중 조건 검사는 "리스는 살아 있는데 일부가 망가진 노드"와 "BMC가 꺼짐을 알려 기다릴 필요가 없는 노드"를
  위한 것이다 — 안내서에 이 경계를 그림으로 적는다.

### 8.3 펜싱 안전 규칙 (`HaCheckSpec::validate` + 리더)

대응이 `fence`·`restart_elsewhere`인 검사(위험 대응)는:

1. **모름은 절대 실패가 아니다**(Kleene, 맨 위 모름 → 대응 없음). 리스가 오래된 노드의 노드 잎은 모름이다.
2. **가지마다 증거**: 트리를 가지(DNF — `any`를 펴서 얻는 `all` 묶음들, 64개 한도)로 펴서 **가지마다** 긍정 증거 잎이 하나 이상이어야 한다 — 노드가 잰 `link`·`ping`·
   `pool`·`cluster_link` 실패, 또는 `power_off`. `hardware`만으로 된 가지·`not`만으로 된 가지는 400("하드웨어 경고만으로는 노드를 끄지 않습니다 — 대응을 migrate나 warn으로").
   `not`은 긍정 잎과 같은 가지에서만.
3. **공유 장비 규칙 그대로**: 같은 검사가 보고한 노드의 과반에서 참이면 경고만(트리 결과로 셈).
4. **grace 하한 30초**(위험 대응 + `when`), `power_off`만으로 된 가지는 10초 하한(꺼짐 확인이라).
5. **한 번에 한 노드**: 다중 조건 검사의 위험 대응은 클러스터에서 10분 안에 노드 하나만(이미 펜싱 중이거나 다른 노드에 대응했으면 기다림·경고 Task). 리더 자신은
   끄지 않는다(지금 그대로).
6. **관찰 모드 먼저**: 웹은 위험 대응의 새 다중 조건 검사를 `observe: true`로 만든다(API 기본은 거짓 — 선언형·스크립트가 바꾸지 않게). 화면에 "관찰 7일 · 했을 일 0번"
   띠와 "관찰 끝내고 켜기" 단추.
7. 섞인 판: `rule-builder`를 모든 노드가 알 때만(409), 옛 노드가 보고한 `parts` 없는 결과는 모름.

### 8.4 관찰 모드

`observe: true`면 grace를 넘긴 참에 대응 대신 기록 Task `ha-check-observe`(검사·노드·참이 된 가지·잎 값·했을 대응)를 쓰고(검사·노드마다 참이 이어지는 동안 한 번),
경보 조건 `ha_check_observed`(이벤트, 리더, 대상 노드)로 알린다. 웹 검사 목록의 "했을 일" 열이 이 Task 수(7일).

### 8.5 CLI·웹

- `orbivisorctl ha-check add rack-isolation --role node --on-fail fence --grace 30 --observe --when 'power_off or (link(bond0) and pool(ceph-rbd))'`, `ha-check list`의 조건 열이 식,
  `ha-check preview --when …`(노드마다 참·거짓·모름).
- 웹: §6.2. 목록에 "관찰" 배지와 "했을 일" 열.

## 9. 단계

| 단계 | 내용 | 서버 | 의존 |
|---|---|---|---|
| 82-1 | 타입: `Term`·`All/Any/Not`, 손 `Deserialize`, 검증(한도·대상 하나·자리·긍정 잎·경로 붙은 오류), Kleene 평가·타이머·`matched`(순수), 식 언어 파서·프린터, 기능 상수 `rule-builder`, OpenAPI·`gen:api`, 단일 조건 바이트 같음 시험 | 타입 | — |
| 82-2 | 경보 엔진: 노드·리더 평가에 트리, 잎 타이머, `ActiveAlert.matched`, 알림 본문 `Condition`·`Matched`, `POST /alert-rules/-preview`(peer 범위 `AlertPreview`), 목록 `evaluator`·`expression`, CLI `--when`·`-f`·`preview`, Terraform `alert_rule`·`ha_check`, 기본 규칙 설치를 이름 목록으로 | **API·peer** | 82-1 |
| 82-3 | 웹 규칙 편집기: `web/src/rules/`(트리 모델·`describeTree` ko/en·`RuleTree`·카드·묶음·연결 띠·부품 상자·`dnd` 끌기·`[+ 조건]` 고르기·한도), 전용 쪽·목록 열, 지금 평가, 템플릿, CLI로 보기, 휴대폰, axe | 82-2 사용 | 82-2 |
| 82-4 | 하드웨어 수집 1(로컬): `orbivisord/src/hardware/` hwmon·EDAC·SMART·mdraid·in-band IPMI, 건강 단계 판정(순수), `NodeStatus.hardware` 바뀔 때 쓰기, `NodeSample.temp_max_c`, `GET /nodes/{key}/hardware`(peer), `[test] hardware_root`·`hardware_path`, `scripts/fakehw/`, 기능 `hardware-health` | **노드·API** | — (82-1과 나란히) |
| 82-5 | 하드웨어 수집 2(BMC): `NodeHardware` 종류·`/nodes/{key}/hardware-settings`(+`test`), 비밀 가림, `from_fence`, Redfish(롤업·상세·로그)·IPMI LAN, 물러남·동시 하나, `scripts/fake-redfish.py`, 선언형 종류 | **API·노드** | 82-4 |
| 82-6 | 하드웨어 경보: `hw_*`·`node_power_off`·`TempMax`·`NetErrors`·`speed_drop`, 부품 단위 키(`AlertSubject.component`), `NodeOffline` 전원 detail, 기본 규칙 넷, 웹 노드 상세 하드웨어 탭·BMC 대화상자·대시보드 칩·KPI·맵 표·포트 오류, CLI `node hardware …`, 편집기 부품 상자 하드웨어 묶음 | API·웹 | 82-2·82-3·82-5 |
| 82-7 | HA 다중 조건: `HaCheckSpec.when`·역할 `node`·`observe`, 노드 `parts` 보고, 리더 트리 평가·`power_off` 읽기·안전 규칙(DNF 증거·grace·한 번에 하나), 관찰 Task·`ha_check_observed`, 웹 HA 편집기(같은 `RuleTree`)·목록, CLI | **HA** | 82-1·82-3·82-6 |
| 82-8 | 문서(`docs/guide/alerts`→`ha.md`·`cluster.md`·하드웨어 절·업그레이드 되돌리기 안내), 실험실(가짜 sysfs·가짜 Redfish로 svc01·svc02 시나리오), 리뷰 두 번, index | 없음 | 82-1~82-7 |

## 10. 위험과 대책

| 위험 | 대책 |
|---|---|
| **오탐 펜싱**(다중 조건이 넓게 참이 되어 멀쩡한 노드를 끔) | §8.3 일곱 규칙: 모름 ≠ 실패, 가지마다 긍정 증거, 과반 공유 → 경고, grace 30초, 클러스터에서 한 번에 하나, 관찰 모드 먼저, 리더 자신 제외. 시험은 "끄면 안 되는" 경우부터 쓴다(§11). |
| 트리 규칙이 너무 많이 울림(`not`·`or`로 넓어짐) | 긍정 잎 필수, 편집기 지금 평가의 "울릴 대상 N개" 띠, 알림 대상별 보내기 창(계획 60 그대로). |
| 평가 자리 섞임으로 사용자 혼란 | 편집기가 섞일 잎을 흐리게·이유, 서버 400 문구가 나누라고 안내. |
| 잎 타이머가 메모리라 재시작 뒤 늦게 울림 | 받아들임(두 번 울리지 않는 쪽). 문서에 적음. 규칙 단계(pending/firing)는 지금처럼 남는다. |
| **BMC 부하**(느린 BMC를 자주 두드려 BMC가 멈추거나 펜싱 세션을 빼앗음) | 노드 자신만 자기 BMC를 읽음, 동시 하나, 롤업 60초·상세 10분, 물러남, IPMI 세션 명령마다 닫음, "지금 읽기" 30초 제한, 가짜 서버로 요청 수 시험(시간당 ≤ 120). |
| **비밀**(BMC 비밀번호 새는 길) | 펜싱과 같은 틀(Raft에만, 응답 `has_password`, watch 제외, `Debug` 가림, 오류에 주소·출력 없음), IPMI 비밀번호는 환경 변수, 읽기 전용 계정 권장·`from_fence` 경고, Terraform write-only. |
| SMART가 잠든 디스크를 깨움·느린 디스크에 걸림 | `-n standby`, 디스크마다 30초 시한, 30분 간격, 한 번에 하나. |
| BMC·hwmon 문턱 품질이 들쭉날쭉(늘 빨간 센서) | 상태는 BMC 판정을 따르되 `ignore` 목록, 온도·팬은 기본 규칙에서 뺌, 부품별 경보 키라 하나만 꺼도 됨. |
| Raft 쓰기 폭풍(ECC 폭풍·센서 깜박임) | 단계가 바뀔 때만 쓰기, 오류 수는 1분에 한 번, 같은 단계로 돌아오면 쓰지 않음, 부품 128개 상한. |
| 섞인 판·되돌리기 | 기능 상수 둘, 데이터 형식 1 그대로 + 지문, 되돌리기 전 새 규칙 지우기 안내(계획 79·81과 같음). |
| 계획 81과 겹침(기본 규칙 장치·새 조건) | 기본 규칙 설치를 이름 목록으로 바꾸는 일은 먼저 들어가는 쪽이 하고, 조건 목록·웹 `CONDITION_KINDS`는 합칠 때 둘 다(계획 79·80 합치기와 같은 방식). |

## 11. 시험

- 타입(82-1): JSON 왕복(단일 조건 바이트 같음, 트리, 모르는 칸 거절), 한도(잎 17·깊이 5·`not` 두 겹·빈 묶음), 대상 섞임·자리 섞임 400 문구와 경로, 긍정 잎 없음 400,
  Kleene 표(3 × 3 × 연산), 타이머(참→모름→참 이어짐, 거짓에 지움), `matched` 상한, 식 언어 파서 ↔ 프린터 왕복(고정 표 + 무작위 트리 1000개 씨앗 고정), 잘못된 식 오류 위치.
- 엔진(82-2): 노드 평가 트리(`CPU for 5m and mem`) pending → firing → 해제, 잎 `for` 중간 모름, `on: host`, 이벤트 잎 `within`, 리더 평가 트리(링크 + 하드웨어), 포트 접힘·`matched`,
  알림 본문, 노드 재시작 뒤 두 번 안 보냄, `-preview`(노드 셋 중 하나 끊김 `unreachable`·옛 노드 `unsupported`·429·권한), 409 `cluster_upgrading`, OpenAPI, CLI 식 ↔ JSON.
- 웹(82-3): 트리 편집(넣기·감싸기·펴기·옮기기·아님·한도), `describeTree` ko/en 표, 자리 섞임 흐림, 지금 평가 늦춤·같은 몸 안 묻기, 템플릿, 키보드 끌기, axe, 390 폭.
- 수집(82-4·82-5): 가짜 sysfs 시나리오마다 부품·단계(꽂히지 않은 팬 무시, `_crit` 없는 온도 `ok`), EDAC 증가 → 1분 묶음 쓰기, SMART JSON 표본(ATA·NVMe·실패·standby 건너뜀·명령 없음),
  mdstat 저하, ipmitool 출력 표본(ok·cr·ns), Redfish 가짜(옛 `Power`/`Thermal`·새 `PowerSubsystem`/`ThermalSubsystem`, 롤업 바뀔 때만 상세, 401·시한·물러남, 요청 수 상한),
  비밀 가림(응답·watch·로그·오류), `from_fence`, Raft 쓰기 횟수(값만 바뀔 때 0번).
- 하드웨어 경보(82-6): 조건마다 울림·풀림·부품 키, 기본 규칙 넷 설치(이름 목록 — 13개 깐 클러스터에 넷만 더함), `NodeOffline` 전원 detail.
- HA(82-7) — **끄면 안 되는 경우 먼저**: 모름(리스 오래됨)으로 참이 되지 않음, 하드웨어만 가지·`not`만 가지 400, 과반 참 → 경고만, grace 29초 400, 두 노드 동시 참 → 하나만·
  다른 하나 경고, 관찰 모드는 Task만, 리더 자신 안 끔, 옛 노드 보고(`parts` 없음) 모름, spec 리비전 다른 보고 버림. 그다음 끄는 경우: `power_off` 확인 → 끄기 명령 없이
  복구, `link and pool` 둘 다 실패 → 펜싱 요청, 하나만 실패 → 아무것도 안 함. 실제 HA 시험 틀(`tests/ha.rs`)에서 FakeStorage로.
- 실험실(82-8): svc01·svc02에 가짜 sysfs·가짜 Redfish — PSU2 빼기 → 경보(화면·webhook `matched`) → 되돌리기 → 해제, 팬 고장·온도 위험·SMART 실패 템플릿 규칙, HA 관찰 모드 검사
  (`link(가짜 이름) and pool`)가 "했을 일" 기록, 가짜 Redfish 요청 수 1시간 측정.

## 12. 범위 밖

- 대상 사이 셈("노드 두 대 이상이 …", "svc01과 svc02가 둘 다") — 계획 81 `SubjectKind::Cluster` 위에 셈 잎으로 다음에.
- 지난 기록으로 규칙 미리 돌려 보기(백테스트) — 지표 잎만이면 RRD `Min1`으로 가능, 다음에.
- 스위치(상대 장비) 감시: SNMP·gNMI로 ToR 스위치 포트·PSU 읽기. 이번엔 노드 쪽 포트(링크·속도·오류·LLDP)만.
- 광 모듈 진단(`ethtool -m` DOM — 수광 세기·온도), GPU 상태(`nvidia-smi`), 하드웨어 RAID 컨트롤러 전용 도구(`storcli`·`ssacli`) — SMART `-d megaraid`와 Redfish 저장 장치로 대신.
- 펌웨어 판 목록·업데이트(Redfish `UpdateService`), BMC 사용자 관리.
- 하드웨어 예측으로 자동 대응(디스크 실패 예측 → 볼륨 옮기기). HA 검사 역할 `node` + `migrate`가 손으로 켜는 최소한이다.
- 자유 형식 식(임의 산술·함수), 규칙 사이 참조.
