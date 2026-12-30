# san-fc

> 기준 main `a4202cbb` (2026-12-30) · 도메인 storage · 계보 계획 189 · 안내서 `docs/guide/storage.md#fc-san계획-189-기능-fc-san`

## Purpose

운영자는 파이버 채널(FC) 포트의 WWPN을 확인해 배열에 등록하고, 공유 LVM 풀에서 사라진 경로와 장애가 난 포트를 구별한다. 배선을 의도적으로 바꿨을 때는 확인한 경로만 정상으로 받아들여 경보 대상에서 뺀다.

## Requirements

### Requirement: 유효한 포트와 대상만 WWPN 순으로 보고한다

노드는 sysfs의 FC 호스트에서 WWPN과 WWNN을 읽을 수 있는 포트 최대 16개와 포트마다 대상 최대 64개를 각각 WWPN 순으로 알려야 한다(SHALL).

#### Scenario: 이름과 링크

- **WHEN** `host1`의 포트 이름이 `0x500143800000000a`이고 링크가 `Online`, 속도가 `32 Gbit`다
- **THEN** `wwpn`은 `50:01:43:80:00:00:00:0a`, `state`는 `online`, `speed`는 `32 Gbit`다
- **AND** 16진수 16자 조건을 어긴 이름은 버리고 속도 `unknown`은 생략한다

#### Scenario: 대상과 역할

- **WHEN** `rport-1:` 아래 `FCP Target`은 `Blocked`, `NVMe Target`은 `Online`, 역할이 `unknown`인 포트는 `Not Present`다
- **THEN** 순서대로 `blocked`, `online`과 `nvme=true`, `lost`로 분류하고 `FCP Initiator`만 있는 포트는 제외한다

#### Scenario: 대상이 65개다

- **WHEN** 한 포트에서 유효한 대상 65개를 찾았다
- **THEN** `targets`에는 앞의 64개만 남고 `truncated=true`다

### Requirement: 노드 상태에는 포트의 이전 연결 여부를 남긴다

노드는 LVM을 지원하고 SAN 상태가 있으며 다른 모든 노드가 `fc-san`을 알리면 `status.san.fc`를 갱신하고 같은 WWPN이 온라인이었던 이력을 `seen_online`에 남겨야 한다(SHALL).

#### Scenario: 목록에서 사라진 포트가 다시 보인다

- **WHEN** 정상 조회에서 빠졌던 포트가 오프라인으로 돌아온다
- **THEN** 직전 목록에 WWPN이 없어 `seen_online=false`다. 상태 조회 자체가 실패한 경우와 구분한다

#### Scenario: 처음부터 끊긴 포트

- **WHEN** 지난번 온라인이던 포트와 한 번도 온라인이 아니던 포트가 모두 `linkdown`이다
- **THEN** 앞 포트만 `seen_online=true`이고 끊어진 포트로 센다

#### Scenario: 옛 노드가 합류했다

- **WHEN** 다른 노드가 `fc-san`을 알리지 않게 된다
- **THEN** 앞서 기록한 포트가 남는다
- **AND** 잠금 상태를 제때 못 읽어도 기존 포트가 있으면 잠금 준비를 기본값 `false`로 두고 포트 상태를 보존할 수 있다

#### Scenario: 재사용 기간

- **WHEN** 직전 SAN 상태 확인 뒤 60초가 지나지 않았다
- **THEN** 앞서 얻은 상태를 재사용한다

### Requirement: 검색은 FC 호스트와 기존 SAN 장치를 다시 읽는다

노드는 SAN 검색에서 FC 호스트에만 새 LUN 검색을 요청하고 기존 SAN 장치의 크기를 다시 읽도록 요청해야 한다(SHALL).

#### Scenario: 로컬 디스크와 원격 디스크

- **WHEN** `host1`만 FC 호스트이고 iSCSI 디스크와 NVMe/TCP 컨트롤러도 보인다
- **THEN** `host1/scan`에 `- - -`를 쓰고 원격 SCSI의 `device/rescan`과 NVMe의 `rescan_controller`에 `1`을 쓴다
- **AND** 로컬 SATA와 PCIe NVMe는 제외하며 `issue_lip`을 쓰지 않는다

#### Scenario: 호스트가 응답하지 않는다

