# kubernetes

> 기준 main `79184548` (2026-12-27) · 도메인 automation · 계보 계획 88 · 안내서 `docs/guide/kubernetes.md#자격-꾸러미`

## Purpose

Orbivisor 위의 쿠버네티스 클러스터가 볼륨(CSI), 노드와 LoadBalancer(CCM), 노드 VM(Cluster API)을 Orbivisor API로 얻게 한다. 이 스펙은
자격 꾸러미를 만드는 명령, 세 구성 요소가 Orbivisor API를 쓰는 방식(권한, 이름, 지울 때의 정리), 읽기 전용 웹 화면을 정한다. CSI
드라이버의 동작은 `kubernetes-csi`가, 볼륨·부하 분산기·VM 자체의 규칙은 각 주인 스펙이 정한다.

## Requirements

### Requirement: 자격 만들기는 잘못된 입력과 이미 있는 자격을 아무것도 만들기 전에 거절한다
IF 클러스터 이름이나 만료가 규칙에 맞지 않거나 같은 이름의 토큰이 있는데 `--rotate`가 없으면, THEN `orbivisorctl`의 `k8s credentials create`는 폴더·역할·사용자·토큰을 하나도 만들지 않고 오류로 끝나야 한다(SHALL).

#### Scenario: 이름이 DNS 레이블이 아니다
- **WHEN** 클러스터 이름에 대문자·밑줄이 있거나 `-`로 시작·끝나거나 63자를 넘는다
- **THEN** 서버에 아무것도 만들지 않고 오류를 낸다

#### Scenario: 만료가 범위 밖이다
- **WHEN** `--expires`가 `<일수>d` 꼴이 아니거나 1~3650일 밖이다
- **THEN** 오류로 끝난다
- **AND** 옵션을 주지 않으면 `365d`를 쓴다

#### Scenario: 자격이 이미 있다
- **GIVEN** 클러스터 `c1`의 구성 요소 토큰이 하나라도 있다
- **WHEN** `--rotate` 없이 `k8s credentials create c1`을 부른다
- **THEN** `--rotate`를 주라는 오류로 끝나고 폴더·역할·사용자·토큰이 그대로다

### Requirement: 구성 요소마다 맡은 일에 필요한 권한만 준다
WHEN `k8s credentials create`가 자격을 만들면, `orbivisorctl`은 구성 요소 `capi`·`csi`·`ccm`마다 역할 `none`인 사용자 `k8s-<클러스터>-<구성 요소>`를 두고 그 일에 필요한 대상에만 권한을 주어야 한다(SHALL).

#### Scenario: CSI의 권한
- **WHEN** 풀 `ceph`로 자격을 만든다
- **THEN** CSI 사용자는 VM 폴더에 `k8s-csi-vms`(`vm.disk`·`storage.allocate`·`system.read`), 풀마다 `k8s-allocate`(`storage.allocate`·`system.read`)만 받는다
- **AND** `vm.config`는 받지 않는다

#### Scenario: CCM의 권한
- **WHEN** `--network`, `--external-network`, `--lb-network`를 준다
- **THEN** CCM 사용자는 VM 폴더와 부하 분산기 폴더에 `k8s-lb`(`network.config`·`system.read`), 네트워크와 바깥 네트워크마다 `k8s-assign`, 루트에 `k8s-cluster-read`를 받는다

#### Scenario: CAPI의 권한
- **WHEN** `--template`, `--external-network`, `--lb-network`를 준다
- **THEN** CAPI 사용자는 VM 폴더에 `k8s-capi-vms`, 템플릿마다 `k8s-clone`, 풀마다 `k8s-allocate`, 네트워크와 바깥 네트워크마다 `k8s-assign`, 부하 분산기 폴더에 `k8s-lb`를 받는다
- **AND** 옵션과 관계없이 루트에 `k8s-cluster-read`를 받는다

### Requirement: 다시 만들 때 있는 폴더·역할·사용자를 두고 빠진 것만 더한다
WHILE 폴더·역할·사용자가 이미 있는 동안, `k8s credentials create`는 그것을 바꾸지 않고 없는 것과 빠진 권한만 더하며 `--rotate`이면 토큰을 새로 만들어야 한다(SHALL).

#### Scenario: 폴더가 없다
- **WHEN** `--folder`를 주지 않고 클러스터 `c1`의 자격을 만든다
- **THEN** 폴더 `/k8s/c1`을 단계마다 없는 것만 만든다

#### Scenario: 토큰을 바꾼다
- **GIVEN** 클러스터 `c1`의 자격이 이미 있다
- **WHEN** `--rotate`로 다시 부른다
- **THEN** 끝나면 구성 요소마다 옛 토큰은 없고 같은 이름의 새 토큰이 하나 있다
- **AND** 같은 역할·대상의 권한은 다시 더하지 않고, 이번 옵션에 없는 옛 권한은 지우지 않는다

#### Scenario: 같은 이름의 역할이 있다
- **WHEN** `k8s-csi-vms` 역할이 이미 있다
- **THEN** 역할의 권한 목록이 표와 달라도 고치지 않는다

#### Scenario: 토큰을 만들다 멈춘다
- **GIVEN** `k8s-integration`을 모르는 노드가 있다
- **WHEN** 처음으로 자격을 만든다
- **THEN** 첫 토큰에서 409 `cluster_upgrading`으로 끝나고, 앞서 만든 폴더·역할·첫 사용자와 그 권한은 남는다
- **AND** 업그레이드 뒤 다시 부르면 남은 것을 그대로 쓰고 빠진 것만 더한다

### Requirement: 만든 토큰은 그 클러스터의 레이블 울타리와 만료를 가진다
WHEN `k8s credentials create`가 토큰을 만들면, `orbivisorctl`은 준 권한과 대상만 담은 범위에 울타리 `k8s.orbivisor.io/cluster=<클러스터>`와 만료 시각을 함께 넣어야 한다(SHALL).

#### Scenario: 새 토큰
- **WHEN** 클러스터 `c1`의 자격을 `--expires 90d`로 만든다
- **THEN** 토큰 셋의 `scope.fence`가 `{"k8s.orbivisor.io/cluster": "c1"}`이고 `expires_at`은 90일 뒤다

#### Scenario: 다른 클러스터의 객체
- **GIVEN** 클러스터 `c1`과 `c2`의 자격이 같은 풀을 쓰고, `c2`의 볼륨이 어느 VM에도 붙어 있지 않다
- **WHEN** `c1`의 토큰으로 그 볼륨을 지운다
- **THEN** 서버가 403 `fence_violation`으로 거절하고 볼륨이 남는다

