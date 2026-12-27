# 계획 180 변경 예행 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 라우터·유동 IP·로드밸런서·보안 그룹·노드 끄기를 저장하기 전에 끊길 통신과 움직일 VM, 모르는 것을 한 답으로 보인다.

**Architecture:** `orbivisor-types`의 순수 함수가 흐름 하나의 길을 앞뒤 세계에서 셈하고, API의 `POST /rehearsals`가 바뀜을 사본에 쌓아 그 함수와 지금 있는 비우기·보안 그룹 시뮬레이션을 부른다. Raft 쓰기·Task·새 저장 자료형은 없다.

**Tech Stack:** Rust(axum, utoipa, clap), React·TypeScript(vitest)

**Spec:** `docs/superpowers/specs/2026-12-28-plan180-change-rehearsal-design.md`

## Global Constraints

- 읽기 전용: Raft 쓰기·Task 없음. 저장할 때의 검사·권한은 그대로다.
- `changes` 1~16, 기간 기본 7일·최대 90일, 동시에 둘(`state.simulations`), 30초.
- 모르는 것을 "문제없음"으로 보이지 않는다: 모름이 하나라도 있으면 `clear`가 아니다.
- 읽을 권한이 없는 VM의 흐름은 셈하지 않고 NIC 수만 `unknown.hidden_nics`에 넣는다.
- 감사에는 바뀜의 종류와 이름만. 화면 글은 ko·en 둘 다, 지어낸 낱말 금지.
- API 빌드 `JOBS=1`, 시험은 svc01/svc02, GitHub CI 시작 금지, `git commit -a` 금지.
- 커밋 끝: `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>`

## Review Focus

1. 접힌 상대(`/24`, 없음)가 있는 흐름 — 끊김도 안전도 아닌 모름(Task 1).
2. 유동 IP와 LB 둘 다로 들어올 수 있는 VM에서 하나만 지움 — 모름(Task 1).
3. 응답 방향만 막는 라우터 정책 — 끊김으로 잡힘(Task 1).
4. 관측이 하나도 없는 클러스터 — 빈 표와 함께 `partial`, `clear`가 아님(Task 2).
5. 같은 연결이 보낸 쪽과 받는 쪽에 모두 기록됨 — 한 줄로, 수는 더하지 않고 큰 쪽(Task 2).

---

### Task 1: 길 견주기 함수

**Files:**
- Create: `crates/orbivisor-types/src/net_path.rs` (시험은 `mod tests`)
- Modify: `crates/orbivisor-types/src/lib.rs`
- Test: `crates/orbivisor-api/src/ovn_sync/routing_tests.rs`(OVN 행과 견줌)

**Interfaces — Produces:**

```rust
pub struct NetWorld<'a> {
    pub networks: &'a [Network], pub vms: &'a [Vm], pub routers: &'a [Router],
    pub fips: &'a [FloatingIp], pub lbs: &'a [LoadBalancer],
    /// 라우터 id → 첫 게이트웨이 후보. 없는 라우터는 외부가 닫혔다
    pub gateways: &'a BTreeMap<Uuid, Uuid>,
}
pub enum CutReason { Rule, PolicyDrop, NoRoute, NoAddress, NoMember, NoGateway, EndpointStops } // snake_case
pub enum PathChange { Same, Changed, Cut(CutReason), Unknown }
pub struct PathIndex<'a>;                      // 주소·네트워크·라우터 찾기표
impl<'a> PathIndex<'a> { pub fn new(world: &NetWorld<'a>) -> Self; }
/// 기록 하나(기록한 NIC 쪽)의 길을 앞뒤로 견준다
pub fn compare(before: &PathIndex<'_>, after: &PathIndex<'_>, key: &FlowKey) -> PathChange;
```

