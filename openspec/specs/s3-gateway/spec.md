# s3-gateway

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 storage · 계보 계획 195 · 안내서 `docs/guide/storage.md#s3-버킷계획-195-기능-ceph-s3s3-buckets`

## Purpose

클러스터 관리자는 Orbivisor가 관리하는 Ceph에 S3 호환 저장소를 열고 접속 이름·주소·인증서와 게이트웨이(RGW)를 관리한다.
운영자는 게이트웨이별 응답과 주소를 맡은 노드를 확인하고, 게이트웨이를 한 대씩 추가·제거하거나 설정을 바꿀 수 있다.

## Requirements

### Requirement: S3 변경은 클러스터 관리자와 모든 노드의 기능 지원이 필요하다

API는 `POST /ceph/s3`, `PATCH /ceph/s3`, `DELETE /ceph/s3`, `POST /ceph/rgw`, `DELETE /ceph/rgw/{node}`를 처리할 때 루트의 `cluster.admin`과 모든 노드의 `ceph-s3` 지원을 확인해야 한다(SHALL).

#### Scenario: 쓰기 권한이 없다

- **WHEN** viewer가 다섯 경로 중 하나로 변경을 요청한다
- **THEN** 403 `forbidden`이다

#### Scenario: 구판 노드가 남아 있다

- **WHEN** 관리자가 `ceph-s3`를 알리지 않은 노드가 있는 클러스터에서 S3를 켠다
- **THEN** 관리 Ceph가 있는지 확인하기 전에 409 `cluster_upgrading`이다. 다른 네 변경도 같은 제한을 받는다
- **AND** 원격 노드의 게이트웨이 Task와 `rgw`를 포함한 `ceph-node-restart`도 만들 때 기능을 확인한다

#### Scenario: 기능을 쓰지 않는 Ceph

- **WHEN** S3 설정이 없고 게이트웨이 목록이 모두 비어 있다
- **THEN** 저장할 때 `spec.s3`, `status.rgw`, `status.rgw_down`을 생략한다

### Requirement: S3 변경은 다른 Ceph 데몬 변경과 같은 자리를 쓴다

API는 관리 Ceph가 `ready`이고 다른 데몬 변경이 자리를 차지하지 않았을 때만 S3 변경 Task의 자리를 잡고 켜기와 끄기에는 RBD 키의 권한 변경도 확인해야 한다(SHALL).

#### Scenario: Ceph를 준비하는 중이다

- **WHEN** 관리자가 올바른 설정으로 S3를 켠다
- **THEN** 관리 Ceph가 없으면 404 `not_found`, 부트스트랩 중이면 409 `ceph_not_ready`다

#### Scenario: 다른 변경이 먼저 시작됐다

- **WHEN** 부트스트랩, mon·mgr·MDS·게이트웨이 추가나 제거, CephFS 생성, S3 변경, 차례 재시작 중 하나가 끝나기 전에 S3를 바꾼다
- **THEN** 같은 Ceph의 미완료 Task를 찾으면 409 `ceph_busy`다. `pending`의 Task가 아직 없어도 id를 만든 지 60초 미만이면 자리가 찬 것으로 본다
- **AND** 리비전이 맞지 않으면 다시 읽어 검사한다. 자리를 잡은 뒤 Task를 만들지 못하면 자기 자리를 놓는다

#### Scenario: RBD 키를 교체하고 있다

- **WHEN** `ceph-pool-create`, `ceph-key-rotate`, `ceph-key-revoke`가 끝나지 않았거나 `client_next`가 남았을 때 켜거나 끈다
- **THEN** 409 `ceph_busy`다. 반대로 켜기나 끄기 Task도 풀 생성과 키 교체·폐기 요청을 막는다

### Requirement: 조회는 등록된 게이트웨이와 주소별 응답 노드를 구분한다

API는 루트의 `cluster.read`로 `GET /ceph/s3`를 요청하면 저장된 `settings`와 `gateways`, `addresses`, `certificate`를 반환해야 한다(SHALL).

#### Scenario: 설정이 없다

- **WHEN** 관리 Ceph 또는 `spec.s3`가 없는 상태에서 조회한다
- **THEN** 404 `not_found`다. 설정이 있으면 게이트웨이가 아직 없어도 200이며 `gateways`는 빈 배열이다

#### Scenario: 주소 주인이 응답하지 않는다

- **WHEN** `node1`은 온라인이고 `node2`는 온라인이지만 `rgw_down`에 있다
- **THEN** `gateways`에 노드 id·이름과 함께 각각 `ok`, `silent`를 보인다. 오프라인이면 `offline`이 우선이다
- **AND** `addresses`에는 설정 순서대로 주소를 담고 `vip-holder`의 노드가 `ok`일 때만 `node`에 이름을 넣는다

#### Scenario: 인증서 정보가 있다

- **WHEN** 클러스터 CA 또는 별도 인증서를 쓰는 S3를 조회한다
- **THEN** 클러스터 CA이면 `names`에 호스트·와일드카드·S3 IP를 싣는다. 올린 인증서나 발급받은 ACME 인증서는 확인할 수 있는 이름 `name`, SAN `names`와 만료 시각 `not_after`를 유닉스 초로 제공한다

### Requirement: S3 접속 설정은 DNS 이름과 IPv4 주소 목록을 검증한다

API는 S3를 켜거나 바꿀 때 `host`, `port`, `addresses`의 값이 허용 범위를 벗어나면 400 `invalid_s3`로 거절해야 한다(SHALL).

#### Scenario: 최소 설정

- **WHEN** `{"s3":{"host":"s3.example.com"}}`으로 켠다
- **THEN** 기본 포트는 443이고 S3 전용 주소 없이 노드 주소를 쓴다. 클러스터 CA가 인증서를 낸다

#### Scenario: 호스트나 포트가 잘못됐다

- **WHEN** `s3`, `S3.example.com`, IP, 190자 이름, 포트 0 또는 8006을 준다
- **THEN** 거절한다. 호스트는 점이 있는 소문자 DNS 이름으로 189자 이하여야 한다. 각 부분은 소문자·숫자·가운데의 하이픈으로 1~63자다

#### Scenario: 주소 개수나 형식이 맞지 않는다

- **WHEN** 주소 9개, 접두사가 없는 주소, `10.0.0.50/24`와 `10.0.0.50/16`을 함께 준 목록 중 하나를 쓴다
- **THEN** 거절한다. 서로 다른 IPv4 주소를 0~8개 받으며 `/1`부터 `/32`까지의 한두 자리 접두사가 필요하다
- **AND** 미지정·루프백·멀티캐스트·링크 로컬 주소와 `255.255.255.255`도 거절한다

### Requirement: 관리 API와 노드에 쓰이는 이름과 주소를 분리한다

API는 S3 호스트 또는 그 하위에 관리용 이름이 있거나 새 S3 주소가 노드나 관리 VIP에 쓰이면 400 `invalid_s3`로 거절해야 한다(SHALL).

#### Scenario: 하위 이름을 관리용으로 쓴다

- **WHEN** 웹 출처가 `https://ui.web.example:8443`인데 S3에 `web.example`을 준다
- **THEN** 거절한다. `api_names`, 웹 출처의 호스트, 노드 이름과 접속 호스트, 관리 API에 설치하는 ACME 인증서 이름을 대소문자 구분 없이 검사한다
- **AND** 반대로 S3를 켠 뒤 관리 API 이름·웹 출처 또는 API용 인증서에 S3 이름을 넣어도 400이다

#### Scenario: 노드가 보고한 주소를 다시 쓴다

- **WHEN** 현재 S3에 속한 `10.0.0.50`을 그대로 두고 포트만 고친다
- **THEN** 노드에 붙어 있어도 기존 S3 IP는 새 주소 검사에서 제외한다. 새 주소는 노드 IP 또는 S3 표시가 없는 VIP 주인 기록과 겹치면 거절한다

### Requirement: 외부 인증서는 S3 호스트를 증명해야 한다

API는 `certificate`로 올린 인증서나 ACME 인증서를 새로 선택할 때 S3 호스트를 증명하면서 관리용 이름을 증명하지 않는 인증서만 받아야 한다(SHALL).

#### Scenario: 인증서가 없거나 용도가 다르다

- **WHEN** 지정한 `uploaded` id가 없거나, `acme` 인증서가 미발급이거나 `install`이 `s3`가 아니다
- **THEN** 400 `invalid_s3`다. 같은 S3용 ACME 참조를 유지한 채 재발급 중이라 `shared`가 비어 있으면 이름 검사를 건너뛴다

#### Scenario: 한 단계 와일드카드

- **WHEN** S3가 `s3.example.com`이고 관리 API가 `opl.example.com`일 때 `*.example.com`을 고른다
- **THEN** 관리 이름도 증명하므로 거절한다. `s3.example.com` 하나만 있는 인증서는 허용한다

#### Scenario: 사용 중인 인증서를 바꾼다

- **WHEN** 기존 참조의 이름을 S3 호스트와 맞지 않게 바꾸거나 인증서를 삭제한다
- **THEN** 이름을 바꾸면 400, 삭제는 409 `certificate_in_use`다

### Requirement: 자동 배치는 기존 게이트웨이를 포함해 두 대를 목표로 한다

API는 켜기 요청에 `nodes`가 없으면 온라인이고 위트니스나 유지보수 노드가 아닌 후보를 여유 메모리가 많은 순서로 골라 기존 게이트웨이를 포함해 두 대까지 채워야 한다(SHALL).

