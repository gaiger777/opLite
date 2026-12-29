# metrics-history

> 기준 main `93aabc94` (2026-12-29) · 도메인 observe · 계보 계획 60, 62, 81, 101, 178 · 안내서 `docs/guide/cluster.md#기록-파일`, `#기록-조회`, `#클러스터-요약`

## Purpose

지표 기록은 노드·VM·스토리지 풀의 사용량을 노드마다 크기가 정해진 파일에 1년까지 남기고, 범위를 주면 차트에 그릴 열과 요약 값으로
답한다. 클러스터 요약은 노드들의 기록을 한 번에 합쳐 대시보드와 CLI에 준다. 지난 사용 추세를 보고 느려진 때를 되짚으려는 운영자와,
자기 VM의 사용량을 보려는 사용자가 쓴다.

## Requirements

### Requirement: 기록은 네 층의 고정 크기 파일에 남는다

노드는 노드·VM·풀마다 사용량 기록을 `raw5s`(5초 × 720), `min1`(1분 × 1440), `min30`(30분 × 336), `hour6`(6시간 × 1460) 네 층을 담은 파일 하나에
만들 때의 크기 그대로 덮어 써야 한다(SHALL).

#### Scenario: 부하 분산 프록시의 기록과 현재 관측

- **WHEN** 개별 부하 분산기 이력을 읽는다
- **THEN** `lb-proxy/{id}.rrd`(종류 12, 칸 40~47)의 `LbProxy` 시계열과 현재 프록시별 멤버 자료를 함께 읽는다
- **AND** `HistoryScope::LbProxies`는 이력 파일을 합치지 않고 마지막 응답에서 10초가 지나지 않은 관측만 `lb_proxies`로 돌려준다. 개별 멤버 합계에는 이 시간 필터가 없다

#### Scenario: 부하 분산기 기록을 다른 자원과 구분한다

- **WHEN** 같은 부하 분산기의 통신과 자동 확장을 기록한다
- **THEN** 통신은 `lb/{id}.rrd`(종류 10, 칸 30~33), 자동 확장은 `lb-scale/{id}.rrd`(종류 11, 칸 34~39)에 따로 쓴다
- **AND** 앞 판의 파일 종류와 칸 번호를 그대로 두고 자료 형식 번호 1을 유지한다. 각 칸의 집계는 `lb-metrics`에서 다룬다

#### Scenario: 층의 기간

- **WHEN** 노드가 1년 넘게 돌았다
- **THEN** 5초 점은 1시간, 1분 칸은 1일, 30분 칸은 1주, 6시간 칸은 365일 동안 남고 더 오래된 칸은 새 칸이 덮는다

#### Scenario: 파일 크기

- **WHEN** VM 파일에 점 2000개를 쓰고 400일 뒤까지 칸을 닫는다
- **THEN** 파일은 처음과 같은 336 KiB다(노드 파일은 376 KiB, 풀 파일은 92 KiB)
- **AND** 할당·프로비전 칸은 네 층이 같은 따로 둔 파일(`metrics/alloc/` 아래, 노드·VM 92 KiB, 풀 52 KiB)에 있고 그 크기도 바뀌지 않는다

#### Scenario: 같은 호스트의 다른 계정

- **WHEN** 노드가 기록 디렉터리와 파일을 만든다
- **THEN** 디렉터리는 0700, 파일은 0600이라 다른 계정은 읽지 못한다

#### Scenario: 위트니스 노드

- **WHEN** 위트니스 노드가 돈다
- **THEN** 기록 파일을 만들지 않는다

### Requirement: 거친 칸은 절반 이상을 알 때만 값을 가진다

노드는 끝난 `min1` 칸을 그 분의 5초 값 12개로, `min30`·`hour6` 칸을 1분 칸들로 합쳐 평균·최대·최소를 남기되, 아는 값이 절반 미만이면 그 칸을
모름으로 두어야 한다(SHALL).

#### Scenario: 1분의 절반

- **WHEN** 한 분의 5초 값 가운데 6개만 안다
- **THEN** 그 1분 칸은 아는 6개의 평균·최대·최소다
- **AND** 5개만 알면 그 칸은 모름이다

#### Scenario: 6시간 칸

- **GIVEN** 6시간 가운데 앞 4시간만 값이 있고 앞 2시간은 1, 뒤 2시간은 3이다
- **WHEN** 그 6시간이 끝난다
- **THEN** 6시간 칸은 평균 2, 최대 3, 최소 1이고, 값이 없던 뒤쪽 30분 칸은 모름이다

### Requirement: 재지 못한 구간은 0이 아니라 모름이다

노드는 orbivisord가 멈췄거나 값을 읽지 못한 칸을 모름으로 남기고 API는 그 칸을 `null`로 답해야 한다(SHALL).

#### Scenario: 노드 데몬이 죽었다 살아났다

- **GIVEN** 노드의 orbivisord를 SIGKILL로 끝내고 12초 뒤 다시 띄웠다
- **WHEN** 그 노드의 지난 1시간 기록을 읽는다
- **THEN** 죽기 전 점은 그대로 있고, 꺼져 있던 동안의 `cpu` 칸은 모두 `null`이다

#### Scenario: 층의 기간보다 긴 공백

- **WHEN** 2일 멈췄던 노드가 다시 점을 쓴다
- **THEN** 5초 층과 1분 층은 새 점 말고 모두 모름이고, 30분 층에는 앞 기록이 남는다

### Requirement: 기록 주기는 노드 설정이 정한다

노드는 `[metrics] flush_secs`(기본 60, 60~600초)의 벽시계 경계마다 메모리의 새 점을 파일에 옮기고, 이 범위 밖의 값이 든 설정 파일로는 시작하지
않아야 한다(SHALL).

#### Scenario: 기본 주기

- **WHEN** `[metrics]`를 적지 않았고 벽시계가 분 경계에서 30초 지났다
- **THEN** 31초 뒤(다음 분 경계의 1초 뒤)에 기록한다

#### Scenario: 범위 밖의 주기

- **WHEN** `flush_secs = 59`나 `601`로 띄운다
- **THEN** `metrics.flush_secs must be 60-600`으로 시작을 멈춘다

#### Scenario: 쓰지 못하는 파일이 있다

- **WHEN** 한 번 기록할 때 VM 파일 3개를 열지 못한다
- **THEN** 나머지 파일은 그대로 쓰고, 같은 종류의 오류는 수를 모아 한 줄로 10분에 한 번까지만 경고한다
- **AND** 쓰지 못한 점은 다음 주기에 다시 쓰지 않으며 메모리의 1시간에만 남는다

### Requirement: 다시 시작해도 기록이 이어진다

노드는 파일의 칸을 디스크에 닿게 한 뒤에만 머리가 그 칸을 가리키게 하고, 시작할 때 파일의 지난 1시간을 메모리에 되살려야 한다(SHALL).

#### Scenario: 정상 재시작

- **GIVEN** 노드와 VM의 2분치 점이 파일에 있다
- **WHEN** 노드가 다시 시작한다
- **THEN** 메모리에 그 점들이 되살아나고, 지난 1시간 조회의 백분위는 정확한 값(`approx: false`)이다
- **AND** 되살린 점을 파일에 다시 쓰지 않는다

#### Scenario: 쓰는 도중에 끊겼다

- **WHEN** 새 칸을 쓰고 머리를 쓰기 전에 전원이 나갔다
- **THEN** 다시 열면 마지막 기록 주기의 점이 없고 그 앞은 그대로다
- **AND** 층이 이미 꽉 찬 파일이면 가장 오래된 끝의 칸(`raw5s`면 약 1시간 전)만 새 값으로 보이다가 다음 쓰기가 지운다

#### Scenario: 멈출 때

- **WHEN** orbivisord를 정상으로 멈춘다
- **THEN** 측정이 끝난 뒤 한 번 더 기록하며, 답하지 않는 노드로 보내던 기록이 있어도 기다리지 않는다

### Requirement: 기록을 끈 노드는 메모리의 1시간만 답한다

`[metrics] history = false`인 노드는 기록 파일을 쓰지 않고, 노드와 VM의 사용량 조회에는 메모리에 있는 5초 점만으로 답해야 한다(SHALL).

부하 분산기의 시계열에는 노드와 VM의 메모리 점을 보충하지 않아야 한다(SHALL).

#### Scenario: 기록을 끈 노드에 부하 분산기 이력을 묻는다

- **WHEN** `lb`·`lb_scale`의 시계열과 `lb_list`의 새 연결을 조회한다
- **THEN** 상세 시계열에는 값이 없고 목록에는 열이 없다. 별도로 메모리에 보관한 최근 멤버별 속도는 `lb` 응답에 실릴 수 있다

#### Scenario: 1시간 안의 범위

