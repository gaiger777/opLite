# home-usage

> 기준 main `1100a375` (2026-12-31) · 도메인 web · 계보 계획 80, 85, 86, 147, 161, 177 · 안내서 `docs/guide/web-ui.md#홈과-첫-걸음`

## Purpose

홈(`/`)의 두 위젯이 클러스터의 자원을 얼마나 나눠 주었고 지금 얼마나 쓰는지 보인다. 자원 줄은 CPU·메모리·스토리지·네트워크를 카드 하나씩으로, VM별 사용량은
많이 쓰는 VM을 전체나 노드별로 보인다. 할당은 숫자로, 지금 쓰는 양은 막대와 차트로 나누어 운영자가 둘을 헷갈리지 않게 한다. 이 스펙은 서버에서 받은 값과 홈이 노드별 표본을 모아 계산한 값을 어떻게 표시하는지 다룬다.

## Requirements

### Requirement: 자원 줄은 네 자원을 같은 짜임의 카드로 보인다

웹의 자원 줄은 CPU·메모리·스토리지·네트워크 카드를 이 차례로 두고 카드마다 지금 값, 사용 막대, 고정 값의 숫자, 추세 차트와 그 평균·최대를 보이되, 전체가 없는
네트워크에는 막대를 두지 않아야 한다(SHALL).

#### Scenario: 용량을 읽었다

- **GIVEN** `GET /capacity`의 합이 `use_pct` 25, 메모리 98304 MiB 가운데 `used_mib` 36864다
- **WHEN** 홈을 연다
- **THEN** CPU 카드는 "25 %", 메모리 카드는 "38 %"와 "36 GiB / 96 GiB"이고 막대도 같은 값이다
- **AND** 할당에는 막대가 없고, 스토리지 카드의 차트는 사용량이 아니라 디스크 읽기와 쓰기의 합이다

#### Scenario: 섞인 판이라 용량이 없다

- **GIVEN** 이전에 받은 용량 값이 없고 사용자가 전체 VM과 노드 목록을 읽을 수 있다
- **WHEN** `GET /capacity`가 409 `cluster_upgrading`이다
- **THEN** CPU·메모리·스토리지의 지금 값은 "—"이고 막대가 없다
- **AND** CPU·메모리의 할당은 노드와 VM 목록으로 센다

#### Scenario: 휴대폰

- **WHEN** 폭이 768px보다 좁다
- **THEN** 카드는 두 칸씩 놓이고 차트 없이 지금 값·막대·숫자만 보인다

#### Scenario: 메모리 차트의 세로축

- **GIVEN** 기간의 마지막 유효한 전체 메모리 값이 16 GiB이고 그 기간의 사용은 가장 많을 때 8 GiB다
- **WHEN** 메모리 카드의 차트를 본다
- **THEN** 세로축의 꼭대기는 16 GiB다. 1시간은 15초 묶음의 평균을, 긴 기간은 기록의 `mem_total.avg`를 사용한다

#### Scenario: 카드 조각을 받는 동안

- **WHEN** 홈을 처음 열어 자원 줄의 코드 조각을 아직 받지 못했다
- **THEN** 카드의 최소 높이(네 카드가 한 줄인 넓은 화면에서 23.5rem)와 같은 높이의 빈 칸이 그 자리를 지킨다

#### Scenario: 모르는 값을 빼고 통계를 낸다

- **WHEN** 1일 기록의 세 점이 10, `null`, 20이다
- **THEN** 평균은 15, 최대는 20이다. 값이 하나도 없으면 둘 다 "—"다
- **AND** 디스크와 네트워크의 한 시각에 한 방향만 알면 그 값이 합이고 양방향 모두 모르면 빈 점이다

### Requirement: 자원 카드의 큰 사용률은 0 %나 100 %로 반올림하지 않는다

웹의 자원 카드는 크게 보이는 사용률에서 0보다 크고 1 %보다 작은 값을 "<1 %"로, 99 %보다 크고 100 %보다 작은 값을 ">99 %"로, 전체가 0인 값을 "—"로 적어야 한다(SHALL).

#### Scenario: 끝에 가까운 값

- **WHEN** 전체 100 가운데 0, 0.4, 41.4, 99.6, 100을 쓴다
- **THEN** 글은 차례로 "0 %", "<1 %", "41 %", ">99 %", "100 %"다

#### Scenario: 전체가 0이다

- **WHEN** 준비된 풀이 없어 스토리지 전체가 0이다
- **THEN** 스토리지 카드의 지금 값은 "—"다

### Requirement: 전체가 있는 사용 막대는 80 %부터 주의, 95 %부터 위험이다

웹의 두 위젯은 CPU·메모리·스토리지의 사용 막대를 전체의 80 %부터 주의, 95 %부터 위험의 색으로 그려야 한다(SHALL).

#### Scenario: 문턱

- **WHEN** 사용률이 79 %, 80 %, 95 %다
- **THEN** 막대의 수준은 차례로 정상, 주의, 위험이다

#### Scenario: 자원 카드의 글

- **WHEN** 클러스터 메모리 사용률이 96 %다
- **THEN** 막대 옆에 색과 함께 "위험" 글이 나온다

### Requirement: 할당은 전원과 상관없이 있는 모든 VM의 몫이다

웹의 자원 카드는 오버커밋 한도가 없으면 CPU·메모리의 할당을 `GET /capacity`의 `vcpus_defined`·`defined_mib`로, 그 칸이 없고 전체 목록을 읽을 수 있으면 꺼진 VM까지 더하되 템플릿과 `status.node`가 위트니스가 아닌 오프라인 노드를 가리키는 VM만 빼야 한다(SHALL).

#### Scenario: 서버가 센 값

- **GIVEN** 합의 `vcpus_defined`가 40, 스레드가 32, `vcpus_allocated`가 24다
- **WHEN** CPU 카드를 본다
- **THEN** 할당은 "40 / 32 vCPU", 실행 중은 "24 vCPU"다

#### Scenario: 옛 서버

- **GIVEN** 답에 `vcpus_defined`가 없고, 2 vCPU VM 셋 가운데 하나만 켜져 있으며 스레드가 8이다
- **WHEN** 모든 VM을 볼 수 있는 사용자가 CPU 카드를 본다
- **THEN** 할당은 "6 / 8 vCPU"다

#### Scenario: 노드 목록에 없는 ID

- **GIVEN** 서버가 합계를 주지 않았고 2 vCPU VM 하나의 `status.node`가 목록에서 사라진 노드를 가리킨다
- **WHEN** 전체 VM과 노드 목록으로 할당을 센다
- **THEN** 오프라인으로 확인된 노드가 아니므로 2 vCPU를 포함한다

#### Scenario: 오프라인 노드의 VM

- **GIVEN** 2 vCPU·2 GiB VM이 온라인 노드에 둘, 노드 없이 하나, 오프라인 노드에 둘 있고 템플릿이 하나 있다
- **WHEN** 모든 VM을 볼 수 있는 사용자가 자원 줄을 본다
- **THEN** 할당은 6 vCPU이고 카드 아래에 "오프라인 노드의 VM 2개 · 4 vCPU · 4 GiB 제외"가 나온다

### Requirement: 모든 VM을 볼 수 없으면 목록으로 할당을 세지 않는다

웹의 두 위젯은 서버가 `vcpus_defined`·`defined_mib`를 주지 않고 사용자에게 모든 VM의 `system.read`가 없으면 클러스터와 노드의 할당을 "—"로 두고, 볼 수 있는 VM이 일부라 셀 수
없다는 까닭을 붙여야 한다(SHALL).

#### Scenario: 루트의 `cluster.read`만 있는 사용자

- **GIVEN** 답에 `vcpus_defined`가 없고 사용자에게 VM으로 이어지는 권한이 없다
- **WHEN** CPU 카드를 본다
- **THEN** 할당은 "—"이고 올리면 까닭이 나온다
- **AND** 서버가 센 실행 중은 "24 vCPU" 그대로다

#### Scenario: 노드별 사용량의 노드 줄

- **WHEN** 같은 사용자가 VM별 사용량을 노드별로 본다
- **THEN** 노드 줄의 할당도 "—"다

#### Scenario: 제외한 VM의 한 줄

- **GIVEN** 오프라인 노드에 VM이 있고 모든 VM의 `system.read`가 없는 사용자다
- **WHEN** 자원 줄을 본다
- **THEN** 서버가 할당을 세어 주어도 "오프라인 노드의 VM … 제외" 줄은 없다

### Requirement: 할당의 넘침은 중립이고 실행 중의 넘침만 주의한다

웹의 자원 카드는 오버커밋 한도가 없으면 물리 용량을 넘은 할당에 색 없는 배수만 붙이고, 주의·위험은 실행 중인 VM의 몫이 공유 vCPU ×4나 메모리 ×1의 80 %·95 %에 이를 때만 붙여야
한다(SHALL).

#### Scenario: 꺼진 VM까지 더해 넘었다

- **WHEN** 할당이 40 vCPU이고 스레드가 32다
- **THEN** "×1.3"이 붙고 주의 표시는 없다

#### Scenario: 실행 중인 공유 vCPU

- **GIVEN** 예약과 전용을 뺀 스레드가 10이다
- **WHEN** 실행 중인 공유 vCPU가 32다
- **THEN** 실행 중에 "×3.2"가 주의 색으로 붙는다

### Requirement: 한도가 있으면 할당은 켜기로 된 VM을 할당 가능으로 나눈 것이다

웹의 자원 카드는 `GET /capacity`의 합에 `limits`가 있으면 할당을 켜기로 된 VM의 몫 ÷ 할당 가능으로 보이고, `limits.vcpus_defined`나 `limits.memory_defined_mib`가
있는 자원에만 이중화 보조 몫을 포함한 "만든 VM 전체"를 따로 표시하며 "실행 중"은 보이지 않아야 한다(SHALL).

#### Scenario: 거의 찬 CPU

- **GIVEN** 합의 `limits`가 `vcpus_committed` 62, `vcpus_allocatable` 64, `vcpus_defined` 90, `shared_threads` 16이고 온라인 노드의 `cpu_pct`가 모두 400이다
- **WHEN** CPU 카드를 본다
- **THEN** 할당은 "62 / 64 vCPU"와 "위험", 덧붙임은 "물리 16 × 4배"다
- **AND** 만든 VM 전체는 "90 vCPU"와 "모두 켜면 넘음"이고, 올리면 노드를 정하지 않은 꺼진 VM은 세지 않았다는 풀이가 나온다

#### Scenario: 할당의 풀이

- **WHEN** CPU 카드의 할당 도움말(ⓘ)을 연다
- **THEN** 첫 줄에서는 한도가 있으면 할당을 켜기로 된 VM이 받은 양 ÷ 할당 가능이라고, 없으면 꺼진 것까지 있는 모든 VM에 준 양이라고 풀이한다

#### Scenario: 노드마다 배율이 다르다

- **WHEN** 온라인 노드의 `cpu_pct`가 서로 다르다
- **THEN** 덧붙임은 배율 없이 "물리 16 스레드"다

#### Scenario: 호스트 예약이 있다

- **WHEN** 합의 `host_reserve_mib`가 0보다 크고 노드의 메모리 배율이 모두 같다
- **THEN** 메모리의 덧붙임에 뺀 호스트 예약이 함께 적힌다

#### Scenario: 꺼진 VM의 보조 자리

- **GIVEN** 공유 vCPU 2개와 보통 메모리 1024 MiB를 지정한 VM 하나가 `stopped`이고 주 노드 `n1`과 보조 노드 `n2`가 모두 온라인이다
- **WHEN** 오버커밋 한도가 있는 클러스터에서 자원 카드를 본다
- **THEN** 이 VM은 켜기로 된 VM의 할당에 들지 않지만 "만든 VM 전체"에는 주와 보조를 더해 4 vCPU와 3072 MiB가 반영된다
- **AND** `spec.ft`가 있을 때만 보조를 센다. `status.ft.secondary`를 우선하고 기록된 보조가 없으면 `spec.ft.secondary_node`를 쓰며, `spec.node`와 같은 노드이면 따로 세지 않는다
- **AND** 보조의 메모리 몫은 보통 메모리와 체크포인트의 합이므로 `hugepages` VM도 체크포인트는 포함한다
- **AND** 같은 보통 메모리 VM에 `spec.node`가 없고 온라인 보조 `n2`만 지정돼 있으면 "만든 VM 전체"에는 2 vCPU와 2048 MiB를 더한다

