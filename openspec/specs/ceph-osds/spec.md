# ceph-osds

> 기준 main `419a61f6` (2026-12-30) · 도메인 storage · 계보 계획 56, 130, 194 · 안내서 `docs/guide/storage.md#ceph-자동-구성`

## Purpose

Ceph OSD 관리는 Orbivisor가 세운 Ceph에 노드의 디스크로 OSD를 더하고, OSD를 빼고, OSD의 디스크를 같은 번호로 바꾸는 일이다. 노드의 디스크를
OSD로 쓸 수 있는지도 여기서 본다. 바깥 장비 없이 노드의 디스크로 공유 스토리지를 만들고 고치려는 관리자가 API·CLI·웹으로 쓴다.

## Requirements

### Requirement: 노드 디스크는 그 노드에서 바로 읽는다

API는 `GET /nodes/{key}/disks`에 그 노드의 최상위 디스크를 그 자리에서 읽어 답하고, 읽을 수 없는 노드면 까닭에 맞는 오류로 거절해야 한다(SHALL).

#### Scenario: 디스크 목록

- **WHEN** `GET /nodes/node1/disks`를 부른다
- **THEN** 200이고 디스크마다 `path`, `size_bytes`, `rotational`, `state`(`available`, `wipeable`, `in-use`)가 있으며 있으면 `by_id`,
  `model`, `serial`과 `reasons`나 `reason`이 있다

#### Scenario: 읽을 수 없는 노드

- **WHEN** 노드가 위트니스거나, 다른 노드인데 오프라인이거나, 이 RPC를 모르는 옛 판이거나, 디스크를 읽지 못한다(다른 노드면 20초 안에 답하지
  못한 것도)
- **THEN** 차례로 409 `node_unavailable`, 409 `node_offline`, 409 `cluster_upgrading`, 503 `node_unreachable`이다
- **AND** 없는 노드는 바꾸는 요청의 400과 달리 404 `not_found`다

#### Scenario: Ceph를 세우기 전

- **GIVEN** Ceph가 없고 노드에 `pvs`·`lvs`·`ceph-volume`이 설치돼 있지 않다
- **WHEN** `GET /nodes/node1/disks`를 부른다
- **THEN** 200이고 `lsblk`가 보인 디스크가 모두 있다

### Requirement: CLI의 디스크 목록은 OSD로 쓸 수 있는지를 보인다

CLI는 `node disks`에서 노드의 디스크마다 OSD로 쓸 수 있는지와 그 까닭을 표의 한 줄로 보여야 한다(SHALL).

#### Scenario: 디스크 표

- **WHEN** `node disks node2`를 돌린다
- **THEN** 열은 `DEVICE`, `BY-ID`, `SIZE`, `TYPE`, `MODEL`, `STATE`이고 상태 칸은 `available`, `wipeable: <까닭들>`, `in use: <까닭>`
  가운데 하나다
- **AND** `-o json`이면 API의 답을 그대로 낸다

### Requirement: 쓰는 중인 디스크는 지우기로도 쓰지 않는다

노드는 디스크를 `available`(빈 디스크), `wipeable`(지우면 쓸 수 있음), `in-use`(지우기로도 쓸 수 없음)로 가르고 시스템·마운트·풀·OSD로 쓰는
디스크를 늘 `in-use`로 보아야 한다(SHALL).

#### Scenario: 쓸 수 없는 디스크

- **WHEN** 디스크가 읽기 전용, 이동식, 5 GiB 미만, 마운트됨, 스왑, ZFS 풀 멤버, 소프트웨어 RAID 멤버, 이 Ceph의 OSD, Orbivisor LVM 풀의 VG,
  열린 LV가 있는 VG, 다른 디스크에 걸친 VG 가운데 하나다
- **THEN** `state`는 `in-use`이고 `reason`이 하나 있다(예: `system disk (/ is on it)`, `smaller than 5 GiB`, `osd.0 of this Ceph cluster`)

#### Scenario: 지워야 쓰는 디스크

- **WHEN** 디스크에 마운트되지 않은 파티션과 파일 시스템, 풀이 아닌 닫힌 VG, 다른 Ceph의 흔적이 있다
- **THEN** `state`는 `wipeable`이고 `reasons`에 까닭이 모두 있다(예: `gpt partition table`, `1 partition(s)`,
  `ext4 filesystem on /dev/sdc1`)

#### Scenario: 루프 장치

- **WHEN** 노드에 루프 장치가 있다
- **THEN** 시험용 설정 `[ceph] allow_loop_devices`를 켰을 때만 목록에 보인다

### Requirement: OSD 요청은 디스크를 확인하고 바뀌지 않는 이름으로 적는다

API는 `POST /ceph/osds`를 받으면 노드의 디스크 목록에서 그 디스크를 확인하고 쓸 수 있을 때만 by-id 경로(없으면 장치 경로)를 적은 Task
`ceph-osd-add`를 만들어야 한다(SHALL).

#### Scenario: 디스크가 없거나 쓰는 중이다

- **WHEN** 목록에 없는 `/dev/sdz`를, 그리고 시스템 디스크 `/dev/sda`를 `wipe`를 켜고 보낸다
- **THEN** 앞은 400 `invalid_request`, 뒤는 409 `disk_in_use`다

#### Scenario: 비지 않은 디스크

- **GIVEN** `/dev/sdc`가 `wipeable`이다
- **WHEN** `wipe` 없이 보낸다
- **THEN** 409 `disk_not_empty`이고 문구에 지울 것들과 `pass wipe to erase it`이 있다

#### Scenario: 받은 요청

- **GIVEN** `/dev/sdc`에 `/dev/disk/by-id/wwn-…` 링크가 있다
- **WHEN** `{"node": "node1", "device": "/dev/sdc", "wipe": true}`를 보낸다
- **THEN** 202이고 `spec.op.device`는 by-id 경로다
- **AND** 감사 로그의 설명은 `ceph osd add node1 /dev/sdc (wipe)`다