#### Scenario: 주소를 맡을 후보가 한 대다

- **WHEN** `10.0.0.50/24`를 맡을 수 있는 노드가 `10.0.0.11/24` 한 대뿐이다
- **THEN** 한 대로도 진행할 수 있다. 여유 메모리가 같으면 노드 이름순으로 고른다. 주소가 없으면 서브넷 조건을 적용하지 않는다

#### Scenario: 주소를 노드에 대응할 수 없다

- **WHEN** 골라 놓은 기존·신규 노드 중 S3 주소를 하나도 맡을 수 없는 노드가 있거나 맡을 노드가 없는 주소가 있다
- **THEN** 400 `invalid_s3`다. 노드가 보고한 인터페이스의 접두사를 기준으로 검사하며 S3 IP 자체는 제외한다

#### Scenario: 노드를 직접 고른다

- **WHEN** `nodes`에 노드 이름과 id를 나열한다
- **THEN** 기존 노드와 중복된 id를 새 대상에서 뺀다. `[]`이면 자동으로 보충하지 않으며 기존 노드도 없으면 400 `invalid_s3`다
- **AND** 없는 노드나 위트니스는 400 `invalid_request`, 오프라인은 409 `node_offline`이다. 직접 지정하면 유지보수 여부로 거르지 않는다

### Requirement: 저장 정책에 맞는 장애 영역 수로 복제 수를 정한다

API는 S3를 켤 때 `stale=false`인 Ceph 보고서에서 정책에 맞는 `up`·`in` OSD의 자리를 세어 `size`와 이레이저 코딩의 조각 수를 검사해야 한다(SHALL).

#### Scenario: 기본 복제 수

- **WHEN** 기본 정책에서 OSD를 놓은 호스트가 두 대이고 `size`를 생략한다
- **THEN** 복제 수는 2다. 기본값은 자리 수와 3 중 작은 값이다. 한 자리뿐이면 `size=1`을 명시해야 한다
- **AND** 자리가 없으면 409 `ceph_not_ready`, 1~3 밖이거나 자리보다 많은 `size`는 400 `invalid_request`, 지난 보고서만 있으면 503 `ceph_unreachable`이다

#### Scenario: 이레이저 코딩과 장치 종류

- **WHEN** `policy.ec`에 `k=2`, `m=1`을 주고 `device_class`를 `ssd`로 고른다
- **THEN** 해당 장치 종류로 세 자리가 필요하다. `k`는 2~10, `m`은 1~4, 장치 종류는 소문자·숫자 1~32자다. 값이 틀리거나 자리가 부족하면 400 `invalid_request`다
- **AND** `failure_domain`의 기본은 `host`다. `osd`는 장치별로 세고 `rack`, `row`, `room`은 그 계층의 이름별로 센다. 뒤 세 값에는 `ceph-crush-topology`도 필요하다

### Requirement: 같은 접속 설정으로 미완료된 켜기를 이어간다

API는 `POST /ceph/s3`에서 기존 `spec.s3`가 있으면 요청의 `s3`와 같은지 확인하고 모든 등록 게이트웨이 노드가 온라인일 때만 `ceph-s3-enable` Task를 만들어야 한다(SHALL).

#### Scenario: 다른 이름으로 다시 켠다

- **WHEN** `s3.example.com`이 설정된 상태에서 `s4.example.com`으로 켜기를 요청한다
- **THEN** 409 `ceph_s3_exists`다. 이름이나 포트, 주소 목록, 인증서를 바꾸려면 `PATCH /ceph/s3`를 쓴다

#### Scenario: 켜기를 접수한다

- **WHEN** 설정과 노드, 정책 검사를 통과한다
- **THEN** 202와 함께 관리 Ceph를 대상으로 하는 Task를 돌려준다. 켜기·수정·끄기는 온라인 mon 중 id가 가장 작은 노드에 맡기며 고를 수 없으면 409 `node_offline`이다
- **AND** Task에는 `s3`, `size`, `policy`와 새로 추가할 노드 id 목록 `nodes`를 담는다. 감사 설명에는 호스트, 지정 주소, 복제 수와 추가할 노드 이름을 남긴다

#### Scenario: 풀 생성이나 패키지 설치가 실패했다

- **WHEN** 같은 접속 설정으로 켜기를 다시 요청한다
- **THEN** 이미 만든 풀은 다시 만들지 않는다. 등록만 된 게이트웨이도 다시 맞추므로 새 `nodes`가 없어도 중단된 설치를 계속할 수 있다

### Requirement: 다른 용도의 풀이나 다른 realm·zone을 발견하면 멈춘다

드라이버는 켜기와 삭제 전에 S3용 풀 목록과 Ceph의 realm·zone을 검사하고 다른 용도가 확인되면 작업을 중단해야 한다(SHALL).

#### Scenario: 뿌리 풀이 없다

- **WHEN** `.rgw.root`를 비롯한 S3용 풀 일곱 개가 모두 없다
- **THEN** 검사 중 `radosgw-admin`을 호출하지 않는다. 뿌리 풀 없이 `s3.rgw.log`만 있는 경우에는 다른 설정으로 판정한다

#### Scenario: 기존 용도가 다르다

- **WHEN** 대상 풀에 `rgw` 이외의 용도가 있거나 뿌리 풀이 있고 `orbivisor` 외의 realm 또는 `s3` 외의 zone이 있다
- **THEN** 켜기 Task는 `spec.s3`를 쓰거나 RBD 권한을 바꾸기 전에 실패한다. 삭제도 풀을 지우지 않는다
- **AND** 뿌리 풀이 있고 realm·zone 목록이 비었다면 생성을 이어갈 수 있다

### Requirement: 객체 풀을 만들기 전에 RBD 클라이언트의 권한을 좁힌다

켜기 Task는 S3 설정을 저장한 뒤 RBD 클라이언트 키를 풀별 권한으로 바꾸고 이전 권한으로 연결했을 수 있는 VM을 기록해야 한다(SHALL).

#### Scenario: VM이 RBD 풀에 연결돼 있다

- **WHEN** 처음 S3를 켠다
- **THEN** `narrowing-keys`에서 현재·이전 세대의 클라이언트 권한에서 S3용 일곱 풀을 제외한다. 실패하면 객체 풀 생성으로 넘어가지 않는다
- **AND** 기존 CephFS 키와 등록 게이트웨이가 모두 없으면 관리 RBD를 쓰는 QEMU를 `status.wide`에 기록한다. 이동 중인 VM이 제한 시간까지 그대로면 중단한다

#### Scenario: 이후에 RBD 풀을 만든다

- **WHEN** CephFS 없이 S3만 켠 상태에서 관리 RBD 풀을 추가한다
- **THEN** 새 풀 이름을 권한 계산에 포함한다. 대표 mon의 에이전트도 대상 키나 필요한 권한이 달라지면 다시 맞춘다

### Requirement: 일곱 풀이 활성화되면 S3 전용 zone을 구성한다

드라이버는 S3용 일곱 풀에 `rgw` 용도를 붙이고 PG가 활성화된 뒤에 realm과 zonegroup `orbivisor`, zone `s3`를 구성해야 한다(SHALL).

#### Scenario: 작은 풀과 객체 풀

- **WHEN** `creating-pool` 단계에서 새로 풀을 만든다
- **THEN** `.rgw.root`, `s3.rgw.control`, `s3.rgw.meta`, `s3.rgw.log`, `s3.rgw.buckets.index`, `s3.rgw.buckets.non-ec`는 초기 PG 8개의 복제 풀이다
- **AND** `s3.rgw.buckets.data`에는 `bulk`를 켠다. 이레이저 코딩을 선택하면 이 풀만 조각으로 저장한다. 복제 풀에는 복제 수와 배치 규칙을 적용한다

#### Scenario: 풀 생성 명령이 성공했지만 풀이 없다

- **WHEN** `.rgw.root`에 `--yes-i-really-mean-it`을 붙여 만든 뒤 목록에서 찾지 못한다
- **THEN** 종료 코드가 0이어도 실패한다. 새로 만드는 풀마다 다시 확인한다

#### Scenario: zone까지 만든 뒤 재실행한다

- **WHEN** `creating-zone` 단계에서 세 목록이 모두 차 있다
- **THEN** 기존 항목은 다시 만들지 않고 `period update --commit`을 실행한다. 빈 목록에 대해서만 차례대로 기본 realm, 주·기본 zonegroup, 주·기본 zone을 만든다

### Requirement: 대표 mon은 게이트웨이 작업을 한 노드씩 처리한다

대표 mon은 켜기·수정·끄기에서 등록 노드를 순회하며 자신은 직접 처리하고 다른 노드는 해당 노드의 하위 Task가 성공해야 다음으로 넘어가야 한다(SHALL).

#### Scenario: 등록한 노드를 순회한다

- **WHEN** 켜기에서 zone 구성을 마친다
- **THEN** 새 대상 id를 모두 `status.rgw`에 먼저 넣는다. 기존 노드까지 순회하며 켜기·수정이면 `ceph-rgw-add`, 끄기면 `ceph-rgw-remove`를 실행한다

#### Scenario: 원격 노드 작업이 끝나지 않는다

- **WHEN** 다른 노드의 하위 Task가 실패하거나 사라지거나 1시간 내에 끝나지 않는다
- **THEN** 상위 Task가 오류를 반환한다. 노드 내에서는 같은 Ceph 대상의 Task가 순서대로 실행되며 Ceph 작업 전체에 공통 시간 제한을 씌우지 않는다

#### Scenario: 작업 도중 노드 데몬이 재시작한다

