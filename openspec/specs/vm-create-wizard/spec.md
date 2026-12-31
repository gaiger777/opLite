# vm-create-wizard

> 기준 main `1100a375` (2026-12-31) · 도메인 compute · 계보 계획 71, 77, 103, 104, 116, 129 · 안내서 `docs/guide/web-ui.md#vm-만들기-화면`

## Purpose

서버의 미리 확인을 부르며 VM 하나를 짜서 만드는 웹 화면(`/vms/-new`)이다. VM을 만드는 사용자가 용도 카드로 처음 구성을 정하고 칸마다
부품을 골라, 막는 문제가 없으면 새 디스크와 배치 규칙, VM을 차례로 만들거나 템플릿을 배포한다.

## Requirements

### Requirement: 만들기 화면은 용도가 없으면 리눅스 서버로 연다

웹 화면은 `/vms/-new`를 용도(`?purpose=`) 없이 열면 목록을 다 읽은 뒤 리눅스 서버 구성으로 열고, 쓸 수 없는 용도이면 용도 카드와 까닭을
보여야 한다(SHALL).

#### Scenario: 용도 없는 주소

- **WHEN** `/vms/-new`를 연다
- **THEN** 주소가 `?purpose=linux`로 바뀌고 vCPU 2·메모리 4 GiB·디스크 20 GiB 구성이 열리며 OS 고르기 창은 저절로 열리지 않는다
- **AND** 제목 옆 "바꾸기"가 용도 카드 창을 연다

#### Scenario: 옛 빌더 주소

- **WHEN** `/vms/-new/builder?folder=x`를 연다
- **THEN** `/vms/-new`로 넘어가고 `folder=x`는 남는다

#### Scenario: 없는 템플릿

- **WHEN** `?purpose=template&template=nope`를 연다
- **THEN** 용도 카드와 함께 주소의 템플릿이 없다고 알린다

#### Scenario: 만들 수 있는 폴더가 없다

- **GIVEN** 어느 폴더에도 VM을 만들 권한이 없는 사용자다
- **WHEN** 용도 카드를 연다
- **THEN** 카드 위에 만들 권한이 없다고 알린다

#### Scenario: 처음 폴더

- **WHEN** 주소에 `?folder=`가 없이 연다
- **THEN** 루트에 만들 수 있는 사용자는 폴더 없이, 아니면 `vm.create`가 있는 폴더 가운데 경로가 가장 앞선 것으로 시작한다

#### Scenario: 이미지와 볼륨에서 온 주소

- **WHEN** `?purpose=image&image=`, `?purpose=image&disk=`, `?purpose=iso&iso=`로 연다
- **THEN** 차례로 그 이미지를 복사할 새 디스크, 그 볼륨, 먼저 부팅하는 그 ISO의 CD가 놓인 구성이 열린다
- **AND** 이미지가 로컬 풀에 있으면 VM의 노드가 그 이미지가 있는 노드로 정해진다

### Requirement: 용도 카드가 처음 구성을 정한다

웹 화면은 용도 카드를 고르면 그 용도의 크기와 장치로 새 구성을 채우고, 적어 둔 이름과 폴더는 남겨야 한다(SHALL).

#### Scenario: 카드마다의 크기

- **WHEN** 용도 카드를 고른다
- **THEN** 리눅스는 vCPU 2·메모리 4 GiB·디스크 20 GiB, 웹 서버는 1·2 GiB·16 GiB, 데이터베이스는 4·16 GiB·32 GiB와 100 GiB, Windows는 4·8 GiB·64 GiB,
  ISO 설치는 2·4 GiB·32 GiB이고, 빈 VM은 2·2 GiB에 디스크와 NIC가 없다

#### Scenario: 풀과 네트워크

- **GIVEN** 쓸 수 있는 공유 풀 `ceph`와 네트워크 `lan`이 있다
- **WHEN** 리눅스 카드를 고른다
- **THEN** 새 디스크는 `ceph`에, NIC는 `lan`에 놓인다
- **AND** 쓸 수 있는 풀이 없으면 디스크 없이, 네트워크가 없으면 `user` NIC로 열고 둘 다 경고로 알린다

#### Scenario: 웹 서버의 보안 그룹

- **GIVEN** tcp 80번을 여는 보안 그룹 `http`가 있다
- **WHEN** 웹 서버 카드를 고른다
- **THEN** NIC에 `http`가 걸리고, 그런 그룹이 없으면 아무 그룹도 걸지 않는다

#### Scenario: Windows

- **WHEN** x86_64 노드가 있는 클러스터에서 Windows 카드를 고른다
- **THEN** TPM과 Secure Boot가 켜지고 디스크는 `sata`, NIC는 `e1000e`이며, 먼저 부팅하는 빈 CD가 있다
- **AND** Arm 노드만 있으면 머신은 `virt`, 디스크는 `virtio-blk`, NIC는 `virtio`이고 `guest_os`는 `windows`다

#### Scenario: 고를 수 없는 카드

- **WHEN** 템플릿이 하나도 없거나 TPM을 켤 노드가 없다
- **THEN** 앞은 템플릿 카드, 뒤는 Windows 카드가 까닭과 함께 막힌다

