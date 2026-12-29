# lb-metrics

> 기준 main `93aabc94` (2026-12-29) · 도메인 network · 계보 계획 60·67·156·178-1·178-4 · 안내서 `docs/guide/network.md#부하-분산-모니터링`

## Purpose

운영자는 SDN 부하 분산기의 새 연결과 열린 연결, 양방향 통신량을 기간별로 보고 리스너와 규칙별로 각 대상이 맡은 몫을 확인한다.
노드마다 측정한 통신량을 합치고, 자동 확장을 설정한 경우에는 당시 리더가 기록한 멤버 수와 사용률, 늘림·줄임·실패를 함께 보여 준다.

## Requirements

### Requirement: 노드는 부하 분산 지표 지원 여부를 알린다

노드는 등록하거나 기능 목록을 갱신할 때 `lb-metrics`를 상태의 `features`에 넣어야 한다(SHALL).

#### Scenario: 이전 리더가 기능 목록을 덮어썼다

- **WHEN** 이 판의 노드가 지워진 기능 목록을 갱신한다
- **THEN** 목록에 `lb-metrics`가 다시 들어간다
- **AND** 위트니스도 기능을 알리지만 통신 측정에 참여하지 않는다

### Requirement: Linux 노드는 측정할 VIP가 있을 때만 연결 표를 읽는다

노드 데몬은 Linux에서 5초마다 부하 분산기와 VM 목록으로 VIP 표를 만들고 표에 항목이 있을 때만 이 노드의 conntrack을 읽어야 한다(SHALL).

#### Scenario: 첫 측정과 다음 측정

- **WHEN** 측정기가 시작해 처음으로 연결 표를 읽는다
- **THEN** 이미 있는 연결을 비교 기준으로 삼고 기록과 멤버별 수치를 내지 않는다
- **AND** 두 번째 성공부터 두 번 읽기를 마친 시각 사이의 실제 경과 초로 초당 값을 구하며 놓친 주기를 몰아서 실행하지 않는다

#### Scenario: 마지막 리스너가 사라졌다

- **GIVEN** 앞서 연결 표를 한 번 이상 읽었다
- **WHEN** VIP 표가 비게 된다
- **THEN** 연결별 비교 기준, 최근 측정 묶음과 공개할 멤버 표를 비우고 다음 첫 읽기부터 다시 시작한다
- **AND** 두 목록 중 하나를 읽지 못한 회차에는 기존 기준을 그대로 두고 건너뛴다

#### Scenario: 측정기 수명

- **WHEN** Linux가 아닌 노드에서 측정기를 시작한다
- **THEN** 연결을 읽지 않고 대기한다
- **AND** 서비스 종료 시에는 운영체제와 관계없이 측정 작업을 중단한다

### Requirement: 목적지 변환 표시가 있는 IPv4 연결을 읽는다

드라이버는 Netlink로 IPv4 연결을 요청하고 `ct_mark`의 `0x2` 비트가 켜져 있으며 커널 번호와 양방향 주소·포트를 읽을 수 있는 항목만 취해야 한다(SHALL).

#### Scenario: 원래 목적지와 실제 멤버

- **WHEN** 표시 값이 2인 TCP 항목에서 원래 방향이 `10.0.0.1:60238` → `10.0.0.100:80`이고 응답 출발지가 `10.0.0.3:8080`이다
- **THEN** 원래 출발지는 클라이언트, 원래 목적지는 VIP, 응답 출발지는 멤버로 읽는다
- **AND** `CTA_ID`가 77이고 두 방향 바이트 수가 500·9,000이면 그대로 보관한다

#### Scenario: 다른 표시와 누락된 속성

- **WHEN** 표시 0과 6인 항목이 함께 온다
- **THEN** 6인 항목만 남긴다
- **AND** 필수 주소·포트나 번호가 빠지면 그 항목을 빼고, 바이트 속성만 없으면 해당 방향을 0으로 읽는다

#### Scenario: 여러 데이터그램과 오류

- **WHEN** `CTA_MARK`와 `CTA_MARK_MASK`를 모두 2로 요청한다
- **THEN** 한 번의 수신에 2초 한도와 64 KiB 버퍼를 쓰고 `NLMSG_DONE`까지 여러 응답을 누적한다
- **AND** `NLMSG_ERROR`의 오류 번호나 16바이트 헤더가 알린 본문 길이 부족은 읽기 실패로 돌린다

### Requirement: 연결별로 새로 생긴 것과 늘어난 바이트만 센다

드라이버는 커널 번호, 프로토콜, VIP·멤버·클라이언트의 주소와 포트를 합쳐 같은 연결을 가리고 직전 읽기와의 차이를 멤버별로 더해야 한다(SHALL).

#### Scenario: 같은 포트를 다시 썼다

- **GIVEN** 첫 읽기에서 번호 1의 TCP 연결이 상태 3이고 받은 바이트는 100이다
- **WHEN** 다음에 1은 상태 7에 150바이트이고 같은 출발지의 새 번호 2가 다른 멤버로 30바이트를 보낸 상태 3으로 두 번 보인다
- **THEN** 첫 멤버는 새 연결 0, 열린 연결 0, 받은 양 50바이트다
- **AND** 두 번째 멤버는 새 연결 1, 열린 연결 1, 받은 양 30바이트다

#### Scenario: 두 방향 중 한쪽 계수만 줄었다

- **WHEN** 같은 연결의 누적 수치가 100·900에서 20·950으로 바뀐다
- **THEN** 이번 증분은 0·50이고 다음 비교의 기준은 20·950이다
- **AND** 한 번 읽은 표에 같은 연결이 여러 번 나오면 처음 항목만 합산하고 마지막 항목의 바이트를 다음 비교에 쓴다

#### Scenario: 열린 연결과 새 연결을 따로 센다

- **WHEN** 이전에 없던 항목 셋이 TCP 상태 3, TCP 상태 7, TCP 상태 정보 없는 UDP로 들어온다
- **THEN** 새 연결은 3, 열린 연결은 2다
- **AND** 상태 정보가 없으면 열린 것으로 세고 두 번 읽는 사이에 생겼다가 항목까지 사라진 연결은 세지 못한다

### Requirement: 프로토콜과 VIP가 겹치면 멤버로 주인을 가린다

측정기는 프로토콜·VIP 주소·리스너 포트로 부하 분산기를 하나로 정할 수 없을 때만 멤버의 IPv4와 포트까지 대조해 하나로 정해지는 연결만 포함해야 한다(SHALL).

#### Scenario: 안팎 VIP와 복제 VM

- **WHEN** 직접 나누는 리스너 `tcp/80`에 안팎 VIP가 있고 자동 확장으로 서비스 중인 복제 VM이 붙어 있다
- **THEN** 두 VIP에 실제 적용하는 멤버 목록을 쓰며 NIC 멤버는 VM과 MAC으로 찾은 NIC의 첫 IPv4를 쓴다
- **AND** IPv4를 찾지 못한 NIC는 멤버 주소에서 빠지고 주소 멤버는 지정한 IPv4와 포트를 쓴다

