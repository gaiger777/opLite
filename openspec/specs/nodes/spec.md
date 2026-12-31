# nodes

> 기준 main `439f0bb0` (2026-12-31) · 도메인 cluster · 계보 계획 6, 9, 44, 50, 85 · 안내서 `docs/guide/web-ui.md#상세-화면과-파괴-동작`

## Purpose

종류 `node`는 클러스터의 노드 하나를 나타내고, 노드가 스스로 알린 용량·판·상태와 관리자가 정한 설정·레이블을 담는다. 운영자와 자동화는 API·CLI
(`orbivisorctl node`)·Terraform·웹으로 노드를 보고, 관리자는 레이블과 노드 설정을 바꾼다. 배치 규칙은 이 레이블로 노드를 고른다.

## Requirements

### Requirement: 볼 수 있는 노드만 보인다

API는 노드 한 대를 단위로 걸러 `GET /nodes`에 부른 사용자가 `system.read`로 볼 수 있는 노드만 담고, `GET /nodes/{key}`가 가리킨 노드가 없거나 볼 수 없으면 404로 답해야 한다(SHALL).

#### Scenario: 호스트 폴더만 받은 사용자

- **GIVEN** 사용자가 `n2`가 든 호스트 폴더의 `node.maintain`만 받았다
- **WHEN** `GET /nodes`, `GET /nodes/n2`, `GET /nodes/node1`을 부른다
- **THEN** 목록에는 `n2`만 있고, `n2`는 200, `node1`은 404다

#### Scenario: 이름과 id

- **WHEN** `{key}`에 노드 이름이나 노드 id(UUID)를 적는다
- **THEN** 같은 노드를 답한다

### Requirement: 목록은 판 번호를 담고 레이블로 거른다

API는 `GET /nodes`에 목록이 반영한 `revision`과 `items`를 답하고, `label` 질의가 있으면 모든 조건에 맞는 노드만 담아야 한다(SHALL).

#### Scenario: 레이블 조건

- **WHEN** `GET /nodes?label=zone=rack-a&label=ssd`를 부른다
- **THEN** 레이블 `zone`이 `rack-a`이고 `ssd` 키가 있는 노드만 있다

#### Scenario: 빈 키

- **WHEN** `GET /nodes?label==x`를 부른다
- **THEN** 400 `invalid_request`다

### Requirement: 노드 쓰기는 루트 관리자만 한다

API는 `PUT /nodes/{key}`에 루트의 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: 유지보수만 맡은 사람

- **GIVEN** 사용자가 `n2`가 든 호스트 폴더의 `node.maintain`만 받았다
- **WHEN** 읽은 스펙을 그대로 담아 `PUT /nodes/n2`를 부른다
- **THEN** 403이다

### Requirement: 읽은 판이 바뀌었으면 쓰지 않는다

API는 `PUT /nodes/{key}`에 `If-Match`가 있으면 그 값이 노드의 지금 `revision`과 같을 때만 써야 한다(SHALL).

#### Scenario: 그 사이 바뀌었다

- **GIVEN** 판 5를 읽은 뒤 노드가 상태를 새로 알려 판이 6이 되었다
- **WHEN** `If-Match: 5`로 쓴다
- **THEN** 412 `revision_mismatch`이고 노드는 그대로다

#### Scenario: 확인하지 않는 쓰기

- **WHEN** `If-Match` 없이 쓴다
- **THEN** 판을 보지 않고 쓴다
- **AND** `If-Match`가 숫자가 아니면 400이다

### Requirement: 레이블은 통째로 바뀐다

API는 `PUT /nodes/{key}`의 `labels`를 바꾼 뒤의 레이블 전체로 받고, 없거나 `null`이면 레이블을 모두 지워야 한다(SHALL).

#### Scenario: 레이블을 준다

- **WHEN** `labels`에 `{"zone": "rack-a"}`를 담아 쓴다
- **THEN** 200이고 그 노드의 `GET /cluster/api-endpoints` 줄은 `zone`이 `rack-a`다

#### Scenario: 레이블을 뺀다

- **GIVEN** 노드에 레이블 `zone=rack-a`가 있다
- **WHEN** `spec`만 담아 쓴다
- **THEN** 레이블이 없다

### Requirement: 모르는 칸은 받지 않는다

API는 `PUT /nodes/{key}`의 본문·스펙·질의에 모르는 칸이 있으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 이름을 바꾸려 한다

- **WHEN** 본문에 `name`을 담아 쓴다
- **THEN** 400이고 노드 이름은 그대로다

### Requirement: `folder`·`sdn`·`gpu`·`host_resources`는 빠뜨려도 남는다

API는 `PUT /nodes/{key}`의 `spec`에 `folder`·`sdn`·`gpu`·`host_resources`가 없으면 저장된 값을 그대로 두고, 뒤의 셋이 빈 객체면 그 설정을 지우며, 저장된 것과 다른 `folder`를 담으면 400으로 거절해야 한다(SHALL).

#### Scenario: 폴더

- **GIVEN** `n2`가 폴더 `rack-a`에 있다
- **WHEN** `folder`를 빼고 쓰고, 이어서 폴더 `rack-b`의 id를 담아 쓴다
- **THEN** 앞은 200이고 폴더는 `rack-a` 그대로이며, 뒤는 400이고 메시지가 `POST /folders/{id}/members`를 알린다

#### Scenario: 빈 객체로 지운다

- **GIVEN** 노드에 `sdn`과 `gpu` 설정이 있고 그 설정을 쓰는 도는 VM이 없다
- **WHEN** 두 칸을 빼고 쓰고, 이어서 `"sdn": {}`와 `"gpu": {}`를 담아 쓴다
- **THEN** 앞은 두 설정이 그대로이고, 뒤는 200이며 답의 `spec`에 두 칸이 없다

#### Scenario: 나머지 칸

- **WHEN** `maintenance`와 `roles`를 빼고 쓴다
- **THEN** `maintenance`는 `false`, 역할은 기본 역할이 된다

### Requirement: 위트니스 여부는 바뀌지 않는다

API는 `PUT /nodes/{key}`의 `witness`를 무시하고 합류할 때 정해진 값을 지켜야 한다(SHALL).

#### Scenario: 값을 다르게 보낸다

- **WHEN** 위트니스에 `"witness": false`를, 일반 노드에 `"witness": true`를 보낸다
- **THEN** 둘 다 200이고 답의 `witness`는 앞이 `true`, 뒤가 `false`다

### Requirement: 노드는 시작할 때 자기 기록을 맞춘다

노드는 시작하면 자기 id의 Node가 없으면 설정의 이름으로 만들고, 있으면 `address`를 설정의 API 주소로 고친 뒤 온라인 여부·용량·하이퍼바이저·아키텍처·판·기능을 `status`에 써야 한다(SHALL).

