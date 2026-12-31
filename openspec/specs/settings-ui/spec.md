# settings-ui

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 cluster · 계보 계획 80, 85, 86, 92, 110, 118, 143, 201 · 안내서 `docs/guide/web-ui.md#설정-화면`

## Purpose

웹 설정 화면 `/settings`는 클러스터 설정을 주제별 장과 카드로 나눠 보이고, 관리자가 고친 값을 저장 막대 하나로 모아 `PATCH /settings`로 저장하는
화면이다. 이 스펙은 카드에 공통인 틀(장과 목차, 관리자 접근 조건, 카드별 저장, 설정 찾기, "바꾼 것만", 도움말 칸)과 할당 배율 카드, 새 클러스터의
첫 할 일을 안내하는 처음 설정 도우미를 다룬다. 설정을 읽고 바꾸는 API와 CLI의 규칙은 `cluster-settings`가 다룬다.

## Requirements

### Requirement: 웹은 설정을 장으로 나누고 옛 카드 주소를 그 장으로 보낸다

웹 화면은 설정 카드를 `/settings`, `/settings/updates`, `/settings/ha`, `/settings/state-backup`, `/settings/resources`, `/settings/hardening`의 여섯 장에 나눠 보이고,
`#card-<이름>`이 붙은 주소는 그 카드가 있는 장으로 옮겨야 한다(SHALL).

#### Scenario: 옛 링크

- **WHEN** `/settings#card-overcommit`을 연다
- **THEN** 주소가 `/settings/resources#card-overcommit`으로 바뀐다

#### Scenario: 클러스터와 보안 설정의 링크

- **WHEN** `#card-cluster-name`이나 `#card-cluster-ca`·`#card-stored-secrets`·`#card-audit`가 붙은 설정 주소를 연다
- **THEN** 클러스터 이름은 일반 장, 나머지 세 카드는 `/settings/hardening`으로 가며 카드 조각은 남는다

### Requirement: 웹의 설정 목차는 볼 수 있는 화면만 보인다

웹 화면은 설정 화면 열셋의 목차를 클러스터, 연결, 보안의 세 묶음으로 보이되, 사용자가 볼 수 없는 화면과 항목이 모두 빠진 묶음의 이름은 빼야 한다(SHALL).

#### Scenario: 관리자가 본다

- **WHEN** 관리자가 `/settings`를 연다
- **THEN** 목차는 일반, 업데이트, 고가용성, 상태 백업, 자원·CPU, 라이선스 / 알림 받을 곳, AI 도우미 / 로그인·2단계 인증, 잠금·호스트 신뢰, 인증서, 키 공급자,
  보안 점검의 차례이고 일반에 `aria-current="page"`가 붙는다

#### Scenario: 조회 사용자에게 보이는 목차가 없다

- **WHEN** 별도 grant 없이 전역 역할이 `viewer`인 사용자의 권한으로 설정 목차를 구성한다
- **THEN** 열세 화면 모두 빠지고 세 묶음의 이름도 남지 않는다

### Requirement: 웹은 모든 노드가 기능을 알 때만 그 절의 카드를 보인다

웹 화면은 할당 배율, 에너지, 잠금 모드, 호스트 신뢰, 스마트 PDU의 카드를 모든 노드가 그 기능을 알릴 때만 보이고, 보일 줄이 하나도 없는 장에는 아직 정할 것이 없다는 글을
보여야 한다(SHALL).

#### Scenario: 카드와 기능

- **WHEN** 아래 기능을 알리지 않은 노드가 있다
- **THEN** 그 카드가 없다: `overcommit`(할당 배율), `power-metrics`(탄소), `dpm`(DPM), `lockdown`(잠금 모드), `host-trust`(호스트 신뢰 — 위트니스는 보지 않는다),
  `pdu-power`(스마트 PDU — 관리자에게만 보인다)

#### Scenario: 보일 줄이 없는 장

- **GIVEN** `lockdown`과 `host-trust`를 알리지 않은 노드만 있고 `audit-hardening`·`ca-lock`·`sealed-secrets`도 지원하지 않는다
- **WHEN** `/settings/hardening`을 연다
- **THEN** 카드 없이, 아직 정할 것이 없고 모든 노드가 그 기능을 알면 보인다는 글이 보인다

#### Scenario: 호스트 신뢰와 보안 카드