### Requirement: 한도를 넘은 노드가 있으면 그 자원의 할당에 초과를 붙인다

웹의 자원 카드는 온라인 노드 가운데 `over_cpu`나 `over_memory`인 노드가 있으면 합이 할당 가능 안이어도 그 자원의 할당에 "초과"를 붙이고, 한도를 가진 노드가 둘 이상이면 넘은 노드의
수를 적어야 한다(SHALL).

#### Scenario: 노드 하나의 메모리만 넘었다

- **GIVEN** 두 노드 가운데 하나만 `over_memory`이고 합은 32 GiB 가운데 8 GiB다
- **WHEN** 자원 줄을 본다
- **THEN** 메모리 할당에 "1대 초과"가 붙고 CPU 할당에는 붙지 않는다
- **AND** 올리면 도는 VM은 그대로이고 새 켜기만 막힌다는 풀이가 나온다

#### Scenario: 한 대짜리 클러스터

- **WHEN** 한도를 가진 온라인 노드가 하나이고 그 노드가 넘었다
- **THEN** 수 없이 "초과"만 붙는다

### Requirement: 스토리지 카드는 디스크마다 한 번 세고 사용을 둘로 나눈다

웹의 스토리지 카드는 `GET /capacity`가 준 디스크 합으로 전체와 사용을 보이고 사용을 VM 디스크가 풀에서 차지하는 공간과 그 외로 나누되, 디스크 합이 없는 서버면 풀마다의 합을, VM 디스크 사용이 없는 서버면
사용과 할당 대비 사용을 보여야 한다(SHALL).

#### Scenario: 한 파일시스템의 풀 여럿

- **GIVEN** 디스크 둘에 풀 다섯이 있고 디스크 합이 77.2 GiB, 사용이 12 GiB, VM 디스크 사용이 1.2 GiB다
- **WHEN** 스토리지 카드를 본다
- **THEN** 전체 용량은 "77.2 GiB (디스크 2개, 풀 5개 공유)", 지금 값은 "16 %"다
- **AND** `VM 디스크 사용량`은 1.2 GiB, 그 외는 10.8 GiB다

#### Scenario: 백업이 같은 디스크에 있다

- **WHEN** 온라인 노드의 디스크 가운데 `backups_shared`가 `true`인 것이 있다
- **THEN** 카드에 디스크가 고장 나면 백업도 함께 잃는다는 한 줄이 나온다

#### Scenario: 옛 서버

- **GIVEN** 답에 디스크 합과 VM 디스크 사용이 없고 풀의 합이 사용 195 GiB, 할당 450 GiB다
- **WHEN** 스토리지 카드를 본다
- **THEN** 사용은 195 GiB, 할당 대비 사용은 "43 %"다
- **AND** 사용이 할당보다 많으면 백분율 대신 "할당보다 많음", 만든 디스크가 없으면 "—"다

#### Scenario: 디스크별 합과 공유 표시

- **WHEN** 디스크 2개에 풀 2개가 있고 디스크 사용 9 GiB보다 VM 디스크의 합이 1 GiB 더 크다
- **THEN** 그 외 사용은 0이다. 디스크 수가 양수이고 그보다 풀이 많을 때만 공유 개수를 붙인다

### Requirement: 네트워크의 지금 값은 노드의 마지막 점을 더한 것이다

웹의 네트워크 카드는 답한 노드가 모두 새 점을 보내고 있으면 `GET /metrics/nodes`의 지난 답에 있던 노드마다 마지막 점의 받기와 보내기를 더해 합과 각각을 보이고, 아는 값이 하나도 없으면
"—"로 두어야 한다(SHALL).

#### Scenario: 한 노드의 점

- **WHEN** 마지막 점이 받기 2048, 보내기 1024 바이트/초다
- **THEN** 지금 값은 "3 KiB/s", 받기는 "2 KiB/s", 보내기는 "1 KiB/s"다

#### Scenario: 아직 점이 없다

- **WHEN** 노드의 점을 아직 받지 못했다
- **THEN** 지금 값·받기·보내기가 모두 "—"다

#### Scenario: 한 방향만 읽었다

- **WHEN** 마지막 점들에서 받기의 합은 2048 바이트/초이고 보내기는 어느 노드에서도 알 수 없다
- **THEN** 합은 2048 바이트/초이며 보내기는 "—"다

### Requirement: 1시간 선은 노드의 5초 점을 클러스터 한 줄로 모은 것이다

웹의 자원 카드는 1시간 차트를 노드들의 점을 5초 눈금에 맞춰 CPU는 스레드 수로 가중한 평균, 나머지는 합으로 모은 뒤 15초씩 평균한 선으로 그려야 한다(SHALL).

#### Scenario: 스레드 수가 다른 두 노드

- **GIVEN** 스레드 8개 노드의 CPU가 10 %, 24개 노드의 CPU가 30 %이고 두 노드가 재는 때가 2초쯤 어긋난다
- **WHEN** 한 줄로 모은다
- **THEN** CPU는 25 %이고 메모리·디스크·네트워크는 두 노드의 합이다
- **AND** 한 노드만 먼저 보낸 새 점은 다른 노드가 그 눈금에 다다를 때까지 그리지 않는다

#### Scenario: 새 점이 왔다

- **GIVEN** 1시간 창의 왼쪽에서 빠지는 점이 없고 이전 눈금의 값이 바뀌거나 빈 눈금이 뒤늦게 채워지지 않으며 마지막 15초 묶음이 아직 차지 않았다
- **WHEN** 5초 뒤 같은 묶음에 새 점이 하나 온다
- **THEN** 다 찬 15초 묶음의 값은 그대로이고 끝 묶음의 시각과 값만 바뀐다

#### Scenario: 1시간 창이 한 칸 이동한다

- **GIVEN** 5초 눈금 720개가 차 있고 첫 15초 묶음의 CPU 값은 차례로 0, 3, 6 %다
- **WHEN** 한 눈금이 더 들어와 첫 점이 기간 밖으로 빠진다
- **THEN** 남은 두 점의 평균을 쓰므로 첫 묶음의 값은 3 %에서 4.5 %가 된다

#### Scenario: 노드가 1분 안에 다시 표본을 보냈다

- **GIVEN** 두 노드의 메모리 전체가 각각 100 MiB이고 한 노드만 5초 눈금 4개를 건너뛰었다
- **WHEN** 그 노드의 다음 점이 들어와 15초 평균을 내기 전의 합을 다시 계산한다
- **THEN** 빈 눈금에도 그 노드의 직전 점을 써서 메모리 전체는 계속 200 MiB다
- **AND** 반올림한 앞뒤 점의 눈금 번호 차이가 12 이하면 CPU·메모리·디스크·네트워크 모두 같은 방법으로 잇는다

#### Scenario: 빠진 눈금이 12개이거나 아직 돌아오지 않았다

- **GIVEN** 한 노드는 매번 100 MiB를 보내고 다른 노드는 0번 눈금에 100 MiB를 보낸 뒤 13번 눈금에 돌아온다
- **WHEN** 메모리 전체를 모은다
- **THEN** 1번은 직전 눈금의 점을 써서 200 MiB이고 2~12번은 100 MiB이며 13번은 다시 200 MiB다
- **AND** 다음 표본이 아직 없을 때도 선이 이어지는 범위에서 마지막 표본의 바로 다음 눈금까지만 그 값을 쓴다

#### Scenario: 보이지 않는 탭

- **WHEN** 홈을 연 브라우저 탭이 보이지 않는다
- **THEN** 노드 지표와 VM 사용 목록을 5초마다 다시 묻지 않는다

### Requirement: 뒤처지거나 답하지 않는 노드가 1시간 선을 붙잡지 않는다

웹의 자원 카드는 답한 노드에 점이 있으면 시각을 가장 가까운 5초 눈금으로 반올림하고, 최신 응답의 끝 눈금과 3칸 이내인 노드 중 가장 이른 끝 눈금까지 최대 720칸을 그려야 한다(SHALL).

#### Scenario: 수집이 멈춘 노드

- **GIVEN** 노드 `a`의 끝 점은 지금이고 `b`는 답하지만 끝 점이 1분 전이며 `c`는 점 없이 답한다
- **WHEN** 선을 그린다
- **THEN** 끝은 `a`의 끝 점이고 `b`와 `c`는 뒤처진 노드가 된다
- **AND** `b`의 마지막 점은 그 눈금과 바로 다음 눈금의 합에 들고 그 뒤에는 빠진다

#### Scenario: 시각 차이가 16초인 노드 둘

- **GIVEN** 두 노드가 모두 응답하고 마지막 점이 각각 기준 분의 0초와 16초다
- **WHEN** 시각을 5초 눈금에 맞춘다
- **THEN** 0칸과 3칸으로 차이가 3칸이므로 지연으로 보지 않고 0초까지 그린다

#### Scenario: 오래전에 답을 멈춘 노드

- **GIVEN** CPU가 95 %이던 노드가 5시간 전부터 답하지 않고 다른 노드는 10 %다
- **WHEN** 선과 평균·최대를 셈한다
- **THEN** 선은 1시간 치이고 최대는 10 %다

#### Scenario: 이번에 답한 노드에 점이 없다

- **GIVEN** 이전에 받은 두 노드의 마지막 시각은 각각 10초와 15초다
- **WHEN** 이번에 응답한 노드에서는 점을 한 개도 얻지 못한다
- **THEN** 남은 표본으로 끝을 정해 10초까지 그린다

### Requirement: 넣지 못한 노드를 이름으로 적는다

웹은 자원 줄 아래에는 `GET /metrics/nodes`의 지난 답에 없는 온라인 노드와 답은 하지만 새 점이 뒤처진 노드를, VM별 사용량 아래에는 `GET /metrics/vms`가 `unreachable`·`unsupported`로 알린
노드를 "넣지 못한 노드"로 이름과 까닭을 적어야 한다(SHALL).

#### Scenario: 답에 없는 온라인 노드

- **GIVEN** 위트니스가 아닌 온라인 노드 `node-b`가 `GET /metrics/nodes`의 답에 없다
- **WHEN** 자원 줄을 본다
- **THEN** "넣지 못한 노드: node-b(실시간 지표 없음)."이 나온다
- **AND** 답에 없는 오프라인 노드는 적지 않는다

#### Scenario: 답하지만 뒤처진 노드

- **WHEN** 응답한 노드의 끝 점이 5초 눈금으로 반올림한 뒤 가장 앞선 노드보다 4칸 이상 뒤처졌다
- **THEN** 자원 줄 아래에 그 이름이 "(새 지표가 늦음)"과 함께 나온다

#### Scenario: VM별 사용량

- **WHEN** `GET /metrics/vms`의 `unreachable`에 `n2`, `unsupported`에 `n3`이 있다
- **THEN** 그 위젯 아래에 "n2(답하지 않음)"과 "n3(옛 버전)"이 나온다

### Requirement: 나아가지 않는 1시간 선은 갱신 멈춤이라 한다

웹의 자원 카드는 1시간 선의 끝 점이 없거나 그 시각이 20초 동안 바뀌지 않았거나 노드 지표 읽기가 실패하면 "5초마다 갱신" 대신 "갱신 멈춤"을 보여야 한다(SHALL).

#### Scenario: 끝 점이 멈췄다

- **WHEN** 5초마다 읽는 브라우저 시계로 끝 점의 시각이 마지막으로 바뀐 지 20초가 되었다
- **THEN** "갱신 멈춤"이다
- **AND** 20초가 되기 전에는 "5초마다 갱신"이다