#### Scenario: 다시 시작한 노드

- **WHEN** 노드가 다시 시작해 등록한다
- **THEN** `status.online`은 `true`이고 `cpus`, `memory_mib`, `hypervisor`(`qemu-kvm`·`qemu-tcg`·`qemu-hvf`), `arch`, `version`, `features`가 지금 값이다
- **AND** API로 바꾼 `address`는 설정의 주소로 돌아온다

#### Scenario: 노드 id

- **WHEN** 노드를 처음 켜고 다시 켠다
- **THEN** 처음에 데이터 디렉터리의 `node-id`에 적은 UUID가 두 번 모두 Node의 id다
- **AND** 그 파일의 값이 UUID가 아니면 오류로 켜지지 않는다

#### Scenario: 처음 합류하는데 기록의 이름이 다르다

- **GIVEN** 처음 합류하는 노드의 id로 리더가 만든 기록의 이름이 설정과 다르고, 이 노드의 저장소는 아직 그 기록을 받지 못했다
- **WHEN** 등록한다
- **THEN** 그 기록을 따라잡은 뒤 이름이 다르다는 오류로 합류가 실패한다

#### Scenario: 다시 켠 뒤 등록이 실패한다

- **WHEN** 이미 멤버인 노드(위트니스 포함)가 다시 켜진 뒤 등록이 실패한다
- **THEN** 될 때까지 2초마다 다시 등록한다

### Requirement: 설정의 zone은 레이블이 된다

노드는 등록할 때 `[node] zone`이 있으면 앞뒤 공백을 잘라 레이블 `zone`에 쓰고, 다른 레이블은 그대로 두어야 한다(SHALL).

#### Scenario: zone을 바꾼다

- **GIVEN** 레이블이 `zone=rack-a`, `owner=ops`다
- **WHEN** `zone = " rack-b "`로 다시 등록한다
- **THEN** 레이블은 `zone=rack-b`, `owner=ops`다
- **AND** `zone`을 설정에서 빼고 다시 등록해도 레이블은 그대로다

#### Scenario: API로 바꾼 zone

- **GIVEN** 설정이 `zone = "rack-a"`인 노드의 레이블을 API로 `zone=rack-b`로 바꿨다
- **WHEN** 노드가 다시 등록한다
- **THEN** 레이블은 `zone=rack-a`로 돌아온다

### Requirement: 위트니스는 VM에 쓰는 값을 알리지 않는다

위트니스는 등록할 때 `online`·`arch`·`version`·`features`·`cluster_addresses`·`started_at`·`data_format`만 쓰고, 용량·하이퍼바이저·브리지·풀·`underlay`는 비워야 한다(SHALL).

#### Scenario: 위트니스 등록

- **GIVEN** 위트니스의 설정에 `underlay`와 업데이트 확인이 있다
- **WHEN** 등록한다
- **THEN** `status.underlay`와 `status.updates`가 없고 `cpus`는 0이다

### Requirement: 다시 등록해도 풀·전원 확인·인터페이스·검사 상태는 남는다

노드는 다시 등록할 때 풀 상태(`pools`), 이웃의 전원 확인(`fence_check`), 인터페이스, HA 검사 결과를 지우지 않고, `underlay` 주소를 정하지 못하면 기록된 값을 두며, 그 사이 다른 쓰기가 끼면 다시 읽어 써야 한다(SHALL).

#### Scenario: 풀 상태가 먼저 써졌다

- **GIVEN** `status.pools`에 `local`이 있다
- **WHEN** 노드가 다시 시작해 등록한다
- **THEN** `online`은 `true`이고 `pools`에 `local`이 남는다

#### Scenario: 이름을 풀지 못한다

- **GIVEN** `status.underlay`가 `fd00::5`다
- **WHEN** 설정의 주소를 IP로 풀지 못한 채 다시 등록한다
- **THEN** `status.underlay`는 `fd00::5` 그대로다

#### Scenario: 기존 인증서와 실행 감시

- **WHEN** `status.exec_watch`·`ca`·`ovn_pins` 및 `sdn.ovn_tls`를 보고한 일반 노드가 다시 등록한다
- **THEN** 네 값이 남는다. SDN 상태에서는 `ovn_tls`만 옮기며 나머지는 새로 보고한다

### Requirement: 빠진 등록과 바뀐 브리지를 1분마다 바로잡는다

위트니스가 아닌 노드는 60초마다 `status.cpus`가 0이면 다시 등록하고, 브리지 목록이 바뀌었으면 고쳐 써야 한다(SHALL).

#### Scenario: 합류 직후 등록이 빠졌다

- **GIVEN** 노드 기록은 있지만 `status.cpus`가 0이다
- **WHEN** 다음 회차가 돈다
- **THEN** 다시 등록해 `cpus`와 `features`가 채워지고, 이미 등록된 노드의 `revision`은 이 확인으로 바뀌지 않는다

#### Scenario: 브리지 목록을 읽지 못한다

- **GIVEN** `status.bridges`에 `br0`이 있다
- **WHEN** 목록 읽기가 실패한다
- **THEN** `br0`이 그대로 남는다

### Requirement: 쓸 수 있는 메모리와 장착 메모리를 나눠 알린다

노드는 `memory_mib`에 커널이 쓰는 메모리(Linux `MemTotal`)를, `memory_installed_mib`에 켜진 메모리 블록의 합을, `memory_kdump_mib`에 kdump 예약을 써야 한다(SHALL).

#### Scenario: 8 GiB 노드

- **GIVEN** 128 MiB 블록 64개가 켜져 있고 kdump 예약이 335544320바이트다
- **WHEN** 등록한다
- **THEN** `memory_installed_mib`는 8192, `memory_kdump_mib`는 320이다
- **AND** 읽을 수 없거나 예약이 0이면 그 칸이 없다

### Requirement: `node list`는 노드마다 한 줄을 보인다

CLI의 `node list`는 노드마다 이름·주소·판·용량과 유지보수·역할·펜싱·종료 표시·검사 상태를 한 줄로 보이고, 투표 멤버인지는 `GET /cluster`에서 읽어야 한다(SHALL).

#### Scenario: 모르는 값

- **GIVEN** 펜싱이 꺼지고 `underlay`를 알리지 않은 노드가 있다
- **WHEN** `node list`를 실행한다
- **THEN** 그 줄의 `FENCING`과 `UNDERLAY`는 `-`다

#### Scenario: 멤버십을 읽지 못한다

- **WHEN** `GET /cluster`가 503이다
- **THEN** 목록은 그대로 보이고 `VOTER`가 `-`다