규칙(설계 5절에 더해 여기서 정한 것):
- 목적지를 찾는 차례: 같은 네트워크의 서브넷 → LB 주소 → 유동 IP → 라우터. 단순 네트워크에서 나간 것은 목적지가 유동 IP·LB 바깥 주소일 때만 셈하고 나머지는 `Same`.
- 라우터: 정책을 우선순위 큰 것부터(첫 맞음), 다음은 가장 긴 접두(길이가 같으면 붙은 네트워크가 고정 경로보다 먼저), 외부가 있으면 `0.0.0.0/0`.
- `reroute`와 다음 홉이 안쪽인 고정 경로는 길을 `Via(다음 홉)`까지만 안다: 앞뒤가 같으면 `Same`, 다르면 `Unknown`.
- 응답 방향도 정책을 본다. 포트 조건이 있는 정책은 응답의 목적지 포트를 모르므로 범위 끝이 1024 미만이면 맞지 않음, 아니면 `Unknown`.
- LB: `load_balancer::vips`로 백엔드 집합을 셈한다. 뒤가 비면 `Cut(NoMember)`, 앞의 백엔드가 하나라도 빠지면 `Changed`, 더해지기만 하면 `Same`. 리스너·주소가 없어지면 `Cut(NoAddress)`.
- 외부: 붙은 유동 IP가 있으면 그 주소, 없으면 SNAT 주소와 첫 게이트웨이가 길에 든다.
- `in` 기록은 가능했던 길의 집합이다: 안쪽 상대면 직접·라우터, 그리고 그 NIC·포트가 구성원인 LB, 바깥 상대면 유동 IP와 LB 바깥 주소(SNAT를 끈 라우터면 직접도). 앞의 집합이 비면 `Unknown`.
- 길을 못 찾은 앞은 `Unknown`. 바뀜과 무관해 앞뒤가 똑같이 "못 찾음"이어도 `Unknown`이다.

- [ ] **Step 1: 실패하는 시험.** 표본: `web`(10.10.0.0/24)·`db`(10.20.0.0/24)를 라우터 `r1`이 잇고 외부 `ext`(203.0.113.0/24, SNAT 203.0.113.10), VM `w1`·`w2`(web)·`d1`(db), 유동 IP 203.0.113.50 → `w1`, LB 10.10.0.100:80과 바깥 203.0.113.60:80 → `w1`·`w2`:8080.

| 시험 | 바뀜 | 흐름 | 기대 |
|---|---|---|---|
| `same_network_is_direct` | 라우터 지움 | w1→w2 5432 | `Same` |
| `losing_an_interface_cuts` | `db` 인터페이스 뺌 | w1→d1 5432 | `Cut(NoRoute)` |
| `drop_policy_cuts` | web→db tcp 5432 drop | w1→d1 5432 / 5433 | `Cut(PolicyDrop)` / `Same` |
| `reply_drop_policy_cuts` | db→web drop(포트 없음) | w1→d1 5432 | `Cut(PolicyDrop)` |
| `reply_port_policy_is_unknown` | db→web tcp 1024-65535 drop | w1→d1 5432 | `Unknown` |
| `reroute_to_a_vnf_is_unknown` | web→db reroute 10.10.0.9 | w1→d1 5432 | `Unknown` |
| `detaching_a_fip` | 유동 IP 떼기 | w1→198.51.100.1 443 / 바깥→w1 22 | `Changed` / `Cut(NoAddress)` |
| `losing_external` | 외부 지움 | w2→198.51.100.1 443 | `Cut(NoRoute)` |
| `losing_the_last_gateway` | `gateways` 비움 | w2→198.51.100.1 443 | `Cut(NoGateway)` |
| `gateway_moves` | 첫 후보 바뀜 | w2→198.51.100.1 443 / w1→같음 | `Changed` / `Same` |
| `lb_members` | w2 뺌 / 모두 뺌 / w3 더함 | w1→10.10.0.100 80 | `Changed` / `Cut(NoMember)` / `Same` |
| `one_of_two_ways_in` | 유동 IP 떼기 | 바깥→w1 8080 | `Unknown` |
| `folded_peer_is_unknown` | 라우터 지움 | 상대 10.20.0.0/24, 없음 | `Unknown` |
| `simple_network_is_outside` | 라우터 지움 | 단순 네트워크 VM→198.51.100.1 | `Same` |

