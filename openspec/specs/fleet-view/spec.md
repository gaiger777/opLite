# fleet-view

> 기준 main `834cb920` (2026-12-28) · 도메인 cluster · 계보 계획 90, 179 · 안내서 `docs/guide/fleet.md#한-화면으로-보기`

## Purpose

여러 클러스터 한 화면(fleet)은 한 클러스터(허브)에서 자신과 등록한 원격 클러스터들의 상태를 함께 보고, 모든 클러스터의 VM·노드·네트워크·풀을
한 번에 찾는 기능이다. 원격마다 요약과 인벤토리를 허브의 리더가 모아 메모리에 두며, 모든
클러스터가 허브이면서 다른 허브의 원격이 될 수 있다. 사이트나 운영 경계마다 클러스터를 나눈 운영자가 웹·CLI·API로 쓴다.

## Requirements

### Requirement: fleet 끝점은 루트의 읽기 권한을 요구한다

API는 `GET /fleet/summary`, `GET /fleet/inventory`, `GET /fleet`, `GET /fleet/clusters/{cluster}`, `GET /fleet/search`에서 루트의
`cluster.read`가 없는 주체를 403으로 거절해야 한다(SHALL).

#### Scenario: viewer

- **WHEN** 내장 역할 viewer인 사용자가 다섯 끝점을 부른다
- **THEN** 모두 200이다

#### Scenario: 폴더 범위 토큰

- **GIVEN** 권한이 `system.read`이고 대상이 폴더 하나뿐인 범위 토큰이 있다
- **WHEN** 그 토큰으로 다섯 끝점을 부른다
- **THEN** 모두 403이다

#### Scenario: 로그인하지 않았다

- **WHEN** 인증 없이 `GET /fleet/inventory`를 부른다
- **THEN** 401이다

### Requirement: 허브 쪽 끝점은 모든 노드가 기능을 알릴 때만 답한다

API는 기능 `fleet-view`를 알리지 않은 노드가 하나라도 있으면 `GET /fleet`, `GET /fleet/clusters/{cluster}`, `GET /fleet/search`를 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판의 허브

- **GIVEN** `fleet-view`를 알리지 않은 노드가 있다
- **WHEN** 관리자가 `GET /fleet`, `GET /fleet/search`, `GET /fleet/clusters/test`를 부른다
- **THEN** 셋 다 409 `cluster_upgrading`이다

#### Scenario: 회원 쪽 끝점은 그대로 답한다

- **GIVEN** 같은 상태다
- **WHEN** `GET /fleet/summary`를 부른다
- **THEN** 200이다(답하는 노드가 자기 상태로 셈하므로 다른 노드의 기능을 보지 않는다)

### Requirement: 요약은 답하는 노드가 아는 클러스터 전체를 센다

API는 `GET /fleet/summary`에서 리더에 묻지 않고 답하는 노드의 상태로 클러스터 정보·노드 칸·VM 수·`firing` 경보 수·용량·HA 상태를 셈하고,
`cluster.features`에는 모든 노드의 공통 기능 중 진행 중인 롤백이 허용하는 기능을, `inventory_etag`에는 부르는 주체가 보는 인벤토리의 판을 담아야 한다(SHALL).

#### Scenario: 노드 하나와 VM 둘

- **GIVEN** 클러스터 `test`에 투표 노드 하나와 vCPU 1개인 꺼진 VM 둘이 있다
- **WHEN** `GET /fleet/summary`를 부른다
- **THEN** `cluster.name`은 `test`, `cluster.fleet_protocol`은 1, `cluster.features`에 `fleet-view`가 있고 `nodes[0].role`은 `voter`다
- **AND** `vms.total`은 2, `capacity.vcpus_alloc`은 2, `ha.state`는 `off`이고 `inventory_etag`는 `GET /fleet/inventory`의 `etag`와 같다

#### Scenario: 일부 VM만 볼 수 있는 주체

- **GIVEN** 루트 `cluster.read`와 폴더 하나의 viewer만 받은 사용자가 있고, VM 둘 가운데 하나만 그 폴더에 있다
- **WHEN** 그 사용자가 요약을 부른다
- **THEN** `vms.total`은 2이고(클러스터 전체) `inventory_etag`는 관리자가 받은 값과 다르다

#### Scenario: 리더가 아닌 노드가 답한다

- **WHEN** 리더가 아닌 노드에 요약을 부른다
- **THEN** 노드 칸의 `cpu_pct`와 `mem_used_mib`는 빠지고 나머지 칸은 있다(부하 요약은 리더의 메모리에만 있다)

#### Scenario: HA가 온전하지 않다

- **GIVEN** HA로 지키는 VM이 있고 펜싱이 켜진 온라인 노드가 둘보다 적다
- **WHEN** 요약을 부른다
- **THEN** `ha.state`는 `degraded`이고 `ha.protected_vms`는 지키는 VM의 수다

#### Scenario: 지키는 VM의 노드가 꺼졌다

- **GIVEN** 펜싱이 켜진 온라인 노드가 둘이고, HA로 지키는 VM이 자리 잡은 셋째 노드가 오프라인이다
- **WHEN** 요약을 부른다
- **THEN** `ha.state`는 `degraded`이고, 셋째 노드도 온라인이면 `ok`다

#### Scenario: 판이 섞인 클러스터

- **GIVEN** 노드 하나는 `0.90.0`, 둘은 `0.91.0`이다
- **WHEN** `0.91.0`인 노드에 요약을 부른다
- **THEN** `cluster.version`은 답한 노드의 판 `0.91.0`, `cluster.min_version`은 가장 낮은 판 `0.90.0`, `upgrading`은 `true`다
- **AND** `cluster.features`에는 모든 노드가 알리는 기능만 있고, 판을 적지 않은 노드가 하나라도 있으면 `upgrading`은 `true`다

#### Scenario: 노드 칸의 셈

- **GIVEN** 위트니스 `w`, 옵저버 `o`, 투표 노드 `n1`이 있고 `n1`에 `running` VM 둘, `migrating` VM 하나, `stopped` VM 하나가 있다
- **WHEN** 요약을 부른다
- **THEN** `role`은 차례로 `witness`, `observer`, `voter`이고 `n1`의 `vms_running`은 3이다
- **AND** 칸의 `alerts`는 대상이 그 노드이거나 그 노드에서 난 위험·주의 경보의 수다

#### Scenario: 표시 이름이 있다

- **WHEN** 최초 이름이 `prod`이고 표시 이름이 `east`인 클러스터의 요약을 읽는다
- **THEN** 클러스터 이름은 `east`다. 표시 이름이 없으면 최초 이름을 쓴다

#### Scenario: 롤백 중 공통 기능을 제한한다

- **GIVEN** 두 노드가 모두 `fleet-view`와 `vm-ft`를 알리지만 롤백할 판은 둘 중 `fleet-view`만 지원한다
- **WHEN** 롤백이 끝나기 전에 요약을 조회한다
- **THEN** `cluster.features`에 `fleet-view`가 들어가고 `vm-ft`는 빠진다
- **AND** 롤백이 끝나면 대상 판의 제한을 빼고 그때 모든 노드가 알리는 기능을 이름순으로 한 번씩 담는다

### Requirement: 인벤토리는 노드와 볼 수 있는 VM·네트워크·풀의 줄이다

API는 `GET /fleet/inventory`에서 모든 노드와 주체가 볼 수 있는 네트워크·풀·VM을 노드·네트워크·풀·VM 차례(종류 안에서는 이름 차례)의 줄로
답해야 한다(SHALL).

#### Scenario: 줄의 칸

- **GIVEN** 노드 `n1`(주소 `10.0.0.1:8006`), 브리지 네트워크 `lan`, `dir` 풀 `local`, NIC 주소가 `10.1.0.5`인 실행 중 VM `web`이 있다
- **WHEN** 관리자가 인벤토리를 부른다
- **THEN** 줄의 `k`는 `node`, `network`, `pool`, `vm` 차례이고, 노드 줄은 `state`가 `online`, `ips`가 `["10.0.0.1"]`이다
- **AND** 네트워크 줄의 `network_kind`는 `bridge`, 풀 줄의 `pool_kind`는 `dir`, VM 줄은 `state`가 `running`, `node`가 `n1`, `ips`가 `["10.1.0.5"]`이고 `macs`·`vcpus`·`mem_mib`·`labels`를 담는다

#### Scenario: 폴더 하나만 볼 수 있다

- **GIVEN** 루트 `cluster.read`와 폴더 `team`의 viewer만 받은 사용자가 있다
- **WHEN** 그 사용자가 인벤토리를 부른다
- **THEN** VM 줄은 `team`의 VM뿐이고 노드 줄은 모두 있다

#### Scenario: GPU 글

- **GIVEN** 노드에 MIG를 켠 `NVIDIA A100 80GB PCIe`가 둘 있고, VM이 풀 `a100`의 프로필 `1g.10gb` 둘과 풀 `l40` 하나를 청한다
- **WHEN** 인벤토리를 부른다
- **THEN** 노드 줄의 `gpu`는 `2× A100 80GB · MIG`, VM 줄의 `gpu`는 `2× 1g.10gb, l40`이다

#### Scenario: 상태와 폴더

