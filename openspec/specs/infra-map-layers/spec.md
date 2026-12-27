# 인프라 맵의 층(스토리지·네트워크·HA·추천)과 실시간 작업

> 기준 main `6f633c4b` (2026-12-24) · 도메인 web · 계보 계획 70, 75, 133, 134 · 안내서 `docs/guide/web-ui.md#클러스터-지도-화면`

## Purpose

인프라 맵은 노드와 VM을 그린 바탕 위에 층(화면 글은 "레이어")을 얹어 스토리지 풀, 물리 네트워크, HA, 최적 배치 추천을 보이고, 층과 상관없이 옮기는 VM의 화살표와 "진행 중 작업"
띠를 보인다. 장애가 난 포트가 어느 네트워크를 끊는지, HA 복구가 어디까지 갔는지를 한 화면에서 보려는 운영자가 쓴다. 이 스펙은 층이 무엇을 그리고 언제 막히며 누구에게 보이는지만 정한다.
그리는 값은 그 값을 가진 스펙(`storage-pools`, `physical-network`, `ha-recovery`, `ha-checks`, `optimal-placement`)이 정한다.

## Requirements

### Requirement: 층 다섯을 따로 켜고 끈다

웹 인프라 맵은 부하·스토리지·네트워크·HA·추천의 다섯 층을 저마다 켜고 끄게 하고, 고른 적이 없으면 큰 맵은 부하만, 홈의 맵은 부하와 네트워크를 켜야 한다(SHALL).

#### Scenario: 큰 맵을 처음 연다

- **GIVEN** 층을 고른 적이 없다
- **WHEN** 큰 맵을 연다
- **THEN** 레일이 없고 `GET /topology/physical`을 한 번도 부르지 않는다

#### Scenario: 홈의 맵을 처음 연다

- **GIVEN** 층을 고른 적이 없다
- **WHEN** 루트 `cluster.read`가 있는 사용자가 홈의 맵을 연다
- **THEN** 물리 관계를 읽어 "vmbr0 · lan, v100 (VLAN 100)" 같은 레일을 그린다

### Requirement: 스토리지 층은 로컬 풀을 받침으로 공유 풀을 띠로 그린다

웹 인프라 맵은 스토리지 층을 켜면 위트니스가 아닌 노드의 블록 앞에 로컬 풀마다 받침 한 조각을, 공유 풀이 있으면 "배치 안 됨"을 뺀 판마다 그 이름을 적은 띠를 그려야 한다(SHALL).

#### Scenario: 준비되지 않은 로컬 풀

- **WHEN** 노드의 로컬 풀 `local`이 준비되지 않았다
- **THEN** 받침에서 그 풀의 조각에 빨간 빗금이 더해지고, 층을 끄면 받침과 빗금이 없다

#### Scenario: 받침의 색

- **GIVEN** 노드에 사용률 40%와 92%인 로컬 풀이 있다
- **WHEN** 스토리지 층을 켠다
- **THEN** 받침은 두 조각이고 둘 다 가장 나쁜 풀의 색(90% 이상은 위험색, 70% 이상은 경고색, 크기를 모르거나 그 밑은 조용한 색)이다

#### Scenario: 공유 풀

- **WHEN** 공유 풀 `nfs`가 있다
- **THEN** 판 앞 가장자리의 띠에 "공유: nfs"가 있고 받침에는 `nfs`의 조각이 없다

#### Scenario: 준비되지 않은 공유 풀

- **WHEN** 공유 풀 `nfs`가 한 노드에서만 준비되지 않았다
- **THEN** 그 노드 블록 옆에 노란 눈금이 선다

#### Scenario: 목록에 없는 풀

- **WHEN** 노드의 상태에 남은 풀 이름이 화면이 읽은 풀 목록에 없다
- **THEN** 그 풀은 받침에도 눈금에도 들지 않는다

### Requirement: HA 층은 강제 차단이 없는 노드와 HA VM을 드러낸다

웹 인프라 맵은 HA 층을 켜면 강제 차단이 없다고 아는 노드의 둘레에 점선을 두르고 HA VM 타일의 테두리를 강조색으로 굵게 그려야 한다(SHALL).

#### Scenario: 강제 차단이 없는 노드

- **WHEN** 노드가 `status.version`은 알리고 `status.ha`는 알리지 않는다
- **THEN** 노드 블록 둘레에 회색 점선이 있다

#### Scenario: 강제 차단을 알 수 없는 노드

- **WHEN** 노드가 `status.ha`도 `status.version`도 알리지 않거나 위트니스다
- **THEN** 둘레 점선을 그리지 않는다

#### Scenario: HA VM의 테두리

- **GIVEN** HA가 켜진 VM의 타일은 층과 상관없이 밝은 테두리가 있다
- **WHEN** HA 층을 켠다
- **THEN** 그 테두리가 강조색으로 바뀌고 굵어진다

### Requirement: 추천 층은 배치 요약이 없거나 최적 배치가 꺼졌으면 막힌다

웹 인프라 맵은 `GET /placement`를 읽지 못하거나 최적 배치의 모드가 `off`면 추천 층의 체크 상자를 까닭과 함께 막고 추천을 그리지 않아야 한다(SHALL).

#### Scenario: 리더에서 읽지 못한다

- **WHEN** `GET /placement`가 503 `placement_unavailable`이다
- **THEN** 추천 체크 상자가 막히고 "(배치 요약을 읽지 못함)"이 붙는다

#### Scenario: 최적 배치가 꺼져 있다

- **WHEN** `GET /placement`의 `settings.mode`가 `off`다
- **THEN** 추천 체크 상자가 막히고 "(최적 배치 꺼짐)"이 붙는다

#### Scenario: 켜 둔 층이 막혔다가 풀린다

- **GIVEN** 추천 층을 켜 두었고 `GET /placement`를 읽지 못해 체크가 풀려 보인다
- **WHEN** 15초마다 다시 읽는 `GET /placement`가 200으로 돌아온다
- **THEN** 다시 고르지 않아도 추천 층이 켜져 있다

### Requirement: 추천 화살표는 아직 시작하지 않은 추천을 VM마다 하나만 그린다

웹 인프라 맵은 추천 층을 켜면 `task`가 없고 두 노드를 모두 아는 추천을, 이미 옮기는 중인 VM의 것은 빼고 멈춘 회색 점선 화살표로 그려야 한다(SHALL).

#### Scenario: 추천 하나

- **WHEN** VM `job`을 `n2`에서 `n1`로 옮기라는 추천이 있다
- **THEN** 두 노드 사이의 화살표에 "추천: job n2 → n1"이 붙는다

#### Scenario: 그리지 않는 추천