- **WHEN** 기록을 끈 노드에 지난 1시간의 노드 기록을 묻는다
- **THEN** 200이고 메모리에 있는 칸은 값이, 나머지는 `null`이다

#### Scenario: 하루 범위

- **WHEN** 기록을 끈 노드에 `range=day`로 묻는다
- **THEN** 200이고 모든 칸이 `null`이다

#### Scenario: 풀 기록

- **WHEN** 그 노드에서만 준비된 로컬 풀의 기록을 묻는다
- **THEN** 풀 값은 메모리의 점에 없으므로 1시간 범위도 모든 칸이 `null`이다

#### Scenario: 기록 디렉터리를 만들지 못했다

- **WHEN** `history = true`인데 시작할 때 `{data_dir}/metrics`를 만들지 못한다
- **THEN** 노드는 경고하고 기록을 끈 노드처럼 메모리의 1시간만 답하며, 시작을 멈추지 않는다

### Requirement: 시계가 뒤로 가면 쓴 칸을 덮지 않는다

노드는 노드·VM 점의 시각이 그 파일에 마지막으로 쓴 칸보다 1시간 미만 뒤로 가면 그 점을 파일에 쓰지 않고, 1시간 이상 뒤로 가면 그 시각부터의 칸을
층마다 지우고 그 시각부터 이어 써야 한다(SHALL).

#### Scenario: 조금 뒤로 갔다

- **WHEN** 시계가 1분 뒤로 간다
- **THEN** 이미 쓴 칸의 값은 그대로이고, 시계가 따라잡으면 이어 쓴다

#### Scenario: 미래 시각으로 쓴 칸

- **GIVEN** 시계가 3시간 앞선 채 노드 점을 10분 기록했다
- **WHEN** 시계가 바로잡혀 1시간 넘게 뒤의 점이 들어온다
- **THEN** 앞선 시각의 칸은 모든 층에서 모름이 되고, 그 앞의 옳은 기록은 남는다

### Requirement: 읽을 수 없는 기록 파일은 옆으로 옮기고 새로 시작한다

노드는 머리가 모두 깨졌거나 정해진 크기보다 짧거나 종류가 다른 기록 파일을 `.corrupt`로, 이 버전보다 새 형식의 파일을 `.v{n}`으로 옮긴 뒤 빈 파일로 시작하고,
옮긴 파일과 남은 `.tmp`를 30일이 지나면 지워야 한다(SHALL).

#### Scenario: 머리가 둘 다 깨졌다

- **WHEN** 두 머리 사본이 깨진 파일을 연다
- **THEN** 파일은 `{이름}.rrd.corrupt`(이미 있으면 `.corrupt.1`)로 옮겨지고 새 파일에 이어 쓴다

#### Scenario: 버전을 내렸다

- **WHEN** 형식 버전이 2인 파일을 형식 1의 노드가 연다
- **THEN** 파일은 `{이름}.rrd.v2`로 옮겨지고 기록은 빈 채로 시작한다

#### Scenario: 칸만 더해진 옛 형식

- **WHEN** 이 버전보다 칸 목록이 적은 온전한 파일을 연다
- **THEN** 옆으로 옮기지 않고 새 배치로 바꿔 쓰며, 같은 칸의 값은 남고 새 칸은 모름이다

#### Scenario: 오래된 옮긴 파일

- **WHEN** 기록 파일 이름 옆의 `.corrupt`가 31일 됐다
- **THEN** 다음 정리에서 지워지고, 기록 파일과 이름이 다른 파일은 남는다

### Requirement: 풀 기록은 풀이 준비된 노드가 저마다 남긴다

노드는 이 노드에서 준비된 풀마다 마지막으로 잰 쓴 양과 전체 크기를 지난 기록 뒤의 5초 칸마다 MiB로 써야 한다(SHALL).

#### Scenario: 1분마다 기록

- **GIVEN** 전체 10 GiB 가운데 4 GiB가 남은 풀이 준비돼 있고 앞 기록이 1분 전이다
- **WHEN** 노드가 기록한다
- **THEN** 그 사이의 5초 칸 12개가 모두 `pool_used` 6144, `pool_total` 10240이다

#### Scenario: 준비되지 않은 풀

- **WHEN** 풀이 이 노드에서 준비되지 않은 동안 기록한다
- **THEN** 그 풀의 칸을 쓰지 않으므로 그 구간은 모름이다

#### Scenario: 여러 노드가 쓰는 공유 풀

- **WHEN** 공유 풀이 노드 셋에서 준비돼 있다
- **THEN** 세 노드가 저마다 그 풀의 기록을 남긴다

### Requirement: VM의 기록은 VM의 노드로 따라간다

노드는 `status.node`(없으면 `spec.node`)가 다른 노드인 VM의 기록 파일을 그 노드가 온라인이고 `metrics-history`를 알릴 때 보내고, 받은 쪽이 합쳐 디스크에
쓴 뒤에만 자기 파일을 지워야 한다(SHALL).

#### Scenario: 라이브 마이그레이션 뒤

- **GIVEN** `node1`에서 돌던 VM을 `node2`로 라이브 마이그레이션했다
- **WHEN** `node1`이 잰 마지막 점이 30초 넘게 지나고 파일에도 쓰인 뒤 정리가 돈다(10분마다이고, 이 노드에 기록이 있는 VM이 바뀐 것을 보면 30초 뒤로 앞당긴다)
- **THEN** `node2`의 `vm/{id}.rrd`에 `node1` 시절의 점이 있고 `node1`의 파일은 없다
- **AND** VM 기록을 읽으면 옮기기 전과 뒤의 점이 함께 나온다

#### Scenario: 옛 버전의 노드로 옮겼다

- **WHEN** VM의 새 노드가 `metrics-history`를 알리지 않는다
- **THEN** 보내지 않고 파일을 두며, 그 노드가 기능을 알리면 다음 정리에서 보낸다

#### Scenario: 아직 이 노드에서 재는 VM

- **WHEN** VM의 마지막 점이 30초 안이거나, 파일에 쓰지 않은 점이 남았거나, 그 VM을 대상으로 하는 끝나지 않은 Task가 있다
- **THEN** 이번 정리에서는 보내지 않고 다음 정리에서 다시 본다

#### Scenario: 용량 예측을 모르는 노드로 옮겼다

- **WHEN** VM의 새 노드가 `metrics-history`는 알리고 `capacity-forecast`는 알리지 않는다
- **THEN** 사용량 기록은 보내고, 그 VM의 할당 기록(`metrics/alloc/vm/`)은 옛 노드에 둔다

### Requirement: 받은 기록은 모르는 칸만 메운다

노드는 다른 노드가 보낸 VM 기록을 자기 파일과 칸마다 합칠 때 자기 값이 모름인 칸에만 받은 값을 쓰고, VM 기록이 아니거나 1 MiB를 넘거나 머리가
깨졌거나 이 버전보다 새 형식인 파일은 자기 파일을 만들거나 바꾸기 전에 거절해야 한다(SHALL).

#### Scenario: 겹친 구간

- **GIVEN** 옛 노드가 0~10분을 값 1로, 새 노드가 5~20분을 값 2로 기록했다
- **WHEN** 새 노드가 옛 노드의 파일을 받는다
- **THEN** 0~5분은 1, 5~20분은 2다
- **AND** 같은 파일을 다시 받아도 결과가 같다

#### Scenario: 노드 기록 파일을 보냈다

- **WHEN** VM 기록 자리에 노드 기록 파일이나 기록 파일의 머리가 없는 바이트가 온다
- **THEN** 거절하고 그 VM의 파일을 만들지 않는다

### Requirement: 넘기지 못한 기록은 두고 다시 보낸다

노드는 기록을 보내지 못했거나 보내는 사이 파일이 바뀌었으면 파일을 지우지 않고, 받는 노드가 받을 수 없다고 거절하면 거절할 때마다 10분부터 두 배씩
하루까지 늦춰 다시 보내야 한다(SHALL).

#### Scenario: 기록을 끈 노드로 옮겼다

- **WHEN** 새 노드가 `history = false`라 거절한다
- **THEN** 파일은 남고, 처음에는 약 10분 뒤에 다시 보낸다

#### Scenario: 답하지 않는 노드가 섞였다

- **WHEN** 한 노드가 답하지 않는 동안 다른 노드로 갈 VM도 있다
- **THEN** 다른 노드로 갈 기록은 그대로 보내고, 정리는 2분까지만 기다린 뒤 남은 것을 다음 차례로 미룬다

#### Scenario: 보내는 사이 파일이 바뀌었다

- **WHEN** 파일을 읽어 보낸 뒤 지우기 전에 그 파일에 다른 기록이 합쳐졌다
- **THEN** 지우지 않고 다음 정리에서 다시 보낸다

### Requirement: 지운 VM·풀·부하 분산기의 기록은 확인한 뒤 지운다

