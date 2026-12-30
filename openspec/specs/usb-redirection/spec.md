# usb-redirection

> 기준 main `a4202cbb` (2026-12-30) · 도메인 compute · 계보 계획 187 · 안내서 `docs/guide/vms.md#usb-장치`

## Purpose

운영자는 노드에 꽂힌 USB 장치를 골라 같은 클러스터의 VM에 붙이거나 뗀다. VM을 실행하는 노드와 장치가 꽂힌 노드가 달라도 연결할 수 있다. VM을 켠 뒤에는 에이전트가 연결 상태를 보고하며 라이브 마이그레이션 때는 중계가 대상 VM으로 연결을 넘긴다.

## Requirements

### Requirement: 노드의 장치 목록

Linux 노드는 5초 간격으로 sysfs에서 허브를 제외한 장치를 찾아 `usb-redirect` 미지원 목록에 자기 외 노드가 없고 목록이 달라졌을 때 `NodeStatus.usb`를 갱신해야 한다(SHALL).

#### Scenario: 포트 정렬과 표시할 글자

- **WHEN** 장치 종류가 `09`인 허브 한 대 외에 제조사·제품 번호가 유효한 장치가 65개 있다
- **THEN** 허브를 빼고 버스와 포트의 각 번호를 숫자로 정렬해 앞 64개를 알린다. `1-2`는 `1-10`보다 앞선다
- **AND** 제조사·제품명·일련번호에서 제어 문자와 양끝 공백을 없애고 최대 64글자로 자른 뒤 끝 공백을 지운다. 빈 값은 생략한다

#### Scenario: 종류를 다시 판단하지 못했다

- **WHEN** 포트·제조사 번호·제품 번호·일련번호가 같은 장치의 종류가 `network`에서 `other`로 바뀐다
- **THEN** 앞서 알린 `network`를 유지한다. 다른 차이도 없으면 쓰지 않는다

#### Scenario: 마지막 장치를 뺐다

- **WHEN** 다른 노드에 기능이 빠져 있지 않고 롤백으로 이 기능을 제한하지도 않으며 이번 목록이 비었다
- **THEN** 이전 장치 기록을 지운다. 노드 상태와 VM 스펙·상태의 빈 USB 배열은 직렬화할 때 생략한다

#### Scenario: 잘못된 식별자와 속도

- **WHEN** 포트나 장치 번호를 해석할 수 없거나 속도를 읽지 못한다
- **THEN** 잘못된 포트나 번호의 장치는 제외한다. 속도에는 64글자 제한을 적용하고 비면 빈 문자열을 쓴다

#### Scenario: 여러 종류를 한 장치가 제공한다

- **WHEN** 저장 장치와 입력 장치 기능이 함께 있다
- **THEN** 종류는 storage, network, serial, smart_card, video, audio, printer, input, other 순에서 처음 맞는 것으로 정한다. 차단 사유는 따로 판단한다

#### Scenario: 여러 노드가 롤백 중이다

- **WHEN** 모든 노드가 기능을 알리지만 롤백 대상은 지원하지 않는다
- **THEN** 미지원 목록에 다른 노드도 포함되어 목록 갱신을 미룬다

### Requirement: 노드가 사용하는 장치의 차단 사유

노드는 장치를 VM에 줄 수 없는 이유를 디스크, 네트워크, 콘솔 순으로 판단해 첫 사유를 `blocked`에 표시해야 한다(SHALL).

#### Scenario: 사용 중인 디스크와 파티션

- **WHEN** 디스크나 파티션에 마운트·스왑·상위 블록 장치가 있거나 udev의 파일 시스템 유형이 `LVM2_member`, `linux_raid_member`, `zfs_member`, `ceph_bluestore` 중 하나다
- **THEN** `disk`다. 쓰지 않는 ext4 파티션만으로는 차단하지 않는다

#### Scenario: 네트워크에 연결한 어댑터

- **WHEN** 인터페이스가 IPv4 경로 표에 있거나 링크 로컬 이외의 IPv6 주소가 있거나 `master` 또는 `upper_`로 시작하는 상위 장치 항목이 있다
- **THEN** `network`다. IPv6 범위 `20`인 주소만 있으면 이 사유로 차단하지 않는다

#### Scenario: 부트 키보드와 마우스

- **WHEN** 인터페이스 종류·하위 종류·프로토콜이 `03/01/01` 또는 `03/01/02`다
- **THEN** `console`이다. 스마트카드 종류 `0b`를 함께 갖추면 이 사유를 적용하지 않는다

### Requirement: 장치 노드와 실행 노드의 프로그램

패키지는 USB 지원 프로그램을 권장 항목으로 두고 노드는 실제로 필요한 프로그램이 없을 때 해당 장치나 연결에 이유를 표시해야 한다(SHALL).

#### Scenario: 장치 노드에 여는 프로그램이 없다

- **WHEN** RPM의 `usbredir-tools` 또는 DEB의 `usbredirect`가 제공하는 `/usr/bin/usbredirect` 경로가 없다
- **THEN** 장치는 목록에 남되 다른 차단 사유가 없는 장치에 `unsupported`를 쓴다. 빌드의 기능 목록에는 `usb-redirect`가 남는다

#### Scenario: 실행 노드의 QEMU가 장치 모델을 모른다

- **WHEN** RPM 권장 항목인 `qemu-kvm-device-usb-redirect`가 없어 `device_add`가 장치 모델 이름 오류를 돌려준다
- **THEN** VM의 연결 사유가 `the QEMU of the node cannot connect USB devices`가 된다. 버스를 찾지 못한 오류는 원래 사유를 유지한다

### Requirement: USB 기능을 모르는 노드가 있는 동안의 쓰기

API는 위트니스를 포함한 노드 중 하나라도 `usb-redirect`를 알리지 않거나 진행 중인 롤백에서 이 기능을 제한하면 USB 기능을 요구하는 쓰기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 기존 연결의 일부만 뗀다

- **WHEN** `PUT /vms/{key}`로 장치 둘 중 하나만 지워 `spec.usb`가 비지 않는다
- **THEN** 새로 붙이는 장치가 없어도 기능을 검사한다. 마지막 장치까지 지우면 USB 기능 검사를 건너뛴다

#### Scenario: 권한과 경보 설정

- **WHEN** 사용자 정의 역할을 만들거나 수정할 때 또는 토큰 범위를 지정할 때 `usb.use`를 넣거나, 경보 규칙에 `usb_disconnected`를 넣는다
- **THEN** 기능이 빠져 있으면 409다. 경보 조건 트리의 잎 하나에만 쓰여도 검사한다

### Requirement: 장치 참조와 식별

VM은 장치 노드 UUID와 제조사·제품 번호에 일련번호나 포트 중 하나를 더해 그 노드의 장치 하나를 가리켜야 한다(SHALL).

#### Scenario: 형식을 검사한다

- **WHEN** 장치 참조의 형식을 검사한다
- **THEN** `vendor_id`와 `product_id`는 각각 소문자 16진수 네 자리다. `serial`은 제어 문자·양끝 공백이 없는 1~64글자다
- **AND** `port`는 `1-2.3`처럼 버스 번호와 1~7단계 포트 번호로 구성하며 각 숫자는 1~3자리다. 두 필드를 모두 주거나 모두 생략하면 형식 검사를 통과하지 못한다. 새 장치는 VM 스펙 형식 검사보다 먼저 첨부 검사를 받으므로 장치가 일치하지 않으면 409 `usb_not_found`가 먼저 나올 수 있다

#### Scenario: 일련번호의 유일성이 바뀐다

- **WHEN** CLI나 웹에서 `0529:0001` 장치를 고른다
- **THEN** 같은 노드의 그 모델에서 유일한 일련번호가 있으면 `serial`을, 없거나 중복이면 `port`를 쓴다
- **AND** 일련번호로 정한 장치는 포트가 바뀌어도 찾지만 나중에 같은 일련번호가 둘이 되면 선택하지 않는다. 포트로 정한 자리에는 다른 모델을 꽂아도 일치하지 않는다

#### Scenario: 모르는 참조 필드

- **WHEN** 장치 참조에 허용하지 않는 칸을 넣어 생성 또는 사전 검사를 요청한다
- **THEN** 요청을 해석할 때 400 `invalid_request`로 거절한다

### Requirement: VM의 USB 자리 수

VM 스펙은 중복된 참조를 금지하고 기본 두 자리에서 켤 때 USB로 다는 매체 수를 뺀 만큼만 장치를 받아야 한다(SHALL).