- **WHEN** 앞서 `host1`에 쓴 검색이 아직 완료되지 않았다
- **THEN** 다시 쓰지 않고 같은 완료 신호를 기다리며 공통 20초 기한을 넘기면 `host1`과 `still running`을 알린다
- **AND** 장치 검색 뒤 `udevadm settle --timeout=10`을 최대 15초 기다린다

### Requirement: NVMe 대상이 보이면 호스트 이름을 준비하고 검색을 요청한다

노드는 온라인 NVMe 대상과 `nvme_discovery`가 있으면 호스트 식별자를 먼저 준비하고 자동 연결 규칙이 있을 때 커널에 검색을 요청해야 한다(SHALL).

#### Scenario: 접속도 함께 요청한다

- **WHEN** 접속 오류와 재검색 안내가 함께 있다
- **THEN** 노드 `error`에는 접속 오류가 우선한다

#### Scenario: 자동 연결 규칙이 없다

- **WHEN** 온라인 `NVMe Target`이 있지만 두 규칙 디렉터리에 `70-nvmf-autoconnect.rules`가 없다
- **THEN** 호스트 NQN을 만들어 보존하고 `nvme-cli` 설치를 안내하며 검색 파일에 쓰지 않는다

#### Scenario: 연결 규칙을 설치했다

- **WHEN** 같은 대상에서 규칙을 찾는다
- **THEN** `nvme_discovery`에 `add`를 쓰고 3초 뒤 NVMe 인증 키 파일의 권한을 `0600`으로 변경하려 한다
- **AND** 기존 호스트 NQN은 유지한다

#### Scenario: 접속 정보 없이 훑는다

- **WHEN** 결과 포트에 `nvme=true`인 대상이 있고 `hostnqn`이 있다
- **THEN** `initiator`에 호스트 NQN을 넣고 `fc`에 포트를 담는다
- **AND** 접속 시도가 없으므로 접속 오류가 없다. 재검색 안내가 있다면 그 내용을 노드 `error`에 담는다

### Requirement: FC 다중 경로를 묶지 못해도 사용 가능한 풀은 유지한다

노드는 접속 정보를 두지 않은 공유 VG의 여러 FC 경로가 묶이지 않았으면 잠금 시작 전에 다중 경로 설정을 시도하고 실패해도 다른 준비 검사를 통과하면 `ready=true`와 까닭을 함께 기록해야 한다(SHALL).

#### Scenario: 풀의 두 경로가 따로 보인다

- **WHEN** 이 VG가 쓰는 FC LUN의 디스크 두 개에 `mpath-` 묶음이 없다
- **THEN** `multipathd` 준비를 시도하고 사용 중이 아니면 10초를 30회로 나눈 간격으로 묶임을 확인한다
- **AND** 다른 VG의 LUN 때문에 서비스를 켜지 않는다

#### Scenario: 서비스가 없다

- **WHEN** VG는 준비됐으나 `multipathd`가 설치되지 않았다
- **THEN** `error`에 끊길 때의 위험과 `not installed`가 남고 다음 확인에서 정상화되면 사라진다

### Requirement: 같은 포트와 대상에는 가장 나쁜 경로 상태를 쓴다

노드는 접속 정보 없는 공유 풀의 PV 아래 FC 장치를 `port`와 `target` 조합으로 묶어 가장 나쁜 상태를 풀의 `fc`에 기록해야 한다(SHALL).

#### Scenario: SCSI 상태가 다르다

- **WHEN** 같은 조합에 `running`과 `blocked` 디스크가 있다
- **THEN** `connecting`이고 추가로 `offline`이 있으면 `down`이다
- **AND** 같은 LUN의 디스크라도 VG에서 쓰는 장치에 묶이지 않은 경로는 `down`이다

#### Scenario: NVMe 컨트롤러가 여럿이다

- **WHEN** `transport=fc`인 `live`와 `connecting` 컨트롤러가 각기 다른 조합을 가지며 TCP 컨트롤러도 있다
- **THEN** `host_traddr`와 `traddr`에서 두 WWPN을 얻은 FC 경로 두 개만 각각 `live`와 `connecting`으로 남긴다

#### Scenario: 이전 경로 기록

- **WHEN** 다른 노드가 `fc-san`을 알리지 않는 동안 이미 경로를 기록한 풀을 확인한다
- **THEN** 이전 `fc`를 유지하며 iSCSI 접속을 지정한 새 풀에는 FC 경로를 기록하지 않는다

### Requirement: 커널에서 사라진 경로도 기억한다

