# 인프라 맵의 층(스토리지·네트워크·HA·추천)과 실시간 작업

> 기준 main `0f8586d5` (2026-12-28) · 도메인 web · 계보 계획 70, 75, 133, 134 · 안내서 `docs/guide/web-ui.md#클러스터-지도-화면`

## Purpose

인프라 맵은 노드와 VM을 그린 바탕 위에 층(화면 글은 "레이어")을 얹어 스토리지 풀, 물리 네트워크, HA, 최적 배치 추천을 보이고, 층과 상관없이 옮기는 VM의 화살표와 "진행 중 작업"
띠를 보인다. 장애가 난 포트가 어느 네트워크를 끊는지, HA 복구가 어디까지 갔는지를 한 화면에서 보려는 운영자가 쓴다. 이 스펙은 층이 무엇을 그리고 언제 막히며 누구에게 보이는지만 정한다.
그리는 값은 그 값을 가진 스펙(`storage-pools`, `physical-network`, `ha-recovery`, `ha-checks`, `optimal-placement`)이 정한다.

## Requirements

### Requirement: 층 다섯을 따로 켜고 끈다

웹 인프라 맵은 부하·스토리지·네트워크·HA·추천 층을 따로 선택하게 하고, 저장한 설정도 포트·레일 초점 요청도 없으면 큰 맵에서는 부하만, 홈에서는 부하와 네트워크를 켜야 한다(SHALL).

#### Scenario: 큰 맵을 처음 연다

- **GIVEN** 저장한 층 설정과 `focus`가 없다
- **WHEN** 홈과 따로 큰 맵을 연다
- **THEN** 부하만 켜지고 레일이 없으며 맵이 `GET /topology/physical`을 부르지 않는다

#### Scenario: 홈의 맵을 처음 연다

- **GIVEN** 층을 고른 적이 없다
- **WHEN** 루트 `cluster.read`가 있는 사용자가 홈의 맵을 연다
- **THEN** 물리 관계를 읽어 "vmbr0 · lan, v100 (VLAN 100)" 같은 레일을 그린다

#### Scenario: 포트로 바로 들어온다

- **WHEN** 층 설정 없이 `?focus=port:n1/eno1`로 맵을 연다
- **THEN** 네트워크 층도 켜지고 그 선택은 저장되지 않는다

### Requirement: 스토리지 층은 로컬 풀을 받침으로 공유 풀을 띠로 그린다

웹 인프라 맵은 스토리지 층을 켜면 일반 노드 앞에 로컬 풀별로 조각을 나눈 받침을 그리고, 공유 풀이 있으면 “배치 안 됨”을 뺀 판마다 공유 풀 이름을 띠에 적어야 한다(SHALL).

#### Scenario: 준비되지 않은 로컬 풀

- **WHEN** 노드의 로컬 풀 `local`이 준비되지 않았다
- **THEN** 받침에서 그 풀의 조각에 빨간 빗금이 더해지고, 층을 끄면 받침과 빗금이 없다

#### Scenario: 받침의 색

- **GIVEN** 스토리지 층을 켰다
- **WHEN** 사용률 40%와 92%인 로컬 풀이 모두 준비됐다
- **THEN** 두 조각 모두 위험색이다
- **AND** 92%인 풀만 미준비로 바뀌면 두 조각의 바탕은 모두 `cool`이고 그 풀에만 빨간 빗금이 생긴다

#### Scenario: 공유 풀

- **WHEN** 공유 풀 `nfs`가 있다
- **THEN** 판 앞 가장자리의 띠에 "공유: nfs"가 있고 받침에는 `nfs`의 조각이 없다

#### Scenario: 준비되지 않은 공유 풀

- **WHEN** 공유 풀 `nfs`가 한 노드에서만 준비되지 않았다
- **THEN** 그 노드 블록 옆에 노란 눈금이 선다

#### Scenario: 목록에 없는 풀

- **WHEN** 노드의 상태에 남은 풀 이름이 이미 받은 풀 목록에 없다
- **THEN** 그 풀은 받침에도 눈금에도 들지 않는다

#### Scenario: 풀 목록이 도착하기 전의 사용률

- **GIVEN** 스토리지 층을 켰고 노드의 풀 상태만 받았다
- **WHEN** `total_bytes`가 200이고 `available_bytes`가 21인 준비된 풀 하나를 그린다
- **THEN** 일단 로컬로 보고 사용률 89.5%를 90%로 반올림해 위험색을 쓴다
- **AND** 가용량을 생략하면 100%다. 준비된 풀 중 반올림한 최댓값이 70~89%면 경고색, 70% 미만이거나 크기를 모두 모르면 `cool`이다

### Requirement: HA 층은 강제 차단이 없는 노드와 HA VM을 드러낸다

웹 인프라 맵은 HA 층을 켜면 강제 차단 장치가 없다고 확인한 노드에 점선을 두르고 HA VM 타일의 드러난 윗면 테두리를 강조해야 한다(SHALL).

#### Scenario: 강제 차단이 없는 노드

- **WHEN** 노드가 `status.version`은 알리고 `status.ha`는 알리지 않는다
- **THEN** 노드 블록 둘레에 회색 점선이 있다

#### Scenario: 강제 차단을 알 수 없는 노드

- **WHEN** 노드가 `status.ha`도 `status.version`도 알리지 않거나 위트니스다
- **THEN** 둘레 점선을 그리지 않는다

#### Scenario: HA VM의 테두리

- **GIVEN** `spec.ha`가 `true`인 VM과 `state`가 `ignored`가 아닌 설정 객체인 VM이 있다
- **WHEN** HA 층을 켠다
- **THEN** 드러난 두 타일의 윗면 테두리가 굵기 1.2의 밝은 선에서 굵기 2의 강조색 선으로 바뀐다
- **AND** `ignored`인 VM과 위 타일에 가려진 윗면에는 HA 테두리가 없다

### Requirement: 추천 층은 배치 요약이 없거나 최적 배치가 꺼졌으면 막힌다

웹 인프라 맵은 `GET /placement` 응답이 없거나 읽기가 실패하거나 모드가 `off`이면 추천 층의 체크 상자를 비활성화하고 이유를 알리며 추천을 숨겨야 한다(SHALL).

#### Scenario: 리더에서 읽지 못한다

- **WHEN** `GET /placement`가 503 `placement_unavailable`이다
- **THEN** 추천 체크 상자가 막히고 "(배치 요약을 읽지 못함)"이 붙는다

#### Scenario: 최적 배치가 꺼져 있다

- **WHEN** `GET /placement`의 `settings.mode`가 `off`다
- **THEN** 추천 체크 상자가 막히고 "(최적 배치 꺼짐)"이 붙는다

#### Scenario: 켜 둔 층이 막혔다가 풀린다

- **GIVEN** 추천 층을 켜 둔 뒤 배치 요약 조회에 실패해 체크가 풀려 보인다
- **WHEN** 전경에서 15초마다 다시 읽는 `GET /placement`가 200이고 `settings.mode`는 `off`다
- **THEN** 계속 막혀 있다
- **AND** 이어서 `recommend`로 돌아오거나 모드가 생략돼 기본값 `recommend`를 쓰면 다시 고르지 않아도 켜진다

#### Scenario: 막힌 까닭을 확인한다

- **WHEN** 최적 배치가 `off`여서 추천을 고를 수 없다
- **THEN** 한 줄 도구 띠에서는 이유를 툴팁과 화면 읽기 설명으로 제공하고 접힌 설정을 열면 글로 보인다

### Requirement: 추천 선은 아직 시작하지 않은 추천을 VM마다 하나만 그린다

웹 인프라 맵은 추천 층을 켜면 `task`가 없고 양쪽 노드를 아는 추천 중 마이그레이션·실시간 작업 선이 없는 VM마다 첫 추천만 골라 현재 그림의 서로 다른 두 노드 사이에 방향을 적은 회색 점선으로 나타내야 한다(SHALL).

#### Scenario: 추천 하나

- **WHEN** VM `job`을 `n2`에서 `n1`로 옮기라는 추천이 있다
- **THEN** 움직이지 않는 `4 5` 점선에 화살촉 없이 “추천: job n2 → n1”이 붙는다

#### Scenario: 그리지 않는 추천

- **WHEN** 추천에 `task`가 있거나, 대상이 화면이 모르는 노드이거나, 그 VM의 마이그레이션이나 실시간 작업 화살표가 있다
- **THEN** 그 추천의 화살표가 없다

#### Scenario: 추천 층이 꺼져 있다

- **WHEN** 추천 층을 끈 채 목록 보기를 연다
- **THEN** 진행 중 마이그레이션은 있고 "추천:"으로 시작하는 단추는 없다

#### Scenario: 후보가 여럿이다

