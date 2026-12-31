# alert-rule-builder

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 observe · 계보 계획 82, 120, 178, 181, 182, 183, 184, 185, 189, 193, 194, 199, 195 · 안내서 `docs/guide/cluster.md#여러-조건-규칙조건-트리`

## Purpose

경보 규칙을 저장하기 전에 적고 시험하는 도구다. 조건 트리와 서로 바뀌는 식 언어, 규칙을 저장하지 않고 지금 값으로 평가하는 미리 보기(API와
CLI), 서버가 받을 규칙만 만들게 하는 웹 규칙 작성기(`/alerts/rules/-new`)로 이뤄진다. 운영자가 새 규칙이 지금 어디에서 울릴지 확인하고 만드는 데
쓴다.

## Requirements

### Requirement: 미리 보기는 저장하지 않고 지금 값으로 평가한다

API는 `POST /alert-rules/-preview`를 받으면 루트의 `alert.read`와 형식만 확인하고 지속 시간을 뗀 규칙을 지금 값으로 평가해, 호출한 사용자가
`alert.read`로 볼 수 있는 대상마다 `truth`, `matched`, 트리 모양의 `tree`를 참·모름·거짓 차례로 200에 담고 규칙을 저장하지 않아야 한다(SHALL).

#### Scenario: S3 조건 트리를 계산한다

- **WHEN** S3 중단과 게이트웨이 중단 또는 버킷의 한도·기한 조건이 트리의 말단이다
- **THEN** 각 조건은 일반 규칙과 같은 평가 함수를 호출하고 대상별 판정을 조합한다. 조회 실패는 미확인으로 전달한다

#### Scenario: 노드 규칙의 미리 보기

- **GIVEN** 노드의 CPU가 95, 메모리가 50이다
- **WHEN** viewer가 CPU 90 초과 300초와 `not` 메모리 80 초과를 묶은 규칙을 미리 본다
- **THEN** 200이고 `evaluator`는 `node`, 그 노드의 `truth`는 `true`, `tree.of[0]`의 값은 95와 문턱 90이다
- **AND** `notes[0].code`는 `durations_not_checked`이고 저장된 규칙은 없다

#### Scenario: 형식이 틀린 규칙

- **WHEN** `not` 하나에 `node_offline`을 넣은 규칙을 미리 본다
- **THEN** 400이다

#### Scenario: 울리고 있는 규칙

- **GIVEN** 본문과 똑같은 spec으로 저장된 규칙의 경보가 이어지고 있다
- **WHEN** 그 spec을 미리 본다
- **THEN** 그 대상에 조건이 참이 된 뒤 지난 밀리초가 `active_ms`로 붙는다(아직 `pending`인 경보에도 붙는다)

#### Scenario: 유지보수 노드

- **GIVEN** 노드 `node-m`이 유지보수 중이다
- **WHEN** `node_metric` 규칙을 미리 본다
- **THEN** `subjects`에 `node-m`이 없다

### Requirement: 미리 보기는 평가 자리마다 정한 곳에서 묻는다

API는 노드 자리 규칙이면 받은 노드는 바로 평가하고 위트니스가 아닌 다른 노드마다(`nodes`로 좁혀도 모두) `rule-builder`를 모르는 노드는
`unsupported`에, 그 밖에 꺼졌거나 3초 안에 답하지 않은 노드는 `unreachable`에 적으며, 리더 자리 규칙이면 받은 노드의 Raft 사본으로 평가해야 한다(SHALL).

#### Scenario: 옛 노드와 꺼진 노드

- **GIVEN** `rule-builder`를 모르는 노드 `old1`과 꺼진 노드 `off1`이 있다
- **WHEN** `node_metric`이 든 규칙을 미리 본다
- **THEN** 200이고 `unsupported`는 `["old1"]`, `unreachable`은 `["off1"]`이다

#### Scenario: 리더 자리 규칙

- **WHEN** `node_offline` 규칙을 미리 본다
- **THEN** `evaluator`는 `leader`이고 꺼진 노드의 `truth`는 `true`, 나머지 노드는 `false`다

#### Scenario: 리더 메모리에만 있는 값

- **GIVEN** 받은 노드가 리더가 아니다
- **WHEN** SDN 조건이 든 규칙을 미리 본다
- **THEN** `notes`에 `sdn_on_leader`가 있다
- **AND** `node_power_off`가 든 규칙은 어느 노드가 받든 `power_on_leader`가 있고 꺼진 노드는 `unknown`이다

#### Scenario: 부하 분산기 상태와 건강 관찰을 구분한다