- **WHEN** 이전 데몬이 실행하던 S3 Task를 다시 발견한다
- **THEN** 자동으로 이어가지 않고 `task_interrupted`로 실패를 기록한다. 종료 처리에서 자기 `pending`을 해제한다. S3 Task의 취소 API는 409 `not_cancellable`이다

### Requirement: 게이트웨이는 새 노드나 응답 없는 노드에 추가한다

API는 S3 설정이 있을 때 `POST /ceph/rgw`의 `node`가 게이트웨이를 맡을 수 있고 이미 정상으로 등록된 노드가 아니면 해당 노드에서 `ceph-rgw-add`를 시작해야 한다(SHALL).

#### Scenario: 이전에 등록한 노드다

- **WHEN** `{"node":"node1"}`으로 추가를 요청한다
- **THEN** `rgw`에 있고 `rgw_down`에는 없으면 409 `ceph_exists`, `rgw_down`에도 있으면 202로 다시 맞춘다. S3를 켜지 않았으면 404 `not_found`다
- **AND** S3 주소가 있는데 하나도 맡지 못하는 노드는 400 `invalid_s3`다. 감사 설명에 `ceph rgw add`와 노드 이름을 남긴다

#### Scenario: 설치를 시작한다

- **WHEN** 노드가 플랫폼·기존 Ceph·포트 검사를 통과했다
- **THEN** Ceph 데몬 패키지와 Debian 계열 `radosgw` 또는 RHEL 계열 `ceph-radosgw`를 설치하고 판과 키 종류를 확인한다. 패키지 설치 오류에는 `package_install_failed`를 붙인다
- **AND** 방화벽과 설정 파일을 준비한 뒤 인증서를 받기 전에 노드를 `rgw`에 기록한다. 별도 추가·제거 Task가 성공하거나 실패하면 mon·mgr이 없는 노드에서 임시 admin 키링을 지우고 지우지 못하면 경고한다

### Requirement: 노드가 직접 연 S3 포트를 추적한다

노드는 S3 서비스가 필요한 인터페이스의 firewalld 영역에 TCP 포트를 열고 자신이 연 포트를 기록해 새 설정에서 빠졌거나 게이트웨이를 제거할 때 닫아야 한다(SHALL).

#### Scenario: 새 포트로 바꾼다

- **WHEN** 적용했던 포트가 443이고 8443으로 바꾼다
- **THEN** `ss`로 8443을 먼저 확인해 다른 프로그램이 쓰면 기존 프로세스를 멈추기 전에 실패한다. 같은 포트로 다시 맞추면 이 검사를 생략한다
- **AND** 새 포트로 응답한 뒤 기록한 `443/tcp`를 닫는다. 제거할 때는 `8443/tcp`도 닫는다

#### Scenario: 어느 영역에 포트를 열지 고른다

- **WHEN** S3 주소가 있거나 노드 주소를 쓰도록 비워 두었다
- **THEN** S3 주소가 있으면 현재 인터페이스에서 같은 서브넷을 찾아 하나도 없으면 실패한다. 비어 있으면 Ceph public 망에서 고르고 찾지 못하면 경고한다
- **AND** firewalld가 실행되지 않거나 `trusted` 또는 `ACCEPT` 영역이면 열기를 생략한다. 영구·현재 규칙에 모두 열려 있던 포트는 새로 기록하지 않는다

### Requirement: 게이트웨이 유닛은 S3 전용 설정으로 시작한다

드라이버는 인증서 파일을 확인하고 S3 전용 HTTPS 설정과 노드별 키링을 갖춘 뒤 게이트웨이 유닛을 활성화해야 한다(SHALL).

#### Scenario: 새 게이트웨이를 만든다

- **WHEN** `node1`에서 `tls.pem`을 마련하고 `rgw.node1`을 만든다
- **THEN** `client.rgw.node1`에 DNS 이름·프런트엔드·realm·zonegroup·zone을 설정하고 `rgw_enable_apis=s3`, `rgw_run_sync_thread=false`를 쓴다
- **AND** IPv4 `0.0.0.0`의 지정 포트에서 HTTPS를 열고 TLS 1.2 미만을 끈다. `ssl_certificate`와 `ssl_private_key`는 같은 파일을 쓰며 `ssl_reload=5`다

#### Scenario: 키링이 없거나 비어 있다

- **WHEN** `creating-gateway` 단계에서 게이트웨이 키가 필요하다
- **THEN** mon `allow r`, osd `allow rwx tag rgw *=*` 권한으로 키를 받는다. 비어 있지 않은 키링은 재사용하며 파일 모드는 `0600`으로 맞춘다

#### Scenario: 유닛이 켜졌지만 응답하지 않는다

- **WHEN** `ceph-radosgw.target`과 `ceph-radosgw@rgw.node1`을 활성화했다
- **THEN** 유닛이 활성 상태가 된 뒤에도 `waiting-for-gateway`에서 로컬 응답을 기다린다. 기본 5초 간격, 5분 한도이며 응답이 없으면 포트와 유닛 로그 확인 방법을 담아 실패한다

### Requirement: 노드별 인증서를 갱신할 때 기존 파일을 보호한다

게이트웨이 노드는 클러스터 CA가 낸 인증서나 지정한 인증서와 개인 키가 맞는지 확인한 뒤 내용이 달라진 경우에만 `tls.pem`을 교체해야 한다(SHALL).

#### Scenario: 클러스터 CA로 발급한다

- **WHEN** 호스트가 `s3.example.com`이고 S3 주소가 `10.0.0.50/24`다
- **THEN** SAN은 호스트·`*.s3.example.com`·`10.0.0.50`이다. 노드 주소를 보태지 않는다. 이름이 정확히 맞고 현재 CA가 서명했으며 갱신할 때가 아니면 재사용한다

#### Scenario: CA 키가 잠겨 있다

- **WHEN** 이름이 맞는 인증서가 없어 서명 요청이나 발급본 수령을 기다린다
- **THEN** 노드의 대기 한도와 30초 중 짧은 쪽을 적용한다. 미서명 요청이 이미 있으면 `orbivisorctl cluster ca sign` 후 다시 시도하라고 알린다
- **AND** 잠긴 동안에는 이름이 맞는 기존 인증서로 계속할 수 있다. 이름을 바꿔 맞지 않으면 새 서명이 필요하다

#### Scenario: 인증서만 바뀐다

- **WHEN** 에이전트가 약 10초마다 키링이 있는 노드의 인증서를 맞춘다
- **THEN** 인증서와 키가 맞으면 `0700` 디렉터리에 `0600` 임시 파일을 쓰고 소유자를 맞춘 뒤 이름을 바꾼다. 유닛을 재시작하지 않는다
- **AND** 키를 읽을 수 없거나 짝이 맞지 않거나 소유자를 바꾸지 못하면 기존 파일을 유지한다

### Requirement: 노드의 실제 적용 포트에서 게이트웨이 응답을 확인한다

에이전트는 등록된 노드의 로컬 HTTPS 응답을 주기적으로 확인해 연속 두 번 실패하면 `rgw_down`에 넣고 한 번 응답하면 목록에서 빼야 한다(SHALL).

#### Scenario: 포트를 바꾸는 중이다

- **WHEN** `spec.s3.port`는 8443인데 이 노드의 `s3-gateway.json`에 443이 있다
- **THEN** 443으로 확인한다. 저장 파일이 없거나 읽지 못하면 설정 포트를 쓴다. 새 포트는 유닛을 켜기 전에 기록한다

#### Scenario: 응답이 끊겼다가 돌아온다

- **WHEN** 1초 간격으로 `https://127.0.0.1:{port}/`에 제한 시간 1초로 요청한다
- **THEN** 5xx가 아니고 `x-amz-request-id`가 있어야 응답으로 본다. 리다이렉트를 따르지 않으며 이 확인에서는 인증서를 검증하지 않는다
- **AND** 처음은 미응답 상태다. 첫 실패만으로 기록을 바꾸지 않는다. 상태 쓰기 오류가 나면 10초 뒤 다시 시도한다. 더는 등록 노드가 아니면 로컬 응답 표시를 끈다

### Requirement: S3 가상 주소는 응답하는 게이트웨이 사이에서 이동한다

VIP 에이전트는 응답하고 주소를 비우는 중이 아닌 게이트웨이에서 맡을 수 있는 S3 주소만 요청하고 배정받은 주소를 `/32`로 붙여야 한다(SHALL).

#### Scenario: 관리 VIP가 없는 노드다

- **WHEN** 관리 API 역할 외의 준비 조건을 만족하고 게이트웨이가 응답한다
- **THEN** 관리 VIP 설정 없이도 S3 주소를 맡는다. 고정 VIP와 S3 IP를 뺀 인터페이스 주소 중 같은 망에서 접두사가 가장 긴 것을 고른다
- **AND** `10.0.0.50/24`도 `10.0.0.50/32`로 붙이고 새 주인 기록에 `orbivisor.io/s3-address`를 단다

#### Scenario: 응답을 잃거나 유지보수에 들어간다

- **WHEN** 해당 노드가 S3 주소를 내놓는다
- **THEN** 주소를 먼저 떼고 다음 갱신에서 뺀다. 떼지 못한 주소는 보유 목록에 남긴다. 다른 후보가 있으면 리스가 끝나기 전에도 넘길 수 있다

#### Scenario: 한 대에 주소 두 개가 몰렸다