#### Scenario: 보통 VM과 Windows on Arm

- **WHEN** 일반 VM에 서로 다른 장치 세 개를 넣거나 같은 참조를 두 번 넣어 목록 검증에 이른다
- **THEN** 각각 `TooMany(2)`, `Twice`로 실패한다. VM 스펙 검증 오류는 400 `invalid_request`다
- **AND** `machine=virt`이고 `guest_os=windows`이면 CD-ROM마다 한 자리, cloud-init과 `guest_agent.install=true`도 각각 한 자리를 차감한다. 남은 자리가 0이어도 빈 목록은 허용한다

### Requirement: 새 장치를 붙일 권한

API는 VM 만들기나 수정 권한 외에 새로 추가한 참조에 대해서만 VM 폴더의 `usb.use`와 장치 노드의 `system.read`를 확인해야 한다(SHALL).

#### Scenario: 운영자가 붙이거나 뗀다

- **WHEN** 내장 `operator`가 `vm.create`로 `POST /vms`를 호출하면서 장치를 지정한다
- **THEN** 403 `forbidden`이다. 내장 역할 중 `admin`만 `usb.use`를 갖는다
- **AND** 기존 VM에서 `vm.config`로 마지막 장치를 떼면 200이다. 순서만 바꾸는 경우에도 추가 권한 검사를 하지 않는다

#### Scenario: 볼 수 없는 장치 노드

- **WHEN** 폴더의 `usb.use`는 있지만 장치 노드를 볼 수 없다
- **THEN** 노드가 없을 때와 같은 400 `invalid_request`로 답한다

### Requirement: 새 장치의 확인과 미리 보기

API는 새로 붙이는 장치마다 노드의 보고에서 한 장치만 일치하고 차단 사유가 없는지 검사해야 한다(SHALL).

#### Scenario: 장치가 없거나 쓸 수 없다

- **WHEN** 노드에 없는 포트 `1-7`이나 여러 장치에 맞는 일련번호를 지정한다
- **THEN** 409 `usb_not_found`다. 일치한 장치에 `blocked`가 있으면 409 `usb_blocked`와 사유를 돌려준다
- **AND** `POST /vm-checks`에서 같은 첨부 문제를 발견하면 200 응답의 `problems`에 `at=usb`, 오류 코드와 메시지를 담는다

#### Scenario: 처음 붙인 뒤 뽑힌 장치

- **WHEN** 관리자가 장치 참조를 유지한 채 VM 메모리만 768 MiB로 수정한다
- **THEN** 장치가 현재 없어도 수정은 200이다. 실행 중 연결 상태는 에이전트가 별도로 판단한다

#### Scenario: 장치가 꽂힌 노드가 오프라인이다

- **WHEN** 저장된 원격 목록에는 장치가 있고 다른 검사를 통과한다
- **THEN** 오프라인이라는 이유만으로 새 참조를 거부하지 않는다. 연결이 없고 원격 노드가 오프라인이면 `missing`이다

### Requirement: 장치 중복 사용의 판정

API는 현재 장치 목록에서 기존 참조와 새 참조가 같은 장치 하나로 해석될 때 중복 사용을 거절하고 저장소는 템플릿을 제외한 VM에 대해 같은 USB 참조의 독점을 보장해야 한다(SHALL).

#### Scenario: 연결 뒤 같은 일련번호의 장치가 한 개 더 생긴다

- **WHEN** `1-2`에서 일련번호 `X`로 연결한 뒤 같은 모델의 `1-5`에도 `X`가 보고된다
- **THEN** 새 요청을 검사할 때 기존 일련번호 참조로는 한 장치를 고를 수 없다. 새 포트 참조의 독점 키는 기존 일련번호 키와 다르다

#### Scenario: 유일한 일련번호가 있는 빈 장치를 포트로 요청한다

- **WHEN** 장치는 차단되지 않았고 기존 점유와 요청 내 중복이 없지만 새 참조에 포트만 지정했다
- **THEN** `VmUsb::of`가 현재 목록에서 일련번호를 고를 수 있으면 409 `usb_by_serial`로 거절한다. 요청을 자동 변환하지 않는다
- **AND** 현재 목록에서 기존 참조가 그 장치 하나와 일치하면 이 검사보다 `usb_in_use`가 먼저다. 일련번호가 없거나 중복인 장치는 포트로 지정할 수 있다

#### Scenario: 일련번호와 포트로 같은 장치를 가리킨다

- **GIVEN** 노드의 `0529:0001` 장치가 포트 `1-1`에 있고 일련번호는 `A`다
- **WHEN** 기존 일반 VM의 일련번호 참조를 다른 VM이 포트로 추가하거나 한 VM이 두 방식으로 동시에 추가한다
- **THEN** 409 `usb_in_use`다. 먼저 쓴 VM이 꺼져 있어도 검사한다

#### Scenario: 저장소가 대조하는 값

- **WHEN** 템플릿이 아닌 VM의 독점 키를 만든다
- **THEN** `usb` 값은 `노드/0529:0001//A` 또는 `노드/0529:0001/1-1/` 꼴이다. 같은 키의 저장 충돌도 `usb_in_use`다. 템플릿은 이 키를 갖지 않는다

#### Scenario: 옮겨 꽂은 뒤 두 참조가 같은 장치에 맞는다

- **WHEN** 장치 노드가 연결을 열기 전에 `spec.power=running`인 VM들에서 같은 장치를 가리키는 자리를 여럿 찾는다
- **THEN** VM UUID·자리 번호 쌍이 가장 작은 요청을 우선하고 나머지는 `another VM uses this device`로 거절한다

### Requirement: USB와 함께 쓸 수 없는 VM 설정

API는 USB 참조가 남은 VM에 강화·기밀·시스템 컨테이너·무중단 이중화 설정을 함께 적용하지 않아야 한다(SHALL).

#### Scenario: 각 설정과 충돌한다

- **WHEN** 장치와 권한이 유효한 상태에서 다른 조건을 갖춘 VM에 해당 설정을 하나씩 적용해 호환성 검사에 이른다
- **THEN** 강화 VM은 400 `hardened_requires`의 `details.missing`에 `usb`를 담는다
- **AND** 기밀 VM은 400 `confidential_conflicts`, 컨테이너는 400 `container_conflicts`, 무중단 이중화는 409 `ft_conflict`의 `details.conflicts`에 `usb`를 담는다

### Requirement: USB 변경의 감사 기록

API는 VM 생성·수정에 성공해 USB 목록이 변하면 감사 설명에 변경 뒤의 목록을 순서대로 남겨야 한다(SHALL).

#### Scenario: 추가와 전체 삭제

- **WHEN** `web`을 일련번호 `A`인 장치와 함께 만든다
- **THEN** 생성 설명에 `vm.usb <노드 UUID>/0529:0001/A`가 들어간다. 장치 둘은 쉼표로 잇고 일련번호 대신 포트로 지정했다면 포트를 쓴다
- **AND** 모두 빼면 수정 설명에 `vm.usb none`을 쓰고 목록이 같으면 USB 설명을 덧붙이지 않는다

### Requirement: 배치 동점의 우선순위

스케줄러는 그룹 우선순위·벌점·부하 점수가 같은 후보들 중 VM의 USB 참조에 있는 노드를 남은 메모리보다 먼저 고려해야 한다(SHALL).

#### Scenario: 참조한 노드의 메모리가 더 적다

- **WHEN** 동점인 두 후보의 남은 메모리가 각각 8192 MiB와 2048 MiB이고 USB 참조는 둘째 노드에만 있다
- **THEN** 둘째 후보가 앞선다. 실제 연결 상태나 참조 수는 이 비교에 쓰지 않는다. 다른 노드도 후보가 될 수 있다

### Requirement: 실행 중 자리별 연결 상태

VM 노드의 에이전트는 자신에게 배정되어 실행 중이며 마이그레이션 중이 아닌 일반 VM의 USB 자리를 스펙 순서대로 맞추고 바뀐 상태를 기록해야 한다(SHALL).

#### Scenario: 연결 중 참조가 줄거나 순서가 달라진다

- **WHEN** 장치를 여는 사이 첫 참조가 빠져 다른 장치가 앞자리로 이동했다
- **THEN** 이전 목록으로 계산한 상태를 새 목록에 쓰지 않는다. 참조와 상태가 모두 비어도 중계 링크가 남은 실행 VM은 다음 조정 대상이다

#### Scenario: 앞자리 삭제 뒤 당겨진 장치를 연결할 수 없다