드라이버는 현재 경로를 먼저 세고 수락하지 않은 이전 경로가 사라졌으면 양쪽 포트가 모두 온라인인 경우를 제외하고 `down`으로 남기되 최대 256개를 유지해야 한다(SHALL).

#### Scenario: FC 클래스 디렉터리 자체가 사라졌다

- **WHEN** `/sys/class/fc_host`가 없다
- **THEN** 빈 경로 목록을 반환한다. `pvs` 조회 실패 때 이전 경로를 유지하는 경우와 다르다

#### Scenario: 포트 교체와 LUN 회수

- **WHEN** 기존 대상이 사라지고 같은 호스트에 다른 대상이 생긴다
- **THEN** 기존 경로는 `down`으로 남고 새 경로도 기록한다
- **AND** 기존 양쪽 포트가 모두 `online`인데 해당 LUN 경로만 사라진 경우에는 남기지 않는다

#### Scenario: 기록이 많다

- **WHEN** 현재 경로 2개와 사라진 경로 265개가 있다
- **THEN** 현재 2개와 과거 254개가 남는다

### Requirement: 수락 요청은 관리자가 고른 풀과 경로로 제한한다

API는 `POST /san/volume-groups/{pool}/accept-paths`에서 루트 `cluster.admin`과 전 노드의 `fc-san`을 요구하며 iSCSI·NVMe 접속이 없는 공유 LVM 풀에서 요청 시점에 미수락이고 `live`가 아닌 경로만 골라야 한다(SHALL).

#### Scenario: 노드 식별자를 확인한다

- **WHEN** 명시한 노드 중 하나를 찾을 수 없다
- **THEN** 요청 전체가 404다. 같은 노드를 이름과 id로 두 번 명시해도 하나만 처리한다

#### Scenario: 대상과 권한

- **WHEN** 관리자가 디렉터리 풀이나 NVMe/TCP 풀을 지정한다
- **THEN** 400이다
- **AND** 권한이 없으면 403 `forbidden`, 옛 노드가 있으면 관리자의 요청도 409 `cluster_upgrading`이다

#### Scenario: 경로 일부만 선택했다

- **WHEN** `nodes`로 한 노드를 고르고 `paths`에 `live`와 `down`인 두 쌍을 보낸다
- **THEN** 그 노드의 `down`인 `port`·`target` 쌍만 넘기고 두 이름 중 하나라도 다르면 제외한다

#### Scenario: 모든 경로를 요청한다

- **WHEN** `{}`로 요청한다
- **THEN** 위트니스를 제외하고 이름순으로 대상 경로가 있는 노드만 처리한다
- **AND** 해당 경로가 하나도 없으면 200과 `{"nodes":[]}`다

### Requirement: 수락할 때 다른 LUN이 쓰는 경로를 보호한다

노드는 요청에 포함된 끊긴 경로를 다시 확인할 때 같은 포트·대상으로 살아 있는 LUN이 하나라도 보이면 수락 표시를 남기지 않아야 한다(SHALL).

#### Scenario: 같은 경로에 LUN이 둘이다

- **WHEN** 한 LUN은 `offline`이고 다른 하나는 `running`이다
- **THEN** 종합 상태는 `down`이지만 `accepted`가 참이 되지 않는다
- **AND** 둘 다 `offline`이 되면 수락할 수 있다

#### Scenario: 수락한 경로가 바뀌었다

- **WHEN** 수락한 `connecting` 경로가 살아난다
- **THEN** `live`가 되고 `accepted`가 지워져 다시 끊기면 경보 대상이 된다
- **AND** 수락한 채 커널에서 사라지면 이전 경로로 복원하지 않는다

### Requirement: 노드의 수락 결과는 풀 상태를 쓴 뒤 돌려준다

노드는 이미 진행 중인 확인이 끝난 뒤 새 확인에 요청을 반영하고 결과를 수집할 때 응답 통로가 닫혔으면 수락 표시를 되돌려야 한다(SHALL).

#### Scenario: 수락 취소 때 빠진 경로를 되살린다

- **WHEN** 결과를 취소하며 기존 목록에 없는 경로를 복원한다
- **THEN** 해당 항목을 다시 넣는다. 이 단계는 드라이버의 256개 제한을 다시 적용하지 않는다

#### Scenario: 늦은 풀 확인 도중에 도착했다

- **WHEN** 기존 확인이 끝나기 전에 수락을 요청한다
- **THEN** 기존 확인이 끝나면 다음 확인을 깨우고 새 상태를 쓴 뒤 결과를 보낸다

