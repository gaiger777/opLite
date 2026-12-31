# templates-clones

> 기준 main `439f0bb0` (2026-12-31) · 도메인 compute · 계보 계획 11, 58, 94, 96-8, 157, 162, 175, 176, 177, 194, 194 · 안내서 `docs/guide/vms.md#템플릿과-링크드-클론`, `docs/guide/ft.md`

## Purpose

템플릿은 켤 수 없는 원본 VM이고, VM 복제는 현재 상태·스냅샷·템플릿에서 새 VM을 만든다. 템플릿에서 배포하면 디스크를 통째로 복사하지 않고
기반 디스크와 데이터를 함께 쓰는 연결 복제(링크드 클론)로 만들 수 있고, 연결 복제는 나중에 평탄화해 독립 볼륨으로 떼어 낸다. 같은 VM을
여러 대 찍어 내려는 운영자와 공간 구성원이 API·CLI·웹으로 쓴다.

이 문서에서 이중화(FT) 제한은 `spec.ft`가 있거나 `status.ft`에 진행 중인 짝(`seeding`·`protected`), 보조 노드, 사본 또는 합칠 덧씌움이 남은 동안 적용된다.

## Requirements

### Requirement: 꺼지고 딸린 것이 없는 VM만 템플릿으로 바꾼다

API는 `POST /vms/{key}/template`에서 꺼진 VM에 이중화 제한이나 충돌하는 작업·스냅샷·`ha`·`replication`·`snapshot_schedule`·연결 복제 디스크가 없을 때만 변환을 허용하고, `guest_tools=true`이면 `vm-template-tools` Task가 에이전트를 설치한 뒤 변환해야 한다(SHALL).

#### Scenario: 바꾸기

- **WHEN** 이중화 제한이 없는 꺼진 VM `tmpl`에 `guest_tools`를 생략하거나 `false`로 두고 `POST /vms/tmpl/template`을 부른다
- **THEN** 디스크는 건드리지 않고 200으로 답하며 `spec.template`은 `true`다
- **AND** 감사 설명은 `vm template tmpl`이다
- **AND** 주소를 관리하는 네트워크의 NIC는 `ips`가 비어, 그 주소를 다른 VM이 받을 수 있다

#### Scenario: 이미 템플릿이다

- **WHEN** 이미 템플릿인 VM에 `guest_tools` 없이 다시 부른다
- **THEN** 다른 조건을 보지 않고 200으로 지금 VM을 돌려준다

#### Scenario: 켜져 있거나 스냅샷이 있다

- **WHEN** 켜진 VM과, 꺼졌지만 스냅샷이 하나 있는 VM에 차례로 부른다
- **THEN** 각각 409 `vm_running`과 409 `vm_has_snapshots`다

#### Scenario: 끝나지 않은 작업이 있다

- **GIVEN** VM에 끝나지 않은 `vm-clone` Task가 있다(전원·마이그레이션·스냅샷 만들기와 되돌리기·백업 Task도 같다)
- **WHEN** 바꾸기를 부른다
- **THEN** 409 `vm_busy`다

#### Scenario: 라이브 복원이나 내보내기 중이다

- **WHEN** 라이브 복원 중인 VM과, `vm-export` Task가 끝나지 않은 VM에 차례로 부른다
- **THEN** 409 `vm_restoring`과 409 `vm_exporting`이다

#### Scenario: revision이 다르다

- **GIVEN** 보통 VM의 revision이 12다
- **WHEN** `If-Match: 11`로 바꾸기를 부른다
- **THEN** 쓰지 않고 412 `revision_mismatch`다

#### Scenario: HA와 연결 복제 디스크

- **WHEN** `ha`가 있는 VM과, 디스크 `web-1-root`가 연결 복제인 VM에 차례로 부른다
- **THEN** 둘 다 400 `invalid_request`다
- **AND** 메시지는 `a template cannot have ha; remove it first`와 `volume "web-1-root" is a linked clone; flatten it before making a template`이다

#### Scenario: 변환하기 전에 에이전트를 넣는다

- **WHEN** 이중화 제한이 없는 VM에 `POST /vms/web/template?guest_tools=true`를 보내고 설치가 성공한다
- **THEN** 202로 받은 `vm-template-tools` 작업이 `succeeded`가 되고 `guest_agent.kind=orbivisor`, `template=true`가 된다
- **AND** 설치 실패 시 VM으로 남고 이미 템플릿에 같은 옵션을 주면 409 `vm_is_template`이다

#### Scenario: 디스크를 단독으로 쓸 수 없다

- **WHEN** `guest_tools=true`로 변환할 때 디스크 크기 변경이 남아 있거나 설치 작업 중 같은 변환을 다시 요청한다
- **THEN** 409 `vm_busy`이고, 공유 디스크는 409 `shared_disk`, Windows VM은 400 `invalid_request`다

#### Scenario: 컨테이너를 변환한다

- **WHEN** 일반 컨테이너로 `POST /vms/ct/template`을 부른다
- **THEN** 409 `container_unsupported`다

#### Scenario: 이중화 설정이 있는 VM의 두 변환 경로

- **GIVEN** 꺼진 Linux VM `web`에 `spec.ft`가 있고 디스크·작업·도구 설치 등 다른 변환 조건은 모두 충족한다
- **WHEN** `POST /vms/web/template`을 호출한다
- **THEN** `template=true`로 바꿀 스펙을 검증하면서 409 `ft_conflict`로 거절하며 `details.conflicts`에는 `template`이 있다
- **AND** `guest_tools=true`로 요청하면 `vm-template-tools` Task 생성 단계에서 409 `ft_active`로 거절하고 설치를 시작하지 않는다

### Requirement: 템플릿의 디스크 목록과 표시는 `PUT`으로 바뀌지 않는다

API는 템플릿의 `PUT /vms/{key}`에서 저장된 `template` 값을 그대로 두고, 디스크의 볼륨·버스·개수를 바꾸거나 `power`를 `running`으로 적으면 409
`vm_is_template`으로, `ha`·`replication`·`snapshot_schedule`을 적으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 디스크를 바꾸거나 켠다

- **WHEN** 템플릿 `tmpl`의 디스크를 `other`로 바꾼 스펙과 `power`가 `running`인 스펙을 차례로 보낸다
- **THEN** 둘 다 409 `vm_is_template`이다

#### Scenario: HA를 적는다

- **WHEN** 템플릿의 스펙에 `ha`를 적어 보낸다
- **THEN** 400 `invalid_request`다

#### Scenario: 메모리만 바꾸고 표시를 뺀 요청

- **WHEN** `memory_mib`를 512로 바꾸고 `template` 칸이 없는 스펙을 보낸다
- **THEN** 200이고 `memory_mib`는 512, `template`은 여전히 `true`다

#### Scenario: 보통 VM에 표시를 적는다

- **WHEN** 보통 VM `web`의 스펙에 `template: true`를 적어 보낸다
- **THEN** 200이지만 `web`은 템플릿이 되지 않는다

#### Scenario: 처음부터 템플릿으로 만든다

- **WHEN** `POST /vms`에 `template: true`를 주고, 이어서 같은 요청에 `power: running`을 준다
- **THEN** 앞의 것은 템플릿인 VM을 만들고, 뒤의 것은 409 `vm_is_template`이다
- **AND** `ha`·`replication`·`snapshot_schedule`이나 연결 복제 디스크가 있으면 400 `invalid_request`다

### Requirement: 연결 복제가 남은 템플릿은 되돌리지 않는다

API는 `DELETE /vms/{key}/template`을 받으면 대상이 템플릿이고, 끝나지 않은 되돌리기가 없고, 그 디스크를 기반으로 둔 연결 복제가 없을 때만 Task
`vm-untemplate`을 만들어 202로 답해야 한다(SHALL).

#### Scenario: 새 VM은 USB 점유를 물려받지 않는다

- **WHEN** USB를 쓰던 VM을 템플릿으로 만든 뒤 새 VM을 만든다
- **THEN** 템플릿의 기존 기록과 별개로 새 VM의 USB 목록은 비어 있다. 템플릿을 일반 VM으로 되돌릴 때도 비운다

#### Scenario: 되돌리기

- **WHEN** 연결 복제가 없는 템플릿 `tmpl`에 `DELETE /vms/tmpl/template`을 부른다
- **THEN** 202이고 답의 `spec.op.kind`는 `vm-untemplate`이다
- **AND** 감사 설명은 `vm untemplate tmpl`이다

#### Scenario: 연결 복제가 남았다

- **GIVEN** VM `web-1`·`web-2`가 `tmpl`의 연결 복제를 디스크로 쓴다
- **WHEN** 되돌리기를 부른다
- **THEN** 409 `template_in_use`이고 메시지는 `template "tmpl" has 2 linked clone(s) (web-1, web-2); delete or flatten them first`다
- **AND** 붙지 않은 연결 복제는 볼륨 이름으로 적고, 이름은 셋까지만 적고 나머지는 `…`로 줄인다

#### Scenario: 템플릿이 아니다

- **WHEN** 보통 VM에 되돌리기를 부른다
- **THEN** 400 `invalid_request`다

#### Scenario: 되돌리기가 이미 돌고 있다

- **GIVEN** 같은 VM의 `vm-untemplate`이 끝나지 않았다
- **WHEN** 되돌리기를 다시 부른다
- **THEN** 409 `vm_busy`다

### Requirement: 되돌리기는 기반을 푼 뒤 표시를 지운다

실행기는 `vm-untemplate`에서 연결 복제가 없는지 다시 보고 디스크마다 기반 스냅샷을 푼 다음 `template`을 거짓으로 쓰며 SDN NIC에 주소를 새로
주어야 한다(SHALL).

#### Scenario: 기반 풀기

- **GIVEN** 템플릿 `tmpl`의 디스크가 `root` 하나이고 연결 복제가 없다
- **WHEN** 되돌리기 Task가 돈다
- **THEN** `root`의 기반을 푼 뒤 `tmpl`은 보통 VM이 되고 Task는 `succeeded`다

#### Scenario: 풀 것이 없는 디스크

- **GIVEN** 디스크 `root`의 로컬 풀 볼륨이 있던 노드가 클러스터에서 빠졌거나 그 풀이 없어졌다
- **WHEN** 되돌리기 Task가 돈다
- **THEN** 그 디스크는 건너뛰고 나머지 디스크의 기반만 푼 뒤 성공한다

#### Scenario: 서브넷에 빈 주소가 없다

- **GIVEN** 템플릿이던 동안 하나뿐인 주소를 다른 VM이 받았다
- **WHEN** 되돌리기 Task가 돈다
- **THEN** Task는 성공하고 NIC에는 주소가 없으며, 경고가 `orbivisorctl network ips NETWORK --fill`로 채우라고 알린다

### Requirement: 되돌리기와 배포가 엇갈리면 나중에 쓴 쪽이 물러난다

실행기는 되돌리기에서는 표시를 지운 뒤 연결 복제를, 연결 배포에서는 복제 볼륨을 기록한 뒤 템플릿 표시를 다시 보고, 상대가 먼저 썼으면 자기
Task를 실패시켜야 한다(SHALL).

#### Scenario: 되돌리는 동안 배포가 볼륨을 기록했다

- **GIVEN** 되돌리기가 기반을 푸는 동안 다른 노드의 배포가 연결 복제 `web-1-root`를 기록했다
- **WHEN** 되돌리기가 표시를 지우고 다시 본다
- **THEN** 표시를 다시 참으로 되돌리고 Task는 `template "tmpl" has 1 linked clone(s) (web-1-root); delete or flatten them first`로 실패한다

#### Scenario: 배포하는 동안 되돌려졌다

- **GIVEN** 배포가 첫 디스크를 연결하는 동안 템플릿 표시가 지워졌다
- **WHEN** 배포가 다음 볼륨을 기록하고 다시 본다
- **THEN** Task는 `template "tmpl" was converted back to a VM`으로 실패하고 새 VM도, 만든 볼륨도 남지 않는다

#### Scenario: 표시가 이미 지워진 VM의 되돌리기

- **GIVEN** VM `tmpl`은 이미 보통 VM인데 그 디스크의 연결 복제가 남아 있다
- **WHEN** 되돌리기 Task가 돈다
- **THEN** 다른 쓰기를 덮지 않도록 표시를 되돌리지 않고, 오류에 `was left as a regular VM because it may have changed meanwhile`을 붙여 실패한다

#### Scenario: 재시작으로 끊긴 되돌리기

- **GIVEN** 표시를 지운 뒤 다시 보기 전에 orbivisord가 다시 시작했고 연결 복제가 남아 있다
- **WHEN** 끊긴 Task를 실패로 기록한다
- **THEN** 오류는 중단 문구 뒤에 남은 연결 복제의 이름을 담는다

### Requirement: 템플릿의 Task는 디스크에 닿는 노드에서 돈다

API는 템플릿의 배포·되돌리기 Task를 온라인인 `spec.node`, 온라인인 `status.node`, 첫 디스크로 정한 노드(공유 풀은 풀을 쓸 수 있는 온라인 노드
가운데 id가 가장 작은 노드, 로컬 풀은 볼륨이 있는 노드), 요청을 받은 노드의 차례로 처음 정해지는 노드에 맡겨야 한다(SHALL).