#### Scenario: 얼린 노드

- **GIVEN** 종료 표시가 `freeze`인 노드가 오프라인이다
- **WHEN** `node list`를 실행한다
- **THEN** `SHUTDOWN`은 `frozen`이다(온라인이면 `freeze`)

#### Scenario: JSON 출력

- **WHEN** `node list -o json`을 실행한다
- **THEN** `items`의 배열만 찍고(`revision`은 없다) `GET /cluster`는 부르지 않는다

### Requirement: `node get`은 노드를 JSON으로 찍는다

CLI의 `node get`은 노드 하나를 JSON으로 표준 출력에 찍고, 사람이 읽을 요약 줄은 stderr에만 찍어야 한다(SHALL).

#### Scenario: 스크립트에서 읽는다

- **WHEN** `node get n1 -o json`을 실행한다
- **THEN** 표준 출력은 JSON뿐이고 stderr의 요약 줄도 없다

### Requirement: `node label`은 준 레이블만 바꾼다

CLI의 `node label`은 노드를 읽어 `KEY=VALUE`를 더하거나 바꾸고 `--rm KEY`를 지운 뒤, 스펙은 그대로 담아 읽은 판의 `If-Match`로 다시 써야 한다(SHALL).

#### Scenario: 바꾸고 지운다

- **GIVEN** 판 5의 레이블이 `zone=rack-a`, `old=x`다
- **WHEN** `node label n1 zone=rack-b tier=gold --rm old`를 실행한다
- **THEN** `If-Match: 5`로 `zone=rack-b`, `tier=gold`와 읽은 스펙을 보낸다

#### Scenario: 바꿀 것이 없다

- **WHEN** 레이블도 `--rm`도 없이 부르거나 `=` 없는 `zone`을 준다
- **THEN** 요청을 보내지 않고 사용법 오류로 끝난다

#### Scenario: 그 사이 노드가 바뀌었다

- **WHEN** 쓰기가 `revision_mismatch`로 거절된다
- **THEN** 다시 읽어 바로 다시 쓰고, 세 번 다시 해도 안 되면 그 오류로 끝난다

### Requirement: Terraform은 노드 목록을 읽는다

Terraform 공급자의 `data.orbivisor_nodes`는 `GET /nodes`로 읽은 노드마다 `id`·`name`·`online`·`arch`·`cpus`·`memory_mib`·`maintenance`·`witness`를 `nodes`에, 이름만 `names`에 담아야 한다(SHALL).

#### Scenario: 노드 하나

- **GIVEN** 온라인 노드 `dev1`이 첫 노드다
- **WHEN** `data "orbivisor_nodes" "all" {}`를 읽는다
- **THEN** `names.0`은 `dev1`, `nodes.0.online`은 `true`다

### Requirement: 웹 노드 목록은 상태와 VM 수를 보이고 상세로 잇는다

웹의 `/nodes`는 노드마다 상태 칩(오프라인이면 오프라인·얼림, 아니면 유지보수, 아니면 온라인)과 사용자가 볼 수 있는 VM의 수를 보이고, 이름을 `/nodes/:name`으로 이어야 한다(SHALL).

#### Scenario: 두 노드

- **GIVEN** 온라인 `node-a`에 VM 둘이 고정돼 있고 `node-b`는 오프라인이다
- **WHEN** 목록을 연다
- **THEN** `node-a`는 온라인·VM 2, `node-b`는 오프라인이고 `node-a`의 링크는 `/nodes/node-a`다

#### Scenario: VM 목록을 읽지 못한다

- **WHEN** `GET /vms`가 오류(예: 403)로 답한다
- **THEN** VM 수는 0이 아니라 `—`다

#### Scenario: 전원 단계가 있는 노드

- **WHEN** 노드의 전원 단계가 `standby`나 `waking`이다
- **THEN** 상태 칩 대신 단계 칩만 보인다(그 밖의 단계면 상태 칩 옆에 덧붙인다)

### Requirement: 웹 노드 목록은 클러스터 역할과 과반을 보인다

웹의 `/nodes`는 루트 `cluster.read`가 있는 사용자에게 노드의 역할(리더·투표 멤버·예비 멤버·관찰 노드, 위트니스는 "투표 전용 노드")과 클러스터 주소, 살아 있는 투표 멤버 수, 브라우저가 접속한 노드를 보여야 한다(SHALL).

#### Scenario: 투표 멤버 셋

- **GIVEN** 클러스터 `lab`의 투표 멤버 셋이 모두 온라인이고 `node-a`가 리더다
- **WHEN** 목록을 연다
- **THEN** `node-a`의 역할은 리더이고 머리는 "lab · 투표 멤버 3/3 살아 있음"이다

#### Scenario: 합류 중인 멤버

- **GIVEN** 멤버 `n3`의 Node 기록이 아직 없다
- **WHEN** 목록을 연다
- **THEN** 표에는 줄이 없고 머리 아래에 합류 중인 멤버로 `n3`을 알린다

#### Scenario: 접속한 노드

- **GIVEN** `GET /cluster`의 `node`가 `node-b`의 id다
- **WHEN** 목록이나 `node-b`의 상세를 연다
- **THEN** `node-b`의 이름 옆에 "(현재 접속)"이 있다

### Requirement: 웹은 지금 답한 노드의 사용량만 보인다

웹의 노드 목록과 상세 개요는 온라인이고 위트니스가 아니며 이번 `GET /metrics/nodes`에 답한 노드에만 CPU·메모리 사용을 보여야 한다(SHALL).

#### Scenario: 답하지 않은 노드

- **GIVEN** `node-a`만 CPU 37 %, 메모리 4/16 GiB로 답했다
- **WHEN** 목록을 연다
- **THEN** `node-a`는 두 막대를 보이고 `node-b`에는 막대가 없다

### Requirement: 웹 노드 상세의 머리는 상태와 사실을 보인다

웹의 `/nodes/:name` 머리는 상태 칩(온라인·오프라인, 유지보수, 위트니스, 얼림)과 사실 한 줄(API 주소·CPU·메모리·VM 수·SDN·판)을 보이고, 위트니스에서는 CPU·메모리·VM 수를 빼야 한다(SHALL).

#### Scenario: 꺼진 노드

- **GIVEN** `node-b`가 오프라인이고 주소 `10.0.0.1`, CPU 8, 메모리 16 GiB이며 VM 하나가 있다
- **WHEN** `/nodes/node-b`를 연다
- **THEN** 이름 옆에 오프라인 칩이 있고 사실 줄은 `10.0.0.1`, CPU 8, 16 GiB, VM 1이다

#### Scenario: VM 목록을 읽는 중이다

