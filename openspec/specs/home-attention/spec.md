# home-attention

> 기준 main `93aabc94` (2026-12-29) · 도메인 web · 계보 계획 80, 82, 85, 110, 115, 117, 119, 120, 178 · 안내서 `docs/guide/web-ui.md#홈과-첫-걸음`, `docs/guide/web-ui.md#활동-계획-110-8`

## Purpose

운영자가 웹을 열었을 때 "지금 괜찮은가, 무엇부터 고치나, 그동안 무슨 일이 있었나"에 답하는 네 자리다: 홈의 상태 띠와 머리 배지, "지금 처리할
것" 목록, "지난 24시간" 목록, 그리고 활동 화면 `/activity`. 경보·Task·백업·라이선스의 규칙은 저마다의 스펙이 정하고, 여기서는 웹이 그것을
어떻게 세고 묶고 차례 짓고 숨기는지만 정한다.

## Requirements

### Requirement: 상태 띠는 볼 수 있는 타일만 정한 차례로 놓는다

웹의 상태 띠는 제어부(쿼럼), 노드, 가상 머신, 울리는 경보, 노드 장애 대비, 보호(백업), 저장소 타일을 이 차례로 놓되, 루트 `cluster.read`가 없는
사용자에게는 가상 머신과 울리는 경보만 보여야 한다(SHALL).

#### Scenario: 폴더 사용자

- **GIVEN** 루트 권한이 하나도 없는 사용자다
- **WHEN** 홈을 연다
- **THEN** 상태 띠에 가상 머신 타일이 있고 노드 타일은 없다
- **AND** `GET /cluster`를 부르지 않는다

#### Scenario: 백업을 읽을 수 없다

- **WHEN** `cluster.read`는 있지만 백업 작업이나 백업을 읽을 권한이 없다
- **THEN** 보호 타일을 두지 않는다

#### Scenario: 타일을 누른다

- **WHEN** 노드 타일에서 칩이 아닌 자리를 누른다
- **THEN** `/nodes`로 간다(타일 전체가 링크 하나다)
- **AND** 타일 안의 칩과 작은 링크는 저마다의 주소로 간다

### Requirement: 처음 읽지 못한 타일은 0이나 정상으로 보이지 않는다

웹의 상태 띠는 처음 값을 아직 받지 못한 타일을 "불러오는 중"으로, 처음부터 읽지 못한 타일을 그 까닭(경보 타일은 "—")으로 보이고, 지난 24시간에 끝난 실패
작업이 있는 경보 타일을 빼고는 정상·주의·위험이 아닌 중립으로 두어야 한다(SHALL).

#### Scenario: 노드 목록을 기다린다

- **WHEN** `GET /nodes`의 답이 아직 없다
- **THEN** 노드 타일은 "불러오는 중"이고 "0 / 0"을 보이지 않는다

#### Scenario: 노드 목록을 거절당했다

- **WHEN** `GET /nodes`가 403이다
- **THEN** 노드 타일의 값 자리에 권한이 없다는 오류 글이 나온다

#### Scenario: 경보를 읽지 못했다

- **WHEN** `GET /alerts`가 실패하고 지난 24시간에 끝난 실패 작업도 없다
- **THEN** 울리는 경보 타일의 값은 "—"이고 중립이다

#### Scenario: 경보를 읽지 못했는데 실패 작업이 있다

- **WHEN** `GET /alerts`가 처음부터 실패하고 1시간 전에 끝난 실패 작업이 1개 있다
- **THEN** 값은 "—"이고 "실패 작업 1"이 붙으며 중립이 아니라 주의다

### Requirement: 쿼럼 타일은 투표 멤버의 과반과 리더로 판정한다

웹의 쿼럼 타일은 온라인인 투표 멤버가 ⌊전체 ÷ 2⌋ + 1보다 적거나 리더가 없으면 위험, 한 대만 더 잃어도 과반이 깨지거나 꺼진 투표 멤버가 있으면
주의, 그 밖에는 정상으로 보이되, 투표 멤버가 하나인 클러스터는 "단일 노드"로 정상이어야 한다(SHALL).

#### Scenario: 위트니스 없는 두 대

- **GIVEN** 투표 멤버 2대가 모두 온라인이다
- **WHEN** 홈을 연다
- **THEN** 주의이고 값은 "장애 여유 없음", 까닭은 위트니스를 권하는 글이다

#### Scenario: 셋 가운데 하나가 꺼졌다

- **WHEN** 투표 멤버 3대 가운데 2대가 온라인이고 리더가 있다
- **THEN** 주의이고 값은 "쿼럼 유지", 까닭은 "투표 멤버 2/3 온라인"과 한 대만 더 멈추면 멈춘다는 글이다

#### Scenario: 셋이 모두 온라인이다

- **WHEN** 투표 멤버 3대가 모두 온라인이고 리더가 있다
- **THEN** 정상이고 "장애 1대 더 견딤"을 보인다
- **AND** 투표하지 않는 멤버는 세지 않는다

#### Scenario: 리더가 없다

- **WHEN** `GET /cluster`의 `leader`가 비어 있고 과반은 온라인이다
- **THEN** 위험이고 값은 리더가 없다는 글이다

#### Scenario: 리더의 이름

- **WHEN** 리더 id의 Node 리소스가 없다
- **THEN** 타일의 까닭과 머리 줄은 클러스터 멤버의 이름을 쓰고, 그것도 없으면 id의 끝 8자를 쓴다

### Requirement: 다시 읽지 못한 클러스터의 쿼럼과 리더는 모른다고 한다

웹 홈은 `GET /cluster`를 10초마다 다시 읽어, 다시 읽지 못했거나 투표 멤버가 하나도 없는 답을 받으면 쿼럼 타일을 중립 "알 수 없음"으로 보이고, 다시 읽지
못한 동안 전에 읽은 리더를 지금의 리더로 말하지 않아야 한다(SHALL).

#### Scenario: 다시 읽기가 실패한다

- **GIVEN** 홈이 "단일 노드"와 리더 `node-a`를 보이고 있다
- **WHEN** 다음 `GET /cluster`가 500이다
- **THEN** 쿼럼 타일은 "알 수 없음"과 다시 읽지 못했다는 까닭을 보인다
- **AND** 머리 줄은 "리더 알 수 없음"이 되고 클러스터 이름은 그대로다

#### Scenario: 멤버 목록이 비었다

- **WHEN** `GET /cluster`의 `members`가 빈 배열이다
- **THEN** "쿼럼 잃음"이 아니라 "알 수 없음"이고 중립이다

#### Scenario: 홈을 열어 둔다

- **WHEN** 홈을 1분 넘게 열어 둔다
- **THEN** `GET /cluster`는 10초마다, `GET /ha/readiness`와 `GET /capacity`는 15초마다, `GET /alerts`는 30초마다, `GET /alerts/history`는 60초마다 다시 읽는다
- **AND** 경보 타일의 실패 작업과 보호 타일의 백업을 세는 24시간은 1분마다 지금으로 옮긴다

### Requirement: 노드 타일은 유지보수와 뜻밖의 꺼짐을 가른다

웹의 노드 타일은 위트니스를 뺀 노드를 세어, 유지보수가 아닌데 오프라인이거나 하드웨어 전체 단계가 `critical`인 노드가 있으면 위험, 유지보수 노드나
하드웨어 단계가 `warning`인 노드만 있으면 주의로 보여야 한다(SHALL).

#### Scenario: 노드 하나가 꺼졌다

- **WHEN** 2대 가운데 유지보수가 아닌 1대가 오프라인이다
- **THEN** 위험이고 "1 / 2 정상 · 오프라인 1"이다

#### Scenario: 유지보수로 내린 노드

- **WHEN** 2대 가운데 1대가 `spec.maintenance`이고 오프라인이다
- **THEN** 주의이고 "1 / 2 정상 · 유지보수 1"이며 오프라인으로 세지 않는다

#### Scenario: 하드웨어 이상

- **WHEN** 노드 `node-a`만 하드웨어 전체 단계가 `critical`이다
- **THEN** 하드웨어 이상 수를 적은 칩이 `/nodes/node-a?tab=hardware`로 간다
- **AND** 이상 노드가 둘 이상이면 칩은 `/nodes`로 간다

### Requirement: 가상 머신 타일은 옮기는 중인 VM도 실행으로 센다

웹의 가상 머신 타일은 `running`과 `migrating`인 VM의 수를 전체 수와 함께 보이고, `failed`인 VM이 있으면 주의로 바꾸어 실패한 VM만 거른
목록으로 가는 링크를 두어야 한다(SHALL).

#### Scenario: 실행·옮기는 중·실패

- **GIVEN** VM 셋이 `running`, `migrating`, `failed`다
- **WHEN** 홈을 연다
- **THEN** "2 / 3 실행"과 "정지 0 · 실패 1"을 보인다
- **AND** "실패 1"은 `/vms?phase=failed`로 간다

### Requirement: 경보 타일은 울리는 위험·경고만 센다

웹의 울리는 경보 타일은 `state`가 `firing`이고 심각도가 `info`가 아닌 경보를 세어, `critical`이 있으면 위험, `warning`이나 지난 24시간에 끝난 실패
작업이 있으면 주의, 둘 다 없으면(규칙이 모두 꺼진 때는 빼고) 정상으로 보여야 한다(SHALL).