#### Scenario: OS 고르기

- **WHEN** 데이터베이스 카드를 고르고 이어 열린 OS 고르기 창에서 템플릿을 고른다
- **THEN** 바탕이 그 템플릿의 배포로 바뀌고 vCPU는 카드의 4 그대로다

#### Scenario: 클러스터 CPU 기준

- **GIVEN** 클러스터 CPU 모델이 정해져 있고 사용자가 모델을 고르지 않았다
- **WHEN** 카드를 고른다
- **THEN** CPU 모델은 `cluster`이고, 정해진 것이 없으면 `host`다

#### Scenario: 게스트 에이전트 자동 설치

- **GIVEN** 모든 노드가 `guest-tools`를 알리고 게스트 도구를 가진 노드가 있다
- **WHEN** cloud-init을 켠다
- **THEN** 게스트 에이전트 자동 설치도 켜지고, 사용자가 끄면 꺼진 채로 남는다

### Requirement: 고를 수 없는 부품은 까닭과 함께 막는다

웹 화면은 만들기가 받지 않을 부품을 고르기 창에서 숨기지 않고 까닭과 함께 막고, 용량이 모자라 보이는 것은 경고만 하고 고르게 두어야
한다(SHALL).

#### Scenario: 공용에 만들 권한이 있다

- **WHEN** 폴더를 지정하지 않고 VM을 만들 수 있다
- **THEN** 빈 문자열을 값으로 갖는 폴더 부품을 추가하고 선택 목록과 요약에서는 공용으로 보인다
- **AND** 고른 폴더를 목록에서 찾지 못하면 비어 있을 때만 공용으로 표시하고 다른 값은 그대로 보인다

#### Scenario: NAT NIC의 보안 그룹

- **GIVEN** 네트워크가 `user`인 NIC가 있다
- **WHEN** 그 NIC의 고르기 창에서 보안 그룹 `web`을 누른다
- **THEN** 항목은 까닭과 함께 막혀 있고, 눌러도 창이 열린 채 아무것도 걸리지 않는다

#### Scenario: 권한과 노드

- **WHEN** 쓸 권한이 없는 풀이나 네트워크, 고른 노드에 없는 풀, 오프라인이거나 유지보수 중인 노드, hard 배치 규칙이 막는 노드를 고르려 한다
- **THEN** 모두 까닭과 함께 막힌다

#### Scenario: 수의 상한

- **WHEN** CD 드라이브가 4개, NIC가 16개, 한 NIC의 보안 그룹이 8개인 구성에 하나를 더하려 한다
- **THEN** 막힌다

#### Scenario: 용량이 모자라 보인다

- **WHEN** 노드의 남은 메모리, 풀의 남은 공간, 폴더 할당량을 넘어 보이는 것을 고른다
- **THEN** 경고를 보이고 고르게 둔다

### Requirement: 없는 자원은 화면을 떠나지 않고 만들어 그 칸에 넣는다

웹 화면은 네트워크·보안 그룹·스토리지 풀·ISO를 만들 권한이 있는 사용자에게 고르기 창에서 그것을 만들게 하고, 만든 것이 목록에 나타나면
연 칸에 넣어야 한다(SHALL).

#### Scenario: NIC에서 보안 그룹을 만든다

- **WHEN** 첫 NIC의 고르기 창에서 새 보안 그룹을 만든다
- **THEN** 주소는 `/vms/-new` 그대로이고, 그룹이 목록에 나타나면 그 NIC에 걸린다

### Requirement: 암호화 칸은 디스크와 vTPM을 함께 암호화하게 요청한다

웹 화면은 암호화를 켜면 새 볼륨과 VM의 요청, 서버 확인의 본문에 모두 `spec.encryption`을 싣되 기본 공급자이면 `{}`, 다른 공급자이면
`{"provider": 이름}`을 실어야 한다(SHALL).

#### Scenario: 다른 공급자를 고른다

- **GIVEN** 키 공급자 `local`(기본)과 `kms`가 있다
- **WHEN** 암호화를 켜고 `kms`를 골라 만든다
- **THEN** 켤 때 미리 골라진 것은 `local`이고, `POST /vms`의 `spec.encryption`은 `{"provider": "kms"}`다

#### Scenario: 켤 수 없는 클러스터

- **WHEN** 키 공급자가 없거나 `disk-encryption`을 알리지 않은 노드가 있다
- **THEN** 암호화 칸은 까닭을 보인 채 막힌다

#### Scenario: 강화 VM

- **WHEN** 강화 VM 스위치를 켠다
- **THEN** 암호화가 켜진 채 잠기고 요청에 `hardened`·`tpm`·`secure_boot`가 `true`, `firmware`가 `uefi`로 실린다

#### Scenario: 암호화 칸이 없는 화면

- **WHEN** 루트 `cluster.read`가 없는 사용자이거나 바탕이 템플릿이다
- **THEN** 암호화 칸을 보이지 않는다

### Requirement: 구성을 바꾼 것은 하나씩 되돌린다