- **WHEN** 기존 연결이 새 참조와 맞지 않고 새 장치가 없거나 원격 노드가 끊겼거나 장치가 차단됐다
- **THEN** 남은 게스트 장치의 분리를 시도한다. 성공하면 새 참조의 `missing` 또는 `waiting`을 쓰고 게스트가 놓지 않았으면 `the guest has not released the device`와 `waiting`을 쓴다. 분리 호출 자체가 실패하면 해당 오류와 `waiting`을 남긴다
- **AND** 이미 연결된 로컬 장치는 같은 일련번호가 둘이 되더라도 일치하는 포트 중 해당 VM과 자리의 소유자가 확인되면 유지한다

#### Scenario: 장치가 없는 채로 켜졌다

- **WHEN** 기존 참조의 연결이 없고 장치 노드가 삭제됐거나 원격 노드가 오프라인이거나 일치하는 장치가 없다
- **THEN** 해당 `status.usb` 자리의 `state`는 `missing`이고 `reason`에 각 원인을 기록한다. 한 차례를 마치고 3초 뒤 다시 검사한다
- **AND** 장치가 차단됐거나 붙이기·연결에 실패하면 `waiting`과 원인을 기록한다. 붙인 뒤 연결에 실패하면 해당 장치를 다시 떼려고 한다

#### Scenario: 연결을 다시 확인한다

- **WHEN** QEMU에 자리가 있고 같은 노드 중계의 `owner`가 VM UUID와 자리 번호에 맞거나 원격 연결이 같은 참조로 살아 있다
- **THEN** 기존 연결을 유지하고 이유 없는 `connected`로 본다. 로컬 연결은 데몬을 다시 시작해도 중계에 물어 확인한다
- **AND** QEMU 자리 조회에 실패하면 그 VM의 상태를 바꾸지 않는다. 상태를 쓸 때는 VM을 다시 읽어 실행 노드와 단계, 순서까지 포함한 참조 목록을 비교하고 그때 읽은 revision을 사용한다

#### Scenario: 마지막 장치를 떼거나 VM을 끈다

- **WHEN** 스펙 자리 수보다 많은 장치가 QEMU에 남아 있다
- **THEN** 남는 자리를 떼고 게스트가 놓지 않은 자리는 `waiting`과 이유를 상태 끝에 덧붙인다. 작업자가 VM 종료 시 장치 기록을 정리할 때 USB 상태도 비운다
- **AND** 장치 노드는 켜기로 된 VM이 해당 포트를 가리키지 않고 중계 주인에 맞는 자리도 없으면 해당 중계를 정지한다

#### Scenario: 에이전트가 재시작한다

- **WHEN** 원격 장치의 기존 링크가 사라졌다
- **THEN** 로컬 중계의 소유자 정보만으로 원격 연결을 확정하지 않고 다음 조정에서 다시 잇는다

#### Scenario: 노드 조회 실패와 기록 없음

- **WHEN** 연결할 장치의 노드를 읽지 못한다
- **THEN** 오류면 원인과 함께 `waiting`이고 조회에 성공했지만 노드가 없으면 `missing`이다

### Requirement: QEMU의 실행 중 연결과 해제

드라이버는 VM의 각 USB 자리를 유닉스 소켓과 `usb-redir` 장치로 연결하고 교체·해제할 때 앞 장치와 문자 장치를 순서대로 지워야 한다(SHALL).

#### Scenario: 자리 0을 붙인다

- **WHEN** 자리 0에 앞 장치가 없거나 해제가 끝났다
- **THEN** VM 프로세스의 소켓 레이블을 적용해 소켓 쌍을 만들고 `getfd`, `chardev-add`, `device_add` 순으로 `usbr0c`와 `usbr0`을 연결한다. 버스는 `usb.0`, 자리 0과 1의 포트는 각각 4와 3이다. QEMU에는 소켓의 한쪽을 전달하고 반대쪽은 중계에 넘긴다
- **AND** 문자 장치 추가에 실패하면 전달한 fd를 닫으려 하고 장치 추가에 실패하면 문자 장치를 지우려 한다

#### Scenario: 같은 자리를 바꾼다

- **WHEN** QEMU에 앞 장치가 남았다
- **THEN** 장치 해제에 5초를 주고 게스트가 놓지 않으면 교체하지 않는다. 해제 뒤 `chardev-remove`에서 이미 없는 문자 장치는 성공으로 본다

### Requirement: 포트별 중계 유닛

장치 노드는 연결을 열 때 장치와 차단 여부를 다시 확인하고 그 포트와 현재 장치 번호에 맞는 중계 유닛을 사용해야 한다(SHALL).

#### Scenario: 포트는 같고 장치 번호가 달라졌다

- **WHEN** `1-2.3`의 중계가 보고한 번호와 현재 버스·장치 번호가 다르다
- **THEN** 앞 유닛을 정지하고 `opl-usb-1-2.3`을 시작한다. 번호가 같으면 재사용한다
- **AND** 새 제어 소켓 `/run/opl-usb-1-2.3/ctl`을 50 ms 간격으로 100회까지 확인한다. 끝내 보이지 않으면 정지를 요청하고 오류를 돌려준다

#### Scenario: 버스 1의 장치 23

- **WHEN** systemd에 `orbivisord usb-relay` 실행을 요청한다
- **THEN** `DynamicUser=yes`, `DevicePolicy=closed`, `DeviceAllow=/dev/bus/usb/001/023 rw`, `PrivateNetwork=yes`, 빈 `CapabilityBoundingSet`, `MemoryMax=256M`, `TasksMax=64`를 지정한다
- **AND** 같은 모델의 다른 장치 경로를 감추고 시작 전 장치 소유자를 실행 디렉터리에 맞추며 종료 뒤 `0:0`으로 복구하도록 지정한다. 자식 프로그램은 전용 네트워크의 `127.0.0.1:14187`을 쓴다

### Requirement: 중계 세션의 수명

중계는 일반 연결마다 장치를 새로 열고 VM 쪽 연결이 끝나면 자식 프로세스를 회수하며 장치 쪽 연결이 끝나면 중계를 종료해야 한다(SHALL).

#### Scenario: 첫 연결과 교체

- **WHEN** 제어 소켓에서 root 또는 중계와 같은 UID인 상대가 VM 쪽 소켓을 담은 `attach`를 `next=false`로 보낸다
- **THEN** 기존 세션이 있으면 끝내고 `usbredirect`를 실행해 연결을 시도한다. 연결 실패 시 5초가 지나지 않았으면 20ms 뒤 다시 시도한다. 5초는 개별 연결의 시간 제한이 아니다. 자식이 먼저 종료하면 여는 데 실패했다고 답한다
- **AND** 연결 중 `status`는 주인·대기 연결 유무·전달한 바이트 수·읽지 않은 데이터 유무·장치 번호를 돌려준다. 명령을 주고받는 제한은 15초다

#### Scenario: 양쪽의 종료

- **WHEN** 일반 VM 연결이 끊어진다
- **THEN** 자식에 종료 신호를 보내고 3초 안에 끝나지 않으면 강제 종료를 시도한다. 다음 일반 연결을 기다린다. 이때 대기용 `next=true`만 보내면 거절한다
- **AND** 장치 쪽의 읽기가 끝나면 제어 소켓을 지우고 중계를 끝낸다

### Requirement: 중계의 메시지 검사

중계는 QEMU에서 장치로 가는 usbredir 메시지의 형식과 등시성 전송 조건을 확인해 거절한 세션을 종료해야 한다(SHALL).

#### Scenario: 메시지가 나뉘어 온다

- **WHEN** 양쪽의 첫 `hello`와 QEMU가 장치에 보내는 후속 메시지를 한 바이트씩 받는다
- **THEN** 양쪽 모두 64비트 번호를 지원하면 후속 번호는 8바이트, 그 밖에는 4바이트로 읽는다. 첫 인사가 없거나 길이가 128 MiB에 1024바이트를 더한 상한을 넘으면 거절한다

#### Scenario: 등시성 스트림 요청

- **WHEN** 등시성 스트림 시작 요청을 판정한다
- **THEN** 본문 길이가 3이 아니거나 OUT 전송 수가 2 미만이면 세션을 끝낸다. IN 전송 수 1은 이 조건에 걸리지 않는다

### Requirement: 노드 사이의 USB 연결

장치 노드는 노드 인증서로 확인한 현재 멤버와 자기 VM 기록을 대조해 해당 VM의 실행 노드 또는 마이그레이션 대상에만 USB 흐름을 열어야 한다(SHALL).

#### Scenario: 장치를 요청한 노드