- **WHEN** 추천에 `task`가 있거나, 대상이 화면이 모르는 노드이거나, 그 VM의 마이그레이션 화살표가 있다
- **THEN** 그 추천의 화살표가 없다

#### Scenario: 추천 층이 꺼져 있다

- **WHEN** 추천 층을 끈 채 목록 보기를 연다
- **THEN** 진행 중 마이그레이션은 있고 "추천:"으로 시작하는 단추는 없다

### Requirement: 추천은 그 VM을 옮길 수 있는 사람만 확인한 뒤 적용한다

웹 인프라 맵은 추천 화살표의 서랍에서 추천한 VM의 `vm.migrate`가 있는 사용자에게만 "적용"을 보이고, 확인을 받은 뒤 `POST /placement/recommendations/{id}/apply`를 보내야 한다(SHALL).

#### Scenario: 적용한다

- **GIVEN** VM `job`의 추천은 복사할 메모리가 2 GiB다
- **WHEN** 관리자가 화살표를 눌러 "적용"을 누르고 확인 대화상자에서 다시 "적용"을 누른다
- **THEN** 서랍에 2 GiB가 보이고, 요청은 그 추천의 id로 한 번 나간다

#### Scenario: 옮길 권한이 없다

- **WHEN** `job`의 `vm.migrate`가 없는 사용자가 같은 화살표를 누른다
- **THEN** 서랍에 복사할 메모리는 보이고 "적용"은 없다

#### Scenario: 폴더 안에서만 옮길 수 있다

- **GIVEN** 루트에는 `vm.migrate`가 없고 `job`이 든 폴더에만 있다
- **WHEN** 그 사용자가 화살표를 누른다
- **THEN** "적용"이 있다

### Requirement: 진행 중인 마이그레이션은 층과 상관없이 화살표로 그린다

웹 인프라 맵은 `status.migration`의 대상이 화면이 아는 다른 노드인 VM마다, 켠 층과 상관없이 지금 노드에서 대상으로 가는 화살표를 VM 이름과 진행 단계를 붙여 그려야 한다(SHALL).

#### Scenario: 디스크를 복사하는 중

- **WHEN** VM `mig`의 마이그레이션 Task가 `copying-disks` 단계에서 100 가운데 62를 복사했다
- **THEN** 화살표에 "mig → n2 · 62%"가 붙고, 전체 크기를 아직 모르면 0%다

#### Scenario: 메모리를 옮기는 중

- **WHEN** 같은 Task가 `migrating-memory` 단계다
- **THEN** 화살표에 %가 없고 "mig → n2 · 메모리 옮기는 중"이 붙는다

#### Scenario: 모르는 단계

- **WHEN** 단계가 화면이 모르는 `disks`다
- **THEN** 단계의 원문을 적지 않고 "web → b"처럼 VM과 대상만 적는다

#### Scenario: 대상을 모른다

- **WHEN** 대상이 화면의 노드 목록에 없다
- **THEN** 화살표가 없고 VM은 지금 노드에 그린다

### Requirement: 물리 관계는 네트워크 층을 켠 클러스터 읽기 사용자에게만 읽는다

웹 인프라 맵은 네트워크 층이 켜져 있고 사용자에게 루트 `cluster.read`가 있을 때만 `GET /topology/physical`을 읽고 15초마다 새로 고쳐야 한다(SHALL).

#### Scenario: 네트워크 층을 켜지 않았다

- **WHEN** 관리자가 부하 층만 켠 맵을 연다
- **THEN** `GET /topology/physical`을 부르지 않는다

#### Scenario: 네트워크 층을 켰다

- **WHEN** 관리자가 부하와 네트워크 층을 켠 맵을 연다
- **THEN** 물리 관계를 읽어 포트 줄, 레일, 링크 장애 꼬리표를 그린다

#### Scenario: 루트를 읽을 수 없다

- **WHEN** 루트 `cluster.read`가 없는 사용자가 네트워크 층을 켠다
- **THEN** `GET /topology/physical`을 부르지 않고 업링크 띠만 그린다

### Requirement: 포트를 그릴 수 없으면 노드마다 업링크 띠 하나로 보인다

웹 인프라 맵은 네트워크 층을 켰는데 물리 관계가 없거나 요약 단계이면, 포트 줄 대신 노드가 알린 쓰는 업링크의 상태를 합친 색 띠 하나를 노드마다 그려야 한다(SHALL).

#### Scenario: 물리 관계가 거절된다

- **WHEN** `GET /topology/physical`이 403이거나 409 `cluster_upgrading`이다
- **THEN** 레일과 포트 줄이 없고, 범례에는 "업링크 정상"·"업링크 일부 끊김"·"업링크 없음"만 있고 레일 줄이 없다

#### Scenario: 맵을 줄여 본다

- **GIVEN** 물리 관계를 읽어 포트 줄을 그렸다
- **WHEN** 맵이 요약 단계가 된다
- **THEN** 포트 줄이 접히고 업링크 띠가 보이며 레일 띠는 남는다

#### Scenario: 띠의 상태를 합친다

- **GIVEN** 본딩, 그리고 본딩의 구성 포트가 아니면서 다른 장치에 묶였거나 주소가 있는 이더넷만 센다
- **WHEN** 센 것이 모두 살아 있거나, 일부만 살아 있거나 본딩이 `degraded`거나, 하나도 살아 있지 않다
- **THEN** 차례로 정상, 일부 끊김, 없음의 색이다

#### Scenario: 셀 것이 없다

- **WHEN** 노드가 인터페이스를 알리지 않거나 쓰는 업링크가 없다
- **THEN** 띠를 그리지 않는다

### Requirement: 물리 관계를 다시 읽지 못하면 마지막 답이라고 알린다

웹 인프라 맵은 물리 관계를 한 번 받은 뒤 403·409가 아닌 까닭으로 다시 읽지 못하면 받아 둔 포트와 레일을 그대로 그리고 마지막 답이라고 적어야 한다(SHALL).

#### Scenario: 다시 읽기가 500이다

- **GIVEN** 네트워크 층에 포트 줄과 레일이 그려져 있다
- **WHEN** 다음 `GET /topology/physical`이 500으로 실패한다
- **THEN** 그림은 그대로이고 "링크를 다시 읽지 못해 마지막 답을 보입니다."가 보인다

#### Scenario: 옛 판 노드가 섞였다

- **WHEN** 받은 답에 `legacy`가 `true`인 노드가 있다
- **THEN** 맵 위에 "옛 판 — 일부 정보 없음"이 보인다

### Requirement: 네트워크 층은 SDN 게이트웨이 노드에 꼬리표를 단다

웹 인프라 맵은 네트워크 층을 켜면 `spec.sdn.gateway`가 정해졌거나 `status.sdn.gateway`가 `true`인 노드에 "GW" 꼬리표를 달아야 한다(SHALL).