#### Scenario: 받아 둔 점이 있는데 읽기가 실패한다

- **WHEN** 방금까지 나아가던 선의 다음 읽기가 4xx로 실패한다
- **THEN** 받은 선은 그대로 두고 곧바로 "갱신 멈춤"이 된다
- **AND** 5xx나 연결 오류면 두 번 더 시도한 뒤에야 실패로 본다

#### Scenario: 한 번도 받지 못했다

- **WHEN** 첫 읽기가 실패했다
- **THEN** 차트 자리에 오류 글이 나온다

### Requirement: 기간은 차트마다 고르고 사용자별로 기억한다

웹의 두 위젯은 자원 카드 넷과 VM별 사용량에 1시간·1일·1주·1개월·1년의 기간 고르기를 저마다 두고 브라우저의 `opl.<사용자>.home.range.<차트>`에 남기며, 남긴 값이 없으면 옛 홈 기간
`home.range`를 가까운 값으로 바꿔, 그것도 없으면 1시간으로 시작해야 한다(SHALL).

#### Scenario: CPU만 1일로

- **WHEN** CPU 카드의 기간을 1일로 바꾼다
- **THEN** CPU 카드만 `GET /metrics/cluster?range=day`를 그려 "1분마다 갱신"이 되고 메모리 카드는 "5초마다 갱신" 그대로다
- **AND** `home.range.cpu`에 `day`가 남아 홈을 다시 열어도 1일이다

#### Scenario: 옛 기간

- **GIVEN** 차트별 값이 없고 `home.range`가 `6h`, `7d`, `30d` 가운데 하나다
- **WHEN** 홈을 연다
- **THEN** 처음 기간은 차례로 1일, 1주, 1개월이다
- **AND** 모르는 값이면 1시간이고, 다른 사용자의 값은 쓰지 않는다

#### Scenario: VM별 사용량을 1년으로

- **WHEN** VM별 사용량의 기간을 1년으로 바꾼다
- **THEN** 보이는 VM 중 `usage`가 `ok`인 VM마다 `GET /vms/{key}/metrics/history?range=year&points=120`을 읽어 작은 차트를 그린다
- **AND** VM 줄의 지금 값은 `GET /metrics/vms`에서 항목마다 마지막으로 값이 있는 점을 쓴다. CPU가 37, `null` 순서면 37 %다

#### Scenario: 고른 기간을 다시 누른다

- **WHEN** 이미 1일인 CPU 카드에서 1일을 다시 누른다
- **THEN** 선택은 1일 그대로다

#### Scenario: 로그인할 때 서버에서 기간을 받았다

- **GIVEN** CPU 카드의 미전송 변경이 없고 로그인할 때 `home.range.cpu`의 서버 값이 `week`였다
- **WHEN** 사용자별 사본을 맞춘 뒤 홈을 연다
- **THEN** CPU 카드의 기간은 1주다

### Requirement: 큰 차트는 카드와 같은 기간과 자료를 그린다

웹의 자원 카드는 제목을 누르면 카드와 같은 기간과 원자료를 쓰는 큰 차트를 대화상자로 열고, 자료가 있으면 자원별 산출 방법과 노드별 값을 함께 보이며, 닫으면 누른 제목으로 초점을 돌려야 한다(SHALL).

#### Scenario: 큰 차트에서 기간을 바꾼다

- **GIVEN** 메모리 카드와 큰 차트가 1시간의 평균 6 GiB·최대 8 GiB를 보인다
- **WHEN** 큰 차트에서 1일을 고른다
- **THEN** 카드도 1일이 되고 둘의 평균과 최대를 같은 기간으로 다시 계산하며 `home.range.memory`에 `day`가 남는다

#### Scenario: 자원별로 계열을 나눈다

- **GIVEN** 받기 3 MiB/s와 보내기 2 MiB/s를 합쳐 네트워크 카드에는 5 MiB/s가 보인다
- **WHEN** 네트워크의 큰 차트를 연다
- **THEN** 받기 3 MiB/s와 보내기 2 MiB/s가 각각 한 계열로 보인다
- **AND** 디스크는 읽기와 쓰기, 메모리는 사용과 전체를 따로 그린다

#### Scenario: 메모리 차트의 산출 방법을 확인한다

- **GIVEN** 1시간 차트의 끝 묶음에서 모든 온라인 일반 노드가 세 눈금 모두에 응답했다. 사용량은 8 GiB, 전체는 16 GiB다
- **WHEN** 메모리 카드 제목을 누른다
- **THEN** 대화상자는 기간과 지표 이름을 쓰고, 차트 아래에 측정 대상, 노드와 클러스터의 계산식, 점 하나의 간격, 현재·평균·최대와 카드 숫자의 의미를 안내한다
- **AND** 노드의 사용량은 `MemTotal`에서 `MemAvailable`을 뺀 값이고 5초 표본 세 개를 15초로 묶는다고 안내한다. 노드별 현재 값 표에는 사용량과 전체를 따로 더한 8 GiB와 16 GiB가 나온다

#### Scenario: 한 시간의 노드별 CPU를 계산한다

- **GIVEN** 온라인인 일반 노드 세 대의 논리 코어 수가 8, 24, 64이고 같은 끝 묶음에서 각각 CPU 사용률이 10%, 30%, 모름이다
- **WHEN** 1시간 CPU 차트의 노드별 현재 값 표를 본다
- **THEN** 사용 중인 코어를 0.80, 7.20, "—"로 적고 마지막 노드의 논리 코어 64개는 그 행에만 보인다
- **AND** 클러스터 행은 값을 아는 두 노드의 사용 중인 코어 8.00개를 논리 코어 32개로 나눈 25%를 표시한다

#### Scenario: 기록에서 노드 일부만 돌아온다

- **GIVEN** 1주 네트워크 차트의 `GET /metrics/cluster` 응답이 `step_ms=5400000`, `node_count=30`이고 `nodes`에는 평균 CPU 사용률 상위 20대가 있다
- **WHEN** 산출 방법을 확인한다
- **THEN** 점 하나가 1.5시간 평균임을 안내하고 노드별 평균 표에는 응답의 `avg`에서 수신과 송신을 각 열로 표시한다
- **AND** 30대를 집계하고 그중 20대만 표시한다고 알리며 클러스터 합계 행은 생략한다. 모든 노드 행이 있으면 합계를 보이고 기록이 없는 구간에 따라 차트 평균과 다를 수 있음을 알린다

#### Scenario: 아직 계열이나 노드별 값이 없다

- **WHEN** 창 높이가 1,000px일 때 큰 차트를 열었지만 아직 계열을 받지 못했다
- **THEN** 차트 높이를 400px로 지정하고 산출 방법은 표시하지 않는다. 높이는 창 높이의 40%를 220~560px 안에서 반올림해 정한다
- **AND** 계열은 있지만 노드 행이 없으면 산출 방법만 표시하고 노드별 표는 생략한다

#### Scenario: 닫는다

- **WHEN** Esc로 닫는다
- **THEN** 초점이 메모리 카드의 제목으로 돌아간다

### Requirement: 큰 차트의 지금 값에는 시간 제한이 있다

웹의 큰 차트 머리 통계는 계열별로 끝 두 칸에서 찾은 최근 값이 현재 시각에서 세 칸 간격 이내일 때만 지금 값으로 보여야 한다(SHALL).

#### Scenario: 한 칸 전 값만 있다

- **GIVEN** 간격이 15초이고 끝 두 칸이 37과 빈 값이다
- **WHEN** 37이 있는 칸의 시작과 화면의 판정 시각 사이가 45초다
- **THEN** 지금 값은 37이고 판정 시각이 45초를 넘기면 "—"다. 판정에는 `useNow(30_000)`의 시각을 쓴다. 끝 두 칸이 모두 비면 그 앞 값도 쓰지 않는다

#### Scenario: 메모리 통계를 펼친다

- **WHEN** 메모리 사용과 전체가 있는 큰 차트에서 "표로 보기"를 누른다
- **THEN** 두 계열의 평균·최대·최소를 요약하고 시각별 값도 표로 보인다

### Requirement: 오버커밋 한도가 꺼진 클러스터에는 켜기를 한 줄로 권한다

웹의 자원 줄은 `GET /capacity`의 `overcommit_suggested`가 `true`이고 사용자가 설정을 바꿀 수 있으면 `/settings#card-overcommit`으로 가는 권유 한 줄을 보이되, 그 사용자가 닫은 뒤에는 그
브라우저에서 다시 보이지 않아야 한다(SHALL).

#### Scenario: 닫는다

- **WHEN** 관리자가 권유를 닫는다
- **THEN** 줄이 사라지고 `opl.<사용자>.overcommit.nudge`에 `dismissed`가 남아 홈을 다시 열어도 없다

#### Scenario: 설정을 바꿀 수 없는 사용자

- **WHEN** 역할이 `operator`인 사용자가 같은 홈을 연다
- **THEN** 권유가 없다

#### Scenario: 설정에서 권유를 닫았다

- **WHEN** 설정에서 오버커밋 권유를 닫고 같은 사용자로 홈을 다시 연다
- **THEN** 같은 닫음 상태를 읽어 홈의 권유도 보이지 않는다

### Requirement: 전체 보기는 고른 자원을 많이 쓰는 VM 여덟을 보인다

웹의 VM별 사용량은 전체 보기에서 CPU(기본)·메모리·디스크 I/O·네트워크 가운데 고른 정렬로 상위 8대를 보이고, "모두 보기"는 VM 목록을 같은 정렬로 열어야 한다(SHALL).

#### Scenario: 메모리로 바꾼다

- **WHEN** 정렬을 메모리로 바꾼다
- **THEN** `GET /metrics/vms?sort=memory&limit=8`을 묻고 "모두 보기"는 `/vms?sort=-use_mem`으로 간다
- **AND** 처음의 CPU 정렬은 `sort=cpu&limit=8`과 `/vms?sort=-use_cpu`다

#### Scenario: 정렬은 기억하지 않는다

- **WHEN** 정렬을 메모리로 바꾸고 홈을 다시 연다
- **THEN** 정렬은 CPU다(보기·고른 노드·기간은 남는다)

#### Scenario: 볼 것이 없거나 읽지 못했다

- **WHEN** 답의 VM이 0개이거나 첫 읽기가 실패했다
- **THEN** 표 대신 앞은 "볼 수 있는 VM이 없습니다.", 뒤는 오류 글이다

#### Scenario: 장기 기록만 읽지 못한다

- **GIVEN** 사용 목록의 CPU는 37 %이고 선택 기간의 기록은 아직 없다
- **WHEN** 해당 VM의 1일 기록 요청이 실패한다
- **THEN** 기록 차트에는 그릴 점이 없고 사용 목록에서 얻은 지금 값은 37 %다

### Requirement: 노드별 보기는 VM이 없는 노드까지 노드마다 묶는다

웹의 VM별 사용량은 노드별 보기에서 위트니스를 뺀 모든 노드를 오프라인 노드와 VM이 없는 노드까지 이름 순의 머리 줄로 두고, 그 아래에 정렬 순으로 VM을 3대까지, 노드가 없는 VM은 맨 끝에
두어야 한다(SHALL).

#### Scenario: VM이 없는 오프라인 노드

- **GIVEN** 온라인 노드 `node-a`에 켜진 VM과 꺼진 VM이 하나씩 있고 오프라인 노드 `node-b`에는 VM이 없다
- **WHEN** 노드별로 바꾼다
- **THEN** 줄은 `node-a`, 그 VM 둘, `node-b` 차례다
- **AND** `node-a`의 머리는 "실행 1 · 정지 1", `node-b`의 머리는 "오프라인"과 "VM 없음"이다

#### Scenario: 머리 줄의 수

