# ceph-setup

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 storage · 계보 계획 56, 130, 194, 195 · 안내서 `docs/guide/storage.md#ceph-자동-구성`

## Purpose

Ceph 자동 구성은 Orbivisor 클러스터의 노드에 Ceph 꾸러미를 설치하고 모니터(mon)·매니저(mgr)를 세워, 클러스터 하나에 Ceph 하나를
둔다. 바깥 장비 없이 노드의 디스크로 공유 스토리지를 만들려는 관리자가 API·CLI·웹으로 쓴다. 관리 Ceph의 상태도 여기서 보며, 바깥에
이미 있는 Ceph는 넘겨받지 않는다.

## Requirements

### Requirement: 관리 Ceph는 클러스터에 하나다

API는 준비된 `ceph` 리소스가 있으면 `POST /ceph`를 409 `ceph_exists`로 거절하고, 리소스가 없으면 Ceph를 읽거나 더하는 요청을 404
`not_found`로 거절해야 한다(SHALL).

#### Scenario: 이미 세운 Ceph가 있다

- **GIVEN** `phase`가 `ready`인 Ceph가 있다
- **WHEN** 관리자가 `{"node": "node1"}`로 `POST /ceph`를 부른다
- **THEN** 409 `ceph_exists`이고 문구에 그 Ceph의 fsid가 있다

#### Scenario: 아직 Ceph가 없다

- **WHEN** `GET /ceph`, `GET /ceph/status`, `POST /ceph/mons`를 부른다
- **THEN** 모두 404 `not_found`다

#### Scenario: 준비된 Ceph의 mon 기록이 모두 사라졌다

- **GIVEN** `phase`는 `ready`인데 `mons`가 비어 있다(mon 노드를 모두 클러스터에서 뺐다)
- **WHEN** `POST /ceph`를 부른다
- **THEN** 다시 세우지 않고 409 `ceph_exists`이며, 문구는 mon을 손으로 되살리거나 Raft의 Ceph 기록을 손으로 지우라고 알린다

### Requirement: Ceph 비밀 키는 밖으로 나가지 않는다

API는 부트스트랩 때 만든 Ceph 키(`mon.`, `client.admin`, `client.bootstrap-osd`, `client.orbivisor`)를 `GET /ceph`의 응답에 싣지 않고
`ceph` 종류의 watch를 400으로 거절해야 한다(SHALL).

#### Scenario: 읽기 응답

- **GIVEN** `POST /ceph`로 Ceph를 세우기 시작했다
- **WHEN** 읽기만 할 수 있는 사용자가 `GET /ceph`를 부른다
- **THEN** 200이고 `fsid`, `public_network`, `phase`, `mons`, `mgrs`, `osd_nodes`, `managed_conf`, `tasks`(끝나지 않은 Ceph Task의 id)가 있다
- **AND** 어느 키의 값도 본문에 없다

#### Scenario: watch로 보려 한다

- **WHEN** `GET /watch?kinds=ceph&since=0`을 부른다
- **THEN** 400이고 문구는 `cannot watch kind "ceph"`다

### Requirement: 읽기는 cluster.read, 바꾸기는 cluster.admin이다

API는 `GET /ceph`·`GET /ceph/status`·`GET /nodes/{key}/disks`에 루트의 `cluster.read`를, `POST /ceph`·`POST /ceph/mons`·`POST /ceph/mgrs`·
`POST /ceph/osds`·`POST /ceph/clients`에 루트의 `cluster.admin`을 요구해야 한다(SHALL).

#### Scenario: operator가 바꾸려 한다

- **GIVEN** 내장 역할 operator를 가진 사용자가 있다
- **WHEN** 그 사용자가 `POST /ceph`나 `POST /ceph/mgrs`를 부른다
- **THEN** 403 `forbidden`이다
- **AND** 같은 사용자의 `GET /ceph`는 200이다

### Requirement: 모든 노드가 기능을 알릴 때만 바꾼다

API는 기능 `ceph-setup`을 알리지 않은 노드가 하나라도 있으면 Ceph를 세우고 더하는 요청과 클라이언트 꾸러미 설치 요청을 409
`cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 옛 판 노드가 남았다

- **GIVEN** `ceph-setup`을 알리지 않은 노드 `old`가 있다
- **WHEN** `{"node": "node1", "public_network": "127.0.0.0/8"}`로 `POST /ceph`를 부른다
- **THEN** 409 `cluster_upgrading`이고 문구에 `old`가 있으며 `ceph` 리소스를 만들지 않는다

#### Scenario: 읽기는 막지 않는다

- **GIVEN** 같은 노드 `old`가 있고 Ceph가 있다
- **WHEN** `GET /ceph`를 부른다
- **THEN** 200이다

### Requirement: 데몬은 온라인인 비위트니스 노드에만 세운다

API는 부트스트랩과 mon·mgr·OSD 더하기의 대상 노드가 없거나 위트니스면 400 `invalid_request`로, 오프라인이면 409 `node_offline`으로 거절해야
한다(SHALL).

#### Scenario: 없는 노드

- **WHEN** `{"node": "nope"}`로 `POST /ceph`를 부른다
- **THEN** 404가 아니라 400이고 문구는 `node "nope" not found`다

#### Scenario: 위트니스

- **WHEN** 위트니스 노드 `witness`로 `POST /ceph`를 부른다
- **THEN** 400이고 문구는 `node "witness" is a witness and cannot run Ceph daemons`다

#### Scenario: 꺼진 노드

- **WHEN** 오프라인 노드 `down`으로 `POST /ceph`를 부른다
- **THEN** 409 `node_offline`이다

### Requirement: Ceph 망은 세울 때 정하고 그 뒤 바꾸지 않는다

API는 Ceph를 처음 세울 때 `public_network`(없으면 노드 주소를 가진 인터페이스의 망)와 선택인 `cluster_network`를 정하고, 다시 부른
`POST /ceph`가 다른 망을 주면 409 `ceph_exists`로 거절해야 한다(SHALL).

#### Scenario: 망을 주지 않았고 정할 수 없다

- **GIVEN** 노드 주소의 IP를 가진 인터페이스가 노드 상태에 없다
- **WHEN** `public_network` 없이 `POST /ceph`를 부른다
- **THEN** 400이고 문구는 `give public_network:`로 시작한다

#### Scenario: 잘못된 CIDR

- **WHEN** 호스트 비트가 남은 `10.0.0.1/24`를 `public_network`로, 또는 `x`를 `cluster_network`로 준다
- **THEN** 400이다

#### Scenario: 다시 부르며 다른 망을 준다

- **GIVEN** `127.0.0.0/8`로 세우다 실패한 Ceph가 있다
- **WHEN** 같은 노드에 `public_network`를 `10.0.0.0/24`로 주어 `POST /ceph`를 부른다
- **THEN** 409 `ceph_exists`다

### Requirement: 모니터 주소는 public 망 안의 노드 주소다

API는 처음 세우는 `POST /ceph`와 `POST /ceph/mons`의 노드에 public 망 안의 주소가 없으면 400으로 거절하고, 노드는 그 주소를 mon의 주소로 써야
한다(SHALL).

#### Scenario: 노드가 그 망에 주소를 갖지 않는다

- **WHEN** `node1`이 주소를 갖지 않은 `10.9.0.0/24`를 `public_network`로 주어 처음 세우거나, 그 망을 쓰는 Ceph에 `node1`의 mon을 더한다
- **THEN** 400이고 문구는 `node "node1" has no address in the Ceph public network 10.9.0.0/24`다

#### Scenario: 주소가 여럿이다

- **GIVEN** 노드 주소는 `10.0.0.5`, `eth1`에 `10.9.0.1/24`, `eth2`에 `10.9.0.2/24`가 있다
- **WHEN** public 망이 `10.0.0.0/24`이거나 `10.9.0.0/24`다
- **THEN** mon 주소는 앞에서는 노드 주소 `10.0.0.5`, 뒤에서는 인터페이스 이름 순으로 첫 주소 `10.9.0.1`이다

#### Scenario: mgr과 OSD만 두는 노드

- **WHEN** public 망에 주소가 없는 노드로 `POST /ceph/mgrs`나 `POST /ceph/osds`를 부른다
- **THEN** 그 까닭으로 거절하지 않는다

### Requirement: 부트스트랩은 첫 mon과 mgr이 선 뒤에 준비됨이 된다

노드는 `POST /ceph`가 만든 Task `ceph-init`을 실행하면 꾸러미·방화벽·설정을 갖추고 첫 mon이 정족수에 들고 mgr이 쓸 수 있게 된 뒤에만
`phase`를 `ready`로 바꿔야 한다(SHALL).

#### Scenario: 부트스트랩 요청

- **WHEN** 관리자가 `{"node": "node1", "public_network": "127.0.0.0/8"}`로 `POST /ceph`를 부른다
- **THEN** 202이고 답은 `node1`에서 도는 Task `ceph-init`이며, `ceph` 리소스의 `phase`는 `bootstrapping`이다
- **AND** 감사 로그의 설명은 `ceph init on node1 (public 127.0.0.0/8)`이다

#### Scenario: 첫 모니터를 만들 때 노드가 새 형식을 지원한다

- **GIVEN** `POST /ceph`로 저장한 키는 옛 형식이고 `mons`가 비었으며 완료 표시가 있는 mon 저장소가 없다
- **WHEN** 꾸러미 설치 뒤 `ceph-authtool`로 `aes256k` 형식 지원을 확인한다
- **THEN** 첫 mon을 만들기 전에 mon·admin·bootstrap-osd·클라이언트 키 네 개를 `aes256k` 형식으로 새로 저장하고 그 키로 설정을 쓴다
- **AND** 정족수 확인에 실패해도 다음 시도는 저장한 새 키를 그대로 쓴다

#### Scenario: 키 형식을 바꾸지 않는 조건

- **WHEN** 노드가 `aes256k`를 지원하지 않거나 이미 `mons`에 mon이 있거나 저장한 admin 키가 비어 있거나 이미 새 형식이다
- **THEN** `init_keys`는 저장된 키를 바꾸지 않는다

#### Scenario: 끝난 부트스트랩

- **WHEN** Task가 성공한다
- **THEN** 진행 단계는 `checking`, `installing-packages`, `opening-firewall`, `writing-config`, `creating-monitor`, `starting-monitor`,
  `waiting-for-quorum`, `creating-manager` 차례였다
- **AND** `phase`는 `ready`, `mons`와 `mgrs`에 `node1`, `release`에 설치된 판(예: `19.2.3 squid`)이 있고 `last_error`는 없다

### Requirement: 실패한 부트스트랩은 까닭을 남기고 이어서 한다

노드는 부트스트랩 Task가 실패하면 `phase`를 `bootstrapping`으로 둔 채 까닭을 `last_error`에 남기고, 같은 노드로 `POST /ceph`를 다시 부르면
키 형식이 호환되면 같은 fsid와 키로 이미 만든 mon 저장소를 다시 만들지 않고 이어서 해야 한다(SHALL).

#### Scenario: 정족수를 기다리다 실패한다

- **WHEN** mon이 5분 안에 정족수에 들지 못한다
- **THEN** Task는 `timed out waiting for the monitor to join the quorum`으로 실패하고 같은 문구가 `last_error`에 있다

#### Scenario: 다시 한다

- **GIVEN** 앞 Task가 mon 저장소를 다 만든 뒤 실패했고 노드의 키 형식 지원은 그대로다
- **WHEN** 같은 노드로 `POST /ceph`를 다시 부른다
- **THEN** 202이고 새 Task는 `ceph-mon --mkfs`를 다시 돌리지 않고 `ready`까지 가며 `last_error`를 지운다
- **AND** 감사 로그의 설명은 `ceph init on node1 (public 127.0.0.0/8, retry)`다

#### Scenario: 옛 키로 만든 저장소가 있는 노드에서 지원 형식이 바뀌었다

- **GIVEN** 정족수에 들기 전에 멈춰 `mons`는 비었고 `/var/lib/ceph/mon/ceph-node1/done`이 있으며 저장한 키는 옛 형식이다
- **WHEN** 새로 설치한 Ceph가 `aes256k`를 지원하는 상태에서 `ceph-init`을 다시 실행한다
- **THEN** 저장한 키와 저장소를 그대로 두고 Task가 실패하며 오류에 기존 저장소의 경로와 옮긴 뒤 다시 하라는 안내가 있다

#### Scenario: 실패의 원인 코드

- **WHEN** `ceph-init`이 꾸러미 설치 단계에서, 또는 정족수를 기다리다 실패한다
- **THEN** Task의 `status.failure.code`는 차례로 `package_install_failed`, `ceph_no_quorum`이고 원인의 `node` 값은 그 노드의 이름이다

### Requirement: 부트스트랩은 죽은 노드에서만 다른 노드로 옮긴다

API는 다른 노드로 `POST /ceph`를 다시 부르면 옛 부트스트랩 노드가 지워졌거나 오프라인이고 mon이 하나도 없을 때만 받아 옛 노드의 끝나지 않은
Ceph Task를 실패로 끝내고, 아니면 409 `ceph_exists`로 거절해야 한다(SHALL).

#### Scenario: 옛 노드가 꺼졌다

- **GIVEN** 부트스트랩 노드 `gone`이 오프라인이고 `mons`가 비어 있다
- **WHEN** `{"node": "node2"}`로 `POST /ceph`를 부른다
- **THEN** 202이고 fsid는 그대로이며 `init_node`는 `node2`다
- **AND** `gone`의 끝나지 않은 Task는 `the Ceph bootstrap was moved to node "node2"`로 실패해, 노드가 돌아와도 시작하지 않는다
- **AND** 감사 로그의 설명은 `ceph init on node2 (public 127.0.0.0/8, retry, moved from gone)`이다

#### Scenario: mon이 이미 섰거나 그 노드가 살아 있다

- **GIVEN** `gone`의 mon이 `mons`에 있거나 `gone`이 온라인이다
- **WHEN** 같은 요청을 부른다
- **THEN** 409 `ceph_exists`이고 문구는 `Ceph is being set up on node "gone"; retry there`다

#### Scenario: 옛 노드에서 Task가 이미 돌고 있었다

- **GIVEN** `node1`의 `ceph-init`이 도는 동안 부트스트랩이 다른 노드로 옮겨 갔다
- **WHEN** 그 Task가 꾸러미 설치를 마치거나, mon 저장소를 만들려 하거나, 정족수에 든 mon을 `mons`에 적으려 한다
- **THEN** `the Ceph bootstrap was moved off node "node1"; this task stops`로 실패하고 `mons`와 `last_error`를 바꾸지 않는다
- **AND** 저장소를 만들기 직전의 확인보다 먼저 옮겨졌으면 저장소를 만들지 않는다

### Requirement: 남의 Ceph가 있는 노드에는 손대지 않는다

노드는 부트스트랩과 mon·mgr·OSD·MDS 더하기에서 Orbivisor의 표시가 없는 `/etc/ceph/ceph.conf`나 다른 fsid의 데몬 디렉터리를 찾으면 꾸러미를
설치하기 전에 Task를 실패로 끝내야 한다(SHALL).

#### Scenario: 손으로 쓴 설정 파일이 있다

- **GIVEN** `node1`의 `/etc/ceph/ceph.conf` 첫 줄이 `# managed by orbivisord; edits are overwritten`이 아니다
- **WHEN** `node1`에서 `ceph-init`이 돈다
- **THEN** 어떤 명령도 돌리지 않고 실패하며, 문구는 바깥 Ceph를 rbd 스토리지 풀로 쓰거나 파일을 옮기라고 알린다
- **AND** 파일은 그대로다