- **GIVEN** 오프라인이면서 유지보수인 노드, 크기를 아직 모르는 풀, 폴더 `prod`의 VM, 템플릿이 있다
- **WHEN** 관리자가 인벤토리를 부른다
- **THEN** 노드 줄의 `state`는 `maintenance`, 풀 줄의 `state`는 `unknown`, VM 줄의 `folder_path`는 `/prod`, 템플릿 줄의 `template`은 `true`다

### Requirement: 인벤토리의 판이 그대로면 본문을 보내지 않는다

API는 인벤토리 답의 `ETag`에 보이는 줄의 내용으로 셈한 판을 싣고, 요청의 `If-None-Match`가 그 판이면 본문 없는 304로 답해야 한다(SHALL).

#### Scenario: 관계없는 쓰기

- **GIVEN** 인벤토리의 판을 받아 두었다
- **WHEN** 사용자를 하나 만든 뒤 그 판을 `If-None-Match`로 보낸다
- **THEN** 304이고 본문은 비어 있으며 `ETag`는 같은 값이다

#### Scenario: VM이 생겼다

- **WHEN** VM을 하나 만든 뒤 옛 판을 `If-None-Match`로 보낸다
- **THEN** 200이고 `etag`가 바뀌었으며 새 VM의 줄이 있다

#### Scenario: 압축을 받는 요청

- **WHEN** `Accept-Encoding: gzip`으로 인벤토리를 부른다
- **THEN** 답은 `Content-Encoding: gzip`이고, 풀어 낸 본문의 `etag`와 `ETag` 머리가 같다

### Requirement: 인벤토리는 20,000줄과 8 MiB에서 자른다

API는 인벤토리의 줄이 20,000개를 넘거나 줄의 JSON이 8 MiB를 넘으면 앞에서부터 상한 안에 드는 줄만 담고 `truncated`를 `true`로 답해야
한다(SHALL).

#### Scenario: 상한을 넘는다

- **GIVEN** 노드·네트워크·풀과 VM을 합쳐 20,000줄이 넘는다
- **WHEN** 인벤토리를 부른다
- **THEN** 앞의 20,000줄까지만 있고 `truncated`가 `true`다(차례가 뒤인 VM 줄부터 빠진다)
- **AND** `etag`는 자르기 전의 줄 전부로 셈한 값이다

#### Scenario: 상한 안이다

- **WHEN** 줄이 50개인 인벤토리를 부른다
- **THEN** 50줄이 모두 있고 `truncated` 칸은 빠진다

### Requirement: 허브의 리더가 원격마다 요약을 간격대로 모은다

허브의 리더는 등록한 원격마다 `summary_interval`(노드 설정 `[fleet]`, 기본 15초)이 지나면 원격의 `GET /fleet/summary`를 동시에 8개까지,
원격 하나에 10초까지 기다려 읽어야 한다(SHALL).

#### Scenario: 원격을 등록했다

- **GIVEN** 허브에 VM이 하나 있는 원격 `dr`을 등록했다
- **WHEN** 리더가 원격을 읽은 뒤 `GET /fleet`을 부른다
- **THEN** `dr`의 칸은 `state`가 `fresh`, `summary.vms.total`이 1이고 허브가 받은 때가 `fetched_at`에 있다

#### Scenario: 간격 전

- **GIVEN** 원격을 방금 읽었다
- **WHEN** 15초가 지나기 전에 리더가 읽을 원격을 고른다
- **THEN** 그 원격은 고르지 않는다

#### Scenario: 10초 안에 다 읽지 못했다

- **WHEN** 원격이 10초 안에 답을 마치지 않는다
- **THEN** 그 시도는 실패이고 칸의 `error`는 `cannot reach the remote cluster: timed out collecting the status`다

#### Scenario: 잘못된 설정

- **WHEN** 노드 설정에 `summary_interval = "0s"`나 `cache_mib = -1`을 적는다
- **THEN** 설정을 읽지 못한다

#### Scenario: 읽을 때를 보는 간격

- **GIVEN** 간격이 기본값이고 앞 바퀴의 읽기가 모두 끝났다
- **WHEN** 원격을 읽은 지 15초가 지났다
- **THEN** 리더는 `tick`(노드 설정 `[remotes]`, 기본 5초)마다 읽을 원격을 고르므로 다음 읽기는 15초에서 20초 사이에 시작한다

### Requirement: 원격을 등록하거나 고치거나 새로 읽으면 간격을 기다리지 않고 읽는다

API는 원격을 등록하거나 고치거나 `POST /remotes/{key}/actions/refresh`를 받으면 간격과 물러섬을 기다리지 않고 요청을 받은 노드에서 그 원격의 기능·요약·
인벤토리를 한 번 읽어 그 노드의 캐시에 넣은 뒤 답해야 한다(SHALL).

#### Scenario: 리더에 등록했다

- **WHEN** 리더인 노드에 `POST /remotes`로 닿는 원격 `dr`을 등록하고 201을 받은 뒤 같은 노드에 `GET /fleet`을 부른다
- **THEN** `dr`은 다음 수집을 기다리지 않고 `fresh`이고 `summary`가 있다

#### Scenario: 리더가 아닌 노드로 고쳤다

- **GIVEN** 토큰을 거절당한 원격이 `unauthorized`이고 리더의 다음 시도가 2분 뒤다
- **WHEN** 리더가 아닌 노드에 맞는 토큰으로 `PUT /remotes/{key}`를 보낸다
- **THEN** 그 답의 원격 상태는 곧 닿음으로 바뀌지만, `GET /fleet`은 리더가 다음에 읽을 때까지(최대 2분) `unauthorized`다

#### Scenario: 바뀐 것이 없다

- **WHEN** 저장된 것과 같은 내용으로 `PUT /remotes/{key}`를 보낸다
- **THEN** 원격을 읽지 않고 저장된 원격을 돌려준다

### Requirement: 원격의 인벤토리는 판이 바뀌었거나 5분이 지났을 때만 읽는다

허브의 리더는 원격 요약의 `inventory_etag`가 가진 판과 다르거나 인벤토리를 확인한 지 5분이 지났을 때만, 가진 판을 `If-None-Match`로 실어
원격의 `GET /fleet/inventory`를 읽어야 한다(SHALL).

#### Scenario: 판이 그대로다

- **GIVEN** 원격 `sim`의 인벤토리를 받았고 5분이 지나지 않았다
- **WHEN** 다음 요약의 `inventory_etag`가 같다
- **THEN** 인벤토리를 읽지 않는다

#### Scenario: 5분이 지났다

- **WHEN** 판이 그대로인 채 5분이 지난다
- **THEN** 조건부로 읽어 304를 받고 가진 줄을 그대로 쓴다

#### Scenario: 판이 바뀌었다

- **WHEN** 원격의 판이 바뀐다
- **THEN** 다음 수집에서 gzip으로 본문을 다시 받는다

### Requirement: 기능을 모르는 옛 원격은 목록에서 일부만 모은다

허브의 리더는 원격의 `GET /cluster/features`를 처음과 1시간마다 읽어 `fleet-view`가 없거나 그 끝점이 404이면, 30초마다(노드 설정 `[remotes]`의
`interval`) 원격의 `/cluster`·`/nodes`·`/vms`를 읽어 숫자와 노드·VM 줄만 채우고 그 원격을 `limited`로 보여야 한다(SHALL).

#### Scenario: 옛 원격

- **GIVEN** `fleet-view`를 알리지 않고 VM이 셋인 원격 `old`를 등록했다
- **WHEN** 리더가 읽은 뒤 `GET /fleet`을 부른다
- **THEN** `old`의 `state`는 `limited`이고 `summary.vms.total`은 3이다
- **AND** 네트워크·풀 줄은 없고 `summary.alerts`는 모두 0, `summary.ha.state`는 `other`다

#### Scenario: VM이 2,000대를 넘는다

- **WHEN** 옛 원격의 VM이 2,001대다
- **THEN** 이름 차례로 2,000대만 담고 `inventory_truncated`가 `true`이며 `summary.vms.total`도 2000이다

#### Scenario: 원격을 올렸다

- **GIVEN** `limited`이던 원격이 `fleet-view`를 아는 판으로 올라갔다
- **WHEN** 리더가 기능을 다시 읽는 때(마지막으로 읽은 지 1시간)가 된다
- **THEN** 그때부터 요약과 인벤토리로 읽어 `fresh`가 된다

### Requirement: 신선함은 마지막 시도와 받은 지로 정한다

허브는 원격의 마지막 시도가 401·403이면 `unauthorized`, 그 밖의 까닭으로 실패했으면 `unreachable`, 성공했고 허브가 받은 지 간격의 두 배
안이면 `fresh`(옛 원격은 `limited`), 성공했지만 그보다 오래됐거나 아직 시도한 적이 없으면 `stale`로 보이며, 실패해도 마지막으로 받은 값을 지우지
않아야 한다(SHALL).

#### Scenario: 원격이 꺼졌다가 돌아온다

- **GIVEN** 원격 `sim`이 `fresh`다
- **WHEN** 원격이 503으로 답하기 시작한다
- **THEN** 다음 시도 뒤 `state`는 `unreachable`이고 `summary`는 마지막 값 그대로이며 `error`에 `503`이 있다
- **AND** 원격이 다시 답하면 `fresh`가 된다