- **WHEN** 노드에 템플릿과 실패한 VM이 있다
- **THEN** 수는 사용 목록이 아니라 VM 목록으로 세어 템플릿을 빼고, 실패한 VM이 있을 때만 "실패"를 더한다

#### Scenario: 보기를 기억한다

- **WHEN** 노드별로 바꾸고 홈을 다시 연다
- **THEN** 노드별 그대로이고 `opl.<사용자>.home.vmUsageView`는 `nodes`다

#### Scenario: 노드별로 묻는다

- **WHEN** CPU 정렬에서 노드별 보기를 처음 연다
- **THEN** `GET /metrics/vms?sort=cpu&limit=100`에 5분 전을 `since`로 붙여 묻는다
- **AND** 다음 순위 요청은 직전 `ok` VM들의 마지막 표본 시각 중 최솟값 하나를 공통 `since`로 쓴다. 값이 없으면 5분 전을 쓴다

#### Scenario: 3대보다 많은 노드

- **GIVEN** 받은 사용 목록에 `node-a`의 VM이 5대 있다
- **WHEN** 모든 노드를 본다
- **THEN** `node-a` 아래에는 3대와 "node-a의 VM 2개 더 — 목록에서 보기"가 나오고, 누르면 `/vms?node=<node-a의 id>`로 간다

#### Scenario: 노드 목록에 없는 노드의 VM

- **WHEN** 받은 VM의 노드가 노드 목록에 없다
- **THEN** 그 VM은 "노드 없음"이 아니라 그 노드의 묶음에 들고, 그 머리 줄의 용량과 사용 칸은 비어 있다

#### Scenario: 실행 노드와 지정 노드가 다르다

- **GIVEN** VM의 `status.node`는 `a`, `spec.node`는 `b`다
- **WHEN** 사용 목록에는 노드 `c`가 있다
- **THEN** 머리의 대수는 `a`에 더하고 사용 줄은 `c`에 놓는다. 사용 응답에 노드가 없으면 상태, 지정 노드 순으로 찾는다

### Requirement: 노드별 보기에서 노드 하나를 골라 볼 수 있다

웹의 VM별 사용량은 노드가 둘 이상이면 노드별 보기에 노드 고르기를 두고, 고른 노드만 VM 8대까지 보이며, 고른 노드를 사용자별로 기억하되 없어진 노드면 모든 노드로 보아야 한다(SHALL).

#### Scenario: 노드를 고른다

- **WHEN** `node-b`를 고른다
- **THEN** 다른 노드의 줄이 사라지고 `opl.<사용자>.home.vmUsageNode`에 그 노드의 id가 남으며, 홈을 다시 열어도 `node-b`가 골라져 있다

#### Scenario: 노드가 많다

- **WHEN** 노드가 7대이거나 휴대폰이다
- **THEN** 단추 줄 대신 목록 상자로 고른다

#### Scenario: 선택한 노드가 상위 100대에 없다

- **WHEN** 받은 VM 100대가 모두 다른 노드에 있을 때 `n1`만 고른다
- **THEN** `n1`의 사용 줄은 없고 요약의 수와 선두 VM, "모두 보기"의 범위는 바뀌지 않는다

### Requirement: 노드 머리 줄은 그 노드의 용량과 사용을 말한다

웹의 노드별 보기는 머리 줄에 VM 사용의 합이 아니라 노드 지표로 잰 그 노드의 CPU·메모리 사용을 보이고, 용량 칸에는 노드 전체를, 오버커밋 한도가 있으면 할당 가능과 그 배율을 보여야
한다(SHALL).

#### Scenario: 한도가 없는 노드

- **GIVEN** `node-a`가 스레드 16개·64 GiB이고 노드 지표가 CPU 41 %, 메모리 5120 / 8192 MiB다
- **AND** 용량의 `vcpus_defined`는 6, `vcpus_allocated`는 4다
- **WHEN** 노드별로 본다
- **THEN** 용량 칸은 "16 vCPU · 64 GiB"와 "노드 전체", CPU 칸은 "41 %"와 "할당 6 / 16 vCPU (실행 4)"다
- **AND** 표의 값 영역이 8.5rem 이상이면 메모리 칸은 노드 메모리에 사용률을 곱한 "40 GiB / 64 GiB · 63 %"다
- **AND** 노드 이름은 `/nodes/node-a`로 간다

#### Scenario: 한도가 있는 노드

- **WHEN** 노드의 `vcpus_allocatable`이 32이고 배율이 클러스터의 ×4다
- **THEN** 용량 칸의 CPU는 "32 vCPU", 그 아래는 "할당 가능 · 물리 8 × 4배"다

#### Scenario: 노드의 디스크

- **GIVEN** 노드의 VM 디스크가 2.1 GiB 할당에 1.2 GiB를 쓰고, 풀 셋이 함께 쓰는 38.6 GiB 디스크의 사용이 6 GiB다
- **WHEN** 노드 줄의 디스크 칸을 본다
- **THEN** "1.2 GiB / 2.1 GiB (57 %)"와 I/O, 그 아래 "디스크 6 GiB / 38.6 GiB (디스크 1개, 풀 3개 공유)"다
- **AND** 백업이 같은 디스크에 있으면 주의 그림이 붙는다

#### Scenario: 노드에 VM 디스크가 없다

- **WHEN** VM 실제 사용을 알고 할당 합이 0이다
- **THEN** VM 디스크가 없다는 글과 I/O를 보이고 VM 디스크 막대는 비운다. 실제 사용을 모르면 I/O만 남는다

### Requirement: 지금 값은 항목마다 마지막으로 아는 값을 쓴다

웹의 VM별 사용량은 VM의 CPU, 메모리 RSS, 디스크 I/O, 네트워크의 각 방향에서 마지막 유효값을 따로 찾고 긴 기간을 고른 노드 머리에는 그 기간 기록의 마지막 유효한 평균을 써야 한다(SHALL).

#### Scenario: 방향마다 마지막으로 아는 점이 다르다

- **GIVEN** VM의 마지막 두 점은 차례대로 받기 3과 5, 보내기 2와 빈 값이다
- **WHEN** 네트워크의 지금 값을 읽는다
- **THEN** 받기 5와 보내기 2를 더한 7이다. 디스크 I/O는 각 시각의 읽기와 쓰기를 먼저 합쳐 마지막 유효값을 찾는다

### Requirement: VM 줄은 할당을 고정 칸에, 사용을 저마다의 기준으로 보인다

웹의 VM별 사용량은 VM마다 vCPU·메모리·디스크 크기를 할당 칸에 두고, 사용을 읽은 VM의 사용 칸에는 작은 차트와 지금 값, CPU는 그 VM의 vCPU 대비, 메모리는 게스트가 사용량을 알려 줄 때 게스트 전체 대비, 네트워크와 (디스크의 실제
사용을 모르면) 디스크 I/O는 보이는 VM 가운데 가장 큰 값 대비의 막대를 그려야 한다(SHALL).

#### Scenario: 메모리 칸이 좁다

- **WHEN** 게스트 사용·전체 및 노드 기준 사용을 한 줄에 담기 어렵다
- **THEN** 사용량과 전체 크기를 별도 요소로 표시한다. 노드 줄은 줄바꿈을 허용하되 숫자와 단위 사이에는 줄바꿈 없는 공백을 쓴다

#### Scenario: 노드와 게스트가 서로 다른 메모리를 보고한다

- **GIVEN** 노드의 마지막 RSS는 6 GiB, 게스트 전체는 4 GiB, 사용 가능은 1 GiB다
- **WHEN** VM의 메모리를 본다
- **THEN** 게스트 사용은 3 GiB로 계산해 75 %를 표시하고 노드 값도 구분한다. 정렬과 추세는 계속 노드 지표를 쓴다
- **AND** 노드의 현재 값이 없으면 게스트 비율만으로 채우지 않는다

#### Scenario: 도는 VM

- **GIVEN** 4 vCPU·8 GiB·20 GiB VM `db`가 `node-a`에서 돌고 마지막 점이 CPU 92 %, 메모리 6 GiB다
- **WHEN** 전체 보기를 본다
- **THEN** 할당은 "4 vCPU · 8 GiB"와 "디스크 20 GiB", CPU 막대는 92 %다. 게스트 응답이 없으면 메모리는 노드가 쓴 6 GiB로 표시하고 할당 대비 백분율은 붙이지 않는다
- **AND** 이름 아래에 노드와 주소(모르면 그 까닭)가 있고, 이름은 그 VM의 모니터 탭으로 간다

#### Scenario: 켜진 시각

- **WHEN** VM의 `started_at`을 안다
- **THEN** 이름에 올리면 켜진 시각이 나온다

#### Scenario: 정한 전체가 없는 값

- **WHEN** 보이는 VM의 디스크 I/O가 10 MiB/s와 5 MiB/s이고 두 VM의 디스크 사용을 모른다
- **THEN** 막대는 100 %와 50 %이고 주의 색을 쓰지 않는다

#### Scenario: 표의 네트워크 칸이 좁다

- **WHEN** 받기 2 KiB/s, 보내기 1 KiB/s의 폭이 좁은 표를 본다
- **THEN** 눈에는 합계 3 KiB/s가 보이고 화면 읽기 이름은 두 방향을 구분한다. 폭이 넉넉하면 표도 두 방향을 나눈다

### Requirement: 디스크 칸은 실제 사용을 알 때 할당과 함께 보인다

웹의 VM별 사용량은 `usage`가 `ok`인 VM의 할당 합이 양수이고 모든 볼륨에서 `allocated_bytes`를 실제 사용량으로 해석할 수 있으면 디스크 칸에 실제 사용과 할당을 I/O와 함께 보이고 표에서는 실제 사용이 할당 이하일 때만 백분율을 붙이며, 할당 합이 0이거나 실제 사용을 모르면 I/O만 보여야 한다(SHALL).

#### Scenario: 디스크 하나가 공유 LVM이다

- **WHEN** 목록에서 풀을 찾았고 공유 LVM으로 확인되거나, 해당 풀을 찾지 못하고 보고한 할당 크기가 가상 크기 이상이다
- **THEN** `vmDisks`는 실제 사용량을 알 수 없다고 판정한다. VM 목록과 홈에서 LV 크기를 실제 사용량 합에 넣지 않는다
- **AND** VM 개요·하드웨어의 개별 볼륨은 같은 판정으로 LV 예약량을 구분한다. 개요에 할당 크기가 없으면 가상 크기만 표시한다

#### Scenario: 볼륨 하나

- **GIVEN** 도는 VM의 볼륨이 2 GiB이고 실제 사용이 1.2 GiB, I/O가 3 KiB/s다
- **WHEN** 디스크 칸을 본다
- **THEN** "1.2 GiB / 2 GiB (60 %) · I/O 3 KiB/s"이고 막대는 60 %다
- **AND** 모든 볼륨에 `allocated_at`이 있으면 포인터를 올릴 때 가장 오래된 측정 시각이 나온다. 하나라도 없으면 측정 시각을 생략한다

#### Scenario: 표에서 실제 사용이 할당과 같거나 더 크다

- **GIVEN** VM의 볼륨 할당 합이 2 GiB이고 I/O는 3 KiB/s다
- **WHEN** 실제 사용이 2 GiB에서 3 GiB로 늘어난다
- **THEN** 표의 디스크 칸은 "2 GiB / 2 GiB (100 %) · I/O 3 KiB/s"에서 "3 GiB / 2 GiB · I/O 3 KiB/s"로 바뀐다
- **AND** 막대는 가득 찬 채로 초과를 나타내는 빗금이 생긴다

#### Scenario: 사용을 모르는 볼륨이 섞였다

- **WHEN** 볼륨 둘 가운데 하나의 실제 사용을 모른다
- **THEN** 아는 것만의 합을 보이지 않고 I/O만 보인다

#### Scenario: 할당 합이 0이다

- **WHEN** 사용 목록은 `ok`이지만 VM의 볼륨 할당 합이 0이다
- **THEN** 디스크 사용 비율을 적지 않고 I/O만 보인다