#### Scenario: 다른 클러스터의 MDS 디렉터리가 있다

- **GIVEN** 비어 있지 않은 `/var/lib/ceph/mds/ceph-node1`에서 `fsid`가 빠졌거나 현재 클러스터와 다르다
- **WHEN** `node1`의 데몬 Task가 다른 Ceph를 검사한다
- **THEN** `belongs to another Ceph cluster`가 든 오류로 설치 전에 실패한다

#### Scenario: cephadm이 둔 데몬

- **GIVEN** `/var/lib/ceph/` 아래에 이름이 UUID인 디렉터리가 있다
- **WHEN** Task가 돈다
- **THEN** `belongs to another Ceph cluster (deployed by cephadm)`로 실패한다

### Requirement: 꾸러미는 빠진 것만 배포판의 도구로 설치한다

노드는 Ceph 꾸러미 가운데 설치되지 않은 것만 Debian·Ubuntu에서는 `apt-get`으로, RHEL 계열에서는 `dnf`로 설치하고(명령 하나에 기본 30분
한도) Linux가 아니거나 다른 배포판이면 거절해야 한다(SHALL).

#### Scenario: 일부만 설치돼 있다

- **GIVEN** Ubuntu 노드에 기본 데몬 꾸러미(`ceph-mon ceph-mgr ceph-osd ceph-volume ceph-common lvm2 qemu-block-extra`) 가운데 `ceph-mon`과
  `qemu-block-extra`만 빠졌다
- **WHEN** 설치 단계가 돈다
- **THEN** `apt-get update` 뒤 `ceph-mon qemu-block-extra`만 설치한다(dpkg 잠금은 600초까지 기다린다)

#### Scenario: RHEL 계열에서 빠진 것이 있다

- **WHEN** Rocky 노드에서 Ceph 꾸러미가 빠졌다
- **THEN** 먼저 저장소 꾸러미 `epel-release`·`centos-release-ceph-squid` 가운데 빠진 것을 설치하고, `[ceph] repo_url`이 있으면 대신
  `gpgcheck=1`인 `/etc/yum.repos.d/orbivisor-ceph.repo`를 쓴다
- **AND** `qemu-block-extra`는 `qemu-kvm-block-rbd`로 바꿔 설치한다

#### Scenario: 다른 배포판

- **WHEN** Arch 노드에서 설치 단계가 돈다
- **THEN** `Ceph setup supports Debian/Ubuntu and the RHEL family (Rocky, Alma) only; this node runs arch`로 실패한다

#### Scenario: 저장소를 갖추지 못한다

- **GIVEN** Rocky 노드에 Ceph 꾸러미가 빠졌고 `[ceph] repo_url`이 없다
- **WHEN** `dnf`가 저장소 꾸러미를 설치하지 못한다
- **THEN** `cannot add the Ceph repository (epel-release centos-release-ceph-squid): `로 시작하고 `[ceph] repo_url`과 `repo_gpgkey`를 두라는 문구로
  실패한다
- **AND** `[ceph] repo_packages`가 빈 목록이면 저장소는 건드리지 않고 Ceph 꾸러미만 설치한다

#### Scenario: Linux가 아닌 노드

- **WHEN** macOS 노드에서 Ceph Task가 돈다
- **THEN** 명령을 돌리기 전에 `Ceph can be set up only on Linux nodes`로 실패한다

### Requirement: 데몬 노드의 Ceph는 18 이상이고 클러스터와 주 판이 같다

노드는 설치된 Ceph가 18(reef) 미만이거나 기록된 클러스터 판(`release`)과 주 판이 다르거나 클러스터가 쓰는 `aes256k`를 지원하지 않으면
데몬을 만들지 않고 Task를 실패로 끝내야 한다(SHALL).

#### Scenario: 주 판이 같아도 클러스터 키 형식을 모른다

- **GIVEN** 클러스터 클라이언트 키가 `aes256k`이고 대상 노드의 Ceph는 19.2.3 squid이며 이 형식을 지원하지 않는다
- **WHEN** 대상 노드에서 `ceph-mon-add`를 실행한다
- **THEN** `does not know aes256k keys`와 꾸러미 업그레이드 안내가 담긴 오류로 실패하고 `monmaptool`을 부르지 않는다

#### Scenario: 낮은 판

- **WHEN** 설치된 판이 17.2.7 quincy다
- **THEN** `ceph 17.2.7 quincy is too old; Orbivisor sets up Ceph 18 (reef) or newer`로 실패한다

#### Scenario: 클러스터와 다른 판

