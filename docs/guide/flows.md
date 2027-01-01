# 흐름 관측과 보안 그룹 제안

VM NIC마다 **새 연결의 머리와 판정**(누가·누구에게·어느 프로토콜·포트로, 허용·막힘·막힐 뻔함, 어느 규칙)을 모아 보고, 그 흐름에서
**보안 그룹을 제안**받아 기록된 흐름에 **돌려 본** 뒤 **기록 전용**(audit)으로 걸었다가 **집행**으로 올린다(계획 89). 페이로드는 모으지 않는다.
웹은 **인프라 › 방화벽**의 탭 셋(보안 그룹·흐름·제안)과 VM 상세 **모니터 › 흐름**, CLI는 `orbivisorctl flow …`·`security-group hits|simulate|mode`다.
설계는 [흐름 관측 → 보안 그룹 제안 설계](../superpowers/specs/2026-12-06-flow-sg-design.md), 보안 그룹 자체는 [네트워크 › VM 방화벽](network.md#vm-방화벽-보안-그룹).

- [한 장으로](#한-장으로)
- [쓸 수 있는 때와 권한](#쓸-수-있는-때와-권한)
- [관측 켜기](#관측-켜기)
- [흐름 보기](#흐름-보기)
- [규칙 맞은 수](#규칙-맞은-수)
- [제안](#제안)
- [돌려 보기](#돌려-보기)
- [적용: 기록만 → 집행](#적용-기록만--집행)
- [지켜보기와 경보](#지켜보기와-경보)
- [어떻게 모으나](#어떻게-모으나)
- [보관·상한·성능](#보관상한성능)
- [사생활](#사생활)
- [NSX Intelligence·Calico와 견줌](#nsx-intelligencecalico와-견줌)
- [한계](#한계)

## 한 장으로

```mermaid
flowchart LR
  W["관측 FlowWatch<br/>범위·기간(기본 7일, ≤30일)"] --> P["집행 평면<br/>nftables NFLOG · OVN ACL 로그"]
  P --> C["노드 수집기<br/>분 칸(60분)"] --> S["노드 flows.redb<br/>시간 칸 30일"]
  S --> Q["GET /flows · /flows/live · …/hits<br/>(노드에 묻고 합침)"]
  Q --> G["제안 FlowSuggestion<br/>묶음·원격 그룹 규칙·확신도·근거"]
  G --> SIM["돌려 보기<br/>막힐 흐름·풀릴 흐름"] --> A["적용(기록만)<br/>would_deny 기록"] --> E["집행<br/>막은 수 · flow_denied 경보"]
```

```bash
orbivisorctl flow watch create --folder /shop --days 7          # 1. 관측(기본 꺼짐 — 범위·기간을 정해 켠다)
orbivisorctl flow top --folder /shop                             # 2. "지금"(지난 10분) 흐름
orbivisorctl flow list --folder /shop --group-by vm-pair --since 7d
orbivisorctl flow suggest --folder /shop                         # 3. 제안(셈이 끝날 때까지 기다림)
orbivisorctl flow suggestion simulate suggestion-1a2b3c4d        # 4. 돌려 보기
orbivisorctl flow suggestion apply suggestion-1a2b3c4d           # 5. 기록만으로 적용(지켜보기 14일)
orbivisorctl security-group hits sg-web                          #    막힐 뻔한 것(would_deny)이 0인지
orbivisorctl flow suggestion enforce suggestion-1a2b3c4d         # 6. 집행
```

## 쓸 수 있는 때와 권한

- **기능.** 모든 노드가 이 판이어야 한다: `sg-remote-group`(원격 그룹 규칙), `sg-audit`(기록만 모드), `flow-observe`(관측·흐름·`/flows`·권한
  `network.flows`·경보 `flow_denied`), `flow-suggestions`(제안·돌려 보기·적용). 섞인 판에서는 새 끝점·칸이 409 `cluster_upgrading`, 웹은 탭을 숨긴다.
- **`network.flows`**(32번째 권한, 내장 `operator`에 있고 `viewer`에 없음 — 흐름은 누가 누구와 말하는지 드러내 민감하다): 관측 만들기·바꾸기·지우기,
  흐름 읽기, 제안 만들기·읽기·돌려 보기. 범위의 **VM마다** 본다 — 폴더 grant 사용자는 자기 폴더 VM의 흐름만 보고, 볼 수 없는(`system.read`가 없는)
  상대 VM은 주소만(`peer_ref.kind: vm_hidden`, 이름·id 없음). 자세히는 [접근 › `network.flows`](access.md).
- **적용·집행**은 그룹 쓰기(`network.config` — 새 그룹이면 루트, 고칠 그룹마다)와 NIC를 바꿀 VM마다 `vm.config`. 하나라도 없으면 403이고 아무것도 바뀌지 않는다.
- **울타리 토큰**(계획 88)은 `vms` 범위나 울타리 레이블을 모두 담은 `labels` 범위의 관측만 만든다(폴더·네트워크·그룹 범위는 403 `fence_violation`).

## 관측 켜기

관측(`FlowWatch`, Raft 리소스)은 **어느 VM NIC의 새 연결을 언제까지 기록하나**다. 기본은 아무것도 기록하지 않는다.

```bash
orbivisorctl flow watch create --folder /shop --days 7 --note "3계층 정리"   # 폴더(하위 폴더 포함, --no-recursive)
orbivisorctl flow watch create --vm web-1 --vm web-2 --days 1
orbivisorctl flow watch create --network tenant-a --denied-only            # 막힌 것만
orbivisorctl flow watch create --security-group sg-web
orbivisorctl flow watch create --label tier=web --label app=shop
orbivisorctl flow watch list          # NAME SCOPE LOG NICS UNTIL STATE NOTE
orbivisorctl flow watch extend fl-shop --days 14   # 지금부터 14일 뒤까지(줄이기도 됨)
orbivisorctl flow watch delete fl-shop
```

- **범위는 하나만**: VM들, 폴더(기본 하위 포함 — 나중에 폴더에 든 VM도 덮음), 네트워크(그 네트워크에 붙은 NIC만), 보안 그룹(그 그룹을 건 NIC만), 레이블
  (모두 맞는 VM). 템플릿과 `user` 네트워크 NIC는 관측하지 않는다. API는 `POST /flow-watches {name?, spec: {scope, until, log: {allowed, denied}, note?}}`.
- **기간**은 `until`(유닉스 초) — 지금부터 30일 안, CLI 기본 7일. 끝나면 `expired`, 7일 뒤 지운다. 끝나지 않은 관측 64개·NIC 5,000(409 `flow_watch_limit`),
  남겨 둔 것까지 256개.
- **기록만 그룹을 단 NIC는 늘 막힘(`would_deny`)을 기록한다** — 관측이 없어도(기록만 단계가 그 기록으로 판단하므로).
- 웹: 방화벽 › 흐름의 관측 띠 "관측 n개 · NIC n개"와 **관측** 서랍, VM 모니터 › 흐름의 "이 VM 관측".

## 흐름 보기

```bash
orbivisorctl flow top --folder /shop --minutes 10        # 분 칸(지난 1~60분), 기본 상대마다
orbivisorctl flow list --vm web-1 --since 7d --group-by port
orbivisorctl flow list --security-group sg-db --verdict deny,would_deny
orbivisorctl -o json flow list --folder /shop --group-by vm-pair
```

| 묶기(`group_by`) | 남는 칸 |
|---|---|
| `flow`(모두) | VM·NIC·방향·상대(CIDR)·상대 정체·프로토콜·포트·판정·규칙 |
| `peer`(top 기본) | VM·방향·상대 |
| `port` | VM·방향·프로토콜·포트·판정 |
| `vm_pair`(CLI `vm-pair`) | VM·방향·상대·프로토콜·포트·판정(다이어그램이 막힌 선을 가림) |
| `rule` | 방향·판정·규칙 |

- **API**: `GET /flows?vm|folder|network|security_group&from&to&dir&verdict&proto&port&group_by&limit`(기간은 UTC 정시 칸으로 넓힘, 기본 지난 24시간·
  90일까지, `limit` 1~10,000), `GET /flows/live?…&minutes`(분 칸만). 답 `{rows, truncated, incomplete_nodes, truncated_before_ms?}` — 답하지 않은 노드는
  `incomplete_nodes`(그 노드의 기록은 빠짐), 노드 답 상한(16 MiB)으로 줄이 빠지면 `truncated`, 파일 상한으로 앞 기간을 지웠으면 `truncated_before_ms`.
  같은 질의는 10초 캐시.
- **줄**: `count`는 새 연결 수(같은 5튜플·방향·꼬리표의 1초 안 되풀이 — 다시 보낸 SYN·답 전 UDP — 는 하나), `sampled`는 그 칸에 상한으로 놓친 기록이
  있었다는 표시(CLI `*`, 웹 ≈), `folded`는 상대를 /24·/64나 "모든 위치"로 접은 칸(CLI·웹 `/`). `rule`은 꼬리표 `<그룹 id 끝 12자>.<순번 0부터>`·`default-in`·
  `default-out`·`observe`(그룹 없는 관측 NIC), 화면은 "그룹 #n"(1부터)으로 옮겨 적는다.
- **상대 정체**: 클러스터 VM(NIC), 부하 분산기, 유동 IP, 라우터, 노드, 바깥(사설·공인)으로 푼다. 단순 NIC의 상대는 보낸 IP 그대로라 위조될 수 있다.
- **웹**: 방화벽 › 흐름 — 범위·기간(1시간 = `/flows/live`, 24시간·7일·30일)·판정·묶기, 표와 **2D 묶음 다이어그램**(폴더·보안 그룹·레이블
  `tier`/`role`/`app`/k8s 역할로 상자, 바깥 구름, 막힘은 붉은 끊은 선, VM 200·선 1,000을 넘으면 묶음 상자만). VM 상세 모니터 › **흐름**은 그 VM 표와 "차단만".

## 규칙 맞은 수

```bash
orbivisorctl security-group hits sg-web --since 7d
# RULE        ALLOWED  DENIED  WOULD_DENY  LAST
# 1           11       0       0           2026-12-06T03:48:47Z
# 2           0        0       0           -                       ← 지울 후보
# default-in  0        106     0           2026-12-06T03:48:28Z
# counted on 2 of 2 NICs (only observed NICs are counted)
```

수는 **기록된** 새 연결이다 — 상한([보관·상한·성능](#보관상한성능))에 걸려 기록하지 못한 몫은 세지 않는다(실험실: SYN 2,000개 몰림에 막힘 106, 흐름 줄에는 `*`·`≈`).

`GET /security-groups/{key}/hits?from&to` → `{rules: [{rule(1부터), allowed, denied, would_deny, last_ms?}], default_in, counted_nics, total_nics, incomplete_nodes}`.
**관측된 NIC에서만 센다** — `counted_nics < total_nics`면 수는 일부다. 그룹 화면의 규칙 표에 "적중 수" 열(지난 7일)이 붙는다. 읽기는 `cluster.read`.

## 제안

```bash
orbivisorctl flow suggest --folder /shop                     # 기본: 기간 7일(관측이 늦으면 그때부터), 묶기 auto
orbivisorctl flow suggest --vm web-1 --vm app-1 --since 36h --group-by label:tier
orbivisorctl flow suggest --folder /shop --group-by behavior --egress --include-denied
orbivisorctl flow suggestion list
orbivisorctl flow suggestion get suggestion-1a2b3c4d          # 묶음·규칙(확신도)·고치기·경고
orbivisorctl flow suggestion dismiss suggestion-1a2b3c4d      # 버리기(30일 남김), 한 번 더면 지움
```

Task `flow-suggest`가 범위 VM의 흐름을 노드에서 읽어(`incomplete_nodes`는 경고) `FlowSuggestion`(Raft, 256 KiB까지, 열린 것 16개) 상태에 둔다.

- **묶음(계층)**: `auto` = 묶기에 맞는 레이블 키(VM의 80 % 이상에 있고, 값이 둘 이상이며 **값 수가 VM 수의 절반 이하** — `tier`·`role`·`app`·
  `k8s.orbivisor.io/role` 먼저) → 없으면 폴더가 둘 이상이면 폴더 → 아니면 `behavior`. VM이 적고 계층이 많으면(VM 다섯에 `tier` 값 넷) 레이블을 고르지 않으니
  `--group-by label:tier`로 준다. `label:<키>`, `folder`, `behavior`(받는 서비스
  집합이 자카드 0.75 이상 닮은 VM — 결정적 이름), `none`(VM마다). 64개까지.
- **규칙**: 묶음마다 들어오기 규칙(나가기는 `--egress`일 때만 + 끝 `out drop` 경고). 원격은 **SDN NIC 묶음이면 새 원격 그룹**(`@sg-app` — `Rule.remote_group`),
  기존 그룹·LB 주소, 바깥 CIDR은 16개 넘으면 /24·/16으로 접고 공인 주소가 많으면 "모든 위치". 포트는 서비스 포트로 접고 동적 포트 범위는 범위로.
  **단순 NIC는 원격 그룹 구성원이 될 수 없어**(주소를 모르고 IP 위조 가능) CIDR을 쓴다.
- **확신도·근거**: 규칙마다 높음·보통·낮음(본 날 수·연결 수·막힘 포함 여부), 근거 흐름 20줄. 기간이 7일보다 짧으면 경고 `short_window`("한 주를 다 보지
  못함" — 주간 일·백업이 빠졌을 수 있음).
- **수정**: 범위 VM에 이미 그룹이 있으면 너무 넓은 규칙 좁히기(`0.0.0.0/0` → 본 주소)와 맞은 적 없는 규칙 빼기를 제안한다(그 그룹을 단 NIC가 모두
  범위 안이고 끝까지 관측됐을 때만).
- **고치기(사람)**: `PATCH /flow-suggestions/{key} {edits}` — VM을 다른 묶음으로 옮기기·새 묶음·규칙 빼기·되살리기, 또는 `{recompute: true}`. 웹 제안 상세의
  "옮기기" 메뉴·규칙 빼기.
- **stale**: 셈한 입력(범위 VM의 레이블·폴더·NIC, 관련 그룹)이 바뀌면 `stale` — 다시 셈해야 적용할 수 있다(409 `suggestion_stale`).

## 돌려 보기

```bash
orbivisorctl flow suggestion simulate suggestion-1a2b3c4d            # 제안 기간, 모든 묶음·고치기
orbivisorctl flow suggestion simulate suggestion-1a2b3c4d --group web --since 14d
orbivisorctl security-group get sg-db > db.json                       # 손으로 바꾸기 전에(JSON) — 규칙을 고치고
orbivisorctl security-group simulate sg-db -f db.json --since 7d      # 파일의 규칙만 읽음(모드·설명은 지금 그룹 그대로)
```

기록된 흐름 한 줄마다 **그 NIC 쪽 판정**을 지금 정책과 바뀐 정책으로 셈한다(순수 함수 — 100만 줄 0.3초). 답 `FlowSimulation`은 `would_block`(막힐 줄)·
`newly_allowed`(풀릴 줄)·`unknown`(판정할 수 없는 줄)·`unobserved_nics`(관측 안 된 NIC — 그 NIC는 "알 수 없음")·
`partly_observed_nics`(기간의 일부만 관측된 NIC)와 그룹마다 막힐 흐름 100줄. 제안 돌려 보기는
새 그룹을 **집행으로** 셈한다("집행하면 막힐 것"). `POST /flow-suggestions/{key}/simulate`, `POST /security-groups/-simulate {groups, nics, window?}`. 웹은 제안
상세의 돌려 보기 띠·막힐 흐름 서랍, 그룹 화면의 "저장 전 시뮬레이션". 실험실(VM 다섯, 흐름 수십 줄): 제안 셈 0.25초, 돌려 보기 20~30 ms.

## 저장하기 전에 미리 보기

라우터·유동 IP·부하 분산기·보안 그룹을 바꾸거나 노드를 끄기 전에, 지난 흐름(기본 7일)이 바꾼 뒤에도 가는지 견주어 본다. 아무것도 바꾸지 않는다.

웹에서는 라우터의 외부·정책 고치기와 인터페이스 빼기, 유동 IP 붙이기·떼기, 라우터·유동 IP·부하 분산기 지우기 창의 **미리 보기**, 노드 비우기·제거 창의
**이 노드 종료 시 영향 미리 보기** 단추다.

```sh
orbivisorctl rehearse node-off svc02              # 비우고 끄면
orbivisorctl rehearse node-off svc02 --remove     # 클러스터에서 빼면
orbivisorctl rehearse router r1 --delete          # fip·lb도 같다
orbivisorctl rehearse -f changes.yaml --window 14d
```

`changes.yaml`은 차례로 쌓는 바뀜 목록(1~16개)이고, 바꿀 것의 스펙 **전체**를 적는다. 스펙이 없으면 지우기다.

```yaml
- floating_ip: { name: f1 }
- router:
    name: r1
    spec: { interfaces: [{ network: t1 }] }
```

| 결론 | 뜻 | 끝 코드 |
|---|---|---|
| `clear` | 기록된 통신 가운데 끊기는 것이 없고 모르는 것도 없다 | 0 |
| `partial` | 본 것 가운데 끊기는 것은 없지만 확인하지 못한 것이 있다 | 0(`--strict`면 2) |
| `impact` | 끊기거나 다시 연결할 통신, 멈추거나 남는 VM, 저장이 거절될 까닭이 있다 | 2 |

**알 수 없는 것.** 다음은 "확인하지 못한 항목"으로 나온다.

- 관측하지 않았거나 기간의 일부만 관측한 NIC. 관측을 방금 켰으면 기간이 찰 때까지 `partial`이다(짧게 보려면 `--window 1d`).
- 흐름을 볼 권한이 없는 VM(수만 알린다)
- VM NIC가 아니라 주소로 적은 대상이 있는 부하 분산기(받는 쪽 기록이 없다)
- 정책이나 경로가 다른 VM으로 돌린 뒤의 길, SNAT를 끈 뒤의 바깥 통신

게스트 안의 방화벽, 부하 분산기 대상의 지금 건강 상태, 기간 안에 없었던 통신, 할당량은 보지 않는다.

**권한.** 그 바뀜을 실제로 저장할 권한이 있어야 한다. 통신은 `network.flows`가 있는 VM의 것만 보이고, 나머지는 수로만 센다. VM이 옮겨 갈 노드와 노드가
하나 더 죽을 때의 여유는 클러스터의 `cluster.read`가 있어야 보인다. 미리 보았다고 저장할 때의 검사를 건너뛰지는 않는다. API는 `POST /rehearsals`이고
동시에 둘까지, 30초 안에 답한다.

## 적용: 기록만 → 집행

```bash
orbivisorctl flow suggestion apply suggestion-1a2b3c4d                  # 기록만(기본), 지켜보기 14일
orbivisorctl flow suggestion apply suggestion-1a2b3c4d --group web --group app --monitor-days 7
orbivisorctl flow suggestion manifest suggestion-1a2b3c4d > shop-sg.yaml   # 선언형 문서로 검토·적용하고 싶으면
orbivisorctl flow suggestion enforce suggestion-1a2b3c4d
orbivisorctl security-group mode sg-web enforce                          # 그룹 하나만 손으로
```

- **적용**(Task `flow-suggestion-apply`, `If-Match` 제안 revision): 지문 확인 → 새 그룹을 규칙 없이 모두 만들기 → 규칙 → 고른 고치기 → **그룹이 없던 NIC에만**
  새 그룹(VM마다 `If-Match`) → 적용한 VM의 막힘만 관측(지켜보기). 중간에 실패하면(예: VM이 그 사이 바뀜 412) **거꾸로 되돌리고**(NIC → 고친 규칙 → 만든 그룹)
  제안은 `ready` + 오류 글("…; everything this apply changed was undone"). 그 사이 남이 바꾼 것은 두고 글에 적는다.
- **기록만(`mode: audit`)**: 그룹의 drop 규칙과 기본 들어오기 막기를 **기록하고 통과**시킨다(`would_deny`). 기본 막기는 NIC의 그룹이 **모두** 기록만일 때만
  늦춘다 — 이미 집행 중인 그룹이 있는 NIC는 느슨해지지 않는다. 그룹 목록의 "기록 전용" 칩.
- **집행**: `POST …/enforce` — 만든 그룹마다 `mode: enforce`. 웹은 막힐 뻔한 것이 있거나 아직 모르면 제안 이름을 입력해야 집행한다.
- **원격 그룹 규칙**: `in accept tcp 5432 @sg-app`(CLI 규칙 글), `{"remote_group": "sg-app"}`(API) — 그 그룹을 건 **SDN NIC의 주소**(OVN `Address_Set`·nft 이름 있는 집합).
  `remote`와 함께면 400 `remote_conflict`, 없는 그룹 400 `remote_group_not_found`, 가리켜진 그룹 지우기 409 `security_group_in_use{by_rule}`. 단순 NIC 구성원은
  status `unresolved_members`로 센다. 선언형·Terraform `rule.remote_group`·`mode`도 같다.

## 지켜보기와 경보

- 적용은 적용한 VM의 **막힘만 관측**을 `monitor_days`(기본 14, 0~30)만큼 만든다 — 관측 기간에 없던 드문 흐름(월말 일·백업·장애 넘김)이 막히면 기록된다.
- **경보 조건 `flow_denied`** `{verdict: deny|would_deny, min(1~1,000,000), within_secs(60~3600)}` — VM의 관측 NIC에서 그 시간 안에 막힌 새 연결이 `min`개 이상
  (VM의 노드가 분 칸으로 1분마다 평가, 대상 VM). 트리(`all`·`any`·`not`)에는 넣지 못한다. 웹 경보 규칙 편집기, CLI는 `-f`로:

```bash
cat > fd.yaml <<'EOF'
condition: {kind: flow_denied, verdict: deny, min: 1, within_secs: 300}
severity: warning
targets: []
vms: [db-1]
EOF
orbivisorctl alert rule create db-denied -f fd.yaml
```

- AI 도우미의 읽기 도구 `flows`(흐름·맞은 수, 보는 사람 권한으로)도 같은 자료를 읽는다.

## 어떻게 모으나

**집행 평면에서 새 연결의 첫 패킷을 기록한다** — 판정과 규칙이 같은 자리에서 나오므로 "어느 규칙이 막았나"가 정확하다.

- **단순 NIC(nftables)**: 관측 NIC의 판정 줄마다 같은 맞춤의 기록 줄 `ct state new counter name "fl_<tap>" limit rate 200/second burst 100 packets log prefix
  "ov1:<판정>:<규칙> in|out" group 4211 snaplen 128`(그룹 없는 관측 NIC는 거르지 않는 관측만 체인). 노드 수집기가 NFLOG(그룹 4211)로 받아 tap → NIC,
  MAC·주소 → 상대로 푼다. 카운터 − 받은 기록 = 상한으로 놓친 수(`sampled`). 관측 아닌 NIC의 규칙 글은 계획 89 전과 바이트까지 같다.
- **SDN NIC(OVN)**: 리더 OvnSync가 관측 NIC를 따로 된 관측 Port_Group으로 옮기고 ACL에 `log`·`name`(꼬리표)·`severity=info`·`meter=opl_<태그>_flowlog`
  (`fair`, 200 pktps·버스트 100)를 단다. 허용 ACL은 `ct.new && (…)` + 기록 없는 짝(OVN의 `allow-related` + `log`는 맺은 연결의 패킷마다 줄을 남겨서). 노드
  SDN 에이전트가 차례마다 `ovn-appctl -t ovn-controller vlog/set acl_log:file:info`와 `vlog/reopen`(logrotate 뒤 지운 파일에 쓰지 않게)을 부르고, 수집기가
  `ovn-controller.log`(`[flows] ovn_log`, 기본 `/var/log/ovn/ovn-controller.log`)를 꼬리 읽기(inode·자름 따라가기)한다. 미터가 버린 수는
  `ovs-ofctl -O OpenFlow15 meter-stats br-int`로 1분마다 → 그 노드 OVN 칸 `sampled`.
- 두 평면 모두 **같은 꼴**(`FlowRecord` — 방향·상대·프로토콜·포트·판정·규칙)이 된다. Geneve 너머 흐름은 보낸 chassis에서 `out`, 받는 chassis에서 `in`으로 기록된다.
- **OVN 판**: 실험실 OVN은 **26.03.4**(설계·안내서의 옛 값 24.03.8이 아님), CI `ovn` 작업은 Ubuntu 24.04의 24.03. 줄 꼴(26.03):
  `…|acl_log(ovn_pinctrl0)|INFO|name="ov1:a:3f2a9c01b2d4.0", verdict=allow, severity=info, direction=to-lport: tcp,…,nw_src=…,nw_dst=…,tp_src=…,tp_dst=80,tcp_flags=syn`.
  못 읽은 줄은 노드 `status.flows.parse_errors`로 드러난다.
- 노드 상태 `status.flows{records_per_s, parse_errors, overloaded, last_record_ms, sampled_pct}`, 관측의 `status.nodes[]`에 노드별로 옮겨 적힌다.

## 보관·상한·성능

- **노드 로컬 `{data_dir}/flows.redb`**(Raft 밖, 자체 판 1 — 모르는 판이면 `flows.redb.v{n}-{ms}`로 치우고 새로): 시간 칸 `flow_hour`(hour, vm)·
  `rule_hour`(hour, 그룹). 닫힌 분을 **2분 늦게** 1분마다 더한다(늦게 온 기록이 붙을 틈 — 2분 넘게 늦은 기록은 보관에 들지 않음). 정상 멈춤은 열린 분까지 쓰고,
  죽으면 많아야 ~3분을 잃는다. 노드를 잃으면 그 노드의 흐름도 잃는다(제안은 Raft에 남음).
- **보존** `[flows] retention_days`(기본 30, 1~90) — 하루 한 번, 지운 VM의 줄도. **파일 상한** `[flows] max_mib`(기본 512) — 넘으면 오래된 시간부터 90 %까지 지우고
  `truncated_before`.
- **상한**: 규칙 줄·ACL마다 200/초(버스트 100), VM·분마다 열쇠 2,000(그 뒤 /24·/64로 500, 그 뒤 상대 없이), 노드 분 칸 열쇠 20만, 수집기 예산 초당 1만 기록 —
  넘으면 `overloaded`. 설정 `[flows] nflog_group`(4211)·`rate`·`burst`(nftables만 — OVN 미터는 리더 상수).
- **비용**: 관측이 그룹 없는 단순 NIC와 OVN 스위치에 conntrack을 켠다 — 범위·기간을 정해 켜고 기본 꺼짐. 실험실(aarch64 TCG, 낮은 연결 수)에서 orbivisord
  CPU·RSS 차이는 잴 수 없을 만큼 작았고 `ovn-controller.log`는 노드마다 분당 ~2.5 KB 늘었다(이 값은 참고 — 처리량 숫자는 x86 탐침 PROBE 줄).

## 사생활

- 페이로드 없음: NFLOG `snaplen 128`(IP·L4 머리만, 포트까지 꺼내고 버림), OVN 로그 줄에는 머리 칸만. 저장하는 것은 위 줄 칸뿐.
- 흐름 읽기는 감사하지 않는다(지표 읽기와 같음). 관측·제안 만들기·적용·집행·버리기는 감사 줄.
- 수집기 입력(NFLOG·로그 줄)은 믿지 않는 자료로 다룬다 — 길이 검사, 모르는 꼬리표 버림, 무작위 바이트 시험.

## NSX Intelligence·Calico와 견줌

| | NSX Intelligence | Calico Enterprise/Cloud | Orbivisor |
|---|---|---|---|
| 수집 | 전송 노드의 분산 방화벽 흐름(IPFIX 꼴) → 별도 앱 | Felix 흐름 로그(정책 판정·`pending` 포함) | 집행 평면의 새 연결 첫 패킷 기록(판정·규칙 포함), 노드 로컬 30일 |
| 제안 | 경계·기간 → 그룹·정책·서비스 | 네임스페이스마다 스테이지 정책 자동 생성 | 범위·기간 → 묶음(레이블·폴더·행동)과 원격 그룹 규칙, 확신도·근거, 좁히기·안 쓰는 규칙 |
| 검토 | 게시 전 고치기 | 받아들이기·무시 | 고치기(`PATCH`), 돌려 보기(기록된 흐름 중 막힐 것) |
| 적용 | 게시 | 스테이지 → 집행 | 기록만(audit) → 막힐 뻔한 것 확인 → 집행, 실패하면 되돌림 |
| 적용 뒤 | 보호됨/안 됨 | 흐름 로그 판정 | 규칙 맞은 수·막은 수·막힐 뻔한 수, 14일 지켜보기, 경보 `flow_denied` |
| 없는 것 | — | — | 바이트·지속 시간, L7, 흐름 내보내기(IPFIX·SIEM), 계속 도는 자동 제안 |

## 한계

- 흐름은 **새 연결 수**뿐 — 바이트·지속 시간은 없다(VM 합은 [사용량](usage.md)).
- OVN 수집은 로그 파일 꼬리 읽기라 판마다 줄 꼴이 다를 수 있다(`parse_errors`로 드러남). OVN 미터 상한은 리더 상수(`[flows] rate·burst`를 따르지 않음).
- NFLOG 그룹에 붙지 못하는 노드(다른 프로그램이 그룹 4211을 씀 등)는 **수집기 전체가 꺼진다** — OVN 기록도 읽지 않는다. 그 노드 VM의 흐름은 빈다
  (`status.flows`가 없음). 다른 그룹을 쓰려면 `[flows] nflog_group`.
- 단순 NIC는 원격 그룹 구성원이 아니고 제안은 CIDR — 단순 NIC의 상대 주소는 위조될 수 있다(SDN 권함).
- 관측 기간에 없던 드문 흐름은 제안에 없다 — 기록만 단계·지켜보기·경보로 잡는다.
- 적용 요청은 받은 API 노드의 메모리에 있다 — 그 노드가 적용 중 다시 시작하면 Task가 `apply_lost`로 끝나고 다시 적용해야 한다.
- CLI 표는 VM·상대를 id로 보이고, `simulate`의 막힐 흐름 표는 프로토콜을 번호(`6/5432`)로 보인다(이름은 웹·`-o json`의 `peer_ref`로).