웹 화면은 부품을 놓고 빼고 옮긴 변경을 20개까지 쌓아, 되돌리기 단추나 입력 칸 밖의 ⌘Z·Ctrl+Z로 하나씩 되돌려야 한다(SHALL).

#### Scenario: 뺀 디스크를 되돌린다

- **GIVEN** 디스크의 차례를 바꾼 뒤 하나를 뺐다
- **WHEN** 되돌리기를 누르고, 이어 입력 칸 밖에서 Ctrl+Z를 누른다
- **THEN** 뺀 디스크가 돌아오고, 이어서 처음 차례로 돌아간다

#### Scenario: 입력 칸 안

- **WHEN** 입력 칸에 초점을 두고 ⌘Z를 누른다
- **THEN** 구성은 되돌아가지 않는다

#### Scenario: 되돌리기의 바닥

- **WHEN** 용도 카드를 막 골랐거나 만들기 요청을 보내는 중이다
- **THEN** 되돌리지 않는다

### Requirement: 웹은 브라우저 오류가 없고 값이 멈춘 뒤에만 서버에 묻는다

웹 화면은 브라우저 검사에 오류가 없고 값이 0.6초 동안 바뀌지 않았을 때만, 앞 요청을 끊고 확인을 하나 보내며 cloud-init 비밀번호의 평문은
싣지 않아야 한다(SHALL).

#### Scenario: 이름을 치는 동안

- **WHEN** 이름 `web`을 이어서 친다
- **THEN** 확인은 마지막 글자에서 0.6초 뒤 한 번만 가고, 본문의 `volumes`에는 새 디스크 `web-disk0`이 있다

#### Scenario: 이름이 없다

- **WHEN** 이름을 비워 둔다
- **THEN** 확인을 보내지 않고 이름을 넣으면 확인한다고 알린다

#### Scenario: 기능을 모르는 노드가 있다

- **GIVEN** 위트니스가 아닌 노드 하나가 `vm-check`를 알리지 않는다
- **WHEN** 이름을 넣는다
- **THEN** 확인을 보내지 않고 모든 노드를 올린 뒤에 된다고 알린다

### Requirement: 서버 확인을 할 수 없어도 만들기를 막지 않는다

웹 화면은 확인이 실패하면 까닭을 알리고 만들기 단추를 그대로 누를 수 있게 두어야 한다(SHALL).

#### Scenario: 폴더의 권한이 없다

- **WHEN** 확인이 403으로 끝난다
- **THEN** 이 폴더에 VM을 만들 권한이 없다고 알리고 만들기 단추는 켜져 있다

#### Scenario: 업그레이드 중이거나 옛 노드다

- **WHEN** 확인이 409 `cluster_upgrading`이나 404 `no API at …`으로 끝난다
- **THEN** 모든 노드를 올린 뒤에 된다고 알린다

#### Scenario: 그 밖의 실패

- **WHEN** 확인이 500으로 끝난다
- **THEN** 서버의 까닭과 "다시 확인" 단추를 보이고, 누르면 다시 묻는다

### Requirement: 놓일 노드는 서버의 답을 따라 보인다

웹 화면은 놓일 노드의 여유를 고른 노드, 서버 확인의 `node`나 `start_node`, 메모리가 가장 많이 남은 노드의 차례로 정해 보이되, 서버가 답했는데
노드가 없으면 어림한 노드를 보이지 않아야 한다(SHALL).

#### Scenario: 놓을 노드가 없다는 답

- **WHEN** 만든 뒤 켜는 VM의 확인이 `placement`의 `no_node`로 끝난다
- **THEN** 여유 막대 대신 지금 놓을 수 있는 노드가 없다고 알린다

#### Scenario: 답을 기다리는 동안

- **GIVEN** 노드를 고르지 않았고 서버의 답이 아직 없다
- **WHEN** 화면이 여유를 보인다
- **THEN** 메모리가 가장 많이 남은 노드를 어림으로 보인다

#### Scenario: 노드를 볼 수 없는 사용자

- **WHEN** 노드 목록을 읽지 못하는 사용자가 화면을 연다
- **THEN** 노드 고르기와 여유 막대가 없고, 배치 창은 서버가 노드를 고른다고 알린다

### Requirement: 막는 문제가 있으면 만들기를 보내지 않는다

웹 화면은 브라우저 검사나 지금 값에 대한 서버 확인에 `error`가 있으면 만들기를 눌러도 요청을 보내지 않고 첫 까닭과 그 칸을 보여야
한다(SHALL).

#### Scenario: 할당량을 넘었다

- **GIVEN** 지금 값에 대한 확인에 경고 `pool_space`와 오류 `quota_exceeded`가 있다
- **WHEN** 만들기를 누른다
- **THEN** 아무 요청도 보내지 않고 할당량 문제를 까닭으로 보이며, 경고만 있으면 막지 않는다

#### Scenario: 값이 바뀐 뒤의 지난 답

- **WHEN** 오류가 있는 답을 받은 뒤 값을 바꾼다
- **THEN** 지난 답은 만들기를 막지 않고, 다시 확인한다고 알린다

#### Scenario: 이름을 아직 넣지 않았다

