# ceph-lifecycle

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 storage · 계보 계획 130, 194, 195 · 안내서 `docs/guide/storage.md#ceph-자동-구성`

## Purpose

Ceph 수명 관리는 Orbivisor가 세운 Ceph의 데몬을 줄이고 고치는 일이다. 모니터(mon)·매니저(mgr)를 빼고, 데몬을 한 노드씩 다시 켜거나 새
판으로 올린다. API로 노드를 유지보수에 넣을 때는 Ceph가 멈춰도 된다고 하는지 먼저 묻고 데이터를 옮기기 시작하지 않게 `noout`을 건다.
클러스터 관리자가 API·CLI·웹으로 쓴다.

## Requirements

### Requirement: 수명 관리는 클러스터 관리자만 한다

API는 `POST /ceph/osds/{id}/remove`, `POST /ceph/osds/{id}/replace`, `DELETE /ceph/mons/{node}`, `DELETE /ceph/mgrs/{node}`,
`POST /ceph/restart`를 루트의 `cluster.admin` 권한이 있는 요청에만 허락해야 한다(SHALL).

#### Scenario: 읽기 권한만 있다

- **GIVEN** 사용자가 루트의 `cluster.read`는 있고 `cluster.admin`은 없다
- **WHEN** `POST /ceph/restart`를 부른다
- **THEN** 403 `forbidden`이고 Task를 만들지 않는다

### Requirement: 모든 노드가 기능을 알릴 때만 받는다

API는 `ceph-lifecycle`을 알리지 않은 노드가 하나라도 있으면 OSD 빼기·바꾸기와 mon·mgr 빼기를, `ceph-maintenance`를 알리지 않은 노드가
하나라도 있으면 차례 재시작을 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판에서 OSD를 뺀다

- **GIVEN** 롤링 업그레이드 중이라 `ceph-lifecycle`을 알리지 않은 노드가 남아 있다
- **WHEN** 새 노드에서 `POST /ceph/osds/0/remove`를 부른다
- **THEN** 409 `cluster_upgrading`이고, Ceph가 없는 클러스터여도 이 확인이 먼저라 404가 아니다

#### Scenario: 섞인 판에서 다시 켠다

- **GIVEN** `ceph-maintenance`를 알리지 않은 노드가 남아 있다
- **WHEN** 새 노드에서 `POST /ceph/restart`를 부른다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 준비된 Ceph에만 한다

API는 Orbivisor가 세운 Ceph가 없으면 404 `not_found`로, 부트스트랩이 끝나지 않아 phase가 `ready`가 아니면 409 `ceph_not_ready`로 수명 관리
요청을 거절해야 한다(SHALL).

#### Scenario: Ceph가 없다

- **WHEN** Ceph를 세우지 않은 클러스터에서 관리자가 `POST /ceph/restart`를 부른다
- **THEN** 404 `not_found`이고 메시지는 `no Ceph cluster is set up`이다

#### Scenario: 부트스트랩 중이다

- **GIVEN** `Ceph`의 phase가 `bootstrapping`이다
- **WHEN** `POST /ceph/osds/0/remove`를 부른다
- **THEN** 409 `ceph_not_ready`다
- **AND** mon·mgr 빼기는 노드를 먼저 보므로 없는 노드면 404, 꺼진 노드면 409 `node_offline`이다

### Requirement: 수명 관리 Task도 남의 Ceph에는 손대지 않는다

노드는 수명 관리 Task에서 Orbivisor의 표시가 없는 `/etc/ceph/ceph.conf`나 cephadm의 디렉터리나 다른 fsid의 데몬 디렉터리를 찾으면 그 노드의
OSD·mon·mgr·MDS·S3 게이트웨이를 빼거나 바꾸거나 다시 켜기 전에 Task를 실패로 끝내야 한다(SHALL).

#### Scenario: 손으로 쓴 설정 파일이 있다

- **GIVEN** `node2`의 `/etc/ceph/ceph.conf`를 Orbivisor가 쓰지 않았다
- **WHEN** `node2`의 osd.3을 빼는 Task가 돈다
- **THEN** 단계 `checking`에서 `not written by Orbivisor`가 든 오류로 실패하고 osd.3을 out하지 않는다

#### Scenario: 다른 Ceph의 OSD가 있는 노드를 다시 켠다

- **GIVEN** `node2`의 `/var/lib/ceph/osd/` 아래에 다른 fsid의 OSD 디렉터리가 있다
- **WHEN** 차례 재시작이 `node2`의 OSD 차례가 된다
- **THEN** `node2`의 `ceph-node-restart`가 `belongs to another Ceph cluster`가 든 오류로 실패하고, 차례 재시작도 `node2`의 OSD를 다시 켜지 않은 채
  실패한다

### Requirement: 모니터는 정족수를 지킬 수 있을 때만 뺀다

API는 `DELETE /ceph/mons/{node}`에서 마지막 mon이면 늘, 셋을 둘로 줄이는데 `force`가 아니면 409 `ceph_limit`으로, 남는 mon 가운데 정족수
밖의 것이 있으면 `force`여도 409 `ceph_not_safe`로 거절해야 한다(SHALL).

#### Scenario: 마지막 모니터

- **GIVEN** mon이 `node1` 하나다
- **WHEN** `DELETE /ceph/mons/node1`을 부른다
- **THEN** 409 `ceph_limit`이고 `force=true`를 붙여도 같다

#### Scenario: 셋에서 둘로

- **GIVEN** mon이 셋이고 모두 정족수에 들어 있다
- **WHEN** `DELETE /ceph/mons/node2`를, 이어서 `?force=true`를 붙여 부른다
- **THEN** 앞은 409 `ceph_limit`이고, 뒤는 202로 `node2`에서 도는 Task `ceph-mon-remove`를 돌려준다
- **AND** 감사 로그의 설명은 `ceph mon remove node2 (force)`다

#### Scenario: 정족수 밖의 모니터가 남는다

- **GIVEN** mon 셋 가운데 `node3`이 정족수 밖이다
- **WHEN** `DELETE /ceph/mons/node2?force=true`를 부른다
- **THEN** 409 `ceph_not_safe`다

#### Scenario: 모니터가 없거나 꺼진 노드

- **WHEN** mon이 없는 노드와 오프라인인 노드로 차례로 부른다
- **THEN** 앞은 404, 뒤는 409 `node_offline`이다

#### Scenario: 둘에서 하나로

- **GIVEN** mon이 `node1`과 `node2` 둘이고 모두 정족수에 들어 있다
- **WHEN** `force` 없이 `DELETE /ceph/mons/node2`를 부른다
- **THEN** 202다(`force`는 셋을 둘로 줄일 때만 묻는다)

#### Scenario: Ceph 상태를 읽지 못한다

- **GIVEN** mon이 셋인데 어느 mon 노드에서도 상태를 새로 읽지 못한다
- **WHEN** `DELETE /ceph/mons/node2?force=true`를 부른다
- **THEN** 503 `ceph_unreachable`이고 Task를 만들지 않는다

### Requirement: 모니터 빼기는 Ceph의 정족수 확인을 지나야 시작한다

노드는 `ceph-mon-remove` Task에서 `ceph mon ok-to-rm`이 된다고 답한 뒤에만 mon을 monmap과 `Ceph` 상태의 `mons`에서 빼고, 이어서 유닛을
멈추고 저장소를 지우지 않고 옮겨야 한다(SHALL).

#### Scenario: Ceph가 안 된다고 한다

- **GIVEN** `ceph mon ok-to-rm node1`이 `removing mon.node1 would break quorum`으로 거절한다
- **WHEN** Task가 돈다
- **THEN** Task는 `cannot remove monitor node1: removing mon.node1 would break quorum`으로 실패하고 monmap과 `mons`는 그대로다

#### Scenario: 모니터를 뺀다

- **WHEN** Ceph가 된다고 한다
- **THEN** `ceph mon remove node1` 뒤 `mons`에서 빠지고 `ceph-mon@node1` 유닛이 멈추고 부팅 때도 켜지지 않는다
- **AND** 저장소 `/var/lib/ceph/mon/ceph-node1`은 같은 자리의 `ceph-node1.removed-<유닉스 초>`로 이름이 바뀐다

### Requirement: 마지막 매니저는 force가 있어야 뺀다

API는 `DELETE /ceph/mgrs/{node}`에서 mgr이 그 노드 하나뿐인데 `force`가 아니면 409 `ceph_limit`으로 거절해야 한다(SHALL).

#### Scenario: 하나뿐인 매니저

- **GIVEN** mgr이 `node1` 하나다
- **WHEN** `DELETE /ceph/mgrs/node1`을 부른다
- **THEN** 409 `ceph_limit`이고 메시지는 `this is the last manager`로 시작한다