#### Scenario: 위험 하나와 알림 하나

- **WHEN** 울리는 `critical` 경보 하나와 `info` 경보 하나가 있다
- **THEN** 값은 1이고 "위험 1 · 경고 0"이며 위험이다

#### Scenario: 실패한 작업

- **WHEN** 울리는 경보는 없고 1시간 전에 끝난 실패 작업이 2개 있다
- **THEN** 주의이고 "실패 작업 2"가 `/tasks?status=failed&period=24h`로 간다

### Requirement: 경보 타일은 보지 않은 것을 조용하다고 하지 않는다

웹의 울리는 경보 타일은 경보 규칙을 읽을 수 있는 사용자에게 켜진 규칙이 하나도 없고 울리는 경보도 없으면 0 대신 "규칙 꺼짐"을 정상이 아닌 급으로, 답하지
않거나 경보를 모르는 노드가 있으면 그 노드 수를 함께 보여야 한다(SHALL).

#### Scenario: 규칙이 모두 꺼져 있다

- **WHEN** 루트 `alert.read`가 있는 사용자가 홈을 열고 모든 규칙의 `enabled`가 거짓이다
- **THEN** 값은 "규칙 꺼짐"이고 중립이며 타일은 `/alerts?tab=rules`로 간다
- **AND** 다른 타일이 모두 정상이면 머리 배지는 "정상"이다
- **AND** 지난 24시간에 끝난 실패 작업이 있으면 "규칙 꺼짐"인 채 주의다

#### Scenario: 규칙을 읽을 수 없는 사용자

- **WHEN** 루트 `alert.read`가 없는 사용자가 홈을 열고 울리는 경보도 실패 작업도 없다
- **THEN** 규칙이 꺼졌는지 묻지 않고 값은 0, 타일은 정상이다

#### Scenario: 답하지 않은 노드

- **WHEN** `GET /alerts`의 `alerts`는 비었고 `unreachable`이 `["node-c"]`다
- **THEN** 값은 0이고 "1개 노드 응답 없음"이 붙는다(`unsupported`인 노드도 같이 센다)
- **AND** 타일의 급은 정상 그대로지만, 다른 타일이 모두 정상이어도 머리 배지는 "일부 알 수 없음"이다

### Requirement: 장애 대비 타일은 리더의 판정을 쉬운 말로 옮긴다

웹의 노드 장애 대비 타일은 `GET /ha/readiness`의 판정 `ok`·`degraded`·`insufficient`를 정상·주의·위험으로 보이고, 판정이 없거나 오래됐거나 지킬
것이 없으면 중립으로 두며, 409 `cluster_upgrading`이면 타일을 두지 않아야 한다(SHALL).

#### Scenario: 못 켜는 VM이 생긴다

- **WHEN** `level`이 `insufficient`이고 `node-b`가 멈추면 HA VM 하나를 켤 곳이 없다
- **THEN** 위험이고 값은 "1대 멈추면 VM 못 켬", 까닭은 그 노드와 VM 수다
- **AND** 타일은 `/capacity-planning?tab=ha`로 가고 "N+1"은 작은 꼬리표로만 보인다

#### Scenario: 판정이 오래됐다

- **WHEN** `stale`이 참이거나 `readiness`가 없다
- **THEN** 중립 "아직 모름"이고, 다른 타일이 모두 정상이면 머리 배지는 "일부 알 수 없음"이다

#### Scenario: HA를 받을 노드가 없다

- **WHEN** `readiness.nodes`가 비었다
- **THEN** 중립 "HA 꺼짐"이고 머리 배지를 막지 않는다

#### Scenario: 지킬 VM이 없다

- **WHEN** `level`이 `ok`이고 모든 노드의 `ha_vms`가 0이다
- **THEN** "1대 멈춰도 버팀"이 아니라 중립 "지킬 HA VM 없음"이다

#### Scenario: 섞인 판

- **WHEN** `GET /ha/readiness`가 409 `cluster_upgrading`이다
- **THEN** 장애 대비 타일이 없고 나머지 타일로 머리 배지를 정한다

### Requirement: 보호 타일은 일정과 하루 치 백업 결과를 함께 본다

웹의 보호 타일은 켜진 백업 작업 수와 지난 24시간의 백업 성공·실패 수를 보이고, VM이 있는데 켜진 백업 작업이 없거나 지난 24시간에 실패·의심·검증 실패가
있으면 주의로 바꾸어야 한다(SHALL).

#### Scenario: 일정이 없다

- **GIVEN** VM이 하나 있고 백업 작업이 없다
- **WHEN** 홈을 연다
- **THEN** 주의이고 값은 "일정 없음"이며 타일은 `/backup-jobs`로 간다

#### Scenario: 지난 하루의 실패

- **GIVEN** 켜진 백업 작업이 하나 있고, 1시간 전에 만든 `ready` 백업과 2시간 전의 `failed` 백업이 있다
- **WHEN** 홈을 연다
- **THEN** 주의이고 "일정 1개 · 24시간 성공 1 · 실패 1"이다
- **AND** `created_at`이 없는 실패 백업은 id(UUIDv7)의 시각으로 세고, 하루보다 오래된 것은 세지 않는다

#### Scenario: 의심과 검증 실패

- **WHEN** 1분 전에 만든 백업 둘에 의심 판정이 있는데 하나는 오탐으로 표시했고, 5일 전 백업의 검증이 1분 전에 실패했다
- **THEN** 주의이고 "의심 1 · 검증 실패 1"이 붙는다

#### Scenario: VM도 일정도 없다

- **WHEN** VM과 켜진 백업 작업이 모두 없고 지난 24시간의 실패도 없다
- **THEN** 중립 "일정 없음"이고 머리 배지를 막지 않는다

### Requirement: 저장소 타일은 디스크마다 한 번 센 사용률이다

웹의 저장소 타일은 `GET /capacity`의 디스크 합(없으면 풀 합)으로 사용률을 셈해 80 %부터 주의, 95 %부터 위험으로 보이고, 전체가 0이면 중립 "풀 없음"으로,
409 `cluster_upgrading`이면 타일을 두지 않아야 한다(SHALL).

#### Scenario: 거의 찼다

- **WHEN** `disk_total_bytes`가 100 GiB이고 `disk_used_bytes`가 96 GiB다
- **THEN** 위험이고 값은 "96 % 사용"이며 타일은 `/storage-pools`로 간다

#### Scenario: 풀이 없다

- **WHEN** 디스크 합과 풀 합이 모두 0이다
- **THEN** 중립 "풀 없음"이다

### Requirement: 머리 배지는 처리할 것 목록과 같은 것을 센다

웹 홈의 머리 배지는 "지금 처리할 항목"에 위험이나 주의 줄이 있으면 가장 높은 심각도와 목록의 전체 줄 수, 첫 줄의 제목을 보이고, 누르면 그 목록의 제목으로
초점을 옮겨야 한다(SHALL).

#### Scenario: 위험이 있다

- **WHEN** 목록의 첫 줄이 울리는 `critical` 경보이고 줄이 모두 5개다
- **THEN** 배지는 "위험 5"이고 옆에 첫 줄의 제목과 "외 4"가 붙는다
- **AND** 누르면 초점이 제목 `home-attention`으로 간다

#### Scenario: 다른 타일을 읽는 중에도 위험이다

- **WHEN** 장애 대비 타일이 아직 "불러오는 중"인데 `critical` 경보가 울린다
- **THEN** 배지는 "확인 중"이 아니라 "위험 1"이다

#### Scenario: 폴더 사용자

- **WHEN** 루트 `cluster.read`가 없는 사용자가 홈을 연다
- **THEN** 배지가 없다

### Requirement: 배지는 모른다고 하는 타일이 있으면 정상이라 하지 않는다

웹 홈의 머리 배지는 "지금 처리할 항목"에 위험·주의 줄이 없을 때, 아직 처음 읽는 타일이 있으면 "확인 중", 오류를 보이거나 알 수 없다고 하는 타일이 있으면
"일부 알 수 없음"으로 보여야 한다(SHALL).

#### Scenario: 아직 읽는다

- **WHEN** 다른 타일은 모두 정상이고 `GET /ha/readiness`의 답이 없다
- **THEN** 배지는 "확인 중"이다

#### Scenario: 읽지 못했다

- **WHEN** 다른 타일은 모두 정상이고 `GET /ha/readiness`가 500이다
- **THEN** 배지는 "일부 알 수 없음"이다

#### Scenario: 모두 안다

- **WHEN** 모든 타일을 읽었고 모두 정상이다
- **THEN** 배지는 "정상"이다

#### Scenario: 할 일과 알림만 남았다

- **WHEN** 타일은 모두 정상이고 목록에는 처음 설정 2줄과 라이선스 알림 1줄만 있다
- **THEN** 배지는 줄 수 없이 "정상"이고, 목록 제목 옆의 수는 3이다

### Requirement: 처리할 것은 급한 차례로 한 목록에 모은다