- **WHEN** 보안 강화 장을 연다
- **THEN** `audit-hardening`이 있어야 감사 카드가, `ca-lock`·`sealed-secrets`가 각각 있고 쓸 권한도 있어야 CA·저장 비밀 카드가 보인다
- **AND** 호스트 신뢰의 실행 감시 설정은 모든 노드가 `exec-watch`를 지원할 때만 쓴다

### Requirement: 웹 설정 화면은 클러스터 관리자에게만 열린다

웹은 관리 메뉴의 설정과 그 목차에 든 모든 화면을 루트 `cluster.admin`이 있는 사용자에게만 열고, 그 밖의 사용자가 주소로 직접 들어오면 접근할 수 없다고 알려야 한다(SHALL).

#### Scenario: 조회 사용자가 인증서 주소를 연다

- **GIVEN** 사용자가 `cluster.read`만 갖고 `cluster.admin`은 없다
- **WHEN** 권한을 읽은 뒤 `/settings/certificates`를 연다
- **THEN** 인증서 목록과 설정 목차를 보이지 않고 권한이 없다는 글과 관리자에게 권한 변경을 요청하라는 안내를 보인다

#### Scenario: 운영자가 설정 주소를 연다

- **WHEN** 별도 grant 없이 전역 역할이 `operator`인 사용자가 `/settings` 또는 `/settings/updates`를 연다
- **THEN** 설정 카드와 처음 설정 도우미는 없고 권한 안내가 보인다

### Requirement: 웹은 기본값과 다른 줄만 골라 보인다

웹 화면은 기본값이 있는 줄에 기본값, 권장, 바꿈 가운데 하나를 배지로 보이고, "바꾼 것만"을 켜면 주소에 `changed=1`을 더해 바꿈 배지가 붙은 줄은 남기고 기본값인 줄은
감춰야 한다(SHALL).

#### Scenario: 종료 정책만 바꾼 클러스터

- **GIVEN** `shutdown_policy`가 `migrate`이고 나머지는 기본값이다
- **WHEN** 고가용성 장에서 "바꾼 것만"을 켠다
- **THEN** 종료 정책 줄에는 바꿈 배지가, 동시 시작 수 줄에는 기본값 배지가 있고 주소는 `?changed=1`이다
- **AND** 바꿈 배지가 붙은 줄이 없는 카드와 처음 설정 도우미는 감춘다

#### Scenario: 모두 기본값인 장

- **WHEN** 모든 줄이 기본값인 장에서 "바꾼 것만"을 켠다
- **THEN** 이 화면의 설정은 모두 기본값이라는 글이 보인다

### Requirement: 웹의 설정 찾기는 다른 장의 줄까지 찾아 연다

웹 화면은 설정 찾기에 적은 낱말을 찾기 목록에 든 설정 줄 16개와 다른 설정 화면 6개의 이름, 설명, 옛 이름과 견줘, 줄을 고르면 그 줄이 있는 장으로 가서 줄을 강조하고
첫 입력에 포커스를 주며 화면을 고르면 그 화면을 열어야 한다(SHALL).

#### Scenario: 옛 이름으로 찾는다

- **GIVEN** 일반 장을 보고 있다
- **WHEN** `HA capacity`를 적고 둘째 결과를 고른다
- **THEN** `/settings/ha`로 가서 동시 시작 수의 줄이 강조된다

#### Scenario: 영어 낱말은 앞부터 맞춘다

- **WHEN** `ha`를 적는다
- **THEN** 업데이트 채널(`Update channel`)은 결과에 없다

#### Scenario: 다른 설정 화면을 찾는다

- **WHEN** `smtp`를 적고 알림 받을 곳을 고른다
- **THEN** `/settings/notifications`로 간다

#### Scenario: 맞는 것이 없다

- **WHEN** `zzz`를 적는다
- **THEN** 맞는 설정이 없다는 글이 보인다

#### Scenario: 클러스터 이름을 찾는다

- **WHEN** 이름을 바꿀 수 있는 클러스터에서 관리자가 다른 장의 검색에 `cluster name`을 입력하고 클러스터 이름 줄을 고른다
- **THEN** 일반 장 `/settings`의 `clusterName` 줄로 간다

### Requirement: 웹은 넓은 창에서 고른 줄의 설명과 도움말을 옆 칸에 보인다