- **WHEN** VM 목록이 아직 오지 않았다
- **THEN** 사실 줄의 VM 수는 `—`다

#### Scenario: 위트니스의 머리

- **WHEN** 위트니스의 상세를 연다
- **THEN** 위트니스 칩이 있고 사실 줄에 CPU·메모리·VM 수가 없다

### Requirement: 웹 노드 상세는 탭을 주소에 둔다

웹의 `/nodes/:name`은 머리 아래 탭을 `?tab=`으로 열고, 값이 없거나 모르는 탭이면 개요를 열어야 한다(SHALL).

#### Scenario: 옛 주소

- **WHEN** `/nodes/node-a?tab=metrics&range=day`를 연다
- **THEN** 모니터 탭이 열리고 주소는 `?tab=monitor&range=day`가 된다

#### Scenario: 없는 노드

- **WHEN** 목록에 없는 `/nodes/gone`을 연다
- **THEN** 노드를 찾을 수 없다는 제목과 `/nodes`로 가는 링크를 보인다

#### Scenario: 조건이 있는 탭

- **WHEN** 루트 `cluster.admin`이 없거나 노드가 GPU를 알리지 않는다
- **THEN** 각각 로그 탭과 GPU 탭이 없다

#### Scenario: 보안 탭과 개요

- **WHEN** 위트니스가 아니고 `host-trust`를 알린 노드의 개요를 본다
- **THEN** 보안 카드에 신뢰 상태를 표시한다. 감시 상태가 `off`가 아니거나 `exec_log` 판정이 있으면 실행 파일 감시 상태를 요약하고 `?tab=security`로 잇는다
- **AND** 상세 목록은 보안 탭에 둔다. 위트니스 또는 기능을 알리지 않은 노드는 보안 탭이 없고 이 주소로 열면 개요를 보인다

#### Scenario: 기록 탭

- **GIVEN** `node-a`가 대상인 작업 하나와, 다른 노드에서 돈 다른 대상의 작업 하나가 있다
- **WHEN** `/nodes/node-a?tab=history`를 연다
- **THEN** 앞의 작업만 있고, 이 노드의 설정 이력을 여는 "변경 기록" 단추가 있다

### Requirement: 웹 노드 개요는 사용·할당·VM·작업을 한 화면에 보인다

웹의 노드 상세 개요는 모든 노드에 최근 작업 5개와 하드웨어 상태를, 위트니스가 아닌 노드에는 지금 사용, 할당과 디스크, CPU를 많이 쓰는 도는 VM 5개도 보여야 한다(SHALL).

#### Scenario: 도는 VM 둘

- **GIVEN** `db`가 CPU 60 %, `web`이 5 %를 쓴다
- **WHEN** 개요를 연다
- **THEN** `db`가 `web`보다 먼저 있고, 다른 노드에서 돈 다른 대상의 작업은 없다

#### Scenario: 한도가 있는 노드

- **GIVEN** `GET /capacity`의 한도가 할당 가능 64 vCPU, 켜기로 된 VM 70 vCPU다
- **WHEN** 개요를 연다
- **THEN** CPU 할당은 `70 / 64 vCPU`이고 넘침을 표시한다(한도가 없으면 만든 VM의 vCPU ÷ 물리 스레드다)

#### Scenario: 클러스터를 읽을 수 없는 사용자

- **GIVEN** 사용자에게 루트 `cluster.read`가 없다
- **WHEN** 개요를 연다
- **THEN** 할당 칸은 권한이 없다고 알리고 `GET /cluster`를 부르지 않는다

### Requirement: 웹은 이 노드가 죽으면 HA VM이 어떻게 되는지 보인다

웹의 노드 상세 개요는 위트니스가 아닌 노드면 `GET /ha/readiness`의 그 노드 줄로 판정, HA VM 수, 옮길 수, 볼 수 있는 VM 가운데 켤 곳이 없는 것과 까닭, 볼 수 없는 VM의 수를 보여야 한다(SHALL).

#### Scenario: 켤 곳이 없는 VM

- **GIVEN** `node-b`의 HA VM 셋 가운데 둘은 다른 노드에서 켜지고 `db1`은 켤 곳이 없다
- **WHEN** `node-b`의 개요를 연다
- **THEN** 세 수와 `db1`의 까닭을 보이고 `/capacity-planning?tab=ha&node=node-b`로 잇는다

#### Scenario: 답할 수 없다

- **WHEN** `GET /ha/readiness`가 403이나 409다
- **THEN** 칸을 그리지 않는다
- **AND** 그 밖의 오류면 까닭과 다시 시도 단추를 보인다

#### Scenario: 볼 수 없는 VM이 있다

- **GIVEN** 켤 곳이 없는 VM 가운데 사용자가 볼 수 없는 것이 2대라 `hidden_vms`가 2다
- **WHEN** 개요를 연다
- **THEN** 그 2대는 이름 없이 수로만 알리고, 켤 곳이 없는 수는 볼 수 있는 VM만 센다

### Requirement: 웹은 비우기 전에 옮길 곳과 남을 VM을 미리 보인다

웹의 비우기 대화상자는 `POST /simulate`에 `drain` 한 단계를 보내 볼 수 있는 VM으로 받는 노드마다의 수와 남는 VM의 까닭을 보이고, 이름은 옮길 VM과 남을 VM마다 20개까지만 늘어놓으며, 볼 수 없는 VM은 수로만 알려야 한다(SHALL).

#### Scenario: VM이 많다

- **GIVEN** 옮길 VM이 25대, 남을 VM이 22대다
- **WHEN** 대화상자를 연다
- **THEN** 노드마다의 수와 옮길 VM의 이름 20개, 나머지 5대의 수를 보이고 남을 VM도 20개와 나머지 2대의 수만 보인다

#### Scenario: 시간이 넘었다

- **WHEN** 503 `simulation_timeout`이다
- **THEN** 까닭과 다시 시도 단추를 보인다
- **AND** 403이나 409면 미리 보기를 그리지 않는다

#### Scenario: 볼 수 없는 VM을 옮긴다

- **GIVEN** 옮길 VM 3대를 모두 사용자가 볼 수 없어 답의 `moved`가 비고 `hidden_vms`가 3이다
- **WHEN** 대화상자를 연다
- **THEN** 볼 수 없는 VM 3대라고만 알린다

### Requirement: 웹의 노드 동작은 권한대로 보인다

웹은 디스크·레이블·강제 차단·제거를 노드를 쓸 수 있는 사용자에게만, 유지보수·비우기·얼림 풀기를 그 노드의 `node.maintain`이 있는 사용자에게만, ⋯ 메뉴의 업데이트·인터페이스를 루트 `cluster.read`가 있는 사용자에게만 보여야 한다(SHALL).