#### Scenario: 아직 준비되지 않은 Ceph

- **GIVEN** `phase`가 `bootstrapping`이다
- **WHEN** `POST /ceph/osds`를 부른다
- **THEN** 디스크를 읽지 않고 409 `ceph_not_ready`다

### Requirement: OSD Task는 디스크를 다시 가르고 OSD가 up이 된 뒤 끝난다

노드는 `ceph-osd-add`를 실행하면 디스크를 다시 갈라 쓸 수 없으면 실패하고, 새 OSD가 `ceph osd tree`에서 up이 된 뒤에만 그 노드를 `osd_nodes`에
더해야 한다(SHALL).

#### Scenario: 그사이 쓰는 중이 됐다

- **WHEN** Task가 시작할 때 디스크가 `in-use`다
- **THEN** `/dev/sda cannot hold an OSD: system disk (/ is on it)`처럼 실패하고 디스크를 지우지 않는다

#### Scenario: 지우고 만든다

- **GIVEN** 디스크가 `wipeable`이고 Task의 `wipe`가 참이다
- **WHEN** Task가 돈다
- **THEN** `ceph-volume lvm zap --destroy`(10분 한도) 뒤 `ceph-volume lvm create --bluestore`(15분 한도)로 OSD를 만든다

#### Scenario: OSD가 올라오지 않는다

- **WHEN** OSD 유닛은 2분 안에 active가 됐는데 그 뒤 5분 안에 `ceph osd tree`에서 up이 되지 않는다
- **THEN** `OSD 3 did not come up: its unit is active but ceph osd tree does not show it up`으로 실패하고 `osd_nodes`는 그대로다

#### Scenario: 이미 만든 OSD를 다시 더한다

- **GIVEN** 앞 Task가 `/dev/sdb`에 이 Ceph의 OSD를 만들어 두었다
- **WHEN** 같은 디스크로 Task가 다시 돈다
- **THEN** 새로 만들지 않고 그 OSD만 켠 뒤 up을 기다린다

#### Scenario: 만들다 멈춘 OSD를 켤 수 없다

- **GIVEN** 앞 Task가 `/dev/sdb`에 osd.3을 만들다 멈춰 `ceph-volume lvm activate`가 실패한다
- **WHEN** 같은 디스크로 Task가 다시 돈다
- **THEN** 오류에 손으로 치우는 명령 `ceph osd purge 3 --yes-i-really-mean-it; ceph-volume lvm zap --destroy /dev/sdb`가 있다

### Requirement: ceph-volume은 Python 호환 설정으로 실행한다

노드는 `ceph-volume`을 부를 때 `PYTHONPATH=/usr/share/orbivisor/ceph-volume`과 `PYTHONDONTWRITEBYTECODE=1`을 함께 설정해야 한다(SHALL).

#### Scenario: OSD를 만들거나 부팅 때 켠다

- **WHEN** 노드가 `ceph-volume lvm create`를 실행하거나 꾸러미가 설치한 `ceph-volume@.service` 덧붙임을 읽는다
- **THEN** 두 환경 변수가 모두 설정된다
- **AND** 루프 장치를 허용한 드라이버는 `CEPH_VOLUME_ALLOW_LOOP_DEVICES=1`도 넘긴다

#### Scenario: Python에서 EntryPoints.get을 제공하지 않는다

- **WHEN** 호환 디렉터리의 `sitecustomize.py`가 `importlib.metadata.EntryPoints`에서 `get`을 찾지 못한다
- **THEN** 해당 클래스가 있으면 `get(group, default)`에서 `select(group=group)`을 호출하도록 추가하고 기존 `get`은 유지한다

### Requirement: CLI의 디스크 지우기는 장치 이름으로 확인한다

CLI는 `ceph osd add --wipe`에 `--yes`가 없으면 노드의 디스크 목록에 있는 디스크만 터미널에서 이름을 다시 치게 해 확인하고, 터미널이 아니면
그만두어야 한다(SHALL).

#### Scenario: 이름을 다시 친다

- **GIVEN** `/dev/sdb`가 목록에 있다
- **WHEN** 확인 질문에 `/dev/sdb`, `sdb`, 그 by-id 경로 가운데 하나를 친다
- **THEN** 확인한 디스크의 by-id 경로(없으면 장치 경로)로 요청을 보낸다. 다른 글이면 `cancelled`로 끝난다

#### Scenario: 목록에 없는 디스크

- **WHEN** 목록에 없는 장치에 `--yes` 없이 `--wipe`를 준다
- **THEN** 요청을 보내지 않고 `node disks`로 확인하라는 오류로 끝난다
- **AND** `--yes`를 함께 주면 준 이름 그대로 요청을 보내고 API가 400으로 거절한다

### Requirement: CLI는 새로 만든 OSD의 번호를 알린다

CLI는 `ceph osd add`가 만든 Task가 성공하면 Ceph 상태를 새로 읽어 그 노드의 그 장치에 있는 OSD의 번호와 up인지를 알려야 한다(SHALL).

#### Scenario: OSD가 섰다

- **GIVEN** `node2`의 CRUSH 호스트 이름이 `node2`다
- **WHEN** `ceph osd add node2 /dev/sdb`가 만든 Task가 성공하고 상태에 `node2`의 `/dev/sdb`에 있는 osd.0이 up이다
- **THEN** stdout에 `ceph: osd.0 on node2 /dev/sdb is up`이 나온다

#### Scenario: 상태를 읽지 못한다

- **WHEN** Task는 성공했는데 상태를 읽지 못하거나 그 장치의 OSD가 상태에 없다
- **THEN** `ceph: OSD on node2 /dev/sdb created`만 알리고 성공으로 끝난다

### Requirement: OSD의 노드는 지금 읽은 상태로 정한다