- **GIVEN** `release`가 `18.2.7 reef`다
- **WHEN** 19.2.3이 설치된 `node1`에서 `ceph-osd-add`가 돈다
- **THEN** `node "node1" has ceph 19.2.3 squid but the cluster runs 18.2.7 reef; upgrade the packages first`로 실패한다

### Requirement: 쓸 수 없는 Ceph 설정이면 orbivisord가 시작하지 않는다

orbivisord는 설정 파일의 `[ceph]`에 쓸 수 없는 값이나 모르는 칸이 있으면 오류로 끝나고 시작하지 않아야 한다(SHALL).

#### Scenario: 저장소 주소와 서명 키

- **WHEN** `repo_url`과 `repo_gpgkey` 가운데 하나만 있거나, `repo_url`이 `http://`로 시작하거나 `https://user:pass@…`꼴이거나, `repo_gpgkey`가
  `https://`도 `file:///`도 아니다
- **THEN** 까닭이 든 오류로 시작하지 않는다(예: `ceph.repo_url needs ceph.repo_gpgkey (packages are always signature-checked)`)

#### Scenario: 그 밖의 값

- **WHEN** `install_timeout_secs`가 0이거나, `client_dir`이 `etc/ceph`나 `/etc/a:b`이거나, 꾸러미 목록에 빈 이름·`--nogpgcheck`·빈칸이 든 이름이 있다
- **THEN** 시작하지 않는다. `client_dir`은 절대 경로이고 `,` `:` `=`가 없어야 한다

### Requirement: 기본 데몬은 public 망에서, 게이트웨이는 S3 주소의 망에서 방화벽을 연다

노드는 firewalld가 돌면 Ceph public 망 주소가 있는 인터페이스의 영역에 mon은 `ceph-mon`, mgr·OSD·MDS는 `ceph` 서비스를 영구와 실행 설정 모두에
열고, 그런 인터페이스가 없으면 그 서비스의 영역을 열지 않아야 한다. S3 게이트웨이는 해당 주소를 맡을 인터페이스의 영역에 설정한 TCP 포트를 열어야 한다(SHALL).

#### Scenario: 일부만 열려 있다

- **GIVEN** public 망 주소가 `vmbr0`(영역 `public`)에 있고 `ceph-mon`이 영구 설정에만 있다
- **WHEN** 부트스트랩의 `opening-firewall` 단계가 돈다
- **THEN** `ceph-mon`은 실행 설정에만, `ceph`는 영구와 실행 설정 모두에 더한다

#### Scenario: 열 필요가 없다

- **WHEN** firewalld가 돌지 않거나 영역이 `trusted`이거나 영역의 target이 `ACCEPT`다
- **THEN** 규칙을 바꾸지 않고 다음 단계로 간다

#### Scenario: 게이트웨이 포트를 열 망

- **WHEN** S3 주소가 Ceph public 망과 다른 서브넷에 있고 이 노드가 그 주소를 맡을 수 있다
- **THEN** S3 주소가 붙을 인터페이스의 영역에 포트를 연다. S3 주소를 지정하지 않은 경우에는 public 망의 주소로 영역을 찾는다

### Requirement: 부트스트랩·mon·mgr Task는 클러스터에서 한 번에 하나다

API는 끝나지 않은 부트스트랩·mon·mgr·MDS·게이트웨이 추가 및 제거·S3 켜기 및 변경과 끄기·파일 시스템 만들기·차례 재시작 Task가 있거나 다른 요청이 `pending` 자리를 잡고 있으면 부트스트랩 다시 하기와 mon·mgr 더하기를
409 `ceph_busy`로 거절해야 한다(SHALL).

#### Scenario: 파일 시스템을 만들고 있다

- **GIVEN** `ceph-fs-create` Task가 끝나지 않았다
- **WHEN** 새 노드에 `POST /ceph/mgrs`를 부른다
- **THEN** 409 `ceph_busy`다

#### Scenario: 앞 Task가 돌고 있다

- **GIVEN** `node2`에 mon을 더하는 Task가 끝나지 않았다
- **WHEN** `POST /ceph/mgrs`를 부른다
- **THEN** 409 `ceph_busy`이고 문구는 `another Ceph task is running (task <id>)`로 시작한다

#### Scenario: 그 Task의 노드가 꺼졌다

- **GIVEN** 끝나지 않은 mgr Task의 노드 `dead`가 오프라인이다
- **WHEN** `POST /ceph/mgrs`를 부른다
- **THEN** 409 `ceph_busy`이고 문구 끝에 노드를 되살리거나 `cluster remove-node`로 빼라는 말이 붙는다

#### Scenario: 자리만 잡고 Task가 없다

- **GIVEN** `pending`에 적힌 Task가 저장소에 없다
- **WHEN** 그 Task id가 만들어진 지 60초가 지나기 전에, 그리고 지난 뒤에 `POST /ceph/mgrs`를 부른다
- **THEN** 앞의 것은 409 `ceph_busy`이고 뒤의 것은 자리를 넘겨받아 202다

#### Scenario: Task가 끝난다

- **WHEN** 자리를 잡은 Task가 성공하거나 실패한다
- **THEN** 노드가 `pending`을 비운다. 다른 Task가 잡은 자리는 그대로 둔다

#### Scenario: OSD와 클라이언트는 자리를 잡지 않는다

- **GIVEN** `node2`에 mon을 더하는 Task가 끝나지 않았다
- **WHEN** `POST /ceph/osds`나 `POST /ceph/clients`를 부른다
- **THEN** `ceph_busy`로 막지 않고 202이며 `pending`은 그대로다

### Requirement: 모니터는 다섯까지, 데몬은 노드마다 종류별로 하나다

API는 준비된 Ceph에만 mon과 mgr을 더하고, 그 노드에 같은 데몬이 있으면 409 `ceph_exists`로, 더하는 중인 것까지 센 mon이 다섯이면 409
`ceph_limit`으로 거절해야 한다(SHALL).

#### Scenario: 아직 준비되지 않았다

- **GIVEN** `phase`가 `bootstrapping`이다
- **WHEN** `POST /ceph/mons`를 부른다
- **THEN** 409 `ceph_not_ready`다

#### Scenario: 이미 있는 데몬

- **GIVEN** `node1`에 mon과 mgr이 있다
- **WHEN** `node1`로 `POST /ceph/mons`와 `POST /ceph/mgrs`를 부른다
- **THEN** 둘 다 409 `ceph_exists`이고 문구는 `node "node1" already runs a monitor`와 `node "node1" already runs a manager`다

#### Scenario: 여섯째 모니터

- **GIVEN** mon이 다섯이거나, 넷이고 하나를 더하는 중이다
- **WHEN** 다른 노드로 `POST /ceph/mons`를 부른다
- **THEN** 409 `ceph_limit`이고 문구는 `a Ceph cluster here can have at most 5 monitors`다

#### Scenario: 받은 요청

- **GIVEN** 준비된 Ceph가 있고 `node2`에 mon도 mgr도 없다
- **WHEN** `node2`로 `POST /ceph/mons`를, 그 Task가 끝난 뒤 `POST /ceph/mgrs`를 부른다
- **THEN** 둘 다 202이고 `node2`에서 도는 Task는 차례로 `ceph-mon-add`, `ceph-mgr-add`다
- **AND** 감사 로그의 설명은 `ceph mon add node2`, `ceph mgr add node2`다

### Requirement: 모니터를 더하기 전에 Ceph의 monmap을 확인한다

API는 mon을 더하기 전에 Ceph 상태를 새로 읽어, 더하려는 노드가 아닌 mon 가운데 Orbivisor가 모르거나 정족수 밖인 것이 있으면 409
`ceph_busy`로 거절해야 한다(SHALL).

#### Scenario: 앞서 실패한 더하기가 남긴 mon

- **GIVEN** monmap에 Orbivisor 기록에 없는 `node7`이 있다
- **WHEN** `node2`로 `POST /ceph/mons`를 부른다
- **THEN** 409 `ceph_busy`이고 문구에 손으로 치우는 명령 `ceph mon remove node7`이 있다

#### Scenario: 더하려는 노드의 mon이 이미 monmap에 있다

- **GIVEN** monmap에 `node2`가 있지만 Orbivisor 기록에는 없다
- **WHEN** `node2`로 `POST /ceph/mons`를 부른다
- **THEN** 다시 하기로 보아 202다

#### Scenario: 상태를 지금 읽지 못한다

- **WHEN** 상태를 읽지 못해 마지막 보고서만 있거나 아무것도 없다
- **THEN** 503 `ceph_unreachable`이다

### Requirement: 더한 mon과 mgr은 실제로 선 뒤에만 기록한다

노드는 Task `ceph-mon-add`에서는 새 mon이 기존 정족수에 든 뒤에만 `mons`에, `ceph-mgr-add`에서는 mgr 유닛이 active가 된 뒤에만 `mgrs`에 그
노드를 더해야 한다(SHALL).

#### Scenario: 모니터를 더한다

- **GIVEN** mon이 `node0` 하나다
- **WHEN** `node1`에서 `ceph-mon-add`가 돈다
- **THEN** 정족수는 기록에 있는 `node0`의 주소에만 물어 확인하고, 끝나면 `mons`는 `node0`, `node1`이다

#### Scenario: 매니저를 더한다

- **WHEN** `node1`에서 `ceph-mgr-add`가 돈다
- **THEN** `ceph-mgr@node1`을 켜고 active가 되면 `mgrs`에 `node1`이 있다

#### Scenario: 버려진 부트스트랩의 mon 저장소가 남아 있다

- **GIVEN** 지금의 부트스트랩 노드가 아닌 노드에 부트스트랩으로 만든 mon 저장소가 있다
- **WHEN** 그 노드에서 `ceph-mon-add`가 돈다
- **THEN** 저장소를 지우지 않고 실패하며, 문구에 mon을 멈추고 저장소를 옮기는 명령이 있다

### Requirement: 노드에는 그 데몬에 필요한 키만 쓴다