- **GIVEN** SDN이 준비되어 중앙이 있고 `front`에는 건강 검사가 있는 NIC 멤버와 켜진 자동 확장, 저장된 `capped_since`가 있다
- **WHEN** 리더가 아닌 노드에서 `sdn_lb_no_members`와 `sdn_lb_autoscale_max`를 각각 미리 본다
- **THEN** 두 응답 모두 `sdn_on_leader`를 알리며 `front`의 `truth`는 관찰이 필요한 앞 조건에서 `unknown`, 저장된 상태로 판단하는 뒤 조건에서 `true`다

#### Scenario: 꺼진 옛 노드

- **GIVEN** `rule-builder`를 모르는 노드 `old1`이 꺼져 있다
- **WHEN** `node_metric` 규칙을 미리 본다
- **THEN** `old1`은 `unsupported`에만 있다

#### Scenario: 상태를 읽지 못하는 노드

- **GIVEN** 노드 자리 규칙을 받은 노드가 자기 클러스터 상태를 읽지 못한다
- **WHEN** 그 규칙을 미리 본다
- **THEN** `notes`에 `node_state_unreadable`이 있고 그 노드의 대상은 없다

### Requirement: 미리 보기는 사용자와 대상 수로 묶는다

API는 한 사용자의 미리 보기를 받은 노드마다 5초에 한 번만 받아 더 잦으면 `Retry-After`를 단 429 `preview_rate_limited`로 거절하고, 답의
대상을 200개까지만 담고 넘으면 `truncated`를 true로 적어야 한다(SHALL).

#### Scenario: 이어 두 번

- **WHEN** 같은 사용자가 미리 보기를 바로 다시 부른다
- **THEN** 429 `preview_rate_limited`이고 `Retry-After`가 있다
- **AND** 다른 사용자의 첫 미리 보기는 200이다

#### Scenario: 많은 대상

- **WHEN** 볼 수 있는 대상이 250개다
- **THEN** 참인 것부터 200개를 담고 `truncated`는 true다

### Requirement: 식 언어는 조건 트리와 서로 바뀐다

CLI와 웹의 파서, API와 웹의 출력기는 같은 식 언어를 써서 지표 잎을 `node.cpu > 90`, VM 규칙의 호스트 잎을 `host.cpu > 80`, 풀을 `pool.usage > 85`,
하드웨어 잎을 `hw.` 꼴로, 그 밖의 잎을 조건 이름과 칸으로, 묶음을 `and`·`or`·`not`과 괄호로, 시간을 `for`와 `within`으로 주고받고 틀린 식은
글자 위치와 함께 거절해야 한다(SHALL).

#### Scenario: 식을 트리로

- **WHEN** `node.cpu > 90 for 5m and (node.mem_percent > 95 or node_link_down)`을 읽는다
- **THEN** `all` 아래에 `for_secs` 300인 CPU 잎과 `any` 묶음이 된다

#### Scenario: 부하 분산기 조건 둘을 식으로 묶는다

- **WHEN** `sdn_lb_no_members or sdn_lb_autoscale_max`를 읽는다
- **THEN** `any` 아래에 입력 순서대로 두 잎이 있고 웹에서 다시 식으로 바꾸면 원래 글이 나온다

#### Scenario: 같은 시험 표

- **WHEN** 공유 시험 표의 모든 식을 서버 쪽과 웹의 출력기·파서에 넣는다
- **THEN** 둘 다 같은 트리와 같은 글을 낸다

#### Scenario: 틀린 식

- **WHEN** `node.cpu >`를 읽는다
- **THEN** `at column`으로 시작하는 위치와 까닭으로 거절한다

#### Scenario: 단위

- **WHEN** `node.power_w > 1.5kW`, `vm.mem_rss > 4GiB`, `node.net_rx > 1MiB/s`, `node.cpu>90%`를 읽는다
- **THEN** 문턱은 차례로 1500, 4096, 1048576, 90이다
- **AND** `node.cpu > 5GiB`는 `unit "GiB" does not fit cpu`로 거절한다

#### Scenario: 묶는 차례와 제약

- **WHEN** `node.cpu > 1 or node.cpu > 2 and not node.cpu > 3`을 읽는다
- **THEN** `node.cpu > 1 or (node.cpu > 2 and not node.cpu > 3)`과 같다
- **AND** `pool.usage < 5`는 `pool.usage only takes >`로, 묶음 없이 쓴 `host.cpu > 80`은 `host. and within need an and/or group around them`으로
  거절한다

### Requirement: CLI는 규칙을 식으로 보이고 저장하지 않고 미리 본다

CLI는 `alert rule list`의 조건 열에 서버가 준 식을 보이고, `alert rule preview`에서 저장된 규칙 이름, `--when`, 조건 인자, `-f` 가운데 하나의
spec을 `POST /alert-rules/-preview`로 물어 대상·결과·맞은 조건을 표로, 덧말과 답하지 않은 노드를 표준 오류로 보여야 한다(SHALL).