웹 화면은 창이 `min-width: 120rem`을 채우면 설정 화면의 오른쪽 칸에 ⓘ로 연 도움말, 고른 줄의 이름과 설명, 그 화면의 도움말, 쓰는 법 한 줄 가운데 앞선 것 하나를 보여야
한다(SHALL).

#### Scenario: 줄을 고르고 도움말을 연다

- **WHEN** 업데이트 채널 줄을 누르고, 이어서 ⓘ를 누른다
- **THEN** 처음에는 그 줄의 이름과 설명이 칸에 보이고, 다음에는 떠 있는 패널 대신 칸에 도움말이 보인다

#### Scenario: 다른 설정 화면으로 간다

- **GIVEN** 칸에 앞 화면에서 연 도움말이 있다
- **WHEN** 목차에서 도움말이 있는 다른 화면으로 간다
- **THEN** 앞의 도움말은 닫히고 그 화면의 도움말이 보인다

#### Scenario: 도움말 칸의 폭을 조절한다

- **GIVEN** 넓은 창에서 도움말 칸 왼쪽의 경계에 초점을 둔다
- **WHEN** 왼쪽 화살표를 누른 뒤 오른쪽 화살표를 누른다
- **THEN** 최소 240px, 최대 격자 폭의 60% 범위에서 먼저 40px 넓히고 다음에 40px 줄인다. 경계를 끌어 놓아도 사용자별로 `side.help`에 폭을 저장한다
- **AND** 경계를 두 번 누르면 저장한 폭을 지우고, 목차 200px와 두 간격 각 28px, 본문 880px을 제외한 나머지로 돌아간다

### Requirement: 웹은 바뀐 카드마다 `PATCH` 하나를 위에서부터 보낸다

웹은 저장 막대의 한국어 접근성 이름을 "변경 내용 저장"으로 표시하고, 저장을 누르면 클러스터 설정의 바뀐 카드만 화면 위에서 아래 차례로 `PATCH /settings` 하나씩 보내되, 그때 화면이 가진 가장 새 설정의 `revision`을,
고치는 사이 CPU 절이 바뀐 CPU 카드는 고치기 시작한 때의 `revision`을 `If-Match`로 써야 한다(SHALL).

#### Scenario: 아래 카드부터 고쳤다

- **GIVEN** 읽은 `revision`이 5이고 카드 넷을 아래에서 위로 고쳤다
- **WHEN** 저장을 누른다
- **THEN** 앞 저장이 돌려준 `revision`을 이어 요청 넷이 화면 차례로 `If-Match` 5, 6, 7, 8을 달고 가며 고치지 않은 카드는 보내지 않는다

#### Scenario: 저장하는 사이 더 새 설정이 왔다

- **GIVEN** 저장의 응답은 `revision` 12인데 그 사이 watch가 20을 넣었다
- **WHEN** 응답이 온다
- **THEN** 화면은 `revision` 20의 값을 보인다

### Requirement: 웹은 저장하지 못한 카드의 값을 남긴다

웹 화면은 입력 오류가 있는 카드가 하나라도 있으면 아무것도 보내지 않고, 보낸 뒤 실패한 카드는 고친 값과 오류를 남긴 채 나머지 카드를 계속 저장해야 한다(SHALL).

#### Scenario: 둘 가운데 하나가 거절된다

- **WHEN** 종료 정책과 투표 멤버 상한을 함께 저장했는데 뒤의 것이 409 `cluster_upgrading`이다
- **THEN** 종료 정책은 저장되고, 막대는 저장하지 못한 카드와 저장한 카드의 이름을 함께 보이며 투표 멤버 상한의 바뀐 값은 남는다

#### Scenario: 남이 먼저 바꿨다

- **GIVEN** 남의 바꿈을 watch가 아직 전하지 않아 화면이 가진 `revision`이 낡았다
- **WHEN** 저장이 412 `revision_mismatch`로 거절된다
- **THEN** 카드에 다른 사람이 먼저 바꿨으니 다시 읽으라는 글이 보이고 고친 값은 남는다

#### Scenario: 입력 오류

- **WHEN** CPU 배율에 20을 적고 저장을 누른다
- **THEN** 카드에 범위 오류가 보이고 `PATCH /settings`는 가지 않는다

#### Scenario: 되돌리기를 누른다