#### Scenario: 지난 노드가 빠졌거나 꺼졌다

- **GIVEN** 로컬 풀 템플릿의 `spec.node`는 클러스터에서 빠진 노드이고, 공유 풀 템플릿의 `spec.node`는 오프라인 노드다
- **WHEN** 두 템플릿을 배포한다
- **THEN** 두 Task 모두 디스크에 닿는 온라인 노드에 맡겨지고 성공한다

#### Scenario: 로컬 디스크가 있는 노드가 오프라인이다

- **GIVEN** 로컬 풀 템플릿의 볼륨이 있는 `node1`은 클러스터에 있지만 오프라인이다
- **WHEN** `pool` 없이 배포한다
- **THEN** 202이고 Task는 `node1`에 맡겨져 그 노드가 돌아올 때까지 기다린다

### Requirement: 새 기능을 쓰는 요청은 모든 노드가 알 때만 받는다

API는 `templates`를 알리지 않은 노드가 하나라도 있으면 템플릿 바꾸기·되돌리기, 평탄화와 배포 옵션을 쓴 복제를 409 `cluster_upgrading`으로 거절하고, 복제의 칸이 따로 기대는 기능을 모르는 노드가 있어도 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: `templates`를 모르는 노드가 있다

- **WHEN** `{"name": "", "vcpus": 2}`로 `POST /vms/web/clone`을 부른다
- **THEN** 이름이 틀렸어도 409 `cluster_upgrading`이다
- **AND** `POST`·`DELETE /vms/web/template`과 `POST /volumes/root/flatten`도 409 `cluster_upgrading`이다

#### Scenario: 새 칸이 없는 복제

- **GIVEN** `templates`를 모르는 노드가 있다
- **WHEN** `{"name": "web-2"}`로 복제한다
- **THEN** 202이고 Task에는 `linked`와 `overrides` 칸이 없다

#### Scenario: 칸마다의 기능

- **GIVEN** 모든 노드가 `templates`는 알지만 한 노드가 아래 기능을 모른다
- **WHEN** `gpus`(`deploy-gpus`), `folder`(`folders`), `labels`·`description`·`scsi_controller`(`k8s-integration`)를 쓴 복제를 차례로 부른다
- **THEN** 원본이 안정된 상태라면 이름을 검사하기 전에 모두 409 `cluster_upgrading`이다
- **AND** `ips`(`sdn`), CPU 모델과 플래그(`cpu-models`), CPU 정책·vNUMA·hugepages(`numa`), 내용 해시가 아닌 `cloud_init.instance_id`(`k8s-integration`)는
  이름·원본·풀을 확인한 뒤에 본다

#### Scenario: 복제·변환을 위한 추가 기능이 없다

- **WHEN** `clone-many`를 모르는 노드가 있을 때 `more`에 이름 하나를 주거나 `guest-tools-inject`를 모르는 노드가 있을 때 `guest_tools=true`로 변환한다
- **THEN** 각각 409 `cluster_upgrading`이고 에이전트 설치를 생략한 일반 변환은 가능하다

#### Scenario: 임시 스냅샷을 지원하지 않는 노드가 있다

- **WHEN** `clone-snapshot`이 빠진 상태에서 실행 중인 VM의 현재 상태를 복제하고 꺼서 다시 시도한다
- **THEN** 첫 요청은 409 `cluster_upgrading`, 정지한 뒤에는 `auto_snapshot` 없이 현재 디스크에서 복제한다

### Requirement: 복제는 지정한 스냅샷이나 현재 상태를 쓴다

API는 `POST /vms/{key}/clone`에서 전원 전환·이동·라이브 복원·이중화 제한이 없고 새 이름이 유효하며 아직 쓰이지 않을 때 지정한 `ready` 스냅샷이나 지정이 없으면 임시 스냅샷을 사용하되, 임시 스냅샷을 쓰지 못할 때는 꺼진 원본의 현재 디스크로만 `vm-clone` Task를 만들어 202로 답해야 한다(SHALL).

#### Scenario: 공유 폴더를 참조하는 VM 복제

- **WHEN** 사용자가 직접 복제할 스펙에 공유 폴더가 있다
- **THEN** 새 VM에 붙이는 경우로 보고 해당 폴더를 사용할 권한과 준비 상태를 확인한다

#### Scenario: 켜진 VM

- **WHEN** 이중화 제한이 없고 임시 스냅샷을 지원하는 켜진 VM `web`을 스냅샷 지정 없이 복제한다
- **THEN** 202이고 메모리를 제외한 임시 스냅샷에서 복제한 뒤 이를 지운다
- **AND** 준비된 스냅샷 `s1`을 주면 202이고 Task는 VM이 도는 노드에서 돈다

#### Scenario: 자리 잡지 않은 VM

- **WHEN** phase가 `starting`·`stopping`이거나 재시작 Task가 끝나지 않은 VM을 스냅샷에서 복제한다
- **THEN** 409 `vm_busy`다
- **AND** 라이브 복원 중인 VM이면 409 `vm_restoring`이고, 내보내는 중인 VM은 막지 않는다

#### Scenario: 감사 설명

- **WHEN** 템플릿 `tmpl`을 `web-1`로, `linked: false`로 `web-2`로 배포하고, 보통 VM `web`을 `web-9`로 복제한다
- **THEN** 감사 설명은 `vm clone tmpl -> web-1 (linked)`, `vm clone tmpl -> web-2 (full)`, `vm clone web -> web-9`다
- **AND** CPU 모델·플래그나 CPU 배치를 바꿨으면 그 변경을 뒤에 붙인다

#### Scenario: 스냅샷과 이름

- **WHEN** 만드는 중인 스냅샷, 없는 스냅샷, 이미 있는 VM 이름 `db`를 차례로 준다
- **THEN** 409 `snapshot_not_ready`, 404, 409 `name_taken`이다

#### Scenario: 줄에서 기다리는 사이 원본이 바뀌었다

- **GIVEN** 복제 Task가 스냅샷 지우기 Task 뒤에 줄 서 있다
- **WHEN** 스냅샷이 지워진 뒤 복제가 돈다
- **THEN** Task는 `snapshot was deleted`로 실패하고 아무것도 복사하지 않는다

#### Scenario: 한 시점에서 여러 대를 만든다

- **WHEN** `name: web-2`, `more: ["web-3","web-4"]`로 이중화 제한이 없는 실행 중인 원본의 현재 상태를 복제한다
- **THEN** 한 작업에서 같은 임시 스냅샷을 세 번 사용하고 완료 후 지우며 원본의 실행 프로세스를 유지한다
- **AND** 복제한 세 VM은 원본의 `cloud_init.hostname`을 물려받지 않는다
- **AND** 둘째 이름을 다른 요청이 먼저 차지하면 작업은 실패하되 `web-2`는 남고 `web-4`는 시작하지 않는다

#### Scenario: 여러 대의 이름과 고정값을 먼저 검사한다

- **WHEN** 첫 이름을 포함해 101개를 요청하거나 이름이 중복되거나, 여러 대에 같은 `ips` 주소, `cloud_init.hostname`, 고정 IPv4·IPv6 중 하나를 준다
- **THEN** 400이고 기존 VM의 이름과 겹치면 409 `name_taken`이다
- **AND** 폴더 할당량은 `1 + more.length`대의 사용량으로 검사한다

#### Scenario: 한 번의 CLI 호출로 이름에 번호를 준다

- **WHEN** 이중화 제한이 없는 원본에 `vm clone web web-{n} --count 3 --first 4 --pad 2`를 실행한다
- **THEN** `name: web-04`, `more: ["web-05","web-06"]`으로 한 번 요청하고 작업 완료를 기다린다

#### Scenario: 새 VM을 만든 뒤 임시 스냅샷 삭제가 실패한다

- **WHEN** 복제는 완료했으나 임시 스냅샷을 지우거나 작업의 표시를 지우지 못한다
- **THEN** 복제를 실패로 바꾸지 않고 경고를 남긴다

#### Scenario: 종료한 복제에 임시 스냅샷이 남았다

- **WHEN** 복구 보류가 풀리고 해당 복제 실행이 끝났으며 같은 대상에 미완료 작업이 없다
- **THEN** 복제를 맡았던 노드가 정리한다. 그 노드가 탈퇴했으면 원본 VM의 배치 노드가 맡는다
- **AND** `pending`이면 폐기하고 그 밖의 남은 스냅샷은 삭제 작업을 만든다. 이미 없으면 작업의 표시만 지운다

#### Scenario: 다른 노드가 여러 대 복제 작업을 끝냈다

- **WHEN** 다음 VM 복제 전에 작업이 이미 끝났거나 사라진 것을 확인한다
- **THEN** 앞서 만든 VM을 유지하고 더 만들지 않으며 만든 수를 오류에 남긴다

#### Scenario: 울타리 밖 원본에서 임시 스냅샷이 필요하다

- **WHEN** 읽을 수 있는 비템플릿 원본이 토큰의 울타리 밖에 있고 별도 스냅샷을 지정하지 않는다
- **THEN** 다른 사전 검사를 통과한 실행 중 VM은 임시 스냅샷 검사에서 403 `fence_violation`으로 거절한다
- **AND** 꺼진 원본은 임시 스냅샷을 생략하고 현재 디스크로 복제할 수 있다

#### Scenario: 이중화한 원본 복제

- **GIVEN** `web`에 `spec.ft`가 남아 있고 이름 `copy`를 쓸 수 있으며 다른 사전 검사를 통과한다
- **WHEN** `POST /vms/web/clone`에 `{"name":"copy"}`를 보낸다
- **THEN** `vm-clone` Task 생성 단계에서 409 `ft_active`로 거절해 새 VM을 만들지 않는다
- **AND** 이중화를 잠시 풀어 `paused`가 되어도 설정이 남아 있으면 같은 제한을 적용한다

### Requirement: 원본의 복제 권한과 새 VM을 둘 곳의 권한을 함께 본다

API는 복제에 원본의 `vm.clone`과 새 폴더의 `vm.create`, 새 VM이 쓰는 네트워크마다 `network.assign`, 디스크를 둘 풀에 VM 디스크를 만들 권한을 요구하고,
어느 폴더에도 들지 않은 템플릿은 공간 구성원이 자기 폴더를 `folder`로 주면 grant 없이도 배포할 수 있게 해야 한다(SHALL).

#### Scenario: 읽기만 하는 사용자

- **WHEN** `viewer`가 `web`을 복제한다
- **THEN** 403이고, `operator`가 같은 요청을 하면 202다

#### Scenario: 전용 CPU로 배포

- **WHEN** `vm.dedicated`가 없는 `operator`가 `cpu_policy: dedicated`로 배포한다
- **THEN** 403 `forbidden`이다

#### Scenario: 루트에 있는 템플릿

- **GIVEN** 전역 역할은 없고 폴더 하나의 `operator`인 구성원이 있다
- **WHEN** 루트의 템플릿과 루트의 보통 VM을 본다
- **THEN** 템플릿에는 `system.read`와 `vm.clone`이 있고 보통 VM에는 아무 권한도 없다

#### Scenario: 공용 템플릿을 자기 공간으로 배포한다

- **GIVEN** 공간 `team`의 구성원이고 루트에는 `vm.create`가 없다
- **WHEN** 루트의 템플릿 `tpl`을 `folder`를 `team`의 id로, `pool: shared-pool`로 배포하고, 같은 요청을 `folder` 없이 보낸다
- **THEN** 앞의 것은 202, 뒤의 것은 400 `folder_required`다
- **AND** 루트의 보통 VM을 복제하면 404다

#### Scenario: 물려받는 허용 주소와 켜는 CPU 플래그

- **GIVEN** `fw`의 NIC에 허용 주소(`allowed_addresses`)가 있다
- **WHEN** 그 네트워크의 `network.config`가 없는 사용자와 있는 사용자가 차례로 `fw`를 복제한다
- **THEN** 403과 202다
- **AND** 클러스터 관리자가 아닌 사용자가 제한된 CPU 플래그를 `cpu_flags`로 새로 켜면 403 `cpu_flag_restricted`다

#### Scenario: 바꾸기·되돌리기·평탄화의 권한

- **WHEN** VM을 볼 수 있지만 `vm.config`가 없는 사용자가 `POST`나 `DELETE /vms/{key}/template`을, 볼륨을 볼 수 있지만 `storage.allocate`가 없는
  사용자가 `POST /volumes/{key}/flatten`을 부른다
- **THEN** 모두 403이다

#### Scenario: 격리를 올리기 전의 스냅샷을 복제한다

- **GIVEN** `operator`에게 `vm.container`가 없고 복제와 VM 생성 권한은 있다
- **WHEN** 일반 격리의 컨테이너를 복제하거나 강한 격리로 바꾼 뒤 일반 격리 때 찍은 스냅샷을 복제한다
- **THEN** 첫 요청은 403이고 둘째 요청은 원본의 현재 `container` 설정을 적용해 202다

### Requirement: 새 VM은 확인한 폴더에 들고 그 할당량을 쓴다