#### Scenario: 식으로 미리 보기

- **GIVEN** 노드 하나가 미리 보기에 답하지 않는다
- **WHEN** `alert rule preview --when 'node.cpu > 90 for 5m and node.mem_percent > 95' --node svc01`을 부른다
- **THEN** `nodes`가 `["svc01"]`인 규칙을 한 번 묻고, 표에 `node/svc01`과 결과, 표준 오류에 `note:`와 `warning: no answer from:` 줄이 나온다

#### Scenario: 목록의 조건 열

- **GIVEN** `status.expression`이 `node.cpu > 90 and node.mem_percent > 95`인 규칙이 있다
- **WHEN** `alert rule list`를 부른다
- **THEN** 그 규칙의 조건 열에 이 식이 그대로 나온다

### Requirement: 웹 규칙 빌더는 서버가 받을 트리만 만들게 한다

웹 규칙 작성기는 모든 노드가 `rule-builder`를 알릴 때만 조건 더하기와 간단 폼의 템플릿을 열고, 이 규칙의 대상이나 평가 자리와 섞을 수 없는 조건과
`hardware-health`를 모르는 노드가 있을 때의 하드웨어 조건을 고르지 못하게 하며, 서버의 400 경로를 그 조건 블록에 붙여야 한다(SHALL).

#### Scenario: CephFS 풀 조건의 식과 선택 목록

- **WHEN** `ceph_fs_down` 또는 `ceph_fs_no_standby`를 식으로 읽어 되쓴다
- **THEN** 풀 조건으로 보존하고 노드 선택은 받지 않는다
- **AND** 이 둘은 `OTHER_KINDS`에 속해 `TREE_KINDS`로 만드는 트리의 추가 목록에는 나오지 않는다

#### Scenario: 영역 인증서와 SCIM 토큰 만료

- **WHEN** `realm_credential_expiring`을 고른다
- **THEN** 리더가 영역별로 평가하는 조건을 30일로 채우고 VM·노드 필터를 붙이지 않는다. 이 조건만 남겨도 블록 편집기를 유지한다
- **AND** 일수 입력란은 1 이상인 정수를 허용한다. 서버는 365일을 초과하면 거절한다

#### Scenario: 부하 분산기 조건을 직접 고른다

- **WHEN** 간단 폼에서 `sdn_lb_no_members`나 `sdn_lb_autoscale_max`를 고르고 기본값을 그대로 쓴다
- **THEN** 조건에는 `kind`만 넣고 `severity`는 `warning`, `for_secs`는 300, `targets`는 `[]`로 보낸다
- **AND** 트리에서도 두 잎을 함께 고를 수 있고 대상은 `load_balancer`, 평가 자리는 `leader`다

#### Scenario: 공유 풀 경로 잎의 대상을 분류한다

- **WHEN** 웹 빌더가 `pool_path_down` 잎의 대상을 판별한다
- **THEN** `pool_usage`와 마찬가지로 `pool`로 분류한다

#### Scenario: 옛 노드가 있는 클러스터

- **GIVEN** `rule-builder`를 모르는 노드 `node-old`가 있다
- **WHEN** 규칙 만들기를 연다
- **THEN** 그리고·또는 추가 단추가 모두 꺼지고 `node-old`를 적은 까닭이 보이며, 간단 폼은 미리 보기를 저절로 묻지 않는다

#### Scenario: 섞을 수 없는 조건

- **GIVEN** VM 지표와 노드 조건이 `all`로 묶여 있다
- **WHEN** 노드 조건 자리에 쓸 조건을 고른다
- **THEN** `node_metric`은 호스트 노드의 것으로 고를 수 있고, `pool_usage`는 대상이 달라, `node_offline`은 평가 자리가 달라 고를 수 없다

#### Scenario: 서버 오류의 자리

- **WHEN** 서버가 `condition.of[0] (cpu) … condition.of[1] (node_offline) …`인 400으로 답한다
- **THEN** 조건 창의 두 블록에 그 문구가 붙는다

#### Scenario: 주소로 미리 채우기

- **WHEN** `/alerts/rules/-new?when=node.cpu > 80 for 2m&nodes=node-a&name=hot`을 연다
- **THEN** 이름 `hot`, 노드 `node-a`, CPU 80 초과, 지속 시간 120초로 채운 작성기가 열린다
- **AND** `when`을 읽지 못하면 까닭을 보이고 조건은 새 규칙의 기본값(노드 CPU 90 초과, 300초)으로, 이름과 노드는 주소의 것으로 연다

#### Scenario: 비슷하게 만들기의 주소

- **WHEN** `/alerts/rules/-new?create=1&from=cpu-hot`을 연다
- **THEN** 이름은 `cpu-hot-2`, 나머지는 `cpu-hot`과 같은 값으로 채운 작성기가 열린다