#### Scenario: 호출자가 기다리기를 중단했다

- **WHEN** 새 확인이 끝난 결과를 수집할 때 응답 통로가 닫혀 있다
- **THEN** 수락 표시를 없애고 이미 사라진 경로면 `down`으로 되살린다
- **AND** 노드 내부 요청을 보낸 뒤 결과 대기는 50초, API의 로컬 호출과 원격 RPC 한도는 각각 60초다

### Requirement: 일부 노드가 실패해도 노드마다 결과를 알린다

API는 수락을 노드마다 병렬로 요청하고 일부 또는 전부를 처리하지 못해도 200으로 각 노드의 `paths`와 오류를 돌려줘야 한다(SHALL).

#### Scenario: 세 경로 중 둘만 수락했다

- **WHEN** 노드가 세 경로 중 두 쌍을 돌려준다
- **THEN** 그 두 쌍과 `1 of 3 lost paths are still in use by the pool`을 반환한다

#### Scenario: 다른 노드에 닿지 못했다

- **WHEN** 대상에 통신할 수 없는 노드가 있다
- **THEN** 그 노드의 `paths`는 빈 목록이고 `error`가 있으며 성공한 노드의 결과도 남는다

### Requirement: 감사에는 요청한 경로 수를 먼저 적는다

API는 수락을 요청한 경로와 노드의 총수를 감사 설명에 먼저 적고 노드별 수와 경로를 길이 한도 안에서 차례로 추가해야 한다(SHALL).

#### Scenario: 경로가 많다

- **WHEN** 풀 `fc`에서 `a`에 40개, `b`에 2개를 요청한다
- **THEN** 설명은 `san accept paths fc (42 on 2 nodes): a=40 b=2`로 시작하고 다음 조각을 붙여 280바이트가 넘으면 ` …`로 끝낸다
- **AND** 노드는 확인에서 수락 처리한 경로를 하나씩 로그에 남긴다

### Requirement: 포트 경보는 연결된 적이 있는 포트만 센다

리더는 `node_fc_port_down`을 평가할 때 노드 조건에 맞고 유지보수 중이 아닌 노드에서 이전에 연결된 포트가 온라인이 아니면 노드 단위로 알려야 한다(SHALL).

#### Scenario: 조합 규칙에 포트 조건이 든다

- **WHEN** 트리의 잎 하나가 FC 포트 단절 조건이다
- **THEN** 단일 조건과 같이 `fc-san` 기능을 검사한다

#### Scenario: 링크가 끊겼다가 돌아왔다

- **WHEN** 이전에 온라인이던 포트 하나와 처음부터 비어 있던 포트 하나가 `linkdown`이다
- **THEN** 앞 포트의 WWPN만 경보에 나오고 `online`으로 돌아오면 해소 대기를 시작한다

#### Scenario: 기본 규칙과 혼합 버전

- **WHEN** `fc-san`을 알리지 않은 노드가 있다
- **THEN** `default-node-fc-port-down` 설치를 보류하고 해당 단일 조건 규칙 저장을 409로 거절한다
- **AND** 기본 규칙은 `warning`, `for_secs=60`이고 트리의 잎도 같은 포트 판정을 사용한다

### Requirement: 포트별 링크와 오류 누적값을 노출한다

노드는 `node`와 `wwpn`별로 `orbivisor_node_fc_port_up`과 읽을 수 있는 `orbivisor_node_fc_link_failures_total`, `orbivisor_node_fc_crc_errors_total`, `orbivisor_node_fc_signal_losses_total`만 노출해야 한다(SHALL).

#### Scenario: 드라이버가 일부 수를 세지 않는다

- **WHEN** `link_failure_count`가 `0x1f`, `invalid_crc_count`가 `0xffffffffffffffff`이고 신호 손실 수가 없다
- **THEN** 링크 실패 수는 31이고 CRC·신호 손실 표본은 생략한다
- **AND** 링크가 온라인이면 1이고 아니면 0이다

#### Scenario: 포트가 없다

- **WHEN** 포트가 없거나 별도 지표 읽기가 3초 내에 끝나지 않는다
- **THEN** FC 지표 줄을 내지 않는다

### Requirement: CLI는 노드 상태에서 포트를 읽고 검색 결과에는 WWPN을 보인다