API는 OSD 빼기·바꾸기에서 Ceph 상태를 캐시 없이 새로 읽어 OSD를 찾고, 그 노드를 CRUSH 호스트 이름과 같은 이름의 노드나 OSD 주소를 혼자
가진 노드로 정하되 둘이 다른 노드를 가리키거나 어느 쪽도 찾지 못하면 409 `ceph_unknown_host`로 거절해야 한다(SHALL).

#### Scenario: 없는 OSD

- **WHEN** 상태에 없는 번호로 `POST /ceph/osds/9/remove`를 부른다
- **THEN** 404이고 메시지는 `osd.9 not found`다

#### Scenario: 호스트 이름이 노드 이름과 다르다

- **GIVEN** OSD의 CRUSH 호스트가 `ms-kim-vm-2`이고 그 주소를 가진 노드는 `svc02` 하나다
- **WHEN** 그 OSD를 뺀다
- **THEN** 노드는 `svc02`로 정해진다

#### Scenario: 노드를 정할 수 없다

- **GIVEN** CRUSH 호스트 이름은 노드 `b`인데 OSD 주소는 노드 `svc01`의 것이다
- **WHEN** 그 OSD를 뺀다
- **THEN** 409 `ceph_unknown_host`이고 메시지는 손으로 빼라고 알린다

#### Scenario: 노드가 꺼져 있거나 상태를 읽지 못한다

- **WHEN** OSD의 노드가 오프라인일 때, 그리고 어느 mon 노드에서도 상태를 읽지 못할 때 빼기를 부른다
- **THEN** 앞은 409 `node_offline`, 뒤는 503 `ceph_unreachable`이다(마지막으로 읽은 상태로 판단하지 않는다)

### Requirement: 같은 OSD의 빼기와 바꾸기는 하나씩만 한다

API는 OSD `id`의 `ceph-osd-remove`나 `ceph-osd-replace` Task가 끝나지 않았으면 같은 OSD의 빼기·바꾸기를 409 `ceph_busy`로 거절하고, 한
노드의 API에 함께 온 OSD 빼기·바꾸기는 하나씩 확인해야 한다(SHALL).

#### Scenario: 거듭 뺀다

- **GIVEN** osd.3의 `ceph-osd-remove` Task가 끝나지 않았다
- **WHEN** `POST /ceph/osds/3/remove`를 다시 부른다
- **THEN** 409 `ceph_busy`이고 메시지에 도는 Task의 id가 있다
- **AND** 이 확인은 OSD와 노드를 찾은 뒤라, osd.3이 이미 상태에서 빠졌으면 404, 그 노드가 꺼졌으면 409 `node_offline`이 먼저다

### Requirement: 사본을 둘 호스트가 모자라면 OSD를 빼지 않는다

API는 뺄 OSD 말고는 그 호스트에 up·in OSD가 없고, 뺄 OSD를 세지 않은 up·in OSD의 호스트 수가 어느 풀의 복제 수(`size`)보다 적으면 OSD
빼기를 409 `ceph_not_safe`로 거절해야 한다(SHALL).

#### Scenario: 호스트의 마지막 OSD

- **GIVEN** osd.0은 `node1`의 하나뿐인 up OSD이고, 빼면 up OSD가 있는 호스트는 `node2`뿐이며 풀 `vmpool`은 사본이 셋이다
- **WHEN** `POST /ceph/osds/0/remove`를 부른다
- **THEN** 409 `ceph_not_safe`이고 메시지에 `pool vmpool keeps 3 copies`가 있다

#### Scenario: 같은 호스트에 다른 OSD가 있다

- **GIVEN** `node2`에 up OSD가 둘이다
- **WHEN** `{"zap": true}`로 `POST /ceph/osds/3/remove`를 부른다
- **THEN** 202이고 답은 `node2`에서 도는 Task `ceph-osd-remove`(`id` 3, `zap` true)다
- **AND** 감사 로그의 설명은 `ceph osd remove 3 on node2 (zap)`이다

### Requirement: OSD는 데이터가 다 옮겨진 뒤에만 멈추고 지운다

노드는 `ceph-osd-remove` Task에서 OSD를 out으로 바꾸고 Ceph가 `safe-to-destroy`라고 답할 때까지 기다린 뒤에만 유닛을 멈추고
purge해야 한다(SHALL).

#### Scenario: 데이터가 옮겨지는 동안

- **GIVEN** `ceph osd safe-to-destroy 0`이 `OSD(s) 0 have 3 pgs currently mapped to them.`으로 아직이라고 답한다
- **WHEN** osd.0을 빼는 Task가 돈다
- **THEN** 진행률의 단계는 `waiting-for-data`이고 `ceph-osd@0`은 멈추지 않는다
- **AND** 안전하다는 답이 오면 `systemctl disable --now ceph-osd@0`, `ceph osd purge 0` 차례로 한다

#### Scenario: 그 노드의 마지막 OSD

- **GIVEN** `zap`을 골라 뺀 뒤 노드의 `ceph-volume lvm list`에 이 클러스터의 OSD가 하나도 없다
- **WHEN** Task가 끝난다
- **THEN** `Ceph` 상태의 `osd_nodes`에서 그 노드가 빠진다

#### Scenario: Ceph에 이미 없는 OSD

- **GIVEN** Ceph가 out과 purge에 `osd.0 does not exist`라고 답한다
- **WHEN** osd.0을 빼는 Task가 돈다
- **THEN** 그 단계를 된 것으로 보고 Task는 `succeeded`로 끝난다

#### Scenario: 유닛을 멈춘 직후

- **GIVEN** 유닛을 멈췄지만 Ceph가 osd.0을 아직 up으로 보고 purge를 거절한다(오류에 `not down`, `still up`, `EBUSY` 가운데 하나가 있다)
- **WHEN** osd.0을 빼는 Task가 돈다
- **THEN** purge를 5초 간격으로 5분까지 다시 하고, 그 밖의 오류면 바로 실패한다

### Requirement: 옮겨지지 않는 데이터를 끝없이 기다리지 않는다