#### Scenario: 보내기 전에 막는 값

- **WHEN** 간단 폼에 이미 있는 이름, 퍼센트 101, 지속 시간 86401초, 되풀이 30초 가운데 하나를 넣는다
- **THEN** 그 칸에 오류가 보이고 규칙을 보내지 않는다
- **AND** `backup_job_failed`의 노드 거르기처럼 웹이 받지 않는다고 아는 거르기는 보이지도 보내지도 않는다

#### Scenario: 틀린 식

- **GIVEN** 조건 나무를 식 보기로 바꿨다
- **WHEN** `node.cpu >`를 적고 블록 보기로 바꾼다
- **THEN** 틀린 자리를 적은 오류가 보이고 식 보기에 머문다

#### Scenario: 템플릿

- **WHEN** 템플릿 "노드 과부하"를 고른다
- **THEN** 조건이 `node.cpu > 90 for 5m and node.mem_percent > 90`으로 시작하는 나무로 바뀌고 되돌리기로 앞의 조건이 돌아온다
- **AND** `hardware-health`를 모르는 노드가 있으면 하드웨어 템플릿은 고를 수 없다

### Requirement: 조건 사이의 연결을 바꾸기 전에 묶일 범위를 고른다

웹의 공통 트리 편집기는 조건을 번호로 표시하고 그리고·또는 연결을 바꿀 때 결과 식을 제시하며 한도를 넘는 선택을 막아야 한다(SHALL).

#### Scenario: 조건을 더한다

- **WHEN** `1 그리고 2`에서 두 번째 조건에 또는으로 잇는다
- **THEN** `1 그리고 (2 또는 3)`이 된다. 아래에서 전체에 또는으로 이으면 `(1 그리고 2) 또는 3`이 된다
- **AND** 같은 연결을 쓸 때는 선택한 블록 다음에 넣는다. 추가한 결과가 세 조건 이상이면 추가 단추에서 결과 식을 미리 볼 수 있다

#### Scenario: 두 조건의 연결을 바꾼다

- **WHEN** `1 그리고 2`의 연결을 바꾼다
- **THEN** 전체를 `1 또는 2`로 바꾸는 선택만 있다

#### Scenario: 세 조건의 연결을 바꾼다

- **WHEN** `1 그리고 2 그리고 3`에서 마지막 연결을 누른다
- **THEN** `1 그리고 (2 또는 3)`, `(1 그리고 2) 또는 3`, `1 또는 2 또는 3`을 보인다
- **AND** 둘만 묶기·앞뒤로 나누기·전체 바꾸기 중 선택한 식을 적용한다

#### Scenario: 첫 조건을 지운다

- **WHEN** `1 그리고 (2 또는 3)`에서 1을 지운다
- **THEN** 남은 유일한 묶음에 부정과 지속 시간이 모두 없을 때만 맨 위로 올린다. 부정이나 지속 시간이 있으면 안쪽 묶음으로 유지한다

### Requirement: 웹 작성기는 지금 평가를 서버의 한도에 맞춰 묻는다

웹 규칙 작성기는 간단 폼이면 조건이 마지막으로 바뀐 지 0.6초 뒤에 저절로, 조건 나무면 "지금 평가"를 처음 누른 뒤부터 바뀔 때마다 미리 보기를
묻고, 429면 `Retry-After`만큼 기다려 다시 물으며, 보낸 뒤 조건이 바뀐 답은 지금 조건의 결과로 보이지 않아야 한다(SHALL).

#### Scenario: 간단 폼의 미리 보기

- **GIVEN** 노드 셋 가운데 둘이 CPU 90을 넘는다
- **WHEN** 규칙 만들기를 기본 조건(노드 CPU 90 초과)으로 연다
- **THEN** 누르지 않아도 셋 가운데 둘이 울린다는 글과 울리는 대상의 이름이 보이고, 그대로 만들 수 있다

#### Scenario: 429 뒤에 다시 묻기

- **WHEN** 나무의 "지금 평가"가 `Retry-After: 1`인 429로 끝난다
- **THEN** 1초 뒤 다시 평가한다고 보이고, 기다린 뒤 한 번 더 물어 결과를 보인다
- **AND** 결과의 대상을 누르면 조건 블록마다 참·거짓과 값, 문턱이 보인다

#### Scenario: 늦게 온 답

- **GIVEN** 첫 물음의 답이 오기 전에 문턱을 70으로 바꿨다
- **WHEN** 첫 답이 늦게 온다
- **THEN** 그 답을 보이지 않고 문턱 70으로 다시 묻는다

#### Scenario: 너무 많이 울리는 조건