- **WHEN** 다른 노드가 `UsbOpen`을 보낸다
- **THEN** 노드 기록이 없거나 위트니스이거나 멤버가 아니면 거절한다. VM의 `spec.power`는 `running`이어야 하고 지정한 자리의 장치 노드는 수신 노드여야 한다
- **AND** 일반 열기와 `UsbSwitch`는 `spec.node`, `next=true` 열기는 `status.migration.node`와 호출자가 맞아야 한다. VM 기록 대조에 실패하면 `FailedPrecondition`이다

#### Scenario: 원격 흐름과 시간 제한

- **WHEN** VM 노드가 장치 노드에 연결을 요청한다
- **THEN** 별도 USB 채널의 양방향 스트림을 사용한다. 스트림 창은 1 MiB, 연결 창은 64 MiB이며 열기 제한 12초를 넘으면 `the node of the device does not answer`다
- **AND** QEMU가 먼저 닫으면 보내기만 끝내고 장치 쪽 응답 종료를 기다린다. 장치 쪽이 먼저 끝나면 흐름을 닫는다

#### Scenario: 원격 열기 요청을 받을 수 없다

- **WHEN** 처리기가 없거나 열기 메타데이터가 잘못되었다
- **THEN** 처리기가 없으면 `Unimplemented`, 메타데이터 누락·형식 오류에는 `InvalidArgument`다. 같은 열기 스트림을 다른 연결로 즉시 재전송하지 않는다

### Requirement: 라이브 마이그레이션의 자리 준비

마이그레이션 작업은 원본의 일반 USB 조정을 보류하고 원본 QEMU에 실제로 있는 자리를 대상 QEMU에 메모리 수신 전에 준비해야 한다(SHALL).

#### Scenario: 연결이 있는 원본

- **WHEN** `POST /vms/{key}/migrate`로 시작한 작업에서 원본의 자리 0만 확인된다
- **THEN** 수신 요청의 `usb`는 `[0]`이다. 대상은 같은 자리를 만들고 스펙에도 있으면 중계의 다음 연결로 등록한다
- **AND** 원본에 실제로 있고 스펙에도 남은 자리가 하나 이상이면 전환 직전 처리를 등록해 `pause-before-switchover`를 켠다

#### Scenario: 대상의 연결 준비 실패

- **WHEN** 장치 노드에 닿지 않지만 대상 QEMU에 자리는 만들었다
- **THEN** 경고를 남기고 수신을 계속해 확정 뒤 다시 연결할 수 있게 한다
- **AND** 자리가 필요한데 USB 에이전트가 없거나 자리 자체를 만들지 못하면 수신 실패다. 대상 QEMU 정지와 배치·디스크 정리를 시도한다

#### Scenario: 원본 자리 조회

- **WHEN** 실행 중인 VM이 없어 원본에서 `NotRunning`을 받는다
- **THEN** 빈 슬롯 목록으로 진행한다. 다른 조회 오류는 준비 실패다. 원본 에이전트가 없어도 빈 목록을 보내며 빈 목록에는 대상 에이전트가 필요 없다

### Requirement: 전환 직전의 미수신 데이터

원본은 전환 직전에 장치에서 원본으로 보내는 흐름을 멈추고 QEMU가 읽지 않은 데이터를 중계에 돌려주어 대상이 먼저 받게 해야 한다(SHALL).

#### Scenario: 원본이 읽지 못한 바이트

- **WHEN** 원본이 `pre-switchover`에 들어가고 필요한 디스크 복사 마무리가 끝난다
- **THEN** 자리마다 병렬로 `hold`와 `handover`를 시도한 뒤 `migrate-continue`를 요청한다. 원격 연결은 중계가 보낸 수와 VM 노드가 QEMU 소켓에 쓴 수가 맞을 때까지 읽지 않은 데이터를 회수한다. 반환 한도는 4 MiB다
- **AND** 원본이 닫힐 때까지 원본에서 장치로 가는 흐름은 계속 보낸다. 대상 연결과 반환 데이터가 모두 있으면 장치를 다시 열지 않고 반환분을 대기 중인 데이터 앞에 놓는다

#### Scenario: 인계하지 못했다

- **WHEN** 자리별 인계에 1초가 넘거나 오류가 난다
- **THEN** 원본은 경고를 남기고 마이그레이션을 계속한다. 인계 없이 원본이 닫히면 중계는 대상에 앞 세션을 잇지 않는다
- **AND** 이미 읽어낸 데이터를 돌려주지 못하고 소켓 사본을 버리면 양방향 연결을 끊는다. 데몬 재시작 등으로 처음부터 로컬 소켓 사본이 없으면 중계가 미수신 데이터가 없다고 보고한 때에만 빈 인계를 시도한다

### Requirement: 마이그레이션의 확정과 취소

마이그레이션 작업은 확정 여부에 따라 원본의 소켓 사본을 놓거나 중계에 멈춤 해제를 요청해야 한다(SHALL).

#### Scenario: 확정과 원복

- **WHEN** 작업이 확정됐거나 실패로 보았던 쓰기가 확정된 것으로 판정된다
- **THEN** 원본의 소켓 사본을 놓아 원본 QEMU가 끝나면 대상으로 전환할 수 있게 한다
- **AND** 전송 실패 뒤 원복이 확인되면 자리마다 1초 한도로 `release`를 요청한다. 반환분이 있으면 원본이 먼저 받는다

#### Scenario: 원본이 해제를 알리지 못했다

- **WHEN** 중계의 `hold`가 10초 동안 풀리지 않는다
- **THEN** 중계가 스스로 멈춤을 푼다. 해제 뒤 도착한 인계 요청은 거절한다

### Requirement: 스냅샷에 담지 않는 USB 상태

API는 USB 참조나 연결 상태가 남은 VM의 스냅샷에 메모리를 담지 않고 되돌릴 때는 현재 USB 참조를 유지해야 한다(SHALL).

#### Scenario: 마지막 참조를 삭제했지만 상태가 남아 있다

- **WHEN** `spec.usb`가 비어도 `status.usb`에 한 건 이상 남아 있고 다른 거절 사유가 없다
- **THEN** `memory=true`를 명시한 생성은 409 `usb_state_not_savable`이다. 예약에서는 참조나 상태 중 하나만 남아도 메모리를 제외한다

#### Scenario: 메모리 포함을 명시한다

- **WHEN** 다른 거절 조건 없이 USB가 있는 VM에 `POST /vms/{key}/snapshots`로 `memory=true`를 보낸다
- **THEN** 409 `usb_state_not_savable`이다. 메모리 선택을 생략하면 디스크만 담도록 계획한다. 이때도 스냅샷의 VM 스펙에는 당시의 USB 참조가 복사된다

#### Scenario: 스냅샷 뒤 연결이 달라졌다

- **WHEN** 디스크 스냅샷으로 되돌린다
- **THEN** API의 사전 검사와 작업의 스펙 저장 모두 현재 VM의 `usb`를 쓴다
- **AND** 메모리를 포함한 스냅샷의 저장된 VM 스펙 자체에 USB 참조가 있으면 되돌리기의 장치 상태 검사에서 409 `usb_state_not_savable`이다

### Requirement: 복제·복원과 템플릿의 USB 목록

작업 실행기는 복제·배포·백업 복원으로 만든 VM이나 템플릿에서 다시 전환한 VM에 원본 USB 참조를 넘기지 않아야 한다(SHALL).

#### Scenario: 원본 VM 또는 백업에 장치가 있다

- **WHEN** `POST /vms/{key}/clone`으로 복제하거나 템플릿을 배포하거나 풀·백업 저장소에서 VM을 복원한다
- **THEN** 새 VM을 저장할 때 `spec.usb`를 비운다. 복원한 VM을 곧바로 켜도 같다

#### Scenario: 템플릿을 일반 VM으로 돌린다

- **WHEN** 장치 참조가 남아 있는 템플릿에 `DELETE /vms/{key}/template`을 호출해 작업이 성공한다
- **THEN** `template=false`이며 USB 목록은 비어 있다

#### Scenario: 템플릿으로 바꾼 시점

- **WHEN** USB를 참조하던 VM을 템플릿으로 바꾼다
- **THEN** 목록은 남지만 장치를 점유하지 않는다. 다시 일반 VM으로 바꿀 때 목록을 지운다

### Requirement: 다른 클러스터로 이동할 때의 제한

API는 다른 클러스터로 옮길 VM의 USB 목록이 비지 않았으면 장치의 연결 상태와 관계없이 이동을 거절해야 한다(SHALL).