노드는 클러스터에 없는 VM·풀·부하 분산기의 기록 파일을 잇단 두 정리에서 모두 없었고, 리더에게 상태를 확인했으며, 그것을 대상으로 하는 끝나지 않은 Task가 없을 때만
지워야 한다(SHALL).

#### Scenario: 지운 부하 분산기에 세 종류의 파일이 있다

- **GIVEN** 두 번 연속 정리할 때 해당 id의 부하 분산기와 그 id를 대상으로 진행 중인 Task가 모두 없다
- **WHEN** 이번 정리에서 리더의 읽기 위치를 확인하고 파일마다 삭제 직전에 다시 조회해 부하 분산기가 없음을 확인한다
- **THEN** 통신·자동 확장·프록시 파일을 각각 지운다. 리더 확인 실패나 자원 재조회 오류가 있으면 지우지 않는다

#### Scenario: VM을 지웠다

- **WHEN** VM을 지운 뒤 정리가 두 번 돈다
- **THEN** 첫 정리에서는 파일이 남고 둘째 정리에서 지워진다

#### Scenario: 끝나지 않은 Task가 있다

- **WHEN** 없는 VM을 대상으로 하는 `pending` Task가 남아 있다
- **THEN** 정리가 두 번 돌아도 그 파일은 남는다

#### Scenario: 리더에게 확인하지 못했다

- **WHEN** 과반수가 없어 10초 안에 리더 확인 읽기를 하지 못한다
- **THEN** 이번 정리에서는 지우지 않는다

### Requirement: 조회 범위는 이름이나 시각으로 준다

API는 기록 조회에서 `range`(`hour`·`day`·`week`·`month` 30일·`year` 365일) 또는 `from`(과 `until`, 유닉스 밀리초)을 받고 둘 다 없으면 지난 1시간으로 보며,
범위나 점 수가 맞지 않으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 기본값

- **WHEN** `GET /nodes/node1/metrics/history`를 매개변수 없이 부른다
- **THEN** 지난 1시간을 300점까지로 읽는다

#### Scenario: 시작만 주었다

- **WHEN** `from`만 준다
- **THEN** 끝은 요청을 받은 노드의 지금이다

#### Scenario: 맞지 않는 조건

- **WHEN** `range=day&from=1`, `until=5`, `from=10&until=10`, 366일을 넘는 범위, `points=0`, `points=1001`, `range=decade`, `since=5` 가운데 하나를 보낸다
- **THEN** 400 `invalid_request`다

### Requirement: 범위를 담는 가장 고운 층으로 답한다

노드는 범위의 길이와 시작이 층의 기간 안(시작은 1분까지 넘겨도 됨)에 드는 가장 고운 층을 고르고, 없으면 `hour6`을 골라, 이웃한 칸을 같은 수씩 묶어
`points` 이하의 점으로 답해야 한다(SHALL).

#### Scenario: 범위마다의 층

- **WHEN** 지금에서 끝나는 1시간, 1일, 1주, 30일을 묻는다
- **THEN** 답의 `tier`는 차례로 `raw5s`, `min1`, `min30`, `hour6`이다

#### Scenario: 짧지만 오래된 범위

- **WHEN** 2일 전의 1시간을 묻는다
- **THEN** 1분 층에는 이미 없으므로 `tier`는 `min30`이다

#### Scenario: 점 수를 줄인다

- **GIVEN** 1분 칸 123개에 걸친 범위다
- **WHEN** `points=50`으로 묻는다
- **THEN** 3칸씩 묶은 41점이고 `step_ms`는 180000이다
- **AND** 묶은 점의 평균은 아는 칸의 평균, 최대는 최대의 최대, 최소는 최소의 최소다

### Requirement: 답은 열과 범위 요약을 함께 준다

노드는 칸 이름마다 평균·최대·최소 열(`columns`), 점 수와 상관없는 범위 요약(`stats`), p50·p95(`pct`)를 주고, 5초 층이 아니면 백분위를 `approx: true`로
표시하며, 앞쪽을 모르면 아는 첫 칸의 시각을 `covered_from`에 넣어야 한다(SHALL).

#### Scenario: 지난 1시간

- **GIVEN** 노드 CPU 점 24개가 0부터 23까지다
- **WHEN** 그 구간을 묻는다
- **THEN** `pct.cpu`는 p50 11, p95 22, `approx: false`이고 5초 층의 평균·최대·최소 열은 같다

#### Scenario: 하루 범위의 앞이 비었다

- **GIVEN** 기록이 2시간 범위의 끝 2분에만 있다
- **WHEN** 그 2시간을 묻는다
- **THEN** 백분위는 `approx: true`이고 `covered_from`은 기록이 시작된 분이다

#### Scenario: 아직 파일에 쓰지 않은 점

- **GIVEN** `flush_secs = 600`이고 마지막 기록이 5분 전이다
- **WHEN** 지난 1시간을 묻는다
- **THEN** 5초 층의 빈 칸을 메모리의 점으로 메워 지금까지의 값을 준다
- **AND** 더 긴 범위는 메우지 않으므로 아직 닫히지 않은 끝 칸이 `null`이다

#### Scenario: 아는 칸이 하나도 없다

- **WHEN** 범위 안에 아는 칸이 하나도 없는 VM의 기록을 묻는다
- **THEN** 200이고 열과 `stats`·`pct`의 값은 모두 `null`이며 `covered_from`은 없다

#### Scenario: 칸의 이름

- **WHEN** 노드, VM, 풀의 기록을 읽는다
- **THEN** 노드는 `cpu`·`mem_used`·`mem_total`·`disk_read`·`disk_write`·`net_rx`·`net_tx`·`fs_used`·`fs_total`, VM은 `cpu`·`mem_rss`·`disk_read`·`disk_write`·`disk_read_iops`·`disk_write_iops`·`net_rx`·`net_tx`,
  풀은 `pool_used`·`pool_total` 열이 있다
- **AND** 노드와 VM에는 할당 열 `vcpus_alloc`·`mem_alloc`이, 풀에는 `pool_prov`가 더 붙는다

### Requirement: 노드 기록은 그 노드에만 묻는다

API는 `GET /nodes/{key}/metrics/history`를 그 노드의 기록으로만 답하고, 답할 수 없으면 까닭을 가르는 오류로 거절해야 한다(SHALL).

#### Scenario: 다른 노드의 기록

- **WHEN** `node1`의 API에 `node2`의 기록을 묻는다
- **THEN** `node2`에서 읽은 열로 200을 준다

#### Scenario: 기능을 알리지 않는 노드

- **WHEN** 그 노드가 기능 `metrics-history`를 알리지 않는다
- **THEN** 묻지 않고 409 `cluster_upgrading`이며 문구는 `node "old" does not keep metrics history yet; upgrade it first`다

#### Scenario: 꺼졌거나 답하지 않는 노드

- **WHEN** 그 노드가 오프라인으로 기록됐거나 5초 안에 답하지 않는다
- **THEN** 503 `node_unreachable`이다

#### Scenario: 위트니스 노드

- **WHEN** 위트니스 노드의 기록을 묻는다
- **THEN** 409 `node_unavailable`이다

#### Scenario: 기록 파일을 읽지 못했다

- **WHEN** 그 노드가 파일 입출력 오류로 답한다
- **THEN** 500이고 답에 파일 경로나 오류 원문이 드러나지 않는다

### Requirement: VM 기록은 VM의 노드 하나에만 묻는다

API는 `GET /vms/{key}/metrics/history`를 VM의 `status.node`(없으면 `spec.node`, 둘 다 없으면 요청을 받은 노드)에만 물어 답해야 한다(SHALL).

#### Scenario: 다른 노드에서 도는 VM

- **GIVEN** VM `web`의 `status.node`가 `node2`다
- **WHEN** `node1`의 API에 `web`의 기록을 묻는다
- **THEN** `node1`에 그 VM의 기록이 있더라도 `node2`에만 묻고, `node2`에 닿지 않으면 503 `node_unreachable`이다

#### Scenario: 아직 놓이지 않은 VM

- **WHEN** 노드가 정해지지 않은 VM의 기록을 묻는다
- **THEN** 요청을 받은 노드가 200으로 답한다

#### Scenario: VM의 노드가 클러스터에 없다

- **WHEN** VM이 가리키는 노드의 리소스가 없다
- **THEN** 503 `node_unreachable`이다

### Requirement: 풀 기록은 준비된 노드 하나에 묻는다

API는 `GET /storage-pools/{key}/metrics/history`를 그 풀이 준비된 노드 가운데 켜져 있고 기록을 아는 첫 노드(요청을 받은 노드 먼저, 그다음 이름 순)에 묻고,
준비된 노드가 없으면 409 `pool_unavailable`로 거절해야 한다(SHALL).

#### Scenario: 준비된 노드가 여럿이다