- **WHEN** 나무의 평가에서 울리는 대상이 20개를 넘거나, 대상이 넷 이상인데 절반을 넘게 울린다
- **THEN** 너무 많이 울린다는 경고를 보이고 저장은 막지 않는다

### Requirement: 웹 작성기는 알림 대상이 없으면 그 자리에서 webhook 대상을 만들게 한다

웹 규칙 작성기의 알림 칸은 알림 대상이 하나도 없고 사용자가 대상을 만들 수 있으면 webhook 대상을 만드는 카드를 보이고, 만든 대상을 그 규칙의
대상으로 바로 골라야 한다(SHALL).

#### Scenario: 첫 알림 대상

- **GIVEN** 알림 대상이 하나도 없다
- **WHEN** 알림 칸의 카드에 주소를 넣고 만들기를 누른 뒤 규칙을 만든다
- **THEN** 이름 `webhook`인 대상을 `POST /notification-targets`로 만들고, 규칙은 `targets`가 `["webhook"]`으로 저장된다

### Requirement: 부하 분산 인증서와 오류 응답의 문턱을 식으로 주고받는다

웹의 경보 트리는 부하 분산기 만료 문턱을 일수로, 서버 오류 문턱을 백분율로 주고받아야 한다(SHALL).

#### Scenario: 조건을 출력하고 다시 읽는다

- **WHEN** `sdn_lb_certificate_expiring`에 `days=14`, `sdn_lb_server_errors`에 `percent=5`를 주고 각각 지속 시간 0으로 출력한다
- **THEN** 두 식을 다시 읽으면 원래 조건과 수가 나온다. 두 조건 모두 `TREE_KINDS`와 `LEAF_KINDS`에 있고 간단 폼의 `CONDITION_KINDS`에는 없다

### Requirement: VM 되읽기 속도를 식으로 바꾼다

웹 규칙 식은 `mem_refault`를 VM 지표로 받아야 한다(SHALL).

#### Scenario: 되읽기 식을 다시 연다

- **WHEN** 되읽기 조건을 식으로 출력해 다시 분석한다
- **THEN** 해당 VM 지표와 비교값을 보존한다

### Requirement: 블록 목록 밖의 조건도 식에서 원래 종류를 유지한다

웹 빌더는 블록 선택 목록과 나머지 잎을 합쳐 식의 조건 이름을 판별하고 메뉴에 없는 기존 조건도 선택한 값으로 표시해야 한다(SHALL).

#### Scenario: 보안 업데이트와 공유 폴더 조건

- **WHEN** 웹에서 `os_security_updates`·`share_failed`·`share_nearly_full`을 식으로 내보내고 다시 읽는다
- **THEN** 조건 종류를 유지하며 대상은 각각 노드, VM, 공유 폴더다. 셋은 `OTHER_KINDS`에 속한다

#### Scenario: 포트와 USB 조건을 식으로 다시 읽는다

- **WHEN** `node_fc_port_down`, `usb_disconnected`, `pool_path_down`, `wire_encryption_failed`, `port_mirror_failed`, `router_bgp_down`, `evpn_down`, `node_untrusted` 또는 `ft_unprotected`에 지속 시간 60초를 넣어 식으로 내보낸 뒤 다시 읽는다
- **THEN** 조건 종류와 지속 시간이 일치한다. FC 포트는 노드 대상이고 공유 풀 경로는 풀 대상이다

#### Scenario: 선택 목록에 없는 잎을 포함한 트리

