# 계획 139-3 — 라우터 정책(서비스 체이닝)

가지 `plan139-3-router-policy`(작업 공간 `~/ai-pjt/opLite-wt/p139-3`). 설계 `docs/superpowers/specs/2026-12-20-plan139-nfv-design.md`
§139-3·§보안·§시험의 셋째 조각. 라우터에 "이 네트워크에서 들어온 이런 트래픽은 저 VNF로 돌려라·버려라·그대로 보내라"는 정책을 둔다.
OVN `Logical_Router_Policy`를 그대로 쓰고, 정책을 들어온 네트워크로 이어 걸면 방화벽 → IDS 같은 차례(체이닝)가 된다.

원칙
- 사용자는 OVN 조건식을 쓰지 않는다. 구조화된 칸(들어온 네트워크·출발·목적지 CIDR·프로토콜·포트)에서 서버가 `match`를 만든다.
- 바꾸는 길은 정적 경로와 같다: 라우터 만들기·`PATCH /routers/{key}`의 `policies`(목록 통째로). CLI가 읽어 고쳐 쓴다
  (`router policy add/remove`). 경로에 따로 끝점이 없으므로 정책에도 두지 않는다.
- 빈 목록은 저장하지 않는다(옛 자료와 바이트가 같다). 기능 상수 `router-policies`: 정책이 든 스펙은 모든 노드가 알릴 때만 받는다
  (옛 노드는 `RouterSpec`의 모르는 칸을 거절한다 — 409 `cluster_upgrading`).

## 단계

1. **형식·검사(orbivisor-types `router.rs`)** — `RouterPolicy{priority, from_network?, source?, destination?, protocol?, ports?,
   action, description?}`, `PolicyProtocol`(tcp·udp·icmp), `PolicyAction`(`{"reroute": {"nexthop": IP}}`·`"drop"`·`"allow"`),
   `RouterSpec.policies`(64개까지). 검사: 우선순위 1..=32767·겹치지 않음, `from_network`는 이 라우터 인터페이스, 출발·목적지·다음
   홉 같은 체계, 포트는 tcp·udp일 때만, 조건 하나 이상, 설명 200자. 기능 `ROUTER_POLICIES = "router-policies"`(bootstrap 기능
   목록, upgrade.rs 섞인 판 단언 — 정책 있는 라우터 만들기 409).
2. **API(orbivisor-api `routing.rs`)** — 만들기·`PATCH`에 `policies`. 정책이 있으면 `require_feature(ROUTER_POLICIES)`. 다음 홉은
   붙은 서브넷 안(정적 경로와 같은 검사). 정책을 바꾸면 그 라우터 인터페이스 네트워크 모두의 `network.config`(경로와 같다). 감사
   `router policies r1 (N)`. 선언형 라우터의 바꿀 칸에 `policies`. 네트워크 주인의 떼기(`DELETE /networks/{key}/router`)는 그
   네트워크에서 들어온 것을 고르던 정책도 함께 뺀다(남기면 라우터 스펙이 검사를 넘지 못한다).
3. **OVN(`ovn_sync/nb.rs`)** — `policy_match(policy, inport)`(순수 함수 — 보안 그룹의 `acl_match`처럼 OVN 쪽에 둔다, 접두사 0은
   `ip4`·`ip6`), `PolicyRow{priority, match, action, nexthops, external_ids}`; `from_network`가 라우터 포트가 된
   인터페이스가 아니면 그 정책은 쓰지 않는다. 읽기에 `Logical_Router_Policy`(태그 조건)·라우터 `policies` 칸, 견주기는 경로처럼 내용
   으로 짝짓기(내 표시가 있는 행만). 비면 넣기 연산에 `policies`를 쓰지 않는다(옛 NB 그대로). 가짜 OVSDB에 표와 칸.
4. **자료 형식** — `data_format` 시험, `data-format.txt`에 같은 번호 줄.
5. **CLI(orbivisorctl)** — `router policy add R --priority N [--from NET] [--source CIDR] [--destination CIDR] [--protocol P
   [--ports A[-B]]] (--reroute IP | --drop | --allow) [--description T]`, `router policy remove R N`, `router get`의 정책 표.
6. **웹** — 라우터 서랍에 "정책" 표(우선순위·조건·동작·설명, 빼기)와 더하기 폼, ko·en. `pnpm gen:api`.
7. **안내서** — `docs/guide/network.md` "### 라우터 정책과 서비스 체이닝"(방화벽 → IDS 예·그림·보안), 하지 않는 것 목록·견주기 표.

## 보안

- `match`는 서버가 만든다: 인터페이스 이름은 서버가 정한 `opl-lrp-<네트워크 id>`, CIDR은 엄격히 읽은 `Cidr`(주소와 숫자만),
  포트는 `PortRange`(숫자), 프로토콜은 enum. 사용자 글은 `description`뿐이고 OVN에는 들어가지 않는다(Raft에만).
- 권한은 라우터 편집과 같다(라우터의 `network.config` + 정책을 바꾸면 모든 인터페이스 네트워크의 `network.config`).
  `from_network`는 그 라우터의 인터페이스만 — 정책은 그 라우터를 지나는 트래픽만 바꾼다.
- 64개 상한, 우선순위 범위·겹침 검사, 다음 홉은 붙은 서브넷 안.
- NB에서는 내 꼬리표가 있는 정책 행만 맞추고, 관리자가 넣은 행은 둔다.

## 시험

- 단위(types): 저장 모양(빈 목록 → 칸 없음), 검사 표, `match` 만들기(체계·프로토콜·포트·inport 따옴표).
- 단위(ovn_sync): 바라는 행, 가짜 NB에 넣기·바꾸기·빼기, 다시 맞추면 연산 0개, 관리자 행 남김, 정책 없는 라우터의 넣기 연산.
- API: 정책 만들기·바꾸기·검사 400, 다음 홉 밖 400, 409 `cluster_upgrading`, 권한(인터페이스 네트워크의 `network.config`).
- CLI 인자 읽기, 웹 표·폼 시험.
- 랩·실제 OVN은 이번에 하지 않는다(소크 시험이 돈다) — OVN 정책은 sdn 다중 노드 시험(CI)에서 본다.