#### Scenario: 프록시가 VIP를 넘겨받았다

- **WHEN** `serving`이 참이고 `in-service` 프록시 둘이 `tcp/80`을 맡는다
- **THEN** 연결 표의 VIP 소유자를 가릴 때 앞단 멤버에는 프록시 두 대의 80번을 쓴다
- **AND** 규칙 뒤의 실제 대상은 별도 프록시 통계에서 센다

#### Scenario: 두 네트워크에 같은 VIP가 있다

- **GIVEN** 같은 `tcp/80` VIP를 쓰는 부하 분산기 A와 B 중 `10.0.0.2:80`은 B만, `10.0.0.9:80`은 둘 다 쓴다
- **WHEN** 연결의 멤버가 차례로 `10.0.0.2:80`, `10.0.0.9:80`, 둘 다 쓰지 않는 `10.0.0.7:80`이다
- **THEN** 첫 연결만 B에 넣고 나머지 둘은 어디에도 넣지 않는다

#### Scenario: VIP가 하나뿐이다

- **WHEN** 해당 VIP·포트에 TCP 리스너 하나만 있고 뗀 멤버로 가던 TCP 연결이 남아 있다
- **THEN** 남은 연결도 그 부하 분산기 전체 수치에 넣는다
- **AND** 같은 VIP·포트의 UDP 연결이나 TCP(6)·UDP(17) 외의 프로토콜은 이 리스너에 넣지 않는다

### Requirement: 연결 표를 읽지 못하면 그 표에서 얻은 멤버 수치를 비운다

측정기는 conntrack 읽기가 실패하면 앞단 기록을 건너뛰고 연결 표에서 얻은 멤버 수치만 비우되 다음에 성공하면 직전 성공 때의 기준으로 계산해야 한다(SHALL).

#### Scenario: 연속해서 실패했다

- **WHEN** 정상 측정 뒤 두 번 실패하고 15초 만에 다시 읽는다
- **THEN** 연속 실패 중 첫 번만 경고하고 이번 증분은 15초로 나누며 직전까지 모은 최근 측정도 함께 쓴다
- **AND** 읽기가 성공하면 다음 실패를 다시 경고할 수 있다

#### Scenario: 읽기 작업 자체가 비정상 종료됐다

- **WHEN** 별도 작업이 실패해 `JoinError`를 받는다
- **THEN** 경고를 남기고 비교 기준·측정 묶음·마지막 성공 시각을 초기화한다
- **AND** 이 분기에서는 공개할 표를 바꾸는 `set_lb_members`를 부르지 않아 직전 멤버 표가 남을 수 있다

### Requirement: 바이트를 셀 수 없는 회차는 통신량 기록을 비운다

측정기는 연결 표를 읽기 전에 `nf_conntrack_acct`가 꺼져 있으면 켜고 이 설정을 읽거나 켜지 못하면 해당 회차의 부하 분산기 기록에서 두 방향 통신량을 모름으로 두어야 한다(SHALL).

#### Scenario: 커널 설정이 꺼져 있다

- **WHEN** `/proc/sys/net/netfilter/nf_conntrack_acct`를 읽은 값에서 공백을 떼면 `0`이다
- **THEN** `1`을 쓰며 이미 켜져 있으면 쓰지 않는다
- **AND** 켜기 전에 생겨 바이트 속성이 없는 연결도 새 연결과 열린 연결을 셀 때는 대상이다

#### Scenario: 설정을 바꿀 수 없다

- **WHEN** 설정 쓰기는 실패했으나 연결 표는 읽었고 비교할 이전 표가 있다
- **THEN** `lb_new`와 `lb_open`은 계산하고 `lb_in`과 `lb_out`은 모름으로 기록한다
- **AND** 별도의 멤버 표는 바이트 속성에서 읽은 수치를 계속 합산하며 해당 속성이 없는 항목만 있으면 두 바이트 값 모두 0이다

### Requirement: 통신 기록은 안팎 VIP의 같은 리스너를 합친다

측정기는 같은 부하 분산기의 리스너와 멤버 주소·포트가 같으면 안팎 VIP의 값을 합치고 전체 새 연결과 양방향 바이트를 초당 값으로, 열린 연결을 현재 수로 기록해야 한다(SHALL).

#### Scenario: 5초 동안 두 멤버가 통신했다

- **WHEN** 두 멤버의 새 연결이 10·5, 열린 연결이 4·2, 받은 양이 1,000·500바이트, 보낸 양이 2,000·1,000바이트다
- **THEN** `lb_new`는 3, `lb_open`은 6, 클라이언트에서 멤버로 향한 `lb_in`은 300, 반대 방향 `lb_out`은 600이다
- **AND** VIP 표에는 있으나 통신이 없는 다른 부하 분산기는 바이트를 셀 수 있으면 네 값 모두 0이다

### Requirement: 멤버별 최근 수치는 최대 열두 번의 측정으로 계산한다

측정기는 전체 기록과 별도로 최근 12회까지의 새 연결과 바이트 합을 총 경과 초로, 열린 연결 합을 측정 횟수로 나눈 값을 메모리에 유지해야 한다(SHALL).

#### Scenario: 두 회차 중 한 번만 보인다

- **WHEN** 5초 동안 새 연결 10과 열린 연결 4가 잡힌 멤버가 다음 5초 동안 보이지 않는다
- **THEN** 그 멤버의 `new`는 1, `open`은 2다
- **AND** 이후 12회 동안 한 번도 보이지 않으면 그 멤버는 노드의 최근 측정 표에서 빠진다

#### Scenario: 측정 간격이 다르다

- **WHEN** 5초와 10초 두 회차에 같은 멤버의 수신 증분이 100·200바이트이고 열린 연결이 2·6이다
- **THEN** `bytes_in`은 초당 20바이트이고 `open`은 4다
- **AND** 이 표는 최근 12회가 60초를 넘더라도 회차 수로 자른다

### Requirement: 통신과 자동 확장 및 프록시 기록을 나눠 보관한다

노드는 기록을 켰을 때 부하 분산기 UUID마다 통신 네 열과 자동 확장 여섯 열, 프록시 여덟 열을 별도의 RRD 파일에 기록해야 한다(SHALL).

#### Scenario: 파일의 종류와 열 번호

- **WHEN** 같은 부하 분산기에 통신과 자동 확장의 점이 생긴다
- **THEN** `data_dir/metrics/lb/<id>.rrd`는 종류 10, 열 번호 30~33이 차례로 `lb_new`·`lb_open`·`lb_in`·`lb_out`이다
- **AND** `data_dir/metrics/lb-scale/<id>.rrd`는 종류 11, 열 번호 34~39가 차례로 `lb_members`·`lb_cpu`·`lb_memory`·`lb_scale_out`·`lb_scale_in`·`lb_scale_failed`다
- **AND** 프록시 통계가 생기면 `data_dir/metrics/lb-proxy/<id>.rrd`에 종류 12, 열 번호 40부터 47까지 `lb_requests`·`lb_2xx`·`lb_3xx`·`lb_4xx`·`lb_5xx`·`lb_tls_failed`·`lb_answered`·`lb_wait_ms` 순으로 쓴다