### Requirement: 사용을 읽지 못한 VM에는 0 대신 상태와 까닭을 보인다

웹의 VM별 사용량은 `usage`가 `ok`가 아닌 VM에 할당을 그대로 두고 사용 칸에는 차트와 막대 없이 상태를, `usage`가 `stopped`도 아니면 읽지 못한 까닭도 보여야 한다(SHALL).

#### Scenario: 꺼진 VM

- **GIVEN** 꺼진 VM `old`의 `guest_os`가 `Ubuntu 24.04.1 LTS`다
- **WHEN** 그 줄을 본다
- **THEN** 할당과 "정지", 마지막 게스트 OS가 있고 차트와 막대는 없다

#### Scenario: 노드가 답하지 않는다

- **WHEN** VM의 `usage`가 `unavailable`이다
- **THEN** 상태 옆에 "노드 닿지 않음"이 나온다

#### Scenario: 실패한 VM

- **WHEN** 실패한 VM의 `usage`가 `stopped`로 온다
- **THEN** 상태는 "실패"이고 까닭은 없다. 마지막 게스트 OS를 알면 함께 보인다

### Requirement: 접속한 노드가 사용 목록을 모르면 지난 1시간의 상위 VM으로 대신한다

웹의 VM별 사용량은 루트 `cluster.read`가 있는 사용자가 접속한 노드가 `vm-metrics-list`를 알리지 않으면 `GET /metrics/cluster`의 지난 1시간 평균 CPU 상위 VM을 8대까지 할당과 함께 보이고,
업그레이드 안내를 적으며 보기·정렬·기간 고르기를 감춰야 한다(SHALL).

#### Scenario: 업그레이드하지 않은 노드에 접속했다

- **GIVEN** 접속한 노드의 `features`에 `vm-metrics-list`가 없고 상위 VM이 2 vCPU·2 GiB `db`다
- **WHEN** 홈을 연다
- **THEN** `db`의 할당은 VM 목록에서 채운 "2 vCPU · 2 GiB"이고 사용 칸은 "노드 업그레이드 필요"다
- **AND** 전에 노드별 보기를 골랐어도 전체 보기다

#### Scenario: 노드를 읽을 수 없는 사용자

- **WHEN** 루트 `cluster.read`가 없는 사용자가 홈을 연다
- **THEN** 노드의 기능을 가리지 않고 `GET /metrics/vms`를 묻는다

#### Scenario: 옛 상위 목록에 지워진 VM이 있다

- **GIVEN** 상위 9대 중 첫 번째 VM만 현재 VM 목록에 없다
- **WHEN** 옛 응답으로 줄을 만든다
- **THEN** 먼저 8대를 고르고 이름을 맞추므로 7줄이고 9번째 VM을 보충하지 않는다. 크기를 읽지 못한 볼륨은 0으로 센다

### Requirement: 요약 줄은 VM의 수와 가장 많이 쓰는 VM을 말한다

웹의 VM별 사용량은 표 위에 볼 수 있는 VM의 실행·정지·실패 수와, 받은 순위에서 사용을 읽은 첫 VM의 이름과 지금 값을 보여야 한다(SHALL).

#### Scenario: CPU로 정렬했다

- **GIVEN** 도는 VM `db`의 CPU가 92 %이고 꺼진 VM이 하나 있다
- **WHEN** 요약 줄을 본다
- **THEN** "실행 1 · 정지 1 · 실패 0"과 "CPU 가장 많이: db 92 %"다

#### Scenario: 사용을 읽은 VM이 없다

- **WHEN** 받은 VM의 `usage`가 모두 `ok`가 아니다
- **THEN** 수만 보이고 가장 많이 쓰는 VM은 적지 않는다

#### Scenario: 순위를 다시 매기기 전에 사용률이 뒤바뀐다

- **GIVEN** 사용을 읽은 순서는 `a`, `b`이고 새 CPU 값은 각각 10 %, 90 %다
- **WHEN** 같은 순서로 새 점만 받는다
- **THEN** 선두는 `a`이고 이름을 누르면 모니터 탭으로 간다. VM 목록이 없으면 요약을 표시하지 않는다

### Requirement: 드나드는 VM이 표를 흔들지 않는다

웹의 VM별 사용량은 VM이 생기고 사라져도 이름 열을 줄이지 않고, "노드 없음" 묶음은 처음에 바로 반영하고 이후 유무가 바뀌면 5초 기다리며, 표에서는 보기와 선택 노드가 같은 동안 더 보기 행을 뺀 최대 줄 수만큼 자리를 지켜야 한다(SHALL).

#### Scenario: 막 만든 VM

- **WHEN** 이미 노드별 보기를 연 상태에서 노드가 정해지지 않은 VM이 나타났다가 5초 안에 노드를 얻는다
- **THEN** "노드 없음" 묶음은 나타나지 않는다
- **AND** 다른 묶음도 하나도 남지 않으면 빈 묶음을 만들어 두지 않는다

#### Scenario: 긴 이름의 VM이 지워졌다

- **GIVEN** 가장 긴 이름이 19글자라 이름 열이 22글자 폭이다
- **WHEN** 그 VM이 지워진다
- **THEN** 폭은 22글자 그대로다(처음 폭은 18글자부터, 가장 넓어도 24글자)

#### Scenario: 상위 목록에서 VM이 빠졌다

- **WHEN** 전체 보기의 줄이 8에서 7로 준다
- **THEN** 빈 줄 하나가 남아 표 아래가 움직이지 않는다(카드로 보일 때는 빈 줄을 두지 않는다)

### Requirement: 표가 들지 않는 폭에서는 카드로 보인다

웹의 VM별 사용량은 휴대폰이거나 표가 놓일 칸이 46rem보다 좁으면 표 대신 VM마다의 카드로 보여야 한다(SHALL).

#### Scenario: 좁은 창의 노드별 보기