- **WHEN** 리더의 안정화 기간이 끝나고 다른 인계나 미확정 쓰기가 없으며 두 번째 노드가 20초 이상 S3 주소를 맡을 수 있었다
- **THEN** 현재 맡을 수 있는 주소 중 하나를 옮겨 두 노드의 부담을 나눈다. S3 주소 수 차이가 1이면 재분배하지 않는다

### Requirement: 접속 설정은 요청에 담은 항목만 바꾼다

API는 `PATCH /ceph/s3`에서 지정한 값만 기존 설정과 합치고 등록 노드의 주소 조건과 온라인 상태를 다시 확인한 뒤 `ceph-s3-set` Task를 만들어야 한다(SHALL).

#### Scenario: 인증서를 유지하거나 해제한다

- **WHEN** `{"port":8443}`을 보낸다
- **THEN** 202이고 호스트·주소·인증서는 유지한다. 감사 설명은 `ceph s3 set port 8443`이다. `certificate:null`을 주면 클러스터 CA로 돌아간다

#### Scenario: 전체 주소를 교체한다

- **WHEN** `addresses` 항목을 보낸다
- **THEN** 새 목록으로 교체한다. `[]`이면 노드 주소를 쓴다. 전달할 변경 항목이 없는 `{}`는 400 `invalid_request`다

#### Scenario: 변경 도중 앞 상태가 달라졌다

- **WHEN** 요청에서 읽은 S3 설정이 Task 자리를 잡기 전에 바뀌었다
- **THEN** 409 `conflict`다. 설정이 처음부터 없으면 404 `not_found`, 등록 노드가 오프라인이면 409 `node_offline`이다

### Requirement: 게이트웨이 설정 변경은 첫 노드의 성공 여부에 따라 복구한다

설정 변경 Task는 새 값을 저장하고 노드마다 적용하되 첫 노드에서 실패하고 이전 값과 다르면 이전 설정을 다시 저장해 그 노드에 적용을 시도해야 한다(SHALL).

#### Scenario: 가동 중인 유닛의 설정이 다르다

- **WHEN** 키링이 있고 활성인 유닛의 DNS 이름이나 포트 등 일곱 설정 중 하나가 다르다
- **THEN** `moving-s3-addresses`에서 VIP 에이전트가 비우기 상태로 한 바퀴 돌아 주소 수가 0이 될 때까지 기다린 뒤 유닛을 멈추고 설정을 쓴다. 한도 안에 비우지 못하면 멈추지 않는다
- **AND** 아직 VIP 보고가 없으면 기다리지 않는다. 활성 설정이 같거나 유닛이 꺼져 있으면 별도로 중지하지 않는다

#### Scenario: 첫 번째와 두 번째의 실패

- **WHEN** 새 포트가 사용 중이라 적용이 실패한다
- **THEN** 첫 노드였으면 옛 값 복구를 시도하고 복구 중 게이트웨이 오류는 경고한다. 앞 노드가 성공했다면 새 설정을 유지하고 실패로 끝낸다. 같은 변경을 다시 보내 남은 노드를 맞출 수 있다

#### Scenario: 모든 노드가 성공했다

- **WHEN** 이전 변경에서 빠진 IP의 주인 기록이 남아 있다
- **THEN** S3 표시가 있고 현재 주소에 없는 주인 기록만 지운다. 관리 VIP의 기록은 유지한다

### Requirement: 마지막 게이트웨이를 빼거나 S3를 끄려면 버킷이 없어야 한다

API는 `DELETE /ceph/s3`와 마지막 등록 노드의 `DELETE /ceph/rgw/{node}` 요청에서 Raft와 Ceph 양쪽에 버킷이 없는지 확인해야 한다(SHALL).

#### Scenario: 미완료된 버킷이 남았다

- **WHEN** Ceph에 생기지 않은 버킷이 Raft에만 있거나 Ceph에서 버킷을 찾았다
- **THEN** 409 `ceph_s3_buckets`다. 마지막 게이트웨이 제거에 `force=true`를 주어도 버킷 검사는 생략하지 않는다

#### Scenario: Ceph에서 목록을 읽지 못한다

- **WHEN** Raft의 버킷은 없지만 mon을 통해 `S3Empty` 결과를 얻지 못한다
- **THEN** 503 `ceph_unreachable`이다. 원격 mon의 S3 관리 호출 한도는 60초다

#### Scenario: 요청을 받은 뒤 버킷이 생겼다

- **WHEN** 끄기 Task가 시작되거나 키링을 갖춘 마지막 게이트웨이 제거 Task가 실행된다
- **THEN** Ceph에 버킷을 다시 물어 하나라도 있으면 제거 전에 실패한다

### Requirement: 게이트웨이를 줄일 때 남은 대수와 주소를 확인한다

API는 S3를 켠 상태에서 한 대 이하만 남거나 남은 게이트웨이로 주소 조건을 채우지 못하면 `force=true`일 때만 제거를 허용해야 한다(SHALL).

#### Scenario: 두 대를 한 대로 줄인다

- **WHEN** 관리자가 `DELETE /ceph/rgw/node1`로 제거한다
- **THEN** 409 `ceph_limit`이다. 다른 조건을 통과하고 `force=true`면 대상 노드에 `ceph-rgw-remove`를 만들어 202로 답하고 감사 설명에 `(force)`를 남긴다
- **AND** 대상 노드가 없거나 온라인인 대상에 게이트웨이가 없으면 404 `not_found`다. 대상이 오프라인이면 409 `node_offline`이다

#### Scenario: 한 노드의 제거가 끝난다

- **WHEN** 노드가 S3 주소를 내놓았다
- **THEN** 유닛을 끄고 게이트웨이 디렉터리, Ceph 사용자와 설정 일곱 개를 지운다. 기록한 포트를 닫고 `rgw`·`rgw_down`에서 빼고 노드의 S3 인증서와 적용 기록을 지운다
- **AND** 유닛 정의도 유효한 키링도 없으면 드라이버는 디렉터리만 정리한다. 마지막 게이트웨이를 제거해도 `spec.s3`와 풀은 유지한다

### Requirement: S3를 끌 때 게이트웨이를 모두 뺀 뒤 풀을 지운다

끄기 Task는 게이트웨이 제거 뒤에 버킷이 없는지 다시 검사해 풀과 S3 주소의 주인 기록을 지우고 CephFS가 없으면 RBD 키의 권한을 복원해야 한다(SHALL).

#### Scenario: S3 끄기를 접수한다

- **WHEN** 모든 등록 노드가 온라인이고 버킷이 없으며 다른 조건을 통과한다
- **THEN** 202와 `ceph-s3-disable` Task를 돌려준다. 감사 설명에 호스트를 남긴다. 설정이 없으면 404 `not_found`, 등록 노드가 오프라인이면 409 `node_offline`이다

#### Scenario: 게이트웨이를 모두 뺐다

- **WHEN** `deleting-pools` 단계에서 관리하는 풀이고 버킷이 없음을 확인한다
- **THEN** 만든 순서의 역순으로 지워 `.rgw.root`를 마지막에 지운다. `mon_allow_pool_delete`를 직접 켰으면 삭제 명령이 실패해도 설정을 제거한다. 이미 켜져 있으면 유지한다

#### Scenario: RBD 권한을 복원한다

- **WHEN** 풀과 S3 주소 주인 기록을 지웠다
- **THEN** `status.fs`가 없으면 `spec.s3`를 지우기 전후에 `restoring-keys`를 수행한 뒤 `wide`를 비운다. 첫 복원에서 중단되면 S3 설정이 남아 다시 끌 수 있다
- **AND** `status.fs`가 있으면 좁힌 권한과 VM 기록을 유지한다

### Requirement: 차례 재시작은 각 게이트웨이가 다시 응답할 때까지 기다린다

차례 재시작 Task는 MDS 다음에 게이트웨이 노드를 한 대씩 재시작하고 각 노드의 적용 포트에서 다시 응답하는지 확인해야 한다(SHALL).

#### Scenario: 게이트웨이도 업그레이드한다

- **WHEN** `ceph-rolling-restart`에서 패키지 업그레이드를 요청한다
- **THEN** 게이트웨이 노드의 첫 업그레이드에 `radosgw`를 포함한다. 노드가 다른 데몬 단계에서 이미 업그레이드됐다면 반복하지 않는다

#### Scenario: 게이트웨이가 재시작 뒤 침묵한다

- **WHEN** 주소를 내놓은 뒤 `restarting-gateway`에서 유닛을 다시 켠다
- **THEN** 제한 시간 안에 응답하지 않으면 실패한다. 등록만 되고 키링이 없는 노드는 게이트웨이 재시작을 건너뛴다

### Requirement: CLI는 지정한 항목으로 변경을 요청하고 상태를 안내한다

CLI는 `ceph s3`와 `ceph rgw`로 요청한 변경을 API에 보내고 `--no-wait`가 없으면 Task가 끝날 때까지 기다려야 한다(SHALL).

#### Scenario: 호스트와 노드를 지정한다

- **WHEN** `ceph s3 enable --host s3.example.com --node n1 --node n2 --ec 2+1`을 실행한다
- **THEN** `nodes`에 두 이름, `policy.ec`에 `k=2`, `m=1`을 넣는다. `--address`도 반복할 수 있다. `--size`, `--device-class`, `--failure-domain`은 준 경우에만 보낸다
- **AND** `--certificate`는 올린 인증서 이름, `acme:` 접두사가 있으면 ACME 이름을 id로 바꾼다. 이레이저 코딩을 선택하지 않고 응답의 복제 수가 2이면 경고한다

#### Scenario: 접속 설정을 초기화한다