CLI는 `san ports`로 노드 상태의 포트별 WWPN·상태·속도·대상 수를 보이고 `san scan`에서는 한 노드의 WWPN을 한 칸에 모아야 한다(SHALL).

#### Scenario: 보고한 포트가 없다

- **WHEN** 일반 표를 요청하고 모든 노드의 포트가 비었다
- **THEN** `no node reports an FC port`를 표시한다

#### Scenario: 대상 목록이 잘렸다

- **WHEN** `san ports --node n1`에서 대상 둘 중 하나만 온라인이고 `truncated=true`다
- **THEN** `TARGETS`는 `1/2+`다
- **AND** 지정하면 각 노드를 조회하고 생략하면 `/nodes`를 조회하며 JSON 출력은 `node`와 `ports`의 배열이다

#### Scenario: 포트가 여럿이다

- **WHEN** 검색 결과에서 한 노드의 포트가 두 개다
- **THEN** `WWPN`에 쉼표로 구분해 담고 `INITIATOR`도 함께 표시한다

### Requirement: CLI는 수락 오류가 있으면 결과를 출력한 뒤 실패한다

CLI는 `san accept-paths`에서 선택한 노드만 요청 본문에 담고 응답의 수락 경로와 오류를 노드별로 출력하며 노드 오류가 있으면 실패로 끝내야 한다(SHALL).

#### Scenario: 수락할 경로가 없다

- **WHEN** `san1` 풀에서 노드별 결과가 비어 있다
- **THEN** 일반 표 대신 `no lost FC path to pool san1`을 표시한다

#### Scenario: 일부만 성공했다

- **WHEN** `san accept-paths fc`에서 `n1`이 두 경로를 수락하고 `n2`는 오프라인이다
- **THEN** `n1`에 두 `port>target` 쌍을 쉼표로 잇고 `n2`에 `the node is offline`을 표시한다
- **AND** JSON 출력에서도 하나라도 오류가 있으면 `some nodes did not accept their lost paths`로 실패한다

### Requirement: 웹은 포트와 LUN의 가시성을 나누어 안내한다

웹은 접속 정보 없는 검색에서 FC 포트가 있으면 노드별 WWPN을 복사하게 하고 온라인 포트가 있는 노드의 대상과 FC LUN을 비교해 조닝 또는 호스트 매핑 확인을 안내해야 한다(SHALL).

#### Scenario: 일부 대상만 보였다

- **WHEN** 대상 목록이 잘린 포트가 하나 이상 있다
- **THEN** 그 노드의 `missing`은 비어 있다. 본 대상이 있으면 LUN 미노출 시 매핑 확인 안내가 나올 수 있다

#### Scenario: 일부 노드에서 LUN이 없다

- **WHEN** `a`는 두 대상을 모두 보지만 해당 FC LUN이 없고 `b`는 두 번째 대상도 보지 못한다
- **THEN** `a`에는 매핑 확인, `b`에는 빠진 대상의 WWPN과 조닝 확인을 표시한다
- **AND** `lost`는 보이는 대상에서 제외하고 `blocked`는 포함한다

#### Scenario: 포트 복사와 노드 상세

- **WHEN** `node-a`의 포트 둘과 호스트 NQN을 조회한다
- **THEN** 검색에서 NQN과 WWPN을 함께 보이며 전체 복사는 `노드 이름 WWPN`을 줄마다 넣는다
- **AND** 노드 상세는 온라인 대상 수와 전체 수, 링크 상태와 포트별 복사를 제공한다

### Requirement: 웹은 확인 창에 담은 경로만 수락 요청에 넣는다

웹은 풀 서랍에서 수락한 경로를 전체 수에서 빼고 관리자에게 미수락 단절 경로가 있는 노드별로 확인 창을 제공해야 한다(SHALL).

#### Scenario: 한 경로는 이미 수락했다

- **WHEN** `live` 하나, 수락한 `down` 하나, 수락하지 않은 `down` 하나가 있다
- **THEN** `1/2`를 보이고 확인 창에는 마지막 쌍만 담는다
- **AND** 제출 시 해당 노드 id와 창을 열 때 담은 `port`·`target`만 보낸다

#### Scenario: 수락에 실패했다