- **WHEN** 노드별 보기를 연 창을 좁혀 칸이 46rem 아래가 된다
- **THEN** 노드마다 이름·VM 수·CPU와 메모리의 사용과 할당이 두 줄로 나오고 그 아래에 VM 카드가 놓인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 자원 줄은 네 자원을 같은 짜임의 카드로 보인다 | `web/src/dashboard/ResourcesWidget.tsx::ResourcesWidget` `web/src/dashboard/ResourcesWidget.tsx::ResourceCard` `web/src/dashboard/ResourcesWidget.tsx::historyTrend` `web/src/dashboard/resourceRow.ts::RESOURCE_ROW_HOLD` `web/src/pages/DashboardPage.tsx::Dashboard` `web/src/dashboard/ResourcesWidget.tsx::avgMax` `web/src/dashboard/ResourcesWidget.tsx::added` | `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 |
| 자원 카드의 큰 사용률은 0 %나 100 %로 반올림하지 않는다 | `web/src/dashboard/ResourcesWidget.tsx::usedPct` | `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 |
| 전체가 있는 사용 막대는 80 %부터 주의, 95 %부터 위험이다 | `web/src/components/UsageMeter.tsx::meterLevel` `web/src/dashboard/ResourcesWidget.tsx::ResourceCard` `web/src/dashboard/VmUsageWidget.tsx::UsageCell` | `web/src/components/UsageMeter.test.tsx` | 시험 |
| 할당은 전원과 상관없이 있는 모든 VM의 몫이다 | `web/src/dashboard/ResourcesWidget.tsx::definedOf` `web/src/dashboard/ResourcesWidget.tsx::clusterDefined` `web/src/dashboard/ResourcesWidget.tsx::ResourcesWidget` | `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 |
| 모든 VM을 볼 수 없으면 목록으로 할당을 세지 않는다 | `web/src/dashboard/ResourcesWidget.tsx::ResourcesWidget` `web/src/dashboard/VmUsageWidget.tsx::hostsOf` `web/src/dashboard/VmUsageWidget.tsx::HostAlloc` | `web/src/dashboard/ClusterDashboard.test.tsx` `web/src/dashboard/vmUsageGroups.test.ts` | 시험 |
| 할당의 넘침은 중립이고 실행 중의 넘침만 주의한다 | `web/src/dashboard/MeterFacts.tsx::Ratio` `web/src/dashboard/MeterFacts.tsx::AllocValue` `web/src/physical/capacity.ts::LEGACY_CPU_WARN_RATIO` | `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 |
| 한도가 있으면 할당은 켜기로 된 VM을 할당 가능으로 나눈 것이다 | `web/src/dashboard/ResourcesWidget.tsx::ResourcesWidget` `web/src/dashboard/ResourcesWidget.tsx::DefinedValue` `web/src/dashboard/ResourcesWidget.tsx::AllocHelp` `web/src/dashboard/MeterFacts.tsx::LimitValue` `web/src/dashboard/texts.ts::shortRatio` `crates/orbivisor-api/src/overcommit_api.rs::defined_on` `crates/orbivisor-api/src/overcommit_api.rs::attach` `crates/orbivisor-api/src/overcommit_api.rs::node_limits_with` `crates/orbivisor-api/src/placement.rs::ft_secondary` `crates/orbivisor-api/src/placement.rs::Load` `crates/orbivisor-api/src/scheduler.rs::vm_small_mib` | `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 (실기 미확인) |
| 한도를 넘은 노드가 있으면 그 자원의 할당에 초과를 붙인다 | `web/src/dashboard/ResourcesWidget.tsx::ResourcesWidget` `web/src/dashboard/MeterFacts.tsx::OverTag` | `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 |
| 스토리지 카드는 디스크마다 한 번 세고 사용을 둘로 나눈다 | `web/src/physical/disks.ts::clusterDisks` `web/src/physical/disks.ts::otherUsed` `web/src/physical/disks.ts::diskTotalText` `web/src/dashboard/ResourcesWidget.tsx::fillText` `web/src/i18n/ko.json` `web/src/i18n/en.json` | `web/src/dashboard/Home.test.tsx` `web/src/physical/disks.test.ts` `web/src/dashboard/usage.test.ts` `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 |
| 네트워크의 지금 값은 노드의 마지막 점을 더한 것이다 | `web/src/dashboard/ResourcesWidget.tsx::ResourcesWidget` `web/src/dashboard/usage.ts::rateText` | `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 |
| 1시간 선은 노드의 5초 점을 클러스터 한 줄로 모은 것이다 | `web/src/dashboard/usage.ts::clusterLive` `web/src/dashboard/usage.ts::LIVE_BRIDGE_SLOTS` `web/src/dashboard/usage.ts::smoothLive` `web/src/dashboard/usage.ts::useNodeLive` `web/src/dashboard/usage.ts::useVmUsage` | `web/src/dashboard/usage.test.ts` `web/src/dashboard/Home.test.tsx` | 시험 |
| 뒤처지거나 답하지 않는 노드가 1시간 선을 붙잡지 않는다 | `web/src/dashboard/usage.ts::clusterLive` `web/src/dashboard/usage.ts::LIVE_LAG_SLOTS` `web/src/dashboard/usage.ts::fetchNodeLive` | `web/src/dashboard/usage.test.ts` | 시험 |
| 넣지 못한 노드를 이름으로 적는다 | `web/src/dashboard/ResourcesWidget.tsx::ResourcesWidget` `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget` | `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 |
| 나아가지 않는 1시간 선은 갱신 멈춤이라 한다 | `web/src/dashboard/ResourcesWidget.tsx::isLiveFresh` `web/src/dashboard/ResourcesWidget.tsx::LIVE_STALE_MS` `web/src/dashboard/ChartRange.tsx::RefreshNote` `web/src/api/queryClient.ts::createQueryClient` | `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 |
| 기간은 차트마다 고르고 사용자별로 기억한다 | `web/src/dashboard/usage.ts::useChartRange` `web/src/dashboard/usage.ts::readChartRange` `web/src/dashboard/usage.ts::homeRangeOf` `web/src/dashboard/usage.ts::useVmTrendHistory` `web/src/charts/metrics.ts::useClusterHistory` `web/src/dashboard/ChartRange.tsx::ChartRange` `web/src/dashboard/VmUsageWidget.tsx::nowOf` `web/src/dashboard/usage.ts::lastValue` `web/src/lib/prefsSync.ts::merge` | `web/src/dashboard/ClusterDashboard.test.tsx` `web/src/dashboard/Home.test.tsx` `web/src/dashboard/usage.test.ts` | 시험 |
| 큰 차트는 카드와 같은 기간과 자료를 그린다 | `web/src/dashboard/ResourcesWidget.tsx::BigChart` `web/src/dashboard/ChartBasis.tsx::ChartBasis` `web/src/dashboard/ChartBasis.tsx::Parts` `web/src/dashboard/usage.ts::livePart` `web/src/dashboard/usage.ts::liveSeries` `web/src/charts/metrics.ts::pointTimes` `web/src/i18n/ko.json` `crates/orbivisor-api/src/metrics_history.rs::merge_digest` | `web/src/dashboard/ClusterDashboard.test.tsx` `web/src/dashboard/ChartBasis.test.tsx` `web/src/dashboard/usage.test.ts` `crates/orbivisor-api/src/metrics_history.rs::more_than_twenty_nodes_keep_the_busiest_rows` | 시험 |
| 오버커밋 한도가 꺼진 클러스터에는 켜기를 한 줄로 권한다 | `web/src/dashboard/OvercommitNudge.tsx::OvercommitNudge` `web/src/overcommit/model.ts::useNudge` `web/src/settings/OvercommitSection.tsx::OvercommitSection` | `web/src/dashboard/ClusterDashboard.test.tsx` | 시험 (실기 미확인) |
| 전체 보기는 고른 자원을 많이 쓰는 VM 여덟을 보인다 | `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget` `web/src/dashboard/VmUsageWidget.tsx::LIST_SORT` | `web/src/dashboard/Home.test.tsx` | 시험 |
| 노드별 보기는 VM이 없는 노드까지 노드마다 묶는다 | `web/src/dashboard/VmUsageWidget.tsx::groupByNode` `web/src/dashboard/VmUsageWidget.tsx::hostsOf` `web/src/dashboard/VmUsageWidget.tsx::countsText` `web/src/dashboard/VmUsageWidget.tsx::useView` `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget` `web/src/dashboard/usage.ts::fetchVmUsage` | `web/src/dashboard/Home.test.tsx` `web/src/dashboard/vmUsageGroups.test.ts` `web/src/dashboard/usage.test.ts` | 시험 |
| 노드별 보기에서 노드 하나를 골라 볼 수 있다 | `web/src/dashboard/VmUsageWidget.tsx::useFocusNode` `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget` | `web/src/dashboard/Home.test.tsx` | 시험 |
| 노드 머리 줄은 그 노드의 용량과 사용을 말한다 | `web/src/dashboard/VmUsageWidget.tsx::NodeRow` `web/src/dashboard/VmUsageWidget.tsx::NodeName` `web/src/dashboard/VmUsageWidget.tsx::hostNow` `web/src/dashboard/VmUsageWidget.tsx::HostDisk` `web/src/dashboard/texts.ts::cpuLimitSub` `web/src/physical/disks.ts::nodeDisks` | `web/src/dashboard/Home.test.tsx` `web/src/dashboard/vmUsageGroups.test.ts` `web/src/dashboard/texts.test.ts` | 시험 |
| VM 줄은 할당을 고정 칸에, 사용을 저마다의 기준으로 보인다 | `web/src/dashboard/VmUsageWidget.tsx::VmRow` `web/src/dashboard/VmUsageWidget.tsx::UsageCell` `web/src/dashboard/VmUsageWidget.tsx::peaksOf` `web/src/dashboard/NetText.tsx::NetText` `web/src/vms/facts.ts::guestMemory` | `web/src/dashboard/Home.test.tsx` | 시험 |
| 디스크 칸은 실제 사용을 알 때 할당과 함께 보인다 | `web/src/dashboard/VmUsageWidget.tsx::UsageCell` `web/src/physical/disks.ts::vmDisks` `web/src/components/UsageMeter.tsx::Bar` `web/src/components/UsageMeter.tsx::percentText` `web/src/storage/san.ts::sizedByLv` `web/src/storage/san.ts::reservedText` `web/src/vms/VmListPage.tsx` `web/src/vms/detail/OverviewTab.tsx` `web/src/vms/detail/HardwareTab.tsx` | `web/src/dashboard/Home.test.tsx` `web/src/physical/disks.test.ts` `web/src/vms/VmListPage.test.tsx` `web/src/vms/detail/VmDetail.test.tsx` | 시험 |
| 사용을 읽지 못한 VM에는 0 대신 상태와 까닭을 보인다 | `web/src/dashboard/VmUsageWidget.tsx::VmRow` `web/src/dashboard/VmUsageWidget.tsx::UsageReason` `web/src/dashboard/VmUsageWidget.tsx::StoppedOs` | `web/src/dashboard/Home.test.tsx` | 시험 |
| 접속한 노드가 사용 목록을 모르면 지난 1시간의 상위 VM으로 대신한다 | `web/src/dashboard/VmUsageWidget.tsx::useLegacyRows` `web/src/dashboard/usage.ts::useVmUsageSupport` | `web/src/dashboard/Home.test.tsx` | 시험 |
| 요약 줄은 VM의 수와 가장 많이 쓰는 VM을 말한다 | `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget` | `web/src/dashboard/Home.test.tsx` | 시험 |
| 드나드는 VM이 표를 흔들지 않는다 | `web/src/dashboard/VmUsageWidget.tsx::withUnplaced` `web/src/dashboard/VmUsageWidget.tsx::useNameCol` `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget` `web/src/lib/useDebounced.ts::useDebounced` | `web/src/dashboard/vmUsageGroups.test.ts` | 시험 |
| 표가 들지 않는 폭에서는 카드로 보인다 | `web/src/dashboard/useNarrow.ts::useNarrow` `web/src/dashboard/VmUsageWidget.tsx::VmCard` `web/src/dashboard/VmUsageWidget.tsx::NodeHead` | — | 코드 |
| 큰 차트의 지금 값에는 시간 제한이 있다 | `web/src/dashboard/ResourcesWidget.tsx::BigChart` `web/src/charts/MetricChart.tsx::MetricChart` `web/src/charts/MetricChart.tsx::nowValue` | `web/src/charts/MetricChart.test.ts` | 시험 |
| 지금 값은 항목마다 마지막으로 아는 값을 쓴다 | `web/src/dashboard/VmUsageWidget.tsx::nowOf` `web/src/dashboard/VmUsageWidget.tsx::hostNow` `web/src/dashboard/VmUsageWidget.tsx::useHostTrend` `web/src/dashboard/usage.ts::vmTrend` `web/src/dashboard/usage.ts::lastValue` | — | 코드 |

## 확인 메모

- `Q-2053`은 마지막 메모리 표본의 시각보다 60초 뒤로 시계를 맞춰 재현했다. 큰 차트의 현재 값은 모두 —이지만 노드별 표의 합계는 8 GiB와 16 GiB였다. [재현 기록](../../reviews/1100a375/reproduction.md)