API는 새 VM의 폴더를 요청의 `folder`로, 없으면 지금 상태에서 복제하는 원본의 폴더로 정해 Task에 적고, 그 폴더의 할당량(GPU 말고)을
넘으면 Task를 만들기 전에 409 `quota_exceeded`로 거절해야 한다(SHALL).

#### Scenario: 폴더를 주지 않았다

- **WHEN** 폴더 `teamA`의 꺼진 VM을 `folder`와 `snapshot` 없이 복제한다
- **THEN** Task의 덮어쓰기에 `teamA`의 id가 적혀, 기다리는 사이 원본을 옮겨도 새 VM은 `teamA`에 든다

#### Scenario: 할당량을 넘는다

- **GIVEN** 폴더 `team`의 VM 한도가 1이고 이미 VM이 하나 있다
- **WHEN** 그 VM을 복제한다
- **THEN** 409 `quota_exceeded`이고 메시지는 `folder /team would use 2 of 1 VMs`다
- **AND** 디스크는 연결 복제여도 원본의 크기(늘리면 늘린 크기)로 센다

### Requirement: 원본이 가리키는 것이 모두 있어야 복제한다

API는 원본의 볼륨이나, 덮어쓰기를 적용한 스펙의 네트워크·보안 그룹 가운데 없는 것이 있거나 요청의 풀이 없으면 400으로, 그 풀을 Task의 노드에서
쓸 수 없으면 409로 복제를 거절해야 한다(SHALL).

#### Scenario: 네트워크가 지워졌다

- **GIVEN** 원본의 NIC가 가리키는 네트워크 `lan`이 지워졌다
- **WHEN** 복제한다
- **THEN** 400이고 메시지에 `network "lan" not found`가 있다
- **AND** `nics`로 그 NIC를 있는 네트워크로 바꾸면 이 까닭으로는 거절하지 않는다

#### Scenario: 대상 풀

- **WHEN** 없는 풀, Task의 노드에 없는 풀 `remote`, 그 노드에서 준비되지 않은 풀 `down`을 차례로 준다
- **THEN** 400, 409 `pool_not_on_node`, 409 `pool_unavailable`이다

#### Scenario: 받은 뒤 풀이 멈췄다

- **WHEN** 요청을 받은 뒤 Task가 돌기 전에 대상 풀이 준비되지 않게 된다
- **THEN** Task는 풀의 오류를 담아 실패하고 아무것도 복사하지 않는다

### Requirement: 연결 복제는 템플릿의 디스크와 같은 풀에만 만든다

복제는 템플릿의 지금 상태에서 만들 때만 디스크를 연결할 수 있고, `linked`가 없으면 연결할 수 없는 디스크를 전체 복사하며 경고를 남기고, 참이면
하나라도 연결할 수 없을 때 거절하고, 거짓이면 모두 전체 복사해야 한다(SHALL).

#### Scenario: 공유 LVM 디스크가 섞였다

- **GIVEN** 템플릿의 디스크 0은 dir 풀, 디스크 1은 공유 LVM 풀 `san`에 있다
- **WHEN** `linked` 없이 배포한다
- **THEN** 디스크 0은 연결 복제, 디스크 1은 전체 복사이고 Task는 성공한다
- **AND** 경고는 `disk1: pool "san" (lvm-shared) cannot hold linked clones; made a full copy`다

#### Scenario: CephFS의 두 형식

- **GIVEN** 템플릿의 일반 디스크가 CephFS 풀 `files`의 raw와 qcow2 볼륨이다
- **WHEN** 웹에서 두 디스크와 풀 정보를 읽고 `files`에 배포한다
- **THEN** 두 디스크 모두 연결 가능으로 판정한다
- **AND** 연결 복제로 배포하면 둘 다 `spec.base`에 원본 볼륨 id를 둔 qcow2 겹층이 된다

#### Scenario: 모두 연결하라고 했다

- **WHEN** 같은 템플릿을 `linked: true`로 배포한다
- **THEN** 400 `invalid_request`이고 메시지는 `disk1: pool "san" (lvm-shared) cannot hold linked clones`다
- **AND** 템플릿 디스크의 풀과 다른 `pool`을 함께 줘도 400이다

#### Scenario: 템플릿이 아닌 VM

- **WHEN** 보통 VM이나 스냅샷에서 `linked: true`로 복제한다
- **THEN** 400이고 메시지는 `linked clones can be made only from templates`다

#### Scenario: 전체 복사를 골랐다

- **WHEN** `linked: false`로 배포한다
- **THEN** 새 볼륨은 모두 `spec.base`가 없고, 연결하지 못했다는 경고도 없다

### Requirement: 연결 복제는 기반을 먼저 기록하고 데이터를 함께 쓴다

실행기는 연결 복제 볼륨에 기반 볼륨의 id를 `spec.base`로 적은 뒤에야 저장소에서 복제를 만들고, 기반의 데이터를 복사하지 않아야 한다(SHALL).

#### Scenario: dir 풀의 템플릿

- **GIVEN** 템플릿의 디스크 `root`가 dir 풀 `local`의 raw 볼륨이다
- **WHEN** `web-1`로 배포한다
- **THEN** 볼륨 `web-1-root`는 풀 `local`, 형식 `qcow2`, `spec.base`가 `root`의 id다
- **AND** 저장소에서는 복사하지 않고 연결만 한다

#### Scenario: 파일 풀의 기반 경로

- **WHEN** dir·NFS·CephFS 풀에서 연결 복제를 만든다
- **THEN** qcow2 겹층이 기반 파일을 상대 경로로 가리켜, 마운트 지점이 다른 노드에서도 열린다

#### Scenario: 블록 풀

- **WHEN** LVM-thin, ZFS, RBD 풀의 raw 디스크를 연결한다
- **THEN** 새 볼륨은 raw이고 각각 기반의 thin 스냅샷, `@opl-base` 스냅샷의 clone, 보호한 `@opl-base` 스냅샷의 clone이다
- **AND** `@opl-base`가 이미 있으면 다시 찍지 않는다

#### Scenario: 기반이 지워지는 중이다

- **GIVEN** 기반 볼륨의 `volume-delete` Task가 끝나지 않았다
- **WHEN** 배포 Task가 그 디스크를 연결하려 한다
- **THEN** Task는 `volume "root" is being deleted`로 실패한다

### Requirement: 전체 복사는 대상 풀이 담는 형식으로 쓴다

실행기는 컨테이너의 루트는 `raw`로, 그 밖의 디스크는 원본 형식 그대로 쓰되, 대상 풀이 그 형식을 담지 못하거나 블록 풀에서 파일 풀로 갈 때는 대상 풀의 기본 형식으로 바꿔야
한다(SHALL).

#### Scenario: 다른 풀의 raw 디스크를 CephFS에 전체 복사한다

- **WHEN** RBD와 NFS에 있는 VM의 raw 디스크를 각각 CephFS로 전체 복사한다
- **THEN** 블록 풀인 RBD에서 온 디스크는 qcow2로 바뀌고 파일 풀인 NFS에서 온 디스크는 raw로 남는다

#### Scenario: 파일 풀과 LVM-thin 사이

- **WHEN** dir 풀의 qcow2 디스크를 LVM-thin 풀로 복제하고, 그 복제본을 다시 dir 풀로 복제한다
- **THEN** 앞의 것은 `raw`, 뒤의 것은 `qcow2`다

#### Scenario: 공유 LVM 풀로

- **GIVEN** 원본은 dir 풀의 qcow2 디스크다
- **WHEN** 공유 LVM 풀로 복제한다
- **THEN** 모든 노드가 공유 LVM의 qcow2를 알면 `qcow2`, 아니면 `raw`다

#### Scenario: 일반 컨테이너의 루트

- **WHEN** 일반 컨테이너 `ct`를 파일 풀에 `ct2`로 복제한다
- **THEN** 루트의 `content`는 `rootfs`, 형식은 `raw`다

### Requirement: 배포가 바꾸는 값은 요청 때 원본에 적용해 검사한다

API는 복제 요청의 덮어쓰기를 원본 스펙에 적용한 결과의 스펙 규칙·네트워크·보안 그룹·CPU·GPU 청구와, 준 노드가 디스크에 닿고 VM을 돌릴 수 있는지를
검사해 틀리면 Task를 만들지 않고 거절해야 한다(SHALL).

#### Scenario: 바꾼 값이 새 VM에 든다

- **WHEN** `vcpus: 4`, `memory_mib: 1024`, `disks: [4194304]`, `cloud_init.user: orbi`로 1 MiB 디스크 템플릿을 배포한다
- **THEN** 새 VM은 소켓 1·코어 4, 메모리 1024 MiB이고 디스크 볼륨은 4 MiB이며 cloud-init은 준 칸만 바뀐다

#### Scenario: 디스크 크기

- **WHEN** 지금보다 작은 크기와 512의 배수가 아닌 크기를 차례로 준다
- **THEN** 400이고 메시지에 각각 `disks can only grow`와 `is not a multiple of 512`가 있다

#### Scenario: NIC와 네트워크

- **WHEN** NIC가 하나인 템플릿에 `nics: [null, "user"]`, 없는 네트워크 `nowhere`, 없는 노드 `nowhere`를 차례로 준다
- **THEN** 모두 400 `invalid_request`다

#### Scenario: 노드가 디스크에 닿지 않는다

- **GIVEN** 템플릿의 디스크는 `node1`의 로컬 풀 `local`에 있다
- **WHEN** `node: node2`로 배포한다
- **THEN** 400이고 메시지는 `node "node2" cannot reach pool "local" of template "tmpl"; deploy on node "node1" and migrate the VM`이다

#### Scenario: VM을 돌릴 수 없는 노드

- **WHEN** 위트니스 노드와, 디스크에 닿지만 아키텍처가 템플릿의 머신과 다른 노드를 차례로 준다
- **THEN** 409 `node_unavailable`과 400 `machine_arch_mismatch`다
- **AND** 유지보수 중이거나 자리가 없는 노드는 여기서 거절하지 않는다

#### Scenario: CPU 모델과 플래그

- **GIVEN** 노드의 CPU 카탈로그에 `neoverse-n1`과 `sve`가 없다
- **WHEN** `cpu_model: neoverse-n1`, `cpu_flags: ["-sve"]`, `cpu_flags: ["-sve", "+sve"]`를 차례로 준다
- **THEN** 400 `unknown_cpu_model`, 400 `unknown_cpu_flag`, 400 `invalid_cpu_flags`다
- **AND** `cpu_model: max`는 202이고, 별칭을 주면 버전 모델로 고정한 이름이 Task의 덮어쓰기에 든다

#### Scenario: CPU 배치

- **WHEN** 전용 정책 없이 `cpu_thread_policy: isolate`만 주고, 이어서 `cpu_policy: dedicated`, `numa: {"nodes": 1}`, `hugepages: "2M"`를 준다
- **THEN** 앞의 것은 400 `invalid_numa`, 뒤의 것은 202이고 세 칸이 Task의 덮어쓰기에 든다

#### Scenario: 비밀번호

- **WHEN** 평문 `cloud_init.password`를 준다
- **THEN** 저장된 Task에는 SHA-512 crypt 해시가 있고 답과 `GET /tasks/{key}`에는 `********`가 보인다
- **AND** `cloud_init.password`에 `********`를 주면 새 VM은 원본의 비밀번호를 그대로 갖는다

#### Scenario: GPU 청구

- **WHEN** `gpus: [{"pool": "a100", "count": 2}]`, `gpus: []`, 없는 풀 `nope`을 차례로 준다
- **THEN** 새 VM의 청구가 2장이 되고, 비워지고, 400 `gpu pool "nope" not found`다
- **AND** 풀이 허락하지 않은 폴더로 청구를 바꿔 배포하면 403이다

### Requirement: 새 VM은 정체와 배치를 새로 받는다

실행기는 복제 Task에서 템플릿 표시를 해제하고 `start`가 없으면 꺼진 VM을 만들며, MAC·SDN 주소·볼륨 이름을 새로 주고 스냅샷 예약·복제 대상·이중화 설정·고정 GPU 장치·원본 노드를 제외한 나머지 스펙은 별도 지정이 없으면 물려주어야 한다(SHALL).

#### Scenario: 보통 복제

- **GIVEN** `web`은 노드에 놓였고 매일 스냅샷 예약이 있으며 디스크가 `root`·`data`다
- **WHEN** `web-2`로 복제한다
- **THEN** 디스크는 `web-2-root`·`web-2-data`이고 `power`는 `stopped`, `node`와 `snapshot_schedule`은 비었으며 NIC의 MAC은 원본과 다르다

#### Scenario: 볼륨 이름이 이미 있다

- **WHEN** 볼륨 `web-3-root`가 있는데 `web-3`으로 복제한다
- **THEN** 새 볼륨은 `web-3-root-2`다
- **AND** 이름은 63자로 자르고 번호를 붙여도 63자를 넘지 않는다

#### Scenario: SDN 주소

- **GIVEN** 원본의 NIC가 서브넷 `10.10.0.0/24`에서 `10.10.0.2`를 쓴다
- **WHEN** 주소 없이 복제한다
- **THEN** 새 VM은 `10.10.0.3`을 받는다
- **AND** `ips: [["10.10.0.50"]]`을 주면 그 주소이고, 쓰이는 주소면 409 `ip_in_use`, 서브넷 밖이면 400이다