#### Scenario: 매니저가 둘이다

- **GIVEN** mgr이 `node1`과 `node2`에 있고 도는 mon·mgr Task가 없다
- **WHEN** `DELETE /ceph/mgrs/node2`를 부른다
- **THEN** 202이고 답은 `node2`에서 도는 Task `ceph-mgr-remove`다

#### Scenario: 매니저가 없거나 꺼진 노드

- **WHEN** mgr이 없는 `node3`과 오프라인인 노드로 차례로 부른다
- **THEN** 앞은 404이고 메시지는 `node "node3" runs no manager`, 뒤는 409 `node_offline`이다

### Requirement: 매니저 빼기는 유닛과 키와 기록을 함께 치운다

노드는 `ceph-mgr-remove` Task에서 mgr 유닛을 멈추고, 디렉터리를 `.removed-<유닉스 초>`로 옮기고, Ceph의 키 `mgr.<노드 이름>`을 지운 뒤
`Ceph` 상태의 `mgrs`에서 그 노드를 빼야 한다(SHALL).

#### Scenario: 매니저를 뺀다

- **WHEN** `node1`의 mgr을 빼는 Task가 돈다
- **THEN** `systemctl disable --now ceph-mgr@node1`과 `ceph auth del mgr.node1`이 한 번씩 돌고 `mgrs`에서 `node1`이 빠진다
- **AND** `/var/lib/ceph/mgr/ceph-node1`은 같은 자리의 `ceph-node1.removed-<유닉스 초>`로 이름이 바뀐다

### Requirement: admin 키는 모니터나 매니저가 있는 노드에만 남긴다

노드는 mon이나 mgr을 뺀 뒤 또는 MDS나 S3 게이트웨이 추가·제거 Task가 끝난 뒤 그 노드에 mon도 mgr도 남지 않았을 때만 `/etc/ceph/ceph.client.admin.keyring`을 지워야 한다(SHALL).

#### Scenario: 매니저가 남았다

- **GIVEN** `node1`에 mon과 mgr이 있다
- **WHEN** mon만 뺀다
- **THEN** admin 키링은 그대로 있다

#### Scenario: 둘 다 뺐다

- **WHEN** 이어서 `node1`의 mgr도 뺀다
- **THEN** admin 키링 파일이 없다

#### Scenario: MDS만 있는 노드의 Task가 끝났다

- **GIVEN** 노드에 mon도 mgr도 없다
- **WHEN** `ceph-mds-add`나 `ceph-mds-remove`가 성공하거나 실패한다
- **THEN** 임시로 둔 admin 키링을 지우고 정리 실패는 경고로 남긴다

#### Scenario: 게이트웨이만 설치하는 노드

- **WHEN** mon도 mgr도 없는 노드의 `ceph-rgw-add`가 응답 대기 중에 실패하거나 `ceph-rgw-remove`가 끝난다
- **THEN** Task의 성공 여부와 관계없이 이 노드가 쓰던 임시 admin 키링을 정리한다

### Requirement: 모니터·매니저 일과 차례 재시작은 클러스터에서 하나씩만 한다

API는 mon·mgr 빼기와 차례 재시작을 받을 때 `Ceph` 상태의 자리(`pending`)를 revision 확인 쓰기로 잡고, 부트스트랩과 mon·mgr·MDS
더하기·빼기, 파일 시스템 만들기, S3 켜기·변경·끄기, 게이트웨이 추가·제거와 차례 재시작 가운데 끝나지 않은 Task가 있으면 409 `ceph_busy`로 거절해야 한다(SHALL).

#### Scenario: 모니터를 빼는 중에 매니저를 뺀다

- **GIVEN** `ceph-mon-remove` Task가 끝나지 않았다
- **WHEN** `DELETE /ceph/mgrs/node2`를 부른다
- **THEN** 409 `ceph_busy`다

#### Scenario: 파일 시스템이나 MDS를 만드는 중이다

- **GIVEN** `ceph-fs-create` 또는 `ceph-mds-add`가 끝나지 않았다
- **WHEN** 다른 조건이 맞는 `POST /ceph/restart`를 보낸다
- **THEN** 409 `ceph_busy`다

#### Scenario: 게이트웨이를 설정하는 중이다

- **WHEN** `ceph-s3-set`이나 `ceph-rgw-add`가 끝나기 전에 다른 조건을 만족하는 차례 재시작을 요청한다
- **THEN** 409 `ceph_busy`이고 새 재시작을 접수하지 않는다

#### Scenario: 거듭 다시 켠다

- **GIVEN** `ceph-rolling-restart` Task가 끝나지 않았다
- **WHEN** `POST /ceph/restart`를 다시 부른다
- **THEN** 409 `ceph_busy`다

#### Scenario: Task가 끝난다

- **WHEN** 자리를 잡은 Task가 성공이나 실패로 끝난다
- **THEN** 자기가 잡은 `pending`만 지우고, 다른 Task가 잡은 자리는 그대로 둔다

#### Scenario: 도는 Task의 노드가 꺼졌다

- **GIVEN** 끝나지 않은 mon Task의 노드 `node3`이 오프라인이다
- **WHEN** 다른 노드의 mgr을 뺀다
- **THEN** 409 `ceph_busy`이고 메시지가 `node "node3" is offline`과 노드를 되살리거나 `cluster remove-node`로 빼라는 말을 담는다

### Requirement: 차례 재시작은 데몬 노드가 모두 켜져 있고 Ceph가 HEALTH_ERR이 아닐 때 받는다

API는 `POST /ceph/restart`에서 mon·mgr·OSD·MDS·S3 게이트웨이 노드 가운데 오프라인인 것이 있으면 409 `node_offline`으로, 새로 읽은 health가 `HEALTH_ERR`이면
409 `ceph_not_healthy`로 거절하고, 아니면 온라인 mon 노드에 Task `ceph-rolling-restart`를 만들어 202로 답해야 한다(SHALL).

#### Scenario: HEALTH_ERR

- **GIVEN** Ceph의 health가 `HEALTH_ERR`이다
- **WHEN** `POST /ceph/restart`를 부른다
- **THEN** 409 `ceph_not_healthy`다(`HEALTH_WARN`이면 받는다)

#### Scenario: 받은 요청

- **WHEN** 건강한 Ceph에 `{"upgrade": true}`로 부른다
- **THEN** 202이고 답은 `ceph-rolling-restart`(`upgrade` true) Task다
- **AND** 도는 노드는 요청을 받은 노드가 mon이면 그 노드, 아니면 온라인 mon 노드 가운데 id가 가장 작은 노드다
- **AND** 감사 로그의 설명은 `ceph restart (upgrade)`다

#### Scenario: 게이트웨이만 있는 노드가 꺼져 있다

- **GIVEN** `status.rgw`에만 있는 `node2`가 오프라인이다
- **WHEN** `POST /ceph/restart`를 요청한다
- **THEN** 409 `node_offline`이다

#### Scenario: MDS만 있는 노드가 꺼져 있다

- **GIVEN** `status.mds`에 있는 노드 하나가 오프라인이다
- **WHEN** `POST /ceph/restart`를 부른다
- **THEN** 409 `node_offline`이다

#### Scenario: OSD 노드가 꺼져 있다

- **GIVEN** OSD 노드 하나가 오프라인이다
- **WHEN** `POST /ceph/restart`를 부른다
- **THEN** 409 `node_offline`이다

#### Scenario: Ceph 상태를 읽지 못한다

- **WHEN** 어느 mon 노드에서도 상태를 새로 읽지 못할 때 `POST /ceph/restart`를 부른다
- **THEN** 503 `ceph_unreachable`이고 Task를 만들지 않는다

#### Scenario: 모르는 칸

- **WHEN** 본문 `{"bogus": 1}`로 부른다
- **THEN** 400 `invalid_request`다(OSD 빼기·바꾸기의 본문과 mon·mgr 빼기의 질의도 모르는 칸을 받지 않는다)

### Requirement: 차례 재시작은 앞 노드가 돌아온 뒤에 다음 노드로 간다

`ceph-rolling-restart` Task는 mon 노드, mgr 노드, OSD 노드, MDS 노드, S3 게이트웨이 노드 차례로 한 노드씩 다시 켜되, mon 노드 뒤에는 monmap의 mon이 모두 정족수에 들
때까지, OSD 노드의 앞뒤에는 PG가 모두 active+clean이 될 때까지 기다려야 한다(SHALL).

#### Scenario: 한 노드에 mon·mgr·OSD가 있다