- **GIVEN** 종료 정책과 투표 멤버 상한을 고쳤다
- **WHEN** 저장 막대의 되돌리기를 누른다
- **THEN** 두 카드 모두 저장된 값으로 돌아가고 저장 막대가 사라진다

### Requirement: 웹은 저장하지 않은 값을 버리기 전에 묻는다

웹 화면은 저장하지 않은 값이 있을 때 다른 경로로 옮기려 하면, 저장하는 중이거나 로그인 화면으로 가는 때가 아닌 한 바뀐 줄의 이름을 보이고 확인을 받은 뒤에만 옮겨야
한다(SHALL).

#### Scenario: 다른 설정 화면으로 간다

- **GIVEN** 업데이트 채널을 고치고 저장하지 않았다
- **WHEN** `/settings/notifications`로 가려 한다
- **THEN** 확인 창이 뜨고, 취소하면 그 화면과 고친 값이 남으며, 버리고 떠나기를 누르면 옮긴다

#### Scenario: 같은 화면 안에서 움직인다

- **WHEN** 같은 장의 `#card-updates`로 간다
- **THEN** 묻지 않는다

#### Scenario: 탭을 닫거나 새로 고친다

- **GIVEN** 저장하지 않은 값이 있다
- **WHEN** 탭을 닫거나 새로 고친다
- **THEN** 떠날지를 브라우저가 묻는다

#### Scenario: 세션이 끝나 로그인 화면으로 간다

- **GIVEN** 저장하지 않은 값이 있다
- **WHEN** 화면이 `/login`으로 옮긴다
- **THEN** 묻지 않고 옮긴다

### Requirement: 할당 배율 카드는 바뀐 배율만 보내고 메모리 위험을 확인받는다

웹 화면은 할당 한도가 켜져 있으면 바뀐 배율만 `overcommit`에 담아 보내고, 클러스터와 있는 노드의 메모리 배율 가운데 가장 큰 것이 이미 확인한 값과 1.0을 모두 넘으면 위험 확인을
받기 전에는 저장하지 않아야 한다(SHALL).

#### Scenario: 확인 없이 저장한다

- **GIVEN** 배율이 CPU 4.0, 메모리 1.0이다
- **WHEN** 메모리를 1.3으로 바꾸고 저장을 누른다
- **THEN** 요청은 가지 않고 확인하라는 오류가 보인다
- **AND** 위험을 확인하고 저장하면 `{"overcommit": {"memory_pct": 130}, "acknowledge_memory_risk": true}`를 보낸다

#### Scenario: 확인한 뒤 배율을 다시 바꾼다

- **WHEN** 1.2로 확인한 뒤 1.5로 바꾼다
- **THEN** 확인이 풀려 다시 받아야 한다

#### Scenario: 이미 확인한 배율이다

- **GIVEN** 메모리 배율이 1.3이고 `alice`가 1.3까지 확인했으며, 노드 `node-b`가 CPU 배율을 8.0으로 덮어썼다
- **WHEN** 자원 장을 연다
- **THEN** 확인 칸 없이 `alice`가 1.3까지 확인했다는 글과 그 시각이 보이고, 덮어쓴 노드로 `node-b`가 배율과 함께 보인다

#### Scenario: 지운 노드의 덮어쓰기가 남았다

- **GIVEN** 클러스터 메모리 배율은 1.0이고 이미 지운 노드의 덮어쓰기가 메모리 1.5다
- **WHEN** CPU 배율을 8로 바꾸고 저장한다
- **THEN** 위험 확인을 요구하지 않고 `{"overcommit": {"cpu_pct": 800}}`을 보낸다

#### Scenario: 한도를 끈다

- **WHEN** 한도 스위치를 끄고 저장한다
- **THEN** `{"overcommit": null}`을 보낸다

### Requirement: 할당 배율 카드는 저장 전에 바뀔 것을 보인다

웹 화면은 바뀐 배율이 범위 안이면 저장 막대에 `POST /overcommit/preview`의 답으로 할당 가능한 양의 전과 후, 바로 넘치는 노드, 더는 켤 수 없는 VM,
HA 여유 수준의 전과 후를 보여야 한다(SHALL).

#### Scenario: 한도가 없던 클러스터에 추천값을 채운다

- **GIVEN** 한도 없이 업그레이드한 클러스터라 카드에 추천값 권유가 보인다
- **WHEN** 추천값 채우기를 누른다
- **THEN** `{"cpu_pct": 400, "memory_pct": 100}`으로 미리 보기를 묻고, 막대에 전과 후의 vCPU와 메모리, 넘치는 노드, 켤 수 없는 VM과 볼 수 없는 VM의 수가 보인다