#### Scenario: 준 주소를 그새 다른 VM이 받았다

- **GIVEN** `ips: [["10.10.0.50"]]`인 복제 Task가 줄에서 기다리는 사이 다른 VM이 `10.10.0.50`을 받았다
- **WHEN** Task가 새 VM을 만든다
- **THEN** 다른 주소로 바꿔 주지 않고 `cannot give the VM the requested addresses`로 시작하는 오류로 실패한다

#### Scenario: NIC를 주소를 관리하는 네트워크로 옮긴다

- **GIVEN** 템플릿의 NIC 0은 보통 네트워크에 있고 cloud-init에 고정 주소가 있다
- **WHEN** `nics: ["tenant"]`로 서브넷이 있는 SDN 네트워크 `tenant`에 배포한다
- **THEN** 새 VM의 cloud-init에서 NIC 0의 주소 설정이 빠지고, 경고는 `NIC 0: dropped its cloud-init address settings`로 시작한다

#### Scenario: 물려받는 것

- **GIVEN** `web`에 ISO가 든 CD-ROM과 빈 CD-ROM, 비밀번호가 있는 cloud-init, VM 고정(`placement.pinned`)이 있다
- **WHEN** 복제한다
- **THEN** 새 VM에 CD-ROM 드라이브·ISO, cloud-init 비밀번호와 VM 고정이 남는다
- **AND** `placement`를 모르는 노드가 하나라도 있으면 새 VM의 `placement`는 비어 있다

#### Scenario: 사라진 HA 그룹과 GPU 장치

- **GIVEN** 원본의 HA가 지워진 그룹을 가리키고, 다른 원본은 풀 `a100`의 장치 하나를 고정했다
- **WHEN** 두 VM을 복제한다
- **THEN** 앞의 새 VM은 HA 정책만 갖고 그룹이 없으며, 뒤의 새 VM은 `a100` 청구만 갖고 `device`가 없다

#### Scenario: 컨테이너마다 새 호스트 이름과 주소를 정한다

- **WHEN** 일반 컨테이너를 `ct2`로 복제한다
- **THEN** 루트에 `ct2`를 쓰고 관리하지 않는 네트워크는 IPv4 DHCP로 바꾸며 VM 스펙에는 `cloud_init`을 남기지 않는다
- **AND** `guest-rootfs`는 쓰기 도우미 VM에서 고치며 도우미 세션 상한이 0이면 볼륨을 복사하기 전에 실패한다

#### Scenario: 복제한 VM의 이중화 설정

- **GIVEN** 원본의 이중화 제한이 해제되어 `vm-clone` Task가 생성됐다
- **WHEN** 실행기가 새 VM `web-2`의 스펙을 작성한다
- **THEN** `snapshot_schedule`을 비우고 `replication` 목록을 지운 뒤 `spec.ft`도 `None`으로 초기화한다

### Requirement: UEFI 변수는 복사하고 TPM은 새로 준다

실행기는 원본(스냅샷이면 찍을 때)의 UEFI 변수를 새 VM으로 복사하고 TPM 상태는 복사하지 않으며, 원본에 TPM 상태가 있었으면 경고를 남겨야
한다(SHALL).

#### Scenario: 스냅샷에서 복제

- **GIVEN** 스냅샷 `s1`을 찍은 뒤 원본의 UEFI 변수가 바뀌었다
- **WHEN** `s1`에서 복제한다
- **THEN** 새 VM의 변수는 찍을 때의 것이고 `status.firmware_node`는 복제한 노드다

#### Scenario: TPM이 있던 원본

- **WHEN** TPM 상태가 있는 `tmpl`을 `web-1`로 복제한다
- **THEN** `web-1`에는 `status.tpm_sha256`이 없고 경고에 `VM "web-1" got a new TPM`이 있다

### Requirement: 물려받은 고정 주소를 자동 할당으로 바꾸고 남는 호스트 이름을 알린다

실행기는 요청이 빈 목록이 아닌 `cloud_init.networks`를 지정하지 않으면 물려받은 고정 주소를 자동 할당으로 바꾸고 한 대를 복제할 때 물려받은 호스트 이름을 경고해야 한다(SHALL).

#### Scenario: 고정 주소와 호스트 이름

- **GIVEN** 원본의 cloud-init에 `10.0.0.5/24`와 호스트 이름 `web-01`이 있다
- **WHEN** 복제한다
- **THEN** 고정 IPv4 주소는 DHCP로 바뀌고 `web-01`은 남는다. NIC의 변경과 유지한 호스트 이름을 경고한다
- **AND** 고정 IPv6 주소는 SLAAC로 바꾼다. 여러 대를 복제할 때는 호스트 이름을 지워 각 VM의 이름을 쓰게 한다

#### Scenario: 배포 때 새로 줬다

- **WHEN** 배포에서 호스트 이름과 네트워크 설정을 새로 준다
- **THEN** 그 값은 경고에 적지 않는다

### Requirement: 켜라고 한 새 VM은 놓을 노드가 있을 때만 켠다

실행기는 `start`가 참이면 준 노드(없으면 스케줄러가 고른 노드)에 새 VM을 켠 채 만들고, 놓을 수 없으면 꺼진 채 만들어 까닭을 경고로 남겨야
한다(SHALL).

#### Scenario: 켜기

- **WHEN** 받을 수 있는 노드가 있는 클러스터에서 `start: true`로 배포한다
- **THEN** 새 VM은 `power: running`이고 `node`가 정해지며 그 노드가 켠다

#### Scenario: 유지보수 중인 노드

- **GIVEN** `node1`이 유지보수 중이다
- **WHEN** `node: node1`, `start: true`로 `web-2`를 배포한다
- **THEN** Task는 성공하고 `web-2`는 꺼진 채 `node1`에 적히며 경고는 `node "node1" is in maintenance; start "web-2" later`다

### Requirement: 암호화 디스크의 복제본도 암호화한다

실행기는 암호화 볼륨의 복제본을 암호화 볼륨으로 만들고, 블록 풀의 연결 복제는 기반의 데이터 키를 함께 쓰며 그 키를 처음 만든 볼륨을 `shared_from`에
적고, 나머지에는 새 데이터 키를 주어야 한다(SHALL).

#### Scenario: 블록 풀의 연결 복제

- **GIVEN** 템플릿의 암호화 디스크가 RBD 풀에 있다
- **WHEN** 연결 복제로 배포한다
- **THEN** 새 볼륨은 기반의 감싼 데이터 키를 그대로 갖고 `encryption.shared_from`은 기반 볼륨의 id다

#### Scenario: 기반이 이미 키를 함께 쓴다

- **GIVEN** RBD 풀의 볼륨 `a`의 연결 복제 `b`를 평탄화해 `b`의 `spec.base`는 비었지만 `encryption.shared_from`은 `a`의 id로 남아 있다
- **WHEN** `b`를 디스크로 둔 VM을 템플릿으로 바꿔 연결 복제로 배포한다
- **THEN** 새 볼륨의 `spec.base`는 `b`의 id이고 `encryption.shared_from`은 `a`의 id다

#### Scenario: 파일 풀의 연결 복제와 전체 복사

- **WHEN** 암호화 디스크를 dir·NFS·CephFS 풀에서 연결하거나 전체 복사한다
- **THEN** 새 볼륨은 원본의 키 공급자(없어졌으면 기본 공급자)로 감싼 새 데이터 키를 갖는다
- **AND** 암호화 VM이면 새 VM의 vTPM 데이터 키도 새것이다

### Requirement: 실패한 복제의 미완성 자원은 지운다

실행기는 복제가 실패하고 새 VM이 생성되지 않았음이 확실하면 그 Task가 만든 볼륨과 UEFI 변수 사본을 지워야 한다(SHALL).

#### Scenario: 둘째 디스크의 복사가 실패했다

- **WHEN** 디스크가 둘인 VM의 둘째 디스크를 복사하지 못한다
- **THEN** Task는 실패하고 첫 디스크의 복사본도 지워진다

#### Scenario: 복사하는 사이 이름이 쓰였다

- **GIVEN** `web-2`로 복제하는 동안 다른 요청이 VM `web-2`를 만들었다
- **WHEN** 복제가 VM을 만들려 한다
- **THEN** Task는 실패하고 복사한 볼륨과 UEFI 변수 사본은 지워지며 먼저 만든 `web-2`는 그대로다

#### Scenario: 만들어졌는지 모른다

- **WHEN** 새 VM을 저장소에 쓰는 요청이 시간을 넘기거나 닿지 않는다
- **THEN** 새 VM이 볼륨을 쓸 수 있으므로 만든 볼륨을 지우지 않고 남긴다

### Requirement: 복제하는 동안 원본을 바꾸지 않는다

복제 Task는 원본 VM을 대상으로 그 VM의 줄에서 돌고, API는 그 Task가 끝날 때까지 원본의 켜기·고치기·지우기를 409 `vm_busy`로 거절해야 한다(SHALL).

#### Scenario: 원본 켜기와 고치기

- **GIVEN** `web`의 `vm-clone` Task가 끝나지 않았다
- **WHEN** `web`을 켜거나 `PUT`·`DELETE`한다
- **THEN** 모두 409 `vm_busy`이고 Task가 끝난 뒤에는 받는다

#### Scenario: 복제 중인 스냅샷을 지운다

- **GIVEN** 스냅샷 `s1`에서 복제하고 있다
- **WHEN** `s1`을 지운다
- **THEN** 지우기 Task는 `pending`으로 기다렸다가 복제가 끝난 뒤에 돈다

### Requirement: 복제에 레이블과 설명을 붙인다

API는 복제 요청의 `labels`와 200자까지의 `description`을 새 VM에 붙이고, 쿠버네티스 클러스터 레이블은 새 디스크 볼륨에도 붙이며
`scsi_controller`가 참이면 새 VM에 virtio-scsi 컨트롤러를 두어야 한다(SHALL).

#### Scenario: 쿠버네티스 작업 노드

- **WHEN** `labels`에 `k8s.orbivisor.io/cluster: prod`와 `k8s.orbivisor.io/machine: w-1`, 설명 `worker of prod`, `scsi_controller: true`를 준다
- **THEN** 새 VM은 두 레이블과 `orbivisor.io/description`을 갖고 컨트롤러가 있다
- **AND** 새 디스크 볼륨에는 `k8s.orbivisor.io/cluster`만 붙는다

#### Scenario: 긴 설명

- **WHEN** 201자 설명을 준다
- **THEN** 400이다

### Requirement: 쓰이지 않는 연결 복제만 평탄화한다

API는 `POST /volumes/{key}/flatten`을 받으면 준비된 연결 복제이고, 쓰는 VM이 꺼졌고 그 VM의 전원·마이그레이션·라이브 복원·스냅샷 만들기와 되돌리기·복제·백업·내보내기가
끝났으며, 파일 풀이면 그 VM에 스냅샷이 없고, 풀에 자리가 있을 때만 Task `volume-flatten`을 만들어 202로 답해야 한다(SHALL).

#### Scenario: 연결 복제가 아니다

- **WHEN** 기반 볼륨 `base`를 평탄화한다
- **THEN** 400이고 메시지는 `volume "base" is not a linked clone`이다

#### Scenario: 평탄화를 받는다

- **WHEN** 꺼진 VM `web-1`의 디스크 `web-1-root`(기반은 `root`)를 평탄화한다
- **THEN** 202이고 답의 `spec.op.kind`는 `volume-flatten`이다
- **AND** 감사 설명은 `volume flatten web-1-root (base root)`다

#### Scenario: 볼륨이나 VM이 바쁘다

- **WHEN** 아직 만드는 중인 연결 복제와, 쓰는 VM이 라이브 복원 중인 것, 내보내는 중인 것, 백업 중인 것을 차례로 평탄화한다
- **THEN** 409 `volume_not_ready`, 409 `vm_restoring`, 409 `vm_exporting`, 409 `vm_busy`다
- **AND** 볼륨 자신의 끝나지 않은 Task(크기 바꾸기·옮기기·앞선 평탄화)는 요청 때 보지 않는다

#### Scenario: 쓰는 VM이 켜져 있거나 스냅샷이 있다

- **WHEN** 켜진 VM의 디스크와, 꺼졌지만 스냅샷이 있는 VM의 dir·NFS·CephFS 풀 디스크를 차례로 평탄화한다
- **THEN** 409 `vm_running`과 409 `vm_has_snapshots`다
- **AND** 블록 풀의 디스크는 스냅샷이 있어도 막지 않는다

#### Scenario: 자리가 모자란다

- **GIVEN** 기반의 할당량은 10 MiB이고 노드가 알린 풀의 빈 공간은 1 MiB다
- **WHEN** 평탄화한다
- **THEN** 409 `no_capacity`다
- **AND** 둘 가운데 하나라도 모르면 자리를 보지 않는다

### Requirement: 평탄화는 기반과 떼고 기록을 지운다