#### Scenario: 토큰을 거절한다

- **WHEN** 원격이 403으로 답한다
- **THEN** `state`는 `unauthorized`이고 `error`에 `403`이 있다

#### Scenario: 오래된 값

- **GIVEN** 간격이 기본값이고 마지막 시도가 성공이다
- **WHEN** 요약을 받은 지 31초가 지났다(옛 원격이면 61초)
- **THEN** `state`는 `stale`이다

#### Scenario: 아직 받은 적이 없다

- **WHEN** 등록한 원격을 리더가 아직 한 번도 읽으려 하지 않았다
- **THEN** `state`는 `stale`이고 `summary`와 `fetched_at`이 없으며 `name`은 원격 이름이다

#### Scenario: 인벤토리 읽기만 실패했다

- **GIVEN** 원격이 `fresh`다
- **WHEN** 다음 시도에서 요약은 받았으나 이어 읽은 인벤토리가 500으로 실패한다
- **THEN** 그 시도 전체가 실패라 `state`는 `unreachable`이고, 방금 받은 요약을 쓰지 않아 `summary`와 `fetched_at`은 앞의 값이다

### Requirement: 실패한 원격은 간격을 늘려 다시 읽는다

허브의 리더는 원격 읽기가 잇달아 실패하면 다음 시도까지의 기다림을 `summary_interval`에서 시작해 두 배씩 늘리고 2분을 넘기지 않아야
한다(SHALL).

#### Scenario: 잇단 실패

- **WHEN** 기본 설정에서 원격 읽기가 첫 번째, 두 번째로 실패한다
- **THEN** 다음 시도는 15초, 30초 뒤이고 실패가 이어지면 120초에서 멈춘다

#### Scenario: 되살아났다

- **WHEN** 실패하던 원격을 읽는 데 성공한다
- **THEN** 다음 시도는 다시 15초 뒤(옛 원격이면 30초 뒤)다

### Requirement: 낮은 판의 노드가 있는 허브는 원격을 모으지 않는다

허브의 리더는 자기보다 낮은 판이거나 판을 적지 않은 노드가 클러스터에 하나라도 있으면 원격을 읽지 않아야 한다(SHALL).

#### Scenario: 허브의 롤링 업그레이드

- **GIVEN** 새 판으로 다시 뜬 노드가 리더이고 옛 판의 노드가 남았으며 모든 노드가 `fleet-view`를 알린다
- **WHEN** `GET /fleet`을 부른다
- **THEN** 200이고 원격들은 `summary` 없이 `stale`이다(캐시 파일도 읽지 않는다)
- **AND** 모든 노드가 리더의 판 이상이 되면 파일을 읽고 원격을 모으기 시작한다

#### Scenario: 리더가 아직 옛 판이다

- **GIVEN** 리더는 옛 판이고 다른 노드가 새 판이다
- **WHEN** 수집할 때가 된다
- **THEN** 리더는 원격을 그대로 모은다

### Requirement: 캐시 상한을 넘으면 큰 인벤토리부터 버린다

허브의 리더는 모은 값의 어림 크기가 `cache_mib`(노드 설정 `[fleet]`, 기본 128)를 넘으면 상한 안에 들 때까지 인벤토리가 큰 원격부터 인벤토리만
버리고 요약은 남겨야 한다(SHALL).

#### Scenario: 큰 원격과 작은 원격

- **GIVEN** 줄이 1개인 원격 `s`와 100개인 원격 `b`의 합이 상한을 넘는다
- **WHEN** 리더가 상한을 맞춘다
- **THEN** `b`의 인벤토리만 버리고 `b`의 칸은 `summary`가 남은 채 `inventory_truncated`가 `true`다
- **AND** 찾기는 `b`를 까닭 `truncated`로 `incomplete`에 담는다

#### Scenario: 버린 뒤 판이 그대로다

- **WHEN** `b`의 요약 판이 바뀌지 않은 채 다음 간격이 온다
- **THEN** `b`의 인벤토리를 다시 받지 않는다

### Requirement: 리더는 모은 값을 자기 노드의 파일에 남기고 다시 읽는다

허브의 리더는 모은 값을 1분마다와 멈출 때 `{data_dir}/fleet-cache.json`(0600)에 쓰고, 노드가 리더가 되면 자기 노드의 그 파일에서 지금 등록된
원격의 칸을 읽어 시작해야 한다(SHALL).

#### Scenario: 다시 읽는다

- **GIVEN** 파일에 원격 `kept`와 그 뒤 지운 원격 `gone`의 칸이 있다
- **WHEN** 그 노드가 리더가 되어 파일을 읽는다
- **THEN** `kept`의 요약·인벤토리·판이 살아나고 `gone`은 버린다

#### Scenario: 읽을 수 없는 파일

- **WHEN** 파일의 `version`이 1이 아니거나 JSON이 깨졌거나 파일이 없다
- **THEN** 아무 칸도 읽지 않고 빈 채로 시작해 원격을 읽는다

#### Scenario: 리더를 한 적이 없는 노드

- **WHEN** 파일이 없는 노드가 새 리더가 된다
- **THEN** 원격들은 첫 수집이 끝날 때까지 `summary` 없이 `stale`이다

### Requirement: 리더가 아닌 노드는 원격의 값을 리더에 묻는다

API는 리더가 아닌 노드로 들어온 허브 쪽 요청에서 원격의 몫을 리더에 물어 같은 물음의 답을 5초 동안 다시 쓰고, 5초 안에 답을 받지 못하면 503
`fleet_unavailable`로 답해야 한다(SHALL).

#### Scenario: 리더가 아닌 노드에 묻는다

- **GIVEN** 노드 둘인 허브에 노드 2대·VM 4대인 원격 `far`를 등록했다
- **WHEN** 리더가 아닌 노드에 `GET /fleet`, `GET /fleet/search?q=far-vm-0000`, `GET /fleet/clusters/far?kind=node`를 부른다
- **THEN** 허브 자신의 칸은 그 노드가 셈하고, `far`는 `inventory_rows`가 6, 찾기는 4줄, 노드 쪽의 `total`은 2다

#### Scenario: 리더에 닿지 않는다

- **GIVEN** 원격이 하나 이상 등록돼 있다
- **WHEN** 리더가 없거나 리더가 답하지 않는 동안 리더가 아닌 노드에 `GET /fleet`을 부른다
- **THEN** 503 `fleet_unavailable`이다

#### Scenario: 원격이 없다

- **GIVEN** 등록한 원격이 없다
- **WHEN** 같은 때 `GET /fleet`을 부른다
- **THEN** 리더에 묻지 않고 허브 자신만 담아 200으로 답한다

#### Scenario: 허브 자신만 고른다

- **GIVEN** 원격이 등록돼 있고 리더에 닿지 않는다
- **WHEN** 허브 `test`에 `GET /fleet/clusters/test`와 `GET /fleet/search?q=web&cluster=test`를 부른다
- **THEN** 리더에 묻지 않고 둘 다 200이다

### Requirement: 목록은 허브 자신이 먼저이고 늘 최신이다

API는 `GET /fleet`의 `clusters`에 허브 자신을 맨 앞에 `fresh`로, 이어 등록한 원격을 모두 원격 이름 차례로 담아야 한다(SHALL).

#### Scenario: 원격이 셋이다

- **GIVEN** 허브 `test`에 원격 `b`(클러스터 이름 `cluster-b`), 닿지 않는 `a`, 아직 읽지 못한 `new`를 등록했다
- **WHEN** `GET /fleet`을 부른다
- **THEN** 첫 칸은 `name`이 `test`, `state`가 `fresh`이고 `remote` 칸이 없다
- **AND** 이어 `a`(`unreachable`), `cluster-b`(`remote`는 `b`, `fresh`), `new`(`stale`) 차례다

### Requirement: 허브 자신의 줄만 사용자마다 거르고 원격의 줄은 토큰이 받은 그대로 준다

API는 허브 쪽 끝점의 답에 허브 자신의 VM·네트워크·풀은 부르는 주체가 볼 수 있는 것만 담고, 원격의 줄은 저장한 토큰이 원격에서 받은 것을 루트
`cluster.read`가 있는 모든 주체에게 똑같이 담아야 한다(SHALL).

#### Scenario: 허브 자신의 줄 수

- **WHEN** 일부 VM만 볼 수 있는 주체가 `GET /fleet`을 부른다
- **THEN** 허브 자신의 `inventory_rows`는 그 주체가 볼 수 있는 줄 수이고, 원격의 값은 원격 토큰이 받은 것 그대로다

#### Scenario: 폴더 하나만 보는 사용자의 찾기

- **GIVEN** 허브에서 루트 `cluster.read`와 폴더 `team`의 viewer만 받은 사용자가 있고, 허브의 `team` 밖과 원격 `b`에 이름이 `web`으로 시작하는 VM이 있다
- **WHEN** 그 사용자가 `GET /fleet/search?q=web`과 `GET /fleet/clusters/b?kind=vm`을 부른다
- **THEN** 허브의 `team` 밖 VM은 나오지 않고, `b`의 VM은 원격 토큰이 받은 줄이 모두 나온다