- **WHEN** `evpn_down`과 `node_offline`이 있는 `any`를 식에서 블록으로 전환한다
- **THEN** 첫 카드에서 `evpn_down`을 그대로 표시한다. 이 표시를 위해 새 조건 메뉴 전체를 확장하지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 미리 보기는 저장하지 않고 지금 값으로 평가한다 | `crates/orbivisor-api/src/alerts/preview.rs::preview_alert_rule`, `crates/orbivisor-api/src/alerts/preview.rs::here`, `crates/orbivisor-api/src/alerts/trees.rs::without_durations` `crates/orbivisor-api/src/alerts/trees.rs` `crates/orbivisor-api/src/alerts/engine.rs::s3_findings` `crates/orbivisor-api/src/alerts/engine.rs::bucket_full_findings` `crates/orbivisor-api/src/alerts/engine.rs::bucket_key_findings` | `crates/orbivisor-api/tests/alerts.rs::previews_evaluate_without_saving`, `crates/orbivisor-api/src/alerts/trees.rs::node_trees_skip_maintenance_and_read_recent_tasks` | 시험 |
| 미리 보기는 평가 자리마다 정한 곳에서 묻는다 | `crates/orbivisor-api/src/alerts/preview.rs::ask_node`, `crates/orbivisor-api/src/alerts/preview.rs::leader_preview` `crates/orbivisor-api/src/alerts/trees.rs::leader_leaf` `crates/orbivisor-types/src/alert/sdn.rs::evaluate` | `crates/orbivisor-api/tests/alerts.rs::previews_evaluate_without_saving` | 시험 |
| 미리 보기는 사용자와 대상 수로 묶는다 | `crates/orbivisor-api/src/alerts/book.rs::preview_gate`, `crates/orbivisor-api/src/alerts/preview.rs::preview_alert_rule` | `crates/orbivisor-api/tests/alerts.rs::previews_evaluate_without_saving` | 시험 |
| 식 언어는 조건 트리와 서로 바뀐다 | `crates/orbivisor-types/src/alert/expr.rs::parse`, `crates/orbivisor-types/src/alert/expr.rs::print_rule`, `web/src/rules/expr.ts::print` `web/src/rules/expr.ts::generic` `web/src/rules/tree.ts::LEAF_KINDS` | `crates/orbivisor-types/tests/rule_expr.rs::fixture_table_round_trips`, `crates/orbivisor-types/src/alert/expr.rs::errors_have_columns`, `web/src/rules/expr.test.ts`, `crates/orbivisor-types/src/alert/expr.rs::non_canonical_inputs` | 시험 |
| CLI는 규칙을 식으로 보이고 저장하지 않고 미리 본다 | `crates/orbivisorctl/src/alerts.rs::rule_row`, `crates/orbivisorctl/src/alerts.rs::preview_body`, `crates/orbivisorctl/src/alerts.rs::alert` | `crates/orbivisorctl/src/alerts.rs::preview_asks_without_saving_and_lists_show_expressions` | 시험 |
| 웹 규칙 빌더는 서버가 받을 트리만 만들게 한다 | `web/src/alerts/RuleForm.tsx::initialState`, `web/src/rules/tree.ts::kindFits`, `web/src/rules/TemplateMenu.tsx::useHardwareReady`, `web/src/alerts/create/rule.tsx`, `web/src/alerts/rules.ts`, `web/src/rules/templates.ts`, `web/src/rules/expr.ts` `web/src/rules/tree.ts::subjectOf` `web/src/rules/tree.ts::TREE_KINDS` `web/src/rules/tree.ts::evaluatorOf` `web/src/rules/tree.ts::leafOfKind` `web/src/rules/tree.ts::needsBuilder` `web/src/alerts/RuleForm.tsx::ruleValueOf` `web/src/alerts/RuleForm.tsx::applyRoot` `web/src/rules/RuleTree.tsx` `crates/orbivisor-types/src/alert.rs::validate_leaf` `web/src/alerts/rules.ts::takesNodes` | `web/src/rules/RuleBuilder.test.tsx`, `web/src/rules/tree.test.ts`, `web/src/alerts/create/RuleComposer.test.tsx`, `web/src/alerts/create/rule.test.ts`, `web/src/rules/RuleHardware.test.tsx`, `web/src/alerts/rules.test.ts` `web/src/rules/expr.test.ts` | 시험 |
| 조건 사이의 연결을 바꾸기 전에 묶일 범위를 고른다 | `web/src/rules/TreeEditor.tsx::Formula` `web/src/rules/TreeEditor.tsx::JoinButton` `web/src/rules/TreeEditor.tsx::Link` `web/src/rules/tree.ts::joinTo` `web/src/rules/tree.ts::linkChoices` `web/src/rules/tree.ts::tidy` | `web/src/rules/tree.test.ts` `web/src/rules/RuleBuilder.test.tsx` | 시험 |
| 웹 작성기는 지금 평가를 서버의 한도에 맞춰 묻는다 | `web/src/alerts/create/RulePreview.tsx`, `web/src/composer/useServerCheck.ts`, `web/src/rules/RuleTree.tsx` | `web/src/alerts/create/RuleComposer.test.tsx`, `web/src/rules/RuleBuilder.test.tsx` | 시험 |
| 웹 작성기는 알림 대상이 없으면 그 자리에서 webhook 대상을 만들게 한다 | `web/src/alerts/create/rule.tsx`, `web/src/alerts/create/target.tsx` | `web/src/alerts/create/RuleComposer.test.tsx` | 시험 |
| 부하 분산 인증서와 오류 응답의 문턱을 식으로 주고받는다 | `web/src/rules/tree.ts::TREE_KINDS` `web/src/rules/tree.ts::LEAF_KINDS` `web/src/rules/expr.ts::printRule` `web/src/rules/expr.ts::parseRule` `web/src/rules/RuleTree.tsx` `web/src/alerts/rules.ts::CONDITION_KINDS` | — | 코드 |
| VM 되읽기 속도를 식으로 바꾼다 | `web/src/rules/expr.ts::printRule` `web/src/rules/expr.ts::parseRule` | — | 코드 |
| 블록 목록 밖의 조건도 식에서 원래 종류를 유지한다 | `web/src/rules/tree.ts::TREE_KINDS` `web/src/rules/tree.ts::OTHER_KINDS` `web/src/rules/tree.ts::LEAF_KINDS` `web/src/rules/expr.ts::generic` `web/src/rules/RuleTree.tsx::RuleBuilder` `web/src/rules/RuleTree.tsx::AlertLeafFields` `web/src/rules/tree.ts::subjectOf` | `web/src/rules/expr.test.ts` `web/src/rules/RuleBuilder.test.tsx` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — S3 조건의 트리 평가 경로를 확인했다. 트리 조합은 코드 대조다.