- **GIVEN** 풀이 `node1`과 `node3`에서 준비돼 있고 `node2`에서는 준비되지 않았다
- **WHEN** `node3`의 API와 `node2`의 API에 차례로 묻는다
- **THEN** `node3`은 자기 기록으로, `node2`는 `node1`의 기록으로 답한다

#### Scenario: 노드 로컬 풀

- **GIVEN** 같은 이름의 노드 로컬 풀이 `node1`과 `node2`에서 준비돼 있다
- **WHEN** `node1`의 API에 그 풀의 기록을 묻는다
- **THEN** 두 노드의 합이 아니라 `node1`의 기록만 준다

#### Scenario: 어디에서도 준비되지 않았다

- **WHEN** 막 만든 풀의 기록을 묻는다
- **THEN** 409 `pool_unavailable`이다

#### Scenario: 준비된 노드가 모두 꺼졌거나 옛 버전이다

- **WHEN** 풀이 준비된 노드가 모두 오프라인이다
- **THEN** 503 `node_unreachable`이고, 모두 `metrics-history`를 모르면 409 `cluster_upgrading`이다

### Requirement: 기록은 그 대상을 볼 수 있는 사용자만 읽는다

API는 노드·VM·풀의 기록 조회에서 그 객체의 읽기 권한을 요구하고, 볼 수 없는 객체는 없는 것과 같은 404로 답해야 한다(SHALL).

#### Scenario: 다른 폴더의 VM

- **GIVEN** 사용자가 VM `a1`만 볼 수 있다
- **WHEN** 볼 수 없는 VM `b1`의 기록을 묻는다
- **THEN** 404다
- **AND** `a1`의 기록은 권한 때문에 거절되지 않는다

#### Scenario: 볼 수 없는 노드

- **WHEN** 호스트 폴더 권한이 닿지 않는 노드의 기록을 묻는다
- **THEN** 404다

### Requirement: 클러스터 요약은 볼 수 있는 VM과 풀만 준다

API는 `GET /metrics/cluster`에서 루트의 `cluster.read`를 요구하고, 상위 VM과 풀 사용량에서 요청한 사용자가 볼 수 없는 것을 빼야 한다(SHALL).

#### Scenario: 루트 권한이 없다

- **WHEN** 폴더 하나의 권한만 있는 사용자가 `GET /metrics/cluster`를 부른다
- **THEN** 403이고, 로그인하지 않았으면 401이다

#### Scenario: 볼 수 없는 VM이 상위에 있다

- **GIVEN** 사용자에게 폴더로 이어지지 않는 루트 `cluster.read`만 있다
- **WHEN** 요약을 읽는다
- **THEN** 200이고 볼 수 없는 VM과 풀은 `top`과 `pools`에 없다

### Requirement: 클러스터 열은 노드 열의 합이다

API는 같은 층·시작·간격으로 답한 노드들의 평균 열을 칸마다 합쳐, `cpu`는 코어 수로 가중한 평균으로, 나머지는 합으로 답해야 한다(SHALL).

#### Scenario: 코어 수가 다른 노드

- **GIVEN** 코어 4개 노드의 CPU가 10%, 코어 12개 노드의 CPU가 30%다
- **WHEN** 요약을 읽는다
- **THEN** 클러스터 `cpu`는 25%이고 `mem_used`는 두 노드의 합이다
- **AND** 한 노드만 아는 칸은 그 노드의 값이다

#### Scenario: 기본 조건

- **WHEN** 매개변수 없이 부른다
- **THEN** 지난 1시간을 120점까지로 답하고 열에는 `avg`만 있다

### Requirement: 답하지 못한 노드가 있어도 요약은 답한다

API는 닿지 않거나 오류로 답한 노드를 `unreachable`, 기능을 알리지 않은 노드를 `unsupported`, 다른 층이나 칸으로 답한 노드를 `skewed`에 이름으로 넣고
열과 노드 줄에서 뺀 채 200으로 답하며, 위트니스는 묻지도 적지도 않아야 한다(SHALL).

#### Scenario: 꺼진 노드와 옛 노드

- **GIVEN** 네 노드 가운데 하나는 꺼졌고, 하나는 `metrics-history`를 모르고, 하나는 위트니스다
- **WHEN** 요약을 읽는다
- **THEN** 200이고 `node_count`는 1, `unreachable`과 `unsupported`에 노드 이름이 하나씩 있으며 위트니스는 어디에도 없다

#### Scenario: 시계가 크게 어긋난 노드

- **GIVEN** 두 노드는 `raw5s`로, 시계가 크게 어긋난 한 노드는 `min1`로 답한다
- **WHEN** 요약을 만든다
- **THEN** 더 많은 노드가 쓴 `raw5s`를 기준으로 하고 어긋난 노드는 `skewed`에 넣는다
- **AND** 어긋난 노드가 알린 VM은 상위 VM 후보에 그대로 남는다
- **AND** 수가 같으면 요청을 받은 노드의 칸을 기준으로 한다

#### Scenario: 아무 노드도 답하지 않았다

- **WHEN** 모든 노드가 옛 버전이다
- **THEN** 200이고 `columns`는 비고 `node_count`는 0이다

### Requirement: 요약의 노드 줄과 상위 VM은 수가 정해져 있다

API는 합친 노드(`skewed` 제외)가 20개를 넘으면 범위 평균 CPU가 큰 20개만 이름 순으로 `nodes`에 두고, `top`에는 모든 노드의 후보를 합쳐 지금 있는 VM 가운데 범위 평균 CPU가
큰 10개까지 두어야 한다(SHALL).

#### Scenario: 노드가 30개다

- **WHEN** 노드 30개가 1~30%의 CPU로 답한다
- **THEN** `nodes`는 11% 이상인 20개이고 `node_count`는 30이다

#### Scenario: 두 노드가 같은 VM을 알린다

- **GIVEN** VM 하나를 두 노드가 50%와 20%로 알리고, 지워진 VM 하나를 99%로 알린다
- **WHEN** 요약을 만든다
- **THEN** 그 VM은 50%로 한 번만 나오고 지워진 VM은 없다

### Requirement: 요약의 풀은 지금 사용량이다

API는 `pools`에 기록이 아니라 노드가 알린 지금 용량을 넣되, 공유 풀은 이름 순 첫 준비된 노드의 값, 노드 로컬 풀은 준비된 노드들의 합으로 하고 준비된 노드가
없는 풀은 빼야 한다(SHALL).

#### Scenario: 공유 풀과 로컬 풀

- **GIVEN** 공유 풀 `nfs`는 두 노드에서 100 GiB로 보이고, 로컬 풀 `zfs`는 두 노드에 10 GiB와 20 GiB다
- **WHEN** 요약을 읽는다
- **THEN** `nfs`의 `total_bytes`는 100 GiB, `zfs`는 30 GiB다

#### Scenario: 같은 이름으로 다시 만든 풀

- **WHEN** 노드가 알린 풀 상태의 id가 지금 풀의 id와 다르다
- **THEN** 그 상태는 세지 않는다

### Requirement: 같은 조건의 요약은 10초 동안 다시 모으지 않는다

API 노드는 같은 `range`·`from`·`until`·`points`의 요약을 모으기 시작한 때부터 10초 동안 다시 쓰고, 모으는 중에 온 같은 조건의 요청은 그 결과를 기다리게 하며,
모으기 하나가 한꺼번에 묻는 노드는 32개까지여야 한다(SHALL).

#### Scenario: 되풀이해 묻는다

- **WHEN** `range=day`로 두 번 잇따라 부른다
- **THEN** 노드에는 한 번만 묻고 두 답이 같다
- **AND** `points=60`을 더하면 다른 조건이라 다시 묻는다

#### Scenario: 느린 노드가 있다

- **WHEN** 한 조건의 모으기가 답하지 않는 노드를 기다린다
- **THEN** 다른 조건의 요청은 기다리지 않고, 같은 조건의 요청 둘은 모으기를 한 번만 한다

#### Scenario: 노드 300대

- **WHEN** 한 조건의 요약을 노드 300대에서 모은다
- **THEN** 그 모으기가 동시에 묻는 수는 32를 넘지 않고 답은 64 KiB보다 작다

### Requirement: 기록 명령은 범위 요약 표를 보인다

CLI의 `pool stats <POOL>`, `node stats <NODE>`, 범위나 점 수를 준 `vm stats <VM>`은 그 대상의 기록을 읽어 칸마다 평균·최대·최소·p50·p95를 표로 보이고, 백분위가
근사면 머리를 `P50~`·`P95~`로 쓰며, `-o json`이면 응답을 그대로 보여야 한다(SHALL).

#### Scenario: 1년 요약

- **WHEN** `orbivisorctl pool stats local --range year`를 실행한다
- **THEN** `GET /storage-pools/local/metrics/history?range=year`를 부른다