- **GIVEN** 두 추천 모두 미적용이고 두 노드를 안다
- **WHEN** 같은 VM 이름에 추천 id `r10`과 `r2`가 있다
- **THEN** VM 이름과 추천 id를 차례로 자연순으로 비교해 `r2`를 고른다
- **AND** 고른 추천의 출발과 도착이 모두 `n1`이면 선이 없다

### Requirement: 진행 중인 마이그레이션은 층과 상관없이 화살표로 그린다

웹 인프라 맵은 현재 그림에 출발과 도착이 모두 있는 비템플릿 VM의 `status.migration`이 다른 노드를 가리키면 층과 상관없이 VM 이름과 대상, 확인 가능한 진행 단계를 붙여 화살표를 그려야 한다(SHALL).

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

#### Scenario: 복사율의 소수와 초과분

- **WHEN** `copying-disks` 단계에서 전체 3바이트 중 2바이트를 복사했다
- **THEN** 정수로 내린 66%를 적고, 복사량이 4바이트로 보고되면 100%까지만 적는다

### Requirement: 네트워크 층과 루트 읽기 권한이 맵의 물리 관계 조회를 결정한다

웹 인프라 맵은 네트워크 층을 켜고 루트 `cluster.read`가 있는 경우에만 이 맵의 `GET /topology/physical` 조회를 활성화하고 전경에서 15초 주기로 갱신해야 한다(SHALL).

#### Scenario: 네트워크 층을 켜지 않았다

- **WHEN** 관리자가 부하 층만 켠 큰 맵을 연다
- **THEN** 맵 자체는 `GET /topology/physical`을 요청하지 않는다. 홈의 노드 개요는 같은 캐시를 별도로 조회할 수 있다

#### Scenario: 네트워크 층을 켰다

- **WHEN** 포트·레일과 장애가 있는 클러스터에서 관리자가 부하와 네트워크 층을 켠 맵을 연다
- **THEN** 물리 관계를 읽어 포트 줄, 레일, 링크 장애 꼬리표를 그린다

#### Scenario: 루트를 읽을 수 없다

- **GIVEN** 물리 관계 캐시가 비었고 일반 노드 `n1`에 사용 중인 업링크와 게이트웨이 설정이 있다
- **WHEN** 루트 `cluster.read`가 없는 사용자가 네트워크 층을 켠다
- **THEN** 맵은 조회하지 않으며 사용 중인 업링크의 띠와 “GW”를 함께 그린다

#### Scenario: 권한과 캐시를 따로 판정한다

- **GIVEN** 캐시에 `eno1`을 포함한 응답이 있고 403·409 오류가 없으며 요약 단계가 아니다
- **WHEN** 맵의 물리 관계 조회가 비활성이고 네트워크 층은 켜져 있다
- **THEN** 받아 둔 물리 관계의 포트 줄을 쓴다

### Requirement: 포트를 그릴 수 없으면 노드마다 업링크 띠 하나로 보인다

웹 인프라 맵은 네트워크 층에서 요약 단계이거나 표시할 포트가 없는 일반 노드에 사용 중인 업링크가 있으면 상태를 합친 띠 하나를 그려야 한다(SHALL).

#### Scenario: 물리 관계가 거절된다

- **WHEN** `GET /topology/physical`이 403이거나 409 `cluster_upgrading`이다
- **THEN** 레일과 포트 줄이 없고, 범례에는 "업링크 정상"·"업링크 일부 끊김"·"업링크 없음"만 있고 레일 줄이 없다

#### Scenario: 맵을 줄여 본다

- **GIVEN** 물리 관계를 읽어 포트 줄을 그렸다
- **WHEN** 맵이 요약 단계가 된다
- **THEN** 포트 줄이 접히고 업링크 띠가 보이며 레일 띠는 남는다

#### Scenario: 띠의 상태를 합친다

- **GIVEN** 본딩과, 본딩 구성원이 아니면서 다른 장치에 묶였거나 주소가 있는 이더넷이 대상이다
- **WHEN** `state`가 `up`이고 `carrier`가 `false`가 아니며 본딩 상태가 `down`이 아닌 업링크를 살아 있는 것으로 센다
- **THEN** 모두 살아 있고 저하된 본딩이 없으면 정상, 일부만 살아 있거나 살아 있는 본딩이 `degraded`면 일부 끊김이다
- **AND** 유일한 본딩이 `degraded`여도 `carrier=false`라서 살아 있는 것이 0개면 “업링크 없음” 색이다

#### Scenario: 띠를 생략한다

- **WHEN** 위트니스이거나 일반 노드가 인터페이스를 알리지 않거나 사용하는 업링크가 0개다
- **THEN** 띠를 그리지 않는다

#### Scenario: 물리 관계에 포트가 없다

- **GIVEN** `n1`이 사용 중인 업링크 1개를 알렸다
- **WHEN** 물리 관계는 받았지만 일반 노드 `n1`의 포트 줄 대상이 0개다
- **THEN** `n1`에는 업링크 띠를 그린다

### Requirement: 물리 관계를 다시 읽지 못하면 마지막 답이라고 알린다

웹 인프라 맵은 물리 관계를 다시 읽다가 403·409 이외의 오류로 재시도까지 실패하면 받아 둔 응답이 있는 경우에만 그 응답을 쓰며 마지막 답이라는 안내를 표시해야 한다(SHALL).

#### Scenario: 다시 읽기가 500이다

- **GIVEN** 네트워크 층에 포트 줄과 레일이 그려져 있다
- **WHEN** 다음 `GET /topology/physical`이 500이고 한 번 재시도한 결과도 500이다
- **THEN** 그림은 그대로이고 “링크를 다시 읽지 못해 마지막 답을 보입니다.”가 보인다
- **AND** 재시도에서 성공하거나 처음부터 받아 둔 답이 없으면 이 안내는 없다

#### Scenario: 옛 판 노드가 섞였다

- **WHEN** 네트워크 층을 켰고 일반 노드 중 `legacy`가 `true`인 노드가 있다
- **THEN** 맵 위에 “이전 버전 — 일부 정보 없음”이 보인다

#### Scenario: 권한이나 판 차이로 거절된다

- **GIVEN** 맵이 물리 관계를 구독하고 있다
- **WHEN** `GET /topology/physical`이 403 또는 409다
- **THEN** 같은 조회에서 재시도하지 않으며 이전 응답과 마지막 답 안내를 숨긴다
- **AND** 사용자가 전경에서 맵을 열어 두고 조회가 계속 활성화된 경우 15초 주기 조회는 유지된다

### Requirement: 네트워크 층은 SDN 게이트웨이 노드에 꼬리표를 단다

웹 인프라 맵은 네트워크 층을 켜면 `spec.sdn.gateway`가 정해졌거나 `status.sdn.gateway`가 `true`인 노드에 "GW" 꼬리표를 달아야 한다(SHALL).

#### Scenario: 게이트웨이 노드

- **WHEN** 노드의 `spec.sdn.gateway`가 1이다
- **THEN** 네트워크 층을 켜면 "GW"가 붙고 끄면 없다

### Requirement: 포트 줄은 쓰는 물리 포트를 본딩끼리 모아 8개까지 그린다

웹 인프라 맵은 요약 이외의 네트워크 층에서 일반 노드가 보고한 `ethernet`·`other` 중 역할이 `uplink`·`underlay`·`service`인 포트를 보고 순서대로 놓되 `master`가 같은 본딩 장치를 가리키는 포트끼리 모아 8개까지 그려야 한다(SHALL).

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

#### Scenario: 역할과 장치 종류를 함께 본다

- **WHEN** `service`인 두 장치 `ens1`과 `v100`의 종류가 각각 `other`와 `vlan`이다
- **THEN** `ens1`만 포트 줄에 든다

### Requirement: 포트의 상태는 색과 모양으로 함께 보인다

웹 인프라 맵은 포트의 옆면과 레일을 싣지 않은 윗면에 `health` 상태색을 쓰고 저하에는 빗금, 끊김에는 ×를 더하며 오프라인에서는 포트의 상태를 모름으로 표시해야 한다(SHALL).

#### Scenario: 본딩의 포트 하나가 끊긴다

- **GIVEN** `bond0`의 `health`가 `degraded`이고 `impact`에 `eno1`이 있다
- **WHEN** `n1`의 `bond0`에서 `eno1`은 끊기고 `eno2`는 살아 있다
- **THEN** `eno1`은 끊김, `eno2`는 연결됨이고 `bond0`에는 저하를 나타내는 점선 테두리가 있다
- **AND** `eno1`의 윗면에 ×가 있고 그 위에 장애 세모가 선다

#### Scenario: 노드가 오프라인이다

- **GIVEN** `eno1`이 `vmbr0` 레일을 싣는다
- **WHEN** `online=false`이고 마지막으로 본 `eno1`의 상태가 `up`이다
- **THEN** 포트의 상태색은 모름의 회색이다. 레일을 실은 윗면에는 계속 레일 색 줄무늬를 그린다