- **WHEN** `ceph s3 set --cluster-ca --no-addresses`를 실행한다
- **THEN** `{"certificate":null,"addresses":[]}`만 보낸다. 바꿀 칸이 없거나 인증서·주소를 초기화하면서 같은 항목의 값도 함께 주면 명령을 거절한다

#### Scenario: 게이트웨이를 더하거나 뺀다

- **WHEN** `ceph rgw add`, `ceph rgw remove`에는 노드를 주고 전체를 끌 때는 `ceph s3 disable`을 쓴다
- **THEN** 제거는 노드 이름 인자, 끄기는 `s3`를 다시 입력한다. 비대화식에서는 `--yes`가 필요하다. 제거의 `--force`는 서버로 별도 전송한다
- **AND** 변경 대기 한도는 2시간이다. `--no-wait`면 Task id를 출력하고 기다리지 않는다

#### Scenario: 상태를 조회한다

- **WHEN** `ceph s3 status`를 실행한다
- **THEN** 기본 출력은 URL·인증서·게이트웨이·주소별 노드다. 게이트웨이가 없거나 한 대, `silent`·`offline`, 담당 없는 주소, 와일드카드 누락을 경고한다. 와일드카드가 없으면 경로 방식 주소를 안내한다
- **AND** 켜기·수정 대기 성공 뒤에도 URL과 경고를 낸다. `wide_vms`가 있으면 VM 이름 또는 id를 알린다. 상태 조회의 JSON 출력은 조회 응답만 싣는다

### Requirement: Ceph 화면은 준비 상태와 권한에 따라 S3 작업을 연다

웹은 Ceph 보고서가 있고 관리 Ceph가 준비됐으며 모든 노드가 `ceph-s3`를 지원하면 상태를 표시하고 관리자에게만 변경 동작을 제공해야 한다(SHALL).

#### Scenario: 사용할 수 없는 주소가 있다

- **WHEN** S3 상태 응답에 `silent` 노드와 `node`가 없는 주소가 있다
- **THEN** 응답 없음과 해당 주소를 표시한다. 게이트웨이가 한 대면 경고하고 `/buckets`로 가는 링크를 제공한다. 5초마다 상태를 다시 읽고 404이면 꺼진 것으로 표시한다

#### Scenario: 설정을 입력한다

- **WHEN** 점이 없는 호스트, 대문자, 접두사가 없는 IPv4 주소 또는 포트 `70000`을 입력한다
- **THEN** 폼에서 오류를 표시한다. 주소는 쉼표·공백으로 구분한다. 켜기에서 노드를 고르지 않으면 `nodes`를 생략하고 수정에서 클러스터 CA를 고르면 `certificate:null`을 보낸다

#### Scenario: 게이트웨이 수를 바꾼다