노드는 `client.admin` 키링은 mon·mgr을 세우거나 MDS 또는 게이트웨이를 추가·제거할 때, `client.bootstrap-osd` 키링은 OSD를 만드는 Task에서만 권한 0600으로 써야 한다(SHALL).

#### Scenario: OSD만 있는 노드

- **GIVEN** `node1`에 mon도 mgr도 없다
- **WHEN** `node1`에서 `ceph-osd-add`가 성공한다
- **THEN** `/var/lib/ceph/bootstrap-osd/ceph.keyring`은 있고 `/etc/ceph/ceph.client.admin.keyring`은 없다
- **AND** OSD가 up인지는 `client.orbivisor`로 묻는다

#### Scenario: 매니저를 더한 노드

- **WHEN** `node1`에서 `ceph-mgr-add`가 성공한다
- **THEN** `/etc/ceph/ceph.client.admin.keyring`이 있다

#### Scenario: MDS만 설치하는 노드

- **WHEN** `ceph-mds-add`로 새 MDS를 설치한다
- **THEN** 기본 데몬 꾸러미에 `ceph-mds`를 더해 설치 여부를 확인하고 MDS를 만들 때 admin 키링을 쓴다
- **AND** mon도 mgr도 없는 노드에서는 Task 종료 시 admin 키링을 지운다

#### Scenario: 게이트웨이만 설치하는 노드

- **WHEN** `ceph-rgw-add`로 S3 게이트웨이를 더한다
- **THEN** 데몬 꾸러미에 `radosgw`를 더해 설치를 확인한다. RHEL 계열에서는 `ceph-radosgw`로 바꾼다
- **AND** 데몬 설정과 admin 키링을 쓴다. mon도 mgr도 없는 노드에서는 추가·제거 Task가 실패한 경우에도 admin 키링 정리를 시도한다

#### Scenario: 모든 노드가 갖는 클라이언트 키

- **WHEN** 부트스트랩이 `client.orbivisor`를 Ceph에 만든다
- **THEN** 그 권한은 mon·osd·mgr 모두 `profile rbd`뿐이다

#### Scenario: 키를 풀지 못했다

- **WHEN** 저장된 관리자 키나 OSD 부트스트랩 키를 아직 풀지 못해 빈 값으로 해당 키링을 쓰려 한다
- **THEN** 쓰기 전에 오류로 끝나며 빈 키를 파일에 적지 않는다

### Requirement: 모든 비위트니스 노드가 클라이언트 설정을 갖는다

위트니스가 아닌 Linux 노드는 `mons`에 mon이 하나 이상 있으면 관리 Ceph에 붙는 `ceph.conf`와 클라이언트 키링(0600)을 `[ceph] client_dir`(기본
`/etc/orbivisor/ceph`, 옛 배치만 있는 노드는 `/etc/opl/ceph`)에 쓰고 `Ceph`나 `StoragePool` 리소스가 바뀔 때마다 다시 맞춰야 한다(SHALL).

#### Scenario: 모니터가 늘었다

- **GIVEN** 클라이언트 설정의 `mon_host`에 `node0`만 있다
- **WHEN** `node1`의 mon이 `mons`에 더해진다
- **THEN** 노드의 `mon_host`에 두 mon의 주소가 이름 순으로 있다
- **AND** MDS나 게이트웨이만 있는 노드도 포함해 데몬 노드면 Orbivisor가 쓴 `/etc/ceph/ceph.conf`도 같이 고친다

#### Scenario: 쓰지 않는 때

- **WHEN** `ceph` 리소스가 바뀌었는데 `mons`가 비었거나, 노드가 위트니스거나 Linux가 아니거나, 파일의 내용과 권한이 이미 같다
- **THEN** 맞추기는 파일을 쓰지 않는다
- **AND** Orbivisor의 표시가 없는 `/etc/ceph/ceph.conf`는 데몬 노드여도 고치지 않는다

#### Scenario: 부트스트랩 노드는 먼저 쓴다

- **GIVEN** `mons`가 비어 있다
- **WHEN** `node1`의 `ceph-init`이 `writing-config` 단계에 이른다
- **THEN** mon을 만들기 전에 `node1`에만 만들 mon의 주소를 담은 클라이언트 설정과 키링을 쓰고, 그 뒤 Task가 실패해도 남긴다

#### Scenario: 옛 배치를 쓰는 노드가 섞여 있다

- **GIVEN** 기능 `orbivisor-layout`을 알리지 않은 노드가 있고 `client_dir`은 기본값이다
- **WHEN** `GET /ceph`를 부른다
- **THEN** `managed_conf`는 옛 이름인 `/etc/opl/ceph/ceph.conf`다

### Requirement: 클라이언트 꾸러미는 데몬 없는 노드에도 설치할 수 있다

API는 `POST /ceph/clients`를 받으면 온라인인 비위트니스 노드에 `ceph-common`과 `qemu-block-extra`를 설치하는 Task `ceph-client-install`을 만들어야
한다(SHALL).

#### Scenario: 클라이언트만 설치해도 키 형식을 확인한다

- **GIVEN** 클러스터가 `aes256k`를 쓰고 대상 노드의 Ceph는 이 형식을 지원하지 않는다
- **WHEN** `ceph-client-install`이 꾸러미를 확인한다
- **THEN** 대상 노드와 판, `does not know aes256k keys`를 담아 실패하고 지원하는 판으로 다시 실행하면 성공한다

#### Scenario: 설치 요청

- **WHEN** `{"node": "node1"}`로 부른다
- **THEN** 202이고 감사 로그의 설명은 `ceph client install node1`이며, Task는 빠진 꾸러미만 설치한다

#### Scenario: 위트니스

- **WHEN** 위트니스 노드로 부른다
- **THEN** 400이고 문구는 `node "witness" is a witness and runs no VMs`다

#### Scenario: 준비되지 않은 Ceph와 쓸 수 없는 노드

- **GIVEN** `phase`가 `bootstrapping`이다
- **WHEN** 온라인 노드, 없는 노드, 오프라인 노드로 부른다
- **THEN** 차례로 202, 400 `invalid_request`, 409 `node_offline`이다
- **AND** Task는 노드에 다른 Ceph가 있는지 확인하지 않는다

### Requirement: Ceph 상태는 모니터 노드에서 읽고 5초 동안 다시 쓴다

API는 `GET /ceph/status`에 mon 노드에서 읽은 상태를 답하고, 요청을 받은 노드가 마지막으로 읽어 본 지 `[ceph] status_cache_secs`(기본 5초)가 지나지 않았고
`refresh`가 아니면 그 결과를 다시 써야 한다(SHALL).

#### Scenario: 어디서 읽나

- **WHEN** 요청을 받은 노드가 mon 노드다
- **THEN** 그 노드에서 직접 읽는다. 아니면 온라인인 mon 노드 모두에 함께 물어 먼저 온 답을 쓴다
- **AND** 답의 `via`는 읽은 노드, `read_at`은 읽은 때이고, 관리 설정을 쓰는 RBD 풀은 `pools[].orbivisor_pool`에 이름이 있다

#### Scenario: 구성 기록과 실시간 보고서의 파일 시스템 정보

- **GIVEN** 파일 시스템 이름은 `files`이고 MDS 노드가 등록돼 있다
- **WHEN** `GET /ceph`를 부른다
- **THEN** `fs`에는 이름, `mds`에는 노드 id 목록이 있고, 권한 조정 당시와 같은 노드·시작 시각으로 동작하는 QEMU가 남아 있으면 `wide_vms`에 VM id가 있다
- **AND** VM을 다시 켜 시작 시각이 바뀌면 그 QEMU는 대상에서 빠진다

#### Scenario: 파일 시스템 상태만 읽을 수 없다

- **GIVEN** `status.fs`와 `keys.fs`가 모두 있고 기본 상태 읽기는 성공한다
- **WHEN** `GET /ceph/status?refresh=true`에서 병행한 `ceph fs status files`만 실패한다
- **THEN** 200으로 기본 보고서를 돌려주고 파일 시스템의 `fs` 칸은 생략한다
- **AND** 이름이나 마운트 키가 없으면 이 명령을 부르지 않는다. 성공해도 `clients` 배열이 비면 `fs`가 빠진다. 첫 항목에서 파일 시스템 이름을 읽고, rank 0의 상태가 정확히 `active`일 때에만 `fs.active`를 채운다. `standby`인 서버는 `fs.standby`에 모은다

#### Scenario: 캐시와 새로 읽기

- **WHEN** 같은 노드의 API로 5초 안에 다시 부르고, 이어서 `?refresh=true`로 부른다
- **THEN** 앞의 것은 Ceph 명령을 돌리지 않고, 뒤의 것은 새로 읽는다
- **AND** 다른 노드의 API는 앞의 결과를 모르므로 스스로 읽는다

#### Scenario: 지금 읽지 못한다

- **GIVEN** 앞서 읽은 보고서가 있다
- **WHEN** 새로 읽기가 실패한다
- **THEN** 200이고 마지막 보고서에 `stale`이 참, `error`에 까닭이 있다

#### Scenario: 한 번도 읽지 못했다

- **WHEN** 첫 읽기가 실패한다
- **THEN** 503 `ceph_unreachable`이고 문구에 포트 3300·6789를 확인하라는 말이 있으며, 5초 동안은 다시 읽지 않고 같은 답을 준다

#### Scenario: 물을 모니터가 없다

- **GIVEN** 앞서 읽은 보고서가 없다
- **WHEN** `mons`가 비었거나, mon 노드가 모두 꺼졌거나, 물은 mon 노드가 모두 이 RPC를 모르는 옛 판이다
- **THEN** 앞의 둘은 503 `ceph_unreachable`이고 문구에 차례로 `the Ceph cluster has no monitor yet`, `no monitor node is online`이 있으며, 마지막은 409
  `cluster_upgrading`이다

#### Scenario: Ceph 명령 하나가 실패한다

- **WHEN** 기본 상태를 읽는 명령 열 가운데 하나가 실패한다
- **THEN** `osd perf`나 `osd crush rule dump`면 그 값만 비우고 답하며, 나머지 여덟 가운데 하나면 읽기 전체가 실패한다

#### Scenario: OSD가 있는 노드