### Requirement: 클러스터 하나의 인벤토리를 쪽으로 나눠 준다

API는 `GET /fleet/clusters/{cluster}`에서 원격 이름이나 허브의 표시 이름(없으면 최초 이름)이 가리키는 클러스터의 칸과, `kind`로 거른 줄을 `offset`부터
`limit`개(기본 200, 1~1,000으로 묶음) 답해야 한다(SHALL).

#### Scenario: 가운데 쪽

- **GIVEN** 원격 `a`의 VM이 301대다
- **WHEN** `GET /fleet/clusters/a?kind=vm&offset=10&limit=5`를 부른다
- **THEN** 200이고 `total`은 301, `offset`은 10, `rows`는 5줄이다

#### Scenario: 닿지 않는 원격

- **WHEN** 마지막 시도가 실패한 원격 `down`을 부른다
- **THEN** 200이고 `cluster.state`는 `unreachable`이다

#### Scenario: 없는 이름과 모르는 종류

- **WHEN** `GET /fleet/clusters/nope`와 `GET /fleet/clusters/a?kind=router`를 부른다
- **THEN** 앞은 404 `not_found`, 뒤는 400 `invalid_request`다

### Requirement: 찾기는 모든 조건을 만족하는 줄만 고른다

API는 `GET /fleet/search`에서 `q`의 낱말(이름의 부분, `ip:`·`mac:`·`id:`의 앞부분, `label:열쇠[=값]`)과 `kind`·`cluster`·`state` 거르기를 모두
만족하는 줄을 허브 자신과 원격들의 인벤토리에서 골라야 한다(SHALL).

#### Scenario: 여러 낱말

- **WHEN** `q=ip:10.9.0.11 label:tier=web`으로 찾는다
- **THEN** 주소가 `10.9.0.11`로 시작하고 레이블 `tier`가 `web`인 줄만 나온다

#### Scenario: 낱말의 꼴

- **WHEN** `WEB`, `mac:52-54-00-00-00-0a`, `foo:bar`로 찾는다
- **THEN** 이름은 대소문자를 가리지 않고, MAC의 `-`는 `:`로 보며, 모르는 접두는 이름의 부분으로 찾는다

#### Scenario: 클러스터를 고른다

- **WHEN** `cluster=b`(원격 이름)로 찾는다
- **THEN** 원격 `b`의 줄만 나오고, 닿지 않는 다른 원격은 `incomplete`에 들지 않는다

#### Scenario: 잘못된 질의

- **WHEN** `q=ip:`처럼 값이 없는 접두를 적거나 `kind=router`로 찾는다
- **THEN** 400 `invalid_request`다

#### Scenario: 빈 낱말과 없는 클러스터

- **WHEN** `q` 없이 `kind=vm`으로, 이어 `cluster=nope`로 찾는다
- **THEN** 앞은 볼 수 있는 모든 VM 줄을 `limit`개까지 주고, 뒤는 404가 아니라 200에 빈 `items`다

#### Scenario: 허브 이름이 바뀌었다

- **WHEN** 허브의 표시 이름을 `east`로 바꾼 뒤 `cluster=east`로 찾는다
- **THEN** 다른 조건을 만족하는 허브의 줄이 포함되고 클러스터 이름은 `east`다

### Requirement: 찾은 줄은 이름이 잘 맞는 것부터 limit개까지다

API는 찾은 줄을 이름이 낱말과 같은 것, 낱말로 시작하는 것, 낱말이 가운데 든 것의 차례로, 같으면 클러스터 이름과 줄 이름 차례로 놓고 `limit`개(기본
200, 1~1,000으로 묶음)를 넘으면 뒤를 빼고 `truncated`를 `true`로 답해야 한다(SHALL).

#### Scenario: 맞음 차례

- **WHEN** `web`을 찾아 클러스터 `a`의 VM `web`과 `web-2`, 클러스터 `c`의 노드 `webnode`가 맞는다
- **THEN** `a`의 `web`, `a`의 `web-2`, `c`의 `webnode` 차례다

#### Scenario: limit을 넘는다

- **WHEN** VM이 다섯인 원격에 `limit=2`로 찾는다
- **THEN** 두 줄이고 `truncated`는 `true`다

#### Scenario: 범위 밖의 limit

- **WHEN** `limit`에 0이나 99999를 적는다
- **THEN** 거절하지 않고 1과 1000으로 본다

### Requirement: 온전하지 않은 원격을 찾기 답에 밝힌다

API는 찾은 원격 가운데 `fresh`가 아니거나 인벤토리가 잘린 원격을 `incomplete`에 원격 이름과 까닭(`stale`·`unreachable`·`limited`·`unauthorized`·
`truncated`)으로 담고, 그 원격의 가진 줄도 함께 찾아야 한다(SHALL).

#### Scenario: 닿지 않는 원격

- **GIVEN** 원격 `down`에 닿지 않는다
- **WHEN** 클러스터를 고르지 않고 찾는다
- **THEN** `incomplete`는 `[{"cluster": "down", "reason": "unreachable"}]`이고 다른 클러스터의 맞는 줄은 그대로 나온다

#### Scenario: 마지막 값이 있는 원격

- **GIVEN** 한 번 읽은 뒤 닿지 않게 된 원격에 VM `web`이 있었다
- **WHEN** `web`을 찾는다
- **THEN** 그 줄이 `cluster.state`가 `unreachable`인 채 나오고 그 원격은 `incomplete`에도 있다

### Requirement: 켜진 채 옮기는 VM은 한 줄로 보인다

API는 켜진 채 클러스터 사이로 옮기는 중인 VM의 줄이 두 클러스터에서 모두 질의에 맞으면 내보내는 클러스터의 줄 하나로 합치고 `moving_between`에 두
클러스터의 이름을 담아야 한다(SHALL).

#### Scenario: a에서 b로 옮기는 중

- **GIVEN** 클러스터 `ac`에는 상태가 `migrating`인 VM이, 클러스터 `bc`에는 같은 id의 `incoming`인 VM이 있다
- **WHEN** 그 VM의 id 앞부분으로 찾는다
- **THEN** 한 줄이고 `cluster.name`은 `ac`, `moving_between`은 `{"from": "ac", "to": "bc"}`다

#### Scenario: 한쪽 줄만 맞는다

- **GIVEN** 같은 상태다
- **WHEN** `state=incoming`이나 `cluster=b`(클러스터 `bc`의 원격 이름)로 찾는다
- **THEN** `bc`의 줄이 `moving_between` 없이 그대로 나온다

### Requirement: CLI는 허브의 클러스터와 노드를 표로 보인다

CLI의 `fleet` 묶음은 `fleet status`로 `GET /fleet`의 클러스터마다 한 행을, `fleet nodes`로 클러스터들(`--cluster`면 하나)의 노드마다 한 행을
보이고 모르는 값은 `-`로 적어야 한다(SHALL).

#### Scenario: 클러스터 표

- **GIVEN** 허브 `hub`에 노드 하나와 위트니스 하나가 있고, 원격 `dr`은 읽은 적 없이 오류가 `timed out`이다
- **WHEN** `orbivisorctl fleet status`를 실행한다
- **THEN** `hub` 행은 `REMOTE`가 `(this)`, `STATE`가 `fresh (5s)`처럼 받은 지와 함께, `NODES`가 위트니스를 뺀 `1/1`이다
- **AND** `dr` 행은 `STATE`가 `unreachable`이고 나머지 숫자가 `-`이며, 표 아래에 `dr: timed out`이 있다

#### Scenario: 부하를 모르는 노드

- **WHEN** 노드 칸에 `cpu_pct`와 `mem_used_mib`가 없다
- **THEN** `fleet nodes`의 그 행은 `CPU`가 `-`, `MEMORY`가 `-/1 GiB`처럼 전체만 적는다

#### Scenario: 클러스터 하나의 노드

- **WHEN** `orbivisorctl fleet nodes --cluster dr`을 실행한다
- **THEN** `GET /fleet/clusters/dr`을 불러 그 클러스터의 노드만 보인다

#### Scenario: JSON 출력

- **WHEN** `-o json`으로 `fleet status`, `fleet nodes`, `fleet nodes --cluster dr`을 실행한다
- **THEN** 앞의 둘은 `GET /fleet`의 답을 그대로 내고, 뒤는 그 클러스터의 칸을 `{"clusters": [...]}`로 감싸 같은 꼴로 낸다

### Requirement: CLI 찾기는 결과의 온전함을 함께 알린다

CLI는 `fleet search`의 낱말들을 빈칸으로 이어 `GET /fleet/search`에 보내고, 표 아래에 온전하지 않은 클러스터와 줄이 잘렸다는 것을 적어야
한다(SHALL).

#### Scenario: 찾기 결과

- **WHEN** `orbivisorctl fleet search web ip:10. --kind vm --limit 5`를 실행한다
- **THEN** 질의는 `q=web ip:10.`, `kind=vm`, `limit=5`이고 표의 열은 `CLUSTER KIND NAME STATE NODE IPS GPU NOTE`다
- **AND** 옮기는 중인 줄의 `NOTE`는 `moving a-site -> b-site`다

#### Scenario: 온전하지 않은 답