웹의 "지금 처리할 항목"은 주의·위험인 상태 타일(경보 타일은 뺀다), 활성 경보, 지난 24시간의 실패 작업, 남은 처음 설정, 라이선스 안내를 한 목록에 모아
위험 → 주의 → 할 일 → 알림, 같은 급이면 영향이 넓은 것, 그다음 최근 것 차례로 놓아야 한다(SHALL).

#### Scenario: 급이 다르다

- **WHEN** 할 일, 오래된 주의, 알림, 새 주의, 위험 줄이 있다
- **THEN** 차례는 위험, 새 주의, 오래된 주의, 할 일, 알림이다

#### Scenario: 같은 급이면 영향이 먼저다

- **WHEN** 주의 줄 셋이 저마다 VM 하나, 클러스터 전체, 여러 대상에 걸리고 VM 하나의 것이 가장 최근이다
- **THEN** 차례는 클러스터 전체, 여러 대상, VM 하나다

#### Scenario: 주의 타일이 줄이 된다

- **WHEN** 보호 타일이 주의 "일정 없음"이고 다른 문제가 없다
- **THEN** 목록은 "보호(백업) 일정 없음" 한 줄이고 머리 배지는 "주의 1"이다

#### Scenario: 알림 급의 경보 하나

- **WHEN** 심각도가 `info`인 `firing` 경보 하나만 있다
- **THEN** 경보 타일은 세지 않지만 목록에는 알림 줄이 하나 있고, 까닭 자리에 경보의 단계와 시작한 때를 적는다

### Requirement: 같은 규칙의 경보는 한 줄로 묶는다

웹의 "지금 처리할 항목"은 같은 규칙의 활성 경보가 둘 이상이면 수를 적은 한 줄로 묶고, 이름이 `default-`로 시작하는 기본 안전 규칙과 "SDN 경보 활성화"의 추천 규칙은 화면 언어로 조건 종류를 보여야 한다(SHALL).

#### Scenario: 두 대상에서 울린다

- **WHEN** 규칙 `default-capacity-runway`의 경보가 풀 두 곳에 있다
- **THEN** "용량 소진 예상 2곳" 한 줄이고 까닭 자리에 대상을 셋까지 적으며 단추는 `/alerts`로 간다
- **AND** 줄의 급은 묶인 경보 가운데 가장 높은 심각도다

#### Scenario: 한 대상에서만 울린다

- **WHEN** 어느 규칙의 활성 경보가 VM `web`의 것 하나뿐이다
- **THEN** 줄에 대상의 이름을 적고 "보기"는 그 대상의 화면 `/vms/web`으로 간다
- **AND** 웹이 화면을 모르는 종류의 대상이면 `/alerts`로 간다

#### Scenario: 남은 날

- **WHEN** 조건이 `capacity_runway`인 경보의 `value`가 12.4다
- **THEN** "약 12일 남음"을 붙인다
- **AND** `value`가 없거나 다른 조건이면 붙이지 않는다

#### Scenario: SDN 추천 규칙과 경보 대상의 이름

- **WHEN** 한국어 홈에서 `sdn-lb-no-members` 규칙이 부하 분산기 `web`에 울린다
- **THEN** "지금 처리할 항목"에는 "로드 밸런서에 정상 대상 없음 · web"이 보이고 "지난 24시간"의 알림 기록도 같은 규칙 이름을 쓴다
- **AND** 추천 이름 12개는 `SDN_DEFAULTS`에서 찾고 `default-` 규칙의 조건을 모르면 접두사를 뗀 뒤 `-`를 `_`로 바꿔 조건을 찾는다

#### Scenario: 노드의 포트와 부품

- **WHEN** `node-a`의 `eth0`과 `node-b`의 `eth1`이 한 규칙에 묶인다
- **THEN** "지금 처리할 항목"은 `node-a/eth0`과 `node-b/eth1`을 보이며 포트 없이 부품만 있으면 노드 이름 뒤에 부품을 붙인다
- **AND** 한 건일 때도 같은 방식으로 적으며 VM 등 노드 외 대상의 이름 앞에는 종류를 붙이지 않는다

#### Scenario: 사용자가 만든 규칙

- **WHEN** 규칙 이름이 `cpu-high`다
- **THEN** 그 이름을 그대로 쓴다

### Requirement: 실패 작업은 같은 일과 같은 원인으로 묶고 풀린 것은 뺀다

웹의 "지금 처리할 항목"은 지난 24시간에 만든 실패 작업을 종류와 대상 이름이 같은 것끼리, 다시 종류와 짧은 원인이 같은 것끼리 한 줄로 묶고, 같은 종류와 대상
이름의 작업이 가장 최근 실패보다 뒤에 성공했으면 그 일의 실패를 모두 빼야 한다(SHALL).

#### Scenario: 같은 VM 켜기가 두 번 실패했다

- **GIVEN** VM `web`의 `vm-start`가 1분 전과 2분 전에 실패했다
- **WHEN** 홈을 연다
- **THEN** 작업 줄은 "2번 실패"를 적은 하나이고 "자세히"는 1분 전 작업의 상세(`?task=<id>`)를 연다

#### Scenario: 뒤에 성공했다

- **WHEN** VM `a`의 `vm-backup`이 2시간 전에 실패하고 1시간 전에 성공했다
- **THEN** 그 실패는 목록에 없다
- **AND** 성공한 뒤에 다시 실패했으면 그 실패는 남는다

#### Scenario: 여러 대상이 같은 까닭으로 실패했다

- **WHEN** `volume-create`가 볼륨 `v1`에서 한 번, `v2`에서 두 번 같은 원인으로 실패했다
- **THEN** 실패 3건을 적은 한 줄이다

#### Scenario: 짧은 원인

- **WHEN** 실패 코드가 없는 오류의 마지막 줄이 경로와 UUID를 담고 `: Input/output error`로 끝난다
- **THEN** 까닭은 `Input/output error`다(경로와 UUID를 뺀 마지막 절, 80자까지)
- **AND** 마지막 절이 `timeout`처럼 한 낱말이거나 숫자로 시작하면 바로 앞 절이 있을 때 그 절까지 함께 보인다

#### Scenario: 마지막 절이 필요한 수량으로 시작한다

- **WHEN** 실패 코드가 없는 오류가 `lvcreate failed: Volume group "labsan" has insufficient free space (813 extents): 1024 required.`다
- **THEN** 짧은 원인은 `Volume group "labsan" has insufficient free space (813 extents): 1024 required.`다
- **AND** "지금 처리할 항목"과 "지난 24시간" 모두 이 원인을 쓴다

#### Scenario: 실패 코드가 있다

- **WHEN** 실패한 작업의 `status.failure`에 웹이 문구를 가진 코드가 있다
- **THEN** 오류 원문 대신 그 코드의 번역한 제목이 까닭이고, 같은 원인끼리 묶을 때도 그 제목으로 견준다

### Requirement: 대상이 지워진 실패는 처리할 것에서 뺀다

웹의 "지금 처리할 항목"은 오류가 대상이 지워졌다고 말하는 실패 작업과, 모든 VM을 볼 수 있는 사용자에게 대상 VM이 목록에 없는 실패 작업을 빼야 한다(SHALL).

#### Scenario: 오류가 지워졌다고 한다

- **WHEN** 실패한 작업의 오류가 `VM was deleted`다
- **THEN** 목록에서 빠지고 "지난 24시간"에는 남는다

#### Scenario: VM이 목록에 없다

- **WHEN** 레이블 `target-kind`가 `vm`인 `vm-start`가 실패했고 그 VM이 목록에 없다
- **THEN** 목록에서 빠진다

#### Scenario: VM을 새로 만드는 작업이다

- **WHEN** `backup-restore`가 실패했고 대상 VM이 목록에 없다
- **THEN** 목록에 남는다(`backup-live-restore`·`vm-import`·`vm-clone`도 같다)

#### Scenario: VM 목록을 다 볼 수 없다

- **WHEN** VM 목록을 아직 읽지 못했거나 사용자가 폴더 안의 VM만 볼 수 있다
- **THEN** 목록에 없다는 까닭으로는 빼지 않는다

### Requirement: 남은 처음 설정은 할 일로 적는다

웹의 "지금 처리할 항목"은 설정을 바꿀 수 있는 사용자에게 끝나지 않은 처음 설정 단계 가운데 그 사용자가 할 수 있는 것마다 할 일 한 줄을 적되, 사용자가 처음
설정 도우미를 숨겼거나 홈에 첫 걸음 카드가 보이면 적지 않아야 한다(SHALL).

#### Scenario: 네 단계가 남았다

- **GIVEN** VM은 있고 풀·네트워크·백업 작업·알림 받을 곳이 없다
- **WHEN** 관리자가 홈을 연다
- **THEN** 할 일이 네 줄이고 풀 줄의 단추는 `/storage-pools?create=1&setup=pool`로 간다

#### Scenario: 도우미를 숨겼다

- **WHEN** 브라우저의 `opl.<사용자>.settings.setupGuide`가 `hidden`이다
- **THEN** 처음 설정 줄이 없다

#### Scenario: 새 클러스터다

- **WHEN** VM이 하나도 없고 사용자가 VM을 만들 수 있다
- **THEN** 목록에 처음 설정 줄이 없고 첫 걸음 카드가 남은 단계를 말한다