- **GIVEN** 노드 `svc01`과 `svc02`가 있다
- **WHEN** 한 OSD의 CRUSH 호스트는 `svc01`이고, 다른 OSD는 호스트 이름은 모르는 것이지만 주소가 `svc02`의 IP다
- **THEN** `osds[].node`는 차례로 `svc01`, `svc02`다
- **AND** 이름과 주소가 서로 다른 노드를 가리키거나 그 IP를 가진 노드가 둘이면 `node`를 비운다

### Requirement: Ceph Task는 한 노드 안에서 차례로 돈다

노드는 자기에게 온 Ceph Task를 하나씩 차례로 실행하고 Task 전체에는 시간 한도를 두지 않아야 한다(SHALL).

#### Scenario: 한 노드에 OSD를 여럿 더한다

- **WHEN** `node2`에 `POST /ceph/osds`를 디스크 셋에 잇달아 보낸다
- **THEN** 셋 다 202이고, 앞 Task가 끝난 뒤 다음 Task가 시작한다

#### Scenario: 도는 중에 orbivisord가 다시 시작한다

- **WHEN** Ceph Task가 도는 동안 노드의 orbivisord가 다시 시작한다
- **THEN** Task는 이어서 돌지 않고 실패로 끝나며 잡은 `pending` 자리를 놓는다

### Requirement: CLI의 Ceph 바꾸기는 단계를 알리며 끝까지 기다린다

CLI는 `ceph init`·`ceph mon add`·`ceph mgr add`·`ceph osd add`·`ceph client install`이 만든 Task를 `--no-wait`가 아니면 두 시간까지 기다리며, 다시
읽은 진행 단계가 지난번과 다르면 stderr에 한 줄을 써야 한다(SHALL).

#### Scenario: 부트스트랩

- **WHEN** `orbivisorctl ceph init node1 --public-network 10.0.0.0/24`를 돌린다
- **THEN** stderr에 `ceph: installing-packages on node1` 같은 줄이 나오고(같은 단계는 한 번만, 0.2초 간격의 읽기 사이에 지나간 단계는 나오지 않는다), 끝나면 stdout에
  `ceph: cluster <fsid> ready (monitor and manager on node1)`이 나온다

#### Scenario: 짝수가 되는 모니터

- **WHEN** mon이 하나일 때 `ceph mon add node2`를 돌린다
- **THEN** `warning: an odd number of monitors (3 or 5) keeps quorum best`를 알리고 그대로 더한다

#### Scenario: 모든 노드에 클라이언트 설치

- **WHEN** `ceph client install --all`을 돌린다
- **THEN** 위트니스가 아닌 노드마다 Task를 모두 만든 뒤 하나씩 기다린다

#### Scenario: 기다리지 않는다

- **WHEN** `ceph mgr add node2 --no-wait`를 돌린다
- **THEN** stdout에 ``ceph: task <id> started; follow it with `orbivisorctl task get <id>` ``를 쓰고 끝난다

### Requirement: CLI의 Ceph 읽기는 상태를 보이고 낡았으면 경고한다

CLI는 `-o json`이 아니면 `ceph status`를 줄과 풀 표로, `ceph osd list`를 표로 보이고, 상태가 `stale`이면 얼마나 지난 것인지와 까닭을 stderr에 경고해야
한다(SHALL).

#### Scenario: 낡은 상태

- **GIVEN** 30초 전에 읽은 보고서가 `stale`로 온다
- **WHEN** `ceph status`나 `ceph osd list`를 돌린다
- **THEN** stderr에 `warning: Ceph status from 30s ago: <까닭>`이 나오고 stdout에는 그 보고서가 나온다

#### Scenario: 복구가 남아 있다

- **GIVEN** `recovery`가 모자란 사본 300/6000, 옮길 사본 60/6000, 초당 객체 2개·4 MiB다
- **WHEN** `ceph status`를 돌린다
- **THEN** `recovery: 5.0% degraded (300/6000), 1.0% misplaced, 4.0MiB/s, about 3m left` 줄이 있다
- **AND** 모자란 것도 옮길 것도 찾지 못한 객체도 없으면 그 줄이 없다

#### Scenario: 파일 시스템과 이전 권한을 쓰는 VM이 있다

- **GIVEN** 상태 보고서에 `fs`가 있고 `GET /ceph`의 `wide_vms`에 두 id가 있다
- **WHEN** 일반 출력으로 `ceph status`를 실행한다
- **THEN** `fs:` 줄에 이름, 활성·대기 MDS, 클라이언트 수, 사용량과 여유를 쓴다
- **AND** `GET /vms`로 찾은 이름과 찾지 못한 id를 정렬해 stderr에 옮기거나 껐다 켜라는 경고를 쓴다
- **AND** `-o json`이면 `GET /ceph/status` 응답만 쓰고 두 추가 요청을 보내지 않는다

#### Scenario: JSON 출력

- **WHEN** `ceph status`와 `ceph osd list`를 `-o json`으로 돌린다
- **THEN** 앞은 `GET /ceph/status`의 답 그대로, 뒤는 그 답의 `osds` 배열이다

### Requirement: 웹의 세우기는 여섯째 모니터와 확인 없는 지우기를 막는다

웹 화면 `/ceph`는 Ceph가 없으면 바꿀 권한이 있는 사용자에게만 세우기를 열고, 고른 mon이 다섯을 넘거나 지울 디스크의 이름을 다시 치지 않았으면
세우기를 시작하지 않아야 한다(SHALL).

#### Scenario: 지울 디스크

- **GIVEN** 세우기에서 `wipeable`인 디스크를 골랐다
- **WHEN** 장치 이름을 치지 않고 시작한다
- **THEN** 그 칸의 오류로 막히고 요청을 보내지 않는다

#### Scenario: 여섯째 모니터

- **GIVEN** mon이 이미 다섯이다
- **WHEN** 모니터 더하기 카드를 연다
- **THEN** 이미 다섯이라는 안내가 보이고 만들기 단추가 없다
- **AND** 처음 세우는 화면에서 여섯을 골라도 오류로 막힌다

#### Scenario: 권한이 없는 사용자

- **GIVEN** Ceph가 없고 사용자가 Ceph를 바꿀 수 없다
- **WHEN** `/ceph`를 연다
- **THEN** 세우기 단추 없이 Ceph가 없다는 안내만 보인다

### Requirement: 웹의 세우기는 요청을 차례로 보내고 실패하면 멈춘다

웹 화면 `/ceph`의 세우기는 `POST /ceph`, 모니터 하나씩, OSD, 풀, 클라이언트 차례로 앞 단계의 Task가 끝난 뒤에 다음 요청을 보내고, 하나라도 실패하면 멈춰야
한다(SHALL).

#### Scenario: 노드 셋에 세운다

- **GIVEN** 첫 노드 `node-a`, 모니터를 더할 `node-c`·`node-d`, 노드마다 디스크 하나를 골랐다
- **WHEN** 세우기를 시작한다
- **THEN** `POST /ceph`(node-a), `POST /ceph/mons`(node-c), `POST /ceph/mons`(node-d), `POST /ceph/osds` 셋, `POST /ceph/pools`(`{"name": "ceph", "size": 3}`)
  차례로 보낸다
- **AND** OSD끼리와 클라이언트끼리는 앞 것의 Task를 기다리지 않고 잇달아 보낸다

#### Scenario: 모니터 하나가 실패한다

- **WHEN** `node-c`의 모니터 Task가 실패한다
- **THEN** 까닭과 "다시"를 보이고 `node-d`의 모니터 요청을 보내지 않는다
- **AND** "다시"를 누르면 끝난 `POST /ceph`는 건너뛰고 `node-c`의 모니터부터 이어서 보낸다

#### Scenario: 처음 고른 값

- **GIVEN** 위트니스가 아닌 켜진 노드가 넷이고 유지보수 중인 노드는 없다
- **WHEN** 세우기를 연다
- **THEN** 설치 메모리(`memory_mib`)가 가장 큰 노드가 첫 노드, 남은 노드 가운데 이름 순으로 둘이 모니터, 데몬이 없는 나머지가 클라이언트로 골라져 있다
- **AND** OSD 디스크를 고르면 풀 `ceph`가 켜지고 복제 수는 3과 OSD 노드 수 가운데 작은 것이다

### Requirement: 웹은 끝나지 않은 세우기를 다시 하게 한다

웹 화면 `/ceph`는 `phase`가 `ready`가 아니면 `last_error`를 보이고, 끝나지 않은 Ceph Task가 없으면 Ceph를 바꿀 수 있는 사용자가 다시 할 수 있게 해야 한다(SHALL).

#### Scenario: 같은 노드에서 다시 한다

- **GIVEN** `node-a`에서 세우다 실패해 `last_error`가 있다
- **WHEN** "다시"를 누른다
- **THEN** `{"node": <node-a의 id>}`만 담아 `POST /ceph`를 보낸다

#### Scenario: 부트스트랩 노드가 꺼졌다

- **GIVEN** 부트스트랩 노드가 꺼졌거나 빠졌고 `mons`가 비어 있다
- **WHEN** `/ceph`를 연다
- **THEN** 그 노드에 남은 Task가 있어도 위트니스가 아닌 켜진 노드를 고르게 하고, 고른 노드로 `POST /ceph`를 보낸다

#### Scenario: 준비되기 전의 단추

- **WHEN** `phase`가 `bootstrapping`이다
- **THEN** 모니터·매니저·OSD·풀 더하기 단추는 꺼져 있고 클라이언트 꾸러미 설치만 켜져 있다

### Requirement: 웹은 Ceph 상태를 다시 읽으며 낡은 상태를 알린다

웹 화면 `/ceph`는 `GET /ceph`와 (mon이 있으면) `GET /ceph/status`를 10초마다 다시 읽고, 상태가 `stale`이면 읽은 때와 까닭을 경고로 보여야 한다(SHALL).

#### Scenario: 낡은 상태

- **WHEN** 상태가 `stale`이고 `error`가 `no monitor answered`다
- **THEN** 읽은 때와 `no monitor answered`가 든 경고가 마지막 보고서와 함께 보인다