### Requirement: 토큰 비밀은 쿠버네티스 Secret 셋으로 표준 출력에 한 번 나온다
WHEN 자격을 모두 만들면, `k8s credentials create`는 구성 요소마다 하나씩 Secret YAML 셋을 표준 출력에 써야 한다(SHALL).

#### Scenario: Secret의 이름과 자리
- **WHEN** 자격 만들기가 끝난다
- **THEN** `orbivisor-capi-credentials`는 네임스페이스 없이, `orbivisor-csi`와 `orbivisor-ccm`은 `kube-system`에 나온다
- **AND** 셋 모두 레이블 `k8s.orbivisor.io/cluster`를 단다

#### Scenario: Secret의 내용
- **WHEN** 로그인한 서버의 CA 지문을 안다
- **THEN** 열쇠 `config.yaml`에 `url`, `token`, `ca_fingerprint`, `cluster`, `region`이 들어간다
- **AND** `region`은 `GET /cluster/features`의 `name`이다. 표시 이름을 바꾸어도 클러스터를 만들 때의 최초 이름을 쓴다

### Requirement: 노드와 디스크는 VM id와 볼륨 id에서 나온 이름으로 알아본다
세 구성 요소는 노드를 VM id로, 디스크를 볼륨 id에서 뽑은 serial과 WWN으로 가리켜야 한다(SHALL).

#### Scenario: 노드의 providerID
- **WHEN** VM id가 대문자로 적힌 UUID다
- **THEN** providerID는 소문자로 바꾼 `orbivisor://<vm-id>`다
- **AND** 다른 공급자의 id나 UUID가 아닌 값은 거절한다

#### Scenario: 디스크의 serial과 WWN
- **WHEN** 볼륨 id가 `0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b`다
- **THEN** serial은 `ov5f8a9b0c1d2e3f4a5b`, WWN은 `0x5a9b0c1d2e3f4a5b`다

### Requirement: 쿠버네티스가 준 이름은 Orbivisor 이름 규칙에 맞게 한 가지로 바뀐다
WHEN 쿠버네티스 쪽 이름으로 Orbivisor 객체를 만들면, 세 구성 요소는 규칙(소문자·숫자·`-`, 63자)에 맞는 이름은 그대로 쓰고 아니면 해시 꼬리를 붙인 같은 이름으로 늘 바꾸어야 한다(SHALL).

#### Scenario: 맞는 이름
- **WHEN** PV 이름이 `pvc-<uid>` 꼴이다
- **THEN** 볼륨 이름은 그대로다

#### Scenario: 맞지 않는 이름
- **WHEN** 이름이 `UPPER`이거나 63자를 넘는다
- **THEN** 규칙에 맞는 이름이 나오고, 다시 바꾸어도 같으며, `upper`나 다른 긴 이름과 겹치지 않는다

#### Scenario: 서비스의 부하 분산기 이름
- **WHEN** 클러스터 `prod`의 `default/web` 서비스다
- **THEN** 이름은 `k8s-prod-default-web`이고, 63자를 넘으면 해시 꼬리로 줄인다

### Requirement: 서버의 CA를 지문으로 확인한다
WHEN 자격에 `ca_fingerprint`가 있으면, 세 구성 요소는 직접 주거나 서버가 준 CA의 SHA-256 지문이 쉼표로 구분한 지문 중 하나와 같을 때만 그 CA를 믿어야 한다(SHALL).

#### Scenario: 지문이 같다
- **WHEN** `GET /cluster/ca`로 받은 인증서의 지문이 같다
- **THEN** 그 CA로 TLS 연결을 검증하고 API를 부른다

#### Scenario: 지문이 다르다
- **WHEN** 받은 인증서의 지문이 다르다
- **THEN** 토큰을 보내기 전에 클라이언트 만들기가 실패한다

#### Scenario: 지문이 없다
- **WHEN** 지문도 CA도 주지 않았고 서버 인증서가 시스템이 믿는 CA의 것이 아니다
- **THEN** 연결이 실패한다

#### Scenario: 교체할 CA의 지문도 지정했다

- **WHEN** `ca_pem` 없이 쉼표로 구분한 지문 여러 개를 주고 `GET /cluster/ca`의 인증서가 그중 하나와 일치한다
- **THEN** `GET /cluster/ca/next`로 새 CA를 읽어 그 지문도 목록에 있으면 두 CA를 함께 신뢰한다
- **AND** 다음 CA를 읽지 못하거나 그 지문이 목록에 없으면 검증한 현재 CA만 쓴다

#### Scenario: 현재 CA가 맞지 않는다

- **WHEN** 다음 CA의 지문은 맞지만 현재 CA의 지문은 목록에 없다
- **THEN** 토큰을 보내기 전에 실패한다. `ca_pem`을 직접 주면 그 인증서 하나의 지문을 확인하고 다음 CA를 더 읽지 않는다

### Requirement: 구성 요소는 필요한 기능이 모든 노드에 있을 때만 일한다
IF 구성 요소가 쓰는 기능 가운데 클러스터가 알리지 않은 것이 있으면, THEN 그 구성 요소는 빠진 기능의 이름을 밝히고 준비되지 않은 상태로 있어야 한다(SHALL).

#### Scenario: CSI
- **GIVEN** 롤링 업그레이드 중이라 `volume-snapshots`를 모르는 노드가 있다
- **WHEN** Probe를 부른다
- **THEN** `FAILED_PRECONDITION`이고 메시지에 `volume-snapshots`가 있다
- **AND** 스냅샷 만들기와 볼륨 복제는 `UNAVAILABLE`이고, 빈 볼륨 만들기는 된다
- **AND** Probe가 보는 기능은 `disk-ids`·`disk-attach`·`volume-snapshots`·`k8s-integration` 넷이다

#### Scenario: CCM
- **WHEN** `k8s-integration`이 없는 클러스터에서 시작한다
- **THEN** 시작에 실패한다

#### Scenario: Cluster API
- **WHEN** `k8s-integration`·`disk-attach`·`volume-snapshots` 가운데 하나가 없다
- **THEN** OrbivisorCluster는 준비되지 않고 조건 이유가 `OrbivisorTooOld`다

#### Scenario: 끝점이 없는 옛 서버
- **WHEN** `GET /cluster/features`가 404다
- **THEN** 필요한 기능이 모두 빠진 것으로 본다