`w1`은 유동 IP가 있어 `gateway_moves`에서 `Same`이다(분산 NAT). 정적 경로의 가장 긴 접두와 IPv6 상대도 한 시험씩.

- [ ] **Step 2:** `cargo test -p orbivisor-types net_path` → 컴파일 실패를 확인
- [ ] **Step 3:** `net_path.rs` 구현
- [ ] **Step 4:** 같은 명령 → 모두 통과
- [ ] **Step 5: OVN과 견주는 시험** `net_path_agrees_with_nb_rows`: 위 표본을 `desired_routing`에 넣어 나온 `nat`의 `external_ip`, `load_balancers`의 `vips`, `routes`가 `PathIndex`의 외부 주소·백엔드·경로와 같음을 단언한다. 라우터 외부가 다른 네트워크의 유동 IP와, 서브넷 밖 주소를 가진 LB 구성원도 넣는다(둘 다 양쪽에서 빠져야 함).
- [ ] **Step 6: 커밋** `feat(types): 흐름 하나의 길을 바꾸기 전과 뒤로 견줌(계획 180)`

### Task 2: `POST /rehearsals`

**Files:**
- Create: `crates/orbivisor-types/src/rehearsal.rs`(요청·답, 모으기), `crates/orbivisor-api/src/rehearsals.rs`
- Modify: `crates/orbivisor-api/src/{lib,authz_routes,openapi,routing,load_balancers,simulate_api,flow_suggestions}.rs`(지금 있는 검사·비우기를 `pub(crate)`로만)
- Test: `crates/orbivisor-api/tests/rehearsals.rs`(`FakeStorage`, 가짜 `flow_source`)

**Interfaces — Consumes:** Task 1의 `NetWorld`·`PathIndex`·`compare`; `flow_suggestions::simulate_change`; `simulate_api::drain`; `ovn_sync::nb::gateway_candidates`·순위.

**Produces:**

```rust
pub struct RehearsalRequest { pub changes: Vec<Change>, pub window: Option<Window> }   // deny_unknown_fields
#[serde(rename_all = "snake_case")]
pub enum Change {
    NodeOff { node: String, remove: bool },
    SecurityGroups(PolicyChange),
    Router { name: String, spec: Option<RouterSpec> },
    FloatingIp { name: String, spec: Option<FloatingIpSpec> },
    LoadBalancer { name: String, spec: Option<LoadBalancerSpec> },
}
pub enum Effect { Moves, Stops, LeftBehind, Unprotected }                              // snake_case
pub struct VmEffect { pub vm: Uuid, pub vm_name: String, pub effect: Effect, pub to: Option<String>, pub reason: Option<SimRefused> }
pub struct FlowEnd { pub address: Option<Cidr>, pub peer: Option<PeerRef>, pub name: Option<String> }
pub struct FlowLine { pub from: FlowEnd, pub to: FlowEnd, pub proto: u8, pub port: u16, pub count: u64, pub last_ms: i64, pub reason: Option<CutReason> }
pub struct Refusal { pub change: usize, pub code: String, pub message: String }
pub struct Unknowns { pub unobserved_nics: u64, pub hidden_nics: u64, pub flows: u64, pub incomplete_nodes: Vec<String>, pub truncated: bool }
pub enum RehearsalVerdict { Clear, Partial, Impact }
pub struct Rehearsal { pub revision: u64, pub window: Window, pub verdict: RehearsalVerdict, pub refused: Vec<Refusal>,
    pub cut: Vec<FlowLine>, pub changed: Vec<FlowLine>, pub opened: Vec<FlowLine>, pub more: u64,
    pub vms: Vec<VmEffect>, pub hidden_vms: u32, pub readiness: Option<HaReadiness>, pub unknown: Unknowns }
pub const MAX_LINES: usize = 200;   // 목록마다, 수 큰 것부터. 넘는 것은 more
```