노드는 `safe-to-destroy`를 기다리는 동안 남은 PG 수가 30분 동안 줄지 않거나(Ceph의 까닭에 PG 수가 없으면 그 글이 30분 동안 바뀌지 않거나)
모두 24시간이 지나면 OSD를 멈추지 않고 Task를 실패로 끝내야 한다(SHALL).

#### Scenario: 옮길 자리가 없다

- **GIVEN** 다른 OSD에 빈 공간이 없어 남은 PG 수가 12에서 줄지 않는다
- **WHEN** 30분이 지난다
- **THEN** Task는 `data is not moving off osd.3`으로 시작하는 오류로 실패한다
- **AND** OSD의 유닛은 그대로 돌고 Ceph에서는 out인 채 남으며, 빼기를 다시 부르면 이어서 기다린다

#### Scenario: 옮겨지지만 24시간이 지난다

- **GIVEN** 남은 PG 수가 200에서 20분마다 하나씩 줄어든다
- **WHEN** 기다린 지 24시간이 지난다
- **THEN** 아직 줄고 있어도 `data is not moving off osd.3`으로 시작하는 같은 오류로 실패한다

#### Scenario: mon 노드에 잠시 닿지 못한다

- **WHEN** 안전한지 묻는 일이 잇달아 실패한다
- **THEN** 다섯 번까지는 5초 간격으로 다시 묻고, 여섯 번째도 실패하면 Task가 그 오류로 실패한다

### Requirement: 뺀 OSD의 디스크만 지운다

노드는 `zap`을 고른 빼기와 디스크 바꾸기에서 `ceph-volume`에 그 OSD의 번호와 OSD fsid를 주어 그 OSD의 논리 볼륨만 지우고, 노드에 그
OSD의 볼륨이 없으면 아무것도 지우지 않고 넘어가야 한다(SHALL).

#### Scenario: 번호와 fsid로 지운다

- **GIVEN** 노드의 osd.3은 `/dev/sdb`에 있고 OSD fsid가 `aaaa`다
- **WHEN** osd.3의 디스크를 지운다
- **THEN** 도는 명령은 `ceph-volume lvm zap --destroy --osd-id 3 --osd-fsid aaaa` 하나다

#### Scenario: 디스크를 이미 뽑았다

- **GIVEN** 노드에 osd.4의 볼륨이 없다
- **WHEN** osd.4의 디스크를 지운다
- **THEN** 지우는 명령 없이 넘어가고 Task는 실패하지 않는다

#### Scenario: zap을 고르지 않았다

- **WHEN** `{}`로 OSD를 뺀다
- **THEN** purge까지만 하고 디스크의 LVM은 그대로 둔다

### Requirement: 바꿀 디스크는 비었거나 지우기를 고른 디스크다

API는 `POST /ceph/osds/{id}/replace`에서 OSD 노드의 디스크 목록을 읽지 못하면 503 `node_unreachable`로, `device`가 그 목록에 없으면 400으로,
쓰는 중이면 409 `disk_in_use`로, 비어 있지 않은데 `wipe`가 아니면 409 `disk_not_empty`로 거절해야 한다(SHALL).

#### Scenario: 없는 디스크와 쓰는 중인 디스크

- **GIVEN** `node1`에 `/dev/sdz`는 없고 `/dev/sda`는 쓰는 중이다
- **WHEN** osd.1을 `/dev/sdz`로, 이어서 `/dev/sda`로 바꾼다
- **THEN** 앞은 400 `node "node1" has no disk "/dev/sdz"`, 뒤는 409 `disk_in_use`다

#### Scenario: 비어 있지 않은 디스크

- **GIVEN** `/dev/sdc`에 파티션 표가 있다
- **WHEN** `wipe` 없이 osd.1을 `/dev/sdc`로 바꾼다
- **THEN** 409 `disk_not_empty`이고 메시지에 비어 있지 않은 까닭이 있다

#### Scenario: 받은 요청

- **WHEN** 빈 디스크 `/dev/sdd`로 osd.1을 바꾼다
- **THEN** 202이고 답은 OSD 노드에서 도는 Task `ceph-osd-replace`이며, `device`는 디스크에 by-id 경로가 있으면 그 경로다
- **AND** 감사 로그의 설명은 `ceph osd replace 1 on node1 with /dev/sdd`이고 `wipe`면 뒤에 ` (wipe)`가 붙는다

#### Scenario: 디스크 목록을 읽지 못한다

- **GIVEN** 다른 노드인 `node2`가 온라인으로 보이지만 디스크 목록을 묻는 RPC에 20초 안에 답하지 않는다
- **WHEN** `node2`의 osd.3을 `/dev/sdd`로 바꾼다
- **THEN** 503 `node_unreachable`이고 Task를 만들지 않는다

### Requirement: 디스크 바꾸기는 같은 번호로 OSD를 다시 만든다

노드는 `ceph-osd-replace` Task에서 새 디스크를 다시 확인한 뒤에만 옛 OSD를 빼기와 같은 차례로 빼되 purge 대신 destroy해 번호와 CRUSH
자리를 남기고, 옛 디스크를 지운 다음 새 디스크에 같은 번호로 OSD를 만들어야 한다(SHALL).

#### Scenario: 디스크를 바꾼다

- **WHEN** osd.3을 `/dev/sdd`로 바꾸는 Task가 돈다
- **THEN** out → `safe-to-destroy` 기다리기 → 유닛 멈춤 → `ceph osd destroy 3` → 옛 디스크 지우기 →
  `ceph-volume lvm create --bluestore --data /dev/sdd --osd-id 3` 차례로 한다
- **AND** Task는 새 OSD가 Ceph에서 up이 된 뒤에 끝난다

#### Scenario: 그사이 새 디스크가 쓰이게 됐다

- **GIVEN** 요청을 받은 뒤 `/dev/sdd`가 다른 데 쓰이기 시작했다
- **WHEN** Task가 돈다
- **THEN** 옛 OSD를 out하지 않고 `cannot hold an OSD`가 든 오류로 실패한다

#### Scenario: 새 OSD를 만들지 못한다