- **WHEN** 화면을 막 열었다
- **THEN** 이름 오류를 보이지 않고, 이름을 적은 채 칸을 떠나거나 만들기를 누른 뒤에 보인다(빈 칸을 떠나는 것으로는 보이지 않는다)

#### Scenario: 막지 않는 브라우저 경고

- **WHEN** 부팅할 디스크와 CD가 없거나, 리눅스 구성에 OS를 넣을 것이 없거나, Arm의 Windows에 드라이버 ISO가 없다
- **THEN** 그 칸에 경고를 보이고, 만들기는 그대로 보낼 수 있다

#### Scenario: 문제를 누른다

- **GIVEN** 고급 설정에서만 고치는 칸 "최대 vCPU"에 문제가 있다
- **WHEN** 요약의 그 문제를 누른다
- **THEN** 고급 설정 서랍이 열리고 그 칸에 초점이 간다

### Requirement: 웹은 볼륨, 배치 규칙, VM의 차례로 만든다

웹 화면은 만들기를 누르면 새 디스크마다 `POST /volumes`를 보내 Task가 끝나기를 기다리고, 장애 영역을 골랐으면 `POST /placement-rules`를 보낸
다음 `POST /vms`를 보내야 한다(SHALL).

#### Scenario: 영역을 고른 리눅스 서버

- **WHEN** 이름 `web`, 영역 `b`로 만들기를 누른다
- **THEN** 볼륨 `web-disk0`(20 GiB), 규칙 `web-zone`(`node-affinity`, `node_tag` `zone=b`), VM `web`의 차례로 요청한다
- **AND** 볼륨의 Task가 끝나기 전에는 규칙과 VM을 요청하지 않고, 끝나면 그 VM의 화면으로 간다

#### Scenario: 만드는 중에 화면을 떠난다

- **WHEN** 볼륨을 만드는 동안 다른 화면으로 간다
- **THEN** VM을 요청하지 않는다

#### Scenario: 새 디스크의 볼륨 이름

- **GIVEN** 이름이 `web`인 VM에 새 디스크가 첫째와 셋째로 있고, 첫째의 볼륨 이름은 사용자가 고쳤다
- **WHEN** VM 이름을 `db`로 바꾼다
- **THEN** 셋째 디스크의 볼륨 이름은 `db-disk2`가 되고 첫째의 이름은 그대로다

### Requirement: 다시 만들 때 이미 만든 것은 또 만들지 않는다

웹 화면은 만들기가 중간에 실패하면 이미 만든 볼륨과 규칙의 이름을 알리고, 다시 누르면 남은 요청만 보내야 한다(SHALL).

#### Scenario: VM만 만들지 못했다

- **GIVEN** 볼륨 `web-disk0`을 만든 뒤 `POST /vms`가 409 `quota_exceeded`로 끝났다
- **WHEN** 다시 만들기를 누른다
- **THEN** `POST /volumes`는 다시 보내지 않고, 또 실패해도 이미 만든 것으로 `web-disk0`을 알린다
- **AND** 되돌리기로 실패하기 전의 상태로 가도 볼륨을 다시 만들지 않는다

### Requirement: 지난 시도의 영역 규칙은 지운 뒤에 확인하고 만든다

웹 화면은 실패한 만들기가 남긴 영역 규칙이 지금 고른 영역 규칙과 다르면 곧 지우고, 지우지 못한 규칙이 있으면 만들기를 멈추고 그 이름을
알려야 한다(SHALL).

#### Scenario: 영역이나 이름을 바꿨다

- **GIVEN** 규칙 `web-zone`이 남은 채 만들기가 실패했다
- **WHEN** 영역을 빼거나, 꼭 지킴을 되도록 지킴으로 바꾸거나, VM 이름을 바꾼다
- **THEN** `web-zone`을 지운다

#### Scenario: 같은 규칙이다

- **WHEN** 영역과 이름을 그대로 두고 다시 만든다
- **THEN** 규칙을 다시 만들지 않고, 서버 확인의 `rules`에도 싣지 않는다

#### Scenario: 규칙을 지우지 못했다

- **GIVEN** VM 이름을 `web2`로 바꿨고 `web-zone` 지우기가 500으로 실패했다
- **WHEN** 만들기를 누르면 지우기를 다시 하고 또 실패한다
- **THEN** `web2`를 만들지 않고 `web-zone`을 지우지 못했다고 알린다

#### Scenario: 지우는 동안의 확인

- **WHEN** 지금 VM에 걸린 지난 규칙이 아직 남아 있다
- **THEN** 확인을 보내지 않고 규칙을 지운 뒤에 묻는다

### Requirement: 템플릿 바탕은 볼륨과 VM 대신 배포를 요청한다

웹 화면은 바탕이 템플릿이면 서버 확인을 하지 않고, 장애 영역을 골랐으면 그 배치 규칙을 먼저 만든 다음 바꾼 값만 실어
`POST /vms/{key}/clone`을 보내며, 배포가 싣지 못하는 것은 고르지 못하게 해야 한다(SHALL).

#### Scenario: 이름만 정한 배포