#### Scenario: 노드와 VM의 기록

- **WHEN** `node stats n1`과 `vm stats web --from 1700000000000 --points 5`를 실행한다
- **THEN** 차례로 `GET /nodes/n1/metrics/history`(지난 1시간)와 `GET /vms/web/metrics/history?from=1700000000000&points=5`를 부른다

#### Scenario: 표의 꼴

- **WHEN** 답의 `pct`가 `approx: true`이고 `covered_from`이 있다
- **THEN** 첫 줄은 범위와 `tier`·`step`·점 수, 머리는 `FIELD AVG MAX MIN P50~ P95~`이고, 끝에 `note: no history before …`가 있다

#### Scenario: 시각으로 준 범위

- **WHEN** `--from`에 `2h`, 유닉스 밀리초, RFC 3339 시각 가운데 하나를 준다
- **THEN** 유닉스 밀리초로 바꿔 보내며, `--until` 없는 `24h`·`7d`는 `range=day`·`range=week`로 보낸다
- **AND** `-2h`처럼 부호가 붙은 기간, `--from` 없는 `--until`, `--points 0`은 요청을 보내지 않고 거절한다

### Requirement: 노드 이름 없이 범위를 주면 클러스터 요약 표를 보인다

CLI는 `node stats`에 노드 이름 없이 `--range`·`--from`·`--points` 가운데 하나를 주면 `GET /metrics/cluster`를 읽어 클러스터 열, 노드 줄, 상위 VM, 풀의 표를
차례로 보이고 합에서 빠진 노드를 stderr에 알려야 한다(SHALL).

#### Scenario: 하루 요약의 표

- **GIVEN** 클러스터 `cpu` 열이 10, 30, `null`이다
- **WHEN** `orbivisorctl node stats --range day`를 실행한다
- **THEN** `GET /metrics/cluster?range=day`를 부르고, 첫 줄 `cluster (1 nodes): …` 아래에 머리가 `FIELD AVG PEAK`, `NODE CPUS CPU MEMORY DISK READ DISK WRITE NET RX NET TX`,
  `TOP VM NODE CPU MEMORY`, `POOL KIND USED TOTAL USE`인 표가 차례로 나온다
- **AND** `PEAK`는 평균 열의 최대라 `cpu`는 AVG `20.0%`, PEAK `30.0%`다

#### Scenario: 빠진 노드

- **WHEN** 답의 `unreachable`에 `node-b`, `unsupported`에 `node-c`, `skewed`에 `node-d`가 있다
- **THEN** stderr에 `warning: no metrics history from: node-b`, `note: these nodes do not keep metrics history yet: node-c`,
  `warning: left out because their clock is far off: node-d`가 한 줄씩 나온다

#### Scenario: JSON 출력

- **WHEN** `-o json`을 함께 준다
- **THEN** 응답을 그대로 보이고 stderr에는 빠진 노드를 알리지 않는다

### Requirement: 웹 차트는 1시간만 5초마다 다시 읽는다

웹의 노드 상세·VM 모니터 탭과 클러스터 부하 차트는 범위 `hour`·`day`·`week`·`month`·`year`를 같은 이름의 `range`로 읽고, `hour`는 5초마다, 나머지는 60초마다 다시 읽어야 한다(SHALL).

#### Scenario: 부하 분산기 상세와 목록에서 주기가 다르다

- **WHEN** 부하 분산기의 모니터 탭에서 기간을 바꾼다
- **THEN** 상세는 `refetchMs`를 따라 1시간은 5초, 나머지는 60초로 조회한다. 목록의 한 시간 그래프는 60초 주기다

#### Scenario: 범위마다의 간격

- **WHEN** 범위를 1시간에서 1년으로 바꾼다
- **THEN** 다시 읽는 간격은 5초에서 60초로 바뀐다

#### Scenario: 점을 밀어 받는 중이다

- **WHEN** 노드나 VM의 1시간 차트가 지표 스트림으로 새 점을 받고 있다
- **THEN** 점은 스트림으로 이어 붙이고 기록은 60초마다 다시 읽는다

#### Scenario: 위트니스 노드의 상세

- **WHEN** 위트니스 노드의 상세 화면을 연다
- **THEN** 웹은 기록을 묻지 않는다

#### Scenario: 홈 자원 카드의 1시간

- **WHEN** 홈의 자원 카드에서 1시간을 고른다
- **THEN** 기록이 아니라 노드의 실시간 점으로 그리고, 하루 이상을 고르면 `GET /metrics/cluster`를 60초마다 읽는다

### Requirement: 웹 차트는 모르는 칸과 근사를 드러낸다

웹의 기록 차트는 표의 시각을 범위에 맞춰 표시하고 `null`인 칸을 끊어 그리며, 백분위가 근사면 `p50 ≈`·`p95 ≈`로 표시하며, `covered_from`이 있으면 그 시각 앞의 기록이 없다고 알려야 한다(SHALL).

#### Scenario: 근사 백분위

- **WHEN** 노드 상세에서 범위를 1주로 바꾸고 CPU 차트의 "표로 보기"를 누른다
- **THEN** 요약 표의 머리가 `p50 ≈`·`p95 ≈`이고, 백분위를 평균값으로 셈해 짧은 봉우리를 낮게 본다는 글이 있다
- **AND** 1시간 범위의 머리는 `p50`·`p95`다

#### Scenario: 표로 보기

- **GIVEN** 점 셋 가운데 둘째가 `null`이다
- **WHEN** "표로 보기"를 누른다
- **THEN** 차트와 같은 값이 시각마다 한 줄씩 나오고 둘째 줄의 값은 0이 아니라 `—`다

#### Scenario: 1시간 표에서 같은 분 안의 점을 구별한다

- **GIVEN** 한 칸의 현지 시각은 09시 43분 15초다
- **WHEN** 기록 차트에서 "표로 보기"를 누른다
- **THEN** 범위가 `hour`이면 15초까지 보이고 `day`이면 43분까지만 보이며 두 범위 모두 날짜는 생략한다
- **AND** `week`·`month`·`year`이면 짧은 날짜와 시각을 함께 보인다

#### Scenario: 앞쪽 기록이 없다

- **WHEN** 답에 `covered_from`이 있다
- **THEN** 차트 아래에 "{시각} 전의 기록은 없습니다."가 있다

#### Scenario: 고른 범위