- **GIVEN** `node1`이 mon·mgr·OSD 노드다
- **WHEN** 차례 재시작이 돈다
- **THEN** `ceph-mon@node1`, `ceph-mgr@node1`, `ceph-osd@0` 차례로 다시 켠다

#### Scenario: 노드에 OSD가 여럿이다

- **WHEN** OSD 노드의 차례가 된다
- **THEN** 그 노드의 `ceph-volume lvm list`에 있는 이 클러스터의 OSD를 번호 차례로 하나씩 다시 켜고, 하나가 Ceph에서 up이 된 뒤에 다음 것을 켠다

#### Scenario: 받은 뒤에 HEALTH_ERR이 됐다

- **GIVEN** 요청을 202로 받은 뒤 Task가 돌기 전에 health가 `HEALTH_ERR`이 됐다
- **WHEN** Task가 시작한다
- **THEN** 데몬을 하나도 다시 켜지 않고 `Ceph is in HEALTH_ERR`로 시작하는 오류로 실패한다

#### Scenario: 돌아오지 않는다

- **WHEN** mon이 5분 안에 정족수에 다 들지 않거나 PG가 30분 안에 모두 active+clean이 되지 않는다
- **THEN** Task는 다음 노드를 건드리지 않고 실패하고, 다시 부르면 첫 mon 노드부터 다시 한다

### Requirement: 파일 시스템이 완성되면 MDS는 활성 서버를 마지막에 재시작한다

차례 재시작 Task는 파일 시스템 이름과 마운트 키가 모두 있으면 MDS 노드 중 활성 서버를 마지막으로 미루고 노드마다 활성 서버와 대기 서버 수가 회복될 때까지 기다려야 한다(SHALL).

#### Scenario: 활성 한 대와 대기 한 대가 있다

- **GIVEN** `node1`이 활성이고 `node2`가 대기다
- **WHEN** OSD 재시작까지 끝난다
- **THEN** `ceph-mds@node2`를 먼저 재시작하고 `waiting-for-metadata-servers` 단계에서 활성 서버가 있고 활성·대기 합계가 2 이상이 될 때까지 기다린다(기본 한도 5분)
- **AND** 그 뒤 `ceph-mds@node1`을 재시작하고 같은 조건을 기다린다

#### Scenario: 파일 시스템을 만들다 멈췄다

- **GIVEN** 이름과 MDS 노드가 기록됐지만 `keys.fs`가 없다
- **WHEN** MDS 차례가 된다
- **THEN** 노드 이름순으로 `restarting-mds`를 실행하고 파일 시스템의 활성·대기 수를 기다리지 않는다

### Requirement: 게이트웨이는 S3 주소를 놓고 재시작한 뒤 응답을 확인한다

차례 재시작은 MDS 차례 다음에 등록된 S3 게이트웨이를 한 노드씩 처리하고 각 게이트웨이가 응답한 뒤에 다음 노드로 넘어가야 한다(SHALL).

#### Scenario: 게이트웨이 차례가 됐다

- **WHEN** `node1`에 설치된 게이트웨이를 다시 켠다
- **THEN** `moving-s3-addresses`에서 노드의 S3 주소가 떨어지기를 기다린 뒤 `restarting-gateway`에서 `ceph-radosgw@rgw.node1`을 다시 켠다. 재시작 명령의 한도는 120초다
- **AND** 이 노드에서 사용하던 포트가 응답할 때까지 기다린다. 아직 게이트웨이가 설치되지 않은 등록 노드라면 이 동작을 건너뛴다

#### Scenario: 주소를 놓지 못하거나 응답이 없다

- **WHEN** `wait_limit` 안에 주소를 놓지 못하거나 다시 켠 뒤 같은 한도 안에 응답을 확인하지 못한다
- **THEN** 앞의 경우에는 재시작 전에 실패하고 뒤의 경우에는 포트 번호와 함께 오류를 낸다. 어느 쪽이든 다음 게이트웨이는 재시작하지 않는다

### Requirement: 재시작하는 OSD 노드에는 그동안만 noout을 건다

`ceph-rolling-restart` Task는 OSD 노드를 다시 켜기 전에 그 노드의 CRUSH 호스트에 `noout`을 걸고, 다시 켜기가 성공하든 실패하든 끝나면 바로
`unset-group`을 부르되 유지보수 때문에 `Ceph` 상태의 `noout`에 적힌 호스트의 것은 그대로 두어야 한다(SHALL).

#### Scenario: 걸고 푼다

- **WHEN** `node1`의 OSD 차례가 된다
- **THEN** `ceph osd set-group noout node1`, OSD 다시 켜기, `ceph osd unset-group noout node1` 차례다

#### Scenario: 유지보수 중인 노드

- **GIVEN** `Ceph` 상태의 `noout`에 호스트 `node1`이 적혀 있다
- **WHEN** 차례 재시작이 `node1`의 OSD를 다시 켠다
- **THEN** 끝난 뒤에도 `node1`의 `noout`을 풀지 않는다

#### Scenario: noout을 걸지 못한다

- **GIVEN** `node2`의 OSD가 CRUSH 호스트 둘에 나뉘어 있고 둘째 호스트에 거는 명령이 실패한다
- **WHEN** `node2`의 OSD 차례가 된다
- **THEN** 첫째 호스트에 건 `noout`을 풀고, `node2`의 OSD를 다시 켜지 않은 채 Task가 실패한다

#### Scenario: Task를 돌리던 노드가 멈춘다

- **GIVEN** `noout`을 건 채 Task를 돌리던 노드의 orbivisord가 다시 시작한다
- **WHEN** Task가 실패로 끝난다
- **THEN** 재시작이 건 `noout`은 기록되지 않아 자동으로 풀리지 않는다(안내서가 `ceph osd unset-group noout HOST`로 풀라고 한다)

### Requirement: 다른 노드의 데몬은 그 노드의 Task가 다시 켠다

`ceph-rolling-restart` Task는 자기 노드의 데몬은 바로 다시 켜고, 다른 노드의 데몬은 그 노드에 Task `ceph-node-restart`를 만들어 성공할
때까지 기다리며 실패하거나 60분 안에 끝나지 않으면 자기도 실패해야 한다(SHALL).

#### Scenario: 다른 노드에서 실패한다

- **GIVEN** `node2`의 `ceph-node-restart`가 실패했다
- **WHEN** 차례 재시작이 그 결과를 본다
- **THEN** `the restart on node "node2" failed:`로 시작하는 오류로 실패하고 뒤의 노드는 건드리지 않는다

#### Scenario: 60분이 지난다

- **WHEN** `node2`의 Task가 60분 안에 끝나지 않는다
- **THEN** 차례 재시작은 그 Task의 id를 담은 `did not finish in time` 오류로 실패한다

### Requirement: 올리기는 노드마다 처음 다시 켜기 전에 Ceph 꾸러미만 올린다

`upgrade`를 고른 차례 재시작은 노드마다 첫 데몬을 다시 켜기 직전에 한 번만, `[ceph] packages` 가운데 이름이 `ceph`로 시작하거나 `radosgw`인 꾸러미에 MDS 노드의 `ceph-mds`와 게이트웨이 노드의 `radosgw`를 더해
저장소의 새 판으로 올리고, 다 끝나면 `Ceph` 상태의 `release`를 새 판으로 적어야 한다(SHALL).

#### Scenario: Debian 계열

- **GIVEN** 기본 꾸러미 목록이고 `node1`이 mon·mgr·OSD 노드다
- **WHEN** `upgrade`로 다시 켠다
- **THEN** `apt-get install -y -q --only-upgrade ceph-mon ceph-mgr ceph-osd ceph-volume ceph-common`이 mon을 다시 켜기 전에 한 번 돈다
- **AND** 끝난 뒤 `release`는 `19.2.7 squid`처럼 새 판이다

#### Scenario: 한 노드에 mon·mgr·MDS가 있다

- **WHEN** Debian 계열의 `node1`에서 `upgrade`로 다시 켠다
- **THEN** `--only-upgrade` 명령에 `ceph-mds`도 포함하며 업그레이드는 한 번만 하고 mon, mgr, MDS 순으로 다시 켠다

#### Scenario: RHEL 계열

- **GIVEN** 목록이 `ceph-mon`과 `qemu-block-extra`다
- **WHEN** 꾸러미를 올린다
- **THEN** `dnf -y -q upgrade ceph-mon`만 돌고 QEMU는 올리지 않는다

#### Scenario: 게이트웨이 노드의 꾸러미

- **WHEN** 게이트웨이가 있는 Debian 계열 노드에서 `upgrade`를 선택한다
- **THEN** `--only-upgrade` 명령에 `radosgw`가 포함된다. 같은 노드의 mon 차례에 이미 올렸으면 게이트웨이 차례에 다시 올리지 않는다