#### Scenario: 본딩 자체에 영향이 있다

- **WHEN** 온라인 노드의 `impact`가 구성 포트가 아닌 `bond0`을 가리킨다
- **THEN** `bond0` 묶음 위에만 장애 세모를 그린다

### Requirement: 링크 장애가 있는 노드에는 그 수를 꼬리표로 단다

웹 인프라 맵은 네트워크 층에서 일반 노드의 `impact`와 `unreachable`의 개수 합이 0보다 크면 "링크 ✕ n"을 달고, `unreachable`이 있거나 `severity`가 `down`인 것이 하나라도 있으면 위험색으로 해야 한다(SHALL).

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

### Requirement: 레일을 싣는 포트는 노드마다 연결된 장치를 따라 찾는다

웹 인프라 맵은 노드별로 레일의 시작 장치에서 브리지 구성원·VLAN 부모·본딩 구성원을 따라가 포트 줄과 일치하는 물리 포트에 그 레일을 표시해야 한다(SHALL).

#### Scenario: 브리지 아래에 VLAN과 본딩이 있다

- **WHEN** `vmbr100` 브리지의 구성원이 `bond0.100`이고 그 부모가 `bond0`이다
- **THEN** `bond0`의 `members` 또는 각 포트의 `master`로 연결된 `eno1`과 `eno2`가 포트 줄에 있으면 둘 다 레일 색을 띤다

#### Scenario: 노드에 따라 출발 장치가 다르다

- **WHEN** `sdn-provider` 레일 `ext`에 대응하는 physnet의 브리지가 `br-ex`이고 노드의 underlay 포트는 `eno3`이다
- **THEN** `ext`는 `br-ex`부터 찾고, `vxlan`·`sdn-overlay`의 `underlay` 레일은 `eno3`부터 찾는다. 그 밖의 레일은 `carrier` 이름부터 찾는다

#### Scenario: 연결 장치를 찾지 못한다

- **WHEN** 시작 장치를 깊이 0으로 셀 때 한 갈래의 장치가 없거나 깊이 7에 이른다
- **THEN** 해당 갈래의 포트는 레일 색을 띠지 않는다. 다른 갈래에서 깊이 6에 찾은 포트는 표시한다

### Requirement: 판에는 그 판의 노드가 쓰는 레일만 8개까지 깐다

웹 인프라 맵은 네트워크 층에서 판마다 일반 노드 하나 이상이 쓰는 레일만 `carrier`의 자연순으로 최대 8개 놓고 실린 네트워크 이름과 함께 표시해야 한다(SHALL).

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

#### Scenario: 전체 레일 순서와 범례

- **GIVEN** 네트워크 층을 켰다
- **WHEN** 레일 `br1`부터 `br9`까지 있고 `br2`에 `net10`과 `net2`가 실렸다
- **THEN** 한 판에는 최대 8개만 그려도 펼친 범례에는 9개 모두의 이름과 색이 있다
- **AND** `br1`과 `br9`는 같은 첫 번째 색이고 `br2`의 네트워크는 `net2, net10` 순이다

### Requirement: 선은 노드의 포트에서 레일까지 블록에 가리지 않게 잇는다

웹 인프라 맵은 판에 표시한 레일별로 그 레일을 쓰는 일반 노드마다 연결 경로 하나를 정하고, 선을 표시할 때 노드 블록과 타일에 가리지 않도록 그려야 한다(SHALL).

#### Scenario: 앞줄과 뒷줄

- **WHEN** 한 판에 노드가 두 줄 이상 있다
- **THEN** 앞줄의 선은 포트에서 레일로 곧장 가고, 뒷줄의 선은 줄 앞의 길과 판 오른쪽의 줄기를 지나 레일의 오른쪽 끝으로 간다

#### Scenario: 노드와 레일이 많다

- **GIVEN** 일반 노드를 한 판에 그린다
- **WHEN** 노드 64대가 각각 같은 레일 8개를 쓴다
- **THEN** 연결 경로는 512개이지만 아무것도 강조하지 않았을 때 그리는 선은 0개다
- **AND** 레일 하나를 선택하면 그 레일의 선 64개가 블록이나 타일에 가리지 않고 나타난다

#### Scenario: 줄에 그리지 못한 포트

- **WHEN** 레일을 실은 포트가 줄의 9번째라 그려지지 않았다
- **THEN** 선은 블록 앞 가운데에서 나간다

#### Scenario: 선의 상태

- **GIVEN** 요약 단계가 아니고 전체 선은 32개 이하다
- **WHEN** 노드의 레일 상태가 `degraded`, `down`, `unknown`이다
- **THEN** 포트 쪽 선분은 레일 색을 유지하고 각각 `4 3` 점선, 틈과 빨간 ×, `1 3` 점선으로 보인다
- **AND** 공유하는 길과 줄기는 실선이다. `absent`인 노드에는 선이 없다

#### Scenario: 끊긴 선의 표시 위치

- **WHEN** 포트 쪽 선분의 길이가 각각 20과 30이다
- **THEN** 길이 28 이하는 가운데이므로 처음 선분의 ×는 시작점에서 10에 있다. 28을 넘으면 끝에서 14 앞이므로 두 번째 ×는 시작점에서 16에 있다

#### Scenario: 본딩이 레일 둘을 싣는다

- **WHEN** 포트 줄의 `eno1`과 `eno2`가 같은 본딩에서 레일 2개를 싣는다
- **THEN** 각 포트 윗면을 두 색으로 반씩 나누고 두 선은 첫 포트 `eno1`의 해당 줄무늬 중앙에서 출발한다

#### Scenario: 같은 레일로 가는 선이 만난다

- **WHEN** 같은 뒷줄 노드 2대가 한 레일을 쓴다
- **THEN** 두 선은 줄 앞의 길과 판 오른쪽 줄기를 공유한다. 각 선분이 길에 닿는 2곳과 줄기가 레일에 닿는 1곳에 점을 찍는다

### Requirement: 선이 32개를 넘으면 밝힌 것의 선만 그린다

웹 인프라 맵은 요약 단계에서는 선을 숨기고 그 밖의 단계에서는 전체 경로가 32개 이하면 모두, 32개를 넘으면 강조한 레일·출발 포트·노드의 선만 그려야 한다(SHALL).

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

#### Scenario: 강조 대상이 겹친다

- **GIVEN** 마우스와 키보드를 함께 쓴다
- **WHEN** `n1`을 선택하고 키보드 초점을 `eno1`에 둔 뒤 `vmbr0` 레일을 가리킨다
- **THEN** 가리킨 레일과 같은 `carrier`를 쓰는 모든 판의 노드, 선, 포트를 강조한다
- **AND** 포인터를 치우면 `eno1`에서 출발하는 선, 초점도 사라지면 `n1`의 선이 강조된다. VM을 끄는 동안 네트워크 강조는 멈춘다

#### Scenario: 일괄 표시 한도

- **WHEN** 요약 단계 밖에서 강조 대상 없이 연결 경로가 32개에서 33개로 늘어난다
- **THEN** 그리는 선의 수가 32개에서 0개로 바뀐다

### Requirement: 포트와 레일의 카드는 실은 네트워크와 장애의 영향을 적는다

웹 인프라 맵은 포트 카드에 상태와 확인된 속도·레일·본딩·스위치 이웃 및 장애가 영향을 주는 브리지 이름과 네트워크·VM 수를, 레일 카드에 실린 네트워크와 그 판의 사용 노드별 상태를 표시해야 한다(SHALL).

#### Scenario: 본딩의 끊긴 포트

- **GIVEN** `n1`의 `eno1`이 끊겨 `lan`과 `v100`, VM 3개가 이중화를 잃었고 LLDP 이웃은 `sw1`의 `Gi1/0/1`이다
- **WHEN** `eno1`을 연다
- **THEN** "네트워크 2개·VM 3개 이중화 잃음", "브리지: vmbr0", "lan, v100", 스위치 `sw1 · Gi1/0/1`이 있다

#### Scenario: LLDP 이웃이 없다

- **WHEN** 이웃을 모르는 `eno2`를 연다
- **THEN** "lldpd를 설치하면 스위치 포트가 보입니다."가 있다

#### Scenario: 레일을 연다

- **GIVEN** 저하된 `n1`에서는 선이 `eno1`에서 나가고 정상인 `n2`에서는 9번째 포트가 생략돼 블록 앞에서 나간다
- **WHEN** 두 노드가 쓰는 레일 `vmbr0`을 연다
- **THEN** “lan, v100 (VLAN 100)”과 “n1 eno1 · 저하”, “n2 · 연결됨”을 적는다

#### Scenario: 속도와 MTU가 다르다

- **WHEN** `eno1`은 10000 Mb/s, MTU 9000, 주소 `192.0.2.1/24`를 알리고 `eno2`는 속도를 0으로 알린다
- **THEN** `eno1`의 카드에는 10 Gb/s, MTU 9000과 주소가 있고 `eno2`에는 속도가 없다