권한(바뀜마다, 저장할 때와 같거나 더 엄격): 라우터는 그 객체의 `network.config`와 앞뒤 인터페이스 네트워크 모두의 `network.config`, 새 외부의 `network.assign`. 유동 IP는 `check_fip_patch`와 `check_target`. LB는 `patch`와 같은 `require_members`. 새 이름이면 폴더의 `require_new`. 보안 그룹은 그 그룹·VM을 저장하는 권한. `node_off`는 노드의 `node.maintain`, `remove`는 루트 `cluster.admin`. 경로표는 `Handler`이고 `require_anywhere(network.flows)` 또는 루트 `cluster.read`가 먼저다.

스펙 검사는 저장과 같은 함수(`check_router`·`check_target`·`check_lb`)이고 틀리면 그 오류로 끝난다. `check_lost_fips`·`check_lost_lbs`와 라우터의 남은 인터페이스만 `refused`로 바꾼다. 비운 주소는 저장과 같은 `fill_external`·`pick_address`로 채운다.

볼 흐름: 바뀐 라우터(앞뒤)의 인터페이스 네트워크, 바뀐 유동 IP·LB가 속한 라우터의 네트워크, 멈추는 VM, 첫 게이트웨이가 바뀌는 라우터의 네트워크에 있는 NIC. 막힌 기록(`deny`)은 빼고, 관측되지 않은 NIC는 `unobserved_nics`.

- [ ] **Step 1: 실패하는 시험**
  - `lines_merge_both_sides`(types): 같은 연결의 `out` 7개와 `in` 5개 → 한 줄, 수 7.
  - `verdict_needs_everything_known`(types): 모름만 있으면 `Partial`, `changed`만 있어도 `Impact`, 아무것도 없으면 `Clear`.
  - `router_interface_removed_lists_the_flow_and_the_refusal`: 200, `cut[0].reason == "no_route"`, 유동 IP가 있으면 `refused[0].code == "fip_in_use"`.
  - `changes_stack_in_order`: 유동 IP 떼기 다음 라우터 외부 지우기 → `refused` 비어 있음.
  - `node_off_reports_moves_stops_and_left_behind`, `node_off_last_gateway_cuts_external_flows`.
  - `nothing_observed_is_partial`: 관측 없음 → `verdict == "partial"`, `cut == []`.
  - `someone_elses_flows_are_only_counted`: 권한 없는 VM → `hidden_nics > 0`, 답의 글 전체에 그 VM의 이름·id·주소가 없음, 정책의 포트를 바꿔도 답이 같음.
  - `needs_the_right_to_save`: `network.config` 없음 403, 볼 수 없는 라우터 404, `remove` 비관리자 403.
  - `limits`: `changes` 0·17개 400, 자리 둘이 찼으면 429 `simulation_busy`.
  - `writes_nothing`: 부른 뒤 리비전이 그대로.
- [ ] **Step 2:** `JOBS=1`로 `cargo test -p orbivisor-api --test rehearsals` → 컴파일 실패를 확인
- [ ] **Step 3:** 자료형과 핸들러 구현. 셈은 `spawn_blocking`과 `TIMEOUT` 안에서
- [ ] **Step 4:** 시험 통과. 경로표·OpenAPI·데이터 형식 지문 시험도 통과(`DATA_FORMAT`은 그대로)
- [ ] **Step 5:** 웹 자료형(`web/src/api/schema.d.ts`)을 다시 만들고 `web/src/audit/i18n/{ko,en}.json`에 경로 이름을 더한다(`npx vitest run src/audit`)
- [ ] **Step 6: 커밋** `feat(api): 변경 예행 POST /rehearsals(계획 180)`

### Task 3: CLI

**Files:** Create `crates/orbivisorctl/src/rehearse.rs`; Modify `crates/orbivisorctl/src/{main,cli}.rs`

**Produces:** `orbivisorctl rehearse -f <파일>`(YAML·JSON: `changes:` 목록이나 요청 몸 그대로, `-`는 표준 입력), `rehearse node-off <노드> [--remove]`, `rehearse router|fip|lb <이름> --delete`, 함께 쓰는 `--window 7d`. 끝 코드: `clear` 0, `impact` 2, `partial` 0과 표준 오류에 모르는 것 한 줄(`--strict`면 2), 요청 실패 1.