- **WHEN** 템플릿을 고르고 이름 `from-tmpl`만 넣어 만든다
- **THEN** 본문은 `{"name": "from-tmpl", "start": true}`이고, 확인은 만들 때 서버가 한다고 알린다
- **AND** 디스크와 NIC를 더하는 단추가 없고 고가용성은 까닭과 함께 막힌다

#### Scenario: 영역을 고른 배포

- **WHEN** 템플릿 바탕에 장애 영역을 고르고 만든다
- **THEN** `POST /placement-rules`, `POST /vms/{key}/clone`의 차례로 요청한다

#### Scenario: 고친 칸을 배포가 싣지 못한다

- **GIVEN** 빈 VM에서 다시 시작 정책과 스냅샷 예약을 고쳤다
- **WHEN** 바탕을 템플릿으로 바꾼다
- **THEN** 두 칸을 기본값으로 비우고, 비운 칸의 이름을 구성도에서 알린다

### Requirement: 바로 만들기는 가장 새 리눅스 템플릿으로 곧장 만든다

웹 화면은 리눅스·웹·데이터베이스 카드에서 쓸 수 있는 가장 새 비 Windows 템플릿이 있을 때만 바로 만들기 단추를 보이고, 누르면 카드의 크기와
겹치지 않는 이름으로 구성도에서 더 고르지 않고 만들기를 시작해야 한다(SHALL).

#### Scenario: 웹 서버를 바로 만든다

- **GIVEN** 템플릿 `tmpl`이 있고 VM `web`은 없다
- **WHEN** 웹 서버 카드의 바로 만들기를 누른다
- **THEN** 이름 `web`으로 `tmpl`의 배포를 요청한다

#### Scenario: 이름이 이미 있다

- **GIVEN** VM `linux`와 `linux-2`가 있다
- **WHEN** 리눅스 서버 카드의 바로 만들기를 누른다
- **THEN** 이름은 `linux-3`이다

#### Scenario: 템플릿 목록에서 바로 만든다

- **WHEN** 템플릿 카드의 목록에서 템플릿 `tmpl`의 바로 만들기를 누른다
- **THEN** 본문 `{"name": "tmpl-2", "start": true}`로 `tmpl`의 배포를 요청한다

#### Scenario: 리눅스 템플릿이 없다

- **WHEN** 템플릿이 하나도 없거나, Windows·ISO 카드다
- **THEN** 바로 만들기 단추가 없다

### Requirement: 요청 보기는 만들기와 같은 요청을 비밀번호를 가려 보인다

웹 화면은 만들기가 보낼 요청을 차례 그대로 JSON과 CLI 명령으로 보이고 cloud-init 비밀번호의 평문은 어느 쪽에도 보이지 않아야 한다(SHALL).

#### Scenario: 비밀번호가 있는 요청

- **WHEN** cloud-init 비밀번호를 넣고 요청 보기를 연다
- **THEN** JSON에는 평문 대신 `********`과 바꿔 넣으라는 줄이 있고 요청마다 `# POST /api/v1/…` 머리가 있다
- **AND** 실제 만들기 요청에는 입력한 비밀번호가 그대로 실린다

#### Scenario: CLI 탭

- **WHEN** 비밀번호와 user-data를 넣고 CLI 탭을 연다
- **THEN** 비밀번호는 `--ci-password-prompt`와 그 뜻을 알리는 주석 줄로, user-data는 파일로 써서 `--ci-user-data`로 넘기는 명령으로 보인다

#### Scenario: CLI 플래그가 없는 값

- **WHEN** 폴더처럼 만들기 화면이 CLI 플래그로 옮기지 않는 값을 정했다
- **THEN** CLI 탭은 그 값을 이름과 함께 주석 줄로 알린다

### Requirement: 만들기 명령에 보장 메모리 반영

웹의 VM 생성 명령은 보장 메모리를 입력한 경우에만 `--memory-guarantee`를 포함해야 한다(SHALL).

#### Scenario: 0을 생략하지 않는다