#### Scenario: 켜거나 끈 채로 이동한다

- **WHEN** USB 장치가 지정된 VM으로 `POST /vms/{key}/fleet-migrate` 또는 `POST /vms/{key}/fleet-move`의 원본 검사를 받는다
- **THEN** 409 `usb_attached`이며 먼저 장치를 떼라고 알린다

#### Scenario: 클러스터 간 이동 미리 보기

- **WHEN** USB를 참조하는 VM으로 일반 또는 라이브 이동의 `dry_run`을 요청한다
- **THEN** 원격 확인 전 409 `usb_attached`로 거부한다

### Requirement: 장치 노드의 정지와 제거 영향

API는 장치 노드를 끄거나 뺄 때 영향을 받는 VM을 변경 예행과 제거 응답에 표시해야 한다(SHALL).

#### Scenario: 다른 노드에서 실행하는 VM도 포함한다

- **WHEN** 장치를 참조하는 일반 VM 중 `web`은 켜기로, `db`는 끄기로 되어 있고 `POST /rehearsals`에 `node_off`를 넣는다
- **THEN** `remove=false`이면 `web`, `true`이면 두 VM이 대상이다. 다른 영향이 없거나 `moves`라면 `loses_usb`로 표시하고 이미 정해진 `stops` 등은 유지한다

#### Scenario: 오프라인 노드를 제거했다

- **WHEN** `DELETE /nodes/{key}`로 노드를 제거한 뒤 그 노드를 가리키는 VM 스펙이 남았다
- **THEN** 200 응답의 `warnings`에 VM 이름과 `orbivisorctl vm usb remove` 안내를 넣는다. USB 참조는 자동으로 지우지 않는다

### Requirement: 연결되지 않은 USB 장치 경보

리더는 규칙 대상인 실행 중 VM의 USB 자리 중 하나라도 연결되지 않았으면 VM별로 `usb_disconnected`를 참으로 평가해야 한다(SHALL).

#### Scenario: 기본 경보와 사용자 조건

- **WHEN** 기본 규칙을 설치할 수 있고 모든 노드가 USB 기능을 알린다
- **THEN** `default-usb-disconnected`의 심각도는 `warning`, 지속 시간은 300초다
- **AND** `alert rule create`의 `--condition usb_disconnected`는 같은 종류의 조건을 만든다. 조건 트리와 웹의 대상 종류는 VM이다

#### Scenario: 보고가 없는 자리와 복구

- **WHEN** `phase=running`인 VM에서 스펙의 자리가 `missing`, `waiting`이거나 상태가 아직 없다
- **THEN** 해당 자리의 제조사·제품 번호와 이유를 모은다. 이유가 없으면 `it is not connected yet`을 쓴다
- **AND** 모두 `connected`이거나 실행 단계가 아니면 거짓이다. 스펙에 USB가 없는 VM은 판정 목록에서 제외한다

#### Scenario: 참조 또는 VM 삭제

- **WHEN** 경보를 낸 참조나 VM을 지웠다
- **THEN** 정상 평가에서 해소한다. VM·노드 목록을 읽지 못한 회차는 건너뛴다

### Requirement: CLI의 노드 목록과 VM 목록

CLI는 `node usb`에서 장치를 기준으로 사용 VM을, `vm usb`의 `vm usb list`에서 스펙 순번을 기준으로 연결 상태를 보여야 한다(SHALL).

#### Scenario: 같은 장치를 두 목록에서 본다

- **WHEN** `node usb svc02`로 장치를 조회한다
- **THEN** 포트·번호·이름·일련번호·속도·조회한 VM 목록에서 템플릿을 제외한 첫 사용 VM·차단 여부를 표시한다. 차단 사유가 없으면 사용 VM이 있어도 `ATTACHABLE`은 `yes`다. JSON은 노드의 장치 배열만 담는다
- **AND** `vm usb list web`은 0부터 센 순번, 노드 이름 또는 UUID, 번호, 일련번호 또는 포트, 상태와 사유를 표시한다. JSON에는 `devices`와 `status`가 있다. 목록이 없으면 빈 배열이다

#### Scenario: 장치가 표시 방향을 바꾸는 문자를 보냈다

- **WHEN** 이름이나 일련번호에 방향 제어 문자가 들어 있다
- **THEN** CLI 표는 그 문자를 그대로 출력하지 않는다

### Requirement: CLI의 USB 목록 수정

CLI는 `vm usb add`와 `vm usb remove`에서 읽은 VM의 나머지 스펙과 레이블을 보존하고 revision을 `If-Match`로 보내야 한다(SHALL).

#### Scenario: 포트로 추가한다

- **WHEN** `vm usb add web --node svc02 --port 1-1`로 장치를 고른다
- **THEN** 그 노드의 보고에 있는 장치로 참조를 만들어 배열 끝에 붙인다. 포트가 없으면 쓰지 않고 `node usb`로 확인하도록 알린다

#### Scenario: 순번으로 삭제한다

- **WHEN** `vm usb remove web 0`의 첫 조회 뒤 장치 순서가 바뀐다
- **THEN** 처음 읽은 참조와 값이 같은 항목을 찾아 뺀다. 첫 조회에 해당 순번이 없거나 다시 읽을 때 이미 사라진 항목이면 실패한다
- **AND** 공통 수정 경로는 revision 충돌 시 최대 3회 즉시, `vm_busy`에는 1초씩 최대 30회 기다려 다시 읽는다

### Requirement: 웹 하드웨어 탭의 USB 조작

웹은 노드 상세에서 USB 사용 현황을 보여 주고 컨테이너를 제외한 VM 상세에서 기능과 권한에 따라 추가·삭제를 제공해야 한다(SHALL).

#### Scenario: 삭제 확인창을 열고 목록을 새로 읽었다

- **WHEN** 장치 객체와 순서가 바뀐 뒤 삭제를 확정한다
- **THEN** 최신 목록에서 노드, 제조사, 제품, 일련번호와 포트가 모두 같은 참조만 제외해 전송한다

#### Scenario: 노드와 VM 상세

- **WHEN** 노드가 기능을 알리고 장치를 보고한다
- **THEN** 노드 표는 조회 권한이 있는 현재 목록에서 템플릿을 제외한 사용 VM이 있으면 그 링크를, 없으면 차단 사유나 빈 표시를 보여 준다
- **AND** VM 표는 실행 노드가 장치 노드와 다르면 네트워크 연결 표시를 붙인다. 상태가 없으면 실행 중일 때 `waiting`, 그 밖에는 `off`다. 알려진 이유는 번역하고 나머지는 그대로 보인다

#### Scenario: 장치를 고른다

- **WHEN** 클러스터 기능 확인이 `yes`이고 VM의 `vm.config`와 VM 폴더의 `usb.use`가 모두 있다. VM에만 준 `usb.use`는 세지 않는다
- **THEN** 추가 버튼을 보인다. 장치 수가 남은 자리 수 이상이면 비활성화한다. Windows의 `virt` 기종은 두 자리에서 CD 수, cloud-init과 게스트 도구 설치 매체 수를 빼되 0 아래로 내리지 않는다. 보이는 노드들의 장치를 한 목록에 놓고 조회한 VM 목록에서 템플릿이 아닌 VM이 사용 중이거나 차단된 장치는 사유를 표시해 선택을 막는다
- **AND** 기능을 확인하지 못해도 기존 장치는 보이며 `vm.config`가 있으면 삭제를 확인할 수 있다. 추가·삭제는 VM UUID로 레이블과 전체 스펙을 보내고 `If-Match`에 VM revision을 넣는다

#### Scenario: 노드나 장치 정보를 아직 못 읽었다