실행기는 `volume-flatten`에서 볼륨을 기반과 뗀 뒤 `spec.base`를 지우고, 이미 독립이면 할 일 없이 성공하며, 쓰는 VM이 켜져 있으면 실패해야
한다(SHALL).

#### Scenario: 평탄화한 뒤

- **WHEN** 연결 복제 `clone`의 평탄화가 끝난다
- **THEN** `spec.base`가 없고 볼륨은 `ready`이며, 다른 연결 복제가 없으면 기반을 지울 수 있다

#### Scenario: 다시 한다

- **WHEN** 이미 독립인 볼륨에 Task `volume-flatten`이 다시 돈다
- **THEN** 저장소를 부르지 않고 성공한다

#### Scenario: 기다리는 사이 켜졌다

- **GIVEN** 줄에서 기다리는 사이 쓰는 VM `db`가 켜졌다
- **WHEN** Task가 돈다
- **THEN** `VM "db" is running; stop it before flattening its disk`로 실패하고 `spec.base`는 남는다

#### Scenario: 큰 디스크

- **WHEN** 기반의 데이터를 가져오는 데 10분이 넘게 걸린다
- **THEN** 이 Task에는 600초 제한이 걸리지 않는다

### Requirement: CLI와 웹은 여러 대를 같은 설정으로 차례로 배포한다

CLI의 `template deploy`와 웹 배포 창은 1~100대를 이름의 `{n}`을 첫 번호부터의 번호로 바꿔 복제 요청으로 차례로 보내고, 하나가 거절되면 더 보내지
않으며, CLI는 이미 받은 Task를 마저 기다린 뒤 실패해야 한다(SHALL).

#### Scenario: 이름과 개수

- **WHEN** `--count 2`인데 이름에 `{n}`이 없거나, `--count`가 0이거나 100보다 크다
- **THEN** 요청을 보내지 않고 오류로 끝난다

#### Scenario: 같은 값이 겹치는 옵션

- **WHEN** `--count 2`에 `--ci-hostname`이나 고정 `--ci-ip`, `--ip`를 준다
- **THEN** 요청을 보내지 않고 오류로 끝난다

#### Scenario: 켜기까지 기다린다

- **WHEN** `--start`로 배포한다
- **THEN** 배포한 VM이 `running`이 될 때까지 5분을 기다려 `vm web-1: running on NODE`를 쓰고, 꺼진 채 만들어졌으면 stderr에 경고를 쓴다

#### Scenario: 자리마다 주는 CLI 옵션

- **WHEN** `--network nic1=lan --disk-size disk0=20G --disk-size disk2=1G`로, 이어서 `--network a --network b`로 배포한다
- **THEN** 앞의 요청은 `nics: [null, "lan"]`과 `disks: [21474836480, null, 1073741824]`이고, 번호가 없는 뒤의 요청은 준 차례대로 `nics: ["a", "b"]`다
- **AND** `--gpu a100x2`는 `gpus: [{"pool": "a100", "count": 2}]`, `--no-gpu`는 `gpus: []`를 보내고 둘을 함께 주면 오류다
- **AND** `--no-wait`이면 Task를 기다리지 않고 VM마다 Task id를 쓴다

#### Scenario: 웹에서 여러 대를 배포한다

- **GIVEN** 템플릿 `tmpl`의 배포 창에서 이름은 `tmpl-{n}`, 개수는 3, 첫 번호는 1이다
- **WHEN** 둘째 요청이 거절된다
- **THEN** 셋째는 보내지 않고, `tmpl-2`를 배포하지 못했고 1대가 남았다고 알린다
- **AND** 첫 요청이 거절되면 창을 닫지 않고 오류를 보인다
- **AND** 2대 이상인데 이름에 `{n}`이 없거나 같은 호스트 이름을 주면 보내지 않는다

### Requirement: CLI는 템플릿과 연결 복제를 다룬다

CLI의 `template` 묶음은 템플릿을 바꾸고 되돌리고 지우고 배포하며, `template delete`는 되돌리기를 기다린 뒤 VM만 지우고 디스크 볼륨은 남겨야
한다(SHALL).

#### Scenario: 목록

- **WHEN** `template list`를 부른다
- **THEN** 템플릿마다 `NAME DISKS POOL CLONES` 한 줄이고 `CLONES`는 그 디스크를 기반으로 둔 볼륨 수다

#### Scenario: 되돌리기와 지우기

- **WHEN** `template convert`, `template unconvert`, `template delete`를 차례로 부른다
- **THEN** `unconvert`는 `--no-wait`가 없으면 Task를 기다리고, `delete`는 되돌리기 Task가 끝난 뒤 `DELETE /vms/{key}`를 부른다
- **AND** 템플릿이 아닌 VM을 `template delete`하면 아무것도 지우지 않고 `vm delete`를 쓰라고 알린다

#### Scenario: 복제와 평탄화

- **WHEN** `vm clone web web-9 --linked`와 `volume flatten web-1-root`를 부른다
- **THEN** `--linked`는 `linked: true`, `--full`은 `linked: false`로 보내고, 두 명령 모두 Task를 24시간까지 기다린다

#### Scenario: `vm get`의 표시

- **WHEN** 연결 복제가 둘인 템플릿 `tmpl`과, 디스크 0이 `tmpl-root`의 연결 복제인 `web-1`을 `vm get`으로 본다
- **THEN** stderr에 각각 `template: 2 linked clone(s); deploy with `로 시작하는 줄과 `disk0: linked clone of tmpl-root`를 쓴다

### Requirement: 웹 화면은 할 수 없는 템플릿 동작과 평탄화를 까닭과 함께 막는다

웹 화면은 `/templates`에 템플릿마다 디스크·풀·연결 복제 수를 보이고, 서버가 거절할 상태의 바꾸기·되돌리기·지우기·평탄화를 까닭과 함께 막으며,
템플릿 지우기는 되돌리기 Task가 끝난 뒤 VM을 지워야 한다(SHALL).

#### Scenario: 되돌리기와 지우기

- **WHEN** 연결 복제가 없는 템플릿을 되돌리고, 다른 하나를 지운다
- **THEN** 되돌리기는 `DELETE /vms/{key}/template`을 부르고, 지우기는 그 Task를 기다린 뒤 `DELETE /vms/{key}`를 부른다

#### Scenario: 배포할 권한

- **WHEN** `vm.clone`과 `vm.create`는 있고 `vm.config`는 없는 사용자가 연다
- **THEN** 배포 단추는 있고 되돌리기와 지우기는 없다

#### Scenario: 연결할 수 없는 디스크

- **WHEN** 배포 창에서 모두 연결하기를 골랐는데 공유 LVM 디스크가 있다
- **THEN** 배포 요청을 보내지 않고 까닭을 보인다

#### Scenario: 연결 복제가 남았다

- **WHEN** 연결 복제가 있는 템플릿이나, 볼륨 목록을 아직 모르는 템플릿의 메뉴를 연다
- **THEN** 되돌리기와 지우기가 막히고 까닭을 보인다

#### Scenario: 템플릿으로 바꾸기

- **WHEN** VM 메뉴나 상세 머리에서 켜진 VM, 스냅샷·HA·복제 대상·스냅샷 예약이 있는 VM, 디스크가 연결 복제인 VM의 바꾸기를 본다
- **THEN** 저마다의 까닭을 보이고 막는다
- **AND** 스냅샷이나 볼륨 목록을 아직 모르면 그 까닭으로는 막지 않고 서버에 맡긴다

#### Scenario: 볼륨 화면의 평탄화

- **WHEN** 볼륨 화면에서 기반 볼륨 `tmpl-root`, 켜진 VM의 연결 복제 `web-2-root`, 꺼진 VM의 연결 복제 `web-1-root`의 메뉴를 연다
- **THEN** `tmpl-root`에는 평탄화가 없고, `web-2-root`에서는 VM을 먼저 끄라는 까닭으로 막히며, `web-1-root`는 확인을 받은 뒤 `POST /volumes/{key}/flatten`을 부른다
- **AND** 준비되지 않은 볼륨도 막는다

### Requirement: 웹의 복제 카드는 원본과 풀을 자동으로 고른다

웹 화면의 VM 복제 카드는 이름을 `<VM>-clone`으로 채우고 원본과 풀을 자동으로 고르되 사용자가 바꿀 수 있게 하며, 복제할 수 없는 원본이면 요청을 보내지
않고 까닭을 보여야 한다(SHALL).

#### Scenario: 꺼진 VM

- **GIVEN** 꺼진 VM `db`의 디스크가 `local` 풀에 있고, 복제 Task가 돌 노드에서 그 풀을 쓸 수 있다
- **WHEN** 카드를 열어 그대로 Enter를 누른다
- **THEN** 요청 본문은 `{"name": "db-clone", "snapshot": null, "pool": null}`이다

#### Scenario: 켜진 VM

- **GIVEN** 켜진 VM `web`에 준비된 스냅샷 `base`와 더 나중의 `upgraded`가 있다
- **WHEN** 카드를 연다
- **THEN** 원본 기본값은 현재 상태(`snapshot: null`)이고 `upgraded`, `base` 순으로 고를 수 있으며 만드는 중인 스냅샷과 다른 VM의 스냅샷은 빠진다

#### Scenario: 원본 풀을 쓸 수 없다

- **GIVEN** 원본 디스크의 풀은 복제 Task가 돌 노드에 없고, 그 노드의 `local`은 10 GiB, `big`은 900 GiB가 비었다
- **WHEN** 카드를 연다
- **THEN** 풀은 `big`이고 요청의 `pool`도 `big`이다

#### Scenario: 복제할 수 없는 원본

- **WHEN** 켜지거나 꺼지는 중인 VM, 고른 스냅샷이 그새 지워진 카드에서 복제를 누른다
- **THEN** 요청을 보내지 않고 까닭을 보이며, 지워진 스냅샷을 다른 스냅샷으로 바꾸지 않는다

#### Scenario: 여러 대의 이름을 자동으로 정한다

- **WHEN** `db-clone-1`이 이미 있고 복제 이름을 `db-clone`, 수를 3으로 준다
- **THEN** `name`은 `db-clone-2`, `more`는 `["db-clone-3","db-clone-4"]`이고 요청은 하나다

### Requirement: Terraform은 템플릿만 읽는다

Terraform 데이터 소스 `orbivisor_template`은 이름으로 찾은 VM이 템플릿이면 `id`·`memory_mib`·`firmware`·`machine`·`disks`(볼륨 이름)를 돌려주고,
템플릿이 아니면 오류로 끝내야 한다(SHALL).

#### Scenario: 템플릿 읽기

- **GIVEN** 메모리 384 MiB인 템플릿 `acc-base`가 있다
- **WHEN** `data "orbivisor_template"`으로 읽는다
- **THEN** `memory_mib`는 `384`다

#### Scenario: 보통 VM