### Requirement: CCM은 자기 클러스터의 VM만 노드로 본다
WHEN CCM이 노드의 VM을 찾으면, CCM은 providerID(없으면 VM 이름)로 찾고 클러스터 레이블이 맞지 않는 VM은 없는 것으로 보아야 한다(SHALL).

#### Scenario: VM이 지워졌다
- **WHEN** providerID의 VM이 Orbivisor에 없다
- **THEN** 노드가 없다고 답한다

#### Scenario: 다른 클러스터의 VM
- **WHEN** VM의 `k8s.orbivisor.io/cluster`가 다르거나 없다
- **THEN** 노드가 없다고 답한다

#### Scenario: VM이 꺼졌다
- **WHEN** VM의 phase가 `stopped`나 `failed`다
- **THEN** 노드가 종료되었다고 답하고, `migrating`·`starting`·`stopping`은 종료로 보지 않는다

### Requirement: CCM은 노드의 주소·종류·영역을 Orbivisor에서 채운다
WHEN CCM이 노드 정보를 채우면, CCM은 SDN 주소를 먼저 쓰고 없을 때만 게스트 에이전트의 주소를 쓰며, 도는 노드의 레이블 `zone`(없으면 노드 이름)을 영역으로 써야 한다(SHALL).

#### Scenario: 주소를 고른다
- **WHEN** NIC에 SDN 주소와 유동 IP가 있다
- **THEN** SDN 주소는 `InternalIP`, 유동 IP는 `ExternalIP`, VM 이름은 `Hostname`이다
- **AND** 게스트 에이전트의 주소는 쓰지 않는다

#### Scenario: 브리지 네트워크의 VM
- **WHEN** SDN 주소가 없고 게스트 에이전트가 답한다
- **THEN** VM NIC와 MAC이 같은 인터페이스의 주소만 `InternalIP`로 쓰고 링크 로컬 주소는 뺀다

#### Scenario: VM이 다른 노드로 옮겨졌다
- **WHEN** 주기 맞춤이 돈다
- **THEN** 노드 레이블 `node.orbivisor.io/host`를 지금 노드로 고친다

#### Scenario: 인스턴스 종류
- **WHEN** 노드 VM이 vCPU 4개에 메모리 3000 MiB다
- **THEN** 종류는 `c4m3`이다(메모리는 GiB로 올림)
- **AND** 그 VM에 레이블 `k8s.orbivisor.io/instance-type`이 있으면 그 값이다

### Requirement: LoadBalancer 서비스는 노드 VM을 멤버로 하는 부하 분산기가 된다
WHERE 설정 `lbNetwork`가 있으면, CCM은 LoadBalancer 서비스마다 서비스 포트를 리스너로, 이 클러스터 노드 VM의 그 네트워크 NIC와 `nodePort`를 멤버로 하는 부하 분산기를 두어야 한다(SHALL).

#### Scenario: 새 서비스
- **WHEN** `web/nginx` 서비스가 TCP 80, `nodePort` 30080이다
- **THEN** 부하 분산기 `k8s-<클러스터>-web-nginx`가 노드 VM마다 포트 30080을 멤버로 가진다
- **AND** TCP 리스너에는 5초 간격 검사가 있고 UDP 리스너에는 없다

#### Scenario: 노드나 포트가 바뀐다
- **WHEN** 노드가 늘거나 포트가 바뀐다
- **THEN** 주소를 그대로 두고 고친다
- **AND** 달라진 것이 없으면 쓰지 않는다

#### Scenario: 상한을 넘는다
- **WHEN** 포트가 16개나 멤버 노드가 64개를 넘는다
- **THEN** 오류를 내고, 멤버 오류는 주석 `lb.orbivisor.io/node-selector`를 안내한다

#### Scenario: 바깥 주소
- **WHEN** 주석 `lb.orbivisor.io/external-network`가 있거나 기본 바깥 네트워크가 있다
- **THEN** 상태에 바깥 VIP가 먼저, 안 VIP가 다음에 나온다
- **AND** 주석이 빈 값이면 바깥 VIP를 두지 않는다

#### Scenario: 멤버에서 빠지는 노드
- **WHEN** 노드에 레이블 `node.kubernetes.io/exclude-from-external-load-balancers`가 있거나 VM에 `lbNetwork` NIC가 없다
- **THEN** 그 노드는 멤버가 아니다
- **AND** 주석 `lb.orbivisor.io/node-selector`가 있으면 그 선택자에 맞는 노드만 멤버다

#### Scenario: 세션 친화
- **WHEN** 서비스의 `sessionAffinity`가 `ClientIP`다
- **THEN** 친화 시간은 주지 않으면 10800초이고, 65535초를 넘으면 65535초다

#### Scenario: `loadBalancerIP`
- **WHEN** `spec.loadBalancerIP`를 준다
- **THEN** 바깥 네트워크가 있으면 바깥 VIP, 없으면 안 VIP로 쓰고 주석의 주소가 있으면 주석이 앞선다
- **AND** IPv4가 아니거나, 바깥 네트워크 없이 `lb.orbivisor.io/external-ip`를 주면 오류다

#### Scenario: 부하 분산기 폴더가 없다
- **WHEN** 설정 `lbFolder`의 폴더를 찾지 못한다
- **THEN** CCM이 시작하지 않는다

### Requirement: CCM은 남의 부하 분산기를 바꾸거나 지우지 않는다
IF 같은 이름의 부하 분산기가 이 클러스터와 서비스의 것이 아니면, THEN CCM은 그것을 바꾸지도 지우지도 않아야 한다(SHALL).

#### Scenario: 이름이 같은 남의 부하 분산기
- **WHEN** 레이블이 없는 부하 분산기가 같은 이름을 쓴다
- **THEN** 서비스에는 이미 있다는 오류가 나고, 서비스를 지워도 그 부하 분산기는 그대로다

#### Scenario: 서비스를 지웠다가 같은 이름으로 만든다
- **GIVEN** 옛 서비스의 부하 분산기가 이 클러스터에 남아 있다
- **WHEN** UID가 다른 새 서비스를 만든다
- **THEN** 옛 것을 지우고 새 UID의 부하 분산기를 만든다

#### Scenario: 고정 VIP를 정한다
- **WHEN** 주석 `lb.orbivisor.io/vip`로 지금과 다른 주소를 준다
- **THEN** 부하 분산기를 지우고 그 VIP로 새로 만든다

### Requirement: Local 정책의 서비스는 엔드포인트가 있는 노드만 멤버로 둔다
WHILE 서비스의 `externalTrafficPolicy`가 `Local`인 동안, CCM은 준비된 엔드포인트가 있는 노드의 VM만 멤버로 두고 엔드포인트가 옮겨 가면 멤버를 고쳐야 한다(SHALL).