[차이 대장](../../README.md#6-차이-대장) · `D-1343`~`D-1351`·`D-1414` · `Q-1875`~`Q-1896` · `Q-1960`·`Q-1961`

- **계보**: 계획 80(80-5가 VM별 사용량과 실시간 홈), 85(빈 줄로 자리를 지키는 것과 큰 차트의 높이), 86(86-4 권유, 86-5 한도 줄), 147(덧붙임의 호스트 예약)과 오버커밋 설계 `docs/superpowers/specs/2026-12-03-overcommit-design.md`
  §3.3·§8에서 이 동작에 닿는 줄만 읽었다. 할당의 뜻(꺼진 VM까지)과 5초 선, 노드별 보기는 계획 문서가 아니라 커밋 `1290c858`·`27df5706`·`f9a035ca`·`c9eb32e7`·`0b6fbd0b`에서 정해졌다.
- **확대 차트 근거** — `ff962ce4`에서 산출 방법을 추가했다. 1시간은 온라인 노드 중 위트니스를 뺀 각 노드에 대해 마지막 1분을 클러스터와 같은 5초 눈금으로 맞추고, 해당 노드 값만 남겨 15초로 묶은 뒤 마지막 칸을 읽는다. 긴 기간에는 `GET /metrics/cluster`의 노드별 평균을 쓴다. `web/src/components/tables.test.ts`에 추가된 항목은 공용 표를 직접 쓰는 위치만 확인한다.
- **실기 미확인**: 계획 86은 완료 기준의 실험실 확인(설계 §8의 차례)이 남았다고 적었다. 그 차례에 "권유 보임"과 "대시보드 분모 바뀜"이 있어 두 요구사항에만 표시했다(대장 `U-1`). "초과" 꼬리표는 그 차례에 없어
  붙이지 않았다. 뒤의 `docs/superpowers/plans/2026-12-04-remaining-work.md`는 실험실에서 CPU ×4를 켜 두었다고만 적었고 화면을 확인했다는 글은 아니다.
- **문서와 코드의 차이**:
  - `docs/guide/web-ui.md` ‘홈과 첫 걸음’은 노드별 값과 그 합을 보인다고 요약한다. `crates/orbivisor-api/src/metrics_history.rs::merge_digest`는 시작 시각과 간격, 기록 층이 맞는 노드의 값을 합친 뒤 노드별 행은 20개까지만 돌려준다. `web/src/dashboard/ChartBasis.tsx::Parts`는 받은 행보다 `node_count`가 크면 합계를 생략한다.
  - `D-1414` — `LIVE_BRIDGE_SLOTS`의 주석을 양쪽 표본의 간격 12칸, 사이의 빈 눈금 최대 11개로 고쳤다. 보간 동작은 그대로다.
  - `docs/guide/web-ui.md` 홈과 첫 걸음 "VM별 사용량" — 노드마다 상위 3대다 — 노드 하나를 고르면 최대 8대다. `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget`
  - 같은 절 "VM별 사용량" — 둘째 줄에는 노드와 IP가 있다 — 노드별 보기에서 노드 이름은 머리에만 있다. `web/src/dashboard/VmUsageWidget.tsx::SubLine`
  - 같은 절 "VM별 사용량" — 지금 가장 큰 VM을 요약한다 — 기존 순위를 유지하는 동안에는 현재 값이 역전돼도 첫 번째 `ok` VM을 쓴다. `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget`
  - `docs/guide/web-ui.md` 한계의 디스크 설명 — 노드 줄도 운영체제 등 그 외 사용을 구분한다 — VM 사용과 할당, 디스크 사용과 전체를 적고 그 외는 따로 적지 않는다. `web/src/dashboard/VmUsageWidget.tsx::HostDisk`
  - `docs/guide/web-ui.md` 홈과 첫 걸음 "VM별 사용량" — 노드 머리 줄은 도는 VM의 사용을 더한 값(CPU는 "9.2 vCPU / 25 vCPU")이다 — 노드 지표로 잰 노드의 사용과 노드의 용량·할당을 보이고, VM이 없는 노드도 둔다. `web/src/dashboard/VmUsageWidget.tsx::NodeRow`
  - 같은 절 "자원 줄" — 스토리지는 전체 용량(풀 크기)·할당·사용·할당 대비 사용이다 — 디스크마다 한 번 세고, 서버가 VM 디스크 사용을 주면 뒤의 둘 대신 VM 디스크 사용량과 그 외를 보인다(같은 안내서의 한계 절은 코드와 같다).
    `web/src/dashboard/ResourcesWidget.tsx::ResourcesWidget`
  - 같은 절 "할당 = 있는 모든 VM" — 홈의 어디서나 할당은 이 뜻이고 실행 중을 따로 보인다 — 오버커밋 한도가 있으면 자원 카드의 할당은 켜기로 된 VM ÷ 할당 가능이고 실행 중이 없다(`docs/guide/capacity.md`는 노드 카드와 노드 표만 적었다). `web/src/dashboard/ResourcesWidget.tsx::ResourcesWidget`
  - 같은 절 "VM별 사용량" — 요약은 모든 VM의 실행·정지·실패 수다 — 사용자가 볼 수 있는 VM의 수다. `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget`
  - `docs/guide/capacity.md` 오버커밋의 "새 클러스터와 업그레이드한 클러스터" — 홈 용량 카드가 추천값을 넣고 미리 보기를 권한다 — 자원 줄 아래의 한 줄이고 설정으로 가는 링크만 있다. `web/src/dashboard/OvercommitNudge.tsx::OvercommitNudge`
- **시험이 없는 시나리오**(저장소의 시험에서 개별 조건을 직접 확인하지 않는 경우):
  - "꺼진 VM의 보조 자리"에서 주와 보조의 정의량을 합쳐 카드에 반영하는 과정. 웹 시험은 `/capacity` 응답의 합을 정해 두고 화면을 확인한다.
  - 큰 차트의 높이 상·하한, 계열·행이 없을 때의 구분, 위트니스·오프라인 제외와 한국어 설명은 코드로 대조했다. 서버 시험은 30대 중 20대만 반환하는 조건을, 화면 시험은 40대 중 1대만 받은 모의 응답에서 합계 행을 생략하는 동작을 확인한다. 이 조합을 실제 브라우저에서 확인하지 않았다.
  - 사라진 노드 ID가 남은 할당, 720개 창의 첫 묶음, 큰 차트의 자원별 계열, 8.5rem 경계와 게스트 OS 표시 조합은 코드로 확인했다.
  - 저장소 시험은 4칸·20칸 누락의 메모리 전체를 본다. 앞뒤 간격 12칸·13칸의 경계와 돌아오기 전의 합, CPU·디스크·네트워크 값 유지, 시각 차이 16초가 3칸인 경우는 별도 Vitest에서 확인했다. 저장소의 회귀 시험에는 포함되지 않는다.
  - 한 방향만 있는 기록, 기간 재선택과 로그인 시 덮어쓰기, 설정에서 권유 닫기, 노드 필터와 요약의 범위, 장기 기록 실패, 볼륨 측정 시각 누락, 옛 순위와 현재 목록의 차이는 코드로 확인했다.
  - 자원 줄은 네 자원을 …: "섞인 판이라 용량이 없다", "휴대폰", "메모리 차트의 세로축", "카드 조각을 받는 동안"(높이 상수와 카드의 클래스만 본다). 자원 카드의 큰 사용률은 …: "전체가 0이다"(셈만 본다). 전체가 있는 사용 막대는 …: 시험은 공용 셈의
    문턱만 보고 "자원 카드의 글"은 보지 않는다.
  - 모든 VM을 볼 수 없으면 …: "노드별 사용량의 노드 줄"은 셀 수 없다는 셈까지만 본다. "제외한 VM의 한 줄". 할당의 넘침은 …: "실행 중인 공유 vCPU".
  - 한도가 있으면 …: "노드마다 배율이 다르다", "호스트 예약이 있다"(노드의 덧붙임 글만 본다), "할당의 풀이"(단추가 있는 것만 본다), "모두 켜면 넘음"의 풀이. 한도를 넘은 노드가 …: 풀이 글, "한 대짜리 클러스터".
  - 네트워크의 지금 값은 …: 노드 여럿의 합, "아직 점이 없다". 1시간 선은 …: "보이지 않는 탭"은 노드 지표 질의의 설정값만 본다. 넣지 못한 노드를 …: 오프라인 노드, "답하지만 뒤처진 노드"(뒤처진 노드를 가리는 셈은 본다), "VM별 사용량".
  - 나아가지 않는 1시간 선은 …: 시험은 판정 셈과 글을 따로 보고 카드에서 이어지는 것은 보지 않는다. 다시 시도하는 수와 "한 번도 받지 못했다". 기간은 차트마다 …: VM 줄의 지금 값.
  - 전체 보기는 …: "볼 것이 없거나 읽지 못했다", 디스크 I/O 정렬, "정렬은 기억하지 않는다". 노드별 보기는 …: "3대보다 많은 노드"(머리의 글만 본다), "실패" 글, "노드 목록에 없는 노드의 VM"의 빈 칸(묶는 셈은 본다). 노드별 보기에서 노드 하나를 …: 8대에서 자르는
    것(글만 본다), "노드가 많다", 없어진 노드.
  - VM 줄은 …: 모니터 탭 링크, "정한 전체가 없는 값". 디스크 칸은 …: "표에서 실제 사용이 할당과 같거나 더 크다", "볼륨 하나"의 막대와 측정 시각의 풍선, "사용을 모르는 볼륨이 섞였다"의 화면(모른다는 셈은 본다). 사용을 읽지 못한 VM에는 …: "노드가 답하지 않는다", "실패한 VM".
  - 접속한 노드가 …: 정렬·기간 고르기와 전에 고른 노드별 보기, "노드를 읽을 수 없는 사용자". 요약 줄은 …: "사용을 읽은 VM이 없다". 드나드는 VM이 …: 5초라는 시간과 "상위 목록에서 VM이 빠졌다".
- **다루지 않는 것**:
  - 기간과 보기의 사용자별 사본을 로그인 때 서버와 맞추고 재시도하는 조건은 `user-preferences`가 다룬다(계획 161).
  - 용량의 합과 디스크 셈, 409와 403, `limits`의 만든 VM 몫이 `cpu.vcpus_defined`와 다르게 세는 것(노드에 놓인 VM의 공유 vCPU만) — `capacity`. 할당 가능·켜기로 된 VM의 셈과 `overcommit_suggested` — `overcommit`, 호스트 예약의 셈 — `host-reserve`
  - 노드와 VM의 점, `usage`의 까닭, 순위의 셈, `since`로 새 점만 묻는 것과 1분마다의 순위, `vm-metrics-list`를 모르는 노드에 묻지 않는 것 — `metrics`. 하루 이상의 기간이 읽는 기록과 60초 간격 — `metrics-history`
  - 위젯의 배치와 권한에 따라 빼는 것, 클러스터 부하 차트·용량 여유 카드 — `home-dashboard`, 노드 카드·노드 자세히와 그 할당 글, 작은 차트의 그리기 — `home-nodes`, 상태 띠의 VM·저장소 타일 — `home-attention`
  - 권유가 여는 설정 카드 — `settings-ui`, "모두 보기"가 여는 목록의 사용 열 — `metrics`, 볼륨의 실제 사용을 재는 것 — `volumes`, 주소와 게스트 OS를 알아내는 것 — `guest-agent`
- **남은 의문**(별도 표시가 없으면 코드로만 확인, 재현하지 않음):
  - 결함 의심 — 1시간 차트의 끝 묶음 중간에 노드가 합류하면 노드별 표의 ‘클러스터’ 합계와 선의 차이가 반올림 범위를 넘는다. `web/src/dashboard/usage.ts::clusterLive`와 `smoothLive`는 각 눈금에서 먼저 노드들을 합친 뒤 평균하지만, `livePart`와 `web/src/dashboard/ChartBasis.tsx::Parts`는 노드마다 값이 있는 눈금만 평균한 뒤 합친다. 격리한 임시 Vitest에서 8코어 노드가 0·5·10초에 각각 1,000 MiB와 10%를, 24코어 노드가 10초에만 1,000 MiB와 30%를 보고했을 때 선은 1,333.33 MiB·15%, 표의 계산식은 2,000 MiB·25%였다. 계산 함수와 표의 합산식을 확인했고 화면은 실측하지 않았다.
  - 결함 의심 — 큰 차트 머리의 ‘지금’과 표의 ‘노드별 현재 값’이 서로 다른 시점을 쓸 수 있다. `web/src/charts/MetricChart.tsx::nowValue`는 끝 두 칸과 세 칸 간격의 시간 상한을 보지만 `web/src/dashboard/ResourcesWidget.tsx::BigChart`는 시각을 확인하지 않고 마지막 칸만 읽는다. 1시간 차트의 마지막 칸이 45초보다 오래되면 머리에서 사라진 값이 표에 남을 수 있다.
  - 결함 의심: 카드와 큰 차트의 시각이 어긋난다. 지금 동작 — 카드에는 묶음의 마지막 시각을 쓰고 큰 차트에는 시작 시각을 쓴다. 의심하는 까닭 — 같은 사용 값의 시각이 최대 10초 차이 난다. 이번 증분의 임시 Vitest에서도 0·5·10·15·20초의 점을 모았을 때 카드의 10·20초가 큰 차트에서 0·15초로 계산됐다. 브라우저 표시는 미확인이다. 앵커 — `web/src/dashboard/usage.ts::smoothLive`, `web/src/dashboard/usage.ts::liveSeries`.
  - `Q-1960` — 스토리지 카드에서 VM 디스크의 실제 사용이 할당을 넘으면 한국어 도움말의 "할당의" 뒤에 "할당 초과"가 붙는다. 이번 [별도 시험](../../reviews/93aabc94/reproduction.md)에서 실제 3 GiB·할당 2 GiB로 [이전 테스트 환경](../../reviews/834cb920/README.md)의 중복이 “할당의 할당 초과”로 남는 것을 확인했다. 사용량 계측의 정확성은 이 문구로 판단할 수 없다. 앵커 — `web/src/dashboard/ResourcesWidget.tsx::ResourcesWidget`, `web/src/dashboard/ResourcesWidget.tsx::fillText`, `web/src/i18n/ko.json`의 `disk.vmUsedHint`와 `home.usedOverAlloc`.
  - `Q-1961` 결함 의심 — 별도 jsdom 시험에서 할당 2 GiB·사용 3 GiB를 각각 주면 홈 VM 표는 비율을 숨기고 휴대폰 VM 카드, 노드별 보기의 VM 디스크 합계와 VM 하드웨어 탭의 개별 볼륨에는 150 %가 남는다. 앞선 `0f8586d5` 시험은 2 GiB 사용 시 표의 100 %도 확인했다. 표시 비교로 사용량 측정의 정확성은 판단할 수 없다. 앵커 — `web/src/dashboard/VmUsageWidget.tsx::UsageCell`, `web/src/dashboard/VmUsageWidget.tsx::VmCard`, `web/src/dashboard/VmUsageWidget.tsx::HostDisk`, `web/src/vms/detail/HardwareTab.tsx::ActualUse`, `web/src/components/UsageMeter.tsx::percentText`.
  - 결함 의심: 선택한 노드만 남으면 선택을 풀 수 없다. 지금 동작 — 선택이 유효하지만 노드가 하나라 고르기가 사라진다. 의심하는 까닭 — 이때 미배치 VM도 계속 가려진다. 앵커 — `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget`.
  - 결함 의심: 응답에 표본이 하나도 없으면 계속 읽는 중처럼 보인다. 지금 동작 — 지표 요청에 성공해도 점이 없으면 빈 자리를 유지한다. 의심하는 까닭 — 로딩과 빈 결과를 구별할 수 없다. 앵커 — `web/src/dashboard/ResourcesWidget.tsx::ResourceCard`, `web/src/dashboard/ResourcesWidget.tsx::BigChart`.
  - 결함 의심: 한도가 있을 때 노드별 보기의 노드 줄은 할당의 분자와 분모가 다른 셈이다. 지금 동작 — 분모는 할당 가능인데 분자는 꺼진 것과 전용 CPU까지의 모든 VM이라, 같은 노드가 노드 카드에서는 "3 / 32 vCPU", 노드 줄에서는 "40 / 32 vCPU ×1.3"이 될 수
    있다. 의심하는 까닭 — 설계 §3.3은 한도가 있으면 할당을 켜기로 된 VM의 몫으로 정했고, 코드 주석은 노드 카드와 같은 수라고 한다. 앵커 — `web/src/dashboard/VmUsageWidget.tsx::hostsOf`, `web/src/dashboard/VmUsageWidget.tsx::HostAlloc`.
  - 결함 의심: 한도가 있어도 VM별 사용량의 할당 풀이(ⓘ)는 있는 모든 VM이라고만 한다. 지금 동작 — 분모가 할당 가능으로 바뀐 노드 줄을 말하지 않는다. 노드별 현황의 ⓘ도 같다(`home-nodes`). 의심하는 까닭 — 같은 풀이를 쓰는 자원 카드는 한도가 있는지를 넘겨 다른
    글을 보인다. 앵커 — `web/src/dashboard/ResourcesWidget.tsx::AllocHelp`, `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget`.
  - 결함 의심: 읽기가 실패하고 있어도 갱신한다고 말하는 곳이 있다. 지금 동작 — VM별 사용량은 한 번 받은 뒤 `GET /metrics/vms`가 계속 실패해도 옛 값과 "5초마다 갱신"을 두고, 자원 카드는 하루 이상의 기간에서 기록 읽기가 실패해도 "1분마다 갱신"이다. 노드별 현황의
    하루 이상도 같다(`home-nodes`). 의심하는 까닭 — `RefreshNote`의 주석은 읽기가 실패하면 갱신한다고 말하지 않는다고 하고, 자원 카드의 1시간은 그렇게 한다. 앵커 — `web/src/dashboard/ChartRange.tsx::RefreshNote`, `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget`,
    `web/src/dashboard/ResourcesWidget.tsx::ResourceCard`.
  - 결함 의심: 자원 줄에서 빠진 노드의 글과 값이 어긋난다. 지금 동작 — 새 점이 뒤처진 노드를 "넣지 못한 노드"로 적으면서 네트워크의 지금 값에는 그 노드의 옛 점을 더하고, 하루 이상의 기간에서는 `GET /metrics/cluster`가 알린 `unreachable`·`unsupported`·`skewed`를
    적지 않는다. 의심하는 까닭 — 주석은 그 줄을 실시간 값에 들지 못한 노드라고 하고, 같은 답을 그리는 클러스터 부하 차트 카드는 셋을 모두 적는다. 앵커 — `web/src/dashboard/ResourcesWidget.tsx::ResourcesWidget`, `web/src/dashboard/ResourcesWidget.tsx::ResourceCard`.
  - 결함 의심: 노드별 보기의 머리 줄이 지금 답하지 않는 노드의 마지막 점을 지금 값으로 보인다. 지금 동작 — 쌓아 둔 점의 끝 값을 쓰고 답했는지를 보지 않으며, VM 사용 응답에서 누락을 알릴 수는 있다. 새 표본이 계속 없으면 기록을 자르는 기준 시각도 멈춘다. 노드 카드도 같다(`home-nodes`). 의심하는
    까닭 — `fetchNodeLive`의 주석은 화면이 따로 닿지 않음을 보인다고 한다. 앵커 — `web/src/dashboard/VmUsageWidget.tsx::useHostTrend`, `web/src/dashboard/usage.ts::fetchNodeLive`.
  - 결함 의심: 용량을 다시 읽지 못하면 자원 카드와 노드 줄이 옛 값을 알림 없이 둔다. 첫 요청 실패 때 일부 용량과 할당은 노드·VM 목록으로 대신하고 나머지는 "—"로 보인다. 노드 카드도 옛 값을 그대로 둔다(`home-nodes`). 의심하는 까닭 — 물리 관계를 다시 읽지 못한 화면은 마지막 답이라고 적고, 상태 띠의 타일은 첫 실패의
    까닭을 적는다(`home-attention`). 앵커 — `web/src/dashboard/ResourcesWidget.tsx::ResourcesWidget`, `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget`.
  - 결함 의심: 접속한 노드가 사용 목록을 모를 때 `GET /metrics/cluster`나 VM 목록 읽기가 실패하면 VM별 사용량이 "불러오는 중"에 머문다. 지금 동작 — 오류 글은 부르지 않은 사용 목록 질의의 오류만 본다. 의심하는 까닭 — 보통 때의 첫 실패는 오류 글을 보인다.
    앵커 — `web/src/dashboard/VmUsageWidget.tsx::useLegacyRows`, `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget`.
  - 결함 의심: VM이 100대를 넘으면 노드별 보기의 "n개 더"가 모자라거나 나오지 않는다. 지금 동작 — 받은 100대만 센 수라, 순위 밖의 VM만 있는 노드는 머리 줄에 "실행 40"이라 적고도 VM 줄과 "n개 더"가 없다. 의심하는 까닭 — 100대까지 묻는 것은 안내서에
    있지만 잘렸다는 말은 없고, 묶는 함수의 주석은 목록이 잘릴 수 있어 머리 줄의 수를 VM 목록으로 센다고 한다. 앵커 — `web/src/dashboard/VmUsageWidget.tsx::NODE_LIMIT`, `web/src/dashboard/VmUsageWidget.tsx::groupByNode`.
  - 결함 의심: VM별 사용량이 템플릿을 VM으로 보인다. 지금 동작 — 서버의 사용 목록도 묶는 쪽도 템플릿을 빼지 않아 "정지" 줄과 "n개 더"에 들고 표시가 없다. 템플릿만 있는 노드는 머리가 "VM 없음"인데 아래에 줄이 있고, 도는 VM이 8대보다 적으면 전체 보기에도 나오며,
    요약 줄의 "정지"에도 든다. 의심하는 까닭 — 같은 위젯의 머리 줄 수와 할당은 템플릿을 뺀다. 앵커 — `web/src/dashboard/VmUsageWidget.tsx::groupByNode`, `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget`, `crates/orbivisor-api/src/metrics.rs::list_vm_metrics`.
  - 결함 의심: "노드 없음" 묶음의 "n개 더"가 VM 전체 목록을 연다. 지금 동작 — 링크가 `/vms?node=`이고 목록은 빈 거름 값을 거르지 않은 것으로 본다. 글도 노드 이름이 빈 "의 VM 3개 더"다. 의심하는 까닭 — 글은 그 묶음의 나머지를 보여 준다고 한다.
    앵커 — `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget`, `web/src/components/data-table/DataTable.tsx::DataTable`.
  - 결함 의심: 루트 `cluster.read`가 없는 사용자의 노드별 보기가 거절될 읽기를 되풀이한다. 지금 동작 — `GET /capacity`를 15초, 1시간을 선택했을 때 `GET /metrics/nodes`를 5초 간격으로 묻고 서버는 403이다. 의심하는 까닭 — 홈의 다른 곳은 그 권한이 있을 때만 용량을 묻는다.
    실패한 뒤에도 간격마다 다시 묻는 것은 질의 라이브러리의 동작에 기댄 판정이다. 앵커 — `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget`.
  - 결함 의심: 노드별 보기가 이름을 모르는 노드의 자리에 노드 id의 끝 8글자를 적고 그 글자로 노드 화면 링크를 만든다. 노드를 읽을 수 없는 사용자에게는 모든 묶음이 그렇다. 의심하는 까닭 — 그 글자는 노드의 이름도 id도 아니라 링크가 노드를 찾지 못한다.
    앵커 — `web/src/dashboard/VmUsageWidget.tsx::NodeName`, `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget`.
  - 결함 의심: VM별 사용량이 모르는 값을 0으로 적는 곳이 셋 있다. 지금 동작 — `usage`가 `ok`인데 마지막 값을 모르면 메모리 칸은 "— / 8 GiB · 0 %", 좁은 표 칸의 네트워크는 "0 B/s"이고, 받기와 보내기 가운데 하나만 모르면 차트 이름과 요약 줄이 그쪽을 "0 B/s"로
    적는다. 의심하는 까닭 — 같은 칸의 다른 값과 막대는 모르는 값을 "—"와 빈 자리로 둔다. 앵커 — `web/src/dashboard/VmUsageWidget.tsx::UsageCell`, `web/src/dashboard/VmUsageWidget.tsx::itemText`.
  - 결함 의심: 가득 차지 않은 사용률이 100 %로 나오는 곳이 있다. 지금 동작 — 사용률 99.6 %인 자원 카드가 눈에는 ">99 %", 화면 읽기에는 "사용 100 %"이고, VM 줄과 노드 줄의 디스크 백분율도 "100 %"다. 의심하는 까닭 — 카드의 셈은 가득 차지 않았으면
    100 %라 하지 않는다고 적고 지킨다. 앵커 — `web/src/components/UsageMeter.tsx::percentText`, `web/src/dashboard/ResourcesWidget.tsx::ResourceCard`.
  - 결함 의심: VM 줄과 노드 머리 줄의 막대는 80 %·95 %를 색으로만 알린다. 지금 동작 — "주의"·"위험" 글이 없고 막대는 화면 읽기에서 숨는다. 의심하는 까닭 — 공용 막대의 머리 주석은 색에 늘 글이 같이 있다고 하고 자원 카드는 글을 붙인다.
    앵커 — `web/src/dashboard/VmUsageWidget.tsx::UsageCell`, `web/src/dashboard/VmUsageWidget.tsx::NodeRow`, `web/src/dashboard/VmUsageWidget.tsx::HostDisk`.
  - 의문: 요약 줄과 노드 머리 줄의 "실행"은 정지·실패가 아닌 모두라 켜는 중·끄는 중인 VM도 세지만, 상태 띠는 실행과 옮기는 중만 센다. 앵커 — `web/src/dashboard/VmUsageWidget.tsx::VmUsageWidget`, `web/src/dashboard/VmUsageWidget.tsx::groupByNode`.
  - 의문: 하루 이상의 기간에서 노드 머리 줄의 지금 값은 기록에서 값을 아는 마지막 칸의 평균인데 같은 표의 VM 줄은 5초 점이다. 앵커 — `web/src/dashboard/VmUsageWidget.tsx::useHostTrend`, `web/src/dashboard/VmUsageWidget.tsx::nowOf`.
  - 의문: 접속한 노드가 사용 목록을 모를 때 지난 1시간의 상위 VM이 비었거나 모두 볼 수 없는 것이면, 볼 수 있는 VM이 있어도 "볼 수 있는 VM이 없습니다."이고 그 답에 빠진 노드도 적지 않는다. 앵커 — `web/src/dashboard/VmUsageWidget.tsx::useLegacyRows`.
  - 의문: VM이 속한 노드를 정하는 차례가 다르다. 묶음은 상태의 노드를 먼저, "n개 더"가 여는 목록은 스펙의 노드를 먼저 보아 둘이 다른 VM은 연 목록에 없을 수 있다. 그런 VM이 얼마나 오래 남는지는 따라가지 않았다.
    앵커 — `web/src/dashboard/VmUsageWidget.tsx::groupByNode`, `web/src/vms/VmListPage.tsx::VmListPage`.
  - 대장에 이미 있는 것: 순위 밖 VM의 노드가 답하지 못한 것이 "넣지 못한 노드"에 나오지 않는 것은 `Q-1430`(`metrics`), 노드를 볼 수 없는 사용자에게도 그 줄이 노드 이름을 보이는 것은 `Q-1428`(`metrics`), 노드 머리 줄의 VM 수가 볼 수 있는 VM만 센 것이라고 적지 않는 것은
    `Q-582`(`nodes`)다. 볼 수 없는 VM만 있는 노드는 "VM 없음"이면서 옆의 할당은 서버가 센 0이 아닌 값이다.
- **증분 근거** — 게스트 3/4 GiB 예시와 정렬 기준은 코드로 대조했다. 노드 지표와 게스트 사용량을 구분하는 표시는 홈 시험에서 확인한다.

- **코드 대조** — 메모리 줄은 `web/src/dashboard/VmUsageWidget.tsx`의 요소와 공백을 확인했다. 실제 화면 너비별 픽셀 겹침은 측정하지 않았다.

- **추가 대조** — 클러스터 스토리지 카드의 `VM 디스크 사용량`은 풀에서 차지한 공간이다. 공유 LVM의 게스트 내부 사용량과 다르다.