#### Scenario: Ceph 꾸러미가 목록에 없다

- **WHEN** MDS도 게이트웨이도 없는 노드의 목록에 `ceph`로 시작하는 이름이나 `radosgw`가 없다
- **THEN** 호스트 전체를 올리지 않게 명령 없이 `no Ceph package is listed`가 든 오류로 실패한다

#### Scenario: 꾸러미를 올리지 못한다

- **GIVEN** `node2`가 저장소에 닿지 못해 `apt-get`이 실패한다
- **WHEN** `upgrade`를 고른 차례 재시작이 `node2`의 차례가 된다
- **THEN** `node2`의 Task가 원인 코드 `package_install_failed`로 실패하고 `node2`의 데몬은 다시 켜지 않는다
- **AND** 차례 재시작도 실패하고 `Ceph` 상태의 `release`는 옛 판 그대로다

### Requirement: 유지보수에 들어가기 전에 Ceph에 멈춰도 되는지 묻는다

API는 `ceph-maintenance`를 모든 노드가 알리고 Ceph가 `ready`이면, mon·OSD나 완성된 파일 시스템의 MDS가 있고 아직 유지보수가 아닌 노드를 유지보수에 넣거나 비우기 전에
그 노드와 이미 유지보수 중인 노드의 OSD를 묶어 `ceph osd ok-to-stop`에, 그 노드의 mon과 완성된 파일 시스템의 MDS를 각각 `ceph mon ok-to-stop`과 `ceph mds ok-to-stop`에 묻고 하나라도 안 된다고 하거나 묻지 못하면
409 `ceph_not_ok_to_stop`으로 거절해야 한다(SHALL).

#### Scenario: Ceph가 안 된다고 한다

- **GIVEN** `ceph osd ok-to-stop 0 1`이 `33 PGs are or would become offline`으로 거절한다
- **WHEN** `node1`에 `POST /nodes/{key}/maintenance`(`enabled` true)와 `POST /nodes/{key}/drain`을 부른다
- **THEN** 둘 다 409 `ceph_not_ok_to_stop`이고 메시지에 Ceph의 까닭과 `pass force`가 있으며 노드는 유지보수로 바뀌지 않는다

#### Scenario: 이미 유지보수 중인 노드가 있다

- **GIVEN** OSD 2·3이 있는 `node2`가 유지보수 중이다
- **WHEN** OSD 0·1과 mon이 있는 `node1`을 노드 쓰기(`PUT /nodes/{key}`)로 유지보수에 넣는다
- **THEN** `ceph osd ok-to-stop 0 1 2 3`과 `ceph mon ok-to-stop node1`을 묻는다

#### Scenario: force로 넘긴다

- **WHEN** `{"enabled": true, "force": true}`로 `node1`을 유지보수에 넣는다
- **THEN** Ceph에 묻지 않고 200이며, 감사 로그의 설명 끝에 ` (force)`가 붙는다
- **AND** `force=true`를 붙인 비우기는 `node.drain force (Ceph ok-to-stop skipped)`, 노드 쓰기는
  `node.maintenance on (force: Ceph ok-to-stop skipped)`를 남긴다(이미 유지보수 중이었으면 이 두 설명은 남기지 않는다)

#### Scenario: Ceph 데몬이 없는 노드

- **WHEN** mon도 OSD도 MDS도 S3 게이트웨이도 없는 `node2`를 유지보수에 넣는다
- **THEN** Ceph에 묻지 않고 200이다(mgr만 있는 노드도 묻지 않는다)

#### Scenario: 이미 유지보수 중인 노드를 비운다

- **GIVEN** OSD가 있는 `node2`가 이미 유지보수 중이다
- **WHEN** `force` 없이 `node2`에 `POST /nodes/{key}/drain`을 부른다
- **THEN** Ceph에 묻지 않고 202다

#### Scenario: S3를 이어받을 다른 게이트웨이가 없다

- **GIVEN** Ceph가 준비돼 있고 모든 노드가 `ceph-maintenance`를 지원한다. `node2`·`node3`·`node4`가 `rgw`에 있고 `node3`는 `rgw_down`, `node4`는 오프라인이다
- **WHEN** 관리자가 유지보수 중이 아닌 `node2`를 처음 유지보수에 넣거나 비운다
- **THEN** 409 `ceph_not_ok_to_stop`과 `no other S3 gateway`를 포함한 설명을 돌려준다. 이 검사는 Ceph 명령을 부르기 전에 한다
- **AND** 다른 게이트웨이 중 온라인이며 유지보수 중이 아니고 `rgw_down`에 없는 노드가 하나라도 있으면 이 검사를 통과한다. `force=true`로도 생략한다

#### Scenario: MDS만 있는 노드도 검사한다

- **GIVEN** 파일 시스템 `files`의 이름과 마운트 키가 있고 `node2`와 `node3`가 모두 온라인 MDS 노드다
- **WHEN** `node2`를 유지보수에 넣으려는데 `ceph mds ok-to-stop node2`가 `degraded`를 돌려준다
- **THEN** 409 `ceph_not_ok_to_stop`에 그 사유가 실리며, 이후 Ceph가 허용하면 200이다

#### Scenario: 다른 MDS가 유지보수 중이다

- **GIVEN** `node2`가 유지보수 중이고 `node3` 외에는 온라인이며 유지보수 중이 아닌 MDS 노드가 없다
- **WHEN** `node3`를 `force` 없이 유지보수에 넣는다
- **THEN** `ceph mds ok-to-stop node3`를 부르기 전에 409 `ceph_not_ok_to_stop`과 `no other metadata server`가 든 메시지로 거절한다

#### Scenario: 한 API에 함께 온 유지보수 요청

- **GIVEN** `node1`과 `node2`에 OSD가 있고 둘 다 유지보수가 아니다
- **WHEN** 두 노드를 유지보수에 넣는 요청이 같은 노드의 API에 함께 온다
- **THEN** 뒤의 요청은 앞의 요청이 유지보수 표시를 쓴 뒤에 묻고, 묻는 OSD에 앞 노드의 OSD도 든다

### Requirement: 유지보수 중인 OSD 노드에는 noout을 걸어 둔다

온라인 mon 노드 가운데 id가 가장 작은 노드는 모든 노드가 `ceph-maintenance`를 알릴 때 유지보수 중인 OSD 노드의 CRUSH 호스트를 `Ceph` 상태의
`noout`에 적고 `noout`을 걸며, 유지보수가 끝났거나 클러스터나 `osd_nodes`에서 빠진 노드의 것은 적어 둔 것만 풀고 기록을 지워야 한다(SHALL).

#### Scenario: 유지보수에 들어간다

- **GIVEN** OSD 노드 `node2`가 어떤 길로든(유지보수·비우기·노드 쓰기) 유지보수로 바뀌었다
- **WHEN** 다음 맞추기(20초마다, 그리고 `Ceph`나 `StoragePool` 리소스가 바뀔 때)가 돈다
- **THEN** `ceph osd set-group noout <node2의 CRUSH 호스트>`를 걸고 `GET /ceph`의 `noout`에 노드와 호스트가 보인다

#### Scenario: 유지보수가 끝난다

- **WHEN** `node2`가 유지보수에서 나온다
- **THEN** 다음 맞추기가 `unset-group`으로 풀고, 풀기에 성공한 뒤에만 `noout` 기록에서 뺀다

#### Scenario: 차례 재시작이 돌고 있다

- **GIVEN** `ceph-rolling-restart` Task가 끝나지 않았다
- **WHEN** 유지보수가 끝난다
- **THEN** Task가 끝날 때까지 `noout`을 풀지 않는다

#### Scenario: 걸기가 실패했다

- **GIVEN** 유지보수 중인 `node2`가 `noout`에 적혔지만 `set-group`이 실패했다
- **WHEN** 다음 맞추기가 돈다
- **THEN** 적어 둔 호스트에 `noout`을 다시 건다

#### Scenario: 유지보수 중에 노드가 빠진다

- **GIVEN** 유지보수 중인 `node2`가 `noout`에 적혀 있다
- **WHEN** `node2`가 클러스터에서 빠지거나 마지막 OSD를 빼서 `osd_nodes`에서 빠진다
- **THEN** 다음 맞추기가 그 호스트의 `noout`을 풀고 기록을 지운다

#### Scenario: 웹에서 본다

- **GIVEN** `Ceph` 상태의 `noout`에 `node2`가 적혀 있다
- **WHEN** 웹 Ceph 화면을 연다
- **THEN** "noout(유지보수)" 칸에 `node2`가 보인다