- **WHEN** VM에 참조만 있고 표시 이름이나 사용 VM을 찾지 못한다
- **THEN** 장치는 일련번호 또는 포트, 노드는 UUID로 표시한다. 사용 VM 목록을 받기 전에는 빈 목록으로 보아 선택할 수 있어도 서버가 실제 점유를 검사한다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 노드의 장치 목록 | `crates/orbivisord/src/member.rs::start_inner` `crates/orbivisord/src/usb.rs::UsbKeeper::spawn` `crates/orbivisord/src/usb.rs::round` `crates/orbivisord/src/usb.rs::keep_class` `crates/orbivisord/src/hardware/mod.rs::ready` `crates/orbivisor-driver/src/usb.rs::discover` `crates/orbivisor-driver/src/usb.rs::device` `crates/orbivisor-driver/src/usb.rs::port_key` `crates/orbivisor-types/src/usb.rs::text` `crates/orbivisor-types/src/node.rs::NodeStatus` `crates/orbivisor-types/src/vm.rs::VmSpec` `crates/orbivisor-types/src/vm.rs::VmStatus` | `crates/orbivisor-driver/src/usb.rs::lists_devices_without_hubs_in_port_order` `crates/orbivisor-types/src/usb.rs::cleans_text_from_the_device` | 시험 |
| 노드가 사용하는 장치의 차단 사유 | `crates/orbivisor-driver/src/usb.rs::device` `crates/orbivisor-driver/src/usb.rs::Host::uses_disk` `crates/orbivisor-driver/src/usb.rs::Host::uses_net` `crates/orbivisor-driver/src/usb.rs::Host::read` `crates/orbivisor-driver/src/usb.rs::Host::member` | `crates/orbivisor-driver/src/usb.rs::blocks_a_disk_the_node_uses` `crates/orbivisor-driver/src/usb.rs::blocks_an_adapter_the_node_uses` `crates/orbivisor-driver/src/usb.rs::blocks_the_keyboard_and_mouse_but_not_a_security_key` | 시험 |
| 장치 노드와 실행 노드의 프로그램 | `packaging/rpm/orbivisor.spec::Recommends` `packaging/deb/control.in::Recommends` `crates/orbivisord/src/usb.rs::round` `crates/orbivisord/src/bootstrap.rs::feature_list` `crates/orbivisor-types/src/node.rs::FEATURES` `crates/orbivisor-driver/src/qemu/usb.rs::unsupported` `crates/orbivisor-api/src/usb_agent.rs::UsbAgent::connect` | `crates/orbivisor-driver/src/qemu/usb.rs::qemu_without_the_usb_redir_module_is_a_clear_reason` | 시험 |
| USB 기능을 모르는 노드가 있는 동안의 쓰기 | `crates/orbivisor-types/src/node.rs::USB_REDIRECT` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-api/src/cluster.rs::missing_feature` `crates/orbivisor-api/src/usb.rs::check` `crates/orbivisor-api/src/permissions.rs::check_privilege_features` `crates/orbivisor-api/src/permissions.rs::create_access_role` `crates/orbivisor-api/src/permissions.rs::update_access_role` `crates/orbivisor-api/src/users.rs::create_token` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-types/src/alert.rs::is_usb` | — | 코드 |
| 장치 참조와 식별 | `crates/orbivisor-types/src/usb.rs::VmUsb::validate` `crates/orbivisor-types/src/usb.rs::VmUsb::find` `crates/orbivisor-types/src/usb.rs::VmUsb::of` `crates/orbivisor-types/src/usb.rs::is_id` `crates/orbivisor-types/src/usb.rs::is_port` `web/src/usb/usb.ts::findDevice` `web/src/usb/usb.ts::refTo` | `crates/orbivisor-types/src/usb.rs::rejects_bad_references` `crates/orbivisor-types/src/usb.rs::points_by_serial_when_unique_else_by_port` `web/src/usb/usb.test.tsx` | 시험 |
| VM의 USB 자리 수 | `crates/orbivisor-types/src/vm.rs::VmSpec::validate` `crates/orbivisor-types/src/vm.rs::VmSpec::usb_media` `crates/orbivisor-types/src/usb.rs::validate` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/cpu.rs::validation_error` | `crates/orbivisor-types/src/usb.rs::a_vm_takes_as_many_as_there_are_ports` | 시험 |
| 새 장치를 붙일 권한 | `crates/orbivisor-api/src/usb.rs::check` `crates/orbivisor-api/src/vms.rs::create_vm` `crates/orbivisor-api/src/vms.rs::update_vm` `crates/orbivisor-api/src/vms.rs::check_attachments` `crates/orbivisor-types/src/authz.rs::builtin_privileges` | `crates/orbivisor-api/tests/usb.rs::attaching_needs_usb_use_but_removing_does_not` | 시험 |
| 새 장치의 확인과 미리 보기 | `crates/orbivisor-api/src/usb.rs::check` `crates/orbivisor-api/src/vms.rs::attachment_problems` `crates/orbivisor-api/src/vms.rs::check_attachments` `crates/orbivisor-api/src/vm_checks.rs::check_planned_in` `crates/orbivisor-api/src/vm_checks.rs::Problems::error` | `crates/orbivisor-api/tests/usb.rs::a_usb_device_goes_to_one_vm_and_only_when_it_is_free` | 시험 |
| 장치 중복 사용의 판정 | `crates/orbivisor-api/src/usb.rs::check` `crates/orbivisor-cluster/src/exclusive.rs::exclusive_values` `crates/orbivisor-api/src/error.rs::from` `crates/orbivisor-api/src/usb_agent.rs::UsbAgent::first_claim` `crates/orbivisor-api/src/usb_agent.rs::UsbAgent::wanted_here` `crates/orbivisor-types/src/usb.rs::VmUsb::find` `crates/orbivisor-api/src/usb_agent.rs::linked` | `crates/orbivisor-cluster/src/exclusive.rs::a_usb_device_belongs_to_one_vm` `crates/orbivisor-api/tests/usb.rs::a_usb_device_goes_to_one_vm_and_only_when_it_is_free` | 시험 |
| USB와 함께 쓸 수 없는 VM 설정 | `crates/orbivisor-types/src/vm.rs::VmSpec::hardened_missing` `crates/orbivisor-types/src/vm.rs::VmSpec::confidential_conflicts` `crates/orbivisor-types/src/container.rs::container_conflicts` `crates/orbivisor-types/src/ft.rs::ft_conflicts` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vms.rs::check_confidential` `crates/orbivisor-api/src/vms.rs::check_hardened` `crates/orbivisor-api/src/containers.rs::check_spec` `crates/orbivisor-api/src/ft_api.rs::check_conflicts` | — | 코드 |
| USB 변경의 감사 기록 | `crates/orbivisor-api/src/usb.rs::note` `crates/orbivisor-api/src/vms.rs::create_vm` `crates/orbivisor-api/src/vms.rs::update_vm` | `crates/orbivisor-api/tests/usb.rs::a_usb_device_goes_to_one_vm_and_only_when_it_is_free` | 시험 |
| 배치 동점의 우선순위 | `crates/orbivisor-api/src/placement.rs::score_with` `crates/orbivisor-api/src/placement.rs::compare` | `crates/orbivisor-api/src/placement.rs::order_is_priority_then_penalty_then_memory_then_id` | 시험 |
| 실행 중 자리별 연결 상태 | `crates/orbivisor-api/src/usb_agent.rs::UsbAgent::run` `crates/orbivisor-api/src/usb_agent.rs::UsbAgent::tick` `crates/orbivisor-api/src/usb_agent.rs::UsbAgent::runs_here` `crates/orbivisor-api/src/usb_agent.rs::UsbAgent::sync` `crates/orbivisor-api/src/usb_agent.rs::UsbAgent::write` `crates/orbivisor-api/src/usb_agent.rs::UsbAgent::connect` `crates/orbivisor-api/src/usb_agent.rs::UsbAgent::linked` `crates/orbivisor-api/src/usb_agent.rs::UsbAgent::stop_unused` `crates/orbivisor-reconciler/src/worker.rs::Worker::release_gpus` | `crates/orbivisor-api/tests/two_nodes.rs::a_usb_device_follows_the_vm_between_nodes` `crates/orbivisor-api/tests/two_nodes.rs::a_removed_usb_device_leaves_the_guest_when_the_next_one_is_unplugged` `crates/orbivisor-api/tests/two_nodes.rs::usb_states_are_not_written_for_a_list_that_changed_meanwhile` `crates/orbivisor-api/tests/two_nodes.rs::a_usb_device_removed_while_it_connects_leaves_the_guest` `crates/orbivisor-api/tests/two_nodes.rs::a_twin_usb_device_does_not_pull_the_one_in_use` | 시험 (실기 미확인) |
| QEMU의 실행 중 연결과 해제 | `crates/orbivisor-driver/src/qemu/usb.rs::QemuHypervisor::usb_attach` `crates/orbivisor-driver/src/qemu/usb.rs::QemuHypervisor::usb_detach` `crates/orbivisor-driver/src/qemu/usb.rs::QemuHypervisor::usb_present` `crates/orbivisor-driver/src/qemu/usb.rs::remove` `crates/orbivisor-driver/src/qemu.rs::unplug` | — | 코드 (실기 미확인) |
| 포트별 중계 유닛 | `crates/orbivisor-driver/src/usb_unit.rs::start` `crates/orbivisor-driver/src/usb_unit.rs::service_args` `crates/orbivisor-driver/src/usb_unit.rs::control` `crates/orbivisor-driver/src/usb_unit.rs::relay` `crates/orbivisor-driver/src/usb.rs::twins` `crates/orbivisord/src/main.rs::main` | `crates/orbivisor-driver/src/usb_unit.rs::the_unit_reaches_one_device_only` `crates/orbivisor-driver/src/usb.rs::twins_are_the_other_devices_of_the_same_model` | 시험 (실기 미확인) |
| 중계 세션의 수명 | `crates/orbivisor-driver/src/usb_relay.rs::Relay::run` `crates/orbivisor-driver/src/usb_relay.rs::Relay::open` `crates/orbivisor-driver/src/usb_relay.rs::wait_client` `crates/orbivisor-driver/src/usb_relay.rs::serve` `crates/orbivisor-driver/src/usb_relay.rs::Session::ask` `crates/orbivisor-driver/src/usb_relay.rs::Client::reply` `crates/orbivisor-driver/src/usb_relay.rs::stop` `crates/orbivisor-driver/src/usb_relay.rs::ask` | `crates/orbivisor-driver/src/usb_relay.rs::carries_bytes_and_opens_the_device_again_for_a_new_client` `crates/orbivisor-driver/src/usb_relay.rs::a_device_that_does_not_open_is_an_error` | 시험 (실기 미확인) |
| 중계의 메시지 검사 | `crates/orbivisor-driver/src/usb_filter.rs::Filter::from_client` `crates/orbivisor-driver/src/usb_filter.rs::Filter::id_len` `crates/orbivisor-driver/src/usb_filter.rs::Filter::need` `crates/orbivisor-driver/src/usb_filter.rs::Filter::finish` `crates/orbivisor-driver/src/usb_relay.rs::Session::run` `crates/orbivisor-driver/src/usb_relay.rs::refused` | `crates/orbivisor-driver/src/usb_filter.rs::only_the_dangerous_stream_request_ends_the_session` `crates/orbivisor-driver/src/usb_filter.rs::a_stream_that_would_hide_messages_is_refused` `crates/orbivisor-driver/src/usb_relay.rs::a_dangerous_request_never_reaches_the_device` | 시험 |
| 노드 사이의 USB 연결 | `crates/orbivisor-peer/src/server.rs::authorize_keys` `crates/orbivisor-peer/src/server.rs::usb_open` `crates/orbivisor-peer/src/server.rs::usb_switch` `crates/orbivisor-peer/src/client.rs::channel` `crates/orbivisor-peer/src/client.rs::usb_open` `crates/orbivisor-peer/src/usb.rs::carry` `crates/orbivisor-api/src/usb_agent.rs::UsbAgent::permitted` `crates/orbivisor-api/src/usb_agent.rs::UsbAgent::open_there` `crates/orbivisor-api/src/usb_agent.rs::UsbAgent::open` `crates/orbivisor-api/src/usb_agent.rs::UsbAgent::switch` | `crates/orbivisor-peer/tests/grpc.rs::a_usb_device_reaches_a_vm_on_another_node` `crates/orbivisor-api/tests/two_nodes.rs::a_usb_device_follows_the_vm_between_nodes` | 시험 (실기 미확인) |
| 라이브 마이그레이션의 자리 준비 | `crates/orbivisor-api/src/tasks/migrate.rs::migrate` `crates/orbivisor-api/src/tasks/migrate.rs::send` `crates/orbivisor-api/src/usb_agent.rs::UsbAgent::begin_move` `crates/orbivisor-api/src/usb_agent.rs::UsbAgent::receive` `crates/orbivisor-api/src/usb_agent.rs::UsbMove::hook` `crates/orbivisor-api/src/incoming.rs::receive` `crates/orbivisor-api/src/incoming.rs::attach_usb` `crates/orbivisor-driver/src/qemu.rs::migrate` `crates/orbivisor-peer/src/migration.rs::MigrateIncomingRequest` | — | 코드 (실기 미확인) |
| 전환 직전의 미수신 데이터 | `crates/orbivisor-api/src/usb_agent.rs::UsbMove::hook` `crates/orbivisor-api/src/usb_agent.rs::UsbAgent::hand_over` `crates/orbivisor-driver/src/usb_relay.rs::QemuEnd::take_back` `crates/orbivisor-driver/src/usb_relay.rs::QemuEnd::drop` `crates/orbivisor-driver/src/usb_relay.rs::Session::run` `crates/orbivisor-driver/src/usb_relay.rs::read_tail` `crates/orbivisor-driver/src/qemu.rs::migrate` | `crates/orbivisor-driver/src/usb_relay.rs::switches_to_the_migration_target_without_losing_a_byte` `crates/orbivisor-driver/src/usb_relay.rs::a_source_that_leaves_without_a_handover_ends_the_session` `crates/orbivisor-api/tests/two_nodes.rs::a_usb_device_follows_the_vm_between_nodes` | 시험 (실기 미확인) |
| 마이그레이션의 확정과 취소 | `crates/orbivisor-api/src/tasks/migrate.rs::migrate` `crates/orbivisor-api/src/usb_agent.rs::UsbMove::finish` `crates/orbivisor-api/src/usb_agent.rs::UsbMove::release` `crates/orbivisor-driver/src/usb_relay.rs::Session::release` `crates/orbivisor-driver/src/usb_relay.rs::Session::ask` `crates/orbivisor-driver/src/usb_relay.rs::expired` `crates/orbivisor-driver/src/usb_relay.rs::HOLD_MAX` | `crates/orbivisor-driver/src/usb_relay.rs::a_failed_migration_leaves_the_source_attached` `crates/orbivisor-api/tests/two_nodes.rs::a_usb_device_follows_the_vm_between_nodes` | 시험 (실기 미확인) |
| 스냅샷에 담지 않는 USB 상태 | `crates/orbivisor-api/src/snapshots.rs::plan_create` `crates/orbivisor-api/src/snapshots.rs::start_create` `crates/orbivisor-api/src/snapshots.rs::state_not_savable` `crates/orbivisor-api/src/snapshots.rs::revert_snapshot` `crates/orbivisor-api/src/tasks/snapshot.rs::write_reverted_spec` `crates/orbivisor-api/src/schedule.rs::plan` | `crates/orbivisor-api/tests/usb.rs::memory_and_clones_do_not_take_the_device` `crates/orbivisor-api/src/schedule.rs::tests::a_vm_with_usb_devices_is_saved_without_memory` | 시험 |
| 복제·복원과 템플릿의 USB 목록 | `crates/orbivisor-api/src/tasks/clone.rs::clone_all` `crates/orbivisor-api/src/tasks/clone.rs::create_vm` `crates/orbivisor-api/src/tasks/backup.rs::restore` `crates/orbivisor-api/src/tasks/backup_store.rs::restore` `crates/orbivisor-api/src/tasks/template.rs::untemplate` | `crates/orbivisor-api/tests/usb.rs::memory_and_clones_do_not_take_the_device` `crates/orbivisor-api/tests/usb.rs::a_template_turned_back_into_a_vm_has_no_device` | 시험 |
| 다른 클러스터로 이동할 때의 제한 | `crates/orbivisor-api/src/usb.rs::refuse` `crates/orbivisor-api/src/fleet_move.rs::check_source_vm` `crates/orbivisor-api/src/fleet_move.rs::fleet_migrate_vm` `crates/orbivisor-api/src/fleet_move.rs::fleet_move_vm` | — | 코드 |
| 장치 노드의 정지와 제거 영향 | `crates/orbivisor-api/src/rehearsals.rs::node_off` `crates/orbivisor-api/src/cluster.rs::delete_node` `crates/orbivisor-api/src/usb.rs::left_with_node` | `crates/orbivisor-api/tests/rehearsals.rs::node_off_lists_vms_that_lose_a_usb_device` | 시험 |
| 연결되지 않은 USB 장치 경보 | `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` `crates/orbivisor-api/src/alerts/engine.rs::usb_findings` `crates/orbivisor-api/src/alerts/trees.rs::leader_leaf` `crates/orbivisor-types/src/alert.rs::default_safety_rules` `crates/orbivisor-types/src/alert.rs::subject_kind` `crates/orbivisor-types/src/alert.rs::evaluator` `crates/orbivisorctl/src/alerts.rs::SDN_CONDITIONS` `web/src/rules/tree.ts::subjectOf` | `crates/orbivisor-types/src/alert.rs::usb_condition` `crates/orbivisor-api/tests/alerts.rs::a_vm_without_its_usb_device_raises_usb_disconnected` `crates/orbivisorctl/src/alerts.rs::rule_arguments_become_the_spec` | 시험 |
| CLI의 노드 목록과 VM 목록 | `crates/orbivisorctl/src/usb.rs::node_usb` `crates/orbivisorctl/src/usb.rs::vm_usb` `crates/orbivisorctl/src/usb.rs::list` `crates/orbivisorctl/src/usb.rs::shown` `crates/orbivisorctl/src/cli.rs::NodeCmd` `crates/orbivisorctl/src/cli.rs::VmCmd` | `crates/orbivisorctl/src/usb.rs::lists_devices_with_their_vm_and_state` | 시험 |
| CLI의 USB 목록 수정 | `crates/orbivisorctl/src/usb.rs::vm_usb` `crates/orbivisorctl/src/usb.rs::edit` `crates/orbivisorctl/src/cli.rs::put_spec` `crates/orbivisorctl/src/cli.rs::spec_update` `crates/orbivisorctl/src/cli.rs::SpecRetries::next` | `crates/orbivisorctl/src/usb.rs::adds_by_serial_or_port_and_removes_the_one_it_read` `crates/orbivisorctl/src/cli.rs::spec_update_retries_mismatch_and_busy` `crates/orbivisorctl/src/cli.rs::spec_update_keeps_the_rest_of_the_vm` | 시험 |
| 웹 하드웨어 탭의 USB 조작 | `web/src/usb/NodeUsbSection.tsx::NodeUsbSection` `web/src/usb/VmUsbSection.tsx::VmUsbSection` `web/src/usb/VmUsbSection.tsx::AddUsb` `web/src/usb/usb.ts::userOf` `web/src/usb/usb.ts::REASONS` `web/src/vms/detail/HardwareTab.tsx::HardwareTab` `web/src/nodes/NodeDetailPage.tsx::NodeUsbSection` `web/src/flows/feature.ts::useClusterFeature` `web/src/auth/usePermissions.ts::useVmCan` `web/src/usb/usb.ts::sameRef` `web/src/usb/usb.ts::mediaOf` | `web/src/usb/usb.test.tsx` | 시험 |