- **GIVEN** 옛 osd.3을 destroy하고 옛 디스크를 지운 뒤 새 디스크의 `ceph-volume lvm create`가 실패한다
- **WHEN** Task가 끝난다
- **THEN** Task는 실패하고, purge하지 않았으므로 번호 3과 CRUSH 자리는 Ceph에 남는다
- **AND** 다시 부른 바꾸기는 새 디스크 확인부터 같은 차례를 다시 밟고, 새 디스크에 흔적이 남았으면 `wipe`가 있어야 받는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 노드 디스크는 그 노드에서 바로 읽는다 | `crates/orbivisor-api/src/ceph.rs::list_node_disks` `crates/orbivisor-api/src/ceph.rs::read_disks` `crates/orbivisor-peer/src/client.rs::node_disks` | `crates/orbivisor-api/tests/ceph.rs::adding_osds_checks_the_disk_first` | 시험 |
| CLI의 디스크 목록은 OSD로 쓸 수 있는지를 보인다 | `crates/orbivisorctl/src/ceph.rs::node_disks` `crates/orbivisorctl/src/ceph.rs::disk_rows` `crates/orbivisorctl/src/ceph.rs::disk_state` | `crates/orbivisorctl/src/ceph.rs::disk_table_shows_state_and_reasons` | 시험 |
| 쓰는 중인 디스크는 지우기로도 쓰지 않는다 | `crates/orbivisor-driver/src/ceph/disks.rs::classify` `crates/orbivisor-driver/src/ceph/disks.rs::in_use` `crates/orbivisor-driver/src/ceph/disks.rs::wipe_reasons` | `crates/orbivisor-driver/src/ceph/disks.rs::classifies_system_empty_mounted_and_small_disks` `crates/orbivisor-driver/src/ceph/disks.rs::classifies_lvm_zfs_raid_and_ceph_disks` `crates/orbivisor-driver/src/ceph/disks.rs::disks_of_open_volume_groups_are_in_use` `crates/orbivisor-driver/src/ceph/disks.rs::loop_devices_only_when_allowed` | 시험 |
| OSD 요청은 디스크를 확인하고 바뀌지 않는 이름으로 적는다 | `crates/orbivisor-api/src/ceph.rs::add_osd` `crates/orbivisor-api/src/ceph.rs::check_new_disk` `crates/orbivisor-driver/src/ceph/disks.rs::pick_by_id` | `crates/orbivisor-api/tests/ceph.rs::adding_osds_checks_the_disk_first` | 시험 |
| OSD Task는 디스크를 다시 가르고 OSD가 up이 된 뒤 끝난다 | `crates/orbivisor-api/src/tasks/ceph.rs::add_osd` `crates/orbivisor-driver/src/ceph/host.rs::create_osd_as` `crates/orbivisor-driver/src/ceph/host.rs::wait_osd` | `crates/orbivisor-api/tests/ceph_tasks.rs::adding_osds` `crates/orbivisor-driver/src/ceph/host.rs::wipes_only_when_asked_and_never_disks_in_use` | 시험 |
| ceph-volume은 Python 호환 설정으로 실행한다 | `crates/orbivisor-driver/src/ceph/host.rs::volume` `packaging/ceph-volume/sitecustomize.py::points` `packaging/ceph-volume/orbivisor.conf::Environment` | `crates/orbivisor-driver/src/ceph/host.rs::creates_an_osd_on_an_empty_disk` `crates/orbivisor-driver/src/ceph/host.rs::loop_devices_and_foreign_cluster_osds` | 시험 |
| CLI의 디스크 지우기는 장치 이름으로 확인한다 | `crates/orbivisorctl/src/ceph.rs::osd_add` `crates/orbivisorctl/src/ceph.rs::confirm_wipe` `crates/orbivisorctl/src/ceph.rs::request_device` | `crates/orbivisorctl/src/ceph.rs::wipe_needs_the_device_name_typed_again` `crates/orbivisorctl/src/ceph.rs::wipe_targets_a_listed_disk_and_sends_its_by_id_path` | 시험 |
| CLI는 새로 만든 OSD의 번호를 알린다 | `crates/orbivisorctl/src/ceph.rs::new_osd` `crates/orbivisorctl/src/ceph.rs::ceph` | `crates/orbivisorctl/src/ceph.rs::pool_and_osd_tables` | 시험 |
| OSD의 노드는 지금 읽은 상태로 정한다 | `crates/orbivisor-api/src/ceph.rs::osd_and_node` `crates/orbivisor-api/src/ceph.rs::osd_node_of` `crates/orbivisor-api/src/ceph.rs::status_view` | `crates/orbivisor-api/src/ceph.rs::osd_hosts_map_to_nodes` `crates/orbivisor-api/tests/ceph.rs::removing_and_replacing_osds` | 시험 |
| 같은 OSD의 빼기와 바꾸기는 하나씩만 한다 | `crates/orbivisor-api/src/ceph.rs::osd_and_node` `crates/orbivisor-api/src/ceph.rs::OSD_REQUESTS` | `crates/orbivisor-api/tests/ceph.rs::removing_and_replacing_osds` | 시험 |
| 사본을 둘 호스트가 모자라면 OSD를 빼지 않는다 | `crates/orbivisor-api/src/ceph.rs::check_osd_removable` `crates/orbivisor-api/src/ceph.rs::remove_osd` | `crates/orbivisor-api/tests/ceph.rs::removing_and_replacing_osds` | 시험 |
| OSD는 데이터가 다 옮겨진 뒤에만 멈추고 지운다 | `crates/orbivisor-api/src/tasks/ceph.rs::remove_osd` `crates/orbivisor-api/src/tasks/ceph.rs::admin_retry` `crates/orbivisor-driver/src/ceph/lifecycle.rs::stop_osd` `crates/orbivisor-driver/src/ceph/lifecycle.rs::has_local_osds` | `crates/orbivisor-api/tests/ceph_tasks.rs::removing_an_osd` | 시험 (실기 미확인) |
| 옮겨지지 않는 데이터를 끝없이 기다리지 않는다 | `crates/orbivisor-api/src/tasks/ceph.rs::wait_safe_to_destroy` `crates/orbivisor-api/src/tasks/ceph.rs::pg_count` `crates/orbivisor-api/src/tasks/ceph.rs::SAFE_TO_DESTROY_LIMIT` `crates/orbivisor-driver/src/ceph/host.rs::CephOptions` | — | 코드 (실기 미확인) |
| 뺀 OSD의 디스크만 지운다 | `crates/orbivisor-driver/src/ceph/lifecycle.rs::zap_osd` `crates/orbivisor-api/src/tasks/ceph.rs::remove_osd` | `crates/orbivisor-driver/src/ceph/lifecycle.rs::zaps_only_the_removed_osd` | 시험 (실기 미확인) |
| 바꿀 디스크는 비었거나 지우기를 고른 디스크다 | `crates/orbivisor-api/src/ceph.rs::replace_osd` `crates/orbivisor-api/src/ceph.rs::check_new_disk` `crates/orbivisor-api/src/ceph.rs::read_disks` | `crates/orbivisor-api/tests/ceph.rs::removing_and_replacing_osds` | 시험 |
| 디스크 바꾸기는 같은 번호로 OSD를 다시 만든다 | `crates/orbivisor-api/src/tasks/ceph.rs::replace_osd` `crates/orbivisor-driver/src/ceph/lifecycle.rs::check_osd_disk` `crates/orbivisor-driver/src/ceph/host.rs::create_osd_as` | — | 코드 (실기 미확인) |