- **WHEN** 노드 모니터 탭에서 1주를 고른다
- **THEN** 주소가 `?tab=monitor&range=week`가 되고, 1시간으로 돌아오면 `range`가 주소에서 빠진다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 기록은 네 층의 고정 크기 파일에 남는다 | `crates/orbivisor-types/src/metrics.rs::Tier` `crates/orbivisord/src/metrics/rrd.rs::layout` `crates/orbivisord/src/metrics/rrd.rs::write_new` `crates/orbivisord/src/metrics/rrd.rs::lb_path` `crates/orbivisord/src/metrics/rrd.rs::lb_scale_path` `crates/orbivisord/src/metrics/rrd.rs::field_id` `crates/orbivisord/src/data-format.txt` `crates/orbivisord/src/metrics/history.rs::record_lb_proxy` `crates/orbivisord/src/metrics/history.rs::read` `crates/orbivisord/src/metrics/lb_proxy.rs::members` `crates/orbivisord/src/metrics/lb_proxy.rs::all` `crates/orbivisord/src/metrics/rrd.rs::SeriesKind` | `crates/orbivisord/src/metrics/rrd.rs::file_sizes_match_design` `crates/orbivisord/src/metrics/rrd.rs::power_file_is_apart_and_reopens` `crates/orbivisord/src/metrics/rrd.rs::wrap_around` `crates/orbivisor-types/src/metrics.rs::tiers_hold_their_spans` `crates/orbivisord/src/metrics/rrd.rs::permissions` | 시험 |
| 거친 칸은 절반 이상을 알 때만 값을 가진다 | `crates/orbivisord/src/metrics/rrd.rs::close_tiers` `crates/orbivisor-types/src/metrics_math.rs::consolidate` | `crates/orbivisord/src/metrics/rrd.rs::nan_gaps_and_xff` `crates/orbivisord/src/metrics/rrd.rs::hour6_consolidates_from_min1` `crates/orbivisor-types/src/metrics_math.rs::consolidation_needs_half_the_values` | 시험 |
| 재지 못한 구간은 0이 아니라 모름이다 | `crates/orbivisord/src/metrics/rrd.rs::append` `crates/orbivisor-types/src/metrics_math.rs::to_cf` | `crates/orbivisord/tests/metrics_history.rs::history_survives_a_kill_and_restart` `crates/orbivisord/src/metrics/rrd.rs::gap_longer_than_tier_clears_it` | 시험 |
| 기록 주기는 노드 설정이 정한다 | `crates/orbivisord/src/config.rs::MetricsSection` `crates/orbivisord/src/metrics/history.rs::until_next_flush` `crates/orbivisord/src/metrics/history.rs::report` | `crates/orbivisord/src/config.rs::metrics_history_can_be_turned_off_and_its_flush_is_bounded` `crates/orbivisord/src/metrics/history.rs::flushes_follow_the_wall_clock_period` `crates/orbivisord/src/metrics/history.rs::file_failures_are_summarized_and_rate_limited` | 시험 |
| 다시 시작해도 기록이 이어진다 | `crates/orbivisord/src/metrics/history.rs::restore` `crates/orbivisord/src/metrics/history.rs::flush` `crates/orbivisord/src/metrics/history.rs::run_writer` `crates/orbivisord/src/metrics/rrd.rs::commit` | `crates/orbivisord/src/metrics/history.rs::flushed_points_survive_a_restart` `crates/orbivisord/src/metrics/rrd.rs::interrupted_before_header_loses_last_minute` `crates/orbivisord/src/metrics/history.rs::flushes_continue_while_a_scan_is_stuck` | 시험 |
| 기록을 끈 노드는 메모리의 1시간만 답한다 | `crates/orbivisord/src/metrics/history.rs::columns` `crates/orbivisord/src/metrics/history.rs::open` `crates/orbivisord/src/metrics/history.rs::lb_list` `crates/orbivisord/src/metrics/history.rs::set_lb_members` `crates/orbivisord/src/metrics/history.rs::files` | `crates/orbivisord/src/metrics/history.rs::unflushed_points_come_from_memory` | 시험 |
| 시계가 뒤로 가면 쓴 칸을 덮지 않는다 | `crates/orbivisord/src/metrics/rrd.rs::append` `crates/orbivisord/src/metrics/rrd.rs::rewind` | `crates/orbivisord/src/metrics/rrd.rs::clock_small_backward_is_skipped` `crates/orbivisord/src/metrics/rrd.rs::clock_large_backward_rewinds` `crates/orbivisord/src/metrics/history.rs::a_clock_going_back_is_skipped_or_rewound` | 시험 |
| 읽을 수 없는 기록 파일은 옆으로 옮기고 새로 시작한다 | `crates/orbivisord/src/metrics/rrd.rs::open_fields` `crates/orbivisord/src/metrics/rrd.rs::migrate` `crates/orbivisord/src/metrics/history.rs::sweep_aside` | `crates/orbivisord/src/metrics/rrd.rs::both_headers_corrupt_moves_aside` `crates/orbivisord/src/metrics/rrd.rs::newer_version_is_moved_aside` `crates/orbivisord/src/metrics/rrd.rs::migrates_added_field` `crates/orbivisord/src/metrics/history.rs::old_set_aside_files_are_removed` | 시험 |
| 풀 기록은 풀이 준비된 노드가 저마다 남긴다 | `crates/orbivisord/src/metrics/history.rs::flush` `crates/orbivisord/src/pools.rs::ready_levels` | `crates/orbivisord/src/metrics/history.rs::pools_are_written_for_every_bucket_since_the_last_flush` `crates/orbivisord/src/pools.rs::records_dir_and_nfs_pools_usable_on_this_node` | 시험 |
| VM의 기록은 VM의 노드로 따라간다 | `crates/orbivisord/src/metrics/history.rs::scan` `crates/orbivisord/src/metrics/history.rs::push` | `crates/orbivisord/tests/migration.rs::metrics_history_follows_a_live_migration` `crates/orbivisord/src/metrics/history.rs::scans_push_moved_vms_and_remove_deleted_ones` `crates/orbivisord/src/metrics/history.rs::vms_with_unflushed_points_are_pushed_after_the_flush` `crates/orbivisord/src/metrics/history.rs::allocation_files_follow_the_vm_only_to_forecast_nodes` | 시험 |
| 받은 기록은 모르는 칸만 메운다 | `crates/orbivisord/src/metrics/rrd.rs::merge` `crates/orbivisord/src/metrics/history.rs::receive` | `crates/orbivisord/src/metrics/rrd.rs::merge_fills_unknown_keeps_own_and_is_idempotent` `crates/orbivisord/src/metrics/history.rs::pushed_history_is_merged_and_bad_files_are_refused` | 시험 |
| 넘기지 못한 기록은 두고 다시 보낸다 | `crates/orbivisord/src/metrics/history.rs::push` `crates/orbivisord/src/metrics/history.rs::remove_pushed` | `crates/orbivisord/src/metrics/history.rs::a_node_with_history_off_backs_off_and_keeps_the_file` `crates/orbivisord/src/metrics/history.rs::pushes_run_together_under_a_deadline_and_refusals_back_off` `crates/orbivisord/src/metrics/history.rs::a_pushed_file_that_changed_meanwhile_is_kept` | 시험 |
| 지운 VM·풀·부하 분산기의 기록은 확인한 뒤 지운다 | `crates/orbivisord/src/metrics/history.rs::scan` `crates/orbivisord/src/metrics/history.rs::remove_gone` | `crates/orbivisord/src/metrics/history.rs::scans_push_moved_vms_and_remove_deleted_ones` | 시험 |
| 조회 범위는 이름이나 시각으로 준다 | `crates/orbivisor-api/src/metrics_history.rs::query` `crates/orbivisor-types/src/metrics.rs::validate` | `crates/orbivisor-api/tests/metrics_history.rs::node_history_is_read_with_a_range_or_a_window` `crates/orbivisor-api/src/metrics_history.rs::params_make_a_window_or_say_why_not` | 시험 |
| 범위를 담는 가장 고운 층으로 답한다 | `crates/orbivisor-types/src/metrics_math.rs::choose_tier` `crates/orbivisord/src/metrics/history.rs::build_reply` | `crates/orbivisor-types/src/metrics_math.rs::chooses_the_finest_tier_that_holds_the_range` `crates/orbivisor-types/src/metrics_math.rs::tier_choice_tolerates_a_little_clock_skew` `crates/orbivisord/src/metrics/history.rs::longer_ranges_read_minute_buckets` | 시험 |
| 답은 열과 범위 요약을 함께 준다 | `crates/orbivisord/src/metrics/history.rs::build_reply` `crates/orbivisord/src/metrics/history.rs::series` `crates/orbivisord/src/metrics/history.rs::columns` | `crates/orbivisord/src/metrics/history.rs::flushed_points_survive_a_restart` `crates/orbivisord/src/metrics/history.rs::longer_ranges_read_minute_buckets` `crates/orbivisord/src/metrics/history.rs::unflushed_points_come_from_memory` | 시험 |
| 노드 기록은 그 노드에만 묻는다 | `crates/orbivisor-api/src/metrics_history.rs::get_node_history` `crates/orbivisor-api/src/metrics_history.rs::read_history` `crates/orbivisor-api/src/metrics_history.rs::history_error` | `crates/orbivisor-api/tests/metrics_history.rs::node_history_says_why_a_node_cannot_answer` `crates/orbivisor-api/tests/two_nodes.rs::metrics_history_is_read_from_the_node_that_keeps_it` | 시험 |
| VM 기록은 VM의 노드 하나에만 묻는다 | `crates/orbivisor-api/src/metrics_history.rs::get_vm_history` | `crates/orbivisor-api/tests/metrics_history.rs::vm_history_asks_the_owner_node` | 시험 |
| 풀 기록은 준비된 노드 하나에 묻는다 | `crates/orbivisor-api/src/metrics_history.rs::get_pool_history` `crates/orbivisor-api/src/metrics_history.rs::pool_reader` | `crates/orbivisor-api/src/metrics_history.rs::pool_history_asks_this_node_first_then_by_name` `crates/orbivisor-api/tests/metrics_history.rs::pool_history_asks_a_node_where_the_pool_is_ready` | 시험 |
| 기록은 그 대상을 볼 수 있는 사용자만 읽는다 | `crates/orbivisor-api/src/authz_routes.rs` | `crates/orbivisor-api/tests/permissions.rs::metrics_follow_objects_and_the_root` | 시험 |
| 클러스터 요약은 볼 수 있는 VM과 풀만 준다 | `crates/orbivisor-api/src/metrics_history.rs::get_cluster_history` `crates/orbivisor-api/src/authz_routes.rs` | — | 코드 |
| 클러스터 열은 노드 열의 합이다 | `crates/orbivisor-types/src/metrics_math.rs::cluster_sum` `crates/orbivisor-api/src/metrics_history.rs::merge_digest` | `crates/orbivisor-api/src/metrics_history.rs::digest_sums_aligned_nodes_and_sorts_out_the_rest` | 시험 |
| 답하지 못한 노드가 있어도 요약은 답한다 | `crates/orbivisor-api/src/metrics_history.rs::digest` `crates/orbivisor-api/src/metrics_history.rs::merge_digest` | `crates/orbivisor-api/tests/metrics_history.rs::the_cluster_digest_sums_nodes_and_is_cached_for_ten_seconds` `crates/orbivisor-api/src/metrics_history.rs::digest_sums_aligned_nodes_and_sorts_out_the_rest` `crates/orbivisor-api/src/metrics_history.rs::a_tie_prefers_this_node_and_nobody_answering_still_has_a_grid` | 시험 |
| 요약의 노드 줄과 상위 VM은 수가 정해져 있다 | `crates/orbivisor-api/src/metrics_history.rs::merge_digest` `crates/orbivisor-types/src/metrics_math.rs::merge_top` | `crates/orbivisor-api/src/metrics_history.rs::more_than_twenty_nodes_keep_the_busiest_rows` `crates/orbivisor-api/src/metrics_history.rs::digest_sums_aligned_nodes_and_sorts_out_the_rest` | 시험 |
| 요약의 풀은 지금 사용량이다 | `crates/orbivisor-api/src/metrics_history.rs::pool_usage` | `crates/orbivisor-api/src/metrics_history.rs::pool_usage_counts_shared_pools_once_and_sums_local_ones` | 시험 |
| 같은 조건의 요약은 10초 동안 다시 모으지 않는다 | `crates/orbivisor-api/src/metrics_history.rs::cached_digest` `crates/orbivisor-api/src/fan_out.rs::gather` | `crates/orbivisor-api/src/metrics_history.rs::a_slow_digest_does_not_block_other_keys_and_is_shared` `crates/orbivisor-api/src/metrics_history.rs::the_digest_cache_keeps_ten_seconds_and_a_bounded_number_of_keys` `crates/orbivisor-api/src/metrics_history.rs::three_hundred_nodes_are_asked_32_at_a_time_and_the_answer_stays_small` | 시험 |
| 기록 명령은 범위 요약 표를 보인다 | `crates/orbivisorctl/src/metrics.rs::history` `crates/orbivisorctl/src/metrics.rs::history_table` | `crates/orbivisorctl/src/cli.rs::stats_with_a_range_call_the_history_routes` `crates/orbivisorctl/src/metrics.rs::history_tables_show_each_field_with_units` `crates/orbivisorctl/src/metrics.rs::range_arguments_become_the_query` | 시험 |
| 노드 이름 없이 범위를 주면 클러스터 요약 표를 보인다 | `crates/orbivisorctl/src/metrics.rs::cluster_history` `crates/orbivisorctl/src/metrics.rs::cluster_tables` | `crates/orbivisorctl/src/metrics.rs::the_cluster_digest_is_summarised` `crates/orbivisorctl/src/cli.rs::stats_with_a_range_call_the_history_routes` | 시험 |
| 웹 차트는 1시간만 5초마다 다시 읽는다 | `web/src/charts/metrics.ts::refetchMs` `web/src/charts/metrics.ts::useHistoryStream` `web/src/dashboard/ResourcesWidget.tsx::BigChart` `web/src/lb/monitor/monitor.ts::useLbMetrics` `web/src/lb/monitor/monitor.ts::useLbRates` | `web/src/charts/metrics.test.ts` `web/src/api/LiveProvider.test.tsx` `web/src/nodes/NodeDetailPage.test.tsx` | 시험 |
| 웹 차트는 모르는 칸과 근사를 드러낸다 | `web/src/charts/MetricChart.tsx::MetricChart` `web/src/charts/MetricChart.tsx::timeText` `web/src/charts/TimeChart.tsx::toData` `web/src/charts/useTimeRange.ts::useTimeRange` | `web/src/nodes/NodeDetailPage.test.tsx` `web/src/vms/VmMetrics.test.tsx` `web/src/charts/timeText.test.ts` | 시험 |