- **WHEN** 템플릿이 아닌 VM의 이름을 준다
- **THEN** `VM "web" is not a template`이라는 오류로 끝난다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 꺼지고 딸린 것이 없는 VM만 템플릿으로 바꾼다 | `crates/orbivisor-api/src/vms.rs::convert_template` `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/ipam.rs::assign` `crates/orbivisor-api/src/snapshots.rs::check_no_export_task` `crates/orbivisor-api/src/vms.rs::check_template_spec` `crates/orbivisor-api/src/snapshots.rs::check_not_busy` `crates/orbivisor-api/src/snapshots.rs::check_no_snapshot_task` `crates/orbivisor-api/src/vms.rs::convert_with_tools` `crates/orbivisor-api/src/tasks/agent_inject.rs::template` `crates/orbivisor-api/src/ft_api.rs::holds` `crates/orbivisor-api/src/ft_api.rs::check_op` `crates/orbivisor-types/src/ft.rs::ft_allows` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/ft_api.rs::check_conflicts` `crates/orbivisor-types/src/ft.rs::ft_conflicts` `crates/orbivisor-api/src/vms.rs::check_convertible` `crates/orbivisor-api/src/ft_api.rs::check_edit` | `crates/orbivisor-api/tests/templates_api.rs::convert_and_unconvert_a_template` `crates/orbivisor-api/tests/templates_api.rs::busy_vms_are_not_converted_and_templates_are_not_reverted` `crates/orbivisor-api/tests/template_tools.rs::the_agent_is_added_before_the_vm_becomes_a_template` `crates/orbivisor-api/tests/template_tools.rs::a_disk_that_cannot_take_the_agent_stays_a_vm` `crates/orbivisor-api/tests/template_tools.rs::refused_before_a_task_is_made` `crates/orbivisor-api/tests/containers.rs::unsupported_actions_say_so` `crates/orbivisor-types/src/ft.rs::ft_conflicts` | 시험 |
| 템플릿의 디스크 목록과 표시는 `PUT`으로 바뀌지 않는다 | `crates/orbivisor-api/src/vms.rs::update_vm` `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/vms.rs::check_template_spec` | `crates/orbivisor-api/tests/templates_api.rs::templates_are_immutable` | 시험 |
| 연결 복제가 남은 템플릿은 되돌리지 않는다 | `crates/orbivisor-api/src/tasks/clone.rs::create_vm` `crates/orbivisor-api/src/tasks/template.rs::untemplate` `crates/orbivisor-api/src/vms.rs::untemplate_vm` `crates/orbivisor-api/src/snapshots.rs::check_no_untemplate_task` `crates/orbivisor-api/src/volumes.rs::linked_clones` `crates/orbivisor-api/src/volumes.rs::template_in_use_message` | `crates/orbivisor-api/tests/templates_api.rs::convert_and_unconvert_a_template` `crates/orbivisor-api/tests/templates_api.rs::an_unfinished_untemplate_blocks_start_update_and_delete` `crates/orbivisor-api/src/volumes.rs::linked_clone_messages_list_three_names` | 시험 |
| 되돌리기는 기반을 푼 뒤 표시를 지운다 | `crates/orbivisor-api/src/tasks/template.rs::untemplate` `crates/orbivisor-driver/src/storage/zfs.rs::release_base` `crates/orbivisor-driver/src/storage/rbd.rs::release_base` | `crates/orbivisor-api/tests/templates.rs::untemplate_releases_the_bases_once_no_clone_is_left` `crates/orbivisor-api/tests/templates.rs::untemplate_skips_disks_whose_node_or_pool_is_gone` `crates/orbivisor-api/tests/sdn.rs::untemplating_onto_a_full_subnet_warns` | 시험 |
| 되돌리기와 배포가 엇갈리면 나중에 쓴 쪽이 물러난다 | `crates/orbivisor-api/src/tasks/template.rs::recheck_clones` `crates/orbivisor-api/src/tasks/template.rs::recheck_unfinished` `crates/orbivisor-api/src/tasks/clone.rs::clone` | `crates/orbivisor-api/tests/templates.rs::untemplate_backs_off_when_a_deploy_records_a_clone_meanwhile` `crates/orbivisor-api/tests/templates.rs::a_deploy_backs_off_when_the_template_is_converted_back_meanwhile` `crates/orbivisor-api/tests/templates.rs::untemplate_of_a_converted_vm_still_checks_the_clones` `crates/orbivisor-api/tests/templates.rs::an_interrupted_untemplate_reports_remaining_clones` | 시험 |
| 템플릿의 Task는 디스크에 닿는 노드에서 돈다 | `crates/orbivisor-api/src/snapshots.rs::template_node` | `crates/orbivisor-api/tests/templates_api.rs::templates_whose_last_node_is_gone_or_offline_still_run_tasks` | 시험 |
| 새 기능을 쓰는 요청은 모든 노드가 알 때만 받는다 | `crates/orbivisor-api/src/snapshots.rs::plan_clone` `crates/orbivisor-api/src/snapshots.rs::overrides` `crates/orbivisor-api/src/vms.rs::convert_template` `crates/orbivisor-api/src/vms.rs::untemplate_vm` `crates/orbivisor-api/src/volumes.rs::flatten_volume` `crates/orbivisor-api/src/vms.rs::convert_with_tools` `crates/orbivisor-api/src/snapshots.rs::check_auto_snapshot` | `crates/orbivisor-api/tests/templates_api.rs::old_nodes_refuse_template_requests` `crates/orbivisor-api/tests/template_tools.rs::needs_every_node_to_know_it` `crates/orbivisor-api/tests/snapshot_tasks.rs::clone_without_the_feature_needs_a_stopped_vm` `crates/orbivisor-api/tests/snapshot_tasks.rs::many_clones_are_checked_first` | 시험 |
| 복제는 지정한 스냅샷이나 현재 상태를 쓴다 | `crates/orbivisor-api/src/snapshots.rs::clone_vm` `crates/orbivisor-api/src/snapshots.rs::plan_clone` `crates/orbivisor-api/src/snapshots.rs::check_not_busy` `crates/orbivisor-api/src/tasks/clone.rs::clone` `crates/orbivisor-api/src/snapshots.rs::check_many` `crates/orbivisor-api/src/snapshots.rs::check_auto_snapshot` `crates/orbivisor-api/src/tasks/clone_snapshot.rs::run` `crates/orbivisor-api/src/tasks/clone.rs::clone_all` `crates/orbivisorctl/src/cli.rs::vm` `crates/orbivisorctl/src/cli.rs::batch_names` `crates/orbivisor-api/src/tasks/clone_snapshot.rs::settle_every` `crates/orbivisor-api/src/tasks/clone_snapshot.rs::settle_finished` `crates/orbivisor-api/src/fence.rs::require_inside` `crates/orbivisor-api/src/ft_api.rs::holds` `crates/orbivisor-api/src/ft_api.rs::check_op` `crates/orbivisor-types/src/ft.rs::ft_allows` `crates/orbivisor-api/src/tasks.rs::create_task_with_id` `crates/orbivisor-api/src/shares.rs::check_vm` | `crates/orbivisor-api/tests/clones.rs::clone_records_a_task_on_the_source_vm` `crates/orbivisor-api/tests/snapshot_tasks.rs::clone_goes_through_a_temporary_snapshot_whatever_the_power` `crates/orbivisor-api/tests/clones.rs::clone_validates_request` `crates/orbivisor-api/tests/clones.rs::clone_fails_cleanly_when_the_source_is_gone` `crates/orbivisor-api/tests/snapshot_tasks.rs::many_clones_come_from_one_snapshot` `crates/orbivisor-api/tests/snapshot_tasks.rs::a_failure_keeps_the_clones_already_made` `crates/orbivisor-api/tests/snapshot_tasks.rs::many_clones_are_checked_first` `crates/orbivisor-api/tests/ft_api.rs::only_names_and_power_can_change` `crates/orbivisor-api/tests/clones.rs::running_vm_clones_on_its_node` `crates/orbivisor-api/tests/shares.rs::copies_need_share_use_and_the_vm_stays_in_its_cluster` | 시험 |
| 원본의 복제 권한과 새 VM을 둘 곳의 권한을 함께 본다 | `crates/orbivisor-api/src/snapshots.rs::plan_clone` `crates/orbivisor-api/src/authz/mod.rs::require_new` `crates/orbivisor-api/src/vms.rs::check_allowed_addresses` `crates/orbivisor-api/src/cpu.rs::check_flag_privilege` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-types/src/authz_eval.rs::shared_privileges` `crates/orbivisor-api/src/containers.rs::check_privilege` `crates/orbivisor-api/src/tasks/clone.rs::clone` | `crates/orbivisor-api/tests/clones.rs::cloning_needs_vm_and_volume_write` `crates/orbivisor-api/tests/templates_api.rs::deploy_requests_are_checked_up_front` `crates/orbivisor-types/src/authz_eval.rs::space_members_use_shared_resources` `crates/orbivisor-api/tests/shared_resources.rs::space_members_use_shared_networks_pools_and_templates` `crates/orbivisor-api/tests/nic_allowed_addresses.rs::setting_allowed_addresses_needs_network_config` `crates/orbivisor-api/tests/containers.rs::creating_a_container_needs_its_own_privilege` `crates/orbivisor-api/tests/containers.rs::a_clone_of_an_older_snapshot_keeps_the_isolation_of_now` | 시험 |
| 새 VM은 확인한 폴더에 들고 그 할당량을 쓴다 | `crates/orbivisor-api/src/snapshots.rs::plan_clone` `crates/orbivisor-api/src/quota.rs::precheck` | `crates/orbivisor-api/tests/permissions.rs::migrate_pools_isos_and_clone_folders_are_checked` `crates/orbivisor-api/tests/quotas.rs::clone_and_restore_are_checked_before_the_task` | 시험 |
| 원본이 가리키는 것이 모두 있어야 복제한다 | `crates/orbivisor-api/src/snapshots.rs::plan_clone` `crates/orbivisor-api/src/tasks/clone.rs::clone` | `crates/orbivisor-api/tests/clones.rs::clone_needs_the_networks_of_the_source_spec` `crates/orbivisor-api/tests/clones.rs::clone_needs_the_security_groups_of_the_source_spec` `crates/orbivisor-api/tests/clones.rs::clone_validates_request` `crates/orbivisor-api/tests/clones.rs::clone_fails_when_the_target_pool_is_no_longer_ready` | 시험 |
| 연결 복제는 템플릿의 디스크와 같은 풀에만 만든다 | `crates/orbivisor-api/src/tasks/clone.rs::unlinkable` `crates/orbivisor-api/src/tasks/clone.rs::clone` `crates/orbivisor-api/src/snapshots.rs::plan_clone` `crates/orbivisor-types/src/storage.rs::pool_supports_linked_clones` `crates/orbivisor-api/src/tasks/clone.rs::linked_format` `web/src/templates/templates.ts::poolSupportsLinkedClones` `web/src/templates/templates.ts::linkableDisks` | `crates/orbivisor-api/tests/templates.rs::disks_that_cannot_link_fall_back_to_a_full_copy` `crates/orbivisor-api/tests/templates.rs::linked_clones_need_a_template` `crates/orbivisor-api/tests/templates_api.rs::deploy_requests_are_checked_up_front` `crates/orbivisor-types/src/storage.rs::cephfs_is_a_shared_file_pool` | 시험 |
| 연결 복제는 기반을 먼저 기록하고 데이터를 함께 쓴다 | `crates/orbivisor-api/src/tasks/clone.rs::clone` `crates/orbivisor-api/src/tasks/clone.rs::linked_format` `crates/orbivisor-driver/src/storage.rs::link_clone` `crates/orbivisor-driver/src/storage/lvm.rs::link_clone` `crates/orbivisor-driver/src/storage/zfs.rs::link_clone` `crates/orbivisor-driver/src/storage/rbd.rs::link_clone` `crates/orbivisor-driver/src/storage/storages.rs::Kind::of` | `crates/orbivisor-api/tests/templates.rs::a_linked_deploy_records_the_base_and_applies_the_overrides` `crates/orbivisor-driver/tests/dir_storage.rs::linked_clones_share_the_base_through_a_relative_backing_path` `crates/orbivisor-driver/tests/lvm_storage.rs::linked_clones_are_thin_snapshots_of_the_base` `crates/orbivisor-driver/tests/zfs_storage.rs::linked_clones_are_clones_of_the_base_snapshot` `crates/orbivisor-driver/tests/rbd_storage.rs::linked_clones_are_clones_of_the_protected_base_snapshot` | 시험 |
| 전체 복사는 대상 풀이 담는 형식으로 쓴다 | `crates/orbivisor-api/src/tasks/clone.rs::copy_format` `crates/orbivisor-api/src/tasks/clone.rs::clone` `crates/orbivisor-types/src/storage.rs::pool_is_block` `crates/orbivisor-types/src/storage.rs::pool_is_file` | `crates/orbivisor-api/src/tasks/clone.rs::copies_take_the_format_the_target_pool_holds` `crates/orbivisor-api/tests/clones.rs::clone_between_lvm_and_file_pools_takes_the_target_format` `crates/orbivisor-api/tests/containers.rs::a_clone_is_a_container_with_its_own_identity` | 시험 |
| 배포가 바꾸는 값은 요청 때 원본에 적용해 검사한다 | `crates/orbivisor-api/src/snapshots.rs::plan_clone` `crates/orbivisor-api/src/vms.rs::check_not_witness` `crates/orbivisor-api/src/vms.rs::check_node_arch` `crates/orbivisor-api/src/snapshots.rs::overrides` `crates/orbivisor-types/src/template.rs::apply_overrides` `crates/orbivisor-types/src/template.rs::grown_disks` `crates/orbivisor-api/src/volumes.rs::public_task` | `crates/orbivisor-api/tests/templates_api.rs::deploy_from_a_template_with_overrides` `crates/orbivisor-api/tests/templates_api.rs::deploy_requests_are_checked_up_front` `crates/orbivisor-api/tests/gpu_moves.rs::a_deploy_sets_or_drops_the_gpu_claim` | 시험 |
| 새 VM은 정체와 배치를 새로 받는다 | `crates/orbivisor-api/src/tasks/clone.rs::clone` `crates/orbivisor-api/src/tasks/clone.rs::create_vm` `crates/orbivisor-api/src/tasks/clone.rs::volume_name` `crates/orbivisor-api/src/ipam.rs::strip_sdn_nic_config` `crates/orbivisor-api/src/tasks/container.rs::adopt` `crates/orbivisor-api/src/tasks/agent_inject.rs::check_personalise` `crates/orbivisor-api/src/ft_api.rs::check_op` `crates/orbivisor-types/src/ft.rs::ft_allows` | `crates/orbivisor-api/tests/clones.rs::clone_copies_disks_into_a_new_stopped_vm` `crates/orbivisor-api/src/tasks/clone.rs::volume_name_joins_cuts_and_numbers` `crates/orbivisor-api/tests/clones.rs::clones_get_new_sdn_addresses` `crates/orbivisor-api/tests/sdn.rs::clones_take_requested_addresses` `crates/orbivisor-api/tests/clones.rs::a_clone_drops_an_ha_group_that_no_longer_exists` `crates/orbivisor-api/tests/gpu_moves.rs::a_clone_keeps_the_gpu_claim_without_the_device` `crates/orbivisor-api/tests/clones.rs::a_clone_does_not_take_the_replication_targets` `crates/orbivisor-api/tests/clones.rs::a_clone_keeps_the_cdroms_and_cloud_init` `crates/orbivisor-api/tests/clones.rs::a_clone_keeps_the_pinning_only_when_every_node_knows_placement` `crates/orbivisor-api/tests/containers.rs::a_clone_is_a_container_with_its_own_identity` `crates/orbivisor-api/tests/containers.rs::a_guest_root_is_personalised_by_the_helper` `crates/orbivisor-api/tests/containers.rs::a_node_without_helpers_says_so_before_copying` | 시험 |
| UEFI 변수는 복사하고 TPM은 새로 준다 | `crates/orbivisor-api/src/tasks/clone.rs::clone` `crates/orbivisor-api/src/tasks/firmware.rs::new_tpm_warning` | `crates/orbivisor-api/tests/clones.rs::clone_copies_disks_into_a_new_stopped_vm` `crates/orbivisor-api/tests/vtpm_tasks.rs::clones_get_a_new_tpm_with_a_warning` | 시험 |
| 물려받은 고정 주소를 자동 할당으로 바꾸고 남는 호스트 이름을 알린다 | `crates/orbivisor-api/src/tasks/clone.rs::identity_warning` `crates/orbivisor-api/src/tasks/clone.rs::kept_identity` `crates/orbivisor-api/src/tasks/clone.rs::automatic_addresses` `crates/orbivisor-api/src/tasks/clone.rs::clone` | `crates/orbivisor-api/tests/clones.rs::a_clone_keeps_the_cdroms_and_cloud_init` | 시험 |
| 켜라고 한 새 VM은 놓을 노드가 있을 때만 켠다 | `crates/orbivisor-api/src/tasks/clone.rs::start_node` `crates/orbivisor-api/src/tasks/clone.rs::clone` | `crates/orbivisor-api/tests/templates.rs::a_deploy_with_start_places_and_starts_the_vm` | 시험 |
| 암호화 디스크의 복제본도 암호화한다 | `crates/orbivisor-api/src/tasks/clone.rs::clone` `crates/orbivisor-api/src/tasks.rs::fresh_encryption` `crates/orbivisor-api/src/vm_exports.rs::is_file_pool` | — | 코드 |
| 실패한 복제의 미완성 자원은 지운다 | `crates/orbivisor-api/src/tasks/clone.rs::discard` `crates/orbivisor-api/src/tasks.rs::cleanup` `crates/orbivisor-api/src/tasks/clone.rs::clone` | `crates/orbivisor-api/tests/clones.rs::failed_copy_removes_the_volumes_already_made` `crates/orbivisor-api/tests/clones.rs::name_taken_during_the_copy_removes_volumes_and_uefi_vars` | 시험 |
| 복제하는 동안 원본을 바꾸지 않는다 | `crates/orbivisor-api/src/snapshots.rs::check_no_snapshot_task` `crates/orbivisor-api/src/tasks.rs::queue` | `crates/orbivisor-api/tests/clones.rs::unfinished_clone_blocks_power_and_changes_of_the_source` `crates/orbivisor-api/tests/clones.rs::unfinished_clone_blocks_deleting_the_source` `crates/orbivisor-api/tests/clones.rs::snapshot_delete_waits_for_a_clone_of_the_same_vm` | 시험 |
| 복제에 레이블과 설명을 붙인다 | `crates/orbivisor-api/src/snapshots.rs::with_k8s_fields` `crates/orbivisor-api/src/snapshots.rs::plan_clone` | `crates/orbivisor-api/tests/clones.rs::clone_labels_the_new_vm_and_its_disks` | 시험 |
| 쓰이지 않는 연결 복제만 평탄화한다 | `crates/orbivisor-api/src/volumes.rs::flatten_volume` `crates/orbivisor-api/src/volumes.rs::check_flatten_space` `crates/orbivisor-types/src/storage.rs::pool_is_block` | `crates/orbivisor-api/tests/templates_api.rs::flatten_through_the_api` | 시험 |
| 평탄화는 기반과 떼고 기록을 지운다 | `crates/orbivisor-api/src/tasks/template.rs::flatten` `crates/orbivisor-api/src/tasks.rs::execute` `crates/orbivisor-driver/src/storage.rs::flatten_volume` `crates/orbivisor-driver/src/storage/zfs.rs::flatten_volume` `crates/orbivisor-driver/src/storage/rbd.rs::flatten_volume` | `crates/orbivisor-api/tests/templates.rs::flatten_detaches_the_clone_and_drops_its_base` `crates/orbivisor-driver/tests/dir_storage.rs::interrupted_flatten_can_be_redone` | 시험 |
| CLI와 웹은 여러 대를 같은 설정으로 차례로 배포한다 | `crates/orbivisorctl/src/template.rs::deploy` `crates/orbivisorctl/src/template.rs::deploy_names` `crates/orbivisorctl/src/template.rs::check_identity` `crates/orbivisorctl/src/template.rs::wait_running` `crates/orbivisorctl/src/template.rs::by_index` `web/src/templates/create/DeployCreate.tsx::deploySpec` `web/src/templates/templates.ts::deployNames` | `crates/orbivisorctl/src/template.rs::names_from_a_pattern` `crates/orbivisorctl/src/template.rs::bulk_deploy_refuses_fixed_identity` `crates/orbivisorctl/src/template.rs::deploy_body_has_only_given_values` `crates/orbivisorctl/src/template.rs::deploy_body_sets_or_drops_gpus` `web/src/templates/TemplatesPage.test.tsx` | 시험 |
| CLI는 템플릿과 연결 복제를 다룬다 | `crates/orbivisorctl/src/template.rs::template` `crates/orbivisorctl/src/template.rs::template_rows` `crates/orbivisorctl/src/template.rs::volume_flatten` `crates/orbivisorctl/src/template.rs::linked_value` `crates/orbivisorctl/src/template.rs::template_lines` | `crates/orbivisorctl/src/template.rs::template_list_rows` `crates/orbivisorctl/src/template.rs::linked_flags` | 시험 |
| 웹 화면은 할 수 없는 템플릿 동작과 평탄화를 까닭과 함께 막는다 | `web/src/templates/TemplatesPage.tsx::TemplatesPage` `web/src/templates/templates.ts::revertReason` `web/src/templates/templates.ts::convertReason` `web/src/vms/VmMenu.tsx::useTemplateReasons` `web/src/templates/create/deploy.ts::deployProblems` `web/src/storage/VolumesPage.tsx::VolumesPage` | `web/src/templates/TemplatesPage.test.tsx` `web/src/templates/templates.test.ts` `web/src/storage/VolumesPage.test.tsx` | 시험 |
| 웹의 복제 카드는 원본과 풀을 자동으로 고른다 | `web/src/templates/create/CloneCard.tsx::CloneCard` `web/src/vms/VmCloneDialog.tsx::cloneNode` | `web/src/vms/VmCloneDialog.test.tsx` | 시험 |
| Terraform은 템플릿만 읽는다 | `terraform/internal/datasources/datasources.go` | `terraform/internal/provider/acc_test.go::TestAccTemplateDataSource` | 시험 |