#### Scenario: 엔드포인트가 한 노드에 있다
- **WHEN** 노드 셋 가운데 `w2`에만 준비된 엔드포인트가 있다
- **THEN** 멤버는 `w2`의 VM뿐이다

#### Scenario: 다른 부하 분산기 클래스
- **WHEN** 서비스에 `spec.loadBalancerClass`가 있다
- **THEN** 엔드포인트 변화로 그 서비스를 다루지 않는다

#### Scenario: 엔드포인트를 아직 읽지 못했다
- **WHEN** CCM이 EndpointSlice의 첫 목록을 받기 전이다
- **THEN** 멤버를 비우지 않고 오류로 끝내 다시 시도한다

### Requirement: Cluster API 공급자는 끝점과 장애 영역을 준비한다
WHEN OrbivisorCluster를 조정하면, 공급자는 VM 폴더를 찾고(없으면 만들기를 시도하고) 제어부 끝점과 노드의 `zone`별 장애 영역을 정해 클러스터를 프로비전된 것으로 알려야 한다(SHALL).

#### Scenario: 부하 분산기 끝점
- **WHEN** `endpoint.loadBalancer`를 준다
- **THEN** TCP 6443 리스너의 부하 분산기 `k8s-<클러스터>-apiserver`를 만들고 그 VIP를 제어부 끝점으로 쓴다
- **AND** 바깥 네트워크를 주면 바깥 VIP가 끝점이다

#### Scenario: kube-vip 끝점
- **WHEN** `endpoint.kubeVip`을 준다
- **THEN** 부하 분산기를 만들지 않고 준 주소를 끝점으로 쓴다

#### Scenario: 유지 보수 노드
- **WHEN** 노드가 유지 보수 중이거나 위트니스다
- **THEN** 장애 영역에 넣지 않는다

#### Scenario: 폴더가 없다
- **GIVEN** 자격 꾸러미의 울타리 토큰을 쓴다
- **WHEN** VM 폴더가 없다
- **THEN** 폴더를 만들지 못하고 조건 이유 `FolderError`를 알린 뒤 1분마다 다시 본다

#### Scenario: 자격이 틀렸다
- **WHEN** 자격 Secret이 없거나 토큰이 만료되었다
- **THEN** 준비되지 않은 채 조건 이유 `CredentialsError`를 알리고 다시 시도한다

#### Scenario: 자격을 바꾼다
- **WHEN** 자격 Secret의 내용이 바뀐다
- **THEN** 공급자를 다시 시작하지 않아도 다음 조정부터 새 자격을 쓴다

#### Scenario: 공간이 된 폴더
- **WHEN** VM 폴더 경로 `/k8s/c1`에 VM 폴더 대신 공간(`workspace`)이 있다
- **THEN** 새로 만들지 않고 그 공간을 VM 폴더로 쓴다

#### Scenario: 멈춘 객체
- **WHEN** 클러스터가 일시 정지되었거나 객체가 `--watch-filter`에 맞지 않는다
- **THEN** 조정하지 않는다

### Requirement: 머신은 부트스트랩 데이터가 생긴 뒤 템플릿을 복제한 VM 하나다
WHEN 머신의 부트스트랩 데이터가 생기면, 공급자는 머신 이름의 VM을 템플릿에서 한 번 복제해 켜고 그 VM id로 `providerID`를 채워야 한다(SHALL).

#### Scenario: 부트스트랩 데이터가 없다
- **WHEN** 데이터 Secret이 아직 없다
- **THEN** VM을 만들지 않는다

#### Scenario: 복제한 VM
- **WHEN** 데이터가 생긴다
- **THEN** VM은 레이블 `k8s.orbivisor.io/cluster`·`role`·`machine`과 cloud-init `instance_id` `vm`을 가진다
- **AND** `scsiController`가 `false`가 아니면 virtio-scsi 컨트롤러를 가진다
- **AND** 제어부 머신이면 끝점 부하 분산기의 멤버가 된다

#### Scenario: 이름이 같은 남의 VM
- **WHEN** 머신 이름의 VM이 있는데 레이블 `k8s.orbivisor.io/machine`이 다르다
- **THEN** 그 VM을 건드리지 않고 조건 이유 `NameConflict`를 알린다

#### Scenario: 고정 주소
- **WHEN** 네트워크 장치에 `ipPoolRef`가 있다
- **THEN** `IPAddressClaim`이 주소를 받을 때까지 기다린 뒤 그 주소로 복제한다

#### Scenario: 노드를 고른다
- **GIVEN** 머신에 장애 영역 `a`가 정해져 있다
- **WHEN** VM을 복제한다
- **THEN** 영역 `a`에서 이 클러스터의 VM이 가장 적은 노드에 두고, 제어부를 흩을 때는 제어부 VM만 센다
- **AND** 장애 영역이 없거나 그 영역에 쓸 노드가 없으면 노드를 정하지 않고 서버에 맡긴다

#### Scenario: 끝점의 멤버
- **WHEN** 제어부 VM이 여럿이다
- **THEN** `running`인 제어부 VM만 끝점 부하 분산기의 멤버다

#### Scenario: 복제가 실패한다
- **WHEN** 복제 Task가 실패한다
- **THEN** 조건 이유 `CloneFailed`를 알리고 1분 뒤 다시 복제한다

#### Scenario: 다른 부트스트랩 형식
- **WHEN** 부트스트랩 Secret의 `format`이 `cloud-config`가 아니다
- **THEN** VM을 만들지 않고 오류를 조건에 적는다

#### Scenario: 꺼진 VM
- **WHEN** 머신 VM의 phase가 `stopped`나 `failed`다
- **THEN** 원하는 전원이 `running`이 아니면 켜고, 이미 `running`이면 노드가 켜기를 기다린다
- **AND** 그동안 조건 이유는 `PoweringOn`이다

### Requirement: 머신과 클러스터를 지울 때 PV와 남의 객체를 남긴다
WHEN 머신이나 클러스터를 지우면, 공급자는 PV 볼륨을 떼기만 하고 자기가 만든 VM·루트 디스크·`IPAddressClaim`·끝점 부하 분산기·VM 폴더만 지워야 한다(SHALL).