- **419a61f6 대조** — 식의 왕복과 노드 선택 제외는 웹 시험에서, 트리 메뉴의 분류는 코드에서 확인했다.

- **369fe894 대조** — 영역 만료 조건의 기본값·필터·일수 입력은 코드로 확인했다. `Q-2025`에서 366일을 입력한 조건 트리를 모의 HTTP 처리기까지 전송했다. 서버의 365일 상한과 다르다.

- **이전 지적의 재검증** — `Q-1506`. 이전 판에서 USB, 풀 경로와 SDN 조건이 `unknown condition`이 되던 경로가 바뀌었다. 조건 이름을 읽는 것과 서버가 조합을 허용하는 것은 구별한다.

- **계보**: `docs/superpowers/specs/2026-12-01-rule-builder-hardware-design.md` 5~6절(계획 82)이 식 언어, 미리 보기, 웹 빌더를 더했다. 계획 120이
  작성기의 미리 보기 칸을 더했다. 2026-12-26에 `alert-rules`에서 나눴다.
- **문서와 코드의 차이**:
  - `docs/guide/web-ui.md`의 “그리고·또는 섞기”는 이웃 둘과 전체 중 하나를 고른다고 적었다. `web/src/rules/tree.ts::linkChoices`는 셋 이상일 때 앞뒤로 나눠 연결하는 선택도 준다.
  - `docs/guide/cluster.md` "여러 조건 규칙" 버전 — `-preview`도 모든 노드가 `rule-builder`를 알아야 쓰고 아니면 409라고 한다 — API는 기능을 보지
    않고 200으로 답하며 옛 노드를 `unsupported`에 적는다(`crates/orbivisor-api/src/alerts/preview.rs::preview_alert_rule`). 웹만 옛 노드가 있으면 묻지 않는다.
  - `docs/guide/declarative.md` — `apply_set_drift`와 인증서 조건이 CLI 경보 규칙 명령과 웹 폼에 없다고 한다 — CLI는 `--when 'apply_set_drift'`와
    `-f`로, 웹은 조건 카드와 식으로 만들 수 있다(`crates/orbivisor-types/src/alert/expr.rs::generic`, `web/src/rules/tree.ts::TREE_KINDS`).
  - `docs/superpowers/specs/2026-12-01-rule-builder-hardware-design.md` 5.1절과 계획 82의 제한 — 저장된 규칙이면 노드의 잎 타이머로 "참인 채 지난
    시간"을 붙인다고 한다 — 같은 spec으로 저장된 규칙의 활성 경보가 시작된 때로 센다(`crates/orbivisor-api/src/alerts/preview.rs::here`).
- **시험이 없는 시나리오**:
  - 추가 단추의 미리 보기 여부와 한도별 선택 차단, 새 조건의 대상 분류는 코드로 대조했다.
  - 제품 시험은 부하 분산기 두 조건의 간단 폼 기본값을 확인한다. 두 조건의 미리 보기, 트리 대상·평가 자리와 식 왕복을 직접 보는 제품 시험은 찾지 못했다. 별도 임시 Vitest에서는 두 조건 모두 `printRule` 뒤 `parse`로 원래 조건이 되는 것을 확인했다.
  - 미리 보기는 저장하지 않고 지금 값으로 평가한다 — "울리고 있는 규칙"(CLI 표시만 시험한다).
  - 미리 보기는 평가 자리마다 정한 곳에서 묻는다 — "리더 메모리에만 있는 값", "꺼진 옛 노드", "상태를 읽지 못하는 노드".
  - 미리 보기는 사용자와 대상 수로 묶는다 — "많은 대상"과 `Retry-After`.
  - 웹 규칙 빌더는 서버가 받을 트리만 만들게 한다 — "틀린 식"에서 식 보기에 머무는 것, 템플릿 가운데 하드웨어 것의 막힘, "보내기 전에 막는 값"의 86401초와 규칙을 보내지 않는 것, "주소로 미리 채우기"에서 `when`이 틀릴 때의 노드와 기본 조건 값.
  - 웹 작성기는 지금 평가를 서버의 한도에 맞춰 묻는다 — "너무 많이 울리는 조건", 0.6초라는 값.