### Requirement: 라이선스 안내는 상태에 맞는 급으로 적는다

웹의 "지금 처리할 항목"은 라이선스 안내가 있으면 `/settings/license`로 가는 한 줄을 적고, 끝남·모자람·막힘은 위험, 앞으로 모자람은 주의, 나머지(키 없음·쓸 수
없는 키·곧 끝남)는 알림으로 두어야 한다(SHALL).

#### Scenario: 키가 없다

- **WHEN** `GET /license`의 `state`가 `none`이다
- **THEN** 라이선스 키가 없다는 줄과 `/settings/license` 단추가 있다

#### Scenario: 막혔다

- **WHEN** `state`가 `over_limit`이고 `join_blocked`가 참이다
- **THEN** 막혔다는 줄이 위험이다

#### Scenario: 60일 뒤에 끝난다

- **WHEN** `state`가 `active`이고 `ends_at`이 60일 뒤이며 `shortfalls`가 없다
- **THEN** 끝나는 날을 적은 줄이 알림이다

#### Scenario: 볼 수 있는 사용자와 자리

- **WHEN** 안내가 있는 클러스터의 홈을 두 사용자가 연다
- **THEN** 루트 `cluster.read`가 없는 사용자에게는 줄이 없고 `GET /license`도 부르지 않는다
- **AND** 있는 사용자에게는 같은 급 가운데 클러스터 전체에 걸린 줄들의 맨 뒤에 놓이고, "나중에"를 누르면 그 안내만 7일 숨는다(다른 안내로 바뀌면 다시 보인다)

### Requirement: "나중에"는 그 사용자의 그 줄을 7일 숨긴다

웹의 "지금 처리할 항목"은 경보가 아닌 줄에 "나중에" 단추를 두고, 누르면 그 줄을 그 사용자에게 7일 동안 숨겨야 한다(SHALL).

#### Scenario: 풀 만들기를 미룬다

- **WHEN** 사용자가 풀이 없다는 줄의 "나중에"를 누른다
- **THEN** 그 줄만 바로 사라지고 `opl.<사용자>.attention.snooze.setup:pool`에 7일 뒤의 시각을 적는다
- **AND** 같은 브라우저의 다른 사용자에게는 그대로 보인다

#### Scenario: 7일이 지났다

- **WHEN** 미룬 때부터 정확히 7일이 됐다
- **THEN** 줄이 다시 보인다

#### Scenario: 경보 줄

- **WHEN** 줄이 활성 경보다
- **THEN** "나중에" 단추가 없다

#### Scenario: 미룬 작업이 또 실패한다

- **WHEN** VM `web`의 `vm-start` 실패 줄을 미룬 다음 날 같은 작업이 새로 실패한다
- **THEN** 7일이 지나지 않았어도 줄이 다시 보인다

#### Scenario: 다시 미룬다

- **WHEN** 사용자의 이전 미루기 중 일부가 만료된 뒤 다른 줄에서 “나중에”를 누른다
- **THEN** 그 사용자의 만료된 미루기를 지우고 새 기한을 저장한다. 서버에 동기화한 기한은 같은 계정으로 다시 로그인하면 다른 브라우저에도 적용된다

### Requirement: 홈의 두 목록은 앞의 몇 줄만 먼저 보인다

웹의 "지금 처리할 항목"은 처음 4줄과 나머지를 펴는 단추를, "지난 24시간"은 처음 5줄과 같은 기간의 활동 화면으로 가는 링크를 보이고, 다 읽었는데 줄이 없으면
문제가 없다는 한 줄을 보여야 한다(SHALL).

#### Scenario: 처리할 것이 6개다

- **WHEN** 목록에 6줄이 있다
- **THEN** 4줄과 "2개 더 보기"를 보이고, 누르면 6줄과 "접기"가 된다

#### Scenario: 하루에 8건이 있었다

- **WHEN** 지난 24시간의 줄이 8개다
- **THEN** 최근 5줄과 "3건 더 — 활동에서 보기"를 보이고 링크는 `/activity?period=24h`다

#### Scenario: 작업 목록을 처음 읽는다

- **WHEN** `GET /tasks`의 답이 아직 없다
- **THEN** 두 목록은 "불러오는 중"이고 머리 배지는 "확인 중"이다

#### Scenario: 넣을 줄이 없다

- **WHEN** 작업·경보·보낸 알림 기록을 모두 읽었고 두 목록에 넣을 것이 없다
- **THEN** 하나는 "손볼 것이 없습니다.", 다른 하나는 "지난 24시간 동안 문제가 없었습니다."다
- **AND** 접속 이후를 골랐으면 뒤의 것은 "마지막 접속 이후 문제가 없었습니다."다

#### Scenario: 지난 24시간의 줄을 누른다

- **WHEN** 03:00에 실패한 작업의 줄과 경보의 줄이 있다
- **THEN** 작업 줄은 그 작업의 상세(`?task=<id>`)를 열고 경보 줄은 `/alerts`로 간다
- **AND** 줄에는 `03:00`만 보이고 날짜까지의 정확한 시각은 풍선에 있다(접속 이후를 골라도 같다)

### Requirement: 지난 24시간은 실패와 복구 작업을 새 것부터 적는다

웹의 "지난 24시간"은 창 안의 실패 작업과, 성공으로 끝난 `vm-ha-recover`·`bond-degraded`·`node-lease-lost` 작업을 새 것부터 적고, 같은 종류·대상의
작업이 뒤에 성공한 실패에는 복구 표시를 붙여야 한다(SHALL).

#### Scenario: 뒤에 성공한 실패

- **GIVEN** `db`의 `vm-backup`이 5시간 전에 실패하고 4시간 전에 성공했으며, 3시간 전에 `volume-create`가 실패했다
- **WHEN** 홈을 연다
- **THEN** `volume-create`, `vm-backup` 차례로 두 줄이고 `vm-backup`에만 "→ 복구"가 붙는다

#### Scenario: 스스로 남긴 기록

- **WHEN** 지난 하루에 `vm-ha-recover`, `bond-degraded`, `node-lease-lost`가 저마다 성공으로 끝났다
- **THEN** 세 줄이고 `vm-ha-recover`는 알림, 나머지는 주의다
- **AND** 아직 도는 `vm-ha-recover`는 적지 않는다

### Requirement: 지난 24시간은 경보의 울림과 풀림을 한 줄로 잇는다

웹의 "지난 24시간"은 `GET /alerts/history`의 기록에서 규칙 이름과 대상 이름이 같은 울림과 풀림을 복구 표시가 붙은 한 줄로 잇고 사건은 알림 한 줄로 적되,
여러 알림 대상으로 나간 같은 기록은 한 번만 적고 시험 보내기는 빼야 한다(SHALL).

#### Scenario: 두 알림 대상으로 보냈다

- **GIVEN** `node-offline`·`svc02`의 울림과 풀림이 1초 틈으로 두 번씩 기록됐고 시험 보내기도 하나 있다
- **WHEN** 홈을 연다
- **THEN** 울린 시각의 한 줄에 "→ 복구"가 붙고 시험 보내기는 없다

#### Scenario: 울림이 창 밖이다

- **WHEN** 창 안에 풀림 기록만 있다
- **THEN** 풀림 시각의 한 줄에 복구 표시가 붙는다

#### Scenario: 알림 대상이 없어 기록이 없다

- **WHEN** 1시간 전부터 울리는(`firing`) 풀 경보가 있고 보낸 기록이 없다
- **THEN** 그 경보가 한 줄로 보인다
- **AND** 창 안에 보낸 기록이 없고 창보다 먼저 울리기 시작한 경보는 적지 않는다

#### Scenario: 사건 조건의 규칙

- **WHEN** 같은 규칙·대상의 `event` 기록이 1시간 전에 0.5초 틈으로 두 번 있다
- **THEN** 복구 표시가 없는 알림 한 줄이다(60초 안에 되풀이된 것은 한 번으로 본다)

### Requirement: 앞 로그인을 알면 창을 마지막 접속 이후로 고를 수 있다

웹의 "지난 24시간"은 서버가 `previous_login_at`을 준 사용자에게만 "24시간 | 접속 이후" 고르기를 두고, 접속 이후를 고르면 그 로그인부터(7일보다 오래면 7일부터)
적으며 고른 것을 사용자마다 기억해야 한다(SHALL).

#### Scenario: 앞 로그인을 모른다

- **WHEN** 내 정보에 `previous_login_at`이 없다
- **THEN** 고르기가 없고 24시간보다 오래된 일은 보이지 않는다

#### Scenario: 40시간 전에 접속했다

- **GIVEN** 앞 로그인이 40시간 전이고 30시간 전에 `vm-start`가 실패했다
- **WHEN** "접속 이후"를 고른다
- **THEN** 제목이 "마지막 접속 이후"가 되고 그 실패가 보인다
- **AND** 알림 기록은 7일 치를 읽고 "활동 전체"는 `/activity?period=7d`로 간다
- **AND** `opl.<사용자>.home.recent.since`에 `login`을 적어 다음에도 그대로 연다