- **WHEN** 답에 닿지 않는 `down`이 `incomplete`로 있고 `truncated`가 `true`다
- **THEN** 표 아래에 `incomplete: down (unreachable)`과 `more rows match; narrow the query or raise --limit`을 적는다

### Requirement: 웹 개요는 클러스터마다 카드로 신선함과 함께 보인다

웹의 `/fleet` 화면은 `GET /fleet`을 15초마다 다시 읽어 전체 합과 클러스터마다의 카드(신선함·숫자·마지막 오류)를 보여야 한다(SHALL).

#### Scenario: 오래되거나 닿지 않는 원격

- **GIVEN** `lab`은 5분 전 값이 `stale`이고 `old`는 받은 값 없이 `connection refused`로 `unreachable`이다
- **WHEN** 개요를 연다
- **THEN** `lab`의 카드는 오래됨 표시와 받은 때(5분 전)를, `old`의 카드는 닿지 않음 표시와 오류, 아직 받지 못했다는 글을 보인다
- **AND** 전체 합은 요약이 있는 클러스터의 노드·VM·경보만 더한다

#### Scenario: 허브의 리더에 닿지 않는다

- **GIVEN** 개요가 값을 한 번 받았다
- **WHEN** 다시 읽기가 503 `fleet_unavailable`로 실패한다
- **THEN** 마지막으로 받은 카드를 남긴 채 허브 리더에 닿지 않는다는 띠를 보인다

#### Scenario: 허브가 업그레이드 중이다

- **WHEN** `GET /fleet`이 409 `cluster_upgrading`이다
- **THEN** 카드 대신 이 클러스터의 노드가 모두 새 판이 되면 열린다는 글을 보인다

#### Scenario: 원격이 없다

- **WHEN** 등록한 원격이 없다
- **THEN** 허브의 카드와 원격이 없다는 안내를 보이고, 원격을 더하는 단추는 관리자에게만 있다

#### Scenario: 카드의 안내

- **WHEN** `limited`인 원격, 요약의 `upgrading`이 `true`인 클러스터, `inventory_truncated`가 `true`인 원격이 있다
- **THEN** 카드에 차례로 이 클러스터를 올리라는 안내, 업그레이드 중 표시, 인벤토리가 일부만 있다는 글이 있다

#### Scenario: 카드에서 들어간다

- **WHEN** 원격 `dr`의 카드 이름이나 들어가기 단추를 누른다
- **THEN** `/fleet/c/dr`로 가고, 허브 자신의 카드는 `/`로 간다

#### Scenario: 이 화면을 모르는 옛 서버

- **WHEN** `GET /fleet`이 404다
- **THEN** 카드 대신 서버가 이 화면을 아직 모른다는 글을 보인다

### Requirement: 웹 개요는 풀어야 하는 옮기기를 띠로 알린다

웹의 `/fleet` 화면은 이 클러스터가 내보내다 `in-doubt`로 남은 옮기기가 `GET /fleet/moves`에 있으면 그 수와 `/fleet/moves`로 가는 링크를 카드 위의
띠로 보여야 한다(SHALL).

#### Scenario: 하나가 남았다

- **GIVEN** 옮기기 목록에 내보내는 `in-doubt` 줄 하나와 `copying`인 줄, 받는 줄이 있다
- **WHEN** 개요를 연다
- **THEN** 띠에 옮기기 1개가 확정되지 않았다는 글과 `/fleet/moves` 링크가 있다

#### Scenario: 풀 것이 없다

- **WHEN** 내보내는 `in-doubt` 줄이 없거나 옮기기 목록을 받지 못했다
- **THEN** 띠를 보이지 않고 나머지 화면은 그대로다

### Requirement: 노드 칸은 노드의 상태를 색으로 보이고 4,096개까지만 그린다

웹 개요는 노드마다 칸 하나를 오프라인, 유지보수, 위험 경보, 주의 경보나 CPU·메모리 사용률 90% 이상, 정상의 차례로 먼저 맞는 상태로 칠하고,
모든 클러스터의 노드를 합쳐 4,096개를 넘으면 칸을 그리지 않아야 한다(SHALL).

#### Scenario: 여러 상태가 겹친다

- **WHEN** 오프라인이면서 유지보수인 노드, 유지보수이면서 위험 경보가 있는 노드, CPU가 95%인 노드가 있다
- **THEN** 차례로 오프라인, 유지보수, 주의로 칠한다

#### Scenario: 칸을 누른다

- **WHEN** 원격 `dr`의 노드 `dr-n1`의 칸을 누른다
- **THEN** `/fleet/c/dr/nodes/dr-n1`로 가고, 허브 자신의 노드 칸은 `/nodes/<이름>`으로 간다

#### Scenario: 상한을 넘는다

- **GIVEN** 노드가 64대인 클러스터가 65개다
- **WHEN** 개요를 연다
- **THEN** 4,160개라 상한 4,096을 넘었다는 글과 카드만 보이고 노드 칸은 없다

#### Scenario: 휴대폰 너비

- **WHEN** 휴대폰 너비에서 개요를 연다
- **THEN** 노드 칸을 접어 두고 단추를 누르면 편다

### Requirement: 웹 찾기는 조건을 주소에 두고 맞는 화면으로 잇는다

웹의 `/fleet/search` 화면은 낱말·종류·클러스터를 주소의 `q`·`kind`·`cluster`에 두고 그 조건으로 찾아, 줄마다 그 클러스터의 화면으로 가는 링크와
온전하지 않은 클러스터를 보여야 한다(SHALL).

#### Scenario: 원격의 VM

- **WHEN** `web ip:10.0.`을 넣어 원격 `b`의 VM `web-1`이 맞는다
- **THEN** 주소에 `q`가 남고 그 줄의 링크는 `/fleet/c/b/vms/web-1`이다
- **AND** `incomplete`에 `lab`이 있으면 결과가 온전하지 않을 수 있다는 띠에 `lab`과 까닭을 적는다

#### Scenario: 빈 질의

- **WHEN** 찾을 것을 넣지 않았다
- **THEN** 찾기 요청을 보내지 않고 이름이나 주소를 넣으라는 글을 보인다

#### Scenario: GPU 열

- **WHEN** 결과에 GPU 글이 있는 줄이 하나도 없다
- **THEN** 표에 GPU 열이 없고, 하나라도 있으면 열을 보인다

#### Scenario: 네트워크 줄과 옮기는 중인 줄