- **다루지 않는 것**:
  - 규칙을 저장하는 API의 권한과 기능 `rule-builder`의 409, 칸과 조건 트리의 검증, 트리의 셈과 잎의 모름, 맞은 조건의 글, `status.expression`,
    `alert rule create`·`set`·`get`·`delete`와 목록의 다른 열, 웹 규칙 표와 켬/끔 스위치 — `alert-rules`.
  - CLI가 쓰지 않는 조건 인자를 말없이 버리는 결함 의심(대장 `Q-1505`)은 `alert rule preview`에도 걸리지만 만들기와 함께 `alert-rules`의 메모에 있다.
  - 부하 분산기 두 조건의 판정은 `load-balancers`·`lb-autoscale`, 권하는 묶음의 심각도와 시간은 `alert-defaults`가 다룬다.
  - 평가 주기와 `pending`·`firing`·`resolved`, 활성 경보의 목록 — `alerts`. 알림 대상의 칸과 검증, 보내기 — `notification-targets`.
  - HA 검사의 조건 트리(`when`)와 웹 편집기 — `ha-checks`, `ha-check-conditions`. 같은 트리 모듈의 웹 부품을 함께 쓴다.
  - 권한 계산 — `permissions`·`effective-permissions`, 감사 기록 — `audit-recording`.
- **남은 의문**:
  - 결함 의심: CLI가 저장된 규칙을 이름으로 미리 볼 때 울리고 있는 시간을 보이지 않는다. 지금 동작 — CLI가 `targets`를 빈 목록으로 바꿔 보내므로
    대상이 있는 규칙은 저장된 spec과 같지 않아 `active_ms`가 붙지 않는다. 의심하는 까닭 — 안내서와 설계 5.1절은 저장된 같은 규칙이면 참인 채 지난
    시간을 보인다고 하고 CLI의 표도 그 칸을 그린다. 앵커 — `crates/orbivisorctl/src/alerts.rs::preview_body`,
    `crates/orbivisor-api/src/alerts/preview.rs::saved_rule`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 웹에서 `sdn_auto_failed` 규칙을 고치면 노드 거르기가 사라진다. 지금 동작 — 웹은 이 조건이 노드 거르기를 받지 않는다고 보아 저장할 때
    `nodes`를 빼므로 규칙이 모든 노드로 넓어진다. 의심하는 까닭 — 서버와 안내서는 이 조건의 `nodes`를 받는다. `pool_lock_host_conflict`와 `pool_path_down`은 현재 웹도 노드 필터를 받지 않는다. 대장 `Q-1503`. 앵커 —
    `web/src/alerts/rules.ts::takesNodes`, `web/src/alerts/rules.ts::ruleSpecOf`. 코드로만 확인, 화면에서 재현하지 않음.
  - 결함 의심: 웹의 지표 고르기에 `power_w`가 없다. 지금 동작 — 간단 폼과 조건 블록에서 노드 전력을 고를 수 없고, 식으로 적은 것만 읽는다. 의심하는
    까닭 — 안내서의 표는 `node.power_w`를 웹에서도 쓰는 지표로 적고, 식 파서는 `W`·`kW`까지 읽는다. 앵커 — `web/src/alerts/rules.ts::NODE_METRICS`,
    `web/src/rules/RuleTree.tsx`. 코드로만 확인, 재현하지 않음.
  - 의문: 하나짜리 이벤트 규칙(`hw_event`를 뺀 `task_failed`, `ha_recovery`, `backup_job_failed` 등), 용량 조건, `gpu_missing`·`gpu_pool_exhausted`,
    `node_untrusted`·`node_trust_unapproved`·`node_unstable`의 미리 보기는 까닭을 적은 덧말 없이 `subjects`가 비고, `flow_denied`와 노드가 보는 GPU 조건은 모든 대상이 모름이다. 안내서는 이 조건들의 미리 보기를 적지 않았다. 앵커 —
    `crates/orbivisor-api/src/alerts/trees.rs::verdicts`, `crates/orbivisor-api/src/alerts/trees.rs::leader_leaf`.
  - 대장에 이미 있는 것: `Q-1381`(웹 폼의 기본 지속 시간과 `flow_denied`), `Q-624`(원격 화면의 조건 미리 보기가 허브를 부름).
- **이전 기준 시험** — `93aabc94`의 [별도 Vitest](../../reviews/93aabc94/reproduction.md)에서 부하 분산 두 조건은 왕복했다. 새 노드 조건 네 개와 `pool_path_down`은 `unknown condition`으로 거절됐다. 조건 편집 화면의 전체 저장 흐름은 미확인이다.