#### Scenario: 입력하는 중이다

- **WHEN** CPU 배율 칸에 `8.5`를 이어서 친다
- **THEN** 입력이 400 ms 멈춘 뒤 850으로 한 번만 묻고, 범위 밖의 값이면 묻지 않는다

#### Scenario: 미리 보기를 받지 못했다

- **WHEN** `POST /overcommit/preview`가 429로 답한다
- **THEN** 1초 뒤에 다시 묻기를 세 번까지 하고, 그래도 실패하면 미리 볼 수 없는 까닭을 저장 막대에 보인다

#### Scenario: 추천값 권유를 닫는다

- **WHEN** 추천값 권유의 닫기를 누른다
- **THEN** 이 브라우저에서 그 사용자에게는 화면을 다시 열어도 권유가 보이지 않는다

### Requirement: 처음 설정 도우미는 목록으로 끝난 단계를 판정한다

웹 화면은 일반 장 위에 스토리지 풀, VM 네트워크, 백업 일정, 알림 받을 곳의 네 단계를 보이고, 각 단계는 그 목록에 항목이 하나라도 있으면 끝난 것으로 판정해야 한다(SHALL).

#### Scenario: 풀만 있다

- **GIVEN** 스토리지 풀이 하나 있고 네트워크, 백업 작업, 알림 받을 곳은 없다
- **WHEN** 관리자가 `/settings`를 연다
- **THEN** 진행은 `1 / 4`이고 네트워크 단계의 시작은 `/networks?create=1&setup=network`로 간다

#### Scenario: 숨기고 다시 본다

- **WHEN** 도우미를 숨긴다
- **THEN** 이 브라우저의 그 사용자에게 숨김을 기억하고, 머리의 단추나 `/settings?guide=1`로 다시 보인다

#### Scenario: 모두 끝났다

- **WHEN** 네 단계가 모두 끝난 클러스터에서 `/settings`를 연다
- **THEN** 도우미는 다시 보기로 열 때만 보인다

### Requirement: 도우미가 연 만들기 창은 만들면 도우미로 돌아간다

웹 화면은 주소에 `setup=<단계>`(`pool`, `network`, `backup`, `notify`)가 있으면 만들기 창에 네 단계 가운데 몇째인지를 보이고, 만들기가 끝나면 `/settings`로 옮겨야
한다(SHALL).

#### Scenario: 풀을 만든다

- **GIVEN** 도우미의 시작으로 `/storage-pools?create=1&setup=pool`을 열었다
- **WHEN** 창에서 만들기를 끝낸다
- **THEN** 창에는 네 단계 가운데 첫째라는 표시가 있었고, 끝나면 `/settings`로 간다

#### Scenario: 취소한다

- **WHEN** 같은 창을 취소한다
- **THEN** 그 화면에 남고 주소에서 `setup`이 빠진다

#### Scenario: 모르는 단계 이름

- **WHEN** 주소가 `setup=nope`다
- **THEN** 단계 표시가 없는 보통 만들기 창이다

### Requirement: 처음 설정 도우미는 SDN의 켜짐 상태를 단계와 따로 보인다

웹 화면은 모든 노드가 `sdn-builtin`을 알릴 때만 도우미의 단계 위에 SDN이 꺼졌는지, 세우는 중인지, 준비됐는지를 보이고 네 단계의 수에는 넣지 않아야 한다(SHALL).

#### Scenario: SDN이 꺼져 있다

- **WHEN** SDN을 켠 적이 없는 클러스터에서 관리자가 도우미를 본다
- **THEN** `/sdn?create=1`로 가는 SDN 켜기와 나중에 단추가 보인다
- **AND** 나중에를 누르면 이 브라우저의 그 사용자에게 기억하고 줄을 감춘다

#### Scenario: 세우는 중이다

- **GIVEN** SDN의 단계가 `bootstrapping`이고 마지막 오류가 `no OVN packages`다
- **WHEN** 관리자가 도우미를 본다
- **THEN** 그 오류와 `/sdn`으로 가는 링크가 보인다

#### Scenario: 옛 노드가 남았다