### Requirement: Ceph 관리 일은 mon 노드가 정해 둔 것만 한다

mon이 없는 노드의 API와 Task는 OSD out·`safe-to-destroy`·destroy·purge, `ok-to-stop` 확인과 S3 관리 작업을 온라인 mon 노드에 노드 사이 RPC로 부탁하고,
받는 노드는 자기가 mon 노드일 때만 요청한 종류에 정해진 인자로 실행해야 한다(SHALL).

#### Scenario: S3 관리 명령

- **WHEN** 다른 노드가 mon 노드로 S3 관리 요청을 보낸다
- **THEN** 버킷 유무와 사용량 조회, 할당량 설정, 사용자 생성·키 조회·활성화와 비활성화·제거를 허용하며 원격 호출의 한도는 60초다. 개별 키와 버킷 처리 순서는 `s3-buckets`에서 다룬다

#### Scenario: OSD만 있는 노드에서 뺀다

- **GIVEN** `node3`에는 OSD만 있고 온라인 mon 노드가 `node1`과 `node2`다
- **WHEN** `node3`의 OSD를 빼는 Task가 out과 purge를 한다
- **THEN** 노드 id 차례로 mon 노드에 부탁하고, 닿지 않는 노드는 건너뛰며, Ceph 명령 자체가 실패했으면 다른 mon 노드에 다시 묻지 않는다

#### Scenario: 정해 둔 명령

- **WHEN** osd.3의 destroy를 부탁받는다
- **THEN** 도는 명령은 `ceph --connect-timeout 10 osd destroy 3 --yes-i-really-mean-it`이다
- **AND** 안전 확인이 EBUSY로 끝나면 실패가 아니라 `ok`가 거짓인 답과 Ceph의 까닭을 돌려준다

#### Scenario: 숫자로 시작하는 노드의 MDS 확인

- **WHEN** `1node`의 MDS를 멈춰도 되는지 묻는다
- **THEN** `MdsOkToStop`의 이름은 `mds-1node`이고 mon 노드는 이름을 확인한 뒤 `ceph mds ok-to-stop mds-1node`를 실행한다

#### Scenario: mon 노드가 아니다

- **WHEN** mon이 없는 노드가 부탁을 받는다
- **THEN** `this node runs no Ceph monitor`로 거절하고, 부탁한 쪽은 다음 mon 노드에 묻는다

### Requirement: 수명 관리 Task는 노드마다 하나씩 끝까지 돈다

노드는 수명 관리 Task를 같은 노드의 다른 Ceph Task가 끝난 뒤에 Task 실행기의 시간 제한 없이 돌리고, 도는 중에 orbivisord가 다시
시작하면 이어서 하지 않고 실패로 끝내야 한다(SHALL).

#### Scenario: 같은 노드의 OSD 둘을 뺀다

- **GIVEN** osd.2를 빼는 Task가 데이터가 옮겨지기를 기다린다
- **WHEN** 같은 노드의 osd.3을 뺀다
- **THEN** 202로 받고 그 Task는 osd.2의 Task가 끝날 때까지 `pending`이다

#### Scenario: orbivisord가 다시 시작한다

- **WHEN** Task가 도는 중에 그 노드의 orbivisord가 다시 시작한다
- **THEN** Task는 `interrupted: orbivisord restarted while the task was running`으로 실패한다

### Requirement: CLI는 대상 이름을 다시 쳐야 지운다

CLI는 `ceph osd remove`, `ceph osd replace`, `ceph mon remove`, `ceph mgr remove`, `ceph restart`에서 `--yes`가 없으면 터미널에서 대상 이름을
다시 치게 해 같을 때만 요청을 보내고, 터미널이 아니면 요청 없이 실패해야 한다(SHALL).

#### Scenario: 이름을 다시 친다

- **WHEN** `orbivisorctl ceph osd remove 3`을 터미널에서 부르고 `osd.3`을 친다
- **THEN** 요청을 보낸다. `3`이나 빈 줄이면 `cancelled`로 끝난다
- **AND** 칠 이름은 mon·mgr 빼기는 노드 이름, `ceph restart`는 `ceph`다

#### Scenario: 스크립트에서 부른다

- **WHEN** 표준 입력이 터미널이 아닌데 `--yes` 없이 부른다
- **THEN** `pass --yes to confirm it`이 든 오류로 끝나고 요청을 보내지 않는다

#### Scenario: 끝까지 기다린다

- **WHEN** `--no-wait` 없이 부른다
- **THEN** 단계가 바뀔 때마다 stderr에 `ceph: waiting-for-data on node2` 같은 줄을 찍으며 2시간까지 기다린다
- **AND** 2시간이 지나면 `stopped waiting for task`로 시작하는 오류로 끝나지만 Task는 계속 돈다

#### Scenario: 기다리지 않는다

- **WHEN** `--no-wait`를 붙여 부른다
- **THEN** 이름 확인은 그대로 거치고, `ceph: task <id> started`로 시작해 `orbivisorctl task get <id>`를 알리는 줄을 찍은 뒤 바로 끝난다

### Requirement: 웹은 이름을 다시 쳐야 데몬을 빼고 바꾼다

웹 Ceph 화면은 OSD 빼기·디스크 바꾸기와 mon·mgr 빼기를 대화상자에 대상 이름을 쳐야 보내고, 노드를 찾지 못한 OSD의 두 동작과 마지막 mon의
빼기는 막고 까닭을 보여야 한다(SHALL).

#### Scenario: OSD를 뺀다

- **GIVEN** osd.0의 호스트는 Orbivisor 노드이고 osd.2의 호스트는 아니다
- **WHEN** 관리자가 두 행의 메뉴를 연다
- **THEN** osd.2의 "빼기"는 고를 수 없다
- **AND** osd.0은 `osd.0`을 쳐야 단추가 켜지고, 디스크 지우기 상자를 고르면 `{"zap": true}`로 보낸다

#### Scenario: 셋에서 둘로 줄인다

- **GIVEN** mon이 셋이거나 mgr이 하나다
- **WHEN** 그 데몬의 빼기 대화상자를 연다
- **THEN** 위험을 알리는 줄을 보이고 `force=true`로 보낸다

#### Scenario: 차례로 다시 시작

- **WHEN** 화면 머리의 단추를 누르고 꾸러미 올리기 상자를 고른 뒤 확인한다
- **THEN** 이름을 치지 않고 `{"upgrade": true}`로 `POST /ceph/restart`를 보낸다

#### Scenario: 디스크를 바꾼다

- **GIVEN** osd.0의 노드에 쓰는 중인 `/dev/sda`와 비어 있지 않은 `/dev/sdc`가 있다
- **WHEN** osd.0의 디스크 바꾸기 대화상자를 연다
- **THEN** `/dev/sdc`만 고를 수 있고, 내용을 지운다는 경고와 함께 `wipe`를 참으로 보낸다
- **AND** 고를 디스크가 하나도 없으면 단추가 켜지지 않는다

#### Scenario: 동작을 보이지 않는 때