#### Scenario: 게이트웨이 노드

- **WHEN** 노드의 `spec.sdn.gateway`가 1이다
- **THEN** 네트워크 층을 켜면 "GW"가 붙고 끄면 없다

### Requirement: 포트 줄은 쓰는 물리 포트를 본딩끼리 모아 8개까지 그린다

웹 인프라 맵은 네트워크 층을 켜면 위트니스가 아닌 노드의 블록 앞에 역할이 `uplink`·`underlay`·`service`인 물리 포트를 노드가 알린 차례로, 같은 본딩의 구성 포트는 이웃하게 모아 8개까지 그려야 한다(SHALL).

#### Scenario: 본딩의 포트가 떨어져 있다

- **GIVEN** 노드가 `eno1`, `eno3`, `eno2` 차례로 알렸고 `eno1`과 `eno2`는 `bond0`의 구성 포트, `eno3`은 `underlay`다
- **WHEN** 포트 줄을 그린다
- **THEN** 차례는 `eno1`, `eno2`, `eno3`이고 앞의 둘을 `bond0`의 테두리가 두른다

#### Scenario: 줄에 들지 않는 것

- **WHEN** 역할이 `unused`인 `eno4`, 브리지 `vmbr0`, 본딩 `bond0`이 있다
- **THEN** 셋 다 포트 줄의 포트가 아니다

#### Scenario: 주소만 가진 포트

- **WHEN** 브리지도 본딩도 없이 클러스터 링크 주소만 가진 `ens1f0`의 역할이 `service`다
- **THEN** 포트 줄에 든다

#### Scenario: 포트가 8개를 넘는다

- **WHEN** 줄에 들 포트가 10개다
- **THEN** 앞의 8개를 그리고 그 옆에 "+2"를 적는다

### Requirement: 포트의 상태는 색과 모양으로 함께 보인다

웹 인프라 맵은 포트 줄의 포트를 `health`대로 연결됨·저하·끊김의 색으로 그리고 저하에는 빗금, 끊김에는 ×를 더하며, 오프라인 노드의 포트는 모두 모름으로 그려야 한다(SHALL).

#### Scenario: 본딩의 포트 하나가 끊긴다

- **WHEN** `n1`의 `bond0`에서 `eno1`이 끊기고 `eno2`는 살아 있다
- **THEN** `eno1`은 끊김, `eno2`는 연결됨, `bond0`의 테두리는 저하다
- **AND** 윗면에 ×가 있는 `eno1` 위에 장애 표시가 선다

#### Scenario: 노드가 오프라인이다

- **WHEN** 물리 관계의 `online`이 `false`인 노드를 그린다
- **THEN** 그 노드의 포트는 마지막으로 본 상태가 `up`이어도 모두 모름의 회색이다

### Requirement: 링크 장애가 있는 노드에는 그 수를 꼬리표로 단다

웹 인프라 맵은 네트워크 층을 켜면 그 노드의 `impact`와 `unreachable`을 더한 수가 0보다 큰 노드에 "링크 ✕ n"을 달고, `unreachable`이 있거나 `severity`가 `down`인 것이 하나라도 있으면 위험색으로 해야 한다(SHALL).

#### Scenario: 장애 둘

- **WHEN** `n1`의 `eno1`이 끊겨 `degraded`이고 `eno3`이 끊겨 `down`이다
- **THEN** `n1`에 "링크 ✕ 2"가 위험색으로 붙고 장애가 없는 `n2`에는 없다

#### Scenario: 이중화만 잃었다

- **WHEN** `impact`가 `degraded` 하나뿐이다
- **THEN** "링크 ✕ 1"이 경고색으로 붙는다

#### Scenario: 노드에 없는 네트워크에 붙은 VM

- **WHEN** `impact`는 비었고 `unreachable`에 네트워크가 하나 있다
- **THEN** 수는 1이고 위험색이다

#### Scenario: 네트워크 층을 끈다

- **WHEN** 네트워크 층을 끈다
- **THEN** 이 꼬리표가 없다

### Requirement: 레일은 같은 것에 실린 네트워크를 묶고 가장 나쁜 상태를 갖는다

웹 인프라 맵은 네트워크를 `carrier`가 같은 것끼리 레일 하나로 묶고, 레일마다 노드의 상태를 그 네트워크들의 `state` 가운데 `absent`, `up`, `unknown`, `degraded`, `down` 차례로 가장 나쁜 것으로 정해야 한다(SHALL).

#### Scenario: 같은 브리지의 두 네트워크

- **WHEN** `lan`과 `v100`이 모두 브리지 `vmbr0`에 실리고 `overlay`는 `underlay`에 실린다
- **THEN** 레일은 `underlay`(`overlay`)와 `vmbr0`(`lan`, `v100`) 둘이다

#### Scenario: 상태가 갈린다

- **WHEN** 한 노드에서 같은 레일의 두 네트워크가 `absent`와 `down`이다
- **THEN** 그 노드의 레일 상태는 `down`이고, 모두 `absent`인 노드는 `absent`다

#### Scenario: 모름이 섞인다

- **WHEN** 한 노드에서 같은 레일의 두 네트워크가 `up`과 `unknown`이거나, `unknown`과 `degraded`다
- **THEN** 앞은 `unknown`, 뒤는 `degraded`다

### Requirement: 판에는 그 판의 노드가 쓰는 레일만 8개까지 깐다

웹 인프라 맵은 판마다 그 판의 노드 가운데 하나라도 `absent`가 아닌 레일만 이름 차례로 8개까지, 실린 네트워크의 이름을 붙여 판 앞쪽에 깔아야 한다(SHALL).

#### Scenario: 레일의 이름

- **WHEN** `vmbr0`에 `lan`과 VLAN 100인 `v100`이, `underlay`에 VXLAN `overlay`가 실렸다
- **THEN** 레일의 글은 "vmbr0 · lan, v100 (VLAN 100)"과 "underlay(VXLAN) · overlay"다

#### Scenario: 네트워크가 많은 레일

- **WHEN** 레일에 네트워크가 셋 이상이다
- **THEN** 첫 이름만 적고 나머지는 "lan +2"처럼 수로 줄인다

#### Scenario: 레일이 많은 판

- **GIVEN** 판 `a`의 노드는 레일 12개를, 판 `b`의 노드는 그 가운데 둘만 쓴다
- **WHEN** 네트워크 층을 켠다
- **THEN** 판 `a`에는 8개와 "레일 +4"가, 판 `b`에는 2개가 있다

#### Scenario: 같은 레일의 색

- **WHEN** 같은 레일이 여러 판에 있다
- **THEN** 판이 달라도 색이 같고, 그 레일을 실은 포트의 윗면에도 같은 색 줄무늬가 있다