- **WHEN** 원격 `b`의 네트워크와 풀, `hub`에서 `Site B`로 옮기는 중인 VM이 맞고 답의 `truncated`가 `true`다
- **THEN** 네트워크와 풀의 링크는 그 이름의 화면이 아니라 목록 `/fleet/c/b/networks`와 `/fleet/c/b/storage-pools`다
- **AND** VM 줄에는 `hub → Site B`로 옮기는 중이라는 표시가, 표 아래에는 앞의 몇 줄만 보인다는 글이 있다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| fleet 끝점은 루트의 읽기 권한을 요구한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/fleet.rs::inventory_follows_the_principal` `crates/orbivisor-api/tests/fleet.rs::hub_endpoints_need_cluster_read_every_node_and_a_remote_limit` | 시험 |
| 허브 쪽 끝점은 모든 노드가 기능을 알릴 때만 답한다 | `crates/orbivisor-api/src/fleet.rs::fleet_overview` `crates/orbivisor-api/src/fleet.rs::fleet_cluster` `crates/orbivisor-api/src/fleet.rs::fleet_search` `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-api/tests/fleet.rs::hub_endpoints_need_cluster_read_every_node_and_a_remote_limit` | 시험 |
| 요약은 답하는 노드가 아는 클러스터 전체를 센다 | `crates/orbivisor-api/src/fleet.rs::local_summary` `crates/orbivisor-api/src/fleet.rs::cluster_part` `crates/orbivisor-api/src/fleet.rs::vm_counts` `crates/orbivisor-api/src/fleet.rs::node_tiles` `crates/orbivisor-api/src/fleet.rs::ha_part` `crates/orbivisor-api/src/fleet.rs::firing` `crates/orbivisor-types/src/cluster.rs::shown_name` `crates/orbivisor-api/src/cluster.rs::shared_features` `crates/orbivisor-api/src/cluster.rs::rollback_features` | `crates/orbivisor-api/tests/fleet.rs::summary_and_inventory_describe_the_cluster` `crates/orbivisor-api/tests/fleet.rs::inventory_follows_the_principal` | 시험 |
| 인벤토리는 노드와 볼 수 있는 VM·네트워크·풀의 줄이다 | `crates/orbivisor-api/src/inventory.rs::fleet_rows` `crates/orbivisor-api/src/inventory.rs::entry_of` `crates/orbivisor-api/src/inventory.rs::node_gpu_text` `crates/orbivisor-api/src/inventory.rs::vm_gpu_text` | `crates/orbivisor-api/src/inventory.rs::fleet_rows_from_the_table` `crates/orbivisor-api/src/inventory.rs::fleet_rows_carry_gpu_text` `crates/orbivisor-api/tests/fleet.rs::inventory_follows_the_principal` | 시험 |
| 인벤토리의 판이 그대로면 본문을 보내지 않는다 | `crates/orbivisor-api/src/fleet.rs::fleet_inventory` `crates/orbivisor-api/src/fleet.rs::not_modified` `crates/orbivisor-api/src/fleet.rs::accepts_gzip` `crates/orbivisor-api/src/inventory.rs::rows_etag` | `crates/orbivisor-api/tests/fleet.rs::inventory_answers_304_until_rows_change` `crates/orbivisor-api/tests/fleet.rs::inventories_are_gzipped_on_request` `crates/orbivisor-api/src/inventory.rs::fleet_etag_follows_rows_only` | 시험 |
| 인벤토리는 20,000줄과 8 MiB에서 자른다 | `crates/orbivisor-api/src/inventory.rs::fleet_inventory` `crates/orbivisor-api/src/inventory.rs::cap_rows` `crates/orbivisor-types/src/fleet.rs::INVENTORY_MAX_ROWS` | `crates/orbivisor-api/src/inventory.rs::fleet_rows_are_capped` | 시험 |
| 허브의 리더가 원격마다 요약을 간격대로 모은다 | `crates/orbivisor-api/src/fleet_collector.rs::tick` `crates/orbivisor-api/src/fleet_collector.rs::poll_remote` `crates/orbivisor-api/src/fleet_collector.rs::run` `crates/orbivisor-api/src/fleet_collector.rs::RemotePollerConfig` `crates/orbivisord/src/config.rs::FleetSection` `crates/orbivisord/src/config.rs::RemotesSection` | `crates/orbivisor-api/tests/fleet.rs::the_hub_collects_remotes_with_freshness` `crates/orbivisor-api/src/fleet_collector.rs::inventories_and_features_are_read_only_when_due` `crates/orbivisord/src/config.rs::fleet_section_defaults_and_overrides` `crates/orbivisord/src/config.rs::remotes_section_defaults_and_overrides` | 시험 |
| 원격을 등록하거나 고치거나 새로 읽으면 간격을 기다리지 않고 읽는다 | `crates/orbivisor-api/src/remotes.rs::refresh` `crates/orbivisor-api/src/remotes.rs::create_remote` `crates/orbivisor-api/src/remotes.rs::update_remote` `crates/orbivisor-api/src/remotes.rs::refresh_remote` `crates/orbivisor-api/src/fleet_collector.rs::apply` | — | 코드 |
| 원격의 인벤토리는 판이 바뀌었거나 5분이 지났을 때만 읽는다 | `crates/orbivisor-api/src/fleet_collector.rs::poll` `crates/orbivisor-api/src/fleet_collector.rs::due` `crates/orbivisor-api/src/remote_client.rs::get_conditional` | `crates/orbivisor-api/src/fleet_collector.rs::inventories_and_features_are_read_only_when_due` `crates/orbivisor-api/tests/fleet.rs::the_hub_collects_remotes_with_freshness` | 시험 |
| 기능을 모르는 옛 원격은 목록에서 일부만 모은다 | `crates/orbivisor-api/src/fleet_collector.rs::poll` `crates/orbivisor-api/src/fleet_collector.rs::limited` `crates/orbivisor-api/src/fleet_collector.rs::limited_summary` | `crates/orbivisor-api/tests/fleet.rs::the_hub_collects_remotes_with_freshness` `crates/orbivisor-api/src/fleet_collector.rs::limited_remotes_are_summarized_from_their_lists` | 시험 |
| 신선함은 마지막 시도와 받은 지로 정한다 | `crates/orbivisor-api/src/fleet_collector.rs::freshness` `crates/orbivisor-api/src/fleet_collector.rs::failed` `crates/orbivisor-api/src/fleet_collector.rs::apply` `crates/orbivisor-api/src/fleet_collector.rs::view` | `crates/orbivisor-api/src/fleet_collector.rs::freshness_follows_the_last_attempt_and_age` `crates/orbivisor-api/tests/fleet.rs::the_hub_collects_remotes_with_freshness` `crates/orbivisor-api/src/fleet_collector.rs::leader_reads_overview_pages_and_search` | 시험 |
| 실패한 원격은 간격을 늘려 다시 읽는다 | `crates/orbivisor-api/src/fleet_collector.rs::apply` | `crates/orbivisor-api/src/fleet_collector.rs::freshness_follows_the_last_attempt_and_age` | 시험 |
| 낮은 판의 노드가 있는 허브는 원격을 모으지 않는다 | `crates/orbivisor-api/src/fleet_collector.rs::tick` `crates/orbivisor-api/src/cluster.rs::require_current` | — | 코드 |
| 캐시 상한을 넘으면 큰 인벤토리부터 버린다 | `crates/orbivisor-api/src/fleet_collector.rs::enforce_cap` `crates/orbivisor-api/src/fleet_collector.rs::entry_bytes` `crates/orbivisor-api/src/fleet_collector.rs::incomplete_reason` | `crates/orbivisor-api/src/fleet_collector.rs::the_cap_drops_the_largest_inventories_first` | 시험 |
| 리더는 모은 값을 자기 노드의 파일에 남기고 다시 읽는다 | `crates/orbivisor-api/src/fleet_collector.rs::write_file` `crates/orbivisor-api/src/fleet_collector.rs::load_file` `crates/orbivisor-api/src/fleet_collector.rs::tick` `crates/orbivisor-api/src/fleet_collector.rs::run` | `crates/orbivisor-api/src/fleet_collector.rs::the_cache_file_round_trips_and_unknown_versions_are_ignored` `crates/orbivisor-api/tests/fleet.rs::the_hub_collects_remotes_with_freshness` | 시험 |
| 리더가 아닌 노드는 원격의 값을 리더에 묻는다 | `crates/orbivisor-api/src/fleet.rs::remote_part` `crates/orbivisor-api/src/fleet_collector.rs::cached_read` `crates/orbivisor-peer/src/client.rs::read_fleet` `crates/orbivisor-api/src/fleet_collector.rs::FleetCacheSource` | `crates/orbivisor-api/tests/two_nodes.rs::a_follower_reads_the_fleet_from_the_leader` `crates/orbivisor-api/src/fleet_collector.rs::read_replies_are_cached_for_five_seconds` | 시험 |
| 목록은 허브 자신이 먼저이고 늘 최신이다 | `crates/orbivisor-api/src/fleet.rs::fleet_overview` `crates/orbivisor-api/src/fleet.rs::local_cluster` `crates/orbivisor-api/src/fleet_collector.rs::overview` | `crates/orbivisor-api/tests/fleet.rs::the_hub_collects_remotes_with_freshness` `crates/orbivisor-api/src/fleet_collector.rs::leader_reads_overview_pages_and_search` | 시험 |
| 허브 자신의 줄만 사용자마다 거르고 원격의 줄은 토큰이 받은 그대로 준다 | `crates/orbivisor-api/src/fleet.rs::fleet_search` `crates/orbivisor-api/src/fleet.rs::fleet_cluster` `crates/orbivisor-api/src/fleet.rs::local_summary` `crates/orbivisor-api/src/fleet.rs::remote_part` `crates/orbivisor-peer/src/fleet.rs::ReadFleetRequest` | — | 코드 |
| 클러스터 하나의 인벤토리를 쪽으로 나눠 준다 | `crates/orbivisor-api/src/fleet.rs::fleet_cluster` `crates/orbivisor-api/src/fleet_collector.rs::page` `crates/orbivisor-api/src/fleet_collector.rs::page_of` `crates/orbivisor-types/src/cluster.rs::shown_name` | `crates/orbivisor-api/tests/fleet.rs::search_finds_rows_across_the_fleet` | 시험 |
| 찾기는 모든 조건을 만족하는 줄만 고른다 | `crates/orbivisor-api/src/fleet.rs::fleet_search` `crates/orbivisor-api/src/fleet_search.rs::parse` `crates/orbivisor-api/src/fleet_search.rs::score` `crates/orbivisor-api/src/fleet_search.rs::wants_cluster` `crates/orbivisor-types/src/cluster.rs::shown_name` | `crates/orbivisor-api/tests/fleet.rs::search_finds_rows_across_the_fleet` `crates/orbivisor-api/src/fleet_search.rs::queries_parse_prefixes_and_bounds` `crates/orbivisor-api/src/fleet_search.rs::rows_match_every_term_and_score_by_name` | 시험 |
| 찾은 줄은 이름이 잘 맞는 것부터 limit개까지다 | `crates/orbivisor-api/src/fleet_search.rs::rank` `crates/orbivisor-api/src/fleet_search.rs::finish` `crates/orbivisor-api/src/fleet_search.rs::parse` | `crates/orbivisor-api/src/fleet_search.rs::moving_vms_merge_into_one_line_and_rank` `crates/orbivisor-api/src/fleet_search.rs::queries_parse_prefixes_and_bounds` `crates/orbivisor-api/tests/fleet.rs::search_finds_rows_across_the_fleet` | 시험 |
| 온전하지 않은 원격을 찾기 답에 밝힌다 | `crates/orbivisor-api/src/fleet_collector.rs::search` `crates/orbivisor-api/src/fleet_collector.rs::incomplete_reason` | `crates/orbivisor-api/tests/fleet.rs::search_finds_rows_across_the_fleet` `crates/orbivisor-api/src/fleet_collector.rs::leader_reads_overview_pages_and_search` | 시험 |
| 켜진 채 옮기는 VM은 한 줄로 보인다 | `crates/orbivisor-api/src/fleet_search.rs::finish` `crates/orbivisor-api/src/fleet_search.rs::is_source` `crates/orbivisor-api/src/fleet_move.rs::start_fleet_migrate` | `crates/orbivisor-api/tests/fleet.rs::search_finds_rows_across_the_fleet` `crates/orbivisor-api/src/fleet_search.rs::moving_vms_merge_into_one_line_and_rank` | 시험 |
| CLI는 허브의 클러스터와 노드를 표로 보인다 | `crates/orbivisorctl/src/fleet.rs::fleet` `crates/orbivisorctl/src/fleet.rs::status_row` `crates/orbivisorctl/src/fleet.rs::node_rows` | `crates/orbivisorctl/src/fleet.rs::status_and_node_rows` `crates/orbivisorctl/src/fleet.rs::commands_call_the_hub_endpoints` | 시험 |
| CLI 찾기는 결과의 온전함을 함께 알린다 | `crates/orbivisorctl/src/fleet.rs::fleet` `crates/orbivisorctl/src/fleet.rs::hit_row` `crates/orbivisorctl/src/fleet.rs::search_notes` | `crates/orbivisorctl/src/fleet.rs::search_rows_and_notes` `crates/orbivisorctl/src/fleet.rs::commands_call_the_hub_endpoints` | 시험 |
| 웹 개요는 클러스터마다 카드로 신선함과 함께 보인다 | `web/src/fleet/FleetPage.tsx::FleetPage` `web/src/fleet/FleetPage.tsx::ClusterCard` `web/src/fleet/FleetPage.tsx::useFleet` `web/src/fleet/model.ts::fleetTotals` `web/src/fleet/model.ts::clusterHref` | `web/src/fleet/FleetPage.test.tsx` `web/src/fleet/model.test.ts` | 시험 (실기 미확인) |
| 웹 개요는 풀어야 하는 옮기기를 띠로 알린다 | `web/src/fleet/FleetPage.tsx::FleetPage` `web/src/fleet/MovesPage.tsx::useMoves` `web/src/fleet/model.ts::inDoubt` | `web/src/fleet/MovesPage.test.tsx` | 시험 (실기 미확인) |
| 노드 칸은 노드의 상태를 색으로 보이고 4,096개까지만 그린다 | `web/src/fleet/model.ts::tileState` `web/src/fleet/model.ts::tilesShown` `web/src/fleet/NodeTiles.tsx::NodeTiles` | `web/src/fleet/model.test.ts` `web/src/fleet/FleetPage.test.tsx` | 시험 (실기 미확인) |
| 웹 찾기는 조건을 주소에 두고 맞는 화면으로 잇는다 | `web/src/fleet/FleetSearchPage.tsx::FleetSearchPage` `web/src/fleet/model.ts::hitHref` | `web/src/fleet/FleetSearchPage.test.tsx` `web/src/fleet/model.test.ts` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-12-06-fleet-design.md`(§3~§7, §8.9, §12)와 계획 90 가운데 90-1(회원 쪽 끝점), 90-2(허브 수집·찾기·CLI),
  90-4(웹 개요·찾기), 90-9(개요의 띠), 90-10(실험실). 계획 94가 인벤토리 줄과 찾기에 GPU 글을 더했다. 안내서는 `docs/guide/fleet.md`의 "쓸 수 있는 때와
  권한", "한 화면으로 보기", "찾기", "설정", "한계"를 읽었다.