#### Scenario: 사라진 포트와 본딩 상태

- **GIVEN** `eno1`은 `bond0`의 구성원이고 `impact`에는 본딩만 있다
- **WHEN** 옛 판 노드에서 `state=missing`인 `eno1`을 연다
- **THEN** “이전 버전 — 일부 정보 없음”과 “사라짐”, 본딩 이름·모드, `up`이 아닌 구성원의 이름과 상태를 보인다
- **AND** 포트 자체의 영향이 없으므로 `bond0`의 영향을 보인다

#### Scenario: LLDP 이름이 빠졌다

- **WHEN** LLDP 응답에 `chassis_name`이 없고 `chassis_id`가 `sw2`이며 `port_id`가 없다
- **THEN** “sw2 · ?”가 보인다. 장비 id도 없으면 “? · ?”가 보인다

### Requirement: 실행 중인 자동 작업이 있으면 맵 위에 띠를 보인다

웹 인프라 맵은 HA 복구·HA 검사·최적 배치 실행이 하나라도 있으면 층과 상관없이 “진행 중 작업” 띠에 실행별로 한 줄과 VM 단계 최대 6개를 적고, 없으면 띠를 숨겨야 한다(SHALL).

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

웹 인프라 맵은 장애 노드에서 대기하는 HA VM과 같은 출발 노드의 최근 `vm-ha-recover` 기록으로 확인한 VM을 출발 노드별로 묶어 각 VM을 한 번씩 단계별로 집계해야 한다(SHALL).

#### Scenario: VM마다 단계가 다르다

- **GIVEN** 장애로 꺼진 `n2`에 켜 둘 HA VM 하나가 남았고 넷은 최근 복구 기록의 대상 노드에 배치됐다. 다섯 모두 `spec.power=running`이다
- **WHEN** 옮긴 네 VM의 상태가 차례로 `stopped`, `starting`, `running`, `failed`다
- **THEN** 남은 VM부터 단계는 `waiting`, `assigned`, `starting`, `done`, `failed`이고 5개 가운데 1개가 완료다

#### Scenario: 복구 대기에서 제외되는 VM

- **WHEN** 장애로 꺼진 `n2`에 HA가 아닌 VM과 `spec.power=stopped`인 HA VM, HA 설정을 가진 템플릿이 있다
- **THEN** 셋 모두 `waiting`에 들지 않는다

#### Scenario: 뜻대로 꺼진 노드

- **GIVEN** `n2`에 켜 둘 HA VM이 남아 있고 옮긴 기록은 없다
- **WHEN** `n2`가 `standby`·`waking`이거나 `status.shutdown.action=freeze`다
- **THEN** 남은 VM은 `waiting`에 들지 않고 HA 복구 실행도 없다

#### Scenario: 받은 노드에서 또 옮겼다

- **WHEN** 대기 중인 VM이 아니며 기록 Task가 놓은 노드와 VM의 지금 `spec.node`가 다르다
- **THEN** 그 VM은 이 실행에서 빠진다

#### Scenario: 출발 노드가 복귀한다

- **GIVEN** `n2`에서 `n1`로 `web`을 옮긴 기록 2건이 모두 1분 전이다
- **WHEN** `n2`가 다시 온라인이 되고 `n1`에 배치된 `web`의 상태와 목표 전원이 모두 `stopped`다
- **THEN** `web`은 한 번만 `done`으로 센다. 목표 전원만 `running`이면 `assigned`다

### Requirement: HA 검사 실행은 노드와 검사마다 하나다

웹 인프라 맵은 실패 중인 검사와 최근 `ha-check`·`ha-check-observe` 기록, `status.ha.evict` 요청을 노드와 검사 이름별로 한 실행에 묶어 대응 상태와 확인된 VM 단계를 표시해야 한다(SHALL).

#### Scenario: 다른 노드에서 다시 켠다

- **GIVEN** `n1`의 검사 `nas`가 실패 중이고 `restart_elsewhere` 기록에 VM 셋이 있다
- **WHEN** 하나는 끄기 요청이 있고, 하나는 `n3`에서 돌고, 하나는 디스크를 25% 복사한 라이브 마이그레이션 중이다
- **THEN** 단계는 `stopping`, `done`, 25%의 `running`이다

#### Scenario: 아직 대응하지 않았다

- **WHEN** 검사 `link`가 60초째 실패하고 기록 Task와 끄기 요청이 없다
- **THEN** 옮기는 VM 없이 "HA 검사 실패 · n1 · link · 1분째"가 있다

#### Scenario: 관찰만 하는 검사

- **GIVEN** 같은 노드와 검사에 `evict` 요청이 없다
- **WHEN** 최근 기록 한 건이 `would=fence`인 `ha-check-observe`다
- **THEN** 옮기는 VM 없이 줄에 “관찰만”이 있다

#### Scenario: 대응이 실패했다

- **WHEN** 가장 새 기록 Task의 상태가 `failed`다
- **THEN** 줄에 "대응 실패"가 있다

#### Scenario: 옮기는 중과 끄기 요청이 겹친다

- **GIVEN** 끄기 요청의 출발 노드와 검사도 각각 `n1`과 `nas`다
- **WHEN** `n1`의 `nas` 검사 기록에 있는 `web`이 `n1`에서 라이브 마이그레이션 중이고 `evict`도 요청됐다
- **THEN** `web`은 `running`으로 한 번만 센다
- **AND** 라이브 이전이 없으면 같은 출발 노드의 끄기 요청은 `stopping`, 요청 없이 원래 노드에 있으면 `waiting`, 다른 노드에 있으면 배치 뒤 상태를 따른다

#### Scenario: 검사 기록이 없는 끄기 요청

- **GIVEN** `n1`의 `nas`에 대응 기록이 없다
- **WHEN** `db`에 `from=n1`, `check=nas`인 `evict`가 있다
- **THEN** `n1`의 `nas` 실행에 `restart_elsewhere`와 `stopping`이 보인다

#### Scenario: 관찰 기록과 끄기 요청이 겹친다

- **WHEN** 같은 노드의 같은 검사에 `ha-check-observe` 한 건과 `db`의 끄기 요청이 함께 있다
- **THEN** “관찰만”과 `db`의 “끄는 중”이 한 줄에 함께 표시된다

### Requirement: 실시간 작업은 볼 수 없는 VM의 이름을 적지 않는다

웹 인프라 맵은 HA 검사 기록의 이름이 사용자가 볼 수 있는 현재 VM 목록에 없으면 그 이름을 숨기고 개수만 알리며, HA 복구와 배치에서는 목록에 없는 VM을 집계에서 제외해야 한다(SHALL).

#### Scenario: 넷 가운데 하나를 볼 수 없다

- **WHEN** `ha-check` 기록의 `vms`에 VM 넷이 있고 하나는 사용자의 VM 목록에 없다
- **THEN** 줄에 "볼 수 없는 VM 1개"가 있고 그 이름은 띠, 화살표, 꼬리표 어디에도 없다

#### Scenario: HA 복구와 최적 배치

- **WHEN** HA 복구나 최적 배치가 옮긴 VM이 사용자의 VM 목록에 없다
- **THEN** 그 VM은 실행에서 빠지고 완료 수와 전체 수에도 들지 않는다

### Requirement: 최적 배치 실행은 같은 작업 띠에서 본 적용된 추천을 기억한다

웹 인프라 맵은 같은 작업 띠가 유지되는 동안 `GET /placement`에서 본 적용된 추천을 Task id로 기억하고 Task와 VM이 모두 목록에 있을 때만 최적 배치 실행에 VM 이름순으로 단계를 표시해야 한다(SHALL).

#### Scenario: Task마다 단계가 다르다

- **WHEN** 적용한 옮기기 넷의 Task가 `pending`, 디스크를 25% 복사한 `running`, `succeeded`, `failed`다
- **THEN** 단계는 차례로 `queued`, 25%의 `running`, `done`, `failed`이고 "최적 배치 실행 · 1/4 완료"다

#### Scenario: 다음 회차에 추천이 사라진다

- **GIVEN** `task=t1`인 추천을 받았고 해당 Task는 진행 중이며 VM도 목록에 있다
- **WHEN** 다음 `GET /placement`에 그 추천이 없다
- **THEN** 같은 띠에서는 계속 집계한다. Task 목록에서 해당 작업을 지우면 기억에서도 빠진다

#### Scenario: 같은 탭에서 지도를 다시 연다

- **GIVEN** 이전 회차에만 `task=t1`인 추천이 있었다
- **WHEN** 지도를 닫아 작업 띠가 사라진 뒤 같은 탭에서 다시 열거나 페이지를 새로 고친다
- **THEN** 기존 기억은 사라져 지금 응답에 없는 `t1`은 더 이상 집계하지 않는다

#### Scenario: Task 목록이 늦게 온다