- **GIVEN** `sdn-builtin`을 알리지 않은 노드가 있다
- **WHEN** 관리자가 도우미를 본다
- **THEN** SDN 줄이 없고 `GET /sdn`도 부르지 않는다

### Requirement: 자원 설정의 메모리 회수 카드

설정과 노드 목록을 읽고 하나 이상의 노드가 있으며 모든 노드가 기능을 지원할 때 회수 카드를 보여야 한다(SHALL).

#### Scenario: 꺼져 있는 회수를 켠다

- **WHEN** 지원하는 노드만 있고 쓰기 권한이 있는 사용자가 회수를 켜서 저장한다
- **THEN** `memory_reclaim.enabled`를 참으로 보낸다. 쓰기 권한이 없거나 저장 중이면 전환할 수 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 웹은 설정을 장으로 나누고 옛 카드 주소를 그 장으로 보낸다 | `web/src/settings/SettingsPage.tsx::CHAPTERS` `web/src/settings/SettingsPage.tsx::chapterOf` | `web/src/settings/SettingsPage.test.tsx` | 시험 |
| 웹의 설정 목차는 볼 수 있는 화면만 보인다 | `web/src/settings/SettingsLayout.tsx::SettingsLayout` `web/src/layout/nav.ts::pageVisible` | `web/src/settings/SettingsPage.test.tsx` | 시험 |
| 웹은 모든 노드가 기능을 알 때만 그 절의 카드를 보인다 | `web/src/settings/SettingsPage.tsx::EnergySlot` `web/src/settings/SettingsPage.tsx::LockdownSlot` `web/src/settings/SettingsPage.tsx::HostTrustSlot` `web/src/settings/SettingsPage.tsx::PduSlot` `web/src/overcommit/model.ts::supportsOvercommit` `web/src/settings/SettingsPage.tsx::AuditSlot` `web/src/settings/SettingsPage.tsx::ClusterCaSlot` `web/src/settings/SettingsPage.tsx::StoredSecretsSlot` | `web/src/settings/OvercommitSection.test.tsx` `web/src/settings/LockdownSection.test.tsx` `web/src/settings/HostTrustSection.test.tsx` `web/src/settings/EnergySection.test.tsx` | 시험 |
| 웹 설정 화면은 클러스터 관리자에게만 열린다 | `web/src/layout/nav.ts::GROUPS` `web/src/layout/nav.ts::pageVisible` `web/src/layout/AppLayout.tsx::AppLayout` | `web/src/layout/nav.test.ts` `web/src/layout/AppLayout.test.tsx` | 시험 |
| 웹은 기본값과 다른 줄만 골라 보인다 | `web/src/settings/SettingsPage.tsx::SettingsPage` `web/src/settings/parts.tsx::ValueBadge` | `web/src/settings/SettingsPage.test.tsx` | 시험 |
| 웹의 설정 찾기는 다른 장의 줄까지 찾아 연다 | `web/src/settings/SettingsSearch.tsx::SettingsSearch` `web/src/settings/SettingsSearch.tsx::ROW_CHAPTER` `web/src/settings/SettingsSearch.tsx::revealSetting` `web/src/settings/SettingsSearch.tsx::useEntries` | `web/src/settings/SettingsPage.test.tsx` | 시험 |
| 웹은 넓은 창에서 고른 줄의 설명과 도움말을 옆 칸에 보인다 | `web/src/settings/SettingsLayout.tsx::HelpColumn` `web/src/settings/SettingsLayout.tsx::SettingsLayout` `web/src/components/resize.tsx::useSideColumn` `web/src/components/resize.tsx::Edge` | `web/src/settings/SettingsPage.test.tsx` `web/src/settings/SettingsHelpColumn.test.tsx` `web/src/components/resize.test.tsx` | 시험 |
| 웹은 바뀐 카드마다 `PATCH` 하나를 위에서부터 보낸다 | `web/src/settings/draft.tsx::SettingsDraftProvider` `web/src/settings/i18n/ko.json` `web/src/settings/save.ts::patchSettings` `web/src/settings/save.ts::storeSettings` `web/src/cpu/CpuSettingsSection.tsx::CpuSettingsSection` | `web/src/settings/save.test.tsx` `web/src/settings/SettingsPage.test.tsx` | 시험 |
| 웹은 저장하지 못한 카드의 값을 남긴다 | `web/src/settings/draft.tsx::SettingsDraftProvider` `web/src/settings/draft.tsx::SaveBar` | `web/src/settings/SettingsPage.test.tsx` `web/src/settings/OvercommitSection.test.tsx` | 시험 |
| 웹은 저장하지 않은 값을 버리기 전에 묻는다 | `web/src/settings/draft.tsx::SaveBar` | `web/src/settings/SettingsPage.test.tsx` | 시험 |
| 할당 배율 카드는 바뀐 배율만 보내고 메모리 위험을 확인받는다 | `web/src/settings/OvercommitSection.tsx::ocPatch` `web/src/settings/OvercommitSection.tsx::ocErrors` `web/src/overcommit/model.ts::memoryRisk` | `web/src/settings/OvercommitSection.test.tsx` | 시험 |
| 할당 배율 카드는 저장 전에 바뀔 것을 보인다 | `web/src/settings/OvercommitPreview.tsx::ClusterPreview` `web/src/overcommit/model.ts::useOvercommitPreview` `web/src/overcommit/model.ts::useNudge` | `web/src/settings/OvercommitSection.test.tsx` | 시험 |
| 처음 설정 도우미는 목록으로 끝난 단계를 판정한다 | `web/src/settings/SetupGuide.tsx::useSetupSteps` `web/src/settings/SettingsPage.tsx::useGuide` | `web/src/settings/SettingsPage.test.tsx` | 시험 |
| 도우미가 연 만들기 창은 만들면 도우미로 돌아간다 | `web/src/components/setupMode.tsx::SetupModeProvider` `web/src/components/FormDialog.tsx::SetupBanner` | `web/src/components/setupMode.test.tsx` | 시험 |
| 처음 설정 도우미는 SDN의 켜짐 상태를 단계와 따로 보인다 | `web/src/settings/SetupSdnLine.tsx::SdnLine` | `web/src/sdn/SdnAuto.test.tsx` | 시험 |
| 자원 설정의 메모리 회수 카드 | `web/src/settings/MemoryReclaimSection.tsx::MemoryReclaimSection` | `web/src/settings/MemoryReclaimSection.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 계획 80(80-8)이 저장 막대, 설정 찾기, 처음 설정 도우미와 설정 목차를, 계획 85(85-7)가 넓은 창의 도움말 칸을, 계획 86이 할당 배율 카드를, 계획 92(92-4)가 도우미의 SDN 줄을, 계획 110(110-9)이 장 나누기와 "바꾼 것만"을 만들었다. 계획 118이 업데이트 장을, 계획 143(143-2c)이 상태 백업 장을 설정 목차에 더했다(`web/src/settings/SettingsLayout.tsx`의 주석).
  - 계획 201에서 관리 메뉴의 설정 화면을 관리자 전용으로 묶었다. 설정 카드만 렌더링하는 시험에는 채널과 스위치가 읽기 전용인 경우가 남아 있다. 공통 화면 틀은 권한 확인 뒤 관리자가 아닌 사용자의 설정 진입을 막는다.
- **문서와 코드의 차이**:
  - `docs/guide/web-ui.md` 설정 화면과 홈과 첫 걸음 — 처음 설정 도우미는 6단계(클러스터 이름·시간, 관리 네트워크 포함)다 — 네 단계(스토리지 풀, VM 네트워크, 백업, 알림 받을 곳)다. `web/src/components/setupMode.tsx::SETUP_STEPS`
  - `docs/guide/web-ui.md` 설정 화면 — 목차의 클러스터 묶음은 일반, 업데이트, 고가용성, 자원·CPU, 구독이고 장은 업데이트까지 다섯이다 — 상태 백업(`/settings/state-backup`)까지 여섯 장이고 목차에도 있다. `web/src/settings/SettingsPage.tsx::CHAPTERS`
  - `docs/guide/web-ui.md` 설정 화면의 설정 찾기 — 이름, 설명, 옛 이름으로 찾아 그 줄로 가고 다른 설정 화면의 줄이면 그 화면을 연 뒤 그 줄로 간다 — 찾는 줄은 16개뿐이라 에너지, 이동 입장 제어, 잠금 모드, 호스트 신뢰, 상태 백업의 줄은 찾지 못하고, 다른 설정 화면은 여섯 곳을 화면째로 열기만 한다. `web/src/settings/SettingsSearch.tsx::ROW_CHAPTER`
  - `docs/guide/web-ui.md` 설정 화면의 목차와 "같은 틀의 다른 화면" — 화면 이름이 구독이다 — 화면 이름은 라이선스다. `web/src/settings/SettingsLayout.tsx::SettingsLayout`
  - D-1506 · `docs/guide/web-ui.md`의 "변경 기록·코드로 관리(YAML)·인증서 화면"은 운영자와 조회자가 루트 `cluster.read`로 인증서를 본다고 한다. `web/src/layout/nav.ts::GROUPS`와 `web/src/layout/AppLayout.tsx::AppLayout`은 인증서에도 루트 `cluster.admin`을 요구한다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - "탭을 닫거나 새로 고친다", "세션이 끝나 로그인 화면으로 간다", 고치는 사이 CPU 절이 바뀐 때의 판, 스마트 PDU 카드의 조건, "모두 기본값인 장"과 "바꾼 것만"이 줄과 카드를 실제로 감추는 것(CSS가 한다), 미리 보기의 400 ms(시험은 한 번만 묻는 것을 본다)와 "미리 보기를 받지 못했다".
  - `nav.test.ts`는 관리 화면별 판정을, `AppLayout.test.tsx`는 패치 주소의 접근 차단을, `SettingsPage.test.tsx`는 비관리자의 빈 목차를 확인한다. 설정 주소별 접근 차단, 도움말 칸의 폭 저장과 기본 배치, 한국어 저장 막대 이름은 코드로 대조했다.
- **다루지 않는 것**:
  - `GET /settings`·`PATCH /settings`를 부를 권한, 값 검사, `If-Match`와 412 `revision_mismatch`, 판이 섞였거나 기능을 모르는 노드가 있을 때의 409, 기본값으로 돌아간 절, 감사, CLI `settings` — `cluster-settings`
  - 할당 배율 말고 다른 카드의 줄과 그 절만의 검사: 사용 통계 보내기 — `telemetry`, Prometheus — `prometheus`, 탄소 — `energy`, DPM — `dpm`, 스마트 PDU — `pdu`, 업데이트 채널 — `node-updates`, 종료 정책 — `host-shutdown`, HA 예약과 동시 시작 수 — `ha-recovery`, 불안정 노드 판단 — `ha-flap`, 투표 멤버 상한 — `raft-voters`, CPU 기준 — `cpu-baseline`, 라이브 마이그레이션 — `migration-admission`, 잠금 모드 — `lockdown`, 호스트 신뢰 — `host-trust`
  - `overcommit`의 뜻과 범위, `POST /overcommit/preview`의 셈, 메모리 위험 확인의 서버 쪽 검사와 기록 — `overcommit`
  - 클러스터 업그레이드 카드 — `cluster-upgrade`, 상태 백업 카드 — `state-backup`, 노드 배율 대화상자 — `nodes`, CPU 카드의 412와 고정 — `cpu-baseline`, SDN의 상태 — `sdn-setup`, SDN 켜기 — `sdn-auto`, 만들기 창의 칸 — 그 자원을 가진 capability, 설정 목차에서 이어지는 다른 화면 — 그 화면을 가진 capability, 사이드바와 옛 주소 넘기기 — `web-shell`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: "바꾼 것만"을 켜면 기본값과 다른 줄 일부가 사라진다. 지금 동작 — HA 예약이 노드 1대이면 기본값(예약 없음)과 다른데도 권장 배지라 감추고, 이것만 바꾼 고가용성 장에는 모두 기본값이라는 글이 보인다. 배지가 없는 할당 한도 스위치와 노드별 배율 줄도 감춘다. 의심하는 까닭 — 안내서 `docs/guide/web-ui.md` 설정 화면은 이 스위치가 기본값과 다른 줄만 남긴다고 하고, 계획 110은 권장 줄을 감춘다고 적지 않았다. 앵커 — `web/src/settings/HaSection.tsx::HaSection`, `web/src/settings/parts.tsx::SettingRow`.
  - 의문: 웹에서 고치는 사이 남이 같은 줄을 바꾼 것이 watch로 먼저 오면, 저장이 새 판을 `If-Match`로 보내 알리지 않고 덮는다. CPU 카드만 고치기 시작한 판을 보내 412로 알린다. 앵커 — `web/src/settings/draft.tsx::SettingsDraftProvider`, `web/src/api/LiveProvider.tsx::LiveProvider`.