## 확인 메모

- **439f0bb0 대조** — 공유 폴더를 참조하는 VM 복제 조건을 반영했다. 복제 권한의 거절 경로를 API 시험과 대조했다.

- `Q-270`은 `0be4bc3d`에서 해소됐다. 단일 복제도 실행기의 전체 제한 시간에서 제외된다. [Task의 시간 제한](../tasks/spec.md)과 `crates/orbivisor-api/tests/clones.rs::a_clone_may_take_longer_than_the_task_timeout`을 참고한다.

- **계보**:
  - 계획 194 1부에서 CephFS를 연결 복제와 전체 복사의 파일 풀로 분류했다.
  - 계획 11(설계 `docs/superpowers/specs/2026-10-26-snapshots-design.md`)이 VM 복제 `vm-clone`을 만들었다.
  - 계획 58(설계 `docs/superpowers/specs/2026-11-17-templates-linked-clones-design.md`)이 템플릿, 연결 복제, 배포 덮어쓰기, 평탄화와 기능
    `templates`를 만들었다. 노드 사이 엇갈림의 물러나기, `template_node`, 끊긴 되돌리기의 보고는 이 계획의 리뷰 두 번에서 더해졌다.
  - 계획 94가 배포의 `gpus`와 기능 `deploy-gpus`를 더했다. SDN 주소, 폴더와 할당량, vTPM, 암호화, 쿠버네티스 레이블은 저마다의 계획이 같은
    복제 길에 칸과 검사를 더한 것이다.
  - 계획 96-8은 꺼진 디스크에 설치한 뒤 변환하는 작업을, 157과 162는 임시 스냅샷과 여러 대 복제를 추가했다. 설계 176 §§4·6은 현재 격리와 쓰기 도우미를 정한다.
- **실기 확인**: 계획 58은 LVM-thin·ZFS·RBD·공유 LVM·NFS의 연결 복제 흐름과 실제 Ubuntu 24.04 게스트(템플릿 → 연결 복제 2대 → 부팅 → 평탄화)를
  CI 탐침에서 확인했다고 적었다. 실험실의 두 노드에서는 바이너리를 바꾼 뒤 빈 `template list`만 보았다. 계획 94는 진짜 GPU로 시험하지
  않는다고 밝혔으므로 "GPU 청구"와 "사라진 HA 그룹과 GPU 장치"의 GPU 부분은 실기 미확인이다.
- **문서와 코드의 차이**:
  - `docs/guide/vms.md`의 템플릿과 링크드 클론 표는 디렉터리·NFS만 qcow2 겹층으로 적었다. `linked_format`은 CephFS에도 같은 형식을 쓴다.
  - `docs/guide/vms.md` 템플릿과 링크드 클론, 바꾸기 조건 — 평탄화 Task가 있으면 409 `vm_busy` — 바꾸기는 `volume-flatten`을 보지 않는다.
    평탄화가 끝나기 전에는 `base`가 남아 있어 400 `volume … is a linked clone`으로 거절한다.
  - 같은 절의 바꾸기·평탄화 조건 — 409로 `vm_running`·`vm_busy`·`vm_has_snapshots`·`no_capacity`를 든다 — 내보내는 중이면 409 `vm_exporting`, 라이브
    복원 중이면 409 `vm_restoring`, 만드는 중인 볼륨의 평탄화면 409 `volume_not_ready`로도 거절한다.
  - 같은 절의 덮어쓰기 — API 본문의 칸으로 `linked`·`node`·`vcpus`·`memory_mib`·`nics`·`disks`·`cloud_init`·`start`를 든다 — `ips`, `folder`, CPU 모델·플래그·배치
    칸, `labels`, `description`, `scsi_controller`, `gpus`도 받는다.
  - 같은 절의 여러 대 배포 — `--ci-hostname`·정적 `--ci-ip`/`--ci-ip6`을 거절한다 — CLI는 `--ip`도 거절한다.
  - 설계 §3 — 되돌리기 Task의 노드는 `vm_node` — 코드는 `template_node`다(계획 58 리뷰 1에서 바뀌었고 §15에 기록).
  - 같은 설계의 유지 보수·비우기 — 로컬 풀 템플릿의 노드가 오프라인이면 배포는 409다 — 볼륨이 있는 노드가 클러스터에 있으면 202로 Task를 만들고 그 노드가
    돌아오기를 기다린다.
  - 복제·배포의 켜기가 실패하지 않고 꺼진 채 경고하는 것은 이미 대장의 D-7이다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - CephFS의 raw 기반 연결 가능 여부는 형식 시험이 단언한다. qcow2 기반, 웹의 판정, 실제 겹층과 상대 경로, 전체 복사 형식, 새 키와 평탄화 제한은 CephFS에 대해 코드로 확인했다.
  - 일반 변환의 `ft_conflict`와 도구 포함 변환의 `ft_active`, `paused`인 원본의 복제 거절, 새 VM의 `spec.ft` 초기화는 코드로 확인했다. `ft_conflicts`는 `template` 충돌을, `only_names_and_power_can_change`는 이중화를 켠 원본의 복제 거절을 단언한다.
  - 울타리 밖 원본의 분기, 복제 완료 뒤 정리 경고와 담당 노드 결정, 다음 복제 전 작업 상태 재확인은 코드에서 대조했다.
  - 감사 설명(`vm template …`, `vm untemplate …`, `vm clone …`, `volume flatten …`)을 단언하는 시험은 찾지 못했다.
  - 꺼지고 딸린 것이 없는 VM만 템플릿으로 바꾼다: 주소를 놓는 것, "라이브 복원이나 내보내기 중이다", "revision이 다르다".
  - 템플릿의 디스크 목록과 표시는 `PUT`으로 바뀌지 않는다: `replication`·`snapshot_schedule`의 400, "처음부터 템플릿으로 만든다".
  - 템플릿의 Task는 디스크에 닿는 노드에서 돈다: "로컬 디스크가 있는 노드가 오프라인이다".
  - 새 기능을 쓰는 요청은 모든 노드가 알 때만 받는다: "칸마다의 기능"(`deploy-gpus` 포함).
  - 복제는 지정한 스냅샷이나 현재 상태를 쓴다: 라이브 복원·내보내기 중인 VM.
  - 원본의 복제 권한과 새 VM을 둘 곳의 권한을 함께 본다: 새 폴더의 `vm.create`·`network.assign`·풀 권한이 없을 때의 거절, `folder` 없는 400
    `folder_required`, 복제의 `cpu_flag_restricted`, "바꾸기·되돌리기·평탄화의 권한".
  - 원본이 가리키는 것이 모두 있어야 복제한다: 없어진 네트워크를 `nics`로 바꾼 복제.
  - 배포가 바꾸는 값은 요청 때 원본에 적용해 검사한다: "VM을 돌릴 수 없는 노드", 별칭의 고정, 비밀번호 칸의 `********`.
  - 새 VM은 정체와 배치를 새로 받는다: "준 주소를 그새 다른 VM이 받았다", "NIC를 주소를 관리하는 네트워크로 옮긴다".
  - 물려받은 고정 주소를 자동 할당으로 바꾸고 남는 호스트 이름을 알린다: "배포 때 새로 줬다".
  - 연결 복제가 남은 템플릿은 되돌리지 않는다: 붙지 않은 연결 복제를 볼륨 이름으로 적는 것(이름을 셋까지 줄이는 것은 단위 시험이 있다).
  - 되돌리기는 기반을 푼 뒤 표시를 지운다: "풀 것이 없는 디스크"의 풀이 없어진 경우(노드가 빠진 경우만 단언한다).
  - 새 VM은 확인한 폴더에 들고 그 할당량을 쓴다: 연결 복제의 디스크 크기를 세는 것. 시험은 VM 수 한도만 본다.
  - 연결 복제는 템플릿의 디스크와 같은 풀에만 만든다: 다른 `pool`과 `linked: true`를 함께 준 거절.
  - 연결 복제는 기반을 먼저 기록하고 데이터를 함께 쓴다: "기반이 지워지는 중이다". "블록 풀"은 실제 백엔드가 있어야 도는 시험이다.
  - 실패한 복제의 미완성 자원은 지운다: "만들어졌는지 모른다".
  - 쓰이지 않는 연결 복제만 평탄화한다: 블록 풀의 디스크는 스냅샷이 있어도 막지 않는 것, "볼륨이나 VM이 바쁘다".
  - 평탄화는 기반과 떼고 기록을 지운다: "큰 디스크".
  - CLI와 웹은 여러 대를 같은 설정으로 차례로 배포한다: CLI에서 하나가 거절된 뒤 멈추는 것, 꺼진 채 만들어졌을 때의 경고. `--no-wait`의 출력, 웹의 첫 요청이 거절된 경우. 켜기까지 기다린 출력은 실제
    백엔드 시험의 공통 흐름(`crates/orbivisord/tests/common/mod.rs::linked_clone_flow`)이 본다.
  - CLI는 템플릿과 연결 복제를 다룬다: 템플릿이 아닌 VM의 `template delete`, 24시간 기다리기.
  - 웹 화면은 할 수 없는 템플릿 동작과 평탄화를 까닭과 함께 막는다: 되돌리기 단추가 부르는 요청(지우기의 차례는 시험이 있다), 준비되지 않은 볼륨의 평탄화.
  - Terraform은 템플릿만 읽는다: "보통 VM". 수용 시험은 `memory_mib`만 단언한다.
  - `vm clone`에서 확장한 이름을 한 요청으로 보내는 것과 여러 대의 폴더 사용량 합산은 코드로 확인했다. 이전 스냅샷의 격리는 복제 수락까지 단언하고 결과 스펙은 실행기에서 확인했다.