#### Scenario: PV가 붙은 머신
- **GIVEN** 머신 VM에 레이블 `csi.orbivisor.io/pv`가 있는 볼륨이 붙어 있다
- **WHEN** 머신을 지운다
- **THEN** VM을 강제로 끄고 그 볼륨을 뗀 뒤 VM과 루트 디스크를 지운다
- **AND** PV 볼륨은 남는다

#### Scenario: 머신이 남은 클러스터
- **WHEN** 머신이 남은 클러스터를 지운다
- **THEN** 머신이 모두 사라질 때까지 기다린 뒤 끝점 부하 분산기를 지운다

#### Scenario: 공급자가 만들지 않은 폴더
- **WHEN** 자격 꾸러미가 만든 폴더를 쓰던 클러스터를 지운다
- **THEN** 폴더를 남긴다
- **AND** 공급자가 만든 폴더는 이 클러스터의 VM이 하나도 없을 때만 지운다

#### Scenario: OrbivisorCluster가 먼저 사라졌다
- **WHEN** OrbivisorCluster가 없는 머신을 지운다
- **THEN** Orbivisor의 VM을 남긴 채 머신 삭제를 끝낸다

#### Scenario: 자격 Secret이 없는 클러스터
- **GIVEN** 머신이 모두 사라졌다
- **WHEN** 자격 Secret이 없는 클러스터를 지운다
- **THEN** 끝점 부하 분산기와 폴더를 남긴 채 클러스터 삭제를 끝낸다

#### Scenario: 제어부 머신
- **WHEN** 제어부 머신을 지운다
- **THEN** VM을 끄기 전에 끝점 부하 분산기의 멤버에서 뺀다

#### Scenario: 복제하는 중에 지운다
- **WHEN** 복제 Task가 도는 머신을 지운다
- **THEN** Task가 끝나기를 기다린 뒤 생긴 VM을 지운다

### Requirement: 끝점과 머신 모양은 만든 뒤 바꿀 수 없다
IF OrbivisorCluster의 끝점·폴더나 OrbivisorMachine의 스펙을 바꾸려 하면, THEN 공급자의 웹훅은 그 변경을 거절해야 한다(SHALL).

#### Scenario: 끝점은 하나여야 한다
- **WHEN** `loadBalancer`와 `kubeVip`을 둘 다 주거나 하나도 주지 않는다
- **THEN** 만들기를 거절한다

#### Scenario: 바꿔도 되는 것
- **WHEN** `credentialsRef`를 바꾸거나 비어 있던 `providerID`를 채운다
- **THEN** 받아들인다
- **AND** 채운 `providerID`나 제어부 끝점을 다시 바꾸면 거절한다

#### Scenario: 템플릿의 providerID
- **WHEN** `providerID`가 있는 OrbivisorMachineTemplate을 만든다
- **THEN** 만들기를 거절한다

### Requirement: 웹은 쿠버네티스가 관리하는 것을 레이블로 묶어 읽기 전용으로 보인다
WHEN 사용자가 `/kubernetes`를 열면, 웹은 VM·볼륨·부하 분산기를 `k8s.orbivisor.io/cluster`로 묶어 클러스터마다 한 줄로 보이고 바꾸는 동작을 두지 않아야 한다(SHALL).

#### Scenario: 클러스터 줄
- **WHEN** 제어부와 작업 VM, PV 볼륨, 서비스 부하 분산기에 같은 클러스터 레이블이 있다
- **THEN** 한 줄에 제어부·작업 수, 켜진 수, PV 수와 합 크기, 부하 분산기 수, 폴더가 나온다

#### Scenario: VM이 없는 클러스터
- **WHEN** VM은 없고 PV나 부하 분산기만 남아 있다
- **THEN** 그 클러스터도 줄로 나온다

#### Scenario: 클러스터를 지우려 한다
- **WHEN** 줄을 눌러 서랍을 연다
- **THEN** 관리 클러스터에서 `kubectl delete cluster`로 지우라는 안내가 있고 지우기 단추는 없다

#### Scenario: 다른 화면의 표시
- **WHEN** 클러스터 레이블이 있는 VM·볼륨·부하 분산기를 지우려 한다
- **THEN** 확인 창에 쿠버네티스가 관리한다는 경고가 나온다

#### Scenario: 메뉴
- **WHEN** 클러스터 레이블이 있는 VM이 하나도 없다
- **THEN** 메뉴에 쿠버네티스 항목이 없다

#### Scenario: 기능을 모르는 노드
- **WHEN** 읽을 수 있는 노드 가운데 `k8s-integration`을 알리지 않은 것이 있다
- **THEN** 표 위(클러스터가 없으면 빈 화면)에서 그것을 알린다