### Requirement: 활동은 작업·변경·요청을 한 시간줄로 보인다

웹의 활동 화면(`/activity`)은 작업, 설정 변경, 감사 로그의 요청을 한 표에 새 것부터 보이되, 감사 줄은 루트 `audit.read` 또는 `cluster.admin`을 가진 사용자에게만 읽어 보이고 이미 보이는
작업이나 변경을 만든 요청의 감사 줄은 빼야 한다(SHALL).

#### Scenario: 관리자가 연다

- **GIVEN** 30초 전 실패한 로그인, 1분 전 실패한 `vm-start`와 그것을 시작한 요청, 2분 전 VM 변경과 그것을 바꾼 요청이 있다
- **WHEN** 관리자가 `/activity`를 연다
- **THEN** 요청(로그인), 작업, 변경 차례로 세 줄이다
- **AND** 작업 줄은 실패의 까닭을, 줄마다 누가 했는지를 보인다

#### Scenario: 열어 둔 동안 새 일이 생긴다

- **WHEN** 활동을 열어 둔 동안 작업 하나가 시작되고 다른 사용자가 VM 설정을 바꾼다
- **THEN** 작업 줄은 곧바로 생긴다
- **AND** 변경과 요청은 되읽는 주기가 없어, 화면을 다시 열거나 기간을 바꾸면 보인다

#### Scenario: 감사 읽기 권한이 없다

- **WHEN** 추가 권한이 없는 `operator`가 연다
- **THEN** 요청 줄이 없고 종류 거르기에도 "요청"이 없다

#### Scenario: 감사 권한을 따로 받았다

- **WHEN** 전역 관리자가 아닌 사용자가 루트 `audit.read` 또는 `cluster.admin`을 받아 활동을 연다
- **THEN** 요청 필터가 보이고 감사 목록을 읽는다

### Requirement: 활동의 기간과 거르기는 주소에 남는다

웹의 활동 화면은 기간을 1시간·24시간·7일에서 고르게 하고(기본 24시간), 종류와 결과의 거르기와 기간을 주소의 `kind`·`result`·`period`에 두어야 한다(SHALL).

#### Scenario: 거른 주소로 연다

- **WHEN** `/activity?kind=change`를 연다
- **THEN** 변경 줄만 보인다

#### Scenario: 기간을 바꾼다

- **WHEN** 7일을 고른다
- **THEN** 주소에 `period=7d`가 붙고, 24시간으로 되돌리면 `period`가 빠진다

#### Scenario: 모르는 기간이다

- **WHEN** `/activity?period=30d`를 연다
- **THEN** 24시간으로 연다

#### Scenario: 결과로 거른다

- **WHEN** 대기 중인 작업, 도는 작업, 설정 변경이 있는데 결과를 "도는 중"으로 거른다
- **THEN** 두 작업만 보인다
- **AND** 설정 변경은 결과가 없어 어느 결과로 걸러도 빠진다

### Requirement: 활동의 줄은 원래 기록으로 이어진다

웹의 활동 화면은 줄을 누르면 옆 상세에 그 줄의 자세한 것과, 작업이면 작업 상세, 변경이면 그 리소스로 거른 변경 기록, 요청이면 감사 로그로 가는 단추를
보여야 한다(SHALL).

#### Scenario: 변경 줄

- **WHEN** 종류가 `vm`인 변경 줄을 누른다
- **THEN** 바뀐 칸의 요약과 `/history?kind=vm&key=<id>`로 가는 단추가 있다

#### Scenario: 요청 줄

- **WHEN** 실패한 로그인 줄을 누른다
- **THEN** 결과·누가·언제·어디서와 `/audit`으로 가는 단추가 있다

### Requirement: 활동 화면은 어디까지의 실패를 봤는지 적는다

웹의 활동 화면은 열려 있는 동안 작업 목록을 받을 때마다 그 목록에 있는 실패 작업의 가장 늦은 끝 시각을 계정별 화면 설정에 본 때로 적되, 이미 적은 때보다 앞으로
되돌리지 않아야 한다(SHALL).

#### Scenario: 거른 채 연다

- **GIVEN** 1분 전에 끝난 실패 작업이 있다
- **WHEN** `/activity?kind=change`를 연다
- **THEN** 작업 줄이 보이지 않아도 그 실패의 끝 시각을 `opl.seen.failedTasks`에 적고 사용자 설정 `seen.failedTasks`로 동기화한다
- **AND** 그 값으로 메뉴의 점을 켜고 끄는 것은 `web-shell`의 규칙이다

#### Scenario: 열어 둔 동안 또 실패한다

- **WHEN** 활동을 열어 둔 채 다른 작업이 실패로 끝난다
- **THEN** 본 때가 그 끝 시각으로 바뀐다

#### Scenario: 끝 시각이 없는 실패