- **WHEN** 해당 노드의 `error`가 `timed out`이다
- **THEN** 오류와 함께 창이 열려 있고 성공하면 닫힌다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 유효한 포트와 대상만 WWPN 순으로 보고한다 | `crates/orbivisor-types/src/san.rs::wwn` `crates/orbivisor-driver/src/fc.rs::all_ports` `crates/orbivisor-driver/src/fc.rs::target` `crates/orbivisor-driver/src/fc.rs::fc_ports` `crates/orbivisor-types/src/node.rs::MAX_FC_PORTS` `crates/orbivisor-types/src/node.rs::MAX_FC_TARGETS` | `crates/orbivisor-types/src/san.rs::only_a_wwn_becomes_a_wwn` `crates/orbivisor-driver/src/fc.rs::ports_and_their_targets_are_read` `crates/orbivisor-driver/src/fc.rs::too_many_targets_are_cut_and_said_so` | 시험 (실기 미확인) |
| 노드 상태에는 포트의 이전 연결 여부를 남긴다 | `crates/orbivisord/src/hardware/mod.rs::ready` `crates/orbivisord/src/pools.rs::san_state` `crates/orbivisord/src/pools.rs::SAN_EVERY` `crates/orbivisor-types/src/node.rs::FC_SAN` `crates/orbivisor-types/src/node.rs::is_lost` | `crates/orbivisord/src/pools.rs::fc_ports_are_written_once_every_node_knows_them` | 시험 (실기 미확인) |
| 검색은 FC 호스트와 기존 SAN 장치를 다시 읽는다 | `crates/orbivisor-driver/src/luns.rs::rescan` `crates/orbivisor-driver/src/fc.rs::pokes` `crates/orbivisor-driver/src/fc.rs::rescan_within` `crates/orbivisor-driver/src/fc.rs::SCAN_WAIT` | `crates/orbivisor-driver/src/fc.rs::only_fc_hosts_are_rescanned` `crates/orbivisor-driver/src/fc.rs::san_disks_read_their_size_again` `crates/orbivisor-driver/src/fc.rs::a_stuck_host_is_left_and_not_written_again` | 시험 (실기 미확인) |
| NVMe 대상이 보이면 호스트 이름을 준비하고 검색을 요청한다 | `crates/orbivisor-driver/src/fc.rs::connect_nvme` `crates/orbivisor-driver/src/nvme.rs::host_identity` `crates/orbivisor-driver/src/nvme.rs::host_nqn` `crates/orbivisor-driver/src/nvme.rs::hide_secrets` `crates/orbivisord/src/pools.rs::scan` | `crates/orbivisor-driver/src/fc.rs::nvme_targets_need_nvme_cli` | 시험 (실기 미확인) |
| FC 다중 경로를 묶지 못해도 사용 가능한 풀은 유지한다 | `crates/orbivisord/src/pools.rs::bundle_fc` `crates/orbivisord/src/pools.rs::lvm_shared_check` `crates/orbivisor-driver/src/san.rs::bundle_fc` `crates/orbivisor-driver/src/fc.rs::unbundled` `crates/orbivisor-driver/src/fc.rs::held` | `crates/orbivisor-driver/src/san.rs::loose_fc_paths_of_the_vg_turn_multipathd_on` `crates/orbivisord/src/pools.rs::fc_pools_show_their_paths_and_why_they_are_not_combined` | 시험 (실기 미확인) |
| 같은 포트와 대상에는 가장 나쁜 경로 상태를 쓴다 | `crates/orbivisord/src/pools.rs::fc_paths` `crates/orbivisord/src/pools.rs::lvm_shared_check` `crates/orbivisor-driver/src/san.rs::fc_paths` `crates/orbivisor-driver/src/hostcheck.rs::pv_disks` `crates/orbivisor-driver/src/fc.rs::disk_paths` `crates/orbivisor-driver/src/fc.rs::fc_paths` | `crates/orbivisor-driver/src/fc.rs::a_path_that_vanished_with_its_port_stays_down` `crates/orbivisor-driver/src/fc.rs::a_loose_path_does_not_count` `crates/orbivisor-driver/src/fc.rs::nvme_controllers_are_paths` `crates/orbivisord/src/pools.rs::fc_pools_show_their_paths_and_why_they_are_not_combined` | 시험 (실기 미확인) |
| 커널에서 사라진 경로도 기억한다 | `crates/orbivisor-driver/src/fc.rs::fc_paths` `crates/orbivisor-types/src/node.rs::MAX_FC_PATHS` `crates/orbivisord/src/pools.rs::SystemMount::fc_paths` | `crates/orbivisor-driver/src/fc.rs::a_path_that_vanished_with_its_port_stays_down` `crates/orbivisor-driver/src/fc.rs::remembered_paths_are_capped` | 시험 (실기 미확인) |
| 수락 요청은 관리자가 고른 풀과 경로로 제한한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/san.rs::accept_paths` `crates/orbivisor-api/src/san.rs::storage_nodes` `crates/orbivisor-types/src/node.rs::is_missing` `crates/orbivisor-types/src/storage.rs::pool_state_on` `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-api/tests/san.rs::lost_paths_are_accepted_on_the_nodes_that_lost_them` | 시험 |
| 수락할 때 다른 LUN이 쓰는 경로를 보호한다 | `crates/orbivisord/src/pools.rs::accept_lost` `crates/orbivisord/src/pools.rs::tick` `crates/orbivisor-driver/src/fc.rs::fc_paths` | `crates/orbivisor-driver/src/fc.rs::a_path_another_lun_uses_is_not_accepted` `crates/orbivisor-driver/src/fc.rs::a_path_that_vanished_with_its_port_stays_down` `crates/orbivisord/src/pools.rs::lost_fc_paths_are_accepted_when_asked` | 시험 (실기 미확인) |
| 노드의 수락 결과는 풀 상태를 쓴 뒤 돌려준다 | `crates/orbivisord/src/pools.rs::accept_paths` `crates/orbivisord/src/pools.rs::accept_lost` `crates/orbivisord/src/pools.rs::tick` `crates/orbivisord/src/pools.rs::lose_again` `crates/orbivisord/src/pools.rs::ACCEPT_WAIT` `crates/orbivisor-api/src/san.rs::accept_on` `crates/orbivisor-peer/src/client.rs::san_accept_paths` | `crates/orbivisord/src/pools.rs::lost_fc_paths_are_accepted_when_asked` | 시험 |
| 일부 노드가 실패해도 노드마다 결과를 알린다 | `crates/orbivisor-api/src/san.rs::accept_paths` `crates/orbivisor-api/src/san.rs::accept_on` | `crates/orbivisor-api/tests/san.rs::lost_paths_are_accepted_on_the_nodes_that_lost_them` | 시험 |
| 감사에는 요청한 경로 수를 먼저 적는다 | `crates/orbivisor-api/src/san.rs::accept_detail` `crates/orbivisor-api/src/san.rs::accept_paths` `crates/orbivisord/src/pools.rs::tick` | `crates/orbivisor-api/src/san.rs::the_audit_line_of_accepted_paths_stays_short` | 시험 |
| 포트 경보는 연결된 적이 있는 포트만 센다 | `crates/orbivisor-api/src/alerts/engine.rs::fc_port_findings` `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` `crates/orbivisor-api/src/alerts/trees.rs::leader_leaf` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-types/src/alert.rs::default_safety_rules` `crates/orbivisor-types/src/node.rs::is_lost` `crates/orbivisor-types/src/alert.rs::is_fc` | `crates/orbivisor-api/tests/alerts.rs::a_lost_fc_link_raises_node_fc_port_down` `crates/orbivisor-types/src/alert.rs::fc_port_condition` | 시험 |
| 포트별 링크와 오류 누적값을 노출한다 | `crates/orbivisor-api/src/prometheus.rs::fc_families` `crates/orbivisor-driver/src/fc.rs::fc_counters` `crates/orbivisor-driver/src/fc.rs::counters` `crates/orbivisor-driver/src/san.rs::fc_counters` | `crates/orbivisor-api/src/prometheus.rs::renders_fc_port_lines` `crates/orbivisor-driver/src/fc.rs::counters_the_driver_does_not_keep_are_absent` | 시험 (실기 미확인) |
| CLI는 노드 상태에서 포트를 읽고 검색 결과에는 WWPN을 보인다 | `crates/orbivisorctl/src/san.rs::san` `crates/orbivisorctl/src/san.rs::write_ports` `crates/orbivisorctl/src/san.rs::write_scan` | `crates/orbivisorctl/src/san.rs::ports_are_listed_per_node` `crates/orbivisorctl/src/san.rs::the_scan_names_what_is_on_each_lun_and_why_a_node_failed` | 시험 |
| CLI는 수락 오류가 있으면 결과를 출력한 뒤 실패한다 | `crates/orbivisorctl/src/san.rs::san` `crates/orbivisorctl/src/san.rs::write_accepted` | `crates/orbivisorctl/src/san.rs::accepted_paths_are_listed_per_node` | 시험 |
| 웹은 포트와 LUN의 가시성을 나누어 안내한다 | `web/src/storage/fc.ts::fcGaps` `web/src/storage/fc.ts::wwpnList` `web/src/storage/create/SanLunFinder.tsx::SanLunFinder` `web/src/storage/create/SanLunFinder.tsx::NodeWwpns` `web/src/storage/create/SanLunFinder.tsx::LunRow` `web/src/storage/NodeFcSection.tsx::NodeFcSection` | `web/src/storage/fc.test.tsx` | 시험 |
| 웹은 확인 창에 담은 경로만 수락 요청에 넣는다 | `web/src/storage/SanParts.tsx::SanNodeFacts` `web/src/storage/SanParts.tsx::AcceptPaths` | `web/src/storage/fc.test.tsx` | 시험 |