## 확인 메모

- **계보**:
  - 계획 194가 OSD를 설치할 때의 키 형식 검사를 더했다. `e1193ab5`는 Rocky·Alma 10의 `ceph-volume` 19.2.8·19.2.9 호환 설정을 추가했다. RPM과 DEB 빌드가 모두 호환 파일과 유닛 덧붙임을 설치한다(`packaging/rpm/build-rpm.sh`, `packaging/deb/build-deb.sh`).
  - 계획 56(설계 `docs/superpowers/specs/2026-11-11-availability-scale-design.md` §10)이 `ceph` 리소스, 부트스트랩, mon·mgr·OSD 더하기, 클라이언트
    설정, 상태 읽기, CLI·웹을 만들었다. 설계와 달리 바깥 Ceph를 넘겨받는 길은 두지 않았다.
  - 계획 56(Ceph 자동 구성)은 빼기·디스크 교체·`noout`을 "넣지 않은 것"으로 남겼다.
  - 계획 130-2가 OSD 빼기·바꾸기, mon·mgr 빼기, 노드 사이 RPC `CephAdmin`, 기능 `ceph-lifecycle`을 만들었다.
  - 설계와 계획은 필요한 곳만 검색해 읽었다. 안내서는 Ceph 자동 구성 절의 풀 정책 앞까지 읽었다.
- **실기 확인**:
  - 더하기와 디스크 목록: `crates/orbivisord/tests/ceph.rs`는 실제 Ceph를 루프 장치에 세우는 시험이다(돌리지는 않았다). 안내서는 Rocky 10.3에서 19.2.7이
    설치된다고 적었다. "실기 미확인"이라고 밝힌 동작은 검색에서 찾지 못했다.
  - 빼기와 바꾸기: 계획 130의 결과 절은 실험실에 Ceph가 없어 확인하지 않았고, 실제 Ceph는 CI의 한 노드 작업(풀·`osd perf`)만 본다고 적었다.
    `crates/orbivisord/tests/ceph.rs`에도 빼기·바꾸기·차례 재시작·`noout`은 없다. Ceph 명령을 실제로 돌리는 흐름에 "실기 미확인"을 붙였다.