- **WHEN** 실패한 작업에 `finished_at`이 없다
- **THEN** 본 때를 셈할 때 넣지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 상태 띠는 볼 수 있는 타일만 정한 차례로 놓는다 | `web/src/dashboard/HealthStrip.tsx::useClusterHealth` `web/src/dashboard/HealthStrip.tsx::Tile` `web/src/dashboard/HealthStrip.tsx::HealthStrip` | `web/src/pages/DashboardPage.test.tsx` `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 |
| 처음 읽지 못한 타일은 0이나 정상으로 보이지 않는다 | `web/src/dashboard/HealthStrip.tsx::useClusterHealth` `web/src/capacity/haVerdict.ts::haVerdict` | `web/src/pages/DashboardPage.test.tsx` `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 |
| 쿼럼 타일은 투표 멤버의 과반과 리더로 판정한다 | `web/src/dashboard/HealthStrip.tsx::quorumOf` `web/src/dashboard/HealthStrip.tsx::useClusterHealth` | `web/src/dashboard/ClusterDashboard.test.tsx` `web/src/pages/DashboardPage.test.tsx` | 시험 |
| 다시 읽지 못한 클러스터의 쿼럼과 리더는 모른다고 한다 | `web/src/dashboard/HealthStrip.tsx::useClusterHealth` `web/src/api/live.ts::useCluster` `web/src/capacity/api.ts::useHaReadiness` `web/src/physical/api.ts::useCapacity` `web/src/alerts/alerts.ts::useAlerts` `web/src/alerts/alerts.ts::useAlertHistory` `web/src/lib/useNow.ts::useNow` | `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 |
| 노드 타일은 유지보수와 뜻밖의 꺼짐을 가른다 | `web/src/dashboard/HealthStrip.tsx::useClusterHealth` `web/src/hardware/model.ts::isHardwareBad` | `web/src/dashboard/ClusterDashboard.test.tsx` `web/src/pages/DashboardPage.test.tsx` `web/src/dashboard/Home.test.tsx` | 시험 |
| 가상 머신 타일은 옮기는 중인 VM도 실행으로 센다 | `web/src/dashboard/HealthStrip.tsx::useClusterHealth` | `web/src/pages/DashboardPage.test.tsx` | 시험 |
| 경보 타일은 울리는 위험·경고만 센다 | `web/src/dashboard/HealthStrip.tsx::useClusterHealth` `web/src/tasks/center.ts::isRinging` | `web/src/pages/DashboardPage.test.tsx` `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 |
| 경보 타일은 보지 않은 것을 조용하다고 하지 않는다 | `web/src/dashboard/HealthStrip.tsx::useClusterHealth` `web/src/alerts/alerts.ts::useAlertRules` | `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 |
| 장애 대비 타일은 리더의 판정을 쉬운 말로 옮긴다 | `web/src/capacity/haVerdict.ts::haVerdict` `web/src/capacity/ReadinessChip.tsx::worstNode` `web/src/dashboard/HealthStrip.tsx::useClusterHealth` | `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 |
| 보호 타일은 일정과 하루 치 백업 결과를 함께 본다 | `web/src/dashboard/HealthStrip.tsx::useClusterHealth` | `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 |
| 저장소 타일은 디스크마다 한 번 센 사용률이다 | `web/src/dashboard/HealthStrip.tsx::useClusterHealth` `web/src/physical/disks.ts::clusterDisks` `web/src/components/UsageMeter.tsx::meterLevel` | — | 코드 |
| 머리 배지는 처리할 것 목록과 같은 것을 센다 | `web/src/dashboard/HealthStrip.tsx::HealthBadge` `web/src/dashboard/Attention.tsx::useAttentionItems` `web/src/pages/DashboardPage.tsx::Dashboard` | `web/src/pages/DashboardPage.test.tsx` `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 |
| 배지는 모른다고 하는 타일이 있으면 정상이라 하지 않는다 | `web/src/dashboard/HealthStrip.tsx::HealthBadge` | `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 |
| 처리할 것은 급한 차례로 한 목록에 모은다 | `web/src/dashboard/Attention.tsx::useAttentionItems` `web/src/dashboard/attentionItems.ts::orderItems` `web/src/alerts/severity.ts::severityTone` | `web/src/dashboard/attentionItems.test.ts` `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 |
| 같은 규칙의 경보는 한 줄로 묶는다 | `web/src/dashboard/attentionItems.ts::groupAlerts` `web/src/dashboard/attentionItems.ts::alertRuleTitle` `web/src/alerts/rules.ts::SDN_DEFAULTS` `web/src/alerts/alerts.ts::subjectName` `web/src/alerts/alerts.ts::subjectText` `web/src/dashboard/Recent24h.tsx::Recent24h` `web/src/dashboard/attentionItems.ts::runwayDays` `web/src/dashboard/Attention.tsx::useAttentionItems` `web/src/tasks/target.ts::alertHref` | `web/src/dashboard/attentionItems.test.ts` | 시험 |
| 실패 작업은 같은 일과 같은 원인으로 묶고 풀린 것은 뺀다 | `web/src/dashboard/attentionItems.ts::groupFailures` `web/src/dashboard/attentionItems.ts::bundleFailures` `web/src/dashboard/attentionItems.ts::shortReason` `web/src/dashboard/Recent24h.tsx::Recent24h` `web/src/dashboard/Attention.tsx::useAttentionItems` `web/src/tasks/target.ts::taskTarget` `web/src/tasks/failures/failure.ts::failureTitle` | `web/src/dashboard/attentionItems.test.ts` `web/src/pages/DashboardPage.test.tsx` | 시험 |
| 대상이 지워진 실패는 처리할 것에서 뺀다 | `web/src/dashboard/attentionItems.ts::targetGone` `web/src/dashboard/Attention.tsx::useAttentionItems` | `web/src/dashboard/attentionItems.test.ts` | 시험 |
| 남은 처음 설정은 할 일로 적는다 | `web/src/dashboard/Attention.tsx::useAttentionItems` `web/src/settings/SetupGuide.tsx::useSetupSteps` `web/src/dashboard/FirstSteps.tsx::useFirstStepsShown` | `web/src/dashboard/Home.test.tsx` | 시험 |
| 라이선스 안내는 상태에 맞는 급으로 적는다 | `web/src/dashboard/Attention.tsx::useAttentionItems` `web/src/settings/licenseNotice.ts::licenseNotice` `web/src/api/live.ts::useLicense` | — | 코드 |
| "나중에"는 그 사용자의 그 줄을 7일 숨긴다 | `web/src/dashboard/attentionItems.ts::snooze` `web/src/dashboard/attentionItems.ts::isSnoozed` `web/src/dashboard/Attention.tsx::Attention` `web/src/dashboard/Attention.tsx::useAttentionItems` `web/src/lib/prefs.ts::writeUserPref` `web/src/lib/prefsSync.ts::applyPrefs` `web/src/lib/prefsSync.ts::flushPrefs` | `web/src/dashboard/attentionItems.test.ts` `web/src/dashboard/Home.test.tsx` | 시험 |
| 홈의 두 목록은 앞의 몇 줄만 먼저 보인다 | `web/src/dashboard/Attention.tsx::Attention` `web/src/dashboard/Recent24h.tsx::Recent24h` | — | 코드 |
| 지난 24시간은 실패와 복구 작업을 새 것부터 적는다 | `web/src/dashboard/recent.ts::recentRows` `web/src/dashboard/Recent24h.tsx::Recent24h` | `web/src/dashboard/recent.test.ts` | 시험 |
| 지난 24시간은 경보의 울림과 풀림을 한 줄로 잇는다 | `web/src/dashboard/recent.ts::recentRows` `web/src/alerts/alerts.ts::useAlertHistory` | `web/src/dashboard/recent.test.ts` | 시험 |
| 앞 로그인을 알면 창을 마지막 접속 이후로 고를 수 있다 | `web/src/dashboard/Recent24h.tsx::Recent24h` | `web/src/dashboard/Recent24h.test.tsx` `web/src/dashboard/recent.test.ts` | 시험 |
| 활동은 작업·변경·요청을 한 시간줄로 보인다 | `web/src/activity/ActivityPage.tsx::ActivityPage` `web/src/history/api.ts::useTimeline` `web/src/layout/nav.ts::readsAudit` | `web/src/activity/ActivityPage.test.tsx` | 시험 |
| 활동의 기간과 거르기는 주소에 남는다 | `web/src/activity/ActivityPage.tsx::ActivityPage` `web/src/components/data-table/state.ts::useTableState` | `web/src/activity/ActivityPage.test.tsx` | 시험 |
| 활동의 줄은 원래 기록으로 이어진다 | `web/src/activity/ActivityPage.tsx::ActivityDetail` | — | 코드 |
| 활동 화면은 어디까지의 실패를 봤는지 적는다 | `web/src/activity/ActivityPage.tsx::ActivityPage` `web/src/layout/badges.ts::markFailuresSeen` `web/src/lib/prefsSync.ts::applyPrefs` `web/src/lib/prefsSync.ts::flushPrefs` | — | 코드 |

## 확인 메모

- **계보**:
  - 계획 110(설계 `docs/superpowers/specs/2026-12-16-ux-redesign-design.md` D1·D5)이 한 목록 "지금 볼 것"과 활동 화면을 만들었다. 계획 115(설계
    `docs/superpowers/specs/2026-12-17-operator-experience-design.md` §1)가 머리 배지와 목록이 같은 것을 세게 하고, 상태 띠를 한 줄로 줄이고, 저장소 타일과
    "지난 24시간"을 더했다. "접속 이후"는 2026-12-19에, 활동 화면이 본 때를 적는 것은 2026-12-21에 붙었다.
  - 상태 띠 자체는 계획 80의 홈을 클러스터 대시보드로 고친 것(설계 `docs/superpowers/specs/2026-11-30-ui-renewal-design.md` §3)이고, 하드웨어 칩은 계획 82, 실패 작업
    링크와 `/nodes` 링크는 계획 85, `node-lease-lost`는 계획 117, 라이선스 안내는 계획 119, 경보 줄의 이름과 묶기는 계획 120이다. 82·85는 코드 주석과 커밋 제목으로만
    짚었고 계획 문서를 읽지 않았다.
  - 계획 178-1의 부하 분산 경보 두 종류를 포함해 추천 SDN 규칙의 제목을 두 목록에 적용했다. 저장소의 `attentionItems.test.ts`는 `sdn-lb-no-members` 한 건을 확인한다. 이전 증분의 별도 함수 시험에서는 `SDN_DEFAULTS` 열 이름 모두에서 한국어가 나오고 조건을 생략해도 같은 제목인지 확인했다.
- **실기 확인**: 계획 110은 홈과 활동을 실험실에 배포해 사진으로 확인했다고 적었다. 계획 115의 문서에는 실험실 기록이 없지만, 확인하지 못했다고 밝힌 동작도 찾지 못해
  "(실기 미확인)"을 붙이지 않았다.
- **문서와 코드의 차이**:
  - `docs/guide/web-ui.md` 활동 절과 `web/src/activity/ActivityPage.tsx`의 주석 — 같은 요청이 남긴 작업·변경·감사는 한 줄이다 — 빼는 것은 감사 줄뿐이다. 한 요청이 작업과
    변경을 함께 남기면 작업 줄과 변경 줄이 따로 나온다.
  - 설계 `2026-12-17-operator-experience-design.md` §1 — 용량 여유 일수와 인증서·구독 만료가 상태 띠의 해당 칸에 경고로 나타난다 — 상태 띠에 그런 칸이 없고 저장소 타일은 사용률만
    본다. 용량과 인증서는 기본 경보 규칙이 울릴 때 경보 타일의 수와 "지금 처리할 항목"의 경보 줄로, 라이선스는 그 목록의 줄로만 나온다(안내서는 용량을 코드대로 적었다).
  - 설계 `2026-12-16-ux-redesign-design.md` D1 — 비었을 때 "마지막 확인 hh:mm"을 함께 보인다 — 시각이 없다.
  - `docs/guide/web-ui.md` 화면 개편 절의 "지금 볼 것" — 줄마다 "나중에"가 있다 — 경보 줄에는 없다(같은 문서의 홈 절은 맞다).
  - `docs/guide/web-ui.md` 홈 절의 상태 띠 — 읽지 못한 타일은 오류 글이고 중립이다 — 경보 타일은 "—"이고, 지난 24시간의 실패 작업이 있으면 주의다.
  - `docs/guide/web-ui.md` 홈 절의 "지금 처리할 항목" — 원문 오류 전체가 줄의 풍선에도 있다 — 풍선은 제목과 짧은 원인뿐이고 원문은 작업 상세에만 있다(시험
    `web/src/pages/DashboardPage.test.tsx`가 풍선의 글을 단언한다).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 상태 띠는 볼 수 있는 타일만…: 타일의 차례, "백업을 읽을 수 없다", 누른 자리가 실제로 어디로 흐르는지(시험은 링크의 수와 주소만 본다).
  - 처음 읽지 못한 타일은…: "경보를 읽지 못했다"와 "경보를 읽지 못했는데 실패 작업이 있다".
  - 쿼럼 타일은…: 과반을 잃었을 때 타일이 위험이 되는 것(시험은 셈 `quorumOf`만 본다).
  - 다시 읽지 못한 클러스터의…: "홈을 열어 둔다"에서 `GET /cluster`의 10초 말고 나머지 주기.
  - 노드 타일은…: 위트니스를 빼는 것, 하드웨어 `critical`이면 위험, `warning`이면 주의가 되는 것(시험은 칩의 글과 링크만 본다), 이상 노드가 둘 이상일 때의 `/nodes`.
  - 경보 타일은 울리는…: "실패한 작업".
  - 경보 타일은 보지 않은…: "규칙 꺼짐"인 채 주의가 되는 것, "규칙을 읽을 수 없는 사용자", 경보를 모르는 노드(`unsupported`), 답하지 않은 노드가 있을 때 타일의 급.
  - 장애 대비 타일은…: `degraded`의 주의.
  - 보호 타일은…: "VM도 일정도 없다".
  - 머리 배지는…: "폴더 사용자"(배지가 없는 것).
  - 배지는 모른다고 하는…: "할 일과 알림만 남았다"의 줄 수.
  - 처리할 것은…: 타일·경보·작업마다 어떤 영향 값을 주는지(시험은 값이 주어진 뒤의 차례만 본다), "알림 급의 경보 하나".
  - 같은 규칙의 경보는…: 추천 규칙 12개 전체와 두 목록의 표시, 대상에서 종류를 빼는 경우와 포트·부품 표기, 묶은 줄의 글과 급과 `/alerts` 단추, "한 대상에서만 울린다", "약 12일 남음"의 글(시험은 묶음과 날수만 본다).
  - 실패 작업은…: "여러 대상이…"의 줄 글, "실패 코드가 있다", 수량으로 시작하는 절을 두 목록 모두에서 보이는지 여부(짧은 원인 자체는 시험이 본다).
  - 대상이 지워진 실패는…: 지난 24시간에 남는 것, 폴더 사용자(시험은 VM 목록이 없는 때만 본다). `vm-clone` 등 나머지 세 종류.
  - 남은 처음 설정은…: "새 클러스터다"의 목록 쪽(시험은 첫 걸음 카드 안의 한 줄만 본다).
  - "나중에"는…: "경보 줄", "미룬 작업이 또 실패한다".
  - 앞 로그인을 알면…: 7일보다 오랜 접속을 7일에서 자르는 것.
  - 활동은…: "관리자가 아니다"(시험은 `?kind=change`로 열어, 요청 줄이 없는 것도 거르기에 "요청"이 없는 것도 단언하지 않는다), "열어 둔 동안 새 일이 생긴다".
  - 활동의 기간과…: 24시간으로 되돌릴 때와 모르는 기간, "결과로 거른다".