## 확인 메모

- **계보** — `docs/superpowers/specs/2026-12-29-plan189-fc-san-design.md` §3–§8에서 FC 검색·경로·경보를 추가했다. 이후 계획 189의 경로 수락은 `docs/guide/storage.md` FC SAN 절과 코드에서 확인했다.
- **문서와 코드의 차이** — 설계 §3은 포트와 대상 한도를 넘으면 잘랐다고 알린다. `truncated`는 포트별 대상이 64개를 넘었을 때만 기록한다. 호스트 포트 16개를 넘긴 사실은 별도로 표시하지 않는다(`D-1450`).
- **시험이 없는 시나리오** — 호스트 포트 한도·60초 재사용, 20초 공통 기한과 udev 대기, 검색의 NQN·오류 우선순위, 풀 준비의 10초 분할 대기, 수락 권한·기능·위트니스·노드 순서·실제 기한·로그와 저장 순서, 유지보수·혼합 버전·트리·노드 필터, 지표 3초 한도, CLI 조회·JSON·실패 종료, 웹의 `blocked` 처리와 권한·창을 연 뒤 추가 단절은 코드로 확인했다.
- **실기 확인** — `U-170`. 안내서의 커널 루프 실험은 Rocky 10.3 `nvme-fcloop`의 자동 연결과 두 경로의 단절·복귀에 한정된다. 실제 FC HBA·스위치·배열은 미확인이다.
- **다루지 않는 것** — 검색 API와 `pool_path_down`은 `san-connect`, VG 확장은 `san-grow`, 풀 준비는 `shared-lvm`, 경보 수명은 `alerts`, HA 경로 검사는 `ha-checks`다.
- **남은 의문**
  - `Q-2004` 결함 의심 — 수락 후보에 먼저 `accepted=true`를 붙인다. `pvs` 실패나 sysfs 읽기 시간 초과로 이전 경로를 그대로 돌려주면 다른 LUN이 쓰는지 새로 확인하지 못해도 수락으로 보고할 수 있다. `crates/orbivisord/src/pools.rs::accept_lost`, `crates/orbivisord/src/pools.rs::fc_paths`, `crates/orbivisor-driver/src/san.rs::fc_paths`, `crates/orbivisord/src/pools.rs::tick`. 모의 재조회가 이전 값을 반환할 때만 수락 한 건이 저장됐다. 실제 장치 조회 오류는 미검증이다.
  - `Q-2005` 결함 의심 — 응답 통로 닫힘 검사는 풀 결과 수집 시점에 하고 이후 SAN 상태 수집·저장을 기다린다. 그 사이 50초 한도가 지나면 호출자에게는 시간 초과가 보여도 수락은 저장될 수 있다. `crates/orbivisord/src/pools.rs::tick`, `crates/orbivisord/src/pools.rs::accept_paths`. SAN 상태 조회 중 모의 대기 시간 만료 뒤에도 수락 상태가 저장됐다. 실시간 50초 지연은 미검증이다.

- **추가 대조** — 빈 CLI 표는 출력 시험, 조회 실패·노드 중복·조합 조건·수락 취소·대상 잘림은 코드로 확인했다. FC 클래스가 없는 환경에서 빈 목록 반환(`Q-2006`), 모의 노드에서 수락 취소 후 257개 저장(`Q-2007`), 잘린 대상 목록의 웹 안내(`Q-2008`)를 확인했다. 실제 HBA 제거와 경보 영향(`D-1461`)은 미확인이다.
- **후속 시험** — [`Q-2004~Q-2008` 검증 결과](../../reviews/73ce2e6f/README.md#q-2004) · `73ce2e6f`.