선언 파일(`apply -f`)을 그대로 받는 것은 하지 않는다: 선언형 종류는 세 가지보다 훨씬 많아 조용히 빠지는 것이 생긴다. 모르는 종류는 서버가 400으로 거절한다.

- [ ] **Step 1: 실패하는 시험** `rehearse_args_build_the_body`, `verdict_exit_codes`, `output_lists_unknowns_last`(표 차례: 결론, 거절, 끊김, 다시 맺음, VM, 모름)
- [ ] **Step 2:** `cargo test -p orbivisorctl rehearse` 실패 확인 → 구현 → 통과
- [ ] **Step 3: 커밋** `feat(cli): orbivisorctl rehearse(계획 180)`

### Task 4: 화면

**Files:**
- Create: `web/src/rehearsal/{api.ts,RehearsalResult.tsx,RehearseButton.tsx,RehearsalResult.test.tsx,RehearseButton.test.tsx}`, `web/src/rehearsal/i18n/{ko,en}.json`
- Modify: `web/src/routing/{RoutersPage,FloatingIpsPage,PoliciesSection}.tsx`, `web/src/lb/LoadBalancersPage.tsx`, `web/src/nodes/NodeActions.tsx`, `web/src/security-groups/SecurityGroupPage.tsx`

**Produces:** `<RehearseButton changes={() => Change[]} />`("미리 보기"/"Preview", 결과를 단추 아래에 폄), `<RehearsalResult result={Rehearsal} />`. 입력이 바뀌면 앞 결과를 지운다.

- [ ] **Step 1: 실패하는 시험**
  - `partial은 초록이 아니다`: `verdict: "partial"` → 성공 색 배지 없음, "확인하지 못한 것이 있음"과 까닭이 보임.
  - 끊김이 있으면 표에 보낸 쪽·받는 쪽·포트·마지막 때·까닭, 저장 단추는 그대로 눌림.
  - `refused`가 있으면 맨 위에 보임. 403이면 단추 자리에 권한 글.
  - 라우터·유동 IP·LB 지우기 창과 노드 유지보수 창에서 단추가 올바른 `changes`를 보냄.
  - 보안 그룹의 지금 돌려 보기 시험은 그대로 통과(묶음마다의 표는 두고 결론 줄만 같은 부품으로).
- [ ] **Step 2:** `npx vitest run src/rehearsal` 실패 확인 → 구현 → `src/rehearsal src/routing src/lb src/nodes src/security-groups` 통과, `tsc`·eslint·prettier 통과
- [ ] **Step 3: 커밋** `feat(web): 저장하기 전에 미리 보기(계획 180)`

### Task 5: 안내서, 전체 시험, 실험실, 합치기

**Files:** Modify `docs/guide/{network,flows,ha}.md`, `docs/index.md`, 설계 문서(실험실 결과)

- [ ] **Step 1:** 안내서: 쓰는 법, 결론 셋의 뜻, 모르는 것(관측 안 된 NIC, 게스트 방화벽, LB 구성원 건강, VNF 뒤). 다른 제품과 견주는 글은 공식 문서로 확인한 것만.
- [ ] **Step 2:** 서버 전체 시험과 웹 시험(`npx vitest run --shard=i/3 --maxWorkers=3` 셋). 기대: `### RESULT` 모두 ok
- [ ] **Step 3:** 새 판을 만들어(파일 복원 도우미 이미지도 함께) 실험실에 올리고 예측과 실제를 견준다: 라우터 인터페이스 빼기, 유동 IP 떼기, 노드 끄기. 예측한 끊김만 실제로 끊기고 예측하지 않은 것은 이어져야 한다. 노드 재부팅은 하지 않는다.
- [ ] **Step 4:** 보안 검토(권한, 가리기, 떠보기, 비용)와 코드 검토 → 고침 → main에 합치고 푸시