#### Scenario: 읽기만 하는 사용자

- **WHEN** 역할 `viewer`인 사용자가 노드 상세의 ⋯ 메뉴를 연다
- **THEN** 인터페이스는 있고 "레이블 편집"과 유지보수 단추는 없다

#### Scenario: 읽기만 하는 사용자의 목록

- **WHEN** 역할 `viewer`인 사용자가 `/nodes`를 연다
- **THEN** 줄에 동작 칸(유지보수 단추와 ⋯ 메뉴)이 없다
- **AND** 업데이트 배지를 누르면 확인 결과는 보이고 다시 확인·올리기 단추는 없다

#### Scenario: 유지보수만 맡은 사람의 목록

- **GIVEN** 사용자가 `node-b`가 든 호스트 폴더의 `node.maintain`만 받았다
- **WHEN** `/nodes`를 연다
- **THEN** 유지보수 단추와 비우기는 `node-b`에만 있고, 그 메뉴에 제거와 강제 차단은 없다

### Requirement: 웹의 레이블 저장은 남의 변경을 덮지 않는다

웹의 "레이블 편집"은 쉼표로 나눈 `이름=값`만 받고, 대화상자를 연 뒤 레이블이 바뀌었으면 보내지 않으며, 아니면 저장할 때의 최신 판을 `If-Match`로 보내야 한다(SHALL).

#### Scenario: 상태만 바뀌었다

- **GIVEN** 연 사이 노드가 상태를 알려 판이 7에서 9가 되었다
- **WHEN** `zone=rack-a, ssd=true`를 저장한다
- **THEN** `If-Match: 9`로 보낸다

#### Scenario: 다른 곳에서 레이블을 바꿨다

- **WHEN** 연 사이 `zone`이 `rack-b`가 된 뒤 저장한다
- **THEN** 요청을 보내지 않고 대화상자를 다시 열라고 알린다

#### Scenario: 되돌리기

- **WHEN** 저장 뒤 10초 안에 "되돌리기"를 누른다
- **THEN** 새 판의 `If-Match`로 앞 레이블을 다시 쓴다
- **AND** 저장 뒤 다른 곳에서 레이블이 바뀌었으면 쓰지 않고 알린다

#### Scenario: 쓰기가 실패한다

- **WHEN** 저장한 레이블을 답이 오기 전에 화면에 보인 뒤 쓰기가 실패한다
- **THEN** 화면의 레이블을 앞 값으로 되돌린다

### Requirement: 웹의 노드 배율은 그 노드의 덮어쓰기만 바꾼다

웹의 노드 배율 대화상자는 `PATCH /settings`의 `overcommit`에 그 노드(`nodes.{id}`)의 두 칸만 보내고, 빈 칸은 `null`로 보내 클러스터 값을 따르게 해야 한다(SHALL).

#### Scenario: CPU만 덮어쓴다

- **WHEN** CPU에 8을 적고 메모리를 비운 채 저장한다
- **THEN** 그 노드의 값으로 `{"cpu_pct": 800, "memory_pct": null}`을 보낸다

#### Scenario: 위험 확인

- **WHEN** 메모리 배율이 확인한 최대를 넘는데 확인 상자를 누르지 않았다
- **THEN** 보내지 않는다
- **AND** 확인 상자를 누르고 저장하면 `acknowledge_memory_risk: true`를 함께 보낸다

### Requirement: 노드의 VM 탭은 이중화 사본이 쓰는 자원도 보여 준다

웹은 이 노드가 동기화 중이거나 보호 중인 VM의 보조 노드이면 주 VM 행을 모두 표시한 뒤에 사본의 상태와 자원량을 표시하고 옮길 VM 선택에서는 빼야 한다(SHALL).

#### Scenario: 다른 노드에서 실행하는 VM의 보조 사본