- **문서와 코드의 차이**:
  - `docs/guide/storage.md` 실패 뒤 다시 하기 — 도중에 실패하면 같은 명령을 다시 부르면 이어서 한다 — 이미 만들어진 OSD의 디스크는 `in-use`라 같은
    `ceph osd add`가 409 `disk_in_use`로 거절된다(`crates/orbivisor-api/src/ceph.rs::check_new_disk`).
  - 계획 130 단계 2 — OSD 빼기의 진행률에 옮길 PG 수를 보인다 — 진행률은 단계 이름뿐이고(바이트 0/0) PG 수는 노드의 로그와 실패
    메시지에만 있다.
  - `POST /ceph/osds/{id}/replace`의 API 설명(`crates/orbivisor-api/src/ceph.rs::replace_osd`)과 `docs/guide/storage.md` 빼기와 디스크
    바꾸기 — 바꾸기의 오류가 빼기와 같고 `ceph_not_safe`도 함께 걸린다 — 바꾸기는 `ceph_not_safe`를 보지 않는다(남은 의문 참고).
  - `docs/guide/storage.md` 빼기와 디스크 바꾸기 — 뺄 OSD가 호스트의 마지막 up OSD일 때 `ceph_not_safe`를 본다 — 코드는 뺄 OSD 자신이 up인지
    보지 않고, 남는 OSD는 up이면서 in인 것만 센다(`crates/orbivisor-api/src/ceph.rs::check_osd_removable`).
  - `docs/guide/storage.md` 빼기와 디스크 바꾸기 — 데이터가 30분 동안 더 옮겨지지 않을 때 실패한다 — 계속 옮겨져도 모두 24시간이 지나면
    실패한다(`crates/orbivisor-api/src/tasks/ceph.rs::SAFE_TO_DESTROY_LIMIT`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - `ceph-volume` 시험은 명령의 환경과 유닛 덧붙임 원문을 대조한다. 실제 부팅과 Python 보정 함수 호출은 이 시험에서 다루지 않는다.
  - 노드 디스크는 그 노드에서 바로 읽는다: "읽을 수 없는 노드"는 Ceph 단계가 없는 API의 409 `node_unavailable`만 시험이 있다.
  - OSD 요청은 디스크를 확인하고 바뀌지 않는 이름으로 적는다: "아직 준비되지 않은 Ceph".
  - CLI의 디스크 지우기는 장치 이름으로 확인한다: 터미널이 아닐 때 그만두기.
  - CLI는 새로 만든 OSD의 번호를 알린다: 출력 문구와 "상태를 읽지 못한다"(시험은 OSD를 고르는 것만 본다).
  - OSD의 노드는 지금 읽은 상태로 정한다: "노드가 꺼져 있거나 상태를 읽지 못한다", "노드를 정할 수 없다"의 409(짝짓기 함수만 시험이 있다).
  - 같은 OSD의 빼기와 바꾸기는 하나씩만 한다: 한 API에 함께 온 요청, 404와 `node_offline`이 먼저인 것.
  - OSD는 데이터가 다 옮겨진 뒤에만 멈추고 지운다: 단계 이름 `waiting-for-data`, "유닛을 멈춘 직후".
  - 뺀 OSD의 디스크만 지운다: "zap을 고르지 않았다".
  - 바꿀 디스크는 비었거나 지우기를 고른 디스크다: "비어 있지 않은 디스크", "디스크 목록을 읽지 못한다", "받은 요청"(바꾸기가 202로 끝나는
    시험은 찾지 못했다).
- **다루지 않는 것**:
  - 더하기와 디스크 목록의 권한(`POST /ceph/osds`, `GET /nodes/{key}/disks`), 기능 `ceph-setup` 확인, Ceph가 없을 때의 404, 대상 노드의
    조건(없는 노드·위트니스·꺼진 노드), 더하기 Task가 mon·mgr의 자리를 잡지 않는 것 — `ceph-setup`
  - 빼기와 바꾸기의 권한(`POST /ceph/osds/{id}/remove`, `POST /ceph/osds/{id}/replace`), 기능 `ceph-lifecycle` 확인, Ceph가 없거나 준비되지
    않았을 때의 거절, 모르는 칸의 거절, mon 노드에 부탁하는 관리 일(RPC) — `ceph-lifecycle`
  - 남의 Ceph가 있는 노드에 손대지 않기와 한 노드의 Ceph Task를 차례로 돌리기 — 더하기는 `ceph-setup`, 빼기·바꾸기는 `ceph-lifecycle`
  - 꾸러미 설치와 주 판 확인, firewalld 열기, 노드에 쓰는 키, Ceph 상태 읽기와 캐시(`osds[].node`) — `ceph-setup`
  - CLI의 `ceph osd list`와 `ceph osd add`가 단계를 알리며 기다리기 — `ceph-setup`, `ceph osd remove`·`ceph osd replace`의 이름 확인과 기다리기 —
    `ceph-lifecycle`
  - 웹의 세우기에서 지울 디스크를 확인하기와 OSD 요청을 보내는 차례 — `ceph-setup`, 웹의 OSD 빼기·디스크 바꾸기 대화상자 — `ceph-lifecycle`
  - mon·mgr 빼기, 차례 재시작, 유지보수의 `noout`과 멈춰도 되는지 묻기 — `ceph-lifecycle`
  - Ceph 풀 만들기·정책·CRUSH 계층 — `ceph-pools`, 클라이언트 키 교체 — `ceph-keys`
  - 클러스터에서 뺀 노드를 Ceph 기록에서 지우고 손으로 할 일을 경고하기(`crates/orbivisor-api/src/ceph.rs::forget_node`) — `cluster-membership`
  - Task의 조회·줄·꺼진 노드의 Task 끝내기의 공통 규칙 — `tasks`, 감사 로그의 저장 — `audit-log`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 올라오지 않은 OSD를 같은 요청으로 이어서 할 수 없다. 지금 동작 — OSD를 만든 뒤 up을 기다리다 실패하면 그 디스크는
    `osd.N of this Ceph cluster`로 `in-use`가 되어, 같은 `POST /ceph/osds`가 409 `disk_in_use`로 거절된다. 의심하는 까닭 — Task 쪽에는 이미 만든
    OSD를 켜기만 하는 길이 있는데 API로는 닿지 못하고, 그 노드가 `osd_nodes`에 오르지 않는다. 앵커 —
    `crates/orbivisor-api/src/ceph.rs::check_new_disk`, `crates/orbivisor-driver/src/ceph/disks.rs::in_use`,
    `crates/orbivisor-driver/src/ceph/host.rs::create_osd_as`.
  - 결함 의심: `ceph osd add`가 다른 노드의 OSD 번호를 알릴 수 있다. 지금 동작 — CRUSH 호스트 이름이 노드 이름과 다르면 장치 이름만 같은 OSD
    가운데 번호가 가장 큰 것을 고른다. 의심하는 까닭 — 노드마다 `/dev/sdb`가 있으면 남의 OSD일 수 있고, 답에는 노드를 가리키는 `osds[].node`가
    있는데 쓰지 않는다(장치만으로 고르는 길 자체는 시험이 단언한다). 앵커 — `crates/orbivisorctl/src/ceph.rs::new_osd`.
  - 결함 의심: 디스크 바꾸기는 사본을 둘 호스트가 모자란지 보지 않는다. 지금 동작 — 호스트의 마지막 OSD여도 202로 받아 out하고, 데이터가
    옮겨질 곳이 없으면 30분 뒤 실패하며 OSD는 out인 채 남는다. 의심하는 까닭 — `check_osd_removable`의 주석은 destroy(바꾸기)도 함께 말하고
    API 설명은 오류가 빼기와 같다고 하는데 `replace_osd`는 읽은 보고서를 버린다. 앵커 — `crates/orbivisor-api/src/ceph.rs::replace_osd`,
    `crates/orbivisor-api/src/ceph.rs::check_osd_removable`.
  - 결함 의심: 도중에 실패한 일을 API로 이어서 할 수 없는 때가 있다. 지금 동작 — purge 뒤 디스크 지우기나 `osd_nodes` 고치기에서 실패하면
    다시 부른 빼기는 404(상태에 OSD가 없음), monmap과 `mons`에서 뺀 뒤 유닛 멈추기에서 실패하면 다시 부른 mon 빼기도 404, 새 디스크에 OSD가
    만들어진 뒤 up을 기다리다 실패하면 같은 디스크로 다시 부른 바꾸기는 409 `disk_in_use`다. 의심하는 까닭 — 안내서는 다시 불러도 이미 된
    단계를 건너뛰고 이어진다고 하고, 실행기에는 이 세 경우를 잇는 갈래가 있지만 API의 확인이 먼저 막는다. 앵커 —
    `crates/orbivisor-api/src/ceph.rs::osd_and_node`, `crates/orbivisor-api/src/ceph.rs::remove_mon`,
    `crates/orbivisor-api/src/ceph.rs::check_new_disk`, `crates/orbivisor-api/src/tasks/ceph.rs::replace_osd`.
  - 결함 의심: 장애 영역이 OSD인 풀도 호스트 수로 센다. 지금 동작 — 복제 수가 남는 호스트 수보다 크면 장애 영역이 `osd`여서 한 호스트에 사본을
    둘 수 있는 풀이어도 409 `ceph_not_safe`이고 넘길 `force`가 없다. 의심하는 까닭 — 거절의 까닭은 사본을 둘 곳이 영영 없다는 것인데 이
    풀에는 맞지 않고, 보고서에는 풀의 `failure_domain`이 있다. 앵커 — `crates/orbivisor-api/src/ceph.rs::check_osd_removable`,
    `crates/orbivisor-types/src/ceph.rs::PoolReport`.
  - 결함 의심: 이미 down·out인 OSD를 빼는 것도 사본 확인에 막힐 수 있다. 지금 동작 — 호스트 셋에 `size` 3인 풀이 있고 `node3`의 하나뿐인
    osd.4가 이미 down·out이면, 빼도 up·in OSD의 호스트 수는 둘 그대로인데 409 `ceph_not_safe`이고 넘길 `force`가 없다. 의심하는 까닭 —
    `check_osd_removable`의 주석과 안내서는 그 OSD가 호스트의 마지막 up OSD일 때라고 한다. 앵커 —
    `crates/orbivisor-api/src/ceph.rs::check_osd_removable`.
  - 결함 의심: `zap` 없이 뺀 OSD를 노드가 아직 있는 OSD로 본다. 지금 동작 — 디스크의 LVM이 남아 `ceph-volume lvm list`에 purge한 번호가 있다.
    노드의 마지막 OSD였어도 `osd_nodes`에 노드가 남고, 차례 재시작은 그 번호의 `ceph-osd@ID`도 다시 켜고 Ceph에서 up이 되기를 기다리다
    실패한다. 디스크를 손으로 지울 때까지 차례 재시작이 매번 거기서 멈춘다. 의심하는 까닭 — 계획 130은 노드의 마지막 OSD면 `osd_nodes`에서
    뺀다고 하고, `zap`은 고르는 값인데 고르지 않으면 다른 기능이 막힌다. 앵커 — `crates/orbivisor-driver/src/ceph/lifecycle.rs::has_local_osds`,
    `crates/orbivisor-driver/src/ceph/maintenance.rs::local_osd_ids`, `crates/orbivisor-api/src/tasks/ceph.rs::node_restart`.
  - 결함 의심: 디스크 바꾸기가 꾸러미와 주 판을 옛 OSD를 없앤 뒤에 확인한다. 지금 동작 — destroy와 옛 디스크 지우기 다음에 꾸러미 설치와 판
    비교를 한다. 노드의 Ceph 주 판이 `release`와 다르면 `upgrade the packages first`로 실패하고 OSD 하나가 빈 채 남는다(데이터는 이미 옮겨졌다).
    의심하는 까닭 — 새 디스크는 옛 OSD를 건드리지 않으려고 미리 다시 본다. 앵커 — `crates/orbivisor-api/src/tasks/ceph.rs::replace_osd`,
    `crates/orbivisor-api/src/tasks/ceph.rs::install_daemon`. 같은 순서로 `aes256k` 지원 검사도 뒤에 온다(`crates/orbivisor-api/src/tasks/ceph.rs::check_key_type`, 대장 `Q-123`).
  - 결함 의심: OSD 더하기·바꾸기 Task가 클라이언트 키링을 Task를 시작할 때 읽은 키로 써, 그사이 바뀐 새 키를 옛 내용으로 덮을 수 있다. 자세한
    것은 `ceph-keys`의 남은 의문에 있다. 앵커 — `crates/orbivisor-api/src/tasks/ceph.rs::write_client_conf`.
  - 서로 다른 노드의 API로 함께 온 요청은 하나씩 확인하지 않는다. 같은 OSD의 빼기 둘이 모두 202가 되거나(`OSD_REQUESTS`), 두 노드의 유지보수가
    서로를 세지 않고 모두 지나갈 수 있다(`STOP_CHECKS`). 코드 주석과 계획 130은 "이 API에서"라고 적어 알고 둔 한계로 보이지만 안내서에는 없다.
  - destroy까지 하고 실패한 디스크 바꾸기를 다시 부르면 Ceph가 destroy된 OSD의 out·`safe-to-destroy`·destroy에 어떻게 답하는지는 실제 Ceph가
    없어 보지 못했다. 그 OSD의 주소가 상태에서 빠지면 CRUSH 호스트 이름이 노드 이름과 다른 노드에서는 409 `ceph_unknown_host`가 될 수도 있다.
  - OSD 빼기·바꾸기와 차례 재시작은 서로 막지 않는다. 옮겨지는 데이터 때문에 재시작의 PG 기다림(30분)이 실패할 수 있는데, 의도인지 적은
    문서를 찾지 못했다.
  - OSD 빼기는 24시간까지 기다리는데 CLI는 2시간만 기다린다. 의도인지 확인하지 못했다.