- **GIVEN** `web`과 `db`가 현재 VM 목록에 있다
- **WHEN** 추천에 `task=t1`이 있지만 Task 목록이 아직 도착하지 않았다
- **THEN** 추천을 기억하되 아직 실행에 넣지 않는다
- **AND** 두 VM 모두의 추천과 실행 중인 Task를 확인하면 `db`, `web` 순으로 보인다

#### Scenario: 메모리 복사 중인 작업 칩

- **WHEN** 실행 중인 Task의 단계가 `migrating-memory`이고 디스크 복사량은 100%다
- **THEN** 작업 칩에는 “옮기는 중”으로 표시한다

### Requirement: HA 기록은 30분 미만, 비활성 실행은 5분 미만일 때 표시한다

웹 인프라 맵은 5초마다 표시 시간을 다시 계산해 30분 미만의 HA 기록으로 실행을 구성하고, 활성 실행과 기준 시각에서 5분 미만인 비활성 실행을 표시해야 한다(SHALL).

#### Scenario: 막 끝났다

- **WHEN** 유일한 VM이 `done`이고 HA 복구 기록 Task의 종료 시각이 1초 전이다
- **THEN** 실행이 보이고 줄 끝에 “끝남”이 있다

#### Scenario: 정확히 5분이 지났다

- **WHEN** 비활성 실행의 기준 시각에서 299999 ms가 지난 때와 300000 ms가 지난 때를 각각 계산한다
- **THEN** 앞의 실행만 띠와 맵에 남는다

#### Scenario: 실패가 이어진다

- **WHEN** HA 검사가 아직 `failing`이고 6분 전 기록의 VM 단계가 모두 `done`이다
- **THEN** 검사는 활성 실행으로 남는다. 검사 기준 시각은 실패 시작 `since`와 해당 기록 시각 중 늦은 쪽이다

#### Scenario: 정확히 30분이 된 기록

- **GIVEN** 옮긴 VM은 `starting`이고 그 밖의 단계나 기록은 없다
- **WHEN** 복구 기록이 1799999 ms 전일 때와 1800000 ms 전일 때를 비교한다
- **THEN** 앞의 경우만 `starting`으로 센다

#### Scenario: Task 시각을 선택한다

- **WHEN** `finished_at`이 없고 `started_at`은 1분 전, Task id의 UUIDv7 생성 시각은 6분 전이다
- **THEN** 1분 전을 쓴다. 종료 시각이 있으면 우선하며 두 시각이 모두 없으면 UUIDv7의 6분 전을 쓴다

#### Scenario: 실행 기준 시각이 다르다

- **GIVEN** 배치에 미완료 단계가 없고 HA 복구의 유일한 VM이 방금 `running`이 됐다
- **WHEN** 배치에서 종료된 두 Task가 각각 4분 전 성공, 2분 전 실패이고 HA 복구 기록은 6분 전이다
- **THEN** 배치는 마지막 종료 Task가 2분 전이어서 보인다. HA 복구는 기록 시각에서 이미 5분이 지나 보이지 않는다

### Requirement: 실시간 작업은 단계별 화살표와 복구·검사 꼬리표로 나타낸다

웹 인프라 맵은 라이브 마이그레이션 중이 아닌 실행 VM의 출발지와 목적지가 그림의 서로 다른 두 노드이면 단계별 색의 화살표로 잇고 복구 중이거나 검사가 실패 중인 노드에 꼬리표를 달아야 한다(SHALL).

#### Scenario: 켜지는 중인 VM

- **GIVEN** 꺼진 `n2`의 HA VM 둘 중 `web`은 `n1`에서 켜지는 중이고 `db`는 기다린다
- **WHEN** 동작 줄이기와 모든 층을 끈 맵을 본다
- **THEN** `n2`에서 `n1`로 흐르는 경고색 점선 화살표에 “web → n1 · 시작 중”이 붙고 `db`의 화살표는 없다
- **AND** `n2`에 위험색 “HA 복구 0/2” 꼬리표가 깜박인다

#### Scenario: 끝난 옮기기의 색

- **WHEN** 표시 중인 단계가 `done`이거나 `failed`다
- **THEN** 선은 흐르지 않는 실선이고 각각 성공색과 위험색이다. 두 화살촉은 공통으로 `--info` 색이다

#### Scenario: 이미 화살표가 있는 VM

- **WHEN** 실행의 VM이 라이브 마이그레이션 중이다
- **THEN** 마이그레이션 화살표만 있고, 실행의 화살표가 있는 VM의 추천 화살표는 그리지 않는다

#### Scenario: 검사가 실패 중인 노드

- **WHEN** 동작 줄이기가 꺼져 있고 `n1`의 검사가 `failing`이다
- **THEN** 경고색 “검사 실패”가 깜박인다. 같은 노드에서 복구도 진행 중이면 “HA 복구 n/m”만 붙는다

#### Scenario: 끄기 요청만 남았다

- **WHEN** `n1`에 `evict`가 있지만 현재 실패 중인 검사나 진행 중인 복구가 없다
- **THEN** 실행은 활성 상태지만 `n1`에 작업 꼬리표가 없다

#### Scenario: 동작을 줄인다

- **WHEN** `starting` 화살표와 “HA 복구 0/2”가 보이는 상태에서 동작 줄이기를 켠다
- **THEN** 점선의 흐름과 꼬리표의 깜박임이 멈춘다

### Requirement: 노드가 있는 실행의 줄을 누르면 그 노드를 연다

웹 인프라 맵은 HA 복구·검사 실행의 줄을 누르면 그림에 있는 노드의 기준점이 현재 보기 밖일 때만 그 점을 가운데로 옮기고, 큰 맵에서는 원래 노드 목록에서 해당 노드 서랍을 열어야 한다(SHALL).

#### Scenario: HA 복구의 줄

- **WHEN** 큰 맵에서 "HA 복구 · n3 · 0/1 완료"를 누른다
- **THEN** `n3`의 서랍이 열린다

#### Scenario: VM을 누른다

- **GIVEN** 현재 그림에 `web`의 실행 화살표가 하나 있다
- **WHEN** 큰 맵의 띠에서 “web → n1 · 시작 중”을 누른다
- **THEN** `web`의 화살표 서랍이 열린다
- **AND** 단계가 “기다림”인 `db`에 표시할 선이 없으면 `db`를 눌렀을 때 VM 서랍이 열린다

#### Scenario: 판 필터와 보기 이동