- **WHEN** 주 VM이 4 vCPU·2 GiB이고 이 노드가 `seeding` 상태의 보조 노드다
- **THEN** 원래 VM으로 가는 링크와 Secondary, 동기화 중 표시, 4 vCPU와 4 GiB가 나온다. 메모리는 설정량의 두 배다
- **AND** 이 행은 선택할 수 없다. `protected`에서는 동기화됨으로 바뀌고 `paused`에서는 사본을 표시하지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 볼 수 있는 노드만 보인다 | `crates/orbivisor-api/src/resources.rs::list` `crates/orbivisor-api/src/resources.rs::lookup` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/node_folders.rs::a_host_folder_grant_delegates_maintenance_only` | 시험 |
| 목록은 판 번호를 담고 레이블로 거른다 | `crates/orbivisor-api/src/resources.rs::LabelFilter` | — | 코드 |
| 노드 쓰기는 루트 관리자만 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/resources.rs::update_node` | `crates/orbivisor-api/tests/node_folders.rs::a_host_folder_grant_delegates_maintenance_only` | 시험 |
| 읽은 판이 바뀌었으면 쓰지 않는다 | `crates/orbivisor-api/src/resources.rs::if_match` `crates/orbivisor-api/src/resources.rs::update_node` | — | 코드 |
| 레이블은 통째로 바뀐다 | `crates/orbivisor-api/src/resources.rs::UpdateRequest` | `crates/orbivisor-api/tests/health.rs::api_endpoints_list_api_role_nodes` `crates/orbivisor-api/src/resources.rs::null_labels_mean_no_labels` | 시험 |
| 모르는 칸은 받지 않는다 | `crates/orbivisor-api/src/resources.rs::UpdateRequest` `crates/orbivisor-types/src/node.rs::NodeSpec` | — | 코드 |
| `folder`·`sdn`·`gpu`·`host_resources`는 빠뜨려도 남는다 | `crates/orbivisor-api/src/resources.rs::update_node` | `crates/orbivisor-api/tests/node_folders.rs::a_host_folder_grant_delegates_maintenance_only` `crates/orbivisor-api/tests/numa.rs::host_resources_are_checked_and_kept` `crates/orbivisor-api/tests/sdn_routing.rs::node_sdn_settings` `crates/orbivisor-api/tests/gpu_api.rs::gpu_table_node_check_and_node_config` | 시험 |
| 위트니스 여부는 바뀌지 않는다 | `crates/orbivisor-api/src/resources.rs::update_node` | `crates/orbivisor-api/tests/cluster.rs::a_witness_joins_as_a_witness` | 시험 |
| 노드는 시작할 때 자기 기록을 맞춘다 | `crates/orbivisord/src/bootstrap.rs::node_id` `crates/orbivisord/src/bootstrap.rs::ensure_node` `crates/orbivisord/src/bootstrap.rs::record_node` `crates/orbivisord/src/member.rs::REGISTER_RETRY` | `crates/orbivisord/src/bootstrap.rs::node_id_is_created_once` `crates/orbivisord/src/bootstrap.rs::registration_records_the_host_architecture` `crates/orbivisord/src/bootstrap.rs::registration_waits_for_the_record_the_leader_made_at_join` | 시험 |
| 설정의 zone은 레이블이 된다 | `crates/orbivisord/src/bootstrap.rs::ensure_node` | `crates/orbivisord/src/bootstrap.rs::registration_records_the_zone_label` | 시험 |
| 위트니스는 VM에 쓰는 값을 알리지 않는다 | `crates/orbivisord/src/bootstrap.rs::register_witness` | `crates/orbivisord/src/bootstrap.rs::witness_registration_records_only_the_role_and_architecture` | 시험 |
| 다시 등록해도 풀·전원 확인·인터페이스·검사 상태는 남는다 | `crates/orbivisord/src/bootstrap.rs::record_node` `crates/orbivisord/src/bootstrap.rs::update_node_status` | `crates/orbivisord/src/bootstrap.rs::registration_keeps_the_fence_check_interfaces_and_checks` `crates/orbivisord/src/bootstrap.rs::node_status_writes_keep_pools_written_meanwhile` `crates/orbivisord/src/bootstrap.rs::registration_records_the_underlay` | 시험 |
| 빠진 등록과 바뀐 브리지를 1분마다 바로잡는다 | `crates/orbivisord/src/bootstrap.rs::register_node_if_lost` `crates/orbivisord/src/bootstrap.rs::refresh_bridges` `crates/orbivisord/src/member.rs::BRIDGE_REFRESH` | `crates/orbivisord/src/bootstrap.rs::a_lost_registration_is_registered_again` `crates/orbivisord/src/bootstrap.rs::failed_bridge_listing_keeps_the_recorded_bridges` | 시험 |
| 쓸 수 있는 메모리와 장착 메모리를 나눠 알린다 | `crates/orbivisord/src/host.rs::memory_mib` `crates/orbivisord/src/host.rs::memory_installed_mib` `crates/orbivisord/src/host.rs::memory_kdump_mib` | `crates/orbivisord/src/host.rs::reads_host_memory` `crates/orbivisord/src/host.rs::counts_installed_memory_and_kdump` | 시험 |
| `node list`는 노드마다 한 줄을 보인다 | `crates/orbivisorctl/src/cli.rs::node_list` `crates/orbivisorctl/src/cli.rs::node_row` | `crates/orbivisorctl/src/cli.rs::node_list_shows_witnesses_and_fencing` `crates/orbivisorctl/src/cli.rs::node_list_survives_a_failing_cluster_view` `crates/orbivisorctl/src/cli.rs::node_list_shows_frozen_nodes` | 시험 |
| `node get`은 노드를 JSON으로 찍는다 | `crates/orbivisorctl/src/cli.rs::NodeCmd` | — | 코드 |
| `node label`은 준 레이블만 바꾼다 | `crates/orbivisorctl/src/cli.rs::node_labels_update` `crates/orbivisorctl/src/cli.rs::SpecRetries` | `crates/orbivisorctl/src/cli.rs::node_label_puts_the_labels` `crates/orbivisorctl/src/cli.rs::node_maintenance_retries_a_revision_mismatch` | 시험 |
| Terraform은 노드 목록을 읽는다 | `terraform/internal/datasources/datasources.go::nodeModel` | `terraform/internal/provider/acc_test.go::TestAccDataSources` | 시험 |
| 웹 노드 목록은 상태와 VM 수를 보이고 상세로 잇는다 | `web/src/nodes/NodesPage.tsx::nodeState` `web/src/nodes/NodeActions.tsx::vmCount` | `web/src/nodes/NodesPage.test.tsx` | 시험 |
| 웹 노드 목록은 클러스터 역할과 과반을 보인다 | `web/src/nodes/NodesPage.tsx::RoleCell` `web/src/nodes/NodesPage.tsx::NodesPage` `web/src/nodes/ThisNode.tsx::ThisNode` | `web/src/nodes/JoinDialogs.test.tsx` | 시험 |
| 웹은 지금 답한 노드의 사용량만 보인다 | `web/src/nodes/live.ts::nodeNow` | `web/src/nodes/JoinDialogs.test.tsx` | 시험 |
| 웹 노드 상세의 머리는 상태와 사실을 보인다 | `web/src/nodes/NodeHeader.tsx::NodeHeader` | `web/src/nodes/NodeHeader.test.tsx` | 시험 |
| 웹 노드 상세는 탭을 주소에 둔다 | `web/src/nodes/NodeDetailPage.tsx::NodeDetailPage` `web/src/nodes/NodeDetailPage.tsx::NodeTabs` `web/src/nodes/NodeDetailPage.tsx::NodeHistory` `web/src/nodes/NodeSecurity.tsx::hasSecurityTab` `web/src/nodes/NodeSecurity.tsx::NodeSecurityCard` `web/src/nodes/NodeSecurity.tsx::NodeSecurityTab` | `web/src/nodes/NodeDetailPage.test.tsx` `web/src/gpu/NodeGpuTab.test.tsx` | 시험 |
| 웹 노드 개요는 사용·할당·VM·작업을 한 화면에 보인다 | `web/src/nodes/NodeOverview.tsx::NodeOverview` | `web/src/nodes/NodeDetailPage.test.tsx` `web/src/nodes/NodeHeader.test.tsx` | 시험 |
| 웹은 이 노드가 죽으면 HA VM이 어떻게 되는지 보인다 | `web/src/capacity/NodePanels.tsx::NodeFailurePanel` `crates/orbivisor-api/src/simulate_api.rs::Hidden` | `web/src/capacity/widgets.test.tsx` | 시험 |
| 웹은 비우기 전에 옮길 곳과 남을 VM을 미리 보인다 | `web/src/capacity/NodePanels.tsx::DrainPreview` `crates/orbivisor-api/src/simulate_api.rs::Hidden` | `web/src/capacity/widgets.test.tsx` | 시험 |
| 웹의 노드 동작은 권한대로 보인다 | `web/src/nodes/NodeActions.tsx::useNodeActions` `web/src/nodes/NodesPage.tsx::NodesPage` `web/src/nodes/NodeHeader.tsx::NodeHeader` | `web/src/nodes/NodeHeader.test.tsx` `web/src/nodes/NodesPage.test.tsx` | 시험 |
| 웹의 레이블 저장은 남의 변경을 덮지 않는다 | `web/src/nodes/NodeActions.tsx::LabelsDialog` | `web/src/nodes/NodesPage.test.tsx` `web/src/nodes/NodeHeader.test.tsx` | 시험 |
| 웹의 노드 배율은 그 노드의 덮어쓰기만 바꾼다 | `web/src/settings/NodeOvercommitDialog.tsx::nodeOvercommitPatch` `web/src/settings/NodeOvercommitDialog.tsx::NodeOvercommitDialog` | `web/src/settings/NodeOvercommitDialog.test.tsx` | 시험 |
| 노드의 VM 탭은 이중화 사본이 쓰는 자원도 보여 준다 | `web/src/nodes/NodeDetailPage.tsx::NodeVms` `web/src/vms/ft/model.ts::ftCopyNode` `web/src/vms/ft/copyRow.tsx::ftCopyCells` | `web/src/nodes/NodeDetailPage.test.tsx` | 시험 |