- **WHEN** Ceph 쓰기 권한이 없는 사용자가 화면을 열거나, 관리자가 phase가 `ready`가 아닌 Ceph의 화면을 연다
- **THEN** 앞은 행 메뉴와 "차례로 다시 시작" 단추가 모두 없고, 뒤는 "차례로 다시 시작" 단추가 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 수명 관리는 클러스터 관리자만 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/authz/mod.rs::require_root` | — | 코드 |
| 모든 노드가 기능을 알릴 때만 받는다 | `crates/orbivisor-api/src/ceph.rs::remove_osd` `crates/orbivisor-api/src/ceph.rs::restart_ceph` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::CEPH_LIFECYCLE` `crates/orbivisor-types/src/node.rs::CEPH_MAINTENANCE` | `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| 준비된 Ceph에만 한다 | `crates/orbivisor-api/src/ceph.rs::require_ceph` `crates/orbivisor-api/src/ceph.rs::require_ready` | — | 코드 |
| 수명 관리 Task도 남의 Ceph에는 손대지 않는다 | `crates/orbivisor-api/src/tasks/ceph.rs::check` `crates/orbivisor-driver/src/ceph/host.rs::check_foreign` | — | 코드 |
| 모니터는 정족수를 지킬 수 있을 때만 뺀다 | `crates/orbivisor-api/src/ceph.rs::remove_mon` | `crates/orbivisor-api/tests/ceph.rs::removing_monitors_and_managers` | 시험 |
| 모니터 빼기는 Ceph의 정족수 확인을 지나야 시작한다 | `crates/orbivisor-api/src/tasks/ceph.rs::remove_mon` `crates/orbivisor-driver/src/ceph/lifecycle.rs::remove_monitor` `crates/orbivisor-driver/src/ceph/lifecycle.rs::retire_dir` | `crates/orbivisor-api/tests/ceph_tasks.rs::removing_a_monitor_and_a_manager` `crates/orbivisor-driver/src/ceph/lifecycle.rs::removes_monitor_and_manager_daemons` | 시험 (실기 미확인) |
| 마지막 매니저는 force가 있어야 뺀다 | `crates/orbivisor-api/src/ceph.rs::remove_mgr` | `crates/orbivisor-api/tests/ceph.rs::removing_monitors_and_managers` | 시험 |
| 매니저 빼기는 유닛과 키와 기록을 함께 치운다 | `crates/orbivisor-api/src/tasks/ceph.rs::remove_mgr` `crates/orbivisor-driver/src/ceph/lifecycle.rs::remove_manager` `crates/orbivisor-driver/src/ceph/lifecycle.rs::retire_dir` | `crates/orbivisor-api/tests/ceph_tasks.rs::removing_a_monitor_and_a_manager` | 시험 (실기 미확인) |
| admin 키는 모니터나 매니저가 있는 노드에만 남긴다 | `crates/orbivisor-api/src/tasks/ceph.rs::drop_admin_keyring` `crates/orbivisor-driver/src/ceph/lifecycle.rs::remove_admin_keyring` `crates/orbivisor-api/src/tasks/ceph.rs::finished` | `crates/orbivisor-api/tests/ceph_tasks.rs::removing_a_monitor_and_a_manager` `crates/orbivisor-api/tests/ceph_tasks.rs::adding_and_removing_an_mds` `crates/orbivisor-api/tests/ceph_tasks.rs::the_admin_keyring_is_dropped_after_a_gateway_task` | 시험 |
| 모니터·매니저 일과 차례 재시작은 클러스터에서 하나씩만 한다 | `crates/orbivisor-api/src/ceph.rs::create_exclusive` `crates/orbivisor-api/src/ceph.rs::check_busy` `crates/orbivisor-api/src/ceph.rs::busy` `crates/orbivisor-api/src/tasks/ceph.rs::finished` | `crates/orbivisor-api/tests/ceph.rs::removing_monitors_and_managers` `crates/orbivisor-api/tests/ceph.rs::rolling_restart_runs_on_a_monitor_node` `crates/orbivisor-api/tests/ceph_tasks.rs::a_finished_task_releases_its_pending_slot` | 시험 |
| 차례 재시작은 데몬 노드가 모두 켜져 있고 Ceph가 HEALTH_ERR이 아닐 때 받는다 | `crates/orbivisor-api/src/ceph.rs::restart_ceph` `crates/orbivisor-types/src/ceph.rs::CephRestartRequest` | `crates/orbivisor-api/tests/ceph.rs::rolling_restart_runs_on_a_monitor_node` `crates/orbivisor-api/tests/ceph.rs::a_rolling_restart_needs_the_gateway_nodes_online` | 시험 |
| 차례 재시작은 앞 노드가 돌아온 뒤에 다음 노드로 간다 | `crates/orbivisor-api/src/tasks/ceph.rs::rolling_restart` `crates/orbivisor-api/src/tasks/ceph.rs::wait_quorum` `crates/orbivisor-api/src/tasks/ceph.rs::wait_clean` `crates/orbivisor-api/src/tasks/ceph.rs::node_restart` `crates/orbivisor-driver/src/ceph/maintenance.rs::restart_daemon` `crates/orbivisor-driver/src/ceph/maintenance.rs::local_osd_ids` `crates/orbivisor-api/src/tasks/ceph/s3.rs::restart_gateways` | — | 코드 (실기 미확인) |
| 파일 시스템이 완성되면 MDS는 활성 서버를 마지막에 재시작한다 | `crates/orbivisor-api/src/tasks/ceph.rs::rolling_restart` `crates/orbivisor-api/src/tasks/ceph/fs.rs::restart_mds` `crates/orbivisor-driver/src/ceph/fs.rs::wait_mds` `crates/orbivisor-driver/src/ceph/maintenance.rs::restart_daemon` | — | 코드 (실기 미확인) |
| 게이트웨이는 S3 주소를 놓고 재시작한 뒤 응답을 확인한다 | `crates/orbivisor-api/src/tasks/ceph.rs::rolling_restart` `crates/orbivisor-api/src/tasks/ceph/s3.rs::restart_gateways` `crates/orbivisor-api/src/tasks/ceph/s3.rs::restart_rgw` `crates/orbivisor-api/src/s3_agent.rs::drain` `crates/orbivisor-api/src/s3_agent.rs::wait_answers` `crates/orbivisor-driver/src/ceph/maintenance.rs::restart_daemon` `crates/orbivisor-driver/src/ceph/rgw.rs::UNIT_TIMEOUT` | `crates/orbivisor-api/tests/ceph_tasks.rs::restarting_a_gateway_waits_for_its_answer` | 시험 |
| 재시작하는 OSD 노드에는 그동안만 noout을 건다 | `crates/orbivisor-api/src/tasks/ceph.rs::rolling_restart` `crates/orbivisor-api/src/tasks/ceph.rs::fresh_noout` `crates/orbivisor-driver/src/ceph/maintenance.rs::noout_group` | `crates/orbivisor-api/tests/ceph_tasks.rs::rolling_restart_goes_daemon_by_daemon` | 시험 (실기 미확인) |
| 다른 노드의 데몬은 그 노드의 Task가 다시 켠다 | `crates/orbivisor-api/src/tasks/ceph.rs::restart_on` `crates/orbivisor-api/src/tasks/ceph.rs::NODE_RESTART_LIMIT` `crates/orbivisor-api/src/tasks/ceph.rs::run_on` | — | 코드 (실기 미확인) |
| 올리기는 노드마다 처음 다시 켜기 전에 Ceph 꾸러미만 올린다 | `crates/orbivisor-driver/src/ceph/maintenance.rs::upgrade_packages` `crates/orbivisor-api/src/tasks/ceph.rs::rolling_restart` `crates/orbivisor-api/src/tasks/ceph.rs::install_failed` `crates/orbivisor-api/src/tasks/ceph.rs::node_restart` `crates/orbivisor-api/src/tasks/ceph/fs.rs::restart_mds` | `crates/orbivisor-api/tests/ceph_tasks.rs::rolling_restart_goes_daemon_by_daemon` `crates/orbivisor-driver/src/ceph/maintenance.rs::upgrades_packages` `crates/orbivisor-api/tests/ceph_tasks.rs::rolling_restart_ends_with_the_metadata_servers` `crates/orbivisor-api/tests/ceph_tasks.rs::restarting_a_gateway_waits_for_its_answer` | 시험 (실기 미확인) |
| 유지보수에 들어가기 전에 Ceph에 멈춰도 되는지 묻는다 | `crates/orbivisor-api/src/ceph.rs::check_ok_to_stop` `crates/orbivisor-api/src/drain.rs::set_node_maintenance` `crates/orbivisor-api/src/drain.rs::start_drain` `crates/orbivisor-api/src/drain.rs::drain_node` `crates/orbivisor-api/src/resources.rs::update_node` `crates/orbivisor-api/src/ceph.rs::STOP_CHECKS` `crates/orbivisor-api/src/ceph_fs.rs::made` `crates/orbivisor-driver/src/ceph/lifecycle.rs::admin` | `crates/orbivisor-api/tests/ceph.rs::maintenance_asks_ceph_first` `crates/orbivisor-api/tests/ceph.rs::maintenance_of_a_metadata_server_node` `crates/orbivisor-api/tests/ceph.rs::the_last_gateway_node_warns_before_maintenance` | 시험 (실기 미확인) |
| 유지보수 중인 OSD 노드에는 noout을 걸어 둔다 | `crates/orbivisor-api/src/ceph_agent.rs::sync_noout` `crates/orbivisor-api/src/ceph_agent.rs::NOOUT_EVERY` `web/src/ceph/CephStatusView.tsx::CephStatusView` `crates/orbivisor-api/src/ceph_agent.rs::ceph_changed` | — | 코드 (실기 미확인) |
| Ceph 관리 일은 mon 노드가 정해 둔 것만 한다 | `crates/orbivisor-api/src/ceph.rs::run_admin` `crates/orbivisor-api/src/ceph.rs::CephPeerSource` `crates/orbivisor-peer/src/ceph.rs::CephAdminRequest` `crates/orbivisor-types/src/ceph.rs::CephAdminOp` `crates/orbivisor-driver/src/ceph/lifecycle.rs::admin` `crates/orbivisor-types/src/ceph.rs::mds_name` `crates/orbivisor-api/src/ceph.rs::S3_TIMEOUT` `crates/orbivisor-types/src/ceph.rs::is_s3` | — | 코드 |
| 수명 관리 Task는 노드마다 하나씩 끝까지 돈다 | `crates/orbivisor-api/src/tasks.rs::queue` `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-types/src/task.rs::is_ceph` | — | 코드 |
| CLI는 대상 이름을 다시 쳐야 지운다 | `crates/orbivisorctl/src/ceph.rs::confirm` `crates/orbivisorctl/src/ceph.rs::confirmed` `crates/orbivisorctl/src/ceph.rs::started` `crates/orbivisorctl/src/ceph.rs::daemon_remove` `crates/orbivisorctl/src/ceph.rs::wait` `crates/orbivisorctl/src/client.rs::CEPH_WAIT` | — | 코드 |
| 웹은 이름을 다시 쳐야 데몬을 빼고 바꾼다 | `web/src/ceph/lifecycle.tsx::OsdActions` `web/src/ceph/lifecycle.tsx::OsdReplaceDialog` `web/src/ceph/lifecycle.tsx::DaemonActions` `web/src/ceph/lifecycle.tsx::CephRestartButton` `web/src/ceph/CephPage.tsx::CephPage` `web/src/ceph/CephStatusView.tsx::CephStatusView` | `web/src/ceph/CephPage.test.tsx` | 시험 |

## 확인 메모

- **계보** — 계획 195의 게이트웨이도 차례 재시작과 유지보수, 데몬 간 작업 충돌 검사에 포함된다.
- **문서와 코드의 차이** — `docs/guide/storage.md`의 차례 재시작 설명은 이름이 `ceph`로 시작하는 꾸러미만 언급한다. 게이트웨이에서는 `radosgw`도 올린다.
- **시험이 없는 시나리오** — 전체 차례에서 MDS 뒤에 게이트웨이를 재시작하는 순서, 게이트웨이의 미설치와 다른 데몬을 함께 올리는 경우, S3 관리 호출의 한도는 코드로 확인했다.
- **남은 의문** — 결함 의심 `Q-2064`. 유지보수 검사는 다른 게이트웨이 한 대의 상태만 본다. 두 노드가 서로 다른 서브넷의 주소를 하나씩만 맡는 경우 한 노드를 비우면 그 주소를 이어받을 노드가 없을 수 있다(`crates/orbivisor-api/src/ceph.rs::check_ok_to_stop`, `crates/orbivisor-api/src/ceph_s3.rs::check_places`, `crates/orbivisor-api/src/vip.rs::S3Places`). 코드 대조로 확인했고 실제 인계를 시험하지 않았다.
- **계보**:
  - 계획 194의 CephFS 1단계에서 MDS의 유지보수 전 확인, 패키지 업그레이드와 차례 재시작을 추가했다.
  - 계획 56(Ceph 자동 구성)은 빼기·디스크 교체·`noout`을 "넣지 않은 것"으로 남겼다.
  - 계획 130-2가 OSD 빼기·바꾸기, mon·mgr 빼기, 노드 사이 RPC `CephAdmin`, 기능 `ceph-lifecycle`을 만들었다.
  - 계획 130-3이 유지보수 전 확인, `noout` 맞추기, 차례 재시작, 기능 `ceph-maintenance`를 만들었다. 이미 유지보수 중인 노드의 OSD를 함께
    묻는 것, 재시작 중에 `noout`을 풀지 않는 것, Ceph 꾸러미가 없으면 올리지 않는 것은 그 보안 검토에서 더해졌다.
- **실기 확인**: 계획 130의 결과 절은 실험실에 Ceph가 없어 확인하지 않았고, 실제 Ceph는 CI의 한 노드 작업(풀·`osd perf`)만 본다고 적었다.
  `crates/orbivisord/tests/ceph.rs`에도 빼기·바꾸기·차례 재시작·`noout`은 없다. Ceph 명령을 실제로 돌리는 흐름에 "실기 미확인"을 붙였다.
- **문서와 코드의 차이**:
  - 안내서의 차례 재시작은 CephFS가 있을 때 MDS를 다시 켠다고 설명한다. 실제로는 `keys.fs`가 없어도 기록된 MDS를 재시작한다. 이때 활성 서버를 뒤로 미루거나 서버 수 회복을 기다리지는 않는다(`crates/orbivisor-api/src/tasks/ceph/fs.rs::restart_mds`).
  - `docs/guide/storage.md` 유지보수와 Ceph — `noout`을 "20초마다와 노드가 바뀔 때" 맞춘다 — 코드는 20초마다와 `Ceph`·`StoragePool` 리소스가 바뀔 때
    맞추고, 노드의 변경은 기다리지 않는다.
  - 계획 130 단계 2 — mon은 저장소를 옮긴 뒤 Raft `mons`에서, mgr은 키를 지운 뒤 디렉터리를 옮긴다 — 코드는 mon을 `mons`에서 먼저 빼고
    유닛을 멈추며, mgr은 디렉터리를 먼저 옮기고 키를 지운다.
  - 계획 130 보안 — `CephAdmin`이 받는 일에 `noout`이 있다 — RPC에는 없고, mon 노드의 에이전트와 Task가 직접 건다.
  - `docs/guide/storage.md` 유지보수와 Ceph — DPM도 Ceph에 묻고 안 된다고 하면 재우지 않는다 — DPM은 mon·mgr·OSD·MDS·S3 게이트웨이 노드를 Ceph에 묻기 전에 제외한다(`crates/orbivisor-api/src/node_power.rs::collect`, `crates/orbivisor-types/src/dpm.rs::cheap_rules`).
  - `docs/guide/storage.md` 유지보수와 Ceph — `force`는 감사 기록에 `(force)`로 남는다 — 유지보수 API만 그렇고, 비우기와 노드 쓰기는 다른
    문구다(`crates/orbivisor-api/src/drain.rs::drain_node`, `crates/orbivisor-api/src/resources.rs::update_node`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - MDS·파일 시스템 Task와 재시작의 충돌, MDS 오프라인 거절, admin 키링 정리 자체의 실패 경고는 코드로 확인했다. `rolling_restart_ends_with_the_metadata_servers`는 한 노드의 mon·mgr·MDS 순서와 업그레이드 횟수를 단언한다. 대기 서버 우선순위와 복구 대기는 직접 단언하지 않는다.
  - 모든 노드가 기능을 알릴 때만 받는다: 시험은 앞 판이 그 기능을 모를 때만 도는 단언이다(시험 기능 `upgrade-it`).
    CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않고, 이 요구사항의 시험 근거는 이 단언뿐이다(대장 `Q-1791`). 디스크 바꾸기와 mon·mgr
    빼기의 거절은 단언하지 않는다.
  - 모니터는 정족수를 지킬 수 있을 때만 뺀다: "마지막 모니터"의 `force=true`, "모니터가 없거나 꺼진 노드"의 `node_offline`, "둘에서 하나로",
    "Ceph 상태를 읽지 못한다".
  - 마지막 매니저는 force가 있어야 뺀다: "매니저가 둘이다", "매니저가 없거나 꺼진 노드".
  - 매니저 빼기는 유닛과 키와 기록을 함께 치운다: 디렉터리의 이름 바꾸기(시험은 mgr 디렉터리를 만들지 않는다).
  - 모니터·매니저 일과 차례 재시작은 클러스터에서 하나씩만 한다: "도는 Task의 노드가 꺼졌다". 자리 놓기와 두 노드의 API로 함께 온 요청은
    mgr 더하기로만 시험한다.
  - 차례 재시작은 데몬 노드가 모두 켜져 있고 Ceph가 HEALTH_ERR이 아닐 때 받는다: "OSD 노드가 꺼져 있다", "Ceph 상태를 읽지 못한다", mon이 아닌
    노드가 받은 요청. "모르는 칸"은 시험이 4xx인 것만 본다.
  - 재시작하는 OSD 노드에는 그동안만 noout을 건다: 다시 켜기가 실패했을 때 풀기, "noout을 걸지 못한다", "Task를 돌리던 노드가 멈춘다".
  - 올리기는 노드마다 처음 다시 켜기 전에 Ceph 꾸러미만 올린다: "Ceph 꾸러미가 목록에 없다", "꾸러미를 올리지 못한다".
  - 유지보수에 들어가기 전에 Ceph에 멈춰도 되는지 묻는다: Ceph에 묻지 못했을 때의 409, 감사 로그의 설명 셋, "이미 유지보수 중인 노드를
    비운다", "한 API에 함께 온 유지보수 요청".
  - 웹은 이름을 다시 쳐야 데몬을 빼고 바꾼다: 디스크 바꾸기와 mon·mgr 빼기("셋에서 둘로 줄인다"), "동작을 보이지 않는 때".
  - 근거를 `코드`로 둔 요구사항에도 일부만 보는 시험이 있다: `rolling_restart_goes_daemon_by_daemon`은 노드 하나에서 다시 켜는 차례만 보고
    기다림은 보지 않고, `admin_operations_run_fixed_commands`는 명령과 EBUSY 풀이만, `removal_needs_the_exact_name`은 이름 비교만 본다.
- **다루지 않는 것**:
  - MDS 더하기·빼기와 파일 시스템 만들기는 `ceph-fs`
  - OSD 더하기, OSD 빼기와 디스크 바꾸기의 확인과 Task, 디스크를 비었다·쓰는 중으로 가르는 규칙 — `ceph-osds`(권한·기능 확인·준비된 Ceph·관리
    일·CLI와 웹의 확인처럼 mon·mgr 빼기와 함께 쓰는 규칙은 여기에 있다)
  - 부트스트랩, mon·mgr 더하기(자리 `pending`의 60초 유예 포함), 상태 읽기와 캐시, 클라이언트 설정 쓰기 — `ceph-setup`
  - 풀 만들기·정책과 CRUSH 계층 — `ceph-pools`, 클라이언트 키 교체 — `ceph-keys`
  - 유지보수·비우기 API 자체와 그 권한 — `node-maintenance`, 호스트 종료 정책(Ceph에 묻지 않고 비운다) — `host-shutdown`, 노드 재우기 — `dpm`
  - 클러스터 업그레이드가 노드를 유지보수에 넣고 비우는 차례(Ceph에 묻지 않는다 — 남은 의문 참고) — `cluster-upgrade`
  - 클러스터에서 뺀 노드를 `Ceph` 기록에서 빼고 손으로 치울 명령을 알리기 — `cluster-membership`
  - Task의 조회·줄·꺼진 노드의 Task 끝내기의 공통 규칙 — `tasks`, 감사 로그의 저장 — `audit-log`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 도중에 실패한 일을 API로 이어서 할 수 없는 때가 있다. 지금 동작 — purge 뒤 디스크 지우기나 `osd_nodes` 고치기에서 실패하면
    다시 부른 빼기는 404(상태에 OSD가 없음), monmap과 `mons`에서 뺀 뒤 유닛 멈추기에서 실패하면 다시 부른 mon 빼기도 404, 새 디스크에 OSD가
    만들어진 뒤 up을 기다리다 실패하면 같은 디스크로 다시 부른 바꾸기는 409 `disk_in_use`다. 의심하는 까닭 — 안내서는 다시 불러도 이미 된
    단계를 건너뛰고 이어진다고 하고, 실행기에는 이 세 경우를 잇는 갈래가 있지만 API의 확인이 먼저 막는다. 앵커 —
    `crates/orbivisor-api/src/ceph.rs::osd_and_node`, `crates/orbivisor-api/src/ceph.rs::remove_mon`,
    `crates/orbivisor-api/src/ceph.rs::check_new_disk`, `crates/orbivisor-api/src/tasks/ceph.rs::replace_osd`.
  - 결함 의심: 시간을 넘긴 하위 Task가 뒤늦게 데몬을 다시 켤 수 있다. 지금 동작 — 다른 노드의 `ceph-node-restart`가 60분 안에 끝나지 않으면
    차례 재시작만 실패하고 하위 Task는 남는다. 그 노드의 줄에 데이터가 옮겨지기를 기다리는 `ceph-osd-remove`가 있으면(24시간까지) 하위
    Task는 `pending`으로 있다가 나중에 `noout`과 정족수 기다림 없이 돈다. `check_busy`는 `ceph-node-restart`를 세지 않아 그사이 mon 빼기나 새
    차례 재시작도 받는다. 의심하는 까닭 — 안내서는 한 노드씩 하고 실패하면 그 자리에서 멈춘다고 한다. 앵커 —
    `crates/orbivisor-api/src/tasks/ceph.rs::run_on`, `crates/orbivisor-api/src/ceph.rs::check_busy`,
    `crates/orbivisor-api/src/tasks.rs::queue`.
  - 결함 의심: 사람이 같은 CRUSH 호스트에 건 `noout`도 풀린다. 지금 동작 — 유지보수와 차례 재시작은 이미 걸려 있는지 보지 않고 걸고, 끝나면
    `unset-group`으로 푼다. 의심하는 까닭 — 안내서와 `ceph_agent.rs`의 주석은 사람이 건 `noout`은 건드리지 않는다고 한다(클러스터 전체
    `noout`은 건드리지 않는다). 앵커 — `crates/orbivisor-api/src/ceph_agent.rs::sync_noout`,
    `crates/orbivisor-api/src/tasks/ceph.rs::rolling_restart`.
  - 결함 의심: `zap` 없이 뺀 OSD를 노드가 아직 있는 OSD로 본다. 지금 동작 — 디스크의 LVM이 남아 `ceph-volume lvm list`에 purge한 번호가 있다.
    노드의 마지막 OSD였어도 `osd_nodes`에 노드가 남고, 차례 재시작은 그 번호의 `ceph-osd@ID`도 다시 켜고 Ceph에서 up이 되기를 기다리다
    실패한다. 디스크를 손으로 지울 때까지 차례 재시작이 매번 거기서 멈춘다. 의심하는 까닭 — 계획 130은 노드의 마지막 OSD면 `osd_nodes`에서
    뺀다고 하고, `zap`은 고르는 값인데 고르지 않으면 다른 기능이 막힌다. 앵커 — `crates/orbivisor-driver/src/ceph/lifecycle.rs::has_local_osds`,
    `crates/orbivisor-driver/src/ceph/maintenance.rs::local_osd_ids`, `crates/orbivisor-api/src/tasks/ceph.rs::node_restart`.
  - 결함 의심: 차례 재시작이 풀지 못한 `noout`이 조용히 남는다. 지금 동작 — `unset-group`이 실패하면 노드의 로그에 경고만 남기고 계속하며 Task는
    `succeeded`로 끝날 수 있다. `Ceph` 상태의 `noout`에 적지 않으므로 에이전트도 풀지 않는다. 의심하는 까닭 — 안내서는 Task를 돌리던 노드가 죽은
    때만 남을 수 있다고 하고, 걸기가 실패한 갈래는 noout이 남지 않게 되돌린다. 앵커 —
    `crates/orbivisor-api/src/tasks/ceph.rs::rolling_restart`.
  - 결함 의심(대장 `Q-125`): 클러스터 업그레이드가 Ceph에 묻지 않고 노드를 차례로 유지보수에 넣는다. 지금 동작 — `set_maintenance_to`를 바로 불러
    `ok-to-stop`을 묻지 않고, 노드가 돌아오면 온라인·쿼럼·판·기능만 보고 유지보수를 푼 뒤 PG가 회복되기를 기다리지 않고 다음 노드로 간다.
    의심하는 까닭 — 손으로 하는 유지보수·비우기와 차례 재시작이 막는 상황(PG 멈춤, mon 정족수 잃음)을 이 길은 확인하지 않고, 안내서도 묻지 않는
    길로 호스트 종료 정책만 든다. 앵커 — `crates/orbivisor-api/src/cluster_upgrades/manager.rs::act`,
    `crates/orbivisor-types/src/upgrade.rs::health_problems`, `crates/orbivisor-api/src/ceph.rs::check_ok_to_stop`.
  - 서로 다른 노드의 API로 함께 온 요청은 하나씩 확인하지 않는다. 같은 OSD의 빼기 둘이 모두 202가 되거나(`OSD_REQUESTS`), 두 노드의 유지보수가
    서로를 세지 않고 모두 지나갈 수 있다(`STOP_CHECKS`). 코드 주석과 계획 130은 "이 API에서"라고 적어 알고 둔 한계로 보이지만 안내서에는 없다.
  - OSD 빼기·바꾸기와 차례 재시작은 서로 막지 않는다. 옮겨지는 데이터 때문에 재시작의 PG 기다림(30분)이 실패할 수 있는데, 의도인지 적은
    문서를 찾지 못했다.
  - OSD 빼기는 24시간까지 기다리는데 CLI는 2시간만 기다린다. 의도인지 확인하지 못했다.
  - mon이 monmap에서만 빠지고 `mons`에는 남은 채 끊겼을 때 다시 부른 Task의 `ceph mon ok-to-rm`이 어떻게 답하는지는 실제 Ceph가 없어 보지
    못했다.