#### Scenario: 기록할 디렉터리가 없다

- **WHEN** `[metrics] history = false`이거나 시작할 때 기록 디렉터리를 만들지 못한다
- **THEN** 세 파일 모두 쓰지 않으며 저장된 점을 읽어 오지도 않는다

#### Scenario: 같은 칸에 두 번 넣으려 한다

- **WHEN** 리더가 보낸 자동 확장 두 점 가운데 첫 점은 방금 쓴 5초 칸에 속하고 두 번째는 그다음 칸에 속한다
- **THEN** 같은 칸의 첫 점은 이미 적은 값을 유지하고 다음 칸의 점만 새로 쓴다
- **AND** 회차가 비어서 건너뛴 5초 칸은 모름으로 두며 멤버별 최근 수치는 이 파일들에 쓰지 않는다

### Requirement: 부하 분산기를 지운 뒤에 세 종류의 기록 파일을 정리한다

노드는 연달아 두 번의 조사에서 부하 분산기가 없고 그 UUID를 대상으로 한 미완료 Task도 없는 파일을 최신 상태 확인과 삭제 직전 재조회까지 거쳐 정리해야 한다(SHALL).

#### Scenario: 자동 확장만 해제했다

- **WHEN** 부하 분산기는 남겨 두고 자동 확장을 해제한다
- **THEN** 그 UUID의 `lb`·`lb-scale`·`lb-proxy` 파일 모두 삭제 후보에서 제외한다

#### Scenario: 부하 분산기도 지웠다

- **WHEN** 두 번째 조사에서 삭제 후보인 파일에 대해 리더 확인 읽기(`read_index`)가 성공한다
- **THEN** UUID로 다시 조회해 여전히 부하 분산기가 없을 때만 해당 파일을 지운다
- **AND** 별도로 세 디렉터리의 UUID 파일 옆에 남은 임시 파일·옮겨 둔 파일은 수정 뒤 30일이 지나면 정리한다

### Requirement: 두 조회 모두 부하 분산기 읽기 권한을 적용한다

API는 `GET /load-balancers/{key}/metrics`와 `GET /metrics/load-balancers`에서 인증한 주체가 `system.read`를 가진 부하 분산기의 지표만 보내야 한다(SHALL).

#### Scenario: 부하 분산기를 읽을 수 있다

- **WHEN** `front`를 읽을 수 있는 사용자가 이름 또는 UUID로 상세를 요청하고 지표를 제공하는 노드가 응답한다
- **THEN** 200이며 목록에서도 해당 기록의 키는 부하 분산기의 UUID다

#### Scenario: 네트워크만 읽을 수 있다

- **WHEN** 부하 분산기 권한이 없는 사용자가 `front`의 상세와 전체 목록을 각각 요청한다
- **THEN** 상세는 없는 이름을 요청한 것과 같은 404 `not_found`이고 목록은 노드에 묻지 않고 200 `{"start":0,"step_ms":0,"items":{}}`다
- **AND** 인증 정보 없이 요청하면 두 경로 모두 401 `unauthorized`다

### Requirement: 상세는 같은 기간과 점 수로 두 기록을 요청한다

API는 상세의 통신과 자동 확장에 공통 기록 조회 조건을 적용하며 기간을 생략하면 지난 1시간, 점 수를 생략하면 최대 300점을 요청해야 한다(SHALL).

#### Scenario: 기간 이름 또는 직접 정한 구간

- **WHEN** `range`로 `hour`·`day`·`week`·`month`·`year` 중 하나를 보낸다
- **THEN** 요청을 받은 노드의 현재 시각에서 각각 1시간·1일·7일·30일·365일을 거슬러 올라간다
- **AND** `range` 없이 `from`과 `until`을 유닉스 밀리초로 보낼 수 있고 `from`만 보내면 끝은 현재 시각이다

#### Scenario: 범위와 점 수 오류

- **WHEN** `range=day&from=1`, `until=10`, `from=10&until=10`, 기간 366일 초과, `points=0` 또는 `points=1001`을 보낸다
- **THEN** 각각 400 `invalid_request`다
- **AND** 모르는 매개변수와 잘못된 기간 이름도 400이고 시작이 끝보다 이르며 366일 이내인 구간은 `points` 1~1,000을 받는다

### Requirement: API는 기록을 아는 작업 노드에 나누어 묻는다

요청받은 API는 위트니스를 빼고 `lb-metrics`와 `metrics-history`를 모두 알리는 노드에만 범위별로 동시에 최대 32개씩 기록을 요청해야 한다(SHALL).

#### Scenario: 새 노드와 이전 노드가 섞였다

- **WHEN** 통신은 `lb`와 UUID, 자동 확장은 `lb_scale`과 UUID, 목록은 `lb_list`로 조회한다
- **THEN** 기능 하나라도 빠진 노드와 기록 읽기가 `Unsupported`를 반환한 노드는 지원하지 않는 것으로 분류한다
- **AND** 이 노드의 기록은 로컬 제공자에서 읽고 제공자가 없으면 역시 지원하지 않는 것으로 분류한다

#### Scenario: 다른 노드와 통신할 수 없다

- **WHEN** 지원하는 다른 노드가 오프라인이거나 노드 간 연결 수단·주소가 없거나 원격 읽기가 5초를 넘긴다
- **THEN** 응답하지 않은 노드로 분류한다
- **AND** 통신과 볼 수 있는 자동 확장 기록은 각각 병렬로 묻는다

### Requirement: 상세는 같은 시간 칸을 쓰는 통신 응답만 받아들인다

API는 이 노드 우선, 그 뒤는 노드 이름순으로 처음 성공한 통신 응답과 `tier`·`start`·`step_ms`가 모두 같은 응답만 합쳐야 한다(SHALL).

#### Scenario: 답이 도착한 순서가 다르다

- **GIVEN** 이 노드가 `raw5s`·시작 0·간격 5,000으로 응답하고 다른 노드 `b`는 먼저 답했지만 시작이 5,000이다
- **WHEN** `a`는 읽기 오류, `c`는 미지원이다
- **THEN** 200 응답의 `unreachable`은 `["a","b"]`, `unsupported`는 `["c"]`이고 이 노드의 시간 칸만 쓴다
- **AND** 이 노드도 답하지 않으면 성공한 응답 중 이름순 첫 노드를 기준으로 한다

#### Scenario: 모든 작업 노드가 미지원이다

- **WHEN** 받아들인 통신 응답이 없고 미응답으로 분류한 노드도 없다
- **THEN** 상세는 409 `cluster_upgrading`이다

### Requirement: 노드별 통신 평균을 시간 칸마다 더한다

API는 노드가 점 수에 맞춰 묶은 통신 열의 `avg`를 칸마다 더하고 아는 값이 하나도 없는 칸은 `null`로 두어야 한다(SHALL).

#### Scenario: 두 노드가 일부 칸만 안다

- **WHEN** `lb_new`의 두 응답이 `[2,null,null]`과 `[1,4,null]`이다
- **THEN** `columns.lb_new.avg`는 `[3,4,null]`이고 `max`·`min`은 내지 않는다
- **AND** `lb_open`·`lb_in`·`lb_out`도 같은 방법으로 합치며 길이가 다르면 더 긴 열을 따른다