#### Scenario: 상태를 읽지 못한다

- **WHEN** 상태 읽기가 503 `ceph_unreachable`이다
- **THEN** 까닭을 보이고 더하기 단추는 그대로 쓸 수 있다

#### Scenario: 이전 판의 노드가 섞여 있다

- **GIVEN** 관리자가 연 Ceph 화면에서 `ceph-fs`를 알리지 않는 노드가 있다
- **WHEN** 빠른 만들기 메뉴를 본다
- **THEN** 기존 RBD 풀 만들기는 보이고 MDS 추가와 파일 시스템 생성은 숨긴다

#### Scenario: 복구 진행

- **GIVEN** 모자란 사본이 30/600이고 초당 객체 1개, 2 MiB를 복구한다
- **WHEN** 상태를 본다
- **THEN** `5.0% degraded · 0.0% misplaced · 2 MiB/s · about 30s left`가 보인다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 관리 Ceph는 클러스터에 하나다 | `crates/orbivisor-api/src/ceph.rs::init_ceph` `crates/orbivisor-api/src/ceph.rs::retry_init` `crates/orbivisor-api/src/ceph.rs::require_ceph` | `crates/orbivisor-api/tests/ceph.rs::init_creates_the_cluster_and_keeps_the_keys_out_of_responses` `crates/orbivisor-api/tests/ceph.rs::init_moves_off_a_dead_bootstrap_node` | 시험 |
| Ceph 비밀 키는 밖으로 나가지 않는다 | `crates/orbivisor-types/src/ceph.rs::CephView` `crates/orbivisor-api/src/ceph.rs::get_ceph` `crates/orbivisor-api/src/watch.rs::WATCHABLE` | `crates/orbivisor-api/tests/ceph.rs::init_creates_the_cluster_and_keeps_the_keys_out_of_responses` `crates/orbivisor-types/src/ceph.rs::view_has_no_keys` | 시험 |
| 읽기는 cluster.read, 바꾸기는 cluster.admin이다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/ceph.rs::init_checks_the_request` `crates/orbivisor-api/tests/ceph.rs::adding_monitors_and_managers` | 시험 |
| 모든 노드가 기능을 알릴 때만 바꾼다 | `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::CEPH_SETUP` | `crates/orbivisor-api/tests/ceph.rs::init_checks_the_request` | 시험 |
| 데몬은 온라인인 비위트니스 노드에만 세운다 | `crates/orbivisor-api/src/ceph.rs::daemon_node` `crates/orbivisor-api/src/backups.rs::check_online` | `crates/orbivisor-api/tests/ceph.rs::init_checks_the_request` | 시험 |
| Ceph 망은 세울 때 정하고 그 뒤 바꾸지 않는다 | `crates/orbivisor-api/src/ceph.rs::init_ceph` `crates/orbivisor-api/src/ceph.rs::retry_init` `crates/orbivisor-types/src/ceph.rs::default_public_network` | `crates/orbivisor-api/tests/ceph.rs::init_checks_the_request` `crates/orbivisor-api/tests/ceph.rs::init_creates_the_cluster_and_keeps_the_keys_out_of_responses` | 시험 |
| 모니터 주소는 public 망 안의 노드 주소다 | `crates/orbivisor-api/src/ceph.rs::check_mon_addr` `crates/orbivisor-api/src/tasks/ceph.rs::mon` `crates/orbivisor-types/src/ceph.rs::mon_addr` | `crates/orbivisor-types/src/ceph.rs::mon_address_falls_back_to_interfaces_in_name_order` `crates/orbivisor-types/src/ceph.rs::mon_address_is_the_node_address_when_it_is_in_the_network` | 시험 |
| 부트스트랩은 첫 mon과 mgr이 선 뒤에 준비됨이 된다 | `crates/orbivisor-api/src/tasks/ceph.rs::init` `crates/orbivisor-driver/src/ceph/host.rs::wait_manager` `crates/orbivisor-api/src/ceph.rs::init_ceph` `crates/orbivisor-api/src/tasks/ceph.rs::init_keys` `crates/orbivisor-driver/src/ceph/host.rs::knows_key256` | `crates/orbivisor-api/tests/ceph_tasks.rs::init_bootstraps_a_monitor_and_a_manager` `crates/orbivisord/tests/ceph.rs::orbivisord_sets_up_ceph_and_runs_a_vm_on_its_pool` `crates/orbivisor-api/tests/ceph_tasks.rs::init_uses_aes256k_keys_when_ceph_knows_them` | 시험 |
| 실패한 부트스트랩은 까닭을 남기고 이어서 한다 | `crates/orbivisor-api/src/tasks/ceph.rs::finished` `crates/orbivisor-driver/src/ceph/host.rs::create_monitor` `crates/orbivisor-api/src/ceph.rs::retry_init` `crates/orbivisor-api/src/tasks/ceph.rs::init_keys` `crates/orbivisor-driver/src/ceph/host.rs::monitor_store` | `crates/orbivisor-api/tests/ceph_tasks.rs::a_failed_init_records_the_error_and_resumes` `crates/orbivisor-api/tests/ceph_tasks.rs::init_does_not_change_the_keys_under_an_existing_monitor` | 시험 |
| 부트스트랩은 죽은 노드에서만 다른 노드로 옮긴다 | `crates/orbivisor-api/src/ceph.rs::moved_init` `crates/orbivisor-api/src/ceph.rs::abandon_tasks` `crates/orbivisor-api/src/tasks/ceph.rs::check_init` `crates/orbivisor-api/src/tasks/ceph.rs::update_init` `crates/orbivisor-api/src/tasks.rs::begin` | `crates/orbivisor-api/tests/ceph.rs::init_moves_off_a_dead_bootstrap_node` `crates/orbivisor-api/tests/ceph_tasks.rs::an_init_moved_to_another_node_stops_before_mkfs` | 시험 |
| 남의 Ceph가 있는 노드에는 손대지 않는다 | `crates/orbivisor-driver/src/ceph/host.rs::check_foreign` `crates/orbivisor-driver/src/ceph/conf.rs::is_managed` | `crates/orbivisor-api/tests/ceph_tasks.rs::a_foreign_ceph_config_stops_the_task` `crates/orbivisor-driver/src/ceph/host.rs::a_cephadm_cluster_is_foreign` | 시험 |
| 꾸러미는 빠진 것만 배포판의 도구로 설치한다 | `crates/orbivisor-driver/src/ceph/host.rs::ensure_packages` `crates/orbivisor-driver/src/ceph/install.rs::dnf_install` `crates/orbivisor-driver/src/ceph/install.rs::rpm_name` `crates/orbivisor-driver/src/ceph/install.rs::ensure_repo` | `crates/orbivisor-driver/src/ceph/host.rs::ensure_packages_installs_only_the_missing_ones` `crates/orbivisor-driver/src/ceph/install.rs::rhel_adds_the_repository_then_installs_the_missing_packages` `crates/orbivisor-driver/src/ceph/install.rs::rhel_repository_file_and_repository_failures` `crates/orbivisor-driver/src/ceph/install.rs::other_distributions_are_refused` | 시험 |
| 데몬 노드의 Ceph는 18 이상이고 클러스터와 주 판이 같다 | `crates/orbivisor-driver/src/ceph/host.rs::ensure_packages` `crates/orbivisor-driver/src/ceph/host.rs::check_release` `crates/orbivisor-types/src/ceph.rs::MIN_MAJOR` `crates/orbivisor-api/src/tasks/ceph.rs::install` `crates/orbivisor-api/src/tasks/ceph.rs::check_key_type` `crates/orbivisor-driver/src/ceph/host.rs::knows_key256` | `crates/orbivisor-driver/src/ceph/host.rs::ensure_packages_reports_apt_failures_and_old_releases` `crates/orbivisor-api/tests/ceph_tasks.rs::adding_osds` `crates/orbivisor-api/tests/ceph_tasks.rs::a_node_that_does_not_know_aes256k_cannot_join` | 시험 |
| 쓸 수 없는 Ceph 설정이면 orbivisord가 시작하지 않는다 | `crates/orbivisord/src/config.rs::validate` `crates/orbivisor-driver/src/ceph/install.rs::check_repo` | `crates/orbivisord/src/config.rs::ceph_section_defaults_and_overrides` `crates/orbivisor-driver/src/ceph/install.rs::repository_settings_are_checked` | 시험 |
| 기본 데몬은 public 망에서, 게이트웨이는 S3 주소의 망에서 방화벽을 연다 | `crates/orbivisor-driver/src/ceph/install.rs::open_firewall` `crates/orbivisor-api/src/tasks/ceph.rs::open_firewall` `crates/orbivisor-api/src/tasks/ceph/fs.rs::add_mds` `crates/orbivisor-api/src/tasks/ceph/s3.rs::open_s3_port` `crates/orbivisor-driver/src/ceph/install.rs::open_zone` | `crates/orbivisor-driver/src/ceph/install.rs::opens_ceph_services_in_firewalld` | 시험 |
| 부트스트랩·mon·mgr Task는 클러스터에서 한 번에 하나다 | `crates/orbivisor-api/src/ceph.rs::check_busy` `crates/orbivisor-api/src/ceph.rs::create_exclusive` `crates/orbivisor-api/src/ceph.rs::PENDING_GRACE` `crates/orbivisor-api/src/tasks/ceph.rs::finished` | `crates/orbivisor-api/tests/ceph.rs::adding_monitors_and_managers` `crates/orbivisor-api/tests/ceph_tasks.rs::a_finished_task_releases_its_pending_slot` `crates/orbivisor-api/tests/ceph.rs::file_system_routes` | 시험 |
| 모니터는 다섯까지, 데몬은 노드마다 종류별로 하나다 | `crates/orbivisor-api/src/ceph.rs::add_mon` `crates/orbivisor-api/src/ceph.rs::add_mgr` `crates/orbivisor-types/src/ceph.rs::MAX_MONS` | `crates/orbivisor-api/tests/ceph.rs::adding_monitors_and_managers` | 시험 |
| 모니터를 더하기 전에 Ceph의 monmap을 확인한다 | `crates/orbivisor-api/src/ceph.rs::check_monmap` | `crates/orbivisor-api/tests/ceph.rs::adding_monitors_and_managers` | 시험 |
| 더한 mon과 mgr은 실제로 선 뒤에만 기록한다 | `crates/orbivisor-api/src/tasks/ceph.rs::start_mon` `crates/orbivisor-api/src/tasks/ceph.rs::start_mgr` `crates/orbivisor-driver/src/ceph/host.rs::create_manager` `crates/orbivisor-driver/src/ceph/host.rs::create_monitor` `crates/orbivisor-driver/src/ceph/host.rs::wait_quorum` | `crates/orbivisor-api/tests/ceph_tasks.rs::adding_a_monitor_updates_every_client_config` `crates/orbivisor-api/tests/ceph_tasks.rs::adding_a_manager` `crates/orbivisor-driver/src/ceph/host.rs::an_abandoned_bootstrap_store_does_not_join` `crates/orbivisor-driver/src/ceph/host.rs::a_joining_monitor_asks_the_existing_quorum` | 시험 |
| 노드에는 그 데몬에 필요한 키만 쓴다 | `crates/orbivisor-driver/src/ceph/host.rs::write_admin_keyring` `crates/orbivisor-driver/src/ceph/host.rs::write_bootstrap_osd` `crates/orbivisor-driver/src/ceph/host.rs::CLIENT_CAPS` `crates/orbivisor-driver/src/ceph/host.rs::opened` `crates/orbivisor-api/src/tasks/ceph/fs.rs::add_mds` `crates/orbivisor-api/src/tasks/ceph/fs.rs::remove_mds` `crates/orbivisor-api/src/tasks/ceph.rs::finished` `crates/orbivisor-api/src/tasks/ceph/s3.rs::add_rgw` `crates/orbivisor-api/src/tasks/ceph/s3.rs::remove_rgw` `crates/orbivisor-driver/src/ceph/install.rs::rpm_name` | `crates/orbivisor-api/tests/ceph_tasks.rs::adding_osds` `crates/orbivisor-api/tests/ceph_tasks.rs::adding_a_manager` `crates/orbivisor-driver/src/ceph/host.rs::bootstraps_a_monitor_and_a_manager` `crates/orbivisor-api/tests/ceph_tasks.rs::adding_and_removing_an_mds` `crates/orbivisor-api/tests/ceph_tasks.rs::the_admin_keyring_is_dropped_after_a_gateway_task` | 시험 |
| 모든 비위트니스 노드가 클라이언트 설정을 갖는다 | `crates/orbivisor-api/src/ceph_agent.rs::sync` `crates/orbivisor-driver/src/ceph/host.rs::write_client` `crates/orbivisor-driver/src/ceph/conf.rs::render_client_conf` `crates/orbivisor-api/src/ceph_agent.rs::ceph_changed` | `crates/orbivisor-api/tests/ceph_tasks.rs::the_agent_writes_client_configs` `crates/orbivisor-api/tests/ceph_tasks.rs::adding_a_monitor_updates_every_client_config` | 시험 |
| 클라이언트 꾸러미는 데몬 없는 노드에도 설치할 수 있다 | `crates/orbivisor-api/src/ceph.rs::install_client` `crates/orbivisor-api/src/tasks/ceph.rs::install_client` `crates/orbivisor-api/src/tasks/ceph.rs::check_key_type` | `crates/orbivisor-api/tests/ceph.rs::installing_client_packages` `crates/orbivisor-api/tests/ceph_tasks.rs::installing_client_packages` `crates/orbivisor-api/tests/ceph_tasks.rs::a_node_that_does_not_know_aes256k_cannot_join` | 시험 |
| Ceph 상태는 모니터 노드에서 읽고 5초 동안 다시 쓴다 | `crates/orbivisor-api/src/ceph.rs::get_ceph_status` `crates/orbivisor-api/src/ceph.rs::status_view` `crates/orbivisor-api/src/ceph.rs::read_report` `crates/orbivisor-api/src/ceph.rs::osd_node_of` `crates/orbivisor-driver/src/ceph/host.rs::report` `crates/orbivisor-api/src/ceph.rs::get_ceph` `crates/orbivisor-api/src/ceph.rs::local_report` `crates/orbivisor-api/src/ceph_fs.rs::still_wide` `crates/orbivisor-types/src/ceph.rs::CephView` `crates/orbivisor-driver/src/ceph/fs.rs::fs_status` | `crates/orbivisor-api/tests/ceph.rs::the_status_is_read_from_a_monitor_and_cached` `crates/orbivisor-api/src/ceph.rs::osd_hosts_map_to_nodes` `crates/orbivisor-api/tests/ceph.rs::the_status_includes_the_file_system` `crates/orbivisor-api/tests/ceph_tasks.rs::the_agent_keeps_caps_and_the_file_system_state` | 시험 |
| Ceph Task는 한 노드 안에서 차례로 돈다 | `crates/orbivisor-api/src/tasks.rs::queue` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-api/src/tasks.rs::start` | — | 코드 |
| CLI의 Ceph 바꾸기는 단계를 알리며 끝까지 기다린다 | `crates/orbivisorctl/src/ceph.rs::ceph` `crates/orbivisorctl/src/ceph.rs::wait` `crates/orbivisorctl/src/client.rs::CEPH_WAIT` | `crates/orbivisorctl/src/ceph.rs::progress_lines_once_per_stage` `crates/orbivisorctl/src/ceph.rs::even_monitor_counts_warn` `crates/orbivisorctl/src/ceph.rs::client_install_all_skips_witnesses` `crates/orbivisord/tests/ceph.rs::orbivisord_sets_up_ceph_and_runs_a_vm_on_its_pool` | 시험 |
| CLI의 Ceph 읽기는 상태를 보이고 낡았으면 경고한다 | `crates/orbivisorctl/src/ceph.rs::stale_warning` `crates/orbivisorctl/src/ceph.rs::osd_rows` `crates/orbivisorctl/src/ceph.rs::recovery_line` `crates/orbivisorctl/src/ceph.rs::ceph` `crates/orbivisorctl/src/ceph.rs::wide_warning` `crates/orbivisorctl/src/ceph.rs::fs_line` | `crates/orbivisorctl/src/ceph.rs::stale_status_warns_with_age_and_error` `crates/orbivisorctl/src/ceph.rs::recovery_line_shows_progress_and_time_left` `crates/orbivisorctl/src/ceph.rs::pool_and_osd_tables` `crates/orbivisorctl/src/ceph.rs::names_the_vms_with_the_old_permissions` `crates/orbivisorctl/src/ceph.rs::file_system_line_shows_missing_metadata_servers` | 시험 |
| 웹의 세우기는 여섯째 모니터와 확인 없는 지우기를 막는다 | `web/src/ceph/CephPage.tsx::CephPage` `web/src/ceph/create/setup.tsx::cephProblems` `web/src/ceph/create/quick.tsx::MonCard` | `web/src/ceph/CephPage.test.tsx` | 시험 |
| 웹의 세우기는 요청을 차례로 보내고 실패하면 멈춘다 | `web/src/ceph/create/CephSetup.tsx::CephRun` `web/src/ceph/create/setup.tsx::cephSteps` `web/src/ceph/create/setup.tsx::initialCeph` | `web/src/ceph/CephPage.test.tsx` | 시험 |
| 웹은 끝나지 않은 세우기를 다시 하게 한다 | `web/src/ceph/CephStatusView.tsx::CephStatusView` | `web/src/ceph/CephPage.test.tsx` | 시험 |
| 웹은 Ceph 상태를 다시 읽으며 낡은 상태를 알린다 | `web/src/ceph/ceph.ts::CEPH_REFRESH_MS` `web/src/ceph/ceph.ts::useCephStatus` `web/src/ceph/CephStatusView.tsx::CephStatusView` | `web/src/ceph/CephPage.test.tsx` | 시험 |