#### Scenario: 레일이 차지하는 자리

- **WHEN** 네트워크 층을 켠다
- **THEN** 레일은 노드와 포트 줄 앞에 놓여 겹치지 않고, 판은 레일의 띠와 줄 사이의 선이 지날 만큼만 깊어지며 다른 판과 겹치지 않는다

### Requirement: 선은 노드의 포트에서 레일까지 블록에 가리지 않게 잇는다

웹 인프라 맵은 레일을 쓰는 노드마다 그 레일을 실은 첫 포트에서 레일까지 선을 하나 긋고, 그 선이 노드 블록과 쌓인 타일 뒤로 지나지 않게 해야 한다(SHALL).

#### Scenario: 앞줄과 뒷줄

- **WHEN** 한 판에 노드가 두 줄 이상 있다
- **THEN** 앞줄의 선은 포트에서 레일로 곧장 가고, 뒷줄의 선은 줄 앞의 길과 판 오른쪽의 줄기를 지나 레일의 오른쪽 끝으로 간다

#### Scenario: 노드와 레일이 많다

- **WHEN** 노드 64대와 레일 8개를 그린다
- **THEN** 선은 512개이고 어느 선도 블록이나 타일에 가려지지 않으며 다른 레일의 길·줄기와 겹치지 않는다

#### Scenario: 줄에 그리지 못한 포트

- **WHEN** 레일을 실은 포트가 줄의 9번째라 그려지지 않았다
- **THEN** 선은 블록 앞 가운데에서 나간다

#### Scenario: 선의 상태

- **WHEN** 노드의 레일 상태가 저하, 끊김, 모름이다
- **THEN** 차례로 점선, 가운데가 비고 ×가 있는 선, 더 잔 점선이고, `absent`면 선이 없다

### Requirement: 선이 32개를 넘으면 밝힌 것의 선만 그린다

웹 인프라 맵은 선이 모두 32개 이하일 때만 다 그리고, 넘으면 가리키거나 초점을 두거나 고른 레일·포트·노드의 선만 그려야 한다(SHALL).

#### Scenario: 선이 적다

- **WHEN** 노드 9대가 레일 3개를 써 선이 27개다
- **THEN** 모두 그린다

#### Scenario: 선이 많다

- **GIVEN** 노드 32대가 레일 8개를 써 선이 256개다
- **WHEN** 아무것도 밝히지 않았다가 레일 `br3`을 고른다
- **THEN** 처음에는 선이 없고, 고른 뒤에는 `br3`의 선 32개와 그 레일을 실은 포트의 둘레가 굵게 보인다

#### Scenario: 밝히면 나머지를 흐린다

- **WHEN** 선이 적은 맵에서 레일 `vmbr0`을 고른다
- **THEN** 그 레일의 선과 포트 둘레는 굵고 나머지 포트·레일 그림의 투명도는 0.35다

#### Scenario: 요약 단계

- **WHEN** 맵이 요약 단계다
- **THEN** 선이 몇 개든 그리지 않는다

### Requirement: 포트와 레일의 카드는 실은 네트워크와 장애의 영향을 적는다

웹 인프라 맵은 포트를 가리키거나 열면 상태·속도·실은 레일·본딩·스위치 이웃과 그 포트의 장애가 끊는 브리지·네트워크·VM의 수를, 레일이면 실린 네트워크와 이 판에서 그 레일을 쓰는 노드의 상태를 적어야 한다(SHALL).

#### Scenario: 본딩의 끊긴 포트

- **GIVEN** `n1`의 `eno1`이 끊겨 `lan`과 `v100`, VM 3개가 이중화를 잃었고 LLDP 이웃은 `sw1`의 `Gi1/0/1`이다
- **WHEN** `eno1`을 연다
- **THEN** "네트워크 2개·VM 3개 이중화 잃음", "브리지: vmbr0", "lan, v100", 스위치 `sw1 · Gi1/0/1`이 있다

#### Scenario: LLDP 이웃이 없다

- **WHEN** 이웃을 모르는 `eno2`를 연다
- **THEN** "lldpd를 설치하면 스위치 포트가 보입니다."가 있다

#### Scenario: 레일을 연다

- **WHEN** 두 노드가 쓰는 레일 `vmbr0`을 연다
- **THEN** "lan, v100 (VLAN 100)"과, 노드마다 "n1 eno1 · 저하"처럼 포트와 상태가 있다

### Requirement: 실행 중인 자동 작업이 있으면 맵 위에 띠를 보인다

웹 인프라 맵은 HA 복구, HA 검사, 최적 배치의 실행이 하나라도 있으면 켠 층과 상관없이 "진행 중 작업" 띠에 실행마다 한 줄과 그 실행이 옮기는 VM의 단계를 적고, 없으면 띠를 그리지 않아야 한다(SHALL).

#### Scenario: HA 복구가 돈다

- **GIVEN** 꺼진 `n2`의 HA VM `db`는 받을 노드가 없고 `web`은 `n1`에서 켜지는 중이다
- **WHEN** 맵을 연다
- **THEN** 띠에 "HA 복구 · n2 · 0/2 완료"와 "db → — · 기다림", "web → n1 · 시작 중"이 있다

#### Scenario: 도는 것이 없다

- **WHEN** 실행이 하나도 없다
- **THEN** "진행 중 작업" 띠가 없다

#### Scenario: 옮기는 VM이 많다

- **WHEN** 실행 하나가 VM 9개를 옮긴다
- **THEN** 앞의 6개만 적고 "3개 더"를 붙인다

### Requirement: HA 복구 실행은 꺼진 노드에 남은 HA VM과 옮긴 VM의 단계를 센다

웹 인프라 맵은 꺼진 노드에 자리한 켜 둘 HA VM과, 최근의 `vm-ha-recover` Task가 그 노드에서 옮긴 VM을 노드마다 HA 복구 실행 하나로 묶고 VM마다 단계를 정해야 한다(SHALL).

#### Scenario: VM마다 단계가 다르다

- **GIVEN** `n2`가 꺼졌고, HA VM 하나는 아직 `n2`에 있으며 넷은 기록 Task로 다른 노드에 놓였다
- **WHEN** 놓인 넷이 차례로 꺼져 있음, `starting`, `running`, `failed`다
- **THEN** 단계는 `waiting`, `assigned`, `starting`, `done`, `failed`이고 5개 가운데 1개가 완료다

#### Scenario: 복구하지 않는 VM

- **WHEN** `n2`에 HA가 아닌 VM과, `spec.power`가 `stopped`인 HA VM이 있다
- **THEN** 둘 다 실행에 들지 않는다

#### Scenario: 뜻대로 꺼진 노드

- **WHEN** 노드가 대기(`standby`)로 꺼졌거나 `status.shutdown.action`이 `freeze`다
- **THEN** 켜 둘 HA VM이 남아 있어도 HA 복구 실행이 없다