## 확인 메모

- **계보**: 계획 6이 노드 등록과 `/nodes` API를, 계획 9가 웹의 노드 화면을, 계획 44가 상세가 쓰는 지표 API를, 계획 50이 레이블 고치기를, 계획 85가 지금의
  목록·상세 짜임을 다룬다(번호는 지도의 값이고 계획 본문은 통독하지 않고 검색했다). 화면 짜임의 까닭은 `docs/superpowers/specs/2026-12-02-screen-audit.md` 3.4절,
  노드를 폴더로 맡기는 보기 규칙은 `docs/superpowers/specs/2026-12-12-node-folders-design.md`에 있다.
- **문서와 코드의 차이**:
  - `docs/guide/cluster.md` "웹 화면" — 노드 상세는 요약 카드, 차트 넷, VM 표가 한 화면에 있다 — 코드는 개요·모니터·VM 등으로 탭을 나눴다.
  - `docs/guide/web-ui.md` "상세 화면과 파괴 동작" — 노드 상세의 머리 아래는 API 주소·CPU·메모리·VM 수의 요약 카드다 — 코드는 카드 대신 사실 한 줄이고 SDN과 판도 있으며,
    위트니스에는 CPU·메모리·VM 수가 없다. 같은 안내서의 "화면 틀"은 사실 한 줄이라고 맞게 적었다.
  - `docs/guide/web-ui.md` "화면 틀 (계획 85)" — 노드 상세의 탭은 8개다 — 코드는 로그 탭까지 9개이고(루트 `cluster.admin`이 없으면 8개) GPU를 알린 노드는 하나 더 많다.
  - `docs/guide/web-ui.md` "상세 화면과 파괴 동작" — 상세의 ⋯ 메뉴는 업데이트부터 지우기까지 일곱이고 목록의 행 메뉴와 같다 — 코드에는 "노드 배율"도 있고, 원인 찾기와 AI에게 묻기는
    상세에만, 비우기는 목록에만 있다.
  - `docs/guide/folders.md` "404와 403, 거르는 곳" — 루트 `cluster.read`가 없는 폴더 사용자는 노드 목록을 못 본다 — 호스트 폴더의 권한을 받은 사용자는 그 노드를 본다. 같은 안내서의
    "호스트 폴더와 공간 전용 노드 그룹"이 맞다.
- **시험이 없는 시나리오**:
  - `label` 질의와 `If-Match`(412)는 모든 종류가 같은 코드를 쓴다. 거절하는 시험은 VM·볼륨 같은 다른 종류로만 있고, 노드로는 맞는 판으로 쓰는 시험만 있다
    (`crates/orbivisor-api/tests/two_nodes.rs::ending_maintenance_stops_the_drain`).
  - 노드 쓰기: `If-Match`가 숫자가 아닐 때, 모르는 칸의 400, `gpu`를 뺀 쓰기, `maintenance`를 뺀 쓰기(`roles`는 `null`로 보내는 시험이
    `crates/orbivisor-api/tests/health.rs::maintenance_and_roles_take_a_node_out_of_rotation`에 있다).
  - 등록: API로 바꾼 `address`와 `zone`이 돌아오는 것, 2초마다 다시 등록, 60초 간격.
  - CLI: `node get`의 출력, `node list -o json`. `node label`의 다시 쓰기는 같은 도우미를 쓰는 `node maintenance`의 시험만 있다.
  - 웹: 목록에서 전원 단계 칩이 상태 칩을 대신하는 것, 머리의 위트니스와 VM 목록을 읽는 동안의 `—`, 로그 탭의 조건, 장애 칸의 그 밖의 오류, 비우기 미리 보기의 403·409,
    레이블 쓰기 실패의 되돌림, "되돌리기" 사이에 레이블이 바뀐 것.
- **다루지 않는 것**:
  - 노드를 더하고 빼는 것과 `GET /cluster` — `cluster-membership`. 온라인·오프라인 판정 — `node-liveness`
  - 유지보수 켜고 끄기와 비우기 — `node-maintenance`, 들어갈 때의 Ceph 확인과 `force` — `ceph-lifecycle`, 종료 표시와 얼림 풀기 — `host-shutdown`
  - `api` 역할의 검사와 `node roles`, `GET /cluster/api-endpoints` — `api-availability`. 기능 표시로 섞인 판을 가리는 것과 60초마다 기능 표시·클러스터 링크를 고쳐 쓰는 것 — `version-compat`,
    인증서에 이름이 없는 클러스터 링크를 알리지 않는 것 — `multi-link`
  - 스펙 칸의 값 검사: `sdn` — `sdn-gateway-nodes`, `gpu` — `gpu-inventory`, `host_resources`(빈 객체로 지우기 포함) — `host-reserve`. 노드를 폴더로 옮기기 — `folder-members`
  - 상세의 다른 탭: 하드웨어 — `hardware-health`, GPU — `gpu-inventory`, CPU — `cpu-baseline`, NUMA와 목록의 전용 CPU 열 — `node-topology`, 네트워크 — `sdn-gateway-nodes`(physnet·게이트웨이)와
    `ipam-dhcp`(내장 DHCP, `status.dhcp`), 로그 — `system-logs`, 모니터 — `metrics-history`, VM 탭의 일괄 옮기기 — `live-migration`·`cold-move`.
    기록 탭이 여는 설정 이력 — `config-history`, 원격으로 들어간 화면에서 빠지는 탭 — `fleet-remote-screens`
  - 머리와 개요의 다른 칸: 잠금 칩과 `status.lockdown` — `lockdown`, `status.audit` — `audit-chain`, 기밀 컴퓨팅 카드와 `status.confidential`(`node get`의 `confidential:` 줄 포함) — `confidential-vm`,
    전력 구획 — `energy`, 구성 요소 판 — `security-advisories`, ⋯ 메뉴의 원인 찾기 — `diagnose`
  - 목록의 다른 열: 검사 배지 — `ha-checks`, 펜싱 배지와 강제 차단 — `node-fencing`, 단계 칩 — `node-standby`, `TRUST` 열 — `host-trust`, 업데이트 배지와 대화상자 — `node-updates`,
    SDN 칸 — `sdn-chassis`, GPU 칩 — `gpu-inventory`, 복제 수 — `local-replication`, 펌웨어 칸 — `vm-firmware`·`qemu-isolation`, 암호화 키 줄 — `key-providers`,
    Ceph 칸과 디스크 대화상자 — `ceph-osds`. 인터페이스 대화상자와 `known_ports` — `physical-network`. 공용 표의 찾기(여기서는 이름과 API 주소)와 줄 미리 보기 — `data-table`
  - 배율의 서버 규칙과 `node overcommit` — `overcommit`. 비우기 미리 보기와 HA 판정의 셈 — `ha-simulation`