- **WHEN** 관리자가 추가·제거를 연다
- **THEN** 온라인이고 위트니스·유지보수 노드가 아닌 후보를 보인다. 기존 게이트웨이 중 `silent`는 다시 추가할 수 있다. 후보가 없으면 추가를 막는다
- **AND** 제거는 한 대면 막고 두 대면 경고 뒤 `force=true`, 세 대 이상이면 `force=false`로 요청한다. S3 끄기는 현재 호스트를 입력받는다. 접수된 변경은 Task를 추적하고 Ceph 질의를 무효화한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| S3 변경은 클러스터 관리자와 모든 노드의 기능 지원이 필요하다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/ceph_s3.rs::enable_s3` `crates/orbivisor-api/src/ceph_s3.rs::set_s3` `crates/orbivisor-api/src/ceph_s3.rs::disable_s3` `crates/orbivisor-api/src/ceph_s3.rs::add_rgw` `crates/orbivisor-api/src/ceph_s3.rs::remove_rgw` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-types/src/task.rs::needs_ceph_s3` `crates/orbivisor-types/src/ceph.rs::CephSpec` `crates/orbivisor-types/src/ceph.rs::CephStatus` | `crates/orbivisor-api/tests/ceph.rs::s3_is_enabled_on_two_nodes_that_can_hold_its_addresses` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade` | 시험 |
| S3 변경은 다른 Ceph 데몬 변경과 같은 자리를 쓴다 | `crates/orbivisor-api/src/ceph.rs::require_ceph` `crates/orbivisor-api/src/ceph.rs::require_ready` `crates/orbivisor-api/src/ceph.rs::check_busy` `crates/orbivisor-api/src/ceph.rs::pending_running` `crates/orbivisor-api/src/ceph.rs::create_exclusive` `crates/orbivisor-api/src/ceph.rs::create_ceph_pool` `crates/orbivisor-api/src/ceph_fs.rs::check_keys_free` `crates/orbivisor-api/src/ceph_keys.rs::key_task_running` `crates/orbivisor-types/src/task.rs::changes_rbd_caps` `crates/orbivisor-api/src/ceph_s3.rs::enable_s3` `crates/orbivisor-api/src/ceph_s3.rs::disable_s3` | `crates/orbivisor-api/tests/ceph.rs::s3_is_enabled_on_two_nodes_that_can_hold_its_addresses` `crates/orbivisor-api/tests/ceph.rs::s3_with_buckets_keeps_its_last_gateway` | 시험 |
| 조회는 등록된 게이트웨이와 주소별 응답 노드를 구분한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/ceph_s3.rs::get_s3` `crates/orbivisor-api/src/ceph_s3.rs::enabled` `crates/orbivisor-api/src/ceph_s3.rs::certificate_view` `crates/orbivisor-types/src/s3.rs::CephS3` `crates/orbivisor-types/src/s3.rs::cert_names` | `crates/orbivisor-api/tests/ceph.rs::s3_is_enabled_on_two_nodes_that_can_hold_its_addresses` `crates/orbivisor-api/tests/ceph.rs::s3_settings_are_shown_and_changed` | 시험 |
| S3 접속 설정은 DNS 이름과 IPv4 주소 목록을 검증한다 | `crates/orbivisor-types/src/s3.rs::CephS3` `crates/orbivisor-types/src/s3.rs::parse_address` `crates/orbivisor-types/src/s3.rs::MAX_HOST` `crates/orbivisor-types/src/s3.rs::MAX_ADDRESSES` `crates/orbivisor-types/src/host.rs::valid_host` `crates/orbivisor-api/src/ceph_s3.rs::check_settings` | `crates/orbivisor-types/src/s3.rs::s3_storage_format_is_stable` `crates/orbivisor-types/src/s3.rs::s3_settings_are_checked` `crates/orbivisor-types/src/s3.rs::the_longest_host_leaves_room_for_a_bucket_name` | 시험 |
| 관리 API와 노드에 쓰이는 이름과 주소를 분리한다 | `crates/orbivisor-api/src/ceph_s3.rs::under` `crates/orbivisor-api/src/ceph_s3.rs::api_names` `crates/orbivisor-api/src/ceph_s3.rs::check_host` `crates/orbivisor-api/src/ceph_s3.rs::check_addresses` `crates/orbivisor-api/src/ceph_s3.rs::check_api_names` `crates/orbivisor-types/src/ceph.rs::node_has_ip` `crates/orbivisor-api/src/settings.rs::patch_settings` `crates/orbivisor-api/src/acme/api.rs::check_certificate` | `crates/orbivisor-api/tests/ceph.rs::s3_is_enabled_on_two_nodes_that_can_hold_its_addresses` `crates/orbivisor-api/tests/ceph.rs::an_api_name_under_the_s3_host_is_refused` `crates/orbivisor-api/tests/ceph.rs::s3_settings_are_shown_and_changed` `crates/orbivisor-api/src/ceph_s3.rs::names_under_the_host_are_covered_by_its_certificate` | 시험 |
| 외부 인증서는 S3 호스트를 증명해야 한다 | `crates/orbivisor-api/src/ceph_s3.rs::check_certificate` `crates/orbivisor-api/src/ceph_s3.rs::check_cert_names` `crates/orbivisor-api/src/ceph_s3.rs::proves` `crates/orbivisor-api/src/ceph_s3.rs::check_replaced` `crates/orbivisor-api/src/load_balancers/tls.rs::check_change` `crates/orbivisor-api/src/load_balancers/tls.rs::refuse_used` `crates/orbivisor-api/src/tls_certificates.rs::patch_tls_certificate` | `crates/orbivisor-api/tests/ceph.rs::s3_settings_are_shown_and_changed` `crates/orbivisor-api/tests/ceph.rs::s3_is_enabled_on_two_nodes_that_can_hold_its_addresses` | 시험 |
| 자동 배치는 기존 게이트웨이를 포함해 두 대를 목표로 한다 | `crates/orbivisor-api/src/ceph_s3.rs::gateway_nodes` `crates/orbivisor-api/src/ceph_s3.rs::holds` `crates/orbivisor-api/src/ceph_s3.rs::check_places` `crates/orbivisor-api/src/ceph_fs.rs::roomiest` `crates/orbivisor-api/src/ceph.rs::daemon_node` `crates/orbivisor-api/src/backups.rs::check_online` `crates/orbivisor-driver/src/vip.rs::on_link` | `crates/orbivisor-api/tests/ceph.rs::s3_is_enabled_on_two_nodes_that_can_hold_its_addresses` `crates/orbivisor-driver/src/vip.rs::an_address_belongs_to_the_interface_whose_subnet_has_it` | 시험 |
| 저장 정책에 맞는 장애 영역 수로 복제 수를 정한다 | `crates/orbivisor-api/src/ceph_s3.rs::enable_s3` `crates/orbivisor-api/src/ceph.rs::status_view` `crates/orbivisor-api/src/ceph.rs::replica_size` `crates/orbivisor-api/src/ceph_pools.rs::places` `crates/orbivisor-types/src/ceph.rs::CephPoolPolicy` | `crates/orbivisor-api/tests/ceph.rs::s3_is_enabled_on_two_nodes_that_can_hold_its_addresses` `crates/orbivisor-types/src/ceph.rs::pool_policy_is_checked` | 시험 |
| 같은 접속 설정으로 미완료된 켜기를 이어간다 | `crates/orbivisor-api/src/ceph_s3.rs::enable_s3` `crates/orbivisor-api/src/ceph.rs::pool_node` `crates/orbivisor-api/src/tasks/ceph/s3.rs::enable_s3` `crates/orbivisor-api/src/tasks/ceph/s3.rs::write_s3` | `crates/orbivisor-api/tests/ceph.rs::s3_is_enabled_on_two_nodes_that_can_hold_its_addresses` `crates/orbivisor-api/tests/ceph_tasks.rs::enable_again_goes_on_where_it_stopped` `crates/orbivisor-api/tests/ceph_tasks.rs::enabling_again_makes_the_gateway_that_failed` | 시험 |
| 다른 용도의 풀이나 다른 realm·zone을 발견하면 멈춘다 | `crates/orbivisor-driver/src/ceph/rgw.rs::check_s3` `crates/orbivisor-driver/src/ceph/rgw.rs::s3_buckets` `crates/orbivisor-driver/src/ceph/rgw.rs::delete_s3` `crates/orbivisor-api/src/tasks/ceph/s3.rs::enable_s3` | `crates/orbivisor-driver/src/ceph/rgw.rs::a_foreign_gateway_is_recognized` `crates/orbivisor-driver/src/ceph/rgw.rs::deleting_stops_at_buckets_and_foreign_zones` `crates/orbivisor-api/tests/ceph_tasks.rs::a_foreign_gateway_is_left_alone` | 시험 |
| 객체 풀을 만들기 전에 RBD 클라이언트의 권한을 좁힌다 | `crates/orbivisor-api/src/tasks/ceph/s3.rs::enable_s3` `crates/orbivisor-api/src/tasks/ceph/fs.rs::narrow_rbd_keys` `crates/orbivisor-api/src/tasks/ceph/fs.rs::count_wide` `crates/orbivisor-api/src/tasks/ceph/fs.rs::wide_qemus` `crates/orbivisor-api/src/ceph_fs.rs::rbd_entities` `crates/orbivisor-driver/src/ceph/fs.rs::rbd_caps` `crates/orbivisor-api/src/tasks/ceph.rs::create_pool` `crates/orbivisor-api/src/ceph_agent.rs::sync_fs` | `crates/orbivisor-api/tests/ceph_tasks.rs::enabling_s3_narrows_the_rbd_key_first` `crates/orbivisor-api/tests/ceph_tasks.rs::a_new_rbd_pool_gets_caps_when_only_s3_is_on` `crates/orbivisor-driver/src/ceph/fs.rs::rbd_caps_without_a_file_system_leave_s3_out` | 시험 |
| 일곱 풀이 활성화되면 S3 전용 zone을 구성한다 | `crates/orbivisor-api/src/tasks/ceph/s3.rs::enable_s3` `crates/orbivisor-driver/src/ceph/rgw.rs::POOLS` `crates/orbivisor-driver/src/ceph/rgw.rs::create_s3_pools` `crates/orbivisor-driver/src/ceph/rgw.rs::create_s3_zone` `crates/orbivisor-driver/src/ceph/host.rs::set_pool_size` `crates/orbivisor-driver/src/ceph/host.rs::fit_mgr_pool` `crates/orbivisor-driver/src/ceph/host.rs::wait_pool_active` `crates/orbivisor-driver/src/ceph/policy.rs::apply_replicated_rule` | `crates/orbivisor-driver/src/ceph/rgw.rs::dotted_pools_are_confirmed_after_creating` `crates/orbivisor-driver/src/ceph/rgw.rs::only_the_object_pool_is_erasure_coded` `crates/orbivisor-driver/src/ceph/rgw.rs::making_the_zone_again_only_commits` `crates/orbivisor-api/tests/ceph_tasks.rs::enabling_s3_narrows_the_rbd_key_first` | 시험 |
| 대표 mon은 게이트웨이 작업을 한 노드씩 처리한다 | `crates/orbivisor-api/src/tasks/ceph/s3.rs::enable_s3` `crates/orbivisor-api/src/tasks/ceph/s3.rs::on_gateway` `crates/orbivisor-api/src/tasks/ceph/s3.rs::set_s3` `crates/orbivisor-api/src/tasks/ceph/s3.rs::disable_s3` `crates/orbivisor-api/src/tasks/ceph.rs::run_on` `crates/orbivisor-api/src/tasks/ceph.rs::finished` `crates/orbivisor-api/src/tasks.rs::queue` `crates/orbivisor-api/src/tasks.rs::start` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-api/src/tasks.rs::cleanup` `crates/orbivisor-api/src/tasks/failure.rs::resolve` `crates/orbivisor-api/src/disk_move.rs::cancel_task` | — | 코드 |
| 게이트웨이는 새 노드나 응답 없는 노드에 추가한다 | `crates/orbivisor-api/src/ceph_s3.rs::add_rgw` `crates/orbivisor-api/src/ceph_s3.rs::enabled` `crates/orbivisor-api/src/ceph_s3.rs::holds` `crates/orbivisor-api/src/ceph.rs::daemon_node` `crates/orbivisor-api/src/tasks/ceph/s3.rs::add_rgw` `crates/orbivisor-api/src/tasks/ceph.rs::check` `crates/orbivisor-api/src/tasks/ceph.rs::install` `crates/orbivisor-api/src/tasks/ceph.rs::finished` `crates/orbivisor-api/src/tasks/ceph.rs::drop_admin_keyring` `crates/orbivisor-driver/src/ceph/host.rs::check_foreign` `crates/orbivisor-driver/src/ceph/install.rs::rpm_name` | `crates/orbivisor-api/tests/ceph.rs::s3_with_buckets_keeps_its_last_gateway` `crates/orbivisor-api/tests/ceph_tasks.rs::the_admin_keyring_is_dropped_after_a_gateway_task` `crates/orbivisor-api/tests/ceph_tasks.rs::a_node_outside_the_s3_subnet_gets_no_gateway` | 시험 |
| 노드가 직접 연 S3 포트를 추적한다 | `crates/orbivisor-api/src/tasks/ceph/s3.rs::open_s3_port` `crates/orbivisor-api/src/tasks/ceph/s3.rs::close_ports` `crates/orbivisor-api/src/tasks/ceph/s3.rs::add_rgw` `crates/orbivisor-api/src/tasks/ceph/s3.rs::remove_rgw` `crates/orbivisor-driver/src/ceph/install.rs::open_zone` `crates/orbivisor-driver/src/ceph/install.rs::close_port` `crates/orbivisor-driver/src/ceph/rgw.rs::port_taken` `crates/orbivisor-api/src/s3_agent.rs::Applied` `crates/orbivisor-api/src/s3_agent.rs::opened` `crates/orbivisor-api/src/s3_agent.rs::closed` | `crates/orbivisor-api/tests/ceph_tasks.rs::a_taken_port_leaves_the_gateway_running` `crates/orbivisor-api/tests/ceph_tasks.rs::a_node_outside_the_s3_subnet_gets_no_gateway` `crates/orbivisor-driver/src/ceph/rgw.rs::a_port_with_a_listener_is_taken` | 시험 |
| 게이트웨이 유닛은 S3 전용 설정으로 시작한다 | `crates/orbivisor-driver/src/ceph/rgw.rs::check_name` `crates/orbivisor-driver/src/ceph/rgw.rs::frontends` `crates/orbivisor-driver/src/ceph/rgw.rs::rgw_settings` `crates/orbivisor-driver/src/ceph/rgw.rs::has_rgw` `crates/orbivisor-driver/src/ceph/rgw.rs::create_rgw` `crates/orbivisor-types/src/s3.rs::rgw_name` `crates/orbivisor-api/src/tasks/ceph/s3.rs::add_rgw` `crates/orbivisor-api/src/s3_agent.rs::apply_port` `crates/orbivisor-api/src/s3_agent.rs::wait_answers` `crates/orbivisor-driver/src/ceph/host.rs::CephOptions` | `crates/orbivisor-driver/src/ceph/rgw.rs::the_gateway_key_reaches_only_rgw_pools` `crates/orbivisor-api/tests/ceph_tasks.rs::the_admin_keyring_is_dropped_after_a_gateway_task` | 시험 |
| 노드별 인증서를 갱신할 때 기존 파일을 보호한다 | `crates/orbivisor-api/src/s3_agent.rs::ca_certificate` `crates/orbivisor-api/src/s3_agent.rs::names_match` `crates/orbivisor-api/src/s3_agent.rs::keeper_owes` `crates/orbivisor-api/src/s3_agent.rs::obtain_cert` `crates/orbivisor-api/src/s3_agent.rs::write_locked` `crates/orbivisor-api/src/s3_agent.rs::renew` `crates/orbivisor-api/src/s3_agent.rs::run` `crates/orbivisor-api/src/cert_keeper.rs::s3_names` `crates/orbivisor-types/src/s3.rs::cert_names` `crates/orbivisor-driver/src/ceph/rgw.rs::write_rgw_cert` | `crates/orbivisor-api/tests/ceph_tasks.rs::a_locked_ca_needs_a_signed_certificate` `crates/orbivisor-api/tests/ceph_tasks.rs::the_gateway_gets_a_renewed_certificate_without_a_restart` `crates/orbivisor-driver/src/ceph/rgw.rs::the_certificate_file_is_private_and_written_once` `crates/orbivisor-types/src/s3.rs::s3_certificate_names_have_no_node_address` | 시험 |
| 노드의 실제 적용 포트에서 게이트웨이 응답을 확인한다 | `crates/orbivisor-api/src/s3_agent.rs::LocalProbe` `crates/orbivisor-api/src/s3_agent.rs::answers` `crates/orbivisor-api/src/s3_agent.rs::run` `crates/orbivisor-api/src/s3_agent.rs::record` `crates/orbivisor-api/src/s3_agent.rs::serving` `crates/orbivisor-api/src/s3_agent.rs::port` `crates/orbivisor-api/src/s3_agent.rs::Applied` `crates/orbivisor-api/src/s3_agent.rs::apply_port` `crates/orbivisor-api/src/tasks/ceph/s3.rs::add_rgw` | `crates/orbivisor-api/tests/vip.rs::an_s3_address_follows_the_answering_gateway` `crates/orbivisor-api/tests/vip.rs::a_gateway_still_on_the_old_port_keeps_its_address` `crates/orbivisor-api/tests/ceph_tasks.rs::the_gateway_gets_a_renewed_certificate_without_a_restart` | 시험 |
| S3 가상 주소는 응답하는 게이트웨이 사이에서 이동한다 | `crates/orbivisor-api/src/s3_agent.rs::addresses` `crates/orbivisor-api/src/s3_agent.rs::S3Health` `crates/orbivisor-api/src/vip.rs::ready` `crates/orbivisor-api/src/vip.rs::agent` `crates/orbivisor-api/src/vip.rs::find` `crates/orbivisor-api/src/vip.rs::report` `crates/orbivisor-api/src/vip.rs::tick` `crates/orbivisor-api/src/vip.rs::track` `crates/orbivisor-api/src/vip.rs::spread` `crates/orbivisor-api/src/vip.rs::spread_s3` `crates/orbivisor-driver/src/vip.rs::on_link` | `crates/orbivisor-api/tests/vip.rs::an_s3_address_follows_the_answering_gateway` `crates/orbivisor-api/tests/vip.rs::maintenance_moves_the_s3_address_first` `crates/orbivisor-api/src/vip.rs::a_gateway_that_blinked_starts_over` `crates/orbivisor-api/src/vip.rs::spreads_s3_addresses_over_steady_gateways` | 시험 |
| 접속 설정은 요청에 담은 항목만 바꾼다 | `crates/orbivisor-api/src/ceph_s3.rs::CephS3Patch` `crates/orbivisor-api/src/ceph_s3.rs::set_s3` `crates/orbivisor-api/src/ceph_s3.rs::check_settings` `crates/orbivisor-api/src/ceph_s3.rs::check_places` `crates/orbivisor-api/src/ceph.rs::create_exclusive` `crates/orbivisor-api/src/ceph.rs::pool_node` | `crates/orbivisor-api/tests/ceph.rs::s3_settings_are_shown_and_changed` `crates/orbivisor-api/tests/ceph.rs::s3_with_buckets_keeps_its_last_gateway` | 시험 |
| 게이트웨이 설정 변경은 첫 노드의 성공 여부에 따라 복구한다 | `crates/orbivisor-api/src/tasks/ceph/s3.rs::set_s3` `crates/orbivisor-api/src/tasks/ceph/s3.rs::add_rgw` `crates/orbivisor-api/src/tasks/ceph/s3.rs::drain` `crates/orbivisor-api/src/tasks/ceph/s3.rs::drop_holders` `crates/orbivisor-api/src/s3_agent.rs::drain` `crates/orbivisor-driver/src/ceph/rgw.rs::rgw_changed` `crates/orbivisor-driver/src/ceph/rgw.rs::stop_rgw` | `crates/orbivisor-api/tests/ceph_tasks.rs::a_taken_port_leaves_the_gateway_running` `crates/orbivisor-api/tests/ceph_tasks.rs::a_new_port_waits_until_the_addresses_have_left` `crates/orbivisor-api/tests/ceph_tasks.rs::a_left_over_s3_address_is_released_later` `crates/orbivisor-driver/src/ceph/rgw.rs::only_a_running_gateway_with_old_settings_is_stopped` | 시험 |
| 마지막 게이트웨이를 빼거나 S3를 끄려면 버킷이 없어야 한다 | `crates/orbivisor-api/src/ceph_s3.rs::refuse_buckets` `crates/orbivisor-api/src/ceph_s3.rs::remove_rgw` `crates/orbivisor-api/src/ceph_s3.rs::disable_s3` `crates/orbivisor-api/src/ceph.rs::run_admin` `crates/orbivisor-driver/src/ceph/rgw.rs::s3_buckets` `crates/orbivisor-api/src/tasks/ceph/s3.rs::refuse_buckets` `crates/orbivisor-api/src/tasks/ceph/s3.rs::remove_rgw` `crates/orbivisor-api/src/tasks/ceph/s3.rs::disable_s3` | `crates/orbivisor-api/tests/ceph.rs::s3_with_buckets_keeps_its_last_gateway` `crates/orbivisor-api/tests/buckets.rs::creating_again_goes_on` `crates/orbivisor-api/tests/ceph_tasks.rs::disable_refuses_while_buckets_exist` `crates/orbivisor-driver/src/ceph/rgw.rs::the_empty_check_counts_buckets_and_changes_nothing` | 시험 |
| 게이트웨이를 줄일 때 남은 대수와 주소를 확인한다 | `crates/orbivisor-api/src/ceph_s3.rs::remove_rgw` `crates/orbivisor-api/src/ceph_s3.rs::check_places` `crates/orbivisor-api/src/backups.rs::check_online` `crates/orbivisor-api/src/tasks/ceph/s3.rs::remove_rgw` `crates/orbivisor-api/src/s3_agent.rs::remove` `crates/orbivisor-api/src/s3_agent.rs::forget` `crates/orbivisor-driver/src/ceph/rgw.rs::remove_rgw` | `crates/orbivisor-api/tests/ceph.rs::s3_with_buckets_keeps_its_last_gateway` `crates/orbivisor-api/tests/ceph_tasks.rs::the_admin_keyring_is_dropped_after_a_gateway_task` `crates/orbivisor-driver/src/ceph/rgw.rs::the_gateway_key_reaches_only_rgw_pools` `crates/orbivisor-driver/src/ceph/rgw.rs::a_gateway_that_was_never_made_is_removed_without_ceph` | 시험 |
| S3를 끌 때 게이트웨이를 모두 뺀 뒤 풀을 지운다 | `crates/orbivisor-api/src/ceph_s3.rs::disable_s3` `crates/orbivisor-api/src/tasks/ceph/s3.rs::disable_s3` `crates/orbivisor-api/src/tasks/ceph/s3.rs::drop_holders` `crates/orbivisor-api/src/tasks/ceph/s3.rs::restore_rbd_keys` `crates/orbivisor-api/src/tasks/ceph/s3.rs::write_s3` `crates/orbivisor-driver/src/ceph/rgw.rs::delete_s3` `crates/orbivisor-driver/src/ceph/fs.rs::widen_rbd_clients` | `crates/orbivisor-api/tests/ceph.rs::s3_with_buckets_keeps_its_last_gateway` `crates/orbivisor-api/tests/ceph_tasks.rs::disable_refuses_while_buckets_exist` `crates/orbivisor-api/tests/ceph_tasks.rs::a_disable_that_stopped_near_the_end_can_be_repeated` `crates/orbivisor-driver/src/ceph/rgw.rs::deleting_stops_at_buckets_and_foreign_zones` | 시험 |
| 차례 재시작은 각 게이트웨이가 다시 응답할 때까지 기다린다 | `crates/orbivisor-api/src/tasks/ceph.rs::rolling_restart` `crates/orbivisor-api/src/tasks/ceph.rs::node_restart` `crates/orbivisor-api/src/tasks/ceph.rs::restart_on` `crates/orbivisor-api/src/tasks/ceph/s3.rs::restart_gateways` `crates/orbivisor-api/src/tasks/ceph/s3.rs::restart_rgw` `crates/orbivisor-driver/src/ceph/maintenance.rs::restart_daemon` | `crates/orbivisor-api/tests/ceph_tasks.rs::restarting_a_gateway_waits_for_its_answer` | 시험 |
| CLI는 지정한 항목으로 변경을 요청하고 상태를 안내한다 | `crates/orbivisorctl/src/ceph.rs::ceph` `crates/orbivisorctl/src/ceph.rs::daemon_remove` `crates/orbivisorctl/src/ceph.rs::confirm` `crates/orbivisorctl/src/ceph.rs::wait` `crates/orbivisorctl/src/ceph.rs::started` `crates/orbivisorctl/src/ceph.rs::warn_wide` `crates/orbivisorctl/src/ceph_s3.rs::S3Cmd` `crates/orbivisorctl/src/ceph_s3.rs::RgwCmd` `crates/orbivisorctl/src/ceph_s3.rs::s3` `crates/orbivisorctl/src/ceph_s3.rs::rgw` `crates/orbivisorctl/src/ceph_s3.rs::certificate` `crates/orbivisorctl/src/ceph_s3.rs::enable_body` `crates/orbivisorctl/src/ceph_s3.rs::set_body` `crates/orbivisorctl/src/ceph_s3.rs::show` `crates/orbivisorctl/src/ceph_s3.rs::warnings` `crates/orbivisorctl/src/client.rs::CEPH_WAIT` | `crates/orbivisorctl/src/ceph_s3.rs::s3_commands_send_only_what_was_given` `crates/orbivisorctl/src/ceph_s3.rs::status_shows_who_serves_and_what_is_missing` | 시험 |
| Ceph 화면은 준비 상태와 권한에 따라 S3 작업을 연다 | `web/src/ceph/CephStatusView.tsx::CephStatusView` `web/src/storage/san.ts::clusterHas` `web/src/buckets/s3.ts::useS3` `web/src/buckets/s3.ts::s3Errors` `web/src/buckets/s3.ts::addressList` `web/src/buckets/S3Section.tsx::S3Section` `web/src/buckets/S3Section.tsx::Status` `web/src/buckets/S3Section.tsx::S3Sheet` `web/src/buckets/S3Section.tsx::GatewaySheet` `web/src/buckets/S3Section.tsx::useChoices` | `web/src/buckets/buckets.test.tsx` | 시험 |

## 확인 메모

- **계보**
  - `docs/superpowers/specs/2026-12-30-plan195-s3-design.md` 2·6·7·8절의 풀·주소·인증서·권한과 실험 범위를 대조했다.
  - `docs/superpowers/plans/2026-12-30-plan195-s3-1-gateway.md`의 작업 1~8은 게이트웨이와 노드 수명, `docs/guide/storage.md`의 S3 버킷 절은 설정·운영 절차를 다룬다.
- **문서와 코드의 차이**
  - 설계 7절과 1부 작업 7은 조회도 관리자 전용으로 설명한다. `crates/orbivisor-api/src/authz_routes.rs::ROUTES`의 조회 권한은 `cluster.read`다. 작업 7의 `answers`·`issuer` 대신 `crates/orbivisor-api/src/ceph_s3.rs::get_s3`는 노드별 `state`와 별도 인증서의 `name`을 제공한다.
  - 설계 2.1절은 풀 생성 다음에 키를 좁히고 노드를 `--nodes n1,n2`로 받는다. `crates/orbivisor-api/src/tasks/ceph/s3.rs::enable_s3`는 먼저 권한을 좁힌다. `crates/orbivisorctl/src/ceph_s3.rs::Enable`은 `--node`를 반복한다.
  - 안내서의 설정 변경 설명은 한 노드씩 다시 켠다고 적었다. `crates/orbivisor-driver/src/ceph/rgw.rs::rgw_changed`가 가동 중인 유닛의 일곱 값을 비교하므로 인증서 파일만 바뀌면 중지하지 않는다. 안내서의 방화벽 설명에서 S3 주소가 없는 경우에는 `crates/orbivisor-api/src/tasks/ceph/s3.rs::open_s3_port`가 Ceph public 망을 쓴다.
  - 1부 작업 1은 `s3_trouble`을 제안했다. 실제 `crates/orbivisor-types/src/ceph.rs::CephStatus`는 `rgw`와 `rgw_down`에 노드 id를 기록한다.
- **시험이 없는 시나리오** (근거가 `시험`인 규칙에서 아래 세부 조건은 코드로 확인)
  - 권한과 판 호환은 읽기 권한만 가진 사용자의 조회, 설정이 없는 저장 형식의 빈 칸 생략, Ceph 부재·준비 중·자리 유예·생성 실패, `client_next`와 리비전 충돌이다. `crates/orbivisord/tests/upgrade.rs::rolling_upgrade`는 `ORBIVISOR_UPGRADE_FROM`이 없으면 건너뛰며 이전 판에 `ceph-s3`가 없을 때만 해당 혼합 판을 검사한다.
  - 입력과 조회는 오프라인 우선순위, 빈 게이트웨이 목록, 올린 인증서의 만료 표시, 호스트 길이 경계·브로드캐스트 주소, 기존 참조의 재발급, 인증서 삭제, 노드 중복·메모리 동률·유지보수 지정, 한 대만 선택, 보고서 만료와 S3 요청에서의 장치·장애 영역별 자리 계산이다.
  - 켜기는 다른 설정의 재요청, mon 선택 기준, 권한 변경 중 이동 대기, 기존 키와 게이트웨이가 있을 때 VM 기록 유지, 대표 mon의 재조정, PG 대기와 일부만 생성된 zone 구성이다. 개별 노드는 설치 판·키 종류 확인, 같은 포트 검사 생략, public 망과 방화벽 예외, 기존 키링 재사용과 CA 대기 시간 상한을 코드로 확인했다.
  - 운영은 실제 HTTPS 응답 헤더·정확한 실패 횟수와 상태 쓰기 재시도, VIP 재분배의 20초 경계, 변경 항목 누락·주소 전체 비우기·동시 변경, 첫 노드 복구 실패와 뒤 노드 실패, 원격 mon 시간 제한, 세 대 이상일 때의 주소별 제거 제한, CephFS가 있는 경우의 권한 유지·두 번째 복원, 재시작 순서와 설치 전 건너뛰기다.
  - CLI는 노드 추가·제거와 확인 입력, 대기 한도, 성공 직후 재조회, JSON 분기다. 웹은 보고서·판·관리자 조건, 조회 주기, 노드 선택, 제거·비활성화 확인과 Task 추적이다.
- **다루지 않는 것**
  - 버킷·접근 키와 사용자별 연결 정보 — `s3-buckets`. 백업용 외부 S3 저장소와는 별개다.
  - Ceph 구성·보고서 — `ceph-setup`, 풀 정책 — `ceph-pools`, RBD 키 세대 교체 — `ceph-keys`, 파일 시스템과 기존 연결 — `ceph-fs`, 노드 유지보수와 전체 차례 재시작 — `ceph-lifecycle`, 노드 탈퇴 — `cluster-membership`.
  - 관리 VIP 리스·펜싱 — `api-availability`, CA 서명 — `cluster-ca`, ACME 발급 — `acme-certificates`, 올린 인증서 관리 — `lb-tls`, `s3_down`·`s3_gateway_down` 평가와 기본 설치 — `alert-rules`·`alert-defaults`.
- **남은 의문**
  - 결함 의심 `Q-2057` (모의 재현). `web/src/buckets/S3Section.tsx::S3Sheet`가 `web/src/lb/tls/api.ts::certChoices`를 호출하면 ACME 신규 선택지에는 `install=load_balancer`만 남는다. `crates/orbivisor-api/src/ceph_s3.rs::check_certificate`는 `install=s3`를 요구해 표시된 인증서를 거절한다. 기존 참조는 별도 항목으로 유지한다.
  - 결함 의심 `Q-2059` (모의 재현). `web/src/buckets/s3.ts::s3Errors`는 호스트를 200자까지 받고 8006도 허용한다. `crates/orbivisor-types/src/s3.rs::CephS3`의 상한은 189자이며 8006은 관리 API의 포트라 거절한다.
  - `Q-2074` 기본 포트 직렬화의 기대가 다르다. `crates/orbivisor-types/src/s3.rs::s3_storage_format_is_stable`은 443도 출력한다고 단언한다. `crates/orbivisor-types/src/ceph.rs::a_ceph_without_s3_is_unchanged`와 `crates/orbivisor-types/src/task.rs::ceph_ops_are_tagged_by_kind`는 호스트만 기대한다. 세 시험을 함께 실행해 앞 시험만 통과하고 뒤 두 시험이 `port: 443` 차이로 실패하는 것을 확인했다.
  - 결함 의심 `Q-2066` (코드로만 확인, 재현하지 않음). `crates/orbivisor-api/src/ceph_s3.rs::enable_s3`의 동일성 검사는 접속 설정만 비교한다. `crates/orbivisor-driver/src/ceph/rgw.rs::create_s3_pools`는 기존 풀에도 복제 수를 적용하지만 이레이저 코딩 프로필은 생성할 때만 고른다. 복제 방식으로 만든 뒤 같은 접속 설정에 다른 정책으로 켜기를 재요청하면 일부 풀의 복제 수는 바뀌어도 기존 객체 풀은 요청한 방식으로 전환되지 않을 수 있다.
  - 결함 의심 `Q-2067` (코드로만 확인, 재현하지 않음). `web/src/buckets/S3Section.tsx::S3Sheet`는 포트만 고쳐도 폼을 연 때의 주소·이름·인증서까지 전송한다. `web/src/buckets/buckets.test.tsx`도 네 항목의 전송을 확인한다. `crates/orbivisor-api/src/ceph_s3.rs::set_s3`가 대조하는 시점은 요청을 받은 뒤여서 폼을 연 사이 다른 관리자가 바꾼 값을 덮을 수 있다.
  - 의문 `Q-2068` — 풀 생성 실패로 설정만 남으면 `crates/orbivisor-api/src/ceph_s3.rs::get_s3`는 200을 반환한다. `web/src/buckets/S3Section.tsx::S3Section`은 이때 켜기를 제공하지 않는다. 풀 생성을 계속하려면 같은 설정으로 API나 CLI에서 켜기를 다시 요청해야 한다.
  - 이번 대조는 코드와 시험 본문 기준이다. 설계 8절은 Ceph 컨테이너 실험을 기록한다. 여러 실제 노드에서의 재설정·인증서 교체 중 연결, 주소 인계에 걸리는 시간과 장애 후 복구는 이번에 직접 측정하지 않았다.