#### Scenario: 받은 노드에서 또 옮겼다

- **WHEN** 기록 Task가 놓은 노드와 VM의 지금 `spec.node`가 다르다
- **THEN** 그 VM은 이 실행에서 빠진다

### Requirement: HA 검사 실행은 노드와 검사마다 하나다

웹 인프라 맵은 노드가 `failing`으로 알린 검사, 최근의 `ha-check`·`ha-check-observe` Task, 끄기 요청(`status.ha.evict`)이 있는 VM을 노드와 검사 이름마다 실행 하나로 묶고, 대응한 VM의 단계를 적어야 한다(SHALL).

#### Scenario: 다른 노드에서 다시 켠다

- **GIVEN** `n1`의 검사 `nas`가 실패 중이고 `restart_elsewhere` 기록에 VM 셋이 있다
- **WHEN** 하나는 끄기 요청이 있고, 하나는 `n3`에서 돌고, 하나는 디스크를 25% 복사한 라이브 마이그레이션 중이다
- **THEN** 단계는 `stopping`, `done`, 25%의 `running`이다

#### Scenario: 아직 대응하지 않았다

- **WHEN** 검사 `link`가 60초째 실패하고 기록 Task가 없다
- **THEN** 옮기는 VM 없이 "HA 검사 실패 · n1 · link · 1분째"가 있다

#### Scenario: 관찰만 하는 검사

- **WHEN** 최근 기록이 `would`가 `fence`인 `ha-check-observe`다
- **THEN** 옮기는 VM이 없고 줄에 "관찰만"이 있다

#### Scenario: 대응이 실패했다

- **WHEN** 가장 새 기록 Task의 상태가 `failed`다
- **THEN** 줄에 "대응 실패"가 있다

### Requirement: 실시간 작업은 볼 수 없는 VM의 이름을 적지 않는다

웹 인프라 맵은 HA 검사 기록에 적힌 VM 이름이 사용자가 볼 수 있는 VM 목록에 없으면 그 이름을 적지 않고 수로만 알려야 한다(SHALL).

#### Scenario: 넷 가운데 하나를 볼 수 없다

- **WHEN** `ha-check` 기록의 `vms`에 VM 넷이 있고 하나는 사용자의 VM 목록에 없다
- **THEN** 줄에 "볼 수 없는 VM 1개"가 있고 그 이름은 띠, 화살표, 꼬리표 어디에도 없다

#### Scenario: HA 복구와 최적 배치

- **WHEN** HA 복구나 최적 배치가 옮긴 VM이 사용자의 VM 목록에 없다
- **THEN** 그 VM은 실행에서 빠지고 완료 수와 전체 수에도 들지 않는다

### Requirement: 최적 배치 실행은 이 탭이 본 적용된 추천을 기억해 센다

웹 인프라 맵은 `GET /placement`에서 한 번이라도 `task`와 함께 본 추천을 그 Task가 목록에 있는 동안 탭의 메모리에 기억하고, Task의 상태로 최적 배치 실행 하나의 단계를 정해야 한다(SHALL).

#### Scenario: Task마다 단계가 다르다

- **WHEN** 적용한 옮기기 넷의 Task가 `pending`, 디스크를 25% 복사한 `running`, `succeeded`, `failed`다
- **THEN** 단계는 차례로 `queued`, 25%의 `running`, `done`, `failed`이고 "최적 배치 실행 · 1/4 완료"다

#### Scenario: 다음 회차에 추천이 사라진다

- **GIVEN** `task`가 있는 추천을 한 번 받았다
- **WHEN** 다음 `GET /placement`에 그 추천이 없다
- **THEN** 실행에 그대로 남고, 그 Task가 목록에서 지워지면 빠진다

#### Scenario: 새로 고친다

- **WHEN** 브라우저에서 쪽을 새로 고친다
- **THEN** 기억이 없어지고 지금 `GET /placement`에 있는 것만 센다

### Requirement: 끝난 실행은 마지막 일 뒤 5분까지만 보인다

웹 인프라 맵은 모든 단계가 `done`이나 `failed`인 실행을 마지막 일 뒤 5분 동안만 보이고, 30분보다 오래된 HA 기록 Task는 실행으로 세지 않아야 한다(SHALL).

#### Scenario: 막 끝났다

- **WHEN** 하나뿐인 VM의 HA 복구가 1초 전에 끝났다
- **THEN** 실행이 보이고 줄 끝에 "끝남"이 있다

#### Scenario: 5분이 지났다

- **WHEN** 같은 실행이 끝난 지 5분을 넘었다
- **THEN** 띠와 맵에서 사라진다

#### Scenario: 실패가 이어진다

- **WHEN** HA 검사가 아직 `failing`이고 대응 기록은 5분보다 오래됐다
- **THEN** 실행이 계속 보인다

### Requirement: 받을 노드를 정한 옮기기는 화살표로 진행 중인 노드는 꼬리표로 그린다

웹 인프라 맵은 실행의 VM 가운데 받을 노드가 정해졌고 라이브 마이그레이션 중이 아닌 것을 단계에 맞는 색의 화살표로 그리고, 진행 중인 실행의 노드에는 꼬리표를 달아야 한다(SHALL).

#### Scenario: 켜지는 중인 VM

- **GIVEN** 꺼진 `n2`에 HA VM 둘이 있었고 `web`은 `n1`에서 켜지는 중이며 `db`는 기다린다
- **WHEN** 층을 모두 끈 맵을 본다
- **THEN** `n2`에서 `n1`로 흐르는 점선 화살표에 "web → n1 · 시작 중"이 붙고 `db`의 화살표는 없다
- **AND** `n2`에 "HA 복구 0/2" 꼬리표가 깜박인다

#### Scenario: 끝난 옮기기의 색

- **WHEN** 단계가 `done`이거나 `failed`다
- **THEN** 화살표가 흐르지 않고 차례로 초록과 빨강이다

#### Scenario: 이미 화살표가 있는 VM

- **WHEN** 실행의 VM이 라이브 마이그레이션 중이다
- **THEN** 마이그레이션 화살표만 있고, 실행의 화살표가 있는 VM의 추천 화살표는 그리지 않는다

#### Scenario: 검사가 실패 중인 노드

- **WHEN** 노드의 검사가 `failing`이다
- **THEN** "검사 실패"가 붙고, 그 노드에서 HA 복구도 진행 중이면 "HA 복구 n/m"만 붙는다

### Requirement: 노드가 있는 실행의 줄을 누르면 그 노드를 연다

웹 인프라 맵은 띠에서 HA 복구나 HA 검사 실행의 줄을 누르면 맵을 그 노드로 옮기고 큰 맵에서는 노드 서랍을 열어야 한다(SHALL).