## 확인 메모

- **계보** — 계획 195의 게이트웨이도 데몬 설정을 갱신하며 전용 꾸러미와 임시 키링을 쓴다. 방화벽 영역 선택, RHEL 꾸러미 이름과 다른 요청의 충돌은 코드 대조다. 게이트웨이 생성·정리 순서는 `s3-gateway`에서 다룬다.
- **계보**:
  - 계획 56(설계 `docs/superpowers/specs/2026-11-11-availability-scale-design.md` §10)이 `ceph` 리소스, 부트스트랩, mon·mgr·OSD 더하기, 클라이언트
    설정, 상태 읽기, CLI·웹을 만들었다. 설계와 달리 바깥 Ceph를 넘겨받는 길은 두지 않았다.
  - 계획 130이 RHEL 계열의 dnf 설치와 firewalld 열기를 더했다.
  - 계획 194의 CephFS 1단계는 첫 mon을 만들 때와 노드를 더할 때 키 형식 호환을 확인하고 MDS를 데몬과 상태 보고서에 포함한다.
  - 설계와 계획은 필요한 곳만 검색해 읽었다. 안내서는 Ceph 자동 구성 절의 풀 정책 앞까지 읽었다.
- **실기 확인**: `crates/orbivisord/tests/ceph.rs`는 실제 Ceph를 루프 장치에 세우는 시험이다(돌리지는 않았다). 안내서는 Rocky 10.3에서 19.2.7이
  설치된다고 적었다. "실기 미확인"이라고 밝힌 동작은 검색에서 찾지 못했다.