- **다루지 않는 것**:
  - 이중화 설정과 보조 사본의 수명은 `vm-ft`에서 다룬다.
  - 템플릿 켜기 거절과 되돌리는 동안의 전원 거절, 평탄화 중 켜기를 기다리는 것은 `vm-power`, 되돌리는 동안의 고치기·지우기와 템플릿 지우기 거절은
    `vm-config`, 템플릿의 디스크 붙이기·떼기는 `vm-disks`, 템플릿의 스냅샷은 `vm-snapshots`, 템플릿에 ISO 넣기 거절은 `install-media`, 템플릿 옮기기 거절은 `live-migration`과
    `local-replication`이다.
  - 기반·템플릿 디스크 볼륨의 지우기·늘리기 거절과 `POST /volumes`의 `base` 거절은 `volumes`, 볼륨 스냅샷에서 만드는 볼륨(연결 복제가 아니라 전체 복사)은
    `volume-snapshots`, 연결 복제 볼륨 옮기기는 `volume-move`다.
  - 공유 디스크가 있는 VM의 템플릿·복제 거절은 `shared-disks`, 공유 LVM의 형식과 잠금은 `shared-lvm`, 암호화 전환과 키는 `disk-encryption`과
    `key-providers`다.
  - 켤 노드를 고르는 규칙과 한도는 `overcommit`·`placement-rules`, SDN 주소를 고르는 규칙은 `ipam-dhcp`, GPU 청구의 검사는 `vm-gpus`, 폴더
    할당량의 셈은 `folder-quotas`, 유효 권한의 셈은 `effective-permissions`다. 되돌리면 상한을 넘는 템플릿이 표시를 지우는 쓰기를
    거절당해 템플릿으로 남는 것은 `folder-quotas`다(대장 `Q-713`).
  - 카탈로그 이미지에서 템플릿을 만드는 것은 `image-library`, 웹에서 템플릿을 바탕으로 새 VM을 만드는 화면은 `vm-create-wizard`,
    여러 VM을 골라 한꺼번에 하는 동작은 `vm-config`, 여러 대 만들기는 `vm-batch`, 백업에서 새 VM을 만드는 것은 `backup-restore`다.
  - Task의 줄, 취소, 재시작, 비밀번호 가림의 공통 규칙은 `tasks`다.
  - 복제·배포로 만든 VM이 원본의 강화 표시를 따르는 것은 `hardened-vm`, 기밀 설정을 물려받는 것은 `confidential-vm`이다.
  - 컨테이너 생성·격리 기준은 `containers`에 둔다.
- **남은 의문**:
  - 결함 의심(대장 `Q-880`·`Q-916`): 배포의 덮어쓰기가 VM 만들기의 기밀 충돌 검사와 강화 요구 검사를 거치지 않는다. 지금 동작과 의심하는 까닭은 `confidential-vm`과 `hardened-vm`에 있고, 고칠 자리는
    여기다. 앵커 — `crates/orbivisor-api/src/snapshots.rs::plan_clone`, `crates/orbivisor-types/src/template.rs::apply_overrides`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 스냅샷에서 복제하면 스냅샷을 찍을 때의 폴더에 든다. 지금 동작 — `folder`를 주지 않으면 스냅샷에 담긴 스펙의 폴더로 권한과 할당량을 보고 Task에
    적으므로, 찍은 뒤 VM을 옮겼으면 새 VM은 옛 폴더에 든다. 의심하는 까닭 — 폴더 설계의 리뷰 1 기록은 스냅샷 복제가 스냅샷 때 폴더로 가던 것을 막는다고 하고,
    안내서는 복제가 원본 VM의 폴더라고 하며, 스냅샷 되돌리기는 지금 폴더를 지킨다. 앵커 — `crates/orbivisor-api/src/snapshots.rs::plan_clone`,
    견줄 곳 `crates/orbivisor-api/src/tasks/snapshot.rs::write_reverted_spec`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 켜면서 복제하면 폴더의 GPU 할당량을 보지 않는다. 지금 동작 — `start: true`면 복제 Task가 `power: running`인 새 VM을 만들지만 요청과 Task 모두
    GPU 할당량을 세지 않아 상한을 넘겨 켠다. 의심하는 까닭 — 안내서는 켜진 채 만들기도 세어 409 `quota_exceeded`라고 하고 `POST /vms`와 켜기는 그렇게 한다. 상태
    머신도 이 칸을 세지 않는다. 앵커 — `crates/orbivisor-api/src/tasks/clone.rs::start_node` `crates/orbivisor-api/src/quota.rs::check_gpu_start`.
    코드로만 확인, 재현하지 않음.
  - 결함 의심: `vm.delete`가 없는 사용자가 템플릿을 지우면 보통 VM으로 풀린 채 남는다. 지금 동작 — `/templates`의 지우기는 `vm.config`만 있으면 보이고, 되돌리기
    Task를 마친 뒤 부르는 `DELETE /vms/{key}`가 403이다. CLI `template delete`도 같은 차례다. 의심하는 까닭 — VM 메뉴의 지우기는 `vm.delete`로 숨기고, 이 화면은
    일부만 하고 실패한다. 앵커 — `web/src/templates/TemplatesPage.tsx::TemplatesPage` `crates/orbivisorctl/src/template.rs::template`.
    코드로만 확인, 재현하지 않음.
  - 결함 의심: LVM-thin 연결 복제의 평탄화를 쓰지 않을 자리 때문에 거절한다. 지금 동작 — 풀 종류를 가리지 않고 빈 공간이 기반의 할당량보다 작으면 409
    `no_capacity`다. 의심하는 까닭 — LVM-thin의 평탄화는 볼륨이 있는지만 보고 데이터를 옮기지 않으며 안내서의 표도 할 일이 없다고 한다. 앵커 —
    `crates/orbivisor-api/src/volumes.rs::check_flatten_space` `crates/orbivisor-driver/src/storage/lvm.rs::flatten_volume`. 코드로만 확인, 재현하지 않음.
  - 결함 의심: 웹 복제 카드가 서버와 다른 노드를 기준으로 풀을 고른다. 지금 동작 — 놓인 적 없는 VM의 첫 디스크가 공유 풀에 있으면 서버는 요청을 받은 노드부터
    풀을 쓸 수 있는 온라인 노드를 고르지만, 웹은 볼륨을 만든 노드를 고른다. 의심하는 까닭 — 웹 함수의 주석은 서버의 `vm_node`와 같다고 한다. 앵커 —
    `web/src/vms/VmCloneDialog.tsx::cloneNode` `crates/orbivisor-api/src/snapshots.rs::vm_placement`. 코드로만 확인, 재현하지 않음.
  - 결함 의심(대장 `Q-333`): 켜면서 복제하면 복구 보류를 보지 않는다. 지금 동작 — 보류 중 관리자가 아닌 사용자의 `start: true` 복제도 받아 `power`가
    `running`인 새 VM을 만들지만, 보류가 풀릴 때까지 노드가 켜지 않는다. 의심하는 까닭 — `POST /vms`와 켜기는 같은 때 409 `restore_hold`로 거절한다.
    되돌리기의 `Q-208`과 갈래가 같고 고칠 함수가 다르며, 위의 GPU 할당량(`Q-272`)과 함께 고칠 수 있다. 앵커 —
    `crates/orbivisor-api/src/snapshots.rs::plan_clone` `crates/orbivisor-api/src/tasks/clone.rs::start_node` `crates/orbivisor-api/src/restore_hold.rs::check_start`.
    코드로만 확인, 재현하지 않음.
  - 대장 `Q-36`·`Q-75`·`Q-89`: 볼 수 없는 것이 있는지를 응답 코드가 드러낸다. 복제의 `pool`도 없으면 400, 노드에서 쓸 수 없으면 409를 권한보다 먼저 답한다.
    앵커 — `crates/orbivisor-api/src/snapshots.rs::plan_clone`.
  - 대장 `Q-252`: 복제·배포의 `cloud_init` 덮어쓰기가 가린 `user_data`·`vendor_data`(`********`)를 글자 그대로 저장한다. `install-media`의 남은 의문에 있다.
  - 대장 `Q-1713`(주인은 `node-groups`): 노드를 정해 켠 채 배포·복제하면 레이블이 맞는 VM도 레이블 hard 아끼기에 막힌다.
  - 의문: RBD 연결 복제에 스냅샷이 있는 채로 평탄화하면 `spec.base`는 지워지지만 그 스냅샷이 기반을 계속 가리켜 되돌리기와 기반 지우기가 백엔드에서
    실패한다. 계획 58이 다음 계획으로 넘긴 한계로 적었다. 앵커 — `crates/orbivisor-driver/src/storage/rbd.rs::flatten_volume`
    `crates/orbivisor-api/src/volumes.rs::flatten_volume`.
  - 의문: `linked`를 주지 않은 배포가 줄에서 기다리는 사이 템플릿이 되돌려지면 경고 없이 전체 복사한다. 연결을 고르지 않은 요청이라 의도일 수 있다.
    앵커 — `crates/orbivisor-api/src/tasks/clone.rs::clone`.
  - 의문: 볼륨을 `ready`로 적은 뒤 새 VM을 만들기 전에 orbivisord가 죽으면 볼륨과 UEFI 변수 사본이 남는다. 코드 주석이 밝힌 동작이고 정리는
    사람이 한다. 앵커 — `crates/orbivisor-api/src/tasks/clone.rs::clone`.
  - 결함 의심(대장 `Q-645`, 주인은 `watch-stream`): 공용 템플릿을 볼 수 없는 폴더로 옮기거나 보통 VM으로 되돌려 안 보이게 되어도 `/watch`가 `deleted`를 보내지 않는다. 앵커 —
    `crates/orbivisor-api/src/authz/owners.rs::stored`.