- **남은 의문**: 아래는 모두 코드로만 확인했고 재현하지 않았다. 위트니스의 유지보수는 Q-362, CLI 유지보수의 권한은 Q-356에 있다.
  - 결함 의심: 노드의 답이 칸을 요청자의 권한으로 가리지 않는다. 지금 동작 — 목록과 상세는 노드 단위로만 거르고 가리는 함수가 없어, 그 노드를 볼 수 있으면 풀 이름·크기와 가져오기 폴더의
    파일(`status.pools`), GPU를 쓰는 VM의 id(`status.gpus.devices[].in_use_by`)가 풀·VM의 권한과 무관하게 나간다. 의심하는 까닭 — 풀·볼륨·VM의 답은 종류마다 가리는 함수가 있고,
    가져오기 파일의 끝점은 그 풀의 `storage.allocate`를, `GET /gpus`는 루트 `cluster.read`를 요구하며, 노드 폴더 설계는 위임받은 사람에게 그 노드의 VM 이름을 VM 권한대로 보인다고 했다.
    이 칸들을 일부러 보인다는 글은 찾지 못했다. `GET /capacity`가 풀을 거르지 않는 Q-437과 비슷하지만 끝점과 필요한 권한이 다르다. 앵커 —
    `crates/orbivisor-api/src/resources.rs::list_and_get`, `crates/orbivisor-types/src/node.rs::PoolState`, `crates/orbivisor-types/src/gpu/node.rs::GpuDevice`.
  - 결함 의심: 웹의 VM 수가 자리마다 다른 칸을 본다. 지금 동작 — 목록과 제거 확인은 배치된 노드(`spec.node`)를, 상세의 머리·개요·VM 탭은 도는 노드(`status.node`)를 먼저 본다. 의심하는 까닭 —
    두 칸이 다른 VM은 목록과 상세가 서로 다른 노드에 센다. 두 칸이 언제 갈리는지는 따라가지 않았다. 앵커 — `web/src/nodes/NodeActions.tsx::vmCount`, `web/src/nodes/NodeOverview.tsx::vmsOn`.
  - 결함 의심: 등록이 그 사이의 레이블·스펙 변경을 덮을 수 있다. 지금 동작 — 설정의 주소나 `zone`이 기록과 다르면 자기 저장소에서 읽은 스펙과 레이블 전체를 판 확인 없이 다시 쓴다. 의심하는 까닭 —
    다시 켠 노드가 클러스터를 아직 따라잡지 못했으면 꺼진 사이 관리자가 바꾼 값이 옛 값으로 돌아갈 수 있고, 등록 전에 따라잡기를 기다리는 곳을 찾지 못했다. 같은 파일의
    `end_shutdown_maintenance`는 판을 확인하고 어긋나면 다시 읽는다. 앵커 — `crates/orbivisord/src/bootstrap.rs::ensure_node`.
  - 결함 의심: 웹이 쉼표가 든 레이블 값을 다루지 못한다. 지금 동작 — 레이블을 쉼표로 이어 보이고 쉼표로 다시 나눈다. API와 CLI는 값의 글자를 검사하지 않는다. 의심하는 까닭 — 값 `a,b`가 있으면
    다른 레이블을 고쳐도 꼴이 틀렸다고 막히고, 값 `a,x=b`는 저장할 때 레이블 둘로 갈린다. 앵커 — `web/src/nodes/NodeActions.tsx::labelText`, `web/src/backups/jobs.ts::parseLabels`.
  - 결함 의심(대장 `Q-579`, 주인은 `physical-network`): 다시 등록하면 노드가 기억한 포트가 지워진다. 지금 동작 — 등록이 `status.known_ports`를 빈 값으로 쓴다. 의심하는 까닭 — 칸의 주석과
    `docs/guide/cluster.md`·`docs/guide/network.md`는 다시 시작해도 남는다고 하고, 검사기는 이 칸에서 기억을 이어 간다. 그래서 사라졌거나 주소를 잃은 포트의 기억이 없어질 수 있다. 앵커 —
    `crates/orbivisord/src/bootstrap.rs::record_node`, `crates/orbivisor-types/src/physical.rs::remember_ports`.
  - 의문: `PUT /nodes/{key}`는 `address`의 꼴을 검사하지 않고 쓰며, 노드가 다시 시작할 때까지 그 값이 남는다. 앵커 — `crates/orbivisor-api/src/resources.rs::update_node`.
  - 의문: `roles`를 뺀 쓰기는 다른 선택 칸과 달리 저장된 역할을 지운다. 역할을 모르는 클라이언트가 쓰면 API를 끈 노드가 다시 `api` 역할이 된다. `node roles`의 기본값 되돌리기가
    이 동작을 쓰므로 의도일 수 있다. 앵커 — `crates/orbivisor-api/src/resources.rs::update_node`.
  - 의문: 웹의 VM 수는 볼 수 있는 VM만 세고 가려진 몫을 알리지 않는다. `GET /vms`는 권한이 없으면 403이 아니라 빈 목록이라, 노드만 맡은 사용자는 VM이 있는 노드에서도 0을 본다.
    장애 칸과 비우기 미리 보기는 가려진 수를 알린다. 앵커 — `web/src/nodes/NodeActions.tsx::vmCount`, `crates/orbivisor-api/src/resources.rs::list`.
  - 의문: 설정의 노드 이름을 바꿔 다시 시작해도 기록의 이름은 옛것 그대로이고 오류나 경고가 없다. 처음 합류할 때만 이름을 견준다. 앵커 — `crates/orbivisord/src/bootstrap.rs::ensure_node`.
- **증분 근거** — 노드 상세 시험은 보호 중인 사본과 선택 상자 부재를 확인한다. 동기화 중·중지, 예시 자원량과 링크는 코드로 확인했다.