#### Scenario: 지난 한 시간의 기본 상세

- **WHEN** 노드가 5초 층을 선택하고 시작과 끝을 포함한 721칸을 최대 300점으로 묶는다
- **THEN** 세 칸씩 묶어 `step_ms`는 15,000이고 마지막 한 칸을 포함해 241점이다
- **AND** `start`는 첫 5초 칸의 시작 시각이고 점 `i`의 시각은 `start + i × step_ms`다

### Requirement: 현재 멤버 표에 각 노드의 최근 수치를 붙인다

API는 기간과 관계없이 현재 적용 멤버를 리스너별로 기본 목록 다음에 규칙 순으로 내고 리스너 이름과 규칙 번호, 멤버 IP·포트가 모두 맞는 노드별 최근 수치를 더해야 한다(SHALL).

#### Scenario: 한 달 기록을 열었다

- **WHEN** `range=month`로 읽고 `tcp/80`의 `10.0.0.2:8080`에 두 노드의 최근 `new`가 각각 1과 2다
- **THEN** `members`에서 그 행의 `new`는 3이고 `open`·`bytes_in`·`bytes_out`도 각각 더한다
- **AND** 같은 IP라도 포트나 리스너 또는 규칙 번호가 다르면 합치지 않고 현재 멤버와 일치하는 값이 없으면 네 수치 모두 0이다

#### Scenario: 뗀 멤버가 연결 표에 남았다

- **WHEN** 남은 연결이 전체 수치에 잡혀도 그 멤버가 적용 목록에서 빠졌다
- **THEN** `members`에는 그 멤버의 행이 없다

### Requirement: VM을 읽을 수 없으면 식별 정보와 원본의 자동 확장 기록을 가린다

API는 읽을 수 없는 현존 VM 멤버의 수치는 유지한 채 VM 식별 정보와 IP를 빼고 자동 확장 원본에 대한 읽기 권한을 별도로 확인해야 한다(SHALL).

#### Scenario: 부하 분산기만 볼 수 있다

- **WHEN** 사용자가 원본과 복제 VM을 모두 읽을 수 없는 부하 분산기의 지표를 요청한다
- **THEN** 두 행에서 `vm`·`vm_name`·`ip`는 빠지고 `listener`, 대상 `port`와 네 수치는 남으며 `autoscale`은 빠진다
- **AND** 수치 대조에는 가리기 전 주소를 쓰며 주소로 직접 지정한 멤버의 IP는 표시한다

#### Scenario: 원본 VM을 지웠다

- **WHEN** 설정된 원본 UUID를 조회한 결과 VM이 없다
- **THEN** 루트의 `system.read`가 있는 사용자에게만 자동 확장 기록을 조회해 준다
- **AND** 자동 확장 설정이 없거나 원본 VM 조회에 오류가 나면 `autoscale`은 빠진다

### Requirement: 자동 확장은 시간 칸별로 가장 큰 값을 취한다

API는 볼 수 있는 자동 확장 기록을 합칠 때 같은 시간 칸의 노드별 `avg` 중 최댓값과 `max` 중 최댓값을 각각 골라야 한다(SHALL).

#### Scenario: 리더가 바뀌었다

- **WHEN** 두 노드의 `lb_scale_out.max`가 `[0,null,null,1]`과 `[null,1,null,0]`이다
- **THEN** 합친 값은 `[0,1,null,1]`이다
- **AND** `lb_cpu.avg`가 같은 칸에 60과 80이면 80이고 `min`은 내지 않는다
- **AND** 자동 확장 응답끼리 시간 칸을 대조한다. 두 조회의 첫 응답이 서로 같은 칸인지 다시 비교하지 않고, 최종 응답은 통신의 `start`와 `step_ms`를 쓴다

### Requirement: 목록에는 지난 1시간의 초당 새 연결만 싣는다

API는 읽을 수 있는 부하 분산기가 있으면 지난 1시간을 최대 60점으로 요청하고 노드별로 읽은 새 연결 열을 더해 보이는 UUID에 해당하는 열만 보내야 한다(SHALL).

#### Scenario: 일부 파일만 읽힌다

- **WHEN** 노드가 `lb` 디렉터리에서 두 UUID의 RRD 파일을 찾았고 하나를 읽지 못한다
- **THEN** 그 파일만 빼고 읽힌 파일의 첫 열에서 `avg`를 묶어 UUID별로 보낸다
- **AND** 5초 층 721칸이면 13칸씩 묶어 `step_ms` 65,000에 56점이며 API 응답은 `start`·`step_ms`·`items`만 갖는다

#### Scenario: 기록이 없거나 노드가 전혀 답하지 않았다

- **WHEN** 응답한 노드가 있으나 볼 수 있는 부하 분산기의 열이 없다
- **THEN** 첫 성공 응답의 시각·간격과 빈 `items`로 200을 보낸다
- **AND** 응답한 노드가 하나도 없으면 200 `{"start":0,"step_ms":0,"items":{}}`다

### Requirement: 웹은 목록과 모니터 탭에서 서로 다른 주기로 지표를 읽는다

웹은 부하 분산기가 있는 목록의 작은 그래프는 1분 간격으로, 모니터 탭은 선택한 기간에 따라 5초 또는 1분 간격으로 갱신해야 한다(SHALL).

#### Scenario: 목록에서 상세를 연다

- **WHEN** 목록에 `front`가 있고 `items`에 해당 UUID의 값이 있다
- **THEN** 새 연결의 작은 그래프를 표시하고 값 배열이 없는 행에는 `—`를 보인다
- **AND** 서랍을 처음 열면 개요가 선택되며 모니터 탭을 열면 `hour`로 시작해 5초마다 읽는다

#### Scenario: 더 긴 기간을 고른다

- **WHEN** `day`·`week`·`month`·`year` 중 하나로 바꾼다
- **THEN** 상세를 1분마다 읽고 부하 분산기 UUID와 기간별로 조회 결과를 나눈다

### Requirement: 모니터 탭은 통신 그래프와 빠진 노드를 표시한다

웹은 새 연결, 열린 연결, 양방향 통신량을 세 그래프로 나누고 통신 기록에서 빠진 노드와 측정의 한계를 알려야 한다(SHALL).

#### Scenario: 일부 노드만 답했다

- **WHEN** `unreachable`에 `n2`, `unsupported`에 `n3`가 있다
- **THEN** 응답하지 않은 노드와 이전 버전 노드를 별도 문구로 구분해 표시한다
- **AND** 새 연결은 초당 수, 열린 연결은 개수, 받음과 보냄은 초당 바이트 단위로 표시하며 모르는 수치는 `—`로 보인다

#### Scenario: 아직 데이터가 없다

- **WHEN** 첫 조회의 응답을 기다리다가 오류가 발생한다
- **THEN** 통신 그래프마다 대기 표시를 오류 문구로 바꾼다
- **AND** 탭에는 5초 사이 사라진 연결과 바이트 측정을 켜기 전 연결에 대한 안내가 있다