- **근거가 `코드`인데 일부만 보는 시험이 있는 것**: 라이선스 줄은 `none`일 때의 글과 링크만(`web/src/pages/DashboardPage.test.tsx`), 두 목록의 줄 수는 "n개 더 보기" 단추가 있는
  것만(`web/src/dashboard/Home.test.tsx`), 본 때는 `markFailuresSeen`을 직접 불러 점이 꺼지는 것만(`web/src/layout/AppLayout.test.tsx`), 저장소 타일은 80·95 문턱의 셈만
  (`web/src/components/UsageMeter.test.tsx`) 단언한다.
- **다루지 않는 것**:
  - 노드의 판이 섞였다는 경고 — `version-compat`(홈에서는 상태 띠의 타일 줄 바로 아래에 놓인다)
  - 메뉴의 점이 켜지고 꺼지는 조건과 화면 탭 — `web-shell`(이 스펙은 활동 화면이 본 때를 적는 것까지만 갖는다)
  - 경보의 상태와 `GET /alerts`·`GET /alerts/history`의 권한·한도 — `alerts`, 기본 안전 규칙 — `alert-defaults`, 경보 규칙 — `alert-rules`
  - Task의 상태·보관·작업 화면, 머리줄 종과 알림 센터 — `tasks`, 실패의 원인 찾기 — `diagnose`
  - 감사 항목과 그 말 — `audit-log`·`audit-recording`, 변경 기록과 되돌리기 — `config-history`
  - 백업 의심 판정과 오탐 표시 — `backup-suspicion`, 백업 검증 — `backups`, 백업 작업 — `backup-jobs`
  - 노드 장애 대비의 판정 — `capacity`, HA 복구 — `ha-recovery`, 리스 끊김 기록 — `ha-flap`, 하드웨어 단계 — `hardware-health`, 유지보수 — `node-maintenance`
  - 라이선스 상태와 90일 규칙 — `license`, `previous_login_at` — `login-sessions`
  - 처음 설정 도우미와 숨기기 — `settings-ui`. 홈의 배치·머리 줄의 나머지·첫 걸음 카드·활성 경보와 최근 작업 카드 — `home-dashboard`, 자원 카드 — `home-usage`,
    표의 찾기·정렬·쪽·옆 상세의 틀 — `data-table`