## 확인 메모

- **계보**: `docs/superpowers/specs/2026-12-29-plan187-usb-design.md` §2~7과 `docs/guide/vms.md#usb-장치`, `docs/guide/folders.md`의 권한 표, `docs/guide/cluster.md`의 기본 경보 표를 대조했다. 계획 187은 기존 VM·노드 기록과 라이브 마이그레이션의 전환 직전 처리를 확장한다. 전용 HTTP 경로나 USB 작업 종류는 없다.
- **문서와 코드의 차이**
  - `D-1435` CLI와 웹에서 일련번호 또는 포트를 선택한다. 서버는 포트를 일련번호로 바꾸지 않고 유일한 일련번호로 지정할 수 있는 새 포트 참조를 거절한다.
  - `D-1436` 설계 §4는 노드 제거 전에 알린다고 한다. 예행은 별도로 부를 수 있지만 제거 API의 USB 경고는 노드를 뺀 뒤 응답에 들어간다.
  - `D-1437` 설계 §4는 경보 조건을 `missing`으로 적었다. 리더는 `waiting`과 상태가 없는 자리도 센다.
  - `D-1438` 설계 §6은 패키지가 없으면 사용 불가를 노드 상태에 알린다고 한다. 기능 이름은 프로그램 유무와 별개다. 여는 프로그램은 장치별 차단 사유로, QEMU 모듈은 실제 연결 실패 때 VM 상태로 드러난다.
  - `D-1439` 설계는 제어 소켓을 root로 한정한다. 그러나 중계와 같은 유효 UID도 허용한다. `crates/orbivisor-driver/src/usb_relay.rs::serve`
  - `D-1440` 설계는 장치가 있는 VM마다 전환 직전 정지한다고 설명한다. 그러나 USB 인계 훅은 실제 슬롯과 참조가 겹칠 때만 설정한다. 디스크 조건은 별개다. `crates/orbivisor-api/src/usb_agent.rs::begin_move` `crates/orbivisor-api/src/usb_agent.rs::hook`
  - `D-1441` 안내서는 이동 중 연결이 이어진다고 설명한다. 그러나 다음 연결이나 인계에 실패하면 이동이 계속되어도 기존 세션이 이어지지 않을 수 있다. `crates/orbivisor-api/src/usb_agent.rs::receive` `crates/orbivisor-api/src/usb_agent.rs::hook` `crates/orbivisor-driver/src/usb_relay.rs::run`