- **WHEN** 보장 입력란에 `0`을 적었다
- **THEN** 0도 명령 인자로 남고 빈칸은 생략된다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 만들기 화면은 용도가 없으면 리눅스 서버로 연다 | `web/src/vmBuilder/BuilderPage.tsx::Builder` `web/src/vmBuilder/model/purposes.ts::purposeBlocked` `web/src/vmBuilder/draft.ts::defaultFolder` `web/src/vmBuilder/model/purposes.ts::withImage` `web/src/vmBuilder/model/purposes.ts::withImageCopy` `web/src/layout/nav.ts::LEGACY_REDIRECTS` | `web/src/vmBuilder/BuilderPage.test.tsx` `web/src/vmBuilder/model/purposes.test.ts` `web/src/routes.test.tsx` | 시험 |
| 용도 카드가 처음 구성을 정한다 | `web/src/vmBuilder/model/purposes.ts::applyPurpose` `web/src/vmBuilder/model/purposes.ts::PURPOSE_SIZE` `web/src/vmBuilder/model/purposes.ts::purposeBlocked` `web/src/vmBuilder/model/purposes.ts::webGroup` `web/src/vmBuilder/model/state.ts::agentDefault` `web/src/vmBuilder/OsPicker.tsx::OsPicker` `web/src/vmBuilder/BuilderPage.tsx::Builder` | `web/src/vmBuilder/model/purposes.test.ts` `web/src/vmBuilder/BuilderPage.test.tsx` | 시험 |
| 고를 수 없는 부품은 까닭과 함께 막는다 | `web/src/vmBuilder/model/accepts.ts::accepts` `web/src/vmBuilder/model/accepts.ts::nodeCheck` `web/src/vmBuilder/model/accepts.ts::poolCheck` `web/src/vms/form.ts::MAX_NICS` `web/src/vms/form.ts::MAX_CDROMS` `web/src/vmBuilder/model/parts.ts::parts` `web/src/vmBuilder/labels.ts::partLabel` `web/src/vmBuilder/Summary.tsx::FolderSelect` | `web/src/vmBuilder/model/model.test.ts` `web/src/vmBuilder/BuilderPage.test.tsx` | 시험 |
| 없는 자원은 화면을 떠나지 않고 만들어 그 칸에 넣는다 | `web/src/vmBuilder/CreateHere.tsx::CreateHereButton` `web/src/vmBuilder/CreateHere.tsx::CreateHereHost` `web/src/vmBuilder/BuilderPage.tsx::Builder` | `web/src/vmBuilder/BuilderPage.test.tsx` | 시험 |
| 암호화 칸은 디스크와 vTPM을 함께 암호화하게 요청한다 | `web/src/vmBuilder/EncryptSlot.tsx::EncryptSlot` `web/src/vmBuilder/model/requests.ts::encryptionRequest` `web/src/vmBuilder/model/requests.ts::volumeRequests` `web/src/vmBuilder/HardenedSwitch.tsx::HardenedSwitch` | `web/src/vmBuilder/EncryptSlot.test.tsx` `web/src/vmBuilder/model/requests.test.ts` | 시험 |
| 구성을 바꾼 것은 하나씩 되돌린다 | `web/src/composer/history.ts::UNDO_LIMIT` `web/src/composer/history.ts::useUndoKey` `web/src/vmBuilder/BuilderPage.tsx::Builder` | `web/src/vmBuilder/BuilderPage.test.tsx` `web/src/composer/pieces.test.tsx` `web/src/vmBuilder/model/model.test.ts` | 시험 |
| 웹은 브라우저 오류가 없고 값이 멈춘 뒤에만 서버에 묻는다 | `web/src/composer/useServerCheck.ts::useServerCheck` `web/src/composer/useServerCheck.ts::CHECK_DELAY_MS` `web/src/vmBuilder/model/requests.ts::checkBody` | `web/src/vmBuilder/BuilderPage.test.tsx` `web/src/vmBuilder/model/requests.test.ts` `web/src/composer/pieces.test.tsx` | 시험 |
| 서버 확인을 할 수 없어도 만들기를 막지 않는다 | `web/src/composer/useServerCheck.ts::useServerCheck` `web/src/composer/useServerCheck.ts::noRoute` | `web/src/vmBuilder/BuilderPage.test.tsx` | 시험 |
| 놓일 노드는 서버의 답을 따라 보인다 | `web/src/vmBuilder/model/room.ts::targetNode` `web/src/vmBuilder/Summary.tsx::Room` | `web/src/vmBuilder/model/purposes.test.ts` `web/src/vmBuilder/BuilderPage.test.tsx` | 시험 |
| 막는 문제가 있으면 만들기를 보내지 않는다 | `web/src/vmBuilder/BuilderPage.tsx::Builder` `web/src/composer/problems.ts::blocking` `web/src/vmBuilder/model/problems.ts::problems` `web/src/vmBuilder/model/problems.ts::inDrawer` | `web/src/vmBuilder/BuilderPage.test.tsx` `web/src/vmBuilder/model/purposes.test.ts` | 시험 |
| 웹은 볼륨, 배치 규칙, VM의 차례로 만든다 | `web/src/vmBuilder/BuilderPage.tsx::Builder` `web/src/vmBuilder/model/requests.ts::requests` `web/src/vmBuilder/model/requests.ts::zoneRule` `web/src/vmBuilder/model/state.ts::setName` | `web/src/vmBuilder/BuilderPage.test.tsx` `web/src/vmBuilder/model/requests.test.ts` `web/src/vmBuilder/model/model.test.ts` | 시험 |
| 다시 만들 때 이미 만든 것은 또 만들지 않는다 | `web/src/vmBuilder/BuilderPage.tsx::markExisting` `web/src/vmBuilder/BuilderPage.tsx::Builder` | `web/src/vmBuilder/BuilderPage.test.tsx` | 시험 |
| 지난 시도의 영역 규칙은 지운 뒤에 확인하고 만든다 | `web/src/vmBuilder/BuilderPage.tsx::Builder` | `web/src/vmBuilder/BuilderPage.test.tsx` | 시험 |
| 템플릿 바탕은 볼륨과 VM 대신 배포를 요청한다 | `web/src/vmBuilder/model/requests.ts::requests` `web/src/vmBuilder/model/requests.ts::checkBody` `web/src/vmBuilder/model/accepts.ts::accepts` `web/src/vmBuilder/model/drop.ts::templateValues` | `web/src/vmBuilder/BuilderPage.test.tsx` `web/src/vmBuilder/model/requests.test.ts` `web/src/vmBuilder/model/model.test.ts` | 시험 |
| 바로 만들기는 가장 새 리눅스 템플릿으로 곧장 만든다 | `web/src/vmBuilder/model/purposes.ts::quickOs` `web/src/vmBuilder/model/purposes.ts::quickState` | `web/src/vmBuilder/model/purposes.test.ts` `web/src/vmBuilder/BuilderPage.test.tsx` | 시험 |
| 요청 보기는 만들기와 같은 요청을 비밀번호를 가려 보인다 | `web/src/vmBuilder/model/requests.ts::jsonText` `web/src/vmBuilder/model/requests.ts::masked` `web/src/vmBuilder/model/cli.ts::cliText` `web/src/vmBuilder/model/cli.ts::cliPlan` | `web/src/vmBuilder/model/requests.test.ts` `web/src/vmBuilder/model/cli.test.ts` `web/src/vmBuilder/BuilderPage.test.tsx` | 시험 |
| 만들기 명령에 보장 메모리 반영 | `web/src/vmBuilder/model/cli.ts::vmCreate` `web/src/vmBuilder/model/state.ts` | — | 코드 |