- **남은 의문**(별도 표시가 없으면 코드로만 확인, 재현하지 않음):
  - `Q-1969` — `alerts`의 SDN 추천 이름과 실제 조건이 다를 때의 제목 문제는 두 목록에 해당한다. 별도 시험에서 `sdn-lb-no-members`의 조건을 `node_metric`으로 줘도 부하 분산기 경보 제목이 나왔다. 근거는 `web/src/dashboard/attentionItems.ts::alertRuleTitle`이다.
  - `Q-1970` 결함 의심 — "지금 처리할 항목"에서 노드별 로컬 풀 경보의 구분이 사라진다. 별도 함수 시험에서 같은 규칙으로 묶인 `pool/local@n1`과 `pool/local@n2`의 대상 이름이 둘 다 `local`이었다. 한 건의 제목과 묶음의 까닭 모두 이 이름을 쓴다. 서버는 로컬 풀을 노드마다 평가하고 경보 목록에는 노드가 남는다. 근거는 `crates/orbivisor-api/src/alerts/engine.rs::observe`, `web/src/dashboard/Attention.tsx::useAttentionItems`, `web/src/alerts/alerts.ts::subjectName`이다.
  - 이미 대장에 있는 것: `Q-843` — 활동과 메뉴 모두 `readsAudit`를 사용한다. 루트 grant가 있는 계정의 실제 브라우저 동작은 별도 확인이 필요하다. `Q-1480` — 경보 응답의 답하지 않은 노드를
    권한으로 거르지 않아, 루트 권한이 없는 사용자의 경보 타일에도 그 수가 보인다(이름은 나오지 않는다).
  - 결함 의심: 활동 화면이 잘리거나 빠진 기록을 알리지 않는다. 지금 동작 — 변경은 첫 쪽 100줄만 읽고 더 읽는 길이 없다. 감사는 `limit`을 주지 않아 서버 기본 200줄이고 답의
    `truncated`·`unreachable`·`disabled`를 버린다. 작업과 변경이 함께 실패할 때만 오류를 보여, 한쪽이나 감사만 실패하면 그 줄이 말없이 빠진다. 끝난 작업은 1000개까지만 남아
    (`tasks`) 바쁜 클러스터의 7일은 말없이 짧다. 의심하는 까닭 — 변경 기록 화면은 이어 읽고 감사 화면은 빠진 것을 알린다. `Q-816`과 같은 갈래다. 앵커 —
    `web/src/activity/ActivityPage.tsx::ActivityPage`, `web/src/history/api.ts::useTimeline`, `crates/orbivisor-api/src/audit.rs::DEFAULT_LIMIT`
  - 결함 의심: "지난 24시간"이 경보 기록을 읽지 못해도 문제가 없었다고 한다. 지금 동작 — 보낸 알림 기록이나 활성 경보를 아직 받지 못했거나 읽기가 실패하면 빈 것으로 세고, 답의
    `unreachable`·`unsupported`·`truncated`(500줄)도 보지 않는다. 다른 줄이 없으면 "지난 24시간 동안 문제가 없었습니다."가 나온다. 의심하는 까닭 — 같은 화면의 상태 띠와 머리 배지는 같은
    사정을 "일부 알 수 없음"으로 말한다. 앵커 — `web/src/dashboard/Recent24h.tsx::Recent24h`, `web/src/alerts/alerts.ts::useAlertHistory`
  - 결함 의심: "지금 처리할 항목"이 경보를 읽지 못해도 손볼 것이 없다고 한다. 지금 동작 — 처음부터 `GET /alerts`가 실패하면 경보 줄 없이 목록을 만들고, 답하지 않은 노드가 있어도 말하지
    않는다. 다른 줄이 없으면 "손볼 것이 없습니다."가 나온다. 의심하는 까닭 — 같은 때 머리 배지는 "일부 알 수 없음"이라 두 곳이 같은 것을 말하게 한 계획 115와 어긋난다.
    앵커 — `web/src/dashboard/Attention.tsx::useAttentionItems`, `web/src/dashboard/HealthStrip.tsx::HealthBadge`
  - 결함 의심: 경보·저장소 타일이 다시 읽지 못해도 옛 값을 지금 값처럼 보인다. 지금 동작 — 한 번 받은 뒤 `GET /alerts`나 `GET /capacity`가 실패하면 옛 수와 색이 남고 모른다는 표시가
    없다. 그때 경보가 0이었으면 배지도 "정상"일 수 있다. 의심하는 까닭 — 같은 띠의 쿼럼과 장애 대비 타일은 같은 때 모름이나 오류로 바뀌고, `/cluster`의 시험이 실패 뒤 옛 답이 남는 것을
    전제로 그 표시를 단언한다. 앵커 — `web/src/dashboard/HealthStrip.tsx::useClusterHealth`, `web/src/capacity/haVerdict.ts::haVerdict`
  - 결함 의심: 작업 목록을 읽지 못한 것을 홈이 알리지 않고 위험까지 가린다. 지금 동작 — 작업 목록이 없으면 경보 타일은 실패 작업을 0으로 세어 울리는 경보가 없을 때 정상이고, 두 목록은
    오류 없이 "불러오는 중"에, 머리 배지는 "확인 중"에 머문다. 쿼럼을 잃었거나 `critical` 경보가 울려도 배지는 "확인 중"이다. 의심하는 까닭 — 배지의 시험은 다른 타일을 읽는 중에도 위험
    경보면 배지가 위험이어야 한다고 단언하고, 다른 타일은 실패를 오류로 보인다. 앵커 — `web/src/dashboard/HealthStrip.tsx::useClusterHealth`,
    `web/src/dashboard/HealthStrip.tsx::HealthBadge`, `web/src/dashboard/Attention.tsx::useAttentionItems`, `web/src/dashboard/Recent24h.tsx::Recent24h`
  - 결함 의심: 미룬 상태 타일 줄이 더 나빠지거나 새 문제가 생겨도 7일 동안 숨는다. 지금 동작 — 줄의 열쇠가 타일 이름과 값뿐이고 급과 까닭이 없다. 유지보수라 주의인 "1 / 2 정상"을 미룬 뒤
    유지보수가 풀리고 그 노드가 꺼지면 위험인데 값이 같아 숨는다. 하드웨어가 `warning`에서 `critical`이 되거나, 백업 실패로 미룬 보호 줄(값은 켜진 일정 수)에 의심 백업이나 검증 실패가
    더해져도 같다. 의심하는 까닭 — 열쇠의 주석은 같은 일이 새로 생기면 바뀌게 짓는다고 했다. 앵커 — `web/src/dashboard/Attention.tsx::useAttentionItems`,
    `web/src/dashboard/attentionItems.ts::AttentionItem`
  - 결함 의심: 타일이 위험·주의인데 머리 배지가 "정상"이고 풍선은 상태 타일이 모두 정상이라고 한다. 지금 동작 — 배지는 목록의 줄과 모르는 타일만 보고 타일의 급은 보지 않는다. 실패한 작업이
    뒤에 성공했거나 대상이 지워지면 목록에서는 빠지지만 경보 타일은 24시간 동안 주의이고, 나쁜 타일의 줄을 모두 미뤘을 때도 같다. 의심하는 까닭 — 배지가 목록과 같은 것을 세는 것은 설계대로지만
    풍선의 말은 사실과 다르다. 앵커 — `web/src/dashboard/HealthStrip.tsx::HealthBadge`, `web/src/dashboard/HealthStrip.tsx::useClusterHealth`
  - 결함 의심: 다시 실패한 작업의 수에 이미 풀린 실패까지 센다. 지금 동작 — 3시간 전 실패, 2시간 전 성공, 1시간 전 실패면 "2번 실패"라고 한다. 새 것부터 보다가 성공을 만났을 때 이미
    묶음이 있으면 그 앞의 실패를 막지 않는다. 의심하는 까닭 — 바로 위 주석은 성공보다 앞선 실패는 이미 풀렸다고 하고, 시험은 성공이 가장 새것인 때와 성공 뒤의 실패 하나만 본다. 앵커 —
    `web/src/dashboard/attentionItems.ts::groupFailures`
  - 결함 의심: 며칠째 울리는 경보가 되풀이 알림 때문에 새로 울린 일로 나온다. 지금 동작 — 되풀이 알림(기본 4시간마다)도 `firing`으로 기록되고 "지난 24시간"은 처음 것과 가르지 않아, 알림
    대상이 있는 규칙이면 창 안의 첫 되풀이 시각에 울린 것처럼 한 줄이 나온다. 의심하는 까닭 — 기록이 없는 활성 경보는 창 안에 시작한 것만 넣고, 안내서도 창 안에 울리기 시작한 것이라고 한다.
    앵커 — `web/src/dashboard/recent.ts::recentRows`, `crates/orbivisor-api/src/alerts/engine.rs::notice_state`
  - `Q-1856` 결함 의심 — "지난 24시간"이 대상의 이름만으로 경보를 이어 한 일을 나누거나 두 일을 합친다. 지금 동작 — 보낸 기록의 대상은 `노드/포트`인데 활성 경보는 노드 이름만 써서, 아직 울리는
    `node_link_down`·`bond_degraded`·하드웨어 부품 경보는 두 줄이고 기록의 줄은 `critical`이어도 주의 색이다. 거꾸로 로컬 풀 경보는 노드마다 따로 울리는데 기록의 이름이 같아 한 줄이 되고, 한쪽이
    풀리면 그 줄에 "→ 복구"가 붙는다. 다른 쪽이 여전히 활성이고 창 안에서 시작했으면 그 경보가 별도 줄로 다시 나온다. 별도 함수 시험에서 포트 하나의 두 줄, 로컬 풀 두 건의 한 줄과 한쪽 해제 뒤의 두 줄을 확인했다. 의심하는 까닭 — 시험은 이름이 같은 한 경보가 한 번만 나오는 것을 단언하고, 활성 경보의 대상에는 노드와 포트가 있다. 앵커 —
    `web/src/dashboard/recent.ts::recentRows`, `crates/orbivisor-types/src/alert.rs::label`
  - 결함 의심: "지난 24시간"이 아직 울리지 않은 경보도 울린 일로 적는다. 지금 동작 — `for_secs`를 기다리는 `pending` 경보도 활성 경보에서 그대로 넣는다. 의심하는 까닭 — 주석과 안내서는
    아직 울리는 경보라고 하고, `Q-1705`와 같은 갈래다. "지금 처리할 항목"도 `pending`을 넣지만, 그쪽 글은 "활성 경보"이고 한 건짜리 줄은 단계를 적는다. 앵커 —
    `web/src/dashboard/recent.ts::recentRows`
  - 의문: 가상 머신·저장소 줄은 거꾸로 "나중에"가 곧 풀린다. 열쇠에 든 값이 실행 수와 사용률이라 VM 하나를 켜거나 끄거나 사용률이 1 % 바뀌면 7일 전에도 새 줄이 된다. 어디까지를 새 일로 볼지
    적은 글을 찾지 못했다. 앵커 — `web/src/dashboard/Attention.tsx::useAttentionItems`
  - 의문: 하루 넘게 돌다 실패한 작업이 홈의 두 목록과 활동의 24시간에 없다. 경보 타일은 끝난 시각으로 24시간을 재어 "실패 작업 1"이라 하는데, 두 목록과 활동은 만든 시각(id)으로 잰다.
    같은 24시간이라고 적힌 자리들이 다른 것을 센다. 앵커 — `web/src/dashboard/attentionItems.ts::groupFailures`, `web/src/dashboard/recent.ts::recentRows`,
    `web/src/activity/ActivityPage.tsx::ActivityPage`
  - 의문: 다시 해서 성공한 복원이나 볼륨 만들기가 한 목록에서만 풀린다. "지금 처리할 항목"은 대상의 이름으로, "지난 24시간"은 대상 id로 같은 일을 가리는데, 이 작업들은 할 때마다 새 id를
    만든다. 앞의 목록에서는 빠지고 뒤의 목록에는 "→ 복구"가 붙지 않는다. 앵커 — `web/src/dashboard/Attention.tsx::useAttentionItems`, `web/src/dashboard/recent.ts::recentRows`,
    `web/src/tasks/target.ts::taskTarget`
  - 의문: 무음을 켠 경보도 "지금 처리할 항목"과 배지를 물들이고 무음 표시가 없다. 경보 목록은 무음의 이름을 붙인다. API 문서는 경보가 화면에 그대로 보인다고만 해서, 홈에서도 급하게 보이는 것이
    뜻한 것인지 알 수 없다. 앵커 — `web/src/dashboard/Attention.tsx::useAttentionItems`, `web/src/alerts/AlertList.tsx::AlertList`
  - 의문: 가상 머신 타일은 템플릿을 전체와 정지에 세고, 켜는 중·끄는 중인 VM은 전체에만 센다. 같은 홈의 자원 카드는 템플릿을 할당에서 뺀다(`home-usage`에도 같은 갈래의 의문이 있다). 앵커 —
    `web/src/dashboard/HealthStrip.tsx::useClusterHealth`, `web/src/dashboard/ResourcesWidget.tsx::ResourcesWidget`
- **이번 증분** — `web/src/alerts/rules.ts::SDN_DEFAULTS`에 인증서 만료와 서버 오류가 보태져 추천 이름은 열두 개다. 제목은 계속 `web/src/dashboard/attentionItems.ts::alertRuleTitle`이 이름으로 찾는다.
- **제목 재검증** — [별도 시험](../../reviews/93aabc94/reproduction.md)에서 추천 이름 12개 모두 한국어로 보이고 다른 조건이 같은 이름을 써도 이름에 따른 제목을 돌려줬다.