## 확인 메모

- **계보**: 계획 60(설계 `docs/superpowers/specs/2026-11-18-dashboard-metrics-notifications-design.md` §5~7)이 기록 파일, 노드 사이 넘기기, 기록 조회와 클러스터 요약을
  만들었다. 계획 62가 클러스터 요약의 상위 VM·풀을 권한으로 거르게 했고, 계획 81이 할당·프로비전 열을 따로 둔 파일(`metrics/alloc/`)로 더했으며, 계획 101이 노드 기록을
  노드의 읽기 권한으로 바꿨다. 계획 93·94의 전력·GPU 기록은 같은 파일 형식을 쓰지만 주인이 다르다(아래).
- **문서와 코드의 차이**:
  - `docs/guide/folders.md` 지표 줄 — "노드 지표·`/metrics/cluster`는 루트 `cluster.read`" — 노드 기록은 그 노드의 읽기 권한을 본다(경로표 `Read(Node)`). 같은 문서의
    호스트 폴더 절은 노드 지표를 `system.read`로 적어 맞다(대장 `D-537`).
  - `docs/guide/cluster.md` 클러스터 요약 — `GET /metrics/cluster`가 "노드 읽기 권한" — 루트 `cluster.read`다.
  - 같은 절 — "한 API 노드의 요약은 한 번에 하나만 모은다" — 조건마다 한 번이고 다른 조건의 모으기는 함께 돈다.
  - 같은 문서 기록 파일 절 "VM을 따라간다" — 받는 노드가 기록을 껐으면 "다음 차례에 다시 한다" — 거절할 때마다 두 배로 늦춘다(같은 절 끝의 "기록을 끈 노드로 옮긴 VM"은 맞다).
  - `crates/orbivisor-api/src/metrics_history.rs`의 API 설명 — 노드 열 9개, VM 열 8개, 풀은 `pool_used`·`pool_total` — 답에는 `vcpus_alloc`·`mem_alloc`, `pool_prov`가 더 있다.
  - 같은 파일 `DigestSlot`의 주석 — 캐시는 채운 때부터 10초 — 시각을 모으기 시작 전에 잡으므로, 느린 노드를 5초 기다린 답은 약 5초만 쓴다.
  - `docs/guide/cluster.md` 기록 파일 절 "VM을 따라간다" — VM이 이 노드를 떠난 것을 보면 30초 뒤에 훑는다 — 이 노드에 기록이 있는 VM이 어떻게 바뀌거나 지워져도 30초 뒤로 앞당긴다.
  - 같은 문서 지표 절 첫머리 — 기록 조회·클러스터 요약은 모든 노드가 이 버전이어야 한다 — 조회는 물을 노드 하나의 기능만 보고, 요약은 옛 노드를 빼고 답한다. 모든 노드를 보는
    것은 설정 `prometheus`다.
  - 같은 문서 웹 화면 절 "차트" — 1시간 범위는 5초마다 다시 읽는다 — 지표 스트림을 받는 노드·VM 차트는 60초마다 읽고, 홈 자원 카드의 1시간은 기록을 읽지 않는다.
  - `crates/orbivisor-peer/src/metrics.rs`의 `MAX_HISTORY_BYTES` 주석 — VM 파일은 420 KiB — 할당 칸은 따로 둔 파일이라 VM 파일은 336 KiB다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 부하 분산기 세 종류의 파일 배치·기록을 끈 경우·정리 및 차트 조회 주기는 코드로 확인했다. VM의 정리 시험은 부하 분산기 파일을 만들지 않는다.
  - 다시 시작해도 기록이 이어진다: 멈출 때 "측정이 끝난 뒤"의 순서(시험은 마지막 기록과 기다리지 않는 것만 본다), "쓰는 도중에 끊겼다"의 꽉 찬 파일.
  - 기록은 네 층의 고정 크기 파일에 남는다: "위트니스 노드"(위트니스의 시작 경로에 기록을 여는 곳이 없다).
  - 기록 주기는 노드 설정이 정한다: "쓰지 못하는 파일이 있다"에서 나머지 파일을 쓰는 것과 다시 쓰지 않는 것(시험은 경고의 수와 간격만 본다).
  - 기록을 끈 노드는 메모리의 1시간만 답한다: "하루 범위", "풀 기록", "기록 디렉터리를 만들지 못했다".
  - 읽을 수 없는 기록 파일은 옆으로 옮기고 새로 시작한다: 정리가 이 규칙을 부르는 것(시험은 지우는 함수만 본다).
  - 풀 기록은 풀이 준비된 노드가 저마다 남긴다: "준비되지 않은 풀"의 구간이 모름이 되는 것(시험은 준비된 풀만 기록에 넘기는 것을 본다), "여러 노드가 쓰는 공유 풀".
  - VM의 기록은 VM의 노드로 따라간다: 정리의 10분 주기(시험은 주기를 줄여 본다), 끝나지 않은 Task가 있을 때 보내지 않는 것.
  - 넘기지 못한 기록은 두고 다시 보낸다: 두 배씩 하루까지 늘리는 것(시험은 첫 10분만 본다).
  - 지운 VM·풀·부하 분산기의 기록은 확인한 뒤 지운다: "리더에게 확인하지 못했다".
  - 답은 열과 범위 요약을 함께 준다: "칸의 이름"의 전체 목록, "아는 칸이 하나도 없다"의 `covered_from`과 요약 값.
  - 노드 기록은 그 노드에만 묻는다: 5초 안에 답하지 않는 것(시험은 멈춘 노드만 본다).
  - VM 기록은 VM의 노드 하나에만 묻는다: "VM의 노드가 클러스터에 없다".
  - 풀 기록은 준비된 노드 하나에 묻는다: "노드 로컬 풀", "준비된 노드가 모두 꺼졌거나 옛 버전이다".
  - 기록은 그 대상을 볼 수 있는 사용자만 읽는다: "볼 수 없는 노드"(시험은 실시간 지표 경로로 본다), 풀.
  - 노드 이름 없이 범위를 주면 클러스터 요약 표를 보인다: "JSON 출력".
  - 웹 차트는 1시간만 5초마다 다시 읽는다: "점을 밀어 받는 중이다"의 60초 간격(이어 붙이기는 시험이 본다), "홈 자원 카드의 1시간".
  - 웹 차트는 모르는 칸과 근사를 드러낸다: 시각을 표에 그리는 것과 1주 이상 범위의 날짜, `null`을 끊어 그리는 것, "앞쪽 기록이 없다", "고른 범위"에서 1시간으로 돌아온 주소. `timeText` 함수 시험은 로캘 `en-GB`를 직접 넘겨 1시간의 `09:43:15`와 1일의 `09:43`을 확인한다.
  - 클러스터 요약의 근거는 `코드`다. 403·401과 200은 시험(`history_needs_read_permission`, `metrics_follow_objects_and_the_root`)이 보지만 `top`·`pools`에서 빠지는 것은 보지 않는다.