#### Scenario: 없는 클러스터의 주소
- **WHEN** `/kubernetes?cluster=gone`을 여는데 그 클러스터가 없다
- **THEN** 세 목록을 다 읽은 뒤 없다고 알리고 서랍을 열지 않는다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 자격 만들기는 잘못된 입력과 이미 있는 자격을 아무것도 만들기 전에 거절한다 | `crates/orbivisorctl/src/k8s.rs::create` `crates/orbivisorctl/src/k8s.rs::check_cluster` `crates/orbivisorctl/src/k8s.rs::parse_expires` | — | 코드 |
| 구성 요소마다 맡은 일에 필요한 권한만 준다 | `crates/orbivisorctl/src/k8s.rs::grants` `crates/orbivisorctl/src/k8s.rs::ROLES` `crates/orbivisorctl/src/k8s.rs::user_name` | `crates/orbivisorctl/src/k8s.rs::tests::grants_follow_the_design_table` | 시험 |
| 다시 만들 때 있는 폴더·역할·사용자를 두고 빠진 것만 더한다 | `crates/orbivisorctl/src/k8s.rs::create` `crates/orbivisorctl/src/k8s.rs::same_grant` `crates/orbivisorctl/src/k8s.rs::ensure_folder` `crates/orbivisorctl/src/k8s.rs::ensure_roles` | — | 코드 |
| 만든 토큰은 그 클러스터의 레이블 울타리와 만료를 가진다 | `crates/orbivisorctl/src/k8s.rs::create` `crates/orbivisorctl/src/k8s.rs::scope_privileges` | — | 코드 |
| 토큰 비밀은 쿠버네티스 Secret 셋으로 표준 출력에 한 번 나온다 | `crates/orbivisorctl/src/k8s.rs::secret` `crates/orbivisorctl/src/k8s.rs::create` `crates/orbivisor-api/src/cluster.rs::get_cluster_features` | `crates/orbivisorctl/src/k8s.rs::tests::secrets_yaml_snapshot` | 시험 |
| 노드와 디스크는 VM id와 볼륨 id에서 나온 이름으로 알아본다 | `k8s/internal/naming/naming.go::ProviderID` `k8s/internal/naming/naming.go::ParseProviderID` `k8s/internal/naming/naming.go::Serial` `k8s/internal/naming/naming.go::WWN` | `k8s/internal/naming/naming_test.go::TestProviderID` `k8s/internal/naming/naming_test.go::TestSerialAndWWNMatchTheServer` | 시험 |
| 쿠버네티스가 준 이름은 Orbivisor 이름 규칙에 맞게 한 가지로 바뀐다 | `k8s/internal/naming/naming.go::Name` `k8s/internal/naming/naming.go::LoadBalancerName` | `k8s/internal/naming/naming_test.go::TestNames` | 시험 |
| 서버의 CA를 지문으로 확인한다 | `k8s/internal/orbclient/client.go::New` `k8s/internal/orbclient/client.go::fetchCA` `k8s/internal/orbclient/client.go::pinnedCA` `k8s/internal/orbclient/client.go::checkPin` | `k8s/internal/orbclient/client_test.go::TestCAFingerprintPinning` `k8s/internal/orbclient/client_test.go::TestTwoFingerprints` | 시험 |
| 구성 요소는 필요한 기능이 모든 노드에 있을 때만 일한다 | `k8s/internal/orbclient/resources.go::RequireFeatures` `k8s/pkg/csi/identity.go::Probe` `k8s/pkg/ccm/cloud.go::newCloud` `k8s/internal/controller/cluster.go::reconcileNormal` | `k8s/pkg/csi/devserver_test.go::TestMixedVersionIsUnavailable` `k8s/internal/orbclient/client_test.go::TestRequireFeatures` `k8s/internal/controller/envtest_test.go::TestOldServer` | 시험 |
| CCM은 자기 클러스터의 VM만 노드로 본다 | `k8s/pkg/ccm/instances.go::vmOf` `k8s/pkg/ccm/instances.go::InstanceExists` `k8s/pkg/ccm/instances.go::isShutdown` | `k8s/pkg/ccm/devserver_test.go::TestInstancesV2Devserver` `k8s/pkg/ccm/ccm_test.go::TestInstanceTypeAndShutdown` | 시험 |
| CCM은 노드의 주소·종류·영역을 Orbivisor에서 채운다 | `k8s/pkg/ccm/instances.go::InstanceMetadata` `k8s/pkg/ccm/addresses.go::nodeAddresses` `k8s/pkg/ccm/cloud.go::syncHosts` `k8s/internal/naming/naming.go::Zone` `k8s/internal/naming/naming.go::InstanceType` | `k8s/pkg/ccm/ccm_test.go::TestAddressChoice` `k8s/pkg/ccm/devserver_test.go::TestInstancesV2Devserver` `k8s/internal/naming/naming_test.go::TestInstanceTypeAndZone` `k8s/pkg/ccm/ccm_test.go::TestInstanceTypeAndShutdown` | 시험 |
| LoadBalancer 서비스는 노드 VM을 멤버로 하는 부하 분산기가 된다 | `k8s/pkg/ccm/loadbalancer.go::EnsureLoadBalancer` `k8s/pkg/ccm/loadbalancer.go::desiredLB` `k8s/pkg/ccm/loadbalancer.go::needsPatch` `k8s/pkg/ccm/loadbalancer.go::status` `k8s/pkg/ccm/loadbalancer.go::memberNIC` `k8s/pkg/ccm/cloud.go::newCloud` | `k8s/pkg/ccm/devserver_test.go::TestLoadBalancerDevserver` `k8s/pkg/ccm/ccm_test.go::TestDesiredLoadBalancer` `k8s/pkg/ccm/ccm_test.go::TestDesiredLoadBalancerLimits` `k8s/pkg/ccm/ccm_test.go::TestDesiredLoadBalancerAddresses` `k8s/pkg/ccm/ccm_test.go::TestDesiredLoadBalancerNodesAndAffinity` | 시험 |
| CCM은 남의 부하 분산기를 바꾸거나 지우지 않는다 | `k8s/pkg/ccm/loadbalancer.go::owner` `k8s/pkg/ccm/loadbalancer.go::leftover` `k8s/pkg/ccm/loadbalancer.go::sameNetworking` `k8s/pkg/ccm/loadbalancer.go::EnsureLoadBalancerDeleted` | `k8s/pkg/ccm/devserver_test.go::TestLoadBalancerDevserver` `k8s/pkg/ccm/ccm_test.go::TestOwnerAndPatch` | 시험 |
| Local 정책의 서비스는 엔드포인트가 있는 노드만 멤버로 둔다 | `k8s/pkg/ccm/loadbalancer.go::endpointNodesOf` `k8s/pkg/ccm/loadbalancer.go::isLocalLB` `k8s/pkg/ccm/loadbalancer.go::syncLocal` `k8s/pkg/ccm/loadbalancer.go::watch` | `k8s/pkg/ccm/devserver_test.go::TestLoadBalancerDevserver` `k8s/pkg/ccm/ccm_test.go::TestEndpointNodes` | 시험 (실기 미확인) |
| Cluster API 공급자는 끝점과 장애 영역을 준비한다 | `k8s/internal/controller/cluster.go::reconcileNormal` `k8s/internal/controller/cluster.go::reconcileLoadBalancer` `k8s/internal/controller/cluster.go::apiServerLB` `k8s/internal/controller/placement.go::failureDomains` `k8s/internal/controller/conditions.go::reason` `k8s/internal/controller/orbivisor.go::folderID` `k8s/internal/controller/credentials.go::session` | `k8s/internal/controller/envtest_test.go::TestClusterAndMachineLife` `k8s/internal/controller/unit_test.go::TestFailureDomains` `k8s/internal/controller/unit_test.go::TestAPIServerLB` `k8s/internal/controller/unit_test.go::TestReason` | 시험 (실기 미확인) |
| 머신은 부트스트랩 데이터가 생긴 뒤 템플릿을 복제한 VM 하나다 | `k8s/internal/controller/machine.go::reconcileNormal` `k8s/internal/controller/machine.go::clone` `k8s/internal/controller/machine.go::vmLabels` `k8s/internal/controller/ipam.go::staticNetworks` `k8s/internal/controller/machine.go::bootstrapData` `k8s/internal/controller/placement.go::pickNode` `k8s/internal/controller/addresses.go::syncMembers` | `k8s/internal/controller/envtest_test.go::TestClusterAndMachineLife` `k8s/internal/controller/envtest_test.go::TestMachineNameConflict` `k8s/internal/controller/envtest_test.go::TestIPAddressClaim` `k8s/internal/controller/unit_test.go::TestPickNode` | 시험 |
| 머신과 클러스터를 지울 때 PV와 남의 객체를 남긴다 | `k8s/internal/controller/machine.go::reconcileDelete` `k8s/internal/controller/machine.go::ownVolumes` `k8s/internal/controller/cluster.go::reconcileDelete` `k8s/internal/controller/ipam.go::releaseClaims` | `k8s/internal/controller/envtest_test.go::TestClusterAndMachineLife` `k8s/internal/controller/envtest_test.go::TestMachineNameConflict` `k8s/internal/controller/envtest_test.go::TestIPAddressClaim` | 시험 |
| 끝점과 머신 모양은 만든 뒤 바꿀 수 없다 | `k8s/api/v1alpha1/defaults.go::Validate` `k8s/api/v1alpha1/defaults.go::ValidateUpdate` `k8s/api/v1alpha1/webhooks.go::ValidateUpdate` | `k8s/api/v1alpha1/defaults_test.go::TestClusterValidate` `k8s/api/v1alpha1/defaults_test.go::TestClusterValidateUpdate` `k8s/api/v1alpha1/defaults_test.go::TestMachineValidateUpdate` `k8s/api/v1alpha1/defaults_test.go::TestWebhookErrors` `k8s/internal/controller/envtest_test.go::TestWebhooks` | 시험 |
| 웹은 쿠버네티스가 관리하는 것을 레이블로 묶어 읽기 전용으로 보인다 | `web/src/kubernetes/KubernetesPage.tsx::KubernetesPage` `web/src/kubernetes/ClusterDrawer.tsx` `web/src/kubernetes/model.ts` `web/src/kubernetes/chip.tsx::KubernetesDeleteWarning` `web/src/layout/nav.ts` | `web/src/kubernetes/KubernetesPage.test.tsx` `web/src/kubernetes/model.test.ts` `web/src/kubernetes/chip.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-05-kubernetes-design.md`와 계획 88이 서버의 새 기능, 자격 꾸러미, `k8s/`의 CSI·CCM·Cluster API
    공급자, 웹 화면을 함께 만들었다. 88-11이 CAPI 토큰의 바깥 네트워크 권한과 끝점 부하 분산기의 폴더를 더했다.
    2026-12-26에 CSI 드라이버를 `kubernetes-csi`로 나눴다.