### Requirement: 대상별 몫은 같은 리스너의 같은 목록 안에서 계산한다

웹은 리스너마다 기본 목록과 각 규칙을 나누어 새 연결 또는 HTTP 요청의 비율을 표시하고 그 합이 0이면 열린 연결의 비율을, 둘 다 0이면 0%를 표시해야 한다(SHALL).

#### Scenario: 리스너마다 통신 양상이 다르다

- **WHEN** `tcp/80`의 두 대상이 초당 3·1개의 새 연결을 받고 `tcp/443`의 두 대상은 새 연결 없이 각각 열린 연결 2개만 있다
- **THEN** 앞의 두 몫은 75%와 25%, 뒤의 두 몫은 50%씩이다
- **AND** 통신이 없는 `udp/53`의 대상은 0%다

#### Scenario: 같은 리스너에서 두 규칙으로 나눈다

- **WHEN** `tcp/443`의 규칙 1은 대상 둘의 `new`가 3과 1이고 규칙 2는 대상 하나의 `new`가 6이다
- **THEN** 규칙 1의 몫은 75%와 25%이고 규칙 2의 몫은 100%다

#### Scenario: 대상 정보의 표시

- **WHEN** 대상 표에 이름이 있는 VM, 가린 VM과 주소 대상이 있다
- **THEN** 이름은 VM 링크로, 가린 VM은 `볼 수 없는 VM`과 `:8080` 같은 포트만으로, 주소 대상은 주소와 포트로 표시한다
- **AND** 몫은 정수 백분율로 반올림하고 새 연결과 열린 연결은 소수 한 자리까지 표시하며 대상이 없으면 표 대신 안내를 보인다

### Requirement: 자동 확장 차트는 일이 있었던 칸을 표시한다

웹은 부하 분산기 설정과 지표 응답에 모두 `autoscale`이 있을 때 대상 수와 평균 사용률을 그리고 늘림·줄임·실패를 종류별로 최대값이 양수인 칸마다 한 번 표시해야 한다(SHALL).

#### Scenario: 늘림과 실패의 시각

- **WHEN** 시작이 1,000, 간격이 60,000밀리초이고 늘림의 `max`가 `[1,0,null]`, 실패의 `max`가 `[0,0,1]`이다
- **THEN** 1,000에 ▲, 121,000에 위험 색상 ✕를 찍고 늘림 1·줄임 0·실패 1로 센다
- **AND** 줄임 기호는 ▼이며 같은 종류의 한 칸에 값이 2여도 기호와 집계는 한 번이다

#### Scenario: 기준선과 대상 수

- **WHEN** 늘림은 CPU 80%만, 줄임은 30%로 설정했다
- **THEN** CPU 평균과 두 기준선을 그리고 메모리 선은 생략하며 켜진 대상 VM 수를 별도 그래프에 표시한다
- **AND** 메모리 늘림 기준도 지정하면 메모리 평균과 그 기준선을 추가한다
- **AND** 늘림에 메모리 기준만 지정해도 CPU 평균은 그리며 CPU 늘림 기준선만 빠진다

### Requirement: 자동 확장의 대기 시각을 기준 지속 시간보다 먼저 보인다

웹은 자동 확장이 켜져 있을 때 대기 종료 시각이 미래이면 그 시각을 우선 표시하고 그 밖에는 1시간 보기에서만 최근 기준 지속 시간을 분 단위로 표시해야 한다(SHALL).

#### Scenario: 식는 시간이 남았다

- **WHEN** `cooldown_until`을 밀리초로 환산한 값이 현재 시각보다 크다
- **THEN** 기간을 하루로 바꿔도 기다릴 시각을 표시하며 기준 지속 시간은 표시하지 않는다

#### Scenario: CPU가 계속 늘림 기준 이상이다

- **WHEN** 늘림 기준이 80%이고 1분 간격의 CPU 평균이 `[90,10,85,80]`이며 대기가 끝났다
- **THEN** 끝에서부터 계산해 기준 이상 2분을 표시하고 `capped_since`가 설정된 경우 최대 수까지 늘렸다는 문구를 보인다
- **AND** 늘림 기준이 CPU와 메모리에 모두 있으면 각각의 지속 시간 중 긴 쪽을 쓰며 1분 미만은 버린다

#### Scenario: 기준을 벗어난 지표가 있다