- **원격의 줄을 사용자마다 거르지 않는 것은 문서가 정한 것이다**: 설계 §12는 보기와 찾기를 `cluster.read`로 정하고 원격의 숫자와 VM 목록은 이미 viewer가 중계로 읽는다고 적었다.
  설계 §3.2와 `docs/guide/fleet.md` "한계"는 원격 쪽 신원이 토큰 주인 하나이고 허브 사용자마다 원격 권한을 나눌 수 없다고 적었다. 보일 것을 줄이려면 원격이 토큰
  주인의 권한을 줄인다.
- **실기 미확인의 근거**(2건):
  - 웹 개요(카드, 노드 칸, 풀어야 하는 옮기기의 띠): 계획 90의 90-10 "하지 않은 것"이 "웹 화면(개요·들어가기 watch·콘솔 중계 — 브라우저 없음)"이라고 적었다. 세 요구사항에 붙였다.
    웹 찾기 화면은 그 글에 이름이 없어 붙이지 않았다(찾기는 CLI로 확인했다고 적었다).
  - 많은 원격의 규모(수집기 CPU·메모리): 같은 "한계"와 90-10이 확인하지 않았다고 적었다. 캐시 상한에서 버리는 동작을 이름으로 말한 글은 아니어서 요구사항에는 붙이지 않았다.
- **문서와 코드의 차이**:
  - `docs/guide/fleet.md` 한 화면으로 보기 — 리더가 바뀌어도 빈 화면이 되지 않게 파일에 쓰고 새 리더는 그것으로 시작한다 — 파일은 리더였던 노드의
    `data_dir`에만 있다. 리더를 한 적이 없는 노드가 리더가 되면 첫 수집까지 원격의 값이 비고, 오래전에 리더였던 노드는 그때의 값으로 시작한다.
    `crates/orbivisor-api/src/fleet_collector.rs::tick`
  - `crates/orbivisor-types/src/node.rs`의 `FLEET_VIEW` 주석 — 수집도 모든 노드가 `fleet-view`를 알릴 때만 한다 — 수집은 기능이 아니라 노드의 판을 보고,
    리더보다 낮은 판의 노드가 있으면 멈춘다. `crates/orbivisor-api/src/cluster.rs::require_current`
  - `docs/guide/fleet.md` 한 화면으로 보기 — 오래된 값은 회색으로 보인다 — 웹의 신선함 표시는 `stale`을 주의 색으로, 카드 테두리를 점선으로 그린다.
    `web/src/fleet/model.ts::FRESH_TONE`
  - 설계 §5.1 — `inventory_etag`는 종류마다 마지막으로 바뀐 Raft revision의 해시다 — 주체에게 보이는 줄의 내용으로 셈한다(90-1이 바꾼 까닭을 적었다).
    `crates/orbivisor-api/src/inventory.rs::rows_etag`
  - `docs/guide/fleet.md` 쓸 수 있는 때와 권한 — 보기와 찾기에서 볼 수 없는 VM은 빠진다 — 허브 자신의 VM에만 맞다. 원격의 VM은 사용자마다 거르지 않는다.
    `crates/orbivisor-api/src/fleet.rs::fleet_search`
  - `docs/guide/fleet.md` 설정 — 원격 연결의 간격·시간 제한은 `[remotes]`다 — `[remotes]`에는 `interval`과 `tick`뿐이고, 수집의 시간 제한은 10초로 고정이며 `interval`은 옛
    원격에만 쓴다. `crates/orbivisord/src/config.rs::RemotesSection`
  - 설계 §5.1 — 폴더 범위 토큰을 주면 허브는 그 폴더만 본다 — 대상이 폴더뿐인 범위 토큰은 루트 `cluster.read`가 없어 403이고 원격이 `unauthorized`가 된다. 그 폴더만 보이려면
    아래로 내려가지 않는 루트 `cluster.read`와 폴더의 viewer를 함께 준다. `crates/orbivisor-api/src/authz_routes.rs::ROUTES`
- **`ip:` 찾기의 범위**: 인벤토리의 VM 주소는 NIC에 적힌 것뿐이라 게스트 안에서만 정한 주소로는 찾지 못한다. 설계 §5.1은 게스트 에이전트의 주소를 표가 이미 든 때만 넣는다고
  했고 90-1이 표에 없어 넣지 않았다고 적었다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 요약은 답하는 노드가 아는 클러스터 전체를 센다: 첫 두 시나리오를 뺀 모두(리더가 아닌 노드, HA 둘, 판이 섞인 클러스터, 노드 칸의 셈).
  - 인벤토리는 노드와 볼 수 있는 VM·네트워크·풀의 줄이다: "상태와 폴더"의 `maintenance`·`unknown`·`template`(폴더 경로는 `summary_and_inventory_describe_the_cluster`가 본다).
  - 인벤토리는 20,000줄과 8 MiB에서 자른다: 시험은 작은 상한으로 자르는 함수만 본다. 판을 자르기 전에 셈하는 것도 코드로만 확인했다.
  - 허브의 리더가 원격마다 요약을 간격대로 모은다: 리더만 모으는 것, 동시 8개, "10초 안에 다 읽지 못했다", "읽을 때를 보는 간격"(시험은 `tick`의 기본값만 본다).
  - 기능을 모르는 옛 원격은 목록에서 일부만 모은다: 네트워크·풀 줄과 경보·HA의 값, 기능 끝점의 404, "원격을 올렸다".
  - 신선함은 마지막 시도와 받은 지로 정한다: "인벤토리 읽기만 실패했다"(90-2가 의도로 적었다).
  - 리더는 모은 값을 자기 노드의 파일에 남기고 다시 읽는다: 멈출 때의 쓰기, 리더가 될 때 읽는 것(시험은 읽는 함수만 본다), "리더를 한 적이 없는 노드".
  - 리더가 아닌 노드는 원격의 값을 리더에 묻는다: "리더에 닿지 않는다", 원격이 없을 때 리더에 묻지 않는 것, "허브 자신만 고른다".
  - 클러스터 하나의 인벤토리를 쪽으로 나눠 준다: `limit`의 기본값과 묶음, 404·400의 오류 코드(시험은 상태만 본다).
  - 찾기는 모든 조건을 만족하는 줄만 고른다: "빈 낱말과 없는 클러스터"(단위 시험은 빈 낱말이 모든 줄에 맞는 것만 본다).
  - 온전하지 않은 원격을 찾기 답에 밝힌다: "마지막 값이 있는 원격".
  - 켜진 채 옮기는 VM은 한 줄로 보인다: "한쪽 줄만 맞는다", 그리고 상태 `migrating`만으로 내보내는 쪽을 가리는 것(시험의 줄은 서버가 채우지 않는 `moving`을 함께 담는다).
  - CLI는 허브의 클러스터와 노드를 표로 보인다: "클러스터 하나의 노드"가 부르는 경로, "JSON 출력".
  - 웹 개요는 클러스터마다 카드로 신선함과 함께 보인다: 15초 간격, "허브의 리더에 닿지 않는다", "카드의 안내"의 업그레이드 중과 인벤토리 일부.
  - 웹 개요는 풀어야 하는 옮기기를 띠로 알린다: "풀 것이 없다".
  - 웹 찾기는 조건을 주소에 두고 맞는 화면으로 잇는다: 빈 질의에 요청을 보내지 않는 것, 네트워크 줄의 링크, 잘렸다는 글.
  - “롤백 중 공통 기능을 제한한다”의 응답 목록은 코드로 확인했다.