- **문서와 코드의 차이**:
  - 안내서 Ceph 자동 구성의 파일 위치는 mon·mgr·OSD 설정과 mon·mgr의 admin 키링만 설명한다. MDS도 데몬 설정과 `/var/lib/ceph/mds`의 fsid를 확인하고 MDS 추가·제거 Task가 admin 키링을 임시로 쓴다(`crates/orbivisor-driver/src/ceph/host.rs::check_foreign`, `crates/orbivisor-api/src/tasks/ceph/fs.rs::add_mds`, `crates/orbivisor-api/src/tasks/ceph.rs::finished`).
  - `docs/guide/storage.md` Ceph 자동 구성의 명령 예 — `ceph osd list`의 열은 `ID HOST DEVICE CLASS SIZE USED UP IN` — 코드는 `USED` 뒤에
    `LATENCY`가 더 있다(`crates/orbivisorctl/src/ceph.rs::OSD_HEADERS`).
  - `POST /ceph/mons`의 OpenAPI 응답 — 202와 4XX만 적었다 — 코드는 monmap을 읽지 못하면 503 `ceph_unreachable`도 낸다
    (`crates/orbivisor-api/src/ceph.rs::check_monmap`).
  - `crates/orbivisor-api/src/ceph.rs`의 `PEER_TIMEOUT` 주석 — 상태는 명령 여덟을 함께 돌린다 — 기본 보고서가 명령 열 개를 돌리고 완성된 파일 시스템이 있으면 `fs status`도 병행한다(`crates/orbivisor-driver/src/ceph/host.rs::report`, `crates/orbivisor-api/src/ceph.rs::local_report`).
  - `docs/guide/storage.md` 같은 대목 — 부트스트랩이 실패하면 `ceph status`가 마지막 오류를 보인다 — CLI는 기본 보고서를 읽고 파일 시스템이 있으면 `GET /ceph`에서 `wide_vms`도 읽으나 `last_error`는 표시하지 않는다(`crates/orbivisorctl/src/ceph.rs::ceph`).
  - `docs/guide/storage.md` Ceph 자동 구성의 명령 예 — `ceph client install --all`은 데몬이 없는 노드에 설치한다 — 코드는 위트니스가 아닌 모든
    노드에 요청한다(`crates/orbivisorctl/src/ceph.rs::client_nodes`).
  - `POST /ceph/mgrs`의 API 설명 — 오류는 모니터 더하기와 같다 — 코드는 public 망 주소(400)와 monmap(409·503)을 확인하지 않는다
    (`crates/orbivisor-api/src/ceph.rs::add_mgr`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 첫 mon의 빈 admin 키·기존 mon 기록에 따른 형식 유지, 다른 MDS 디렉터리 거절, MDS의 방화벽과 설정 동기화, 단독 MDS Task와의 충돌은 코드로 확인했다.
  - 보고서의 파일 시스템 정보만 실패하거나 이름만 있는 경우, `GET /ceph`의 `wide_vms` 필터링과 CLI의 추가 요청 조건은 코드로 확인했다. 시험은 정상·미구성 응답, 에이전트의 이전 VM 기록 정리와 출력 도우미를 본다.
  - 관리 Ceph는 클러스터에 하나다: "아직 Ceph가 없다"의 `GET /ceph`.
  - Ceph 비밀 키는 밖으로 나가지 않는다: watch의 400이 종류 때문이라는 것(시험의 요청은 WebSocket이 아니어도 400을 받는다).
  - 모든 노드가 기능을 알릴 때만 바꾼다: 시험은 `POST /ceph`만 본다. mon·mgr·OSD·클라이언트 요청과 "읽기는 막지 않는다"는 코드로 확인했다.
  - 데몬은 온라인인 비위트니스 노드에만 세운다: 시험은 `POST /ceph`만 본다.
  - 모니터 주소는 public 망 안의 노드 주소다: 모니터 더하기의 400과 "mgr과 OSD만 두는 노드".
  - 부트스트랩은 죽은 노드에서만 다른 노드로 옮긴다: 판을 적을 때와 정족수 뒤의 확인(시험은 mon 저장소를 만들기 전만 본다).
  - 실패한 부트스트랩은 까닭을 남기고 이어서 한다: "실패의 원인 코드".
  - 부트스트랩·mon·mgr Task는 클러스터에서 한 번에 하나다: "OSD와 클라이언트는 자리를 잡지 않는다".
  - 감사 로그의 설명 가운데 둘: 같은 노드로 다시 부른 `POST /ceph`의 `ceph init on node1 (public 127.0.0.0/8, retry)`(실패한 부트스트랩은 까닭을
    남기고 이어서 한다), `ceph mgr add node2`(모니터는 다섯까지, 데몬은 노드마다 종류별로 하나다).
  - 모니터를 더하기 전에 Ceph의 monmap을 확인한다: "상태를 지금 읽지 못한다", 정족수 밖의 mon.
  - 기본 데몬은 public 망에서, 게이트웨이는 S3 주소의 망에서 방화벽을 연다: target이 `ACCEPT`인 영역.
  - 모든 비위트니스 노드가 클라이언트 설정을 갖는다: "옛 배치를 쓰는 노드가 섞여 있다", "쓰지 않는 때"의 Linux가 아닌 노드.
  - 클라이언트 꾸러미는 데몬 없는 노드에도 설치할 수 있다: "준비되지 않은 Ceph와 쓸 수 없는 노드".
  - Ceph 상태는 모니터 노드에서 읽고 5초 동안 다시 쓴다: 다른 mon 노드에 함께 묻는 길, "물을 모니터가 없다", 노드마다 따로인 캐시.
  - CLI의 Ceph 바꾸기는 단계를 알리며 끝까지 기다린다: 두 시간 한도와 `--no-wait`.
  - 웹의 세우기는 여섯째 모니터와 확인 없는 지우기를 막는다: 처음 세우는 화면에서 여섯을 고르기(시험은 모니터 더하기 카드만 본다).
  - 웹은 Ceph 상태를 다시 읽으며 낡은 상태를 알린다: 10초 주기.
- **다루지 않는 것**:
  - MDS 추가·제거와 파일 시스템 생성, 상세 상태와 웹 구성은 `ceph-fs`, Rocky·Alma 10의 `ceph-volume` 호환 설정은 `ceph-osds`
  - 노드의 디스크 목록과 OSD로 쓸 수 있는지 가르기, OSD 더하기의 디스크 확인과 Task, OSD 빼기, 디스크 바꾸기 — `ceph-osds`(권한·기능 확인·대상
    노드처럼 mon·mgr 더하기와 함께 쓰는 규칙은 여기에 있다)
  - mon·mgr 빼기, 차례 재시작, 유지보수의 `noout`과 멈춰도 되는지 묻기 — `ceph-lifecycle`
  - Ceph 풀 만들기·정책·CRUSH 계층 — `ceph-pools`, 클라이언트 키 교체와 키링에 담는 세대 — `ceph-keys`
  - 바깥 Ceph를 RBD 풀로 쓰기와 풀 등록 — `storage-pools`
  - 클러스터에서 뺀 노드를 Ceph 기록에서 지우고 손으로 할 일을 경고하기(`crates/orbivisor-api/src/ceph.rs::forget_node`) — `cluster-membership`
  - 빠진 노드의 Task를 실패로 끝내기와 Task 조회 — `tasks`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 다른 노드로 옮긴 부트스트랩이 옛 노드가 적은 판에 막힌다. 지금 동작 — 옛 노드가 꾸러미를 설치하면 `release`가 적히고, 옮길 때
    `init_node`만 바꾸고 `release`는 그대로 둔다. 새 노드의 주 판이 다르면 mon이 하나도 없는데도 `the cluster runs …; upgrade the packages first`로
    실패하고, 다시 불러도 같다. 의심하는 까닭 — 판 비교는 도는 클러스터와 맞추려는 것인데 이때는 도는 데몬이 없다. 앵커 —
    `crates/orbivisor-api/src/ceph.rs::retry_init`, `crates/orbivisor-api/src/tasks/ceph.rs::install_daemon`,
    `crates/orbivisor-driver/src/ceph/host.rs::check_release`.
  - 결함 의심: 다시 부른 `POST /ceph`는 노드의 public 망 주소를 확인하지 않는다. 지금 동작 — 망 안에 주소가 없는 노드로 옮기면 202로 받고, Task가
    꾸러미를 설치한 뒤 `has no address in the Ceph public network`로 실패한다. 의심하는 까닭 — 처음 세우기는 같은 노드를 400으로 거절하고,
    `POST /ceph`의 API 설명도 망 안 주소가 없으면 400이라고 한다. 앵커 — `crates/orbivisor-api/src/ceph.rs::retry_init`,
    `crates/orbivisor-api/src/ceph.rs::check_mon_addr`, `crates/orbivisor-api/src/tasks/ceph.rs::mon`.
  - 결함 의심: `ceph client install --all`이 꺼진 노드에서 멈춘다. 지금 동작 — 오프라인 노드도 대상에 넣어 그 노드의 409 `node_offline`에서 명령이
    끝나고, 앞서 만든 Task의 id를 알리지 않는다. 의심하는 까닭 — 꺼진 노드 하나 때문에 나머지 노드에 설치하지 못한다. 앵커 —
    `crates/orbivisorctl/src/ceph.rs::client_nodes`, `crates/orbivisorctl/src/ceph.rs::ceph`.
  - 결함 의심: 웹 세우기의 "다시"가 고른 망을 버린다. 지금 동작 — 첫 `POST /ceph`가 요청에서 거절되어 리소스가 만들어지지 않았어도 "다시"는
    노드만 보내, 고른 `public_network`와 `cluster_network` 대신 노드 주소의 서브넷으로 세워진다. 의심하는 까닭 — 망은 세운 뒤 바꿀 수 없는데
    사용자에게 알리지 않는다. 앵커 — `web/src/ceph/create/CephSetup.tsx::CephRun`, `crates/orbivisor-api/src/ceph.rs::init_ceph`.
  - 결함 의심: `ceph osd list -o json`이 낡은 상태임을 알리지 않는다. 지금 동작 — `osds` 배열만 내고 `stale`과 `error`를 버리며 경고도 쓰지 않는다.
    의심하는 까닭 — 스크립트가 지난 상태를 지금 것으로 읽는다. 앵커 — `crates/orbivisorctl/src/ceph.rs::ceph`.
  - 의문: 자리(`pending`)의 60초 유예는 Task id의 시각과 요청을 받은 노드의 시계를 견준다. 코드로는 시계가 60초 넘게 어긋난 노드로 거의 함께 온 두
    요청이 모두 지나갈 수 있다. 안내서는 노드의 시계를 NTP로 맞추라고 한다. 앵커 — `crates/orbivisor-api/src/ceph.rs::made_within`.