- **실기 확인**: 계획 88의 "88-11 실험실 e2e"는 클러스터 서기, PVC 쓰기·늘리기·스냅샷·블록·다시 붙이기, 서비스 부하 분산기, 노드 늘리기·줄이기,
  울타리 403, 지우기를 aarch64 실험실에서 NFS 풀로 한 번 통과했다고 적었다. 같은 절이 확인하지 않았다고 적은 것:
  - `externalTrafficPolicy: Local`. 그 요구사항에 `(실기 미확인)`을 붙였다.
  - x86, kube-vip·CRS 템플릿, image-builder 이미지, 제어부 셋, 업그레이드 롤링. "kube-vip 끝점"이 여기에 들어 그 요구사항에 `(실기 미확인)`을 붙였다.
- **문서와 코드의 차이**:
  - `docs/guide/kubernetes.md` "섞인 판" — 기능 넷을 적고 구성 요소가 확인한다고 한다 — CSI만 넷을 보고, CCM은 `k8s-integration`, Cluster API 공급자는
    `k8s-integration`·`disk-attach`·`volume-snapshots`만 본다(`k8s/pkg/ccm/cloud.go::newCloud`, `k8s/internal/controller/credentials.go::Features`).
  - `docs/guide/kubernetes.md` "자격 꾸러미"의 권한 표 — `k8s-capi-vms`·`k8s-csi-vms`·`k8s-lb`의 권한에 `system.read`가 없다 — 모든 역할에 `system.read`가
    있다(`crates/orbivisorctl/src/k8s.rs::ROLES`).
  - `docs/guide/kubernetes.md` "자격 꾸러미" — 다시 불러도 빠진 grant만 채운다 — 토큰이 하나라도 있으면 `--rotate` 없이는 빠진 grant도 채우지 않고
    거절한다(`crates/orbivisorctl/src/k8s.rs::create`).
  - 설계 7.6절의 표 — CCM은 VM 폴더와 루트에 `system.read`만 받는다 — VM 폴더에 `network.config`, 네트워크에 `network.assign`, 루트에 `cluster.read`도
    준다(`crates/orbivisorctl/src/k8s.rs::grants`).
  - 설계 10.3절의 4 — 장애 영역과 제어부 흩기를 배치 규칙으로 만든다 — 규칙을 만들지 않고 복제할 때 노드를 고른다(`k8s/internal/controller/placement.go::pickNode`).
  - 설계 6절 — 인스턴스 종류는 템플릿의 레이블 `k8s.orbivisor.io/instance-type`이 앞선다 — 노드 VM 자신의 레이블만 보고, 복제한 VM은 템플릿의 레이블을 물려받지
    않는다(`k8s/pkg/ccm/instances.go::InstanceMetadata`, `k8s/internal/controller/machine.go::vmLabels`).
  - 만료 30일 앞 경보는 차이 대장 D-27에 있다. 디스크 떼기·컨트롤러·`wwn` 쪽 설계와의 차이는 D-185, D-186, D-192다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 기능 확인: "CCM"의 시작 실패, "CSI"의 기능 넷 가운데 `volume-snapshots` 밖의 셋(시험은 `volume-snapshots`가 메시지에 있는지만 본다).
  - 권한: "CSI의 권한"의 대상(VM 폴더와 풀), 사용자의 이름과 역할 `none`.
  - Secret: `region`이 클러스터의 최초 이름인 것.
  - 부하 분산기: "부하 분산기 폴더가 없다", "멤버에서 빠지는 노드"의 `lbNetwork` NIC가 없는 VM.
  - Local 정책: "엔드포인트를 아직 읽지 못했다", 엔드포인트가 옮겨 갈 때 스스로 따라 고치는 것(시험은 멤버 고르기와 손으로 부른 갱신만 본다).
  - 웹: 지우기 단추가 없는 것.
  - 끝점과 장애 영역: "부하 분산기 끝점"의 바깥 VIP, "kube-vip 끝점"의 부하 분산기를 만들지 않음, "자격이 틀렸다"의 다시 시도, "폴더가 없다"의 조건 이유, "자격을 바꾼다",
    "공간이 된 폴더", "멈춘 객체".
  - 머신: "끝점의 멤버"에서 꺼진 VM을 빼는 것, "복제가 실패한다", "다른 부트스트랩 형식", "꺼진 VM"의 `failed`, "노드를 고른다"에서 제어부 VM만 세는 것, "꺼진 VM"의 조건 이유 `PoweringOn`과 이미 `running`일 때 기다리는 것.
  - 지우기: "PV가 붙은 머신"의 강제 끄기, "머신이 남은 클러스터"의 기다림, "복제하는 중에 지운다", 멤버를 끄기 전에 빼는 차례,
    공급자가 만든 폴더, "OrbivisorCluster가 먼저 사라졌다", "자격 Secret이 없는 클러스터".