- **다루지 않는 것**:
  - 원격 클러스터의 화면에 들어가기(`/fleet/c/*`: 중계 위에서 여는 화면과 열지 않는 화면, 원격마다 따로 두는 값, 허브 관리자가 아닐 때의 읽기
    전용) — `fleet-remote-screens`
  - 원격의 등록·고치기·지우기의 검사와 오류, 64개 상한(409 `remote_limit`), 토큰과 그 기한·자동 교체, 원격 상태(`status`)의 기록, `remote list`의 신선함 열, 화면
    `/fleet/connections`·`/remotes` — `remotes`
  - 중계의 허용 경로와 watch·콘솔 WebSocket 중계(권한, 원격마다 32개 상한, 감사 `remote.console`) — `remote-proxy`
  - 옮기기 목록과 풀기(`GET /fleet/moves`, `fleet moves`, 화면 `/fleet/moves`), `[fleet]`의 `bandwidth_mib`·`commit_timeout` — `fleet-move`. 받는 쪽 예약
    (`/fleet/incoming`) — `fleet-incoming`
  - `GET /cluster/features`와 노드가 알리는 기능 — `version-compat`
  - 낮은 판의 노드를 세는 공통 판정 — `version-compat`, 그동안 원격을 등록하거나 바꾸지 못하는 것과 토큰의 기한·교체가 멈추는 것 — `remotes`
  - 폴더 나무와 허브 안 찾기(`/inventory`) — `inventory-view`
  - 역할과 grant의 셈 — `effective-permissions`, 범위 토큰 — `api-tokens`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 옮기는 중인 VM의 표시를 서버가 채우지 않는다. 지금 동작 — 요약의 `vms.incoming`은 늘 0이고 인벤토리 줄의 `moving`은 늘 비어, 웹 개요의 "옮기는 중" 합이
    늘 0이다. 의심하는 까닭 — 설계 §5.1은 받는 예약의 수와 옮기는 방향이라 하고, 계획 90의 90-1은 90-5와 90-7이 채운다고 적었는데 채우는 코드가 없다. 앵커 —
    `crates/orbivisor-api/src/fleet.rs::vm_counts`, `crates/orbivisor-api/src/inventory.rs::fleet_rows`, `web/src/fleet/model.ts::fleetTotals`.
  - 결함 의심: 같은 VM이 두 클러스터에서 실행 중이어도 웹의 경고가 나오지 않는다. 지금 동작 — 찾기는 같은 id의 VM을 상태와 관계없이 한 줄로 합쳐 "옮기는 중"으로 보이고, 두
    클러스터의 이름이 같아 두 줄로 와도 웹이 이름으로 세어 하나로 본다. 그래서 서버의 답으로는 빨간 경고가 뜨지 않고, 개요에는 그런 띠가 없다. 의심하는 까닭 — 설계 §8.9는 찾기와
    개요가 두 벌 실행을 빨간 띠로 알린다고 하고, 웹 시험은 서버가 주지 않는 답을 흉내 낸다. 앵커 — `crates/orbivisor-api/src/fleet_search.rs::finish`,
    `web/src/fleet/model.ts::duplicateVms`.
  - 결함 의심: 꺼진 채 옮기는 VM의 방향이 거꾸로 보일 수 있다. 지금 동작 — 꺼진 채 옮기는 원본은 상태가 `stopped`이고 `moving`도 비어 내보내는 쪽을 가리지 못한다. 그때는 허브
    자신의 줄, 다음은 클러스터 이름이 앞선 줄을 내보내는 쪽으로 보므로, 허브가 받는 쪽이면 `from`과 `to`가 바뀌고 `incoming`인 줄이 남는다. 의심하는 까닭 — `finish`의 주석은
    나가는 쪽 줄을 남긴다고 한다. 앵커 — `crates/orbivisor-api/src/fleet_search.rs::is_source`, `crates/orbivisor-api/src/fleet_move.rs::write_fleet_move`.
  - 결함 의심: 캐시 상한으로 버린 원격이 다시 뜬 리더에서 온전해 보인다. 지금 동작 — 버렸다는 표시는 파일에 쓰지 않는데 판은 쓴다. 파일을 읽은 리더는 그 판으로 조건부로 물어
    304를 받으므로, 원격의 줄이 바뀔 때까지 `fresh`, `inventory_rows` 0, `inventory_truncated` 없음으로 남고 찾기도 `incomplete`에 담지 않는다. 같은 노드가 리더를 잃었다
    되찾아도 같다. 의심하는 까닭 — 버린 원격은 잘렸다고 알리는 것이 이 캐시의 규칙이고 시험도 그것을 본다. 앵커 — `crates/orbivisor-api/src/fleet_collector.rs::load_file`,
    `crates/orbivisor-api/src/fleet_collector.rs::due`.
  - 결함 의심: 원격의 주소를 옛 클러스터로 바꾸면 리더가 최대 1시간 `unreachable`로 보인다. 지금 동작 — 리더가 아닌 노드로 고치면 리더는 앞 주소에서 읽은 기능을 1시간 동안 믿고
    요약을 읽다 404를 받는다. 의심하는 까닭 — 설계 §5.6은 `fleet-view`를 모르는 원격을 `limited`로 보인다고 하고, 리더인 노드로 고치면 그렇게 된다. 앵커 —
    `crates/orbivisor-api/src/fleet_collector.rs::due`, `crates/orbivisor-api/src/fleet_collector.rs::poll`, `crates/orbivisor-api/src/remotes.rs::refresh`.
  - 의문: 한 바퀴의 원격을 모두 읽어야 다음 바퀴를 시작한다. 닿지 않는 원격이 많아 저마다 10초를 채우면 다른 원격의 다음 읽기가 늦어 `stale`로 보일 수 있다. 실제로 얼마나 늦는지는
    재지 않았다. `crates/orbivisor-api/src/fleet_collector.rs::tick`
  - 의문: 원격 이름이 허브의 클러스터 이름과 같으면 `GET /fleet/clusters/{cluster}`는 원격만 답하고, 찾기의 `cluster`는 둘의 줄을 섞어 허브만 고를 수 없다. API의 등록은 이 이름을
    막지 않는다. `crates/orbivisor-api/src/fleet.rs::fleet_cluster`
  - 의문: 두 클러스터의 이름이 같으면 옮기는 중인 VM을 합치지 않고 두 줄로 보인다(이름으로 다른 클러스터인지 본다). 의도인지 정하지 못했다.
    `crates/orbivisor-api/src/fleet_search.rs::finish`
  - 의문: 노드 수를 CLI의 `fleet status`는 위트니스를 빼고, 웹 개요는 넣어 센다. 어느 쪽이 의도인지 정하지 못했다. `crates/orbivisorctl/src/fleet.rs::status_row`,
    `web/src/fleet/model.ts::fleetTotals`
  - 의문: 요약의 경보 수는 답한 노드가 아는 것(클러스터 경보와 그 노드의 노드 경보)뿐이라, 원격의 어느 노드가 답하느냐에 따라 달라질 수 있다. 90-1은 로컬 셈이라 묻지 않는다고
    적었다. `crates/orbivisor-api/src/fleet.rs::firing`
  - 의문: 오프라인이면서 유지보수인 노드를 인벤토리와 CLI는 `maintenance`로, 웹의 노드 칸은 오프라인으로 보인다. 어느 쪽이 의도인지 정하지 못했다.
    `crates/orbivisor-api/src/inventory.rs::fleet_rows`, `web/src/fleet/model.ts::tileState`