- **WHEN** CPU 기준만 있고 줄임 기준은 30%이며 1분 간격으로 `[90,30,20]`을 받는다
- **THEN** 최근 2분을 줄임 기준 이하로 계산한다
- **AND** 늘림 기준을 두 지표 모두에 설정한 경우 줄임 지속 시간은 각 칸에서 값이 있는 지표가 모두 줄임 기준 이하일 때만 이어진다
- **AND** `[90,50]`이거나 모든 칸이 `null`이면 지속 시간을 표시하지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 노드는 부하 분산 지표 지원 여부를 알린다 | `crates/orbivisor-types/src/node.rs::FEATURES` `crates/orbivisor-types/src/node.rs::LB_METRICS` `crates/orbivisord/src/bootstrap.rs::feature_list` `crates/orbivisord/src/bootstrap.rs::register_witness` `crates/orbivisord/src/bootstrap.rs::record_node` `crates/orbivisord/src/bootstrap.rs::refresh_features` `crates/orbivisord/src/member.rs::start_witness` | `crates/orbivisord/src/bootstrap.rs::registration_records_the_build_version` `crates/orbivisord/src/bootstrap.rs::refresh_restores_features_erased_by_an_old_leader` `crates/orbivisor-types/src/node.rs::status_features_round_trip_and_are_omitted_when_empty` | 시험 |
| Linux 노드는 측정할 VIP가 있을 때만 연결 표를 읽는다 | `crates/orbivisord/src/member.rs::start_inner` `crates/orbivisord/src/member.rs::shutdown` `crates/orbivisord/src/metrics/lb.rs::run` `crates/orbivisord/src/metrics/lb.rs::INTERVAL` `crates/orbivisord/src/metrics/lb.rs::vip_table` | — | 코드 |
| 목적지 변환 표시가 있는 IPv4 연결을 읽는다 | `crates/orbivisor-driver/src/conntrack.rs::request` `crates/orbivisor-driver/src/conntrack.rs::dump_balanced` `crates/orbivisor-driver/src/conntrack.rs::parse_dump` `crates/orbivisor-driver/src/conntrack.rs::attrs` `crates/orbivisor-driver/src/conntrack.rs::entry` `crates/orbivisor-driver/src/conntrack.rs::tuple` `crates/orbivisor-driver/src/conntrack.rs::MARK_NATTED` | `crates/orbivisor-driver/src/conntrack.rs::a_balanced_connection_names_the_vip_and_the_member` `crates/orbivisor-driver/src/conntrack.rs::other_marks_are_skipped_and_done_ends_the_dump` `crates/orbivisor-driver/src/conntrack.rs::errors_and_cut_messages_do_not_panic` | 시험 |
| 연결별로 새로 생긴 것과 늘어난 바이트만 센다 | `crates/orbivisor-driver/src/conntrack.rs::observe` `crates/orbivisor-driver/src/conntrack.rs::Connection` `crates/orbivisor-driver/src/conntrack.rs::open` | `crates/orbivisor-driver/src/conntrack.rs::the_counter_counts_what_changed_since_the_last_dump` | 시험 |
| 프로토콜과 VIP가 겹치면 멤버로 주인을 가린다 | `crates/orbivisord/src/metrics/lb.rs::vip_table` `crates/orbivisord/src/metrics/lb.rs::protocol` `crates/orbivisord/src/metrics/lb.rs::owner` `crates/orbivisor-types/src/load_balancer.rs::vips` `crates/orbivisor-types/src/load_balancer.rs::backend` `crates/orbivisor-types/src/load_balancer.rs::vip_addrs` `crates/orbivisor-types/src/lb_autoscale.rs::effective_spec` `crates/orbivisor-types/src/lb_proxy.rs::front_spec` | `crates/orbivisord/src/metrics/lb.rs::a_vip_shared_by_two_networks_is_told_apart_by_the_member_or_left_out` `crates/orbivisor-types/src/load_balancer.rs::vips_cover_both_vips_per_protocol` `crates/orbivisor-types/src/lb_autoscale.rs::effective_spec_adds_clone_members_for_each_source_listener` `crates/orbivisor-types/src/lb_proxy.rs::ovn_sees_the_proxies_only_once_they_serve` | 시험 |
| 연결 표를 읽지 못하면 그 표에서 얻은 멤버 수치를 비운다 | `crates/orbivisord/src/metrics/lb.rs::run` `crates/orbivisord/src/metrics/history.rs::set_lb_members` | — | 코드 |
| 바이트를 셀 수 없는 회차는 통신량 기록을 비운다 | `crates/orbivisord/src/metrics/lb.rs::accounting` `crates/orbivisord/src/metrics/lb.rs::ACCT` `crates/orbivisord/src/metrics/lb.rs::run` `crates/orbivisord/src/metrics/lb.rs::push` `crates/orbivisor-driver/src/conntrack.rs::entry` | — | 코드 |
| 통신 기록은 안팎 VIP의 같은 리스너를 합친다 | `crates/orbivisord/src/metrics/lb.rs::push` `crates/orbivisord/src/metrics/lb.rs::MemberKey` `crates/orbivisord/src/metrics/history.rs::record_lb` | `crates/orbivisord/src/metrics/lb.rs::a_tick_becomes_rates_and_an_idle_balancer_is_zero` | 시험 |
| 멤버별 최근 수치는 최대 열두 번의 측정으로 계산한다 | `crates/orbivisord/src/metrics/lb.rs::WINDOW` `crates/orbivisord/src/metrics/lb.rs::push` `crates/orbivisord/src/metrics/lb.rs::members` `crates/orbivisord/src/metrics/history.rs::set_lb_members` `crates/orbivisor-types/src/metrics.rs::LbMemberRate` | `crates/orbivisord/src/metrics/lb.rs::a_tick_becomes_rates_and_an_idle_balancer_is_zero` | 시험 |
| 통신과 자동 확장 및 프록시 기록을 나눠 보관한다 | `crates/orbivisord/src/member.rs::start_inner` `crates/orbivisord/src/metrics/history.rs::DIR` `crates/orbivisord/src/metrics/history.rs::open` `crates/orbivisord/src/metrics/history.rs::handle` `crates/orbivisord/src/metrics/history.rs::record_lb` `crates/orbivisord/src/metrics/history.rs::record_lb_scale` `crates/orbivisor-types/src/metrics.rs::LB_FIELDS` `crates/orbivisor-types/src/metrics.rs::LB_SCALE_FIELDS` `crates/orbivisord/src/metrics/rrd.rs::lb_path` `crates/orbivisord/src/metrics/rrd.rs::lb_scale_path` `crates/orbivisord/src/metrics/rrd.rs::code` `crates/orbivisord/src/metrics/rrd.rs::from_code` `crates/orbivisord/src/metrics/rrd.rs::field_id` `crates/orbivisord/src/metrics/rrd.rs::field_from_id` `crates/orbivisord/src/metrics/rrd.rs::append` `crates/orbivisord/src/metrics/history.rs::write_points` `crates/orbivisord/src/metrics/store.rs::record_lb_scale` `crates/orbivisord/src/metrics/history.rs::record_lb_proxy` `crates/orbivisord/src/metrics/rrd.rs::lb_proxy_path` `crates/orbivisor-types/src/metrics.rs::LB_PROXY_FIELDS` | — | 코드 |
| 부하 분산기를 지운 뒤에 세 종류의 기록 파일을 정리한다 | `crates/orbivisord/src/metrics/history.rs::files` `crates/orbivisord/src/metrics/history.rs::scan` `crates/orbivisord/src/metrics/history.rs::remove_gone` `crates/orbivisord/src/metrics/history.rs::sweep_aside` `crates/orbivisord/src/metrics/history.rs::ASIDE_KEEP` `crates/orbivisord/src/metrics/rrd.rs::is_aside` | — | 코드 |
| 두 조회 모두 부하 분산기 읽기 권한을 적용한다 | `crates/orbivisor-api/src/lib.rs::api` `crates/orbivisor-api/src/lib.rs::router` `crates/orbivisor-api/src/auth.rs::authenticate` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/authz_routes.rs::layer` `crates/orbivisor-api/src/authz_routes.rs::check` `crates/orbivisor-api/src/authz_routes.rs::resolve` `crates/orbivisor-api/src/authz/mod.rs::require` `crates/orbivisor-api/src/authz/mod.rs::filter` `crates/orbivisor-api/src/authz/mod.rs::read_privilege` `crates/orbivisor-api/src/authz/owners.rs::object` `crates/orbivisor-api/src/resources.rs::lookup` `crates/orbivisor-api/src/error.rs::unauthorized` `crates/orbivisor-api/src/error.rs::not_found` `crates/orbivisor-api/src/load_balancers/metrics.rs::get_load_balancer_metrics` `crates/orbivisor-api/src/load_balancers/metrics.rs::list_load_balancer_rates` | `crates/orbivisor-api/tests/lb_autoscale.rs::clones_are_hidden_from_users_who_cannot_see_the_source` | 시험 |
| 상세는 같은 기간과 점 수로 두 기록을 요청한다 | `crates/orbivisor-api/src/load_balancers/metrics.rs::get_load_balancer_metrics` `crates/orbivisor-api/src/metrics_history.rs::HistoryParams` `crates/orbivisor-api/src/metrics_history.rs::query` `crates/orbivisor-types/src/metrics.rs::HistoryRange` `crates/orbivisor-types/src/metrics.rs::window` `crates/orbivisor-types/src/metrics.rs::validate` `crates/orbivisor-types/src/metrics.rs::DEFAULT_HISTORY_POINTS` `crates/orbivisor-api/src/error.rs::Query` `crates/orbivisor-api/src/error.rs::bad_request` | `crates/orbivisor-api/src/metrics_history.rs::params_make_a_window_or_say_why_not` `crates/orbivisor-types/src/metrics.rs::history_query_is_tagged_and_validated` | 시험 |
| API는 기록을 아는 작업 노드에 나누어 묻는다 | `crates/orbivisor-api/src/load_balancers/metrics.rs::ask` `crates/orbivisor-api/src/load_balancers/metrics.rs::get_load_balancer_metrics` `crates/orbivisor-api/src/load_balancers/metrics.rs::list_load_balancer_rates` `crates/orbivisor-api/src/metrics_history.rs::read_history` `crates/orbivisor-api/src/metrics_history.rs::HISTORY_READ_TIMEOUT` `crates/orbivisor-api/src/fan_out.rs::gather` `crates/orbivisor-api/src/fan_out.rs::FAN_OUT` `crates/orbivisor-types/src/metrics.rs::HistoryScope` | — | 코드 |
| 상세는 같은 시간 칸을 쓰는 통신 응답만 받아들인다 | `crates/orbivisor-api/src/load_balancers/metrics.rs::ask` `crates/orbivisor-api/src/load_balancers/metrics.rs::get_load_balancer_metrics` `crates/orbivisor-api/src/load_balancers/metrics.rs::Answers` `crates/orbivisor-api/src/error.rs::conflict` | — | 코드 |
| 노드별 통신 평균을 시간 칸마다 더한다 | `crates/orbivisor-api/src/load_balancers/metrics.rs::get_load_balancer_metrics` `crates/orbivisord/src/metrics/history.rs::series` `crates/orbivisord/src/metrics/history.rs::columns` `crates/orbivisord/src/metrics/history.rs::build_reply` `crates/orbivisor-types/src/metrics_math.rs::choose_tier` `crates/orbivisor-types/src/metrics_math.rs::bucket_window` `crates/orbivisor-types/src/metrics_math.rs::group_size` `crates/orbivisor-types/src/metrics_math.rs::downsample` `crates/orbivisor-types/src/metrics_math.rs::cluster_sum` `crates/orbivisor-types/src/metrics.rs::Cf` | `crates/orbivisor-types/src/metrics_math.rs::cluster_sum_weights_cpu_by_cores_and_sums_the_rest` `crates/orbivisor-types/src/metrics_math.rs::cluster_sum_takes_the_longest_column` `crates/orbivisor-api/tests/lb_autoscale.rs::clones_are_hidden_from_users_who_cannot_see_the_source` | 시험 |
| 현재 멤버 표에 각 노드의 최근 수치를 붙인다 | `crates/orbivisor-api/src/load_balancers/metrics.rs::get_load_balancer_metrics` `crates/orbivisor-api/src/load_balancers/metrics.rs::member_traffic` `crates/orbivisor-api/src/load_balancers/metrics.rs::LbMemberTraffic` `crates/orbivisor-api/src/load_balancers.rs::lb_view` `crates/orbivisord/src/metrics/history.rs::read` | — | 코드 |
| VM을 읽을 수 없으면 식별 정보와 원본의 자동 확장 기록을 가린다 | `crates/orbivisor-api/src/load_balancers/metrics.rs::get_load_balancer_metrics` `crates/orbivisor-api/src/load_balancers/metrics.rs::member_traffic` `crates/orbivisor-api/src/load_balancers.rs::lb_view` `crates/orbivisor-api/src/load_balancers.rs::sees_vm` `crates/orbivisor-api/src/load_balancers.rs::sees_source` | `crates/orbivisor-api/tests/lb_autoscale.rs::clones_are_hidden_from_users_who_cannot_see_the_source` | 시험 |
| 자동 확장은 시간 칸별로 가장 큰 값을 취한다 | `crates/orbivisor-api/src/load_balancers/metrics.rs::largest` `crates/orbivisor-api/src/load_balancers/metrics.rs::get_load_balancer_metrics` `crates/orbivisor-types/src/metrics.rs::Cf` | `crates/orbivisor-api/src/load_balancers/metrics.rs::the_leader_that_saw_an_event_wins_each_bucket` | 시험 |
| 목록에는 지난 1시간의 초당 새 연결만 싣는다 | `crates/orbivisor-api/src/load_balancers/metrics.rs::list_load_balancer_rates` `crates/orbivisor-api/src/load_balancers/metrics.rs::LIST_POINTS` `crates/orbivisor-api/src/load_balancers/metrics.rs::ask` `crates/orbivisord/src/metrics/history.rs::lb_list` `crates/orbivisord/src/metrics/history.rs::files` `crates/orbivisord/src/metrics/history.rs::columns` `crates/orbivisor-types/src/metrics_math.rs::cluster_sum` `crates/orbivisor-types/src/metrics_math.rs::bucket_window` `crates/orbivisor-types/src/metrics_math.rs::group_size` `crates/orbivisor-types/src/metrics_math.rs::downsample` | — | 코드 |
| 웹은 목록과 모니터 탭에서 서로 다른 주기로 지표를 읽는다 | `web/src/lb/LoadBalancersPage.tsx::LoadBalancersPage` `web/src/lb/LoadBalancersPage.tsx::LbSheet` `web/src/lb/monitor/MonitorTab.tsx::MonitorTab` `web/src/lb/monitor/monitor.ts::useLbRates` `web/src/lb/monitor/monitor.ts::useLbMetrics` `web/src/charts/metrics.ts::refetchMs` `web/src/charts/metrics.ts::RANGES` | — | 코드 |
| 모니터 탭은 통신 그래프와 빠진 노드를 표시한다 | `web/src/lb/monitor/MonitorTab.tsx::MonitorTab` `web/src/charts/MetricChart.tsx::MetricChart` `web/src/charts/format.ts::formatValue` | — | 코드 |
| 대상별 몫은 같은 리스너의 같은 목록 안에서 계산한다 | `web/src/lb/monitor/MonitorTab.tsx::MemberTraffic` `web/src/lb/monitor/monitor.ts::shares` `web/src/charts/format.ts::formatValue` | `web/src/lb/monitor/monitor.test.ts` `web/src/lb/monitor/MonitorTab.test.tsx` | 시험 |
| 자동 확장 차트는 일이 있었던 칸을 표시한다 | `web/src/lb/monitor/MonitorTab.tsx::MonitorTab` `web/src/lb/monitor/MonitorTab.tsx::ScaleCharts` `web/src/lb/monitor/monitor.ts::scaleMarks` `web/src/charts/TimeChart.tsx::marksPlugin` | `web/src/lb/monitor/monitor.test.ts` `web/src/lb/monitor/MonitorTab.test.tsx` | 시험 |
| 자동 확장의 대기 시각을 기준 지속 시간보다 먼저 보인다 | `web/src/lb/monitor/MonitorTab.tsx::ScaleCharts` `web/src/lb/monitor/monitor.ts::pending` `web/src/lb/monitor/monitor.ts::lasting` | `web/src/lb/monitor/monitor.test.ts` `web/src/lb/monitor/MonitorTab.test.tsx` | 시험 |

## 확인 메모

- **계보** — `docs/superpowers/specs/2026-12-27-plan178-lb-modes-design.md` §3~§6의 178-1은 계획 67의 SDN 부하 분산과 계획 156의 자동 확장에 계획 60의 노드별 기록과 모니터 화면을 더한다. `docs/guide/network.md`의 부하 분산 모니터링 절과 대조했다. 178-4에서 프록시 앞단의 연결 집계와 규칙별 대상 구분, 프록시 기록의 결합을 더했다.
- **실험실 기록** — 설계 §3에 2026-12-28, 0.1.35에서 90초간 보낸 새 연결 1,681개와 기록 합의 일치, 열린 연결 5개, 두 노드 API의 같은 응답과 커널 계수 활성화 결과가 있다. 이 검토에서 같은 환경을 다시 돌리지는 않았다.
- **문서와 코드의 차이**
  - `D-1411` — 안내서는 기록을 끈 노드의 몫이 없다고 한다. `history = false`여도 측정과 메모리 표 갱신은 계속된다. 이 노드의 저장 열은 모름이고 목록에 낼 파일은 없지만 상세의 `members`에는 최근 수치가 합산될 수 있다.
  - `D-1412` — 설계 §3은 리더가 노드에 물어 합친다고 한다. 두 조회를 받은 API 노드가 직접 묻고 합친다. 자동 확장 기록을 쓰는 쪽은 당시 리더다.
  - `D-1413` — 안내서의 대상별 지난 1분은 최대 12회분이다. 시작 직후에는 1분보다 짧고 실패나 지연이 끼면 더 길 수 있다.
- **시험이 없는 시나리오** — 근거가 `시험`인 규칙 안에서 다음은 코드로 확인했다.
  - 위트니스의 측정 제외, 실제 Netlink 요청의 필터·수신 한도, 필수 속성 누락과 바이트 기본값, 상태 없는 항목과 UDP, 양방향 계수 감소 및 서로 다른 값의 중복 항목. 잘린 메시지 시험은 패닉이 없는지를 보며 잘린 길이별 반환값은 단언하지 않는다.
  - NIC의 첫 IPv4 선택과 실제 VIP 표 구성, 안팎 통신 합산, 최근 측정 간격이 서로 다른 경우와 멤버 바이트의 나눗셈. 파일 종류·경로와 모든 열의 왕복은 확인하지 못했다. `crates/orbivisord/src/metrics/rrd.rs::power_file_is_apart_and_reopens`는 새 열 번호 중 30·39·40·47과 48번의 거절을 단언한다. 같은 리스너에서 규칙별로 나눈 몫과 앞단 VIP 표 작성은 코드로 확인했다.
  - `crates/orbivisor-api/tests/openapi.rs::openapi_document_is_served_without_login`은 문서의 두 경로를 본다. `crates/orbivisor-api/tests/lb_autoscale.rs::clones_are_hidden_from_users_who_cannot_see_the_source`는 모의 기록 한 칸과 이름으로 조회하며 읽기 거절은 4xx까지만 단언한다. 정확한 404·401, UUID 조회, 가린 멤버의 실제 수치 대조, 주소 대상, 지운 원본과 조회 오류는 코드로 보았다.
  - 공통 기간·합산 시험은 부하 분산기 전용 호출을 거치지 않는다. 미등록 매개변수, 한 시간 721칸의 실제 응답 길이, 여러 노드의 통신 열과 자동 확장 평균 합치기, 응답에 빠지는 열은 코드로 보았다. 자동 확장 병합 시험은 `lb_scale_out.max`만 단언한다.
  - 웹 모의 화면은 목록 그래프, 가린 VM, 75% 표시, 미응답 노드와 늘림 표시 등을 본다. 조회 주기, 빈 표와 주소 대상, 반올림, 메모리 기준선, 같은 칸의 여러 건과 줄임 기호, 대기·최대 수 문구와 복수 기준 지속 시간은 코드로 보았다.
- **다루지 않는 것** — 프록시의 통계와 응답 시간·건강은 `lb-proxy-metrics`, 프록시 앞단 구성은 `lb-proxy`, VIP와 멤버 구성·건강 및 개요 표는 `load-balancers`, 자동 확장 결정과 회차별 두 점의 생성, `capped_since` 기록 조건은 `lb-autoscale`, 공통 저장 주기·보존·압축은 `metrics-history`, 경보의 등록·기본 묶음·평가는 `alert-rules`·`alert-defaults`·`alerts`가 다룬다.
- **남은 의문**
  - 결함 의심(`Q-1964`, 모의 API 재현) — 통신 응답이 없고 미응답 노드가 하나라도 있으면 400 `lb_member_unreachable`이다. 노드의 기록을 읽지 못한 상황에 멤버 연결 설정 오류를 보낸다. 공통 기록 조회는 노드 미응답에 503 `node_unreachable`을 쓴다. `crates/orbivisor-api/src/load_balancers/metrics.rs::get_load_balancer_metrics`, `crates/orbivisor-api/src/load_balancers.rs::unreachable`, `crates/orbivisor-api/src/metrics_history.rs::history_error`.
  - 결함 의심(`Q-1965`, 모의 API·화면 재현) — 통신은 성공하고 볼 수 있는 자동 확장 기록만 모든 노드에서 실패하면 `autoscale`은 빈 객체다. API는 통신 쪽의 미응답·미지원만 표시한다. 웹은 설정이 있으면 빈 객체에도 이 기간에 늘리거나 줄인 일이 없다고 안내해 기록 누락을 구별할 수 없다. 별도 Vitest에서 `autoscale: {}`과 `unreachable: []`을 받아 `Nothing was scaled out or in`이 보이고 실패 안내가 없음을 확인했다. 별도 API 시험에서 자동 확장 범위만 읽기 실패로 만들어 이 응답을 확인했다. 실제 노드 장애는 유도하지 않았다. `crates/orbivisor-api/src/load_balancers/metrics.rs::get_load_balancer_metrics`, `web/src/lb/monitor/MonitorTab.tsx::ScaleCharts`, `web/src/lb/monitor/monitor.ts::scaleMarks`.
  - 결함 의심(`Q-1966`, 웹 모의 시험 재현) — 원본 한 대에 복제가 없고 CPU 20%가 이어져도 줄임 기준이 30%이면 웹은 한 대 줄일 것이라고 안내할 수 있다. 별도 Vitest에서 늘림 CPU 80%·5분, 줄임 30%·10분, `lb_members.avg=[1,1]`, `lb_cpu.avg=[20,20]`, 메모리 열 없음으로 `Idle for 2 min. After 10 min, one VM is removed.` 문구를 확인했다. 서버는 서비스 중인 복제가 있고 실행 중인 VM이 둘 이상이어야 하며 모든 설정 지표의 측정과 한 대를 뺀 뒤의 부하도 확인한다. 웹은 값이 없는 칸을 건너뛰어 그 시간까지 지속 시간에 넣을 수도 있다. `web/src/lb/monitor/monitor.ts::pending`, `web/src/lb/monitor/monitor.ts::lasting`, `web/src/lb/monitor/MonitorTab.tsx::ScaleCharts`, `crates/orbivisor-types/src/lb_autoscale.rs::observe`.