- **GIVEN** 원래 노드 목록에 `n1`과 `n2`가 있다
- **WHEN** 큰 맵에서 이미 보이는 `n1`의 실행 줄이나 판 필터로 그림에서 빠진 `n2`의 실행 줄을 누른다
- **THEN** 두 경우 모두 보기를 옮기지 않고 해당 노드 서랍을 연다
- **AND** `n1`이 그림에는 있으나 기준점이 보기 밖일 때는 그 점을 가운데로 옮긴다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 층 다섯을 따로 켜고 끈다 | `web/src/clusterMap/paths.ts::MAP_LAYERS` `web/src/clusterMap/InfraMap.tsx::parseLayers` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 스토리지 층은 로컬 풀을 받침으로 공유 풀을 띠로 그린다 | `web/src/clusterMap/model.ts::nodePools` `web/src/clusterMap/model.ts::poolTone` `web/src/clusterMap/paths.ts::nodeMarks` `web/src/clusterMap/MapScene.tsx::NodeShape` `web/src/clusterMap/MapScene.tsx::Slab` `web/src/clusterMap/colors.ts::POOL_COLOR` | `web/src/clusterMap/paths.test.ts` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| HA 층은 강제 차단이 없는 노드와 HA VM을 드러낸다 | `web/src/clusterMap/model.ts::toModel` `web/src/clusterMap/model.ts::isHa` `web/src/clusterMap/paths.ts::nodeMarks` `web/src/clusterMap/MapScene.tsx::Piece` `web/src/clusterMap/paths.ts::tilePieces` `web/src/clusterMap/paths.ts::coveredTop` | `web/src/clusterMap/paths.test.ts` `web/src/clusterMap/model.test.ts` | 시험 |
| 추천 층은 배치 요약이 없거나 최적 배치가 꺼졌으면 막힌다 | `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/clusterMap/data.ts::useClusterMapData` `web/src/clusterMap/model.ts::toModel` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 추천 선은 아직 시작하지 않은 추천을 VM마다 하나만 그린다 | `web/src/clusterMap/model.ts::toModel` `web/src/clusterMap/labels.ts::linkText` `web/src/clusterMap/MapScene.tsx::Link` `web/src/clusterMap/ops.ts::withOps` `web/src/clusterMap/layout.ts::migrationLinks` `web/src/clusterMap/colors.ts::LINK_COLOR` | `web/src/clusterMap/model.test.ts` `web/src/clusterMap/labels.test.ts` `web/src/clusterMap/ClusterMapPage.test.tsx` `web/src/clusterMap/ops.test.ts` | 시험 |
| 진행 중인 마이그레이션은 층과 상관없이 화살표로 그린다 | `web/src/clusterMap/model.ts::toModel` `web/src/clusterMap/data.ts::migrationProgress` `web/src/tasks/tasks.ts::migrationPercent` `web/src/clusterMap/labels.ts::linkText` `web/src/tasks/tasks.ts::bytePercent` `web/src/clusterMap/layout.ts::migrationLinks` `web/src/clusterMap/MapScene.tsx::Link` | `web/src/clusterMap/model.test.ts` `web/src/clusterMap/labels.test.ts` `web/src/clusterMap/data.test.ts` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 네트워크 층과 루트 읽기 권한이 맵의 물리 관계 조회를 결정한다 | `web/src/physical/api.ts::usePhysicalTopology` `web/src/physical/api.ts::PHYSICAL_REFRESH_MS` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/clusterMap/paths.ts::nodeMarks` `web/src/physical/api.ts::isUnavailable` `web/src/dashboard/NodesOverview.tsx::NodesOverview` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 포트를 그릴 수 없으면 노드마다 업링크 띠 하나로 보인다 | `web/src/physical/api.ts::isUnavailable` `web/src/clusterMap/model.ts::uplinkState` `web/src/clusterMap/layout.ts::portRowShown` `web/src/clusterMap/paths.ts::nodeMarks` `web/src/clusterMap/Legend.tsx::Legend` | `web/src/clusterMap/ClusterMapPage.test.tsx` `web/src/clusterMap/paths.test.ts` | 시험 |
| 물리 관계를 다시 읽지 못하면 마지막 답이라고 알린다 | `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/physical/api.ts::isUnavailable` `web/src/physical/api.ts::retry` `web/src/physical/api.ts::usePhysicalTopology` `web/src/clusterMap/i18n/ko.json` | — | 코드 |
| 네트워크 층은 SDN 게이트웨이 노드에 꼬리표를 단다 | `web/src/clusterMap/model.ts::toModel` `web/src/clusterMap/paths.ts::nodeMarks` | `web/src/clusterMap/paths.test.ts` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 포트 줄은 쓰는 물리 포트를 본딩끼리 모아 8개까지 그린다 | `web/src/clusterMap/network.ts::isRowPort` `web/src/clusterMap/network.ts::nodeNet` `web/src/clusterMap/layout.ts::portRow` `web/src/clusterMap/layout.ts::PORT_MAX` `web/src/clusterMap/netPaths.ts::netPaths` `web/src/clusterMap/netUi.tsx::NetLayer` | `web/src/clusterMap/network.test.ts` `web/src/clusterMap/layout.net.test.ts` `web/src/clusterMap/MapScene.dom.test.tsx` | 시험 |
| 포트의 상태는 색과 모양으로 함께 보인다 | `web/src/clusterMap/network.ts::nodeNet` `web/src/clusterMap/netPaths.ts::netPaths` `web/src/clusterMap/netUi.tsx::NetShape` `web/src/clusterMap/layout.ts::portRow` | `web/src/clusterMap/network.test.ts` `web/src/clusterMap/layout.net.test.ts` | 시험 |
| 링크 장애가 있는 노드에는 그 수를 꼬리표로 단다 | `web/src/clusterMap/network.ts::nodeNet` `web/src/clusterMap/paths.ts::nodeMarks` `web/src/clusterMap/MapScene.tsx::nodeLabel` | `web/src/clusterMap/network.test.ts` `web/src/clusterMap/MapScene.dom.test.tsx` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 레일은 같은 것에 실린 네트워크를 묶고 가장 나쁜 상태를 갖는다 | `web/src/clusterMap/network.ts::railsOf` `web/src/clusterMap/network.ts::worse` | `web/src/clusterMap/network.test.ts` | 시험 |
| 레일을 싣는 포트는 노드마다 연결된 장치를 따라 찾는다 | `web/src/clusterMap/network.ts::carrierTop` `web/src/clusterMap/network.ts::leafPorts` `web/src/clusterMap/network.ts::nodeNet` `web/src/clusterMap/layout.ts::layoutCluster` | `web/src/clusterMap/network.test.ts` | 시험 |
| 판에는 그 판의 노드가 쓰는 레일만 8개까지 깐다 | `web/src/clusterMap/layout.ts::slabRails` `web/src/clusterMap/layout.ts::RAIL_MAX` `web/src/clusterMap/layout.ts::railBand` `web/src/clusterMap/layout.ts::laneExtra` `web/src/clusterMap/labels.ts::railName` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/clusterMap/network.ts::railsOf` `web/src/clusterMap/Legend.tsx::Legend` | `web/src/clusterMap/layout.net.test.ts` `web/src/clusterMap/layout.route.test.ts` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 선은 노드의 포트에서 레일까지 블록에 가리지 않게 잇는다 | `web/src/clusterMap/layout.ts::layoutCluster` `web/src/clusterMap/netPaths.ts::wireGeometry` `web/src/clusterMap/netPaths.ts::stubPath` `web/src/clusterMap/netPaths.ts::cutOf` `web/src/clusterMap/netPaths.ts::wirePieces` `web/src/clusterMap/netPaths.ts::netPaths` `web/src/clusterMap/netUi.tsx::NetShape` `web/src/clusterMap/netPaths.ts::wiresShown` | `web/src/clusterMap/layout.route.test.ts` `web/src/clusterMap/layout.net.test.ts` | 시험 |
| 선이 32개를 넘으면 밝힌 것의 선만 그린다 | `web/src/clusterMap/netPaths.ts::WIRE_ALL` `web/src/clusterMap/netPaths.ts::wiresShown` `web/src/clusterMap/netPaths.ts::litPieces` `web/src/clusterMap/netUi.tsx::NetLayer` `web/src/clusterMap/MapScene.tsx::MapScene` `web/src/clusterMap/MapScene.tsx::glowStyle` | `web/src/clusterMap/layout.route.test.ts` `web/src/clusterMap/MapScene.dom.test.tsx` | 시험 |
| 포트와 레일의 카드는 실은 네트워크와 장애의 영향을 적는다 | `web/src/clusterMap/netUi.tsx::PortCard` `web/src/clusterMap/i18n/ko.json` `web/src/clusterMap/netUi.tsx::RailCard` `web/src/clusterMap/netUi.tsx::netCard` `web/src/clusterMap/labels.ts::speedText` | `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 |
| 실행 중인 자동 작업이 있으면 맵 위에 띠를 보인다 | `web/src/clusterMap/OpsStrip.tsx::OpsStrip` `web/src/clusterMap/OpsStrip.tsx::runTitle` `web/src/clusterMap/OpsStrip.tsx::MAX_STEPS` `web/src/clusterMap/InfraMap.tsx::InfraMapBody` | `web/src/clusterMap/OpsStrip.test.tsx` `web/src/clusterMap/ClusterMapPage.test.tsx` | 시험 (실기 미확인) |
| HA 복구 실행은 꺼진 노드에 남은 HA VM과 옮긴 VM의 단계를 센다 | `web/src/clusterMap/ops.ts::liveOps` `web/src/clusterMap/ops.ts::placedStage` `web/src/clusterMap/model.ts::isHa` `web/src/clusterMap/data.ts::useClusterMapData` | `web/src/clusterMap/ops.test.ts` | 시험 (실기 미확인) |
| HA 검사 실행은 노드와 검사마다 하나다 | `web/src/clusterMap/ops.ts::liveOps` `web/src/clusterMap/ops.ts::migratingStep` `web/src/clusterMap/OpsStrip.tsx::runTitle` | `web/src/clusterMap/ops.test.ts` | 시험 (실기 미확인) |
| 실시간 작업은 볼 수 없는 VM의 이름을 적지 않는다 | `web/src/clusterMap/ops.ts::liveOps` `web/src/clusterMap/OpsStrip.tsx::runTitle` | `web/src/clusterMap/ops.test.ts` | 시험 (실기 미확인) |
| 최적 배치 실행은 같은 작업 띠에서 본 적용된 추천을 기억한다 | `web/src/clusterMap/OpsStrip.tsx::remember` `web/src/clusterMap/ops.ts::liveOps` `web/src/clusterMap/OpsStrip.tsx::OpsStrip` `web/src/tasks/tasks.ts::migrationPercent` | `web/src/clusterMap/ops.test.ts` `web/src/clusterMap/OpsStrip.test.tsx` | 시험 (실기 미확인) |
| HA 기록은 30분 미만, 비활성 실행은 5분 미만일 때 표시한다 | `web/src/clusterMap/ops.ts::LINGER_MS` `web/src/clusterMap/ops.ts::RECENT_MS` `web/src/clusterMap/ops.ts::liveOps` `web/src/clusterMap/ops.ts::taskAt` `web/src/clusterMap/ops.ts::finish` `web/src/clusterMap/ops.ts::shown` `web/src/clusterMap/OpsStrip.tsx::OpsStrip` `web/src/clusterMap/OpsStrip.tsx::runTitle` | — | 코드 (실기 미확인) |
| 실시간 작업은 단계별 화살표와 복구·검사 꼬리표로 나타낸다 | `web/src/clusterMap/ops.ts::liveOps` `web/src/clusterMap/ops.ts::withOps` `web/src/clusterMap/MapScene.tsx::Link` `web/src/clusterMap/MapScene.tsx::Tags` `web/src/clusterMap/layout.ts::migrationLinks` `web/src/clusterMap/MapScene.tsx::nodeLabel` `web/src/clusterMap/MapScene.tsx::motionStyle` `web/src/clusterMap/MapScene.tsx::MapScene` `web/src/clusterMap/colors.ts::LINK_COLOR` | `web/src/clusterMap/ops.test.ts` `web/src/clusterMap/MapScene.dom.test.tsx` | 시험 (실기 미확인) |
| 노드가 있는 실행의 줄을 누르면 그 노드를 연다 | `web/src/clusterMap/InfraMap.tsx::InfraMapBody` `web/src/clusterMap/OpsStrip.tsx::OpsStrip` `web/src/clusterMap/MapScene.tsx::MapScene` `web/src/clusterMap/MapScene.tsx::anchorOf` `web/src/components/iso/viewport.ts::useIsoViewport` `web/src/clusterMap/MapSheet.tsx::MapSheet` | `web/src/clusterMap/ClusterMapPage.test.tsx` `web/src/clusterMap/OpsStrip.test.tsx` | 시험 (실기 미확인) |

## 확인 메모

[차이 대장](../../README.md#6-차이-대장) · `D-1378`~`D-1389` · `Q-1923`~`Q-1935` · `U-161`

- **계보** — 계획 70(설계 `2026-11-24-cluster-view-design.md` §7.3·§8)이 층 다섯과 마이그레이션·추천 화살표, 업링크 띠를 만들었다. 계획 75(설계 `2026-11-26-operator-dashboard-design.md` §4.2)가 포트
  줄과 레일, 링크 장애를 넣고 홈의 맵에서 네트워크 층을 기본으로 켰다. 계획 133(설계 `2026-12-18-plan133-live-ops-map-design.md`)이 실시간 작업을, 계획 134(설계 `2026-12-18-plan134-map-network-design.md`)가
  레일의 색·포트의 줄무늬·선의 길과 32개 한도를 넣었다. 계획 번호 없이 들어온 것 — 준비 안 된 풀·강제 차단 확인 실패의 꼬리표를 층과 상관없이 다는 것(`docs/superpowers/plans/2026-12-04-infra-map-upgrade.md`).
- **실기 미확인** — `docs/superpowers/plans/2026-12-18-plan133-live-ops-map.md` 결과에 따르면 실시간 작업 화면을 실험실에 배포하지 않았고 실제 서버로 화면을 찍지 않았다.

- **문서와 코드의 차이**
  - `docs/guide/web-ui.md` 886행 — HA 층에서 타일의 방패와 펜스 확인 실패 꼬리표를 표시한다. 타일 윗면 테두리를 강조하고 꼬리표는 층과 관계없이 단다 `web/src/clusterMap/MapScene.tsx::Piece`, `web/src/clusterMap/layout.ts::nodeTags`
  - `docs/guide/web-ui.md` 889행 — 포트 줄에 업링크와 underlay 물리 포트를 나열한다. 주소를 가진 service도 종류가 ethernet 또는 other이면 포함한다 `web/src/clusterMap/network.ts::isRowPort`
  - `docs/guide/web-ui.md` 941행 — 모름인 선을 회색 점선으로 표시한다. 선은 레일 색의 잔 점선이고 범례 견본만 회색이다 `web/src/clusterMap/netUi.tsx::NetShape`, `web/src/clusterMap/Legend.tsx::Legend`
  - `docs/guide/web-ui.md` 875행 — 볼 수 없는 VM은 이름 없이 개수로 알린다. HA 검사만 숨김 수를 표시하고 복구와 배치는 목록에 없는 VM을 집계에서 뺀다 `web/src/clusterMap/ops.ts::liveOps`
  - `docs/superpowers/specs/2026-12-18-plan134-map-network-design.md` 고른 꼴 및 `docs/guide/web-ui.md` 891행 — 레일마다 색이 다르고 돌려 쓰지 않는다. 전체 레일 순서로 8색을 반복한다. 설계의 한계 절은 이 예외를 설명한다 `web/src/clusterMap/layout.ts::layoutCluster`, `web/src/clusterMap/Legend.tsx::Legend`
  - `docs/guide/web-ui.md` 897~898행 — 포트 카드에 종류를 표시한다. 카드에 kind나 role을 적지 않는다 `web/src/clusterMap/netUi.tsx::PortCard`
  - `docs/guide/web-ui.md` 875행 및 `docs/superpowers/specs/2026-12-18-plan133-live-ops-map-design.md` §2 — VM마다 단계 칩을 놓고 누르면 화살표 서랍을 연다. 한 실행에 최대 6개를 보이고 큰 맵에 해당 선이 없으면 VM 서랍을 연다 `web/src/clusterMap/OpsStrip.tsx::OpsStrip`, `web/src/clusterMap/InfraMap.tsx::InfraMapBody`
  - `docs/guide/web-ui.md` 875행 및 `docs/superpowers/specs/2026-12-18-plan133-live-ops-map-design.md` §2 — 다 끝난 실행을 5분 더 보인다. HA 복구는 VM 완료 시각 대신 기록 Task 시각을 쓴다. 6분 전 기록으로 방금 시작을 마쳤다면 바로 사라진다 `web/src/clusterMap/ops.ts::liveOps`, `web/src/clusterMap/ops.ts::shown`
  - `docs/superpowers/specs/2026-11-26-operator-dashboard-design.md` §4.2 — 레일에 네트워크 수를 표시하고 선택하면 해당 VM도 강조한다. 네트워크 이름과 초과 수를 적고 사용 노드와 선·포트를 강조한다. VM을 개별 대응하지 않는다 `web/src/clusterMap/InfraMap.tsx::InfraMapBody`, `web/src/clusterMap/MapScene.tsx::glowStyle`, `web/src/clusterMap/netPaths.ts::litPieces`
  - `docs/guide/web-ui.md` 875행 — 배치 작업 기억은 탭마다 유지된다. 작업 띠가 해제되면 같은 탭에서도 기억은 사라진다 `web/src/clusterMap/OpsStrip.tsx::OpsStrip`, `web/src/clusterMap/OpsStrip.tsx::remember`
  - `docs/guide/web-ui.md` 887행 — 추천은 회색 점선 화살표다. 회색 점선에 화살촉이 없고 방향은 글의 →로 나타낸다 `web/src/clusterMap/MapScene.tsx::Link`, `web/src/clusterMap/labels.ts::linkText`
  - `docs/guide/web-ui.md` 896~897행 및 `docs/superpowers/specs/2026-12-18-plan134-map-network-design.md` 고른 꼴 — 끊긴 선의 가운데를 비워 ×를 둔다. 포트 쪽 선분의 길이가 28을 넘으면 끝에서 14 앞을 비우고 나머지만 가운데를 비운다 `web/src/clusterMap/netPaths.ts::cutOf`, `web/src/clusterMap/netPaths.ts::stubPath`

- **시험이 없는 시나리오** — 근거가 시험인 요구사항 중 아래 조건은 코드로만 확인했다.
  - 스토리지 — 받침의 색·빗금과 사용률 반올림, 풀 목록이 없거나 목록에서 빠진 경우, 공유 풀을 받침에서 제외하는 경우.
  - HA — 강제 차단 여부가 불분명한 경우, 드러난 타일 윗면의 색과 굵기.
  - 추천 — 차단 이유를 표시하는 두 방식, 15초 뒤 복구와 모드 생략, 추천 id 자연순과 출발·도착이 같은 경우, 점선과 화살촉 모양.
  - 마이그레이션 — 소수점 내림과 100% 상한.
  - 물리 관계 — 루트 읽기가 없을 때와 공유 캐시, 15초 주기, 위트니스·포트 없는 노드의 업링크 띠, 요약 단계의 띠, 업링크 상태 합산과 생략 조건.
  - 포트와 장애 — 장치 종류 `other`와 `vlan` 구별, 빗금·×·본딩 점선과 장애 세모, 오프라인 색과 줄무늬의 조합, 링크 꼬리표 색.
  - 레일 — provider와 SDN overlay의 시작점, 깊이 6 한도, 표시 이름 축약과 “레일 +4” 글, 자연순과 아홉 번째 색 반복, 전체 범례.
  - 연결선 — 여러 레일의 균등 분할과 정확한 중앙, 이음 점, 끊긴 위치와 상태별 무늬, 512개 경로에서 64개만 강조하는 경우, 32·33개 경계, 강조 우선순위와 끌기.
  - 카드 — 한국어 문구(`clusterMap.net.legacy`), 레일을 연 경우, 속도·MTU·주소, 사라진 포트·본딩 구성원과 영향 대체, LLDP 이름 대체.
  - 작업 띠 — 6개 제한과 초과 글, 목록 보기와 홈에서의 표시.
  - HA 복구 — 템플릿과 깨우는 중 제외, 다른 노드로 다시 옮긴 경우, 출발 노드 복귀·중복 제거와 목표 전원이 `stopped`인 경우.
  - HA 검사 — “1분째”·“관찰만”·“대응 실패” 문구와 끄기 요청의 단독·중첩 사례, HA 복구 및 배치에서 보이지 않는 VM 제외.
  - 최적 배치 — 동일 탭에서 맵 다시 열기, 이름순과 목록 도착 전 표시, 디스크 외 단계의 칩, 줄의 글.
  - 실행 표시와 이동 — 종료 선·화살촉의 색, 복구와 검사 우선순위, 끄기 요청만 남거나 동작 줄이기를 켠 경우, 칩으로 여는 서랍과 필터·보기 이동.

- **다루지 않는 것**
  - 노드·VM의 배치와 묶기, 부하 층의 색, 확대 단계, 층의 선택을 기억하는 것, 층과 상관없이 붙는 꼬리표(풀 준비 안 됨·강제 차단 확인 실패·하드웨어), 범례의 틀, 움직임 줄이기, 옮겨 오는 VM의 유령 타일 — `infra-map`
  - `?focus=port:`·`?focus=rail:`, 포트·레일로 가는 키보드, 서랍과 카드의 틀, 추천 서랍의 복사량·사유·적용 권한·확인·요청·결과 처리, 목록 보기, 화면 읽기 이름 — `infra-map-controls`
  - 추천과 모드의 셈, 적용 요청의 검사와 거절 — `optimal-placement`, `GET /placement`의 노드 부하와 읽는 권한 — `placement-scoring`
  - 포트의 역할·상태, 영향, 네트워크의 노드별 상태, 옛 판의 409, 사라진 포트의 "잊기" — `physical-network`
  - 풀의 공유 여부와 준비 상태 — `storage-pools`, 강제 차단의 방식과 HA VM의 복구 — `ha-recovery`, 검사의 판정과 대응 — `ha-checks`
  - 마이그레이션의 단계, 맵에서 끌어 옮기기 — `live-migration`, 대기 노드의 모양 — `node-standby`, SDN 게이트웨이 노드의 설정 — `sdn-gateway-nodes`

- **남은 의문** — 모두 코드로만 확인, 재현하지 않음.
  - 결함 의심 — 배치 실행 줄을 눌러도 반응이 없다. 배치 실행은 node가 null이고 줄 처리기는 노드가 있을 때만 동작한다. 단추 속성 설명은 배치의 첫 옮기기로 간다고 한다 `web/src/clusterMap/ops.ts::liveOps`, `web/src/clusterMap/OpsStrip.tsx::OpsStripProps`, `web/src/clusterMap/InfraMap.tsx::InfraMapBody`
  - 결함 의심 — HA 검사에서 앞서 옮긴 VM이 사라진다. 같은 노드와 검사의 기록마다 단계와 숨김 수를 초기화해 최신 기록만 남기고 진행 중인 evict를 보충한다. 리더가 회차마다 새로 시작한 VM만 기록하므로 설계 133 §2의 대응 VM과 달리 완료 수와 전체 수가 줄 수 있다 `web/src/clusterMap/ops.ts::liveOps`, `crates/orbivisor-api/src/ha_health.rs::migrate`, `crates/orbivisor-api/src/ha_health.rs::restart_elsewhere`
  - 결함 의심 — 홈에서 작업 화살표 선택이 누락된다. 홈에서 op: 화살표를 누르거나 단계 칩이 그 열쇠를 선택하면 VM으로 변환되지 않는다. move: 선을 찾거나 선이 없어 vm:으로 가면 같은 칩에서도 VM을 고를 수 있다 `web/src/clusterMap/InfraMap.tsx::InfraMapBody`, `web/src/clusterMap/selection.ts::selectionOf`
  - 결함 의심 — 판 필터 밖 노드를 작업 띠에서 id로 표시한다. 전체 노드로 작업을 계산하되 이름은 걸러진 목록에서만 찾는다. 원래 목록과 큰 맵의 서랍에는 노드 이름이 남아 있다 `web/src/clusterMap/InfraMap.tsx::filterModel`, `web/src/clusterMap/InfraMap.tsx::InfraMapBody`, `web/src/clusterMap/MapSheet.tsx::MapSheet`
  - 결함 의심 — 본딩의 두 번째 포트를 강조해도 선이 안 보인다. 두 포트 모두 레일 무늬가 있으나 선의 출발점은 첫 포트다. 전체 선이 32개를 넘을 때 두 번째 포트만 고르면 선을 찾지 못한다. 설계 134의 포트 강조는 해당 포트가 싣는 레일을 확인하는 수단이다 `web/src/clusterMap/layout.ts::layoutCluster`, `web/src/clusterMap/netPaths.ts::litPieces`
  - 결함 의심 — 같은 VM의 배치 작업 칩이 같은 선을 연다. 서로 다른 Task 두 건이 남으면 칩과 화살표의 열쇠가 각각 중복되고 칩에서 첫 선을 찾는다. 두 번째 작업을 눌러도 첫 작업의 출발지·도착지와 단계가 보일 수 있다 `web/src/clusterMap/ops.ts::liveOps`, `web/src/clusterMap/OpsStrip.tsx::OpsStrip`, `web/src/clusterMap/InfraMap.tsx::InfraMapBody`
  - 결함 의심 — 오프라인 본딩 카드에 마지막 정상 상태가 남는다. 오프라인에서 포트와 본딩을 unknown으로 바꾸지만 카드의 본딩은 원본 health를 읽는다. 같은 카드에서 구성원은 모름이고 본딩은 연결됨일 수 있다 `web/src/clusterMap/network.ts::nodeNet`, `web/src/clusterMap/netUi.tsx::PortCard`
  - 의문 — 오프라인 노드의 링크 장애 수. 노드에 남은 impact도 “링크 ✕ n” 집계에 들어간다. 홈의 장애 배지는 낡은 값을 빼며 설계 75 §3.2도 오프라인 영향을 마지막 값으로 구분한다 `web/src/clusterMap/network.ts::nodeNet`, `web/src/dashboard/NodesOverview.tsx::NodesOverview`, `crates/orbivisor-types/src/physical.rs::build`
  - 의문 — 미준비 공유 풀 식별. 공유 풀 장애는 이름 없는 눈금으로 표시한다. 노드 카드와 화면 읽기 이름은 로컬 풀만 다루고 범례도 공유 눈금을 설명하지 않는다 `web/src/clusterMap/model.ts::nodePools`, `web/src/clusterMap/paths.ts::nodeMarks`, `web/src/clusterMap/MapCard.tsx::NodeCard`, `web/src/clusterMap/labels.ts::nodeText`, `web/src/clusterMap/Legend.tsx::Legend`
  - 의문 — 최초 물리 조회 실패 안내 범위. 받아 둔 답이 없거나 403·409이면 맵의 마지막 답 안내가 없다. physical-network의 모름 안내 시나리오는 홈 배지와 자세히 판에 한정돼 있다 `web/src/clusterMap/InfraMap.tsx::InfraMapBody`, `web/src/physical/api.ts::isUnavailable`
  - 의문 — 오프라인 본딩 테두리. 본딩을 unknown으로 바꾸고 정상·저하·끊김일 때만 테두리를 그린다. 카드에서는 구성 관계를 알 수 있지만 그림에서 본딩 묶음을 구분하기 어렵다 `web/src/clusterMap/network.ts::nodeNet`, `web/src/clusterMap/netPaths.ts::netPaths`
  - 의문 — 이름이 바뀌거나 삭제된 VM의 숨김 수. HA 검사 기록의 이름이 현재 이름과 맞지 않으면 관리자에게도 볼 수 없는 VM으로 센다. 목록에서 사라진 원인과 읽기 권한 부족을 구분하지 않는다 `web/src/clusterMap/ops.ts::liveOps`
  - 의문 — 403·409 뒤 주기 조회 의도. 즉시 재시도는 막지만 전경에서 조회가 활성화된 구독은 15초 주기를 유지한다. 다시 묻지 않는다는 주석과 50 ms만 기다리는 시험이 주기 조회까지 뜻하는지 불명확하다. query-core 5.104.5의 QueryObserver는 오류 이후에도 타이머를 갱신한다 `web/src/physical/api.ts::retry`, `web/src/physical/api.ts::usePhysicalTopology`