- **시험이 없는 시나리오**: 시험 등급 안에서도 다음 세부 동작은 코드로 확인했다.
  - 노드 보고 주기·기능 판정·목록 한도·이전 종류 유지·빈 배열 생략, 일부 저장소 구성원 유형, 패키지 권장 항목과 `unsupported`, Windows on Arm 매체별 차감, VM 스펙의 형식 오류 변환과 검사 순서.
  - 볼 수 없는 장치 노드, 순서만 바꾸기, 미리 보기의 오류 위치, 같은 VM 안의 서로 다른 참조 방식, 저장 충돌의 오류 변환, 다시 꽂은 장치의 우선권, 삭제·변경 없는 감사 설명.
  - 조정 간격·조회 실패·자리 해제 대기·로컬 데몬 재시작의 다른 경로, 장치 재탐색·번호 변경과 유닛 시작 실패, 유닛 자원 상한과 종료 뒤 소유자 변경, 자식 강제 종료와 제어 상대·시간 제한, 첫 연결의 대기 요청 거절, 원격 채널 창과 열기 제한·위트니스 거절, 디스크 마무리 뒤 인계 순서·로컬 사본 없는 인계·인계 상한·인계 도중 시간 초과와 자동 해제·확정 재판정.
  - 스냅샷의 메모리 생략과 되돌리기, 배포·백업 복원, 노드 제거 응답과 예행의 다른 영향 우선순위, 기본 경보 설치 조건·트리·상태 누락과 대기, CLI JSON·노드 조회 실패와 삭제 중 재정렬, 웹의 기능 확인·상태 기본값·헤더와 사용 중인 장치 선택 제한.
- **실기 범위**: `U-168` 설계 §2.1은 가상 키보드를 쓴 초기 실험에서 실제 하드웨어, 두 노드 사이, USB 저장 장치의 벌크 전송·USB 3 스트림·등시성 장치를 확인하지 않았다고 적었다. 두 노드 통합 시험은 모의 하이퍼바이저·가짜 장치와 실제 중계를 쓴다. 유닛 시험은 실행 인자를 본다. 이 검토에서 장비를 구동하거나 성능을 재지 않았다.
- **다루지 않는 것**: VM 공통 쓰기와 미리 보기는 `vm-config`·`vm-create-check`, 권한 상속은 `permissions`, 배치 후보 계산은 `placement-scoring`, 마이그레이션·다른 클러스터로 이동은 `live-migration`·`fleet-move`, 스냅샷·복제·복원은 `vm-snapshots`·`templates-clones`·`backup-restore`, 노드 제거와 예행은 `cluster-membership`·`change-rehearsal`, 경보 공통 처리는 `alert-defaults`·`alerts`에서 다룬다.

- **이전 지적의 재검증** — `Q-1992`는 새 참조 형식, `Q-1993`과 `Q-1996`은 상태 경쟁과 남은 장치 분리, `Q-1994`는 메모리 요청과 예약, `Q-1995`와 `Q-1997`, `Q-1998`은 웹의 자리 수와 삭제, 권한 검사에서 변경을 확인했다. 같은 시점의 노드 목록을 전제로 했다. 실제 장치와 중계 장애는 `U-168`에 남긴다.

- **추가 대조** — `Q-1992`의 형식 검사는 같은 목록에서 새로 요청하는 경우에 적용한다. 연결 후 같은 일련번호가 추가되면 기존 링크를 유지하는 검사와 점유자를 찾는 검사가 달라질 수 있다(`Q-2023`). [격리 시험](../../reviews/a4202cbb/reproduction.md)에서 기존 연결을 유지한 채 두 번째 VM의 포트 참조가 저장됐다. 두 VM의 동시 입출력은 시험하지 않았다.
- **후속 시험** — [`Q-2023` 검증 결과](../../reviews/73ce2e6f/README.md#q-2023) · `73ce2e6f`. 기존 스트림과 두 번째 VM의 포트 등록을 함께 다시 확인했다.