#### Scenario: HA 복구의 줄

- **WHEN** 큰 맵에서 "HA 복구 · n3 · 0/1 완료"를 누른다
- **THEN** `n3`의 서랍이 열린다

#### Scenario: VM을 누른다

- **WHEN** 큰 맵의 띠에서 "web → n1 · 시작 중"을 누른다
- **THEN** 출발 노드, 대상 노드, 단계와 "작업 열기"가 있는 `web`의 화살표 서랍이 열리고, 화살표가 없는 VM이면 VM 서랍이 열린다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 층 다섯을 따로 켜고 끈다 | `web/src/clusterMap/paths.ts::MAP_LAYERS` `web/src/clusterMap/InfraMap.tsx::parseLayers` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 스토리지 층은 로컬 풀을 받침으로 공유 풀을 띠로 그린다 | `web/src/clusterMap/model.ts::nodePools` `web/src/clusterMap/model.ts::poolTone` `web/src/clusterMap/paths.ts::nodeMarks` `web/src/clusterMap/MapScene.tsx::NodeShape` `web/src/clusterMap/MapScene.tsx::Slab` | `web/src/clusterMap/paths.test.ts` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| HA 층은 강제 차단이 없는 노드와 HA VM을 드러낸다 | `web/src/clusterMap/model.ts::toModel` `web/src/clusterMap/model.ts::isHa` `web/src/clusterMap/paths.ts::nodeMarks` `web/src/clusterMap/MapScene.tsx::Piece` | `web/src/clusterMap/paths.test.ts` | 시험 |
| 추천 층은 배치 요약이 없거나 최적 배치가 꺼졌으면 막힌다 | `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/clusterMap/data.ts::useClusterMapData` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 추천 화살표는 아직 시작하지 않은 추천을 VM마다 하나만 그린다 | `web/src/clusterMap/model.ts::toModel` `web/src/clusterMap/labels.ts::linkText` `web/src/clusterMap/MapScene.tsx::Link` | `web/src/clusterMap/model.test.ts` `web/src/clusterMap/labels.test.ts` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 추천은 그 VM을 옮길 수 있는 사람만 확인한 뒤 적용한다 | `web/src/clusterMap/MapSheet.tsx::MoveSheet` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 진행 중인 마이그레이션은 층과 상관없이 화살표로 그린다 | `web/src/clusterMap/model.ts::toModel` `web/src/clusterMap/data.ts::migrationProgress` `web/src/tasks/tasks.ts::migrationPercent` `web/src/clusterMap/labels.ts::linkText` | `web/src/clusterMap/model.test.ts` `web/src/clusterMap/labels.test.ts` `web/src/clusterMap/data.test.ts` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 물리 관계는 네트워크 층을 켠 클러스터 읽기 사용자에게만 읽는다 | `web/src/physical/api.ts::usePhysicalTopology` `web/src/physical/api.ts::PHYSICAL_REFRESH_MS` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 포트를 그릴 수 없으면 노드마다 업링크 띠 하나로 보인다 | `web/src/physical/api.ts::isUnavailable` `web/src/clusterMap/model.ts::uplinkState` `web/src/clusterMap/layout.ts::portRowShown` `web/src/clusterMap/paths.ts::nodeMarks` `web/src/clusterMap/Legend.tsx::Legend` | `web/src/clusterMap/ClusterMapPage.test.tsx` `web/src/clusterMap/paths.test.ts` | 시험 |
| 물리 관계를 다시 읽지 못하면 마지막 답이라고 알린다 | `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/physical/api.ts::isUnavailable` | — | 코드 |
| 네트워크 층은 SDN 게이트웨이 노드에 꼬리표를 단다 | `web/src/clusterMap/model.ts::toModel` `web/src/clusterMap/paths.ts::nodeMarks` | `web/src/clusterMap/paths.test.ts` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 포트 줄은 쓰는 물리 포트를 본딩끼리 모아 8개까지 그린다 | `web/src/clusterMap/network.ts::isRowPort` `web/src/clusterMap/network.ts::nodeNet` `web/src/clusterMap/layout.ts::portRow` `web/src/clusterMap/layout.ts::PORT_MAX` | `web/src/clusterMap/network.test.ts` `web/src/clusterMap/layout.net.test.ts` `web/src/clusterMap/MapScene.dom.test.tsx` | 시험 |
| 포트의 상태는 색과 모양으로 함께 보인다 | `web/src/clusterMap/network.ts::nodeNet` `web/src/clusterMap/netPaths.ts::netPaths` `web/src/clusterMap/netUi.tsx::NetShape` | `web/src/clusterMap/network.test.ts` `web/src/clusterMap/layout.net.test.ts` | 시험 |
| 링크 장애가 있는 노드에는 그 수를 꼬리표로 단다 | `web/src/clusterMap/network.ts::nodeNet` `web/src/clusterMap/paths.ts::nodeMarks` `web/src/clusterMap/MapScene.tsx::nodeLabel` | `web/src/clusterMap/network.test.ts` `web/src/clusterMap/MapScene.dom.test.tsx` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 레일은 같은 것에 실린 네트워크를 묶고 가장 나쁜 상태를 갖는다 | `web/src/clusterMap/network.ts::railsOf` `web/src/clusterMap/network.ts::worse` | `web/src/clusterMap/network.test.ts` | 시험 |
| 판에는 그 판의 노드가 쓰는 레일만 8개까지 깐다 | `web/src/clusterMap/layout.ts::slabRails` `web/src/clusterMap/layout.ts::RAIL_MAX` `web/src/clusterMap/layout.ts::railBand` `web/src/clusterMap/layout.ts::laneExtra` `web/src/clusterMap/labels.ts::railName` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` | `web/src/clusterMap/layout.net.test.ts` `web/src/clusterMap/layout.route.test.ts` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 선은 노드의 포트에서 레일까지 블록에 가리지 않게 잇는다 | `web/src/clusterMap/layout.ts::layoutCluster` `web/src/clusterMap/netPaths.ts::wireGeometry` `web/src/clusterMap/netPaths.ts::stubPath` | `web/src/clusterMap/layout.route.test.ts` `web/src/clusterMap/layout.net.test.ts` | 시험 |
| 선이 32개를 넘으면 밝힌 것의 선만 그린다 | `web/src/clusterMap/netPaths.ts::WIRE_ALL` `web/src/clusterMap/netPaths.ts::wiresShown` `web/src/clusterMap/netPaths.ts::litPieces` `web/src/clusterMap/netUi.tsx::NetLayer` | `web/src/clusterMap/layout.route.test.ts` `web/src/clusterMap/MapScene.dom.test.tsx` | 시험 |
| 포트와 레일의 카드는 실은 네트워크와 장애의 영향을 적는다 | `web/src/clusterMap/netUi.tsx::PortCard` `web/src/clusterMap/netUi.tsx::RailCard` `web/src/clusterMap/netUi.tsx::netCard` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 실행 중인 자동 작업이 있으면 맵 위에 띠를 보인다 | `web/src/clusterMap/OpsStrip.tsx::OpsStrip` `web/src/clusterMap/OpsStrip.tsx::runTitle` `web/src/clusterMap/OpsStrip.tsx::MAX_STEPS` | `web/src/clusterMap/OpsStrip.test.tsx` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 (실기 미확인) |
| HA 복구 실행은 꺼진 노드에 남은 HA VM과 옮긴 VM의 단계를 센다 | `web/src/clusterMap/ops.ts::liveOps` `web/src/clusterMap/ops.ts::placedStage` | `web/src/clusterMap/ops.test.ts` | 시험 (실기 미확인) |
| HA 검사 실행은 노드와 검사마다 하나다 | `web/src/clusterMap/ops.ts::liveOps` `web/src/clusterMap/ops.ts::migratingStep` `web/src/clusterMap/OpsStrip.tsx::runTitle` | `web/src/clusterMap/ops.test.ts` | 시험 (실기 미확인) |
| 실시간 작업은 볼 수 없는 VM의 이름을 적지 않는다 | `web/src/clusterMap/ops.ts::liveOps` `web/src/clusterMap/OpsStrip.tsx::runTitle` | `web/src/clusterMap/ops.test.ts` | 시험 (실기 미확인) |
| 최적 배치 실행은 이 탭이 본 적용된 추천을 기억해 센다 | `web/src/clusterMap/OpsStrip.tsx::remember` `web/src/clusterMap/ops.ts::liveOps` | `web/src/clusterMap/ops.test.ts` `web/src/clusterMap/OpsStrip.test.tsx` | 시험 (실기 미확인) |
| 끝난 실행은 마지막 일 뒤 5분까지만 보인다 | `web/src/clusterMap/ops.ts::LINGER_MS` `web/src/clusterMap/ops.ts::RECENT_MS` `web/src/clusterMap/ops.ts::liveOps` | `web/src/clusterMap/ops.test.ts` | 시험 (실기 미확인) |
| 받을 노드를 정한 옮기기는 화살표로 진행 중인 노드는 꼬리표로 그린다 | `web/src/clusterMap/ops.ts::liveOps` `web/src/clusterMap/ops.ts::withOps` `web/src/clusterMap/MapScene.tsx::Link` `web/src/clusterMap/MapScene.tsx::Tags` | `web/src/clusterMap/ops.test.ts` `web/src/clusterMap/MapScene.dom.test.tsx` | 시험 (실기 미확인) |
| 노드가 있는 실행의 줄을 누르면 그 노드를 연다 | `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/clusterMap/OpsStrip.tsx::OpsStrip` `web/src/clusterMap/MapSheet.tsx::MoveSheet` | `web/src/clusterMap/ClusterMapPage.test.tsx` `web/src/clusterMap/OpsStrip.test.tsx` | 시험 (실기 미확인) |

## 확인 메모

- **계보**: 계획 70(설계 `2026-11-24-cluster-view-design.md` §7.3·§8)이 층 다섯과 마이그레이션·추천 화살표, 업링크 띠를 만들었다. 계획 75(설계 `2026-11-26-operator-dashboard-design.md` §4.2)가 포트
  줄과 레일, 링크 장애를 넣고 홈의 맵에서 네트워크 층을 기본으로 켰다. 계획 133(설계 `2026-12-18-plan133-live-ops-map-design.md`)이 실시간 작업을, 계획 134(설계 `2026-12-18-plan134-map-network-design.md`)가
  레일의 색·포트의 줄무늬·선의 길과 32개 한도를 넣었다. 계획 번호 없이 들어온 것 — 준비 안 된 풀·강제 차단 확인 실패의 꼬리표를 층과 상관없이 다는 것(`docs/superpowers/plans/2026-12-04-infra-map-upgrade.md`).
- **문서와 코드의 차이**:
  - `docs/guide/web-ui.md` 클러스터 지도 화면의 레이어 표 — HA 층은 HA VM 타일의 방패와 "펜스 확인 실패" 꼬리표를 보인다 — 방패는 없고 타일 테두리의 색과 굵기가 바뀐다. 꼬리표는 층과 상관없이 붙는다. 앵커 —
    `web/src/clusterMap/MapScene.tsx::Piece`, `web/src/clusterMap/layout.ts::nodeTags`.
  - 같은 절 "포트 줄과 네트워크 레일" — 포트 줄은 업링크와 underlay 물리 포트다 — 주소만 가진 포트(`service`)도 든다. 앵커 — `web/src/clusterMap/network.ts::isRowPort`.
  - 같은 절 "주소로 가리키기" — 레일 선의 회색 점선은 "모름"이다 — 모름은 레일 색의 잔 점선이고 저하도 레일 색의 점선이다. 범례의 "모름(오프라인 노드)" 견본만 회색이다. 앵커 —
    `web/src/clusterMap/netUi.tsx::NetShape`, `web/src/clusterMap/Legend.tsx::Legend`.
  - 같은 절의 실시간 작업 — 볼 수 없는 VM은 이름 없이 수로만 보인다 — HA 검사 실행만 수를 적고, HA 복구와 최적 배치 실행은 그런 VM을 아예 뺀다. 앵커 — `web/src/clusterMap/ops.ts::liveOps`.
  - 설계 `2026-12-18-plan134-map-network-design.md` "고른 꼴" — 레일의 색은 돌려 쓰지 않는다 — 레일이 9개부터는 색 8개를 되풀이한다(같은 문서의 "한계"는 이렇게 적는다). 앵커 —
    `web/src/clusterMap/layout.ts::layoutCluster`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 스토리지 층은…: "받침의 색", "목록에 없는 풀", 받침에 공유 풀의 조각이 없는 것.
  - HA 층은…: "강제 차단을 알 수 없는 노드", "HA VM의 테두리".
  - 추천 층은…: "켜 둔 층이 막혔다가 풀린다", 15초.
  - 물리 관계는…: "루트를 읽을 수 없다", 15초.
  - 포트를 그릴 수 없으면…: "띠의 상태를 합친다"(시험은 묶인 이더넷 하나가 살아 있을 때 띠가 있는 것만 본다), "셀 것이 없다", "맵을 줄여 본다"의 띠(시험은 그린 원소의 수만 견준다).
  - 포트의 상태는…: 빗금·×·장애 표시의 모양(시험은 상태의 값과 원소의 수만 본다).
  - 링크 장애가…: 꼬리표의 색, "이중화만 잃었다"의 색.
  - 판에는…: "네트워크가 많은 레일", "레일 +4"의 글(시험은 수만 본다).
  - 선은…: "선의 상태"의 모양(시험은 상태의 값만 본다).
  - 포트와 레일의 카드는…: "레일을 연다".
  - 실행 중인…: "옮기는 VM이 많다", 목록 보기와 홈에서도 띠가 있는 것.
  - HA 복구 실행은…: "받은 노드에서 또 옮겼다".
  - HA 검사 실행은…: 줄의 글("1분째", "관찰만")과 "대응이 실패했다"(시험은 셈의 칸만 본다).
  - 실시간 작업은…: "HA 복구와 최적 배치".
  - 최적 배치 실행은…: "새로 고친다", 줄의 글.
  - 끝난 실행은…: "끝남"의 글, "실패가 이어진다".
  - 받을 노드를…: "끝난 옮기기의 색", "검사가 실패 중인 노드"에서 두 실행이 겹칠 때.
  - 노드가 있는…: "VM을 누른다"의 서랍(시험은 띠가 누른 것을 알리는 데까지 본다).
- **다루지 않는 것**:
  - 노드·VM의 배치와 묶기, 부하 층의 색, 확대 단계, 층의 선택을 기억하는 것, 층과 상관없이 붙는 꼬리표(풀 준비 안 됨·강제 차단 확인 실패·하드웨어), 범례의 틀, 움직임 줄이기, 옮겨 오는 VM의 유령 타일 — `infra-map`
  - `?focus=port:`·`?focus=rail:`, 포트·레일로 가는 키보드, 서랍과 카드의 틀, 목록 보기, 화면 읽기 이름 — `infra-map-controls`
  - 추천과 모드의 셈, 적용 요청의 검사와 거절 — `optimal-placement`, `GET /placement`의 노드 부하와 읽는 권한 — `placement-scoring`
  - 포트의 역할·상태, 영향, 네트워크의 노드별 상태, 옛 판의 409, 사라진 포트의 "잊기" — `physical-network`
  - 풀의 공유 여부와 준비 상태 — `storage-pools`, 강제 차단의 방식과 HA VM의 복구 — `ha-recovery`, 검사의 판정과 대응 — `ha-checks`
  - 마이그레이션의 단계, 맵에서 끌어 옮기기 — `live-migration`, 대기 노드의 모양 — `node-standby`, SDN 게이트웨이 노드의 설정 — `sdn-gateway-nodes`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 최적 배치 실행의 줄을 눌러도 아무 일이 없다. 지금 동작 — 줄은 누를 수 있는 단추인데 처리기는 실행에 노드가 있을 때만 움직이고 배치 실행의 `node`는 늘 `null`이다. 의심하는 까닭 — 속성의 주석은 배치면 첫 옮기기로
    간다고 하고, 안내서는 줄을 누르면 그 노드로 맞춘다고 한다. 앵커 — `web/src/clusterMap/InfraMap.tsx::InfraMapBody`, `web/src/clusterMap/OpsStrip.tsx::OpsStripProps`.
  - 결함 의심: HA 검사의 대응이 여러 번에 나뉘면 앞서 옮긴 VM이 실행에서 빠져 "n/m 완료"의 m이 줄거나 바뀐다. 지금 동작 — 셈은 노드와 검사마다 가장 새 기록 Task의 `vms`만 단계로 삼는데, 리더는 VM을 옮기기 시작한 틱마다 그 틱의 VM만
    적은 기록을 하나씩 더 남긴다. 의심하는 까닭 — 설계는 대응한 VM마다 단계를 보인다고 한다. 앵커 — `web/src/clusterMap/ops.ts::liveOps`, `crates/orbivisor-api/src/ha_health.rs::record_check`.
  - 결함 의심: 홈의 맵에서 실시간 작업의 화살표나 띠의 VM을 눌러도 VM이 골라지지 않는다. 지금 동작 — 고르기로 바꾸는 함수가 마이그레이션과 추천의 열쇠만 VM으로 바꾸고 `op:`로 시작하는 열쇠는 없음으로 바꾼다. 의심하는 까닭 — 같은 자리의 다른
    두 화살표는 그 VM을 고른다. 앵커 — `web/src/clusterMap/selection.ts::selectionOf`.
  - 결함 의심: 판 하나만 볼 때 띠가 다른 판의 노드를 이름 대신 id로 적는다. 지금 동작 — 실행은 모든 노드로 셈하고 이름은 거른 모형에서 찾는다. 의심하는 까닭 — 화면이 그 이름을 이미 안다. 앵커 —
    `web/src/clusterMap/InfraMap.tsx::InfraMapBody`.
  - 의문: 오프라인 노드에도 "링크 ✕ n"이 붙는다. 포트는 낡은 상태라 모름으로 그리면서 꼬리표는 마지막으로 본 영향을 지금 장애처럼 센다. 홈의 장애 배지는 오프라인 노드의 것을 뺀다(`home-nodes`). 앵커 —
    `web/src/clusterMap/network.ts::nodeNet`.
  - 의문: 준비되지 않은 공유 풀은 스토리지 층의 이름 없는 눈금뿐이다. 꼬리표, 노드 카드, 범례, 화면 읽기 이름은 로컬 풀만 다뤄 어느 풀인지 맵에서 알 수 없다. 앵커 — `web/src/clusterMap/model.ts::nodePools`,
    `web/src/clusterMap/Legend.tsx::Legend`.
  - 의문: 물리 관계를 처음부터 읽지 못하거나 403·409이거나 권한이 없으면 맵이 까닭을 적지 않고 업링크 띠만 보인다. `physical-network`는 읽지 못하면 모른다고 적는다고 정한다. 앵커 —
    `web/src/clusterMap/InfraMap.tsx::InfraMapBody`.
  - 의문: 오프라인 노드의 본딩 테두리는 그리지 않는다. 테두리를 정상·저하·끊김에만 만들고 모름에는 만들지 않는다. 앵커 — `web/src/clusterMap/netPaths.ts::netPaths`.
  - 의문: HA 검사 실행은 기록 뒤에 이름을 바꾸거나 지운 VM도 "볼 수 없는 VM"으로 센다. 모든 VM을 볼 수 있는 관리자에게도 그렇다. 앵커 — `web/src/clusterMap/ops.ts::liveOps`.
  - 의문: `web/src/physical/api.ts`의 주석은 403·409면 다시 묻지 않는다고 하는데, 막는 것은 곧바로 하는 재시도뿐이고 15초 주기는 그대로 걸려 있다. 시험은 50 ms 동안만 본다. 라이브러리가 오류 뒤에도 주기를 이어 가는지는 확인하지 못했다.
    앵커 — `web/src/physical/api.ts::usePhysicalTopology`.