## 확인 메모

- **1100a375 대조** — 생성 권한에 따른 공용 선택지와 폴더 이름 표시를 확인했다. 부품 이름과 순서는 모델 시험으로, 선택지에 없는 값은 코드로 확인했다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-11-25-dnd-builder-design.md`(계획 71)의 9절을 뺀 나머지 절이 끌어 놓기 빌더를 만들었다. 9절의 서버 확인은
    `vm-create-check`다.
  - 계획 77-5가 폼과 빌더를 `/vms/-new` 한 화면으로 합치고 `start_node`와 용도 카드를 더했다. 뒤에 부품 상자를 없애고 칸을 눌러 고르게 바꿨고,
    커밋 `a3a9109f`가 용도 없는 주소를 리눅스 서버로 바로 열게 했다.
  - 설계 `docs/superpowers/specs/2026-12-06-create-ux-design.md`는 이 화면의 서버 확인·문제·되돌리기를 다른 만들기와 함께 쓰는
    공통 조각(`web/src/composer`)으로 옮겼다.
  - 계획 103·104가 암호화 칸과 강화 VM 스위치, 116이 이미지에서 만들기를 더했다.
  - 계획 129가 cloud-init을 켤 때 게스트 에이전트 자동 설치를 함께 켜게 했다.
- **문서와 코드의 차이**:
  - `docs/guide/web-ui.md` VM 만들기 화면 — 용도 카드가 1단계다 — 용도 없는 주소는 카드를 거치지 않고 리눅스 서버로 열린다.
  - 같은 절 — 왼쪽 부품 상자(14rem)와 세 칸 배치, 좁은 화면의 "부품 더하기" 단추 — 부품 상자는 없고 구성도와 요약의 두 칸이며, 구성도의 칸을
    누르면 고르기 창이 열린다.
  - 같은 절 — 배치 칸은 오른쪽 요약에 있다 — 배치는 구성도의 칸에서 고르고 요약에는 여유 막대만 있다.
  - `docs/guide/web-ui.md` VM 만들기 화면의 OS 고르기 — 라이브러리의 이미지는 템플릿이 되어 고르면 배포가 된다 — 준비된 이미지는 따로 보이고,
    고르면 빈 VM 바탕에서 첫 디스크를 그 이미지의 복사로 만든다(`web/src/vmBuilder/OsPicker.tsx::OsPicker`).
  - 같은 절의 "들고 놓는 네 길" — 부품을 끌거나 길게 눌러 칸에 놓는다 — 남은 끌기는 목록 줄의 손잡이(포인터와 ↑·↓)뿐이고 부품은 고르기
    창에서 고른다(`web/src/vmBuilder/Reorder.tsx::useReorder`).
  - 같은 절 — 뒤로 가기와 "바꾸기"가 카드 화면으로 돌아간다 — 용도 없는 주소는 기록을 바꿔치기해 뒤로 가기가 카드로 가지 않고, "바꾸기"는
    같은 화면 위의 창이다(`web/src/vmBuilder/BuilderPage.tsx::Builder`).
  - 같은 절 — 모양에 키프레임·전환 움직임이 없다 — 고른 줄이 잠깐 밝아지는 애니메이션과 칩의 전환이 있고, 움직임 줄이기를 고르면 꺼진다
    (`web/src/vmBuilder/BuilderPage.tsx::STYLE`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 만들기 화면은 용도가 없으면 리눅스 서버로 연다: "처음 폴더", "이미지와 볼륨에서 온 주소"의 주소를 여는 것(시험은 구성을 만드는 함수만 본다).
  - 없는 자원은 화면을 떠나지 않고 만들어 그 칸에 넣는다: 만들 권한이 없으면 단추가 없는 것.
  - 암호화 칸은 디스크와 vTPM을 함께 암호화하게 요청한다: "암호화 칸이 없는 화면"(시험은 템플릿 바탕의 요청에
    암호화가 실리지 않는 것만 본다).
  - 구성을 바꾼 것은 하나씩 되돌린다: 만들기 요청을 보내는 중에 되돌리지 않는 것.
  - 놓일 노드는 서버의 답을 따라 보인다: "노드를 볼 수 없는 사용자"의 배치 창(시험은 여유를 보일 노드가 없는 것만 본다).
  - 막는 문제가 있으면 만들기를 보내지 않는다: "값이 바뀐 뒤의 지난 답"이 만들기를 막지 않는 것(시험은 다시 확인한다는 알림까지 본다),
    이름을 적은 채 칸을 떠났을 때 오류가 보이는 것.
  - 바로 만들기는 가장 새 리눅스 템플릿으로 곧장 만든다: 쓸 수 있는 템플릿이 여럿일 때 가장 새 것을 고르는 것(시험의 템플릿은 하나다).
- **다루지 않는 것**:
  - 서버의 미리 확인(`POST /vm-checks`, 기능 `vm-check`)이 보는 것과 답의 칸, 기능을 모르는 노드가 있을 때의 거절, CLI의 `--dry-run` —
    `vm-create-check`
  - 만들기 요청 자체와 준비 단계의 규칙 하나하나 — `vm-config`, 디스크 — `vm-disks`, ISO와 cloud-init — `install-media`,
    CPU 모델 — `cpu-models`, NUMA — `numa-pinning`, 펌웨어와 vTPM — `vm-firmware`, NIC — `vm-nics`
  - 게스트 에이전트를 까는 것 — `guest-tools`
  - 여러 대 만들기와 그 미리 보기(`--count`, 만들 개수 2 이상, `POST /vm-batch-checks`) — `vm-batch`
  - 템플릿 배포의 규칙 — `templates-clones`, 이미지 라이브러리 화면 — `image-library`
  - 암호화 요청의 뜻과 데이터 키 — `disk-encryption`, 키 공급자 — `key-providers`, 강화 VM의 요구 칸 — `hardened-vm`, 기밀 VM의 칸 —
    `confidential-vm`, GPU 칸 — `vm-gpus`
  - 볼륨 만들기의 검사 — `volumes`, 배치 규칙 — `placement-rules`, 폴더 할당량의 셈 — `folder-quotas`
  - 원격 클러스터 화면에서 만들기 화면 대신 보이는 안내 — `fleet-remote-screens`, 다른 자원의 만들기 화면 — 그 자원의 capability
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: 이미지 라이브러리의 이미지로 만드는 VM은 서버 확인이 늘 실패한다 · 웹은 이미지를 복사할 새 디스크의 요청에 `source`를 넣어 확인의
    `volumes`에도 그대로 싣는데, 서버의 `volumes` 항목은 모르는 칸을 받지 않아 400이 되고 화면은 서버에 확인하지 못했다고 알린다(만들기는
    된다) · 서버의 칸 설명은 `volumes`가 `POST /volumes`의 본문이라 하고 `POST /volumes`는 `source`를 받는다. 여러 대 만들기의 확인은 `source`를
    따로 본다 · `web/src/vms/form.ts::volumeRequest`, `web/src/vmBuilder/model/requests.ts::checkBody`,
    `crates/orbivisor-api/src/vm_checks.rs::VmCheckRequest`, `crates/orbivisor-api/src/resources.rs::CreateRequest`
  - 결함 의심: NIC 세부 칸의 문제가 그 NIC에 붙지 않는다 · 서버가 `nics.0.security_groups`나 `nics.0.allowed_addresses`로 답하면 화면은 그 NIC가 아니라
    VM 전체에 붙인다 · 서버는 고칠 칸을 가리키려고 그 자리를 낸다 · `web/src/vmBuilder/labels.ts::problemSlot`,
    `web/src/vmBuilder/model/slots.ts::slotOf`
  - 결함 의심: CLI 탭이 이미지 복사를 빠뜨린다 · 이미지에서 만드는 새 디스크의 `volume create`에 출처가 없어 그대로 돌리면 빈 디스크가 되고, 빠졌다고
    알리지도 않는다 · CLI에는 `--from-volume`이 있고 요청 보기는 같은 요청이라고 한다 · `web/src/vmBuilder/model/cli.ts::cliPlan`
  - 결함 의심: CLI 탭이 게스트 에이전트 자동 설치를 빠뜨린다 · 화면이 cloud-init과 함께 켜는 자동 설치가 명령에도 빠진 값 주석에도 없다 · CLI에는
    `--guest-agent-install`이 있다 · `web/src/vmBuilder/model/cli.ts::cliPlan`, `crates/orbivisorctl/src/firmware.rs`
  - 켜진 채 만들 VM의 확인이 `no_node`나 `ha_capacity`로 끝나면 대기 노드를 깨울 수 있다 — Q-199. 웹이 값이 바뀔 때마다 확인을 보내므로 켜기 미리
    보기보다 자주 일어날 수 있다. `crates/orbivisor-api/src/power_manager.rs::record_shortfall`