- **다루지 않는 것**:
  - CSI 드라이버의 동작 — `kubernetes-csi`: StorageClass 매개변수와 접근 방식, 볼륨 만들기·복제·늘리기·붙이기·떼기, 이름을 멱등 열쇠로 쓰는 만들기, 토폴로지, 서버
    오류를 gRPC 코드로 옮기기, 노드 플러그인. CSI 사용자의 권한과 울타리 토큰, CA 지문, 이름·serial·WWN 규칙, 기능 확인(CSI의 Probe도)은 이 스펙에 있다.
  - 단일 쓰기 블록 볼륨의 결함 의심(대장 `Q-1596`)과 기능이 빠졌을 때의 `UNAVAILABLE`을 적은 안내서와의 차이(대장 `D-1162`) — `kubernetes-csi`의 메모.
  - 토큰의 범위·만료·레이블 울타리 규칙과 그 기능 게이트 — `api-tokens`(복제 칸의 게이트는 `templates-clones`, `instance_id`의 게이트는 `install-media`). 역할과 권한의 뜻 — `permissions`.
  - 디스크 붙이기·떼기 끝점, serial·WWN, virtio-scsi — `vm-disks`. 볼륨 스냅샷과 출처에서 만들기 — `volume-snapshots`.
  - 부하 분산기의 동작과 상한 — `load-balancers`. 복제 요청 칸 — `templates-clones`. cloud-init `instance_id` — `install-media`.
  - 폴더와 공간(`workspace`)의 규칙 — `folder-spaces`. CLI와 Cluster API 공급자는 폴더 경로를 찾을 때 공간도 받는다.
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: phase가 `failed`인 VM의 머신은 지워지지 않는다. 지금 동작 — phase가 `stopped`가 아니면 5초마다 다시 볼 뿐이고, 전원이 `running`이던
    VM도 강제 끄기 뒤 `failed`로 남는다. 의심하는 까닭 — 노드는 포기한 VM을 `failed`로 두고 서버의 `is_stopped`는 이를 꺼진 것으로 본다. Q-16·Q-62와
    같은 부류지만 고칠 자리가 다르다. `k8s/internal/controller/machine.go::reconcileDelete`, `crates/orbivisor-api/src/vms.rs::is_stopped`.
  - 결함 의심: 자격 만들기가 중간에 실패하면 이미 만든 토큰의 비밀을 볼 수 없다. 지금 동작 — Secret 셋을 모두 만든 뒤 한 번만 출력하고, `--rotate`이면
    구성 요소마다 옛 토큰을 새 토큰보다 먼저 지운다. 의심하는 까닭 — 앞에서 만든 토큰은 남지만 쓸 수 없고, `--rotate`가 도중에 실패하면 돌던 구성 요소의 자격도 끊긴다. `crates/orbivisorctl/src/k8s.rs::create`.
  - 결함 의심: 프로비전된 머신의 VM이 Orbivisor에서 지워지면 같은 이름으로 다시 복제한다. 의심하는 까닭 — 채운 `providerID`는 웹훅이 바꾸지 못하게 해
    새 VM의 id를 쓰지 못한다. `k8s/internal/controller/machine.go::reconcileNormal`, `k8s/api/v1alpha1/defaults.go::ValidateUpdate`.
  - 결함 의심: 클러스터를 지울 때 서버가 잠깐 닿지 않으면 끝점 부하 분산기가 남을 수 있다. 지금 동작 — 캐시에 없는 자격의 CA를 읽지 못하면 자격 오류로 보고
    finalizer를 뗀다(조정할 때는 조건 이유가 `CredentialsError`가 된다). 의심하는 까닭 — 다른 연결 오류는 다시 시도한다. `k8s/internal/orbclient/client.go::fetchCA`,
    `k8s/internal/controller/credentials.go::session`, `k8s/internal/controller/cluster.go::reconcileDelete`.
  - 결함 의심: 자격 Secret이 없으면 머신 삭제가 끝나지 않는다. 지금 동작 — 머신은 1분마다 `CredentialsError`로 다시 보고 클러스터는 머신을 기다린다. 의심하는
    까닭 — 클러스터 쪽은 같은 경우에 객체를 남기고 끝낸다. `k8s/internal/controller/machine.go::reconcileDelete`.
  - 결함 의심: 비어 있던 머신 템플릿의 `providerID`를 고쳐 채우는 것은 받아들인다. 의심하는 까닭 — 계획 88의 웹훅 기록은 머신 템플릿에 `providerID`를 금지한다고 하고, 만들 때는
    거절한다. `k8s/api/v1alpha1/webhooks.go::ValidateUpdate`, `k8s/api/v1alpha1/defaults.go::ValidateUpdate`.
  - 의문: 역할 `k8s-read`는 만들지만 주는 곳이 없다(`crates/orbivisorctl/src/k8s.rs::grants`).
  - 결함 의심: 다시 복제한 VM의 디스크가 머신을 지운 뒤 남는다. 지금 동작 — 지울 디스크 목록은 비어 있을 때만 채운다. Orbivisor에서 VM만 지우고 디스크를 남겼으면 새 사본의 이름에
    `-2`가 붙어 목록에 없다. 의심하는 까닭 — 공급자의 주석은 복제한 디스크를 VM과 함께 지운다고 한다. `k8s/internal/controller/machine.go::reconcileNormal`,
    `crates/orbivisor-api/src/tasks/clone.rs::volume_name`.
  - 의문: CSI 컨트롤러와 CCM은 자격을 시작할 때 한 번만 읽는다(`k8s/pkg/ccm/cloud.go::Register`, `k8s/pkg/csi/config.go::LoadConfig`). `--rotate` 뒤 파드를 다시
    시작해야 하는지 안내서에 말이 없다.