- **다루지 않는 것**:
  - 5초 점을 재는 방법과 실시간 값, 노드 이름도 범위도 없는 `node stats`와 범위 없는 `vm stats`(마지막 점, `--watch`) — `metrics`, 점을 밀어 주는 스트림 — `watch-stream`
  - 설정 `prometheus`를 바꿀 때의 기능 검사 — `cluster-settings`, Prometheus 끝점 — `prometheus`
  - 홈 화면의 배치 — `home-dashboard`, 노드 상세의 다른 탭 — `nodes`
  - 전력 기록(`metrics/power/`) — `energy`, GPU 기록(`metrics/gpu/`, `metrics/vm-gpu/`, `/metrics/gpu`, `/metrics/vm-gpu`) — `gpu-monitoring`
  - 할당·프로비전 값을 세는 법과 기록으로 하는 용량 예측 — `capacity`, 사용량 계량 — `usage-metering`, VM 모니터 탭의 사용량 보기와 네트워크 차트 머리의 기간 합 — `usage-reports`
  - 기록이나 점으로 거는 경보 — `alert-rules`, VM 모니터 탭의 흐름 보기 — `flow-observe`
  - Task가 끝났는지의 공통 규칙 — `tasks`, 권한을 셈하는 방식 — `effective-permissions`, 마이그레이션 자체 — `live-migration`
- **남은 의문**(`Q-1951`은 실행 확인, 나머지는 코드 대조):
  - `Q-1951`. `web/src/charts/TimeChart.tsx::timeAxisValues`는 언어별 `Intl.DateTimeFormat`으로 눈금을 만든다. `web/src/charts/TimeChart.test.ts`에서 같은 한국어 시각을 Node 22.23.2와 ICU 78.2는 `PM 1:40`, Node 24.12.0과 ICU 77.1은 `오후 1:40`으로 표시한다. 시험은 두 번째 표기를 기대한다. 실제 브라우저별 표시는 확인하지 않았다.
  - 결함 의심: VM 기록 파일 하나를 읽지 못하면 그 노드 전체가 클러스터 요약에서 빠진다. 지금 동작 — 상위 VM을 고르다 파일 하나에서 입출력 오류가 나면 노드의 답 전체가 오류가 되어,
    노드 열이 멀쩡해도 `unreachable`에 들고 합에서 빠진다. 의심하는 까닭 — 같은 파일들을 더하는 용량 예측(`demand`)은 그 VM만 빼고 경고한다. 앵커 —
    `crates/orbivisord/src/metrics/history.rs::top_vms`, `crates/orbivisord/src/metrics/history.rs::demand`.
  - 결함 의심: CLI 요약 표가 계획 81의 열을 단위 없이 보인다. 지금 동작 — `pool stats`의 `pool_prov`와 `node stats`·`vm stats`의 `mem_alloc`이 MiB 값인데 `6144.0`처럼 나오고, 같은 표의
    `pool_used`는 `6.0GiB`다. 의심하는 까닭 — 단위 표와 칸 순서가 계획 60의 칸만 안다. 앵커 — `crates/orbivisorctl/src/metrics.rs::value_cell`, `crates/orbivisorctl/src/metrics.rs::FIELD_ORDER`.
  - 결함 의심: 열려 있던 기록 파일이 짧아지면 조회가 500이 아니라 400 `invalid_request`가 된다. 지금 동작 — 짧은 파일·깨진 데이터의 오류를 잘못된 조회와 같은 갈래로 바꾼다. 의심하는 까닭 —
    `history_error`의 주석은 파일 오류를 500으로 적는다. 앵커 — `crates/orbivisord/src/metrics/history.rs::io_error`.
  - 결함 의심: 시계가 1시간 이상 뒤로 가면 풀 기록이 되돌려지지 않는다. 지금 동작 — 풀과 풀 프로비전은 파일의 마지막 칸 뒤만 쓸 칸으로 고르므로, 마지막 칸이 미래이면 시계가 그 시각을
    따라잡을 때까지 아무것도 쓰지 않고 경고도 없다. 의심하는 까닭 — 설계 §5의 시계 규칙은 층마다의 일반 규칙이고 노드·VM 기록은 되돌린다. 앵커 —
    `crates/orbivisord/src/metrics/history.rs::flush`.
  - 결함 의심: 기록을 끈 노드가 공유 풀의 기록 조회에 빈 답을 준다. 지금 동작 — `history = false`인 노드도 기능 `metrics-history`를 알리므로 물을 노드로 뽑히고, 같은 풀을 기록한 다른 노드가
    있어도 모든 칸이 `null`인 200을 까닭 없이 준다. 의심하는 까닭 — 노드를 고르는 규칙은 기록을 아는 노드를 찾으려는 것이고, 설계가 기능 이름을 나누지 않은 까닭은 VM 기록 넘기기만
    다룬다. 앵커 — `crates/orbivisor-api/src/metrics_history.rs::pool_reader`, `crates/orbivisord/src/metrics/history.rs::columns`.
  - 시계가 1시간 안쪽으로 앞선 노드에서 VM 기록을 받으면 합친 파일의 마지막 칸이 받은 노드의 지금보다 뒤가 되어, 따라잡을 때까지 받은 노드가 잰 점을 파일에 쓰지 않는다. 설계의 두 규칙(합칠 때
    마지막 칸은 큰 쪽, 1시간 미만 뒤의 점은 쓰지 않음)을 따른 결과이고, 그 칸에는 옛 노드가 앞선 시각으로 적은 값이 남는다. 이 결과까지 의도했는지는 문서에 없다.
  - 머리는 온전하고 뒤가 잘린 VM 기록 파일을 받으면 거절하지만, 자기 파일이 없던 노드에는 빈 기록 파일이 남는다. 있던 파일의 값은 바뀌지 않는다.
  - 요약의 상위 VM은 10개를 먼저 고른 뒤 권한으로 거르므로, 일부 VM만 보는 사용자에게는 볼 수 있는 VM이 더 있어도 10개보다 적게 나온다. 의도인지 문서에서 찾지 못했다.
  - 노드가 VM 목록을 읽지 못하면 상위 VM도 없는 것으로 답한다. 원인은 대장 `Q-438`과 같다.
  - `history = false`로 바꾸면 넘기기와 정리도 돌지 않아, 앞서 쓴 파일은 옮긴 VM의 새 노드로 가지 않고 지운 VM의 것도 남는다. 다시 켜면 이어지는 것으로 읽히지만 시험은 없다.
  - 이미 대장에 있는 것: 주인 노드가 답하지 못하면 `GET /vms/{key}/metrics/history`의 오류 글에 노드 이름이 든다(`Q-1428`). 앵커 —
    `crates/orbivisor-api/src/metrics_history.rs::history_error`.
  - 클러스터에서 뺀 노드의 기록 파일은 그 노드의 디스크에 남는다. 떠날 때 지우는 것은 인증서와 클러스터 저장소뿐이다(`crates/orbivisord/src/member.rs::close`). API는 노드 리소스가 없으면 404다.
