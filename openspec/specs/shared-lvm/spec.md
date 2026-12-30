# shared-lvm

> 기준 main `a4202cbb` (2026-12-30) · 도메인 storage · 계보 계획 19, 91, 177, 181, 189, 190, 191 · 안내서 `docs/guide/storage.md#공유-lvmiscsinvmetcp-풀`

## Purpose

공유 LVM 풀은 모든 노드가 함께 보는 LUN(iSCSI·NVMe/TCP·FC) 위의 공유 볼륨 그룹(VG)에 볼륨마다 LV 하나를 두는 공유 스토리지 풀이다. SAN을
가진 운영자가 VM을 디스크 복사 없이 옮기고 HA로 되살리려고 쓴다. 관리자는 기존 공유 VG를 쓰거나 SAN 연결 기능으로 잠금 데몬과 새 VG를 준비할 수 있다.
노드는 SAN 접속·잠금 시작·LV 켜고 끄기를 맡는다.

## Requirements

### Requirement: 공유 LVM 풀은 늘 공유 풀이다

API는 `lvm-shared` 풀을 만들 때 `shared`를 적지 않으면 `true`로 저장하고, `false`로 만들거나 `shared`를 바꾸려 하면 400
`invalid_request`로 거절해야 한다(SHALL).

#### Scenario: shared를 적지 않고 만든다

- **WHEN** 관리자가 `{"kind": "lvm-shared", "vg": "san"}` 백엔드로 `POST /storage-pools`를 부른다
- **THEN** 201이고 `spec.shared`는 `true`다

#### Scenario: 로컬로 만든다

- **WHEN** 같은 백엔드에 `"shared": false`를 더해 만든다
- **THEN** 400 `invalid_request`이고 글은 `lvm-shared pools are always shared`다

#### Scenario: 만든 뒤 shared를 바꾼다

- **WHEN** `{"shared": true}`로 `PATCH /storage-pools/{key}`를 부른다
- **THEN** 지금 값과 같아도 400 `invalid_request`다

### Requirement: VG 이름과 iSCSI 접속 값을 검사한다

API는 문자열로 받은 VG 이름·포털·타깃·CHAP 자격 가운데 하나라도 정해진 꼴이 아니면 풀 만들기와 바꾸기를 400 `invalid_request`로
거절하고 그 글에 비밀을 넣지 않아야 한다(SHALL).

#### Scenario: VG 이름과 포털과 타깃

- **WHEN** VG `-san`, 대괄호 없는 IPv6 포털 `fd00::5`, 포트가 0이나 65536인 포털, `iqn.`·`eui.`·`naa.`로 시작하지 않는 타깃 `opl` 가운데 하나로 만든다
- **THEN** 400 `invalid_request`다
- **AND** 포털 `san.lan:3260`, `[::1]:3260`과 223바이트 이하의 소문자·숫자·`.`·`:`·`-` 타깃은 받는다

#### Scenario: 추가 포털

- **WHEN** `iscsi.portals`에 8개를 적거나, 주 포털과 같은 값이나 대소문자만 다른 값을 적는다
- **THEN** 400이고 글은 각각 `too many extra iscsi portals`, `is listed twice`를 담는다(최대 7개)

#### Scenario: CHAP 자격

- **WHEN** 사용자가 1~255바이트의 보이는 ASCII가 아니거나, 비밀이 12~255바이트의 보이는 ASCII가 아니거나, 상호 비밀이 단방향 비밀과 같다
- **THEN** 400이고 글에 비밀 값이 없다

### Requirement: CHAP과 추가 포털은 모든 노드가 알 때만 받는다

API는 `iscsi-chap`을 알리지 않은 노드가 하나라도 있으면 `iscsi.chap`이나 `iscsi.portals`가 든 풀 만들기와 `iscsi_chap`·`iscsi_portals`
바꾸기를 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판에서 만든다

- **GIVEN** `iscsi-chap`을 알리지 않은 노드가 있다
- **WHEN** CHAP이나 추가 포털이 든 공유 LVM 풀을 만든다
- **THEN** 409 `cluster_upgrading`이다
- **AND** 포털과 타깃만 적은 풀은 201이고, 저장한 백엔드 JSON에 `portals`·`chap` 칸이 없다

#### Scenario: 섞인 판에서 바꾼다

- **GIVEN** 같은 상태다
- **WHEN** `{"iscsi_chap": null}`이나 `{"iscsi_portals": ["10.0.1.5"]}`로 `PATCH`를 부른다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: iSCSI 자격과 추가 포털은 통째로 바꾼다

API는 `PATCH /storage-pools/{key}`의 `iscsi_chap`과 `iscsi_portals`를 합치지 않고 그 값 통째로 바꾸며, 루트 `cluster.admin`이 없으면
403으로, iSCSI를 쓰지 않는 풀이면 400으로 거절해야 한다(SHALL).

#### Scenario: 상호 CHAP을 빼고 바꾼다

- **GIVEN** 풀에 CHAP과 상호 CHAP이 있다
- **WHEN** 관리자가 상호 칸 없이 새 사용자와 비밀을 `iscsi_chap`으로 보낸다
- **THEN** 200이고 상호 CHAP은 사라진다
- **AND** 비밀 없이 사용자만 보내면 400이다

#### Scenario: 끄기

- **WHEN** `{"iscsi_chap": null}`과 `{"iscsi_portals": []}`를 차례로 보낸다
- **THEN** 저장한 iSCSI 칸에는 `portal`과 `target`만 남는다

#### Scenario: 권한과 대상

- **WHEN** `operator` 역할의 사용자가 `iscsi_chap`을 보낸다
- **THEN** 403 `forbidden`이다
- **AND** 관리자가 iSCSI 없는 공유 LVM 풀이나 디렉터리 풀에 보내면 400 `invalid_request`다

#### Scenario: CLI로 추가 포털을 바꾼다

- **WHEN** `orbivisorctl pool set san --iscsi-extra-portal 10.0.1.5 --iscsi-extra-portal 10.0.2.5`를 실행한다
- **THEN** 목록 전체인 `{"iscsi_portals": ["10.0.1.5", "10.0.2.5"]}`를 보낸다
- **AND** `--no-iscsi-extra-portals`는 `{"iscsi_portals": []}`를 보낸다

### Requirement: CHAP 비밀은 쓰기만 한다

API는 CHAP 비밀과 상호 CHAP 비밀을 풀의 만들기·조회·목록·바꾸기 응답, watch 이벤트, 설정 이력, 선언형 내보내기, AI 도구 입력의 감사
발췌 어디에도 내보내지 않아야 한다(SHALL).

#### Scenario: 풀을 읽는다

- **GIVEN** CHAP과 상호 CHAP이 있는 풀이 있다
- **WHEN** 관리자·`viewer`·`operator`가 풀을 조회하고 목록을 읽는다
- **THEN** `iscsi.chap`에는 `user`와 `mutual.user`만 있고 `secret` 칸이 없다
- **AND** 만들기와 지우기의 watch 이벤트에도 비밀이 없다

#### Scenario: 이력과 내보내기

- **WHEN** `GET /history/storage-pool/{key}/{revision}`과 `GET /manifests?kinds=StoragePool`을 부른다
- **THEN** 이력의 비밀 칸은 `{"$secret": "set"}` 같은 표시이고, 내보낸 문서의 비밀 칸은 `secretRef`다

#### Scenario: AI 도구 입력의 감사 발췌

- **WHEN** CHAP과 상호 CHAP이 든 풀 스펙이나 매니페스트가 AI 도구 입력에 있다
- **THEN** 감사 발췌의 두 비밀은 `***`이고 `chap.user`는 그대로 남는다

### Requirement: 선언형 적용은 보낼 곳이 바뀐 비밀을 채우지 않는다

API는 선언형 적용에서 `secretRef`로 적은 CHAP 비밀을 저장한 값으로 채우되, 포털·추가 포털·타깃·사용자가 달라졌으면 채우지 않고 그
문서를 `secret_target_changed`로 막아야 한다(SHALL).

#### Scenario: 내보낸 그대로 적용한다

- **WHEN** 내보낸 풀 문서를 `POST /apply?dry_run=true`로 보낸다
- **THEN** 요약은 `unchanged` 1이다

#### Scenario: 사용자나 추가 포털을 바꾼다

- **WHEN** 비밀은 `secretRef`로 둔 채 `chap.user`나 `portals`를 바꿔 보낸다
- **THEN** 계획에 `secret_target_changed`가 있고, 사용자를 바꾼 계획의 요약은 `blocked` 1이다

#### Scenario: VG를 바꾼다

- **WHEN** `backend.vg`를 바꿔 보낸다
- **THEN** 바꿀 수 없는 칸(`immutable`)으로 막힌다

### Requirement: 노드는 잠금이 시작된 공유 VG만 준비됐다고 알린다

노드는 15초마다(`[pools] refresh_secs`)와 풀이 바뀔 때마다 SAN 접속(적었으면)·`vgchange --lockstart`·`vgs`를 차례로 하고, VG의 잠금
종류가 `sanlock`이나 `dlm`일 때만 풀을 준비됨으로 알려야 한다(SHALL).

#### Scenario: 준비된 VG

- **GIVEN** VG `san`의 잠금 종류가 `sanlock`이다
- **WHEN** 노드가 풀을 확인한다
- **THEN** `status.pools`의 그 풀은 `ready`가 `true`이고 `total_bytes`·`available_bytes`는 VG의 크기와 남은 공간이다
- **AND** 준비 여부와 오류가 그대로이고 두 값의 변화가 모두 1 GiB 미만이면 앞서 적은 값을 둔다

#### Scenario: 다른 노드와 VG 이름만 같다

- **GIVEN** 같은 풀 id로 준비된 온라인 노드가 VG `san`의 UUID `theirs`를 알렸다
- **WHEN** 아직 준비되지 않은 노드가 같은 이름으로 UUID `mine`을 읽는다
- **THEN** `ready`는 `false`이고 오류는 두 UUID와 `is not the one other nodes use`를 담는다
- **AND** 두 노드가 모두 이미 준비됐으면 자신보다 id가 작은 온라인 준비 노드의 UUID만 비교 대상으로 삼는다

#### Scenario: 잠금이 없는 VG

- **WHEN** VG `local`의 잠금 종류가 비어 있다
- **THEN** 준비되지 않았고 오류는 `volume group local is not a shared (lvmlockd) VG`다

#### Scenario: macOS 노드

- **WHEN** Linux가 아닌 노드가 공유 LVM 풀을 확인한다
- **THEN** 명령을 돌리지 않고 `lvm-shared pools are not supported on macOS`로 알린다

### Requirement: 공유 VG에 빠진 LUN이나 옛 크기가 있으면 다시 읽는다

노드는 공유 VG가 다른 준비 검사를 통과하면 보이지 않는 PV나 옛 크기가 있어도 `ready=true`와 경고를 함께 알리고 풀마다 한 번에 하나씩 뒤에서 LUN을 다시 읽어야 한다(SHALL).

#### Scenario: 다른 노드가 더한 LUN이 보이지 않는다

- **WHEN** VG `san`의 UUID가 `u1`이고 `vg_missing_pv_count`가 1이다
- **THEN** `error`에 `1 LUN(s)`과 볼륨을 시작할 수 없다는 안내를 담고 `u1`의 LUN을 다시 읽은 뒤 같은 UUID로 장치 등록을 시도한다
- **AND** 처리 후 300초 동안 같은 풀의 재시도를 막는다

#### Scenario: 크기만 오래됐다

- **WHEN** 빠진 PV는 없고 `vgs`의 표준 출력 또는 오류에 `PVs in VG san have changed sizes`가 있다
- **THEN** `error`에 `old size`를 담고 장치 등록 없이 다시 읽는다
- **AND** 다음 확인에 크기가 맞고 다른 알림도 없으면 오류가 사라진다

#### Scenario: FC 다중 경로를 묶지 못했다

- **WHEN** 접속 정보를 적지 않은 풀에서 `multipathd` 설정에 실패했지만 VG 잠금과 조회가 정상이다
- **THEN** `ready=true`이고 `error`에 사용 중인 경로가 끊기면 VG가 멈춘다는 안내와 실패 이유를 담는다

### Requirement: CHAP이나 추가 포털이 있으면 정적 기록으로 로그인한다

노드는 풀에 CHAP이나 추가 포털이 있으면 발견 없이 포털마다 노드 기록을 만들어 로그인하고, 인증 칸은 기록을 새로 만들었거나 타깃·포털·자격의
SHA-256이 앞서 적은 값과 다를 때만 써야 한다(SHALL).

#### Scenario: 처음 로그인한다

- **GIVEN** 추가 포털의 노드 기록이 없고 세션도 없다
- **WHEN** 노드가 풀을 준비한다
- **THEN** 없는 기록을 `-o new`로 만들고, 포털마다 인증 칸을 쓰고, 포털마다 `--login`한 뒤 `udevadm settle`을 부른다
- **AND** SHA-256을 `{data_dir}/iscsi/{풀 id}.applied`(0600)에 적는다

#### Scenario: 자격이 그대로다

- **GIVEN** 세션 수가 포털 수와 같고 적어 둔 SHA-256이 같다
- **WHEN** 다시 확인한다
- **THEN** 인증 칸 쓰기와 로그인을 하지 않는다

#### Scenario: 자격이 바뀌었다

- **WHEN** 상호 CHAP이 더해진 뒤 확인한다
- **THEN** 포털마다 인증 칸을 다시 쓰고 있는 세션은 로그아웃하지 않는다

#### Scenario: CHAP도 추가 포털도 없다

- **WHEN** 타깃의 세션이 없는 노드가 포털과 타깃만 적은 풀을 준비한다
- **THEN** `sendtargets` 발견 뒤 로그인하고, 세션이 이미 있으면 아무것도 바꾸지 않는다

#### Scenario: 저장 비밀이 잠겨 있다

- **WHEN** 노드가 CHAP 또는 상호 CHAP의 저장 비밀을 열지 못해 빈 값을 읽는다
- **THEN** 정적 로그인에 들어가기 전에 키가 없다는 오류로 끝난다

### Requirement: 포털 하나라도 붙으면 풀을 쓴다

노드는 포털 여럿 가운데 하나만 로그인돼도 로그인을 성공으로 보고, 확인을 시작할 때 이미 세션이 하나 이상 있으면 빠진 포털의 로그인을
풀마다 하나씩 뒤에서 돌려 확인을 붙들지 않아야 한다(SHALL).

#### Scenario: 포털 하나가 닿지 않는다

- **GIVEN** 포털 둘 가운데 하나만 세션이 있고 나머지 로그인이 끝나지 않는다
- **WHEN** 노드가 여러 번 확인한다
- **THEN** 풀은 계속 준비됨이고 `iscsi.sessions`는 1이며 뒤에서 도는 로그인은 하나뿐이다

#### Scenario: 세션이 하나도 없던 첫 로그인

- **GIVEN** 포털 둘에 세션이 없다
- **WHEN** 포털마다 차례로 로그인해 하나는 붙고 다른 하나는 `connection timed out`으로 끝난다
- **THEN** 로그인은 성공이고 `udevadm settle` 뒤 잠금 시작으로 넘어간다
- **AND** 두 `iscsiadm`이 모두 끝나기 전에는 풀이 준비됨이 아니다

### Requirement: 세션이 둘 이상이면 다중 경로 장치여야 한다

노드는 타깃의 세션이 둘 이상인데 VG의 PV 가운데 경로가 둘 이상인 다중 경로 장치가 아닌 것이 있으면 풀을 준비되지 않음으로 알려야
한다(SHALL).

#### Scenario: 다중 경로 장치가 없다

- **GIVEN** 세션이 2이고 VG가 다중 경로 장치 위에 있지 않다
- **WHEN** 노드가 풀을 확인한다
- **THEN** 준비되지 않았고 오류는 `multiple iscsi sessions to`로 시작하며, 자동 설정이 실패했다면 그 까닭으로, 아니면 `configure multipathd`로 끝난다
- **AND** VG가 다중 경로 장치 위에 놓이면 다음 확인에서 준비된다

### Requirement: 오래 걸리는 준비는 죽이지 않고 기다린다

노드는 공유 LVM 확인이 10초의 공통 기한을 넘기면 같은 작업을 다음 확인에서 이어 기다리며, 같은 id의 풀이 준비된 상태에서 처음 늦었을 때만 앞 상태를 유지하고 그 밖에는 `iscsi login or vg lock start in progress`로 알려야 한다(SHALL).

#### Scenario: 준비된 풀이 두 번 연속 늦는다

- **GIVEN** `san`의 `ready`가 `true`다
- **WHEN** 새 잠금 시작 작업이 첫 확인 기한을 넘기고 다음 확인 기한도 넘긴다
- **THEN** 처음에는 `ready`가 `true`인 앞 상태가 남고 다음에는 `false`와 `iscsi login or vg lock start in progress`가 적힌다
- **AND** 작업이 끝난 뒤 확인에서 성공한 결과를 거두면 다시 `true`다

#### Scenario: 잠금 시작이 느리다

- **GIVEN** 아직 준비되지 않은 풀의 `vgchange --lockstart san`이 끝나지 않고 디렉터리 풀 `local`도 있다
- **WHEN** 노드가 두 번 확인한다
- **THEN** `local`은 준비됨이고 `san`은 `iscsi login or vg lock start in progress`이며 `vgchange`는 한 번만 불린다
- **AND** 잠금 시작이 끝나면 뒤의 확인이 그 결과를 거둬 `san`이 준비된다

### Requirement: 준비 실패는 고칠 곳을 알린다

노드는 풀을 준비하지 못한 까닭을 풀 상태의 `error`에 적되, 정적 기록 로그인의 CHAP 거절과 SAN 접속 뒤 VG를 찾지 못한 때는 고칠 길을 함께
적고 어느 글에도 비밀을 넣지 않아야 한다(SHALL).

#### Scenario: 타깃이 CHAP을 거절한다

- **GIVEN** 잠금을 준비한 노드에서 풀에 CHAP이나 추가 포털이 있고 세션은 없으며 `multipathd` 준비 오류도 없다
- **WHEN** 모든 포털의 `iscsiadm --login`이 종료 코드 24로 끝난다
- **THEN** 오류는 첫 포털의 `iscsi login to <포털> failed: CHAP authentication rejected (check the chap user and secret on the target)`다
- **AND** 포털과 타깃만 적은 풀에서는 0과 15를 로그인 성공으로 본다. 실패하면 24도 `iscsiadm`의 stderr에서 첫 번째 비어 있지 않은 줄을 쓰고, 그런 줄이 없으면 종료 코드나 신호로 끝났다는 글을 쓴다

#### Scenario: 로그인과 노드 준비가 함께 실패한다

- **WHEN** 포털이 여럿인 iSCSI 풀에서 `multipathd` 준비와 로그인이 모두 실패하고 노드의 잠금 상태를 읽은 결과 `locking`이 `false`다
- **THEN** 로그인 오류 뒤에 `multipathd` 실패 이유가 괄호 안에 붙고 그 뒤에 `orbivisorctl san prepare`를 실행하라는 안내가 붙는다
- **AND** 잠금 상태를 읽지 못하면 잠금 준비 안내를 붙이지 않는다

#### Scenario: 로그인했는데 VG가 없다

- **WHEN** 잠금을 준비한 노드에서 iSCSI 풀의 잠금 시작이 `Volume group "san" not found`로 실패하고 자동 등록할 VG도 없다
- **THEN** 세션이 하나면 `vgimportdevices san`으로 장치 파일에 더하라는 말이, 둘 이상이면 multipathd부터 구성하라는 말이 붙는다
- **AND** NVMe/TCP면 장치 파일 안내를 붙이고, 접속을 적지 않은 풀은 이 안내를 붙이지 않는다

#### Scenario: VG 조회가 느리다

- **WHEN** 잠금을 시작한 뒤의 `vgs`가 10초 안에 끝나지 않는다
- **THEN** 그 확인의 결과는 준비되지 않음이고 오류는 `vgs timed out`이다(결과를 거두기 전에는 앞 상태를 한 번 유지할 수 있다)
- **AND** 세션이 둘 이상인 풀의 `pvs`가 그러면 오류는 `pvs timed out`이다

### Requirement: 임대를 잃은 잠금 공간은 켜진 LV가 없을 때만 버린다

노드는 `vgchange --lockstart`가 성공해도 `storage errors for sanlock leases`를 알리면 풀을 준비되지 않음으로 두고, 이 노드에 켜진 LV가 없을
때만 `lvmlockctl --drop`으로 잠금 공간을 버려야 한다(SHALL).

#### Scenario: 켜진 LV가 없다

- **WHEN** 임대를 잃은 VG `san`에 이 노드가 켠 LV가 없다
- **THEN** 잠금 공간을 버리고 오류를 `…; dropped it, starting it again`으로 적으며, 다음 확인이 잠금을 다시 시작해 준비된다

#### Scenario: 켜진 LV가 있다

- **WHEN** 켜진 LV가 2개다
- **THEN** 버리지 않고 `stop the VMs using them, then run` 뒤에 `lvmlockctl --drop san`을 적어 알린다

### Requirement: 풀을 지우거나 접속을 바꿔도 세션과 잠금 공간은 남는다

노드는 공유 LVM 풀이 지워지거나 추가 포털이나 CHAP이 바뀌어도 iSCSI 세션을 로그아웃하거나 VG의 잠금 공간을 멈추지 않아야 한다(SHALL).

#### Scenario: 풀을 지운다

- **GIVEN** 노드가 풀 `san`의 타깃에 로그인하고 VG 잠금을 시작했다
- **WHEN** 풀을 지운다
- **THEN** 노드는 `iscsiadm --logout`도 `vgchange --lockstop`도 부르지 않는다

#### Scenario: 추가 포털을 뺀다

- **WHEN** `{"iscsi_portals": []}`로 추가 포털을 뺀다
- **THEN** 뺀 포털의 세션은 남고, 끊으려면 관리자가 노드에서 직접 로그아웃한다

### Requirement: 노드는 이니시에이터와 VG의 정체를 알린다

노드는 확인을 마친 iSCSI 풀의 상태에는 준비되지 않았어도 `iscsi{initiator, sessions}`를, 준비된 풀의 상태에는 VG UUID를 읽었으면
`shared_vg{uuid, lock_type, host_id}`를 적어야 한다(SHALL).

#### Scenario: 로그인에 실패한 풀

- **WHEN** iSCSI 로그인이 `No portals found`로 실패한다
- **THEN** 준비되지 않은 상태에도 `iscsi.sessions` 0이 함께 적힌다
- **AND** `iscsi login or vg lock start in progress`인 동안의 상태에는 `iscsi`가 없다

#### Scenario: host_id를 읽지 못한다

- **WHEN** `local/host_id`가 1~2000이 아니거나 읽지 못한다
- **THEN** `shared_vg.host_id`만 비고 풀은 준비됨이다

### Requirement: 공유 LVM 볼륨은 qcow2나 raw다

API는 공유 LVM 풀에 qcow2와 raw 볼륨을 받고 형식을 생략할 수 있는 요청의 기본을 qcow2로 하되, `lvm-shared-qcow2`를 알리지 않은 노드가
있으면 qcow2를 409 `cluster_upgrading`으로 거절하고 기본을 raw로 해야 한다(SHALL).

#### Scenario: 모든 노드가 안다

- **WHEN** 형식 없이 `POST /volumes/import?name=up&pool=s&source_format=raw`로 올린다
- **THEN** 202이고 볼륨의 `spec.format`은 `qcow2`다
- **AND** `POST /volumes`는 `qcow2`와 `raw` 모두 202다

#### Scenario: 섞인 판

- **GIVEN** `lvm-shared-qcow2`를 알리지 않은 노드가 있다
- **WHEN** `format`을 `qcow2`로 `POST /volumes`를 부른다
- **THEN** 409 `cluster_upgrading`이다
- **AND** 형식 없이 올린 볼륨은 `raw`가 된다

### Requirement: qcow2 디스크의 VM은 기능을 아는 노드에만 놓는다

스케줄러는 공유 LVM 풀의 qcow2 디스크를 가진 VM을 `lvm-shared-qcow2`를 알리지 않은 노드에 놓지 않아야 한다(SHALL).

#### Scenario: 옛 노드와 새 노드

- **GIVEN** 풀은 두 노드에서 준비됐고 한 노드만 `lvm-shared-qcow2`를 알린다
- **WHEN** qcow2 디스크를 가진 VM을 놓을 노드를 고른다
- **THEN** 알리지 않은 노드는 `cannot use the storage pools of the VM's disks`로 빠진다
- **AND** 디스크가 raw면 두 노드 모두 된다

### Requirement: 새 볼륨은 지운 볼륨의 옛 데이터를 내주지 않는다

노드는 새 raw 볼륨의 LV를 만든 뒤 끝까지 0으로 채우고, 새 qcow2 볼륨은 0으로 채우지 않는 대신 `preallocation=off`로 만들어 쓰지 않은 곳이
0으로 읽히게 하며, LV를 만든 뒤의 어느 단계든 실패하면 그 LV를 지워야 한다(SHALL).

#### Scenario: raw 볼륨

- **WHEN** 1 MiB보다 조금 큰 raw 볼륨을 만든다
- **THEN** 크기를 1 MiB 배수로 올린 LV `opl-{볼륨 id}`를 만들고, 배타로 켜서 0으로 채운 뒤 끈다
- **AND** 0 채우기가 실패하면 LV를 지운다

#### Scenario: qcow2 볼륨

- **WHEN** qcow2 볼륨을 만든다
- **THEN** LV 크기는 `qemu-img measure`의 `fully-allocated`에 max(64 MiB, 0.5 %)를 더해 1 MiB로 올린 값이다
- **AND** `cluster_size=128k,extended_l2=on,preallocation=off`로 만들고 가상 크기를 태그 `opl-vsize-{바이트}`로 적으며 0 채우기는 없다

#### Scenario: LV를 만드는 명령이 아직 돈다

- **GIVEN** `lvcreate`가 60초를 넘겨 만들기가 실패했고 명령은 죽지 않고 이 노드에서 아직 돈다
- **WHEN** 그 볼륨을 지운다
- **THEN** LV가 아직 없어도 지운 것으로 보지 않고 일시 오류 `timed out waiting for an earlier lvm command still running on the volume`로 끝난다

### Requirement: 늘린 raw 볼륨은 새 부분을 0으로 채운 뒤에만 내준다

노드는 raw 볼륨을 늘리기 전에 앞 크기를 태그 `opl-zero-from-{바이트}`로 적고 늘린 부분을 0으로 채운 뒤 태그를 떼며, 태그가 남은 볼륨을
배타로 켜 쓸 때는 남은 부분을 마저 채운 뒤에만 장치를 내주어야 한다(SHALL).

#### Scenario: 0 채우기가 실패한 뒤 다시 늘린다

- **GIVEN** 1 MiB에서 2 MiB로 늘리다 0 채우기가 실패해 태그가 남았다
- **WHEN** 같은 크기로 다시 늘린다
- **THEN** LV가 이미 2 MiB여도 1 MiB부터 끝까지 다시 채우고 태그를 뗀다

#### Scenario: 채우기 전에 VM을 켠다

- **GIVEN** 태그가 남은, 공유 디스크가 아닌 볼륨이 있다
- **WHEN** VM 시작이나 복사가 그 볼륨을 켠다
- **THEN** 배타로 켜고, 남은 부분을 채우고, 태그를 뗀 뒤 장치를 내준다
- **AND** 채우지 못하면 이번에 켠 LV를 끄고 장치를 내주지 않는다
- **AND** 이 노드가 그 LV를 채우는 중이면 일시 오류 `timed out waiting for the lv to be zeroed`다

### Requirement: qcow2 볼륨 늘리기는 LV를 먼저 늘린다

노드는 qcow2 볼륨을 늘릴 때 LV를 새 가상 크기의 몫까지 먼저 늘리고 이미지를 늘린 뒤 `opl-vsize-` 태그를 바꾸며, 이 노드의 QEMU가 이미지를
열고 있으면 이미지는 건드리지 않아야 한다(SHALL).

#### Scenario: 꺼진 볼륨

- **WHEN** 꺼진 1 GiB qcow2 볼륨을 2 GiB로 늘린다
- **THEN** LV를 늘리고, 배타로 켜서 `qemu-img resize`하고 끈 뒤, 새 태그를 붙이고 옛 태그를 뗀다
- **AND** 같은 크기로 다시 부르면 아무 일도 하지 않는다

#### Scenario: 실행 중인 VM의 볼륨

- **WHEN** 이 노드의 QEMU가 열고 있어 LVM이 끄기를 `in use`로 거절한다
- **THEN** LV와 태그만 바꾸고 `qemu-img resize`를 부르지 않는다

### Requirement: 공유 LVM qcow2의 LV는 스냅샷마다 디스크 한 벌의 자리를 갖는다

API와 노드는 내부 스냅샷을 담을 공유 LVM qcow2 볼륨의 LV 크기를 `M × (1 + n) + V`에 여유 max(64 MiB, 0.5 %)를 더해 1 MiB로 올린 값(M은 모든
클러스터를 쓴 qcow2의 크기, n은 찍은 뒤의 내부 스냅샷 수, V는 그 볼륨에 드는 메모리 상태의 합)으로 셈하고, 스냅샷 예약 단계에서는 LV를 그 크기까지 늘리기만 하고
줄이지 않아야 한다(SHALL).

#### Scenario: 10 GiB 볼륨

- **WHEN** 가상 크기 10 GiB(M은 10739384320바이트)인 볼륨의 LV 크기를 셈한다
- **THEN** 스냅샷이 없으면 만들 때와 같은 10306 MiB, 하나면 20587 MiB, 셋이면 41173 MiB다
- **AND** 스냅샷 하나에 메모리 상태 4 GiB가 들면 24703 MiB다

#### Scenario: 스냅샷 수와 메모리 상태를 센다

- **GIVEN** 볼륨에 VM 스냅샷, 볼륨 스냅샷, 끝나지 않은 풀 백업, 끝나지 않은 지금 내용 복사가 하나씩 있다
- **WHEN** VM 스냅샷 하나를 더 찍을 자리를 셈한다
- **THEN** n은 5다(백업과 복사는 임시 스냅샷 몫이고, 백업 저장소로 가는 백업은 세지 않는다)
- **AND** 메모리 상태는 메모리를 담은 VM 스냅샷의 첫 디스크에만 세고, 크기를 아직 모르면 VM의 메모리 크기로 센다

#### Scenario: LV가 이미 크다

- **GIVEN** 스냅샷을 지워 셈한 크기가 지금 LV보다 작다
- **WHEN** 노드가 그 크기로 자리를 잡는다
- **THEN** LV를 늘리지도 줄이지도 않는다

#### Scenario: 앞선 LVM 명령이 끝나지 않았다

- **WHEN** 같은 LV의 크기를 바꾸는 명령이 아직 도는 동안 예약량 1바이트로 자리를 확인한다
- **THEN** 현재 크기가 충분해 보여도 일시 오류 `Timeout`을 반환한다

#### Scenario: 늘리기 전 스냅샷으로 되돌린다

- **GIVEN** 1 GiB일 때 스냅샷을 찍고 2 GiB로 늘린 볼륨이 있다
- **WHEN** 그 스냅샷으로 되돌린다
- **THEN** 가상 크기 태그는 `opl-vsize-1073741824`로 돌아가고 LV는 줄이지 않는다

### Requirement: LV는 쓰는 노드 하나에서만 켠다

노드는 공유 디스크(`spec.shared`)가 아닌 볼륨의 LV를 쓰는 동안만 배타로 켜고 라이브 마이그레이션 동안만 원본과 대상이 공유로 켜며, 다른
노드가 LV를 켜 두었거나 VG 잠금을 쥐어 켜기·지우기·늘리기가 거절되면 다시 해 볼 일시 오류로 끝내야 한다(SHALL).

#### Scenario: VM을 켜고 끈다

- **WHEN** 디스크가 공유 디스크가 아닌 VM을 켜고 뒤에 멈춘다
- **THEN** 켤 때 디스크 LV를 배타로 켜고(`lvchange -aey`) QEMU가 끝난 뒤 끈다(`-an`)
- **AND** 시작이 실패하면 그때까지 켠 LV를 끈다

#### Scenario: 다른 노드가 켜 두었다

- **WHEN** 다른 노드가 켜 둔 LV를 켜거나 지운다
- **THEN** 오류는 `timed out waiting for another node to stop using the lv`이고 LV는 그대로다
- **AND** 다른 노드가 VG 잠금을 쥐고 있으면 `timed out waiting for another node to release the shared vg lock`이다

#### Scenario: 라이브 마이그레이션

- **WHEN** 공유 디스크가 아닌 디스크가 공유 LVM에 있는 VM을 라이브로 옮긴다
- **THEN** 원본은 LV를 공유로 바꾸고(`lvchange -asy`) 대상도 공유로 켠다
- **AND** 넘겨받은 대상은 원본이 끌 때까지 다시 시도해 배타로 바꾼다

### Requirement: 켜진 채 남은 LV는 정리가 끈다

노드는 시작할 때와 이후 기본 30분마다 사용하지 않는 LV를 끄되, 이 노드가 무중단 이중화의 주 또는 보조이면 해당 VM의 `status.ft.replicas`와
`status.ft.overlay.disks`에 든 볼륨을 사용 중으로 보아야 한다(SHALL).

#### Scenario: 쓰지 않는 볼륨과 쓰는 볼륨

- **GIVEN** 이중화와 무관한 정지 VM의 볼륨, 기록이 없는 볼륨, 이 노드에서 도는 VM의 볼륨, 이 노드의 끝나지 않은 Task의 볼륨, 만드는 중인 볼륨이 켜져 있다
- **WHEN** 정리가 돈다
- **THEN** 앞의 둘만 끈다

#### Scenario: 정리하는 사이 쓰기 시작한다

- **WHEN** 정리가 다른 볼륨을 끄는 사이 켜져 있던 볼륨을 쓰는 Task가 생긴다
- **THEN** 그 볼륨은 끄지 않는다(볼륨마다 끄기 직전에 VM과 Task를 다시 읽는다)

#### Scenario: VM이 정지해도 이중화가 쓰는 LV를 남긴다

- **GIVEN** 정지한 VM의 `spec.node`가 비어 있고 이 노드의 id가 `status.ft.primary` 또는 `status.ft.secondary`다
- **AND** `status.ft.replicas`에 볼륨 `a`의 id가, `status.ft.overlay.disks`에 볼륨 `b`의 id가 있다
- **WHEN** 노드가 켜진 LV를 정리한다
- **THEN** 이 VM을 대상으로 하는 Task가 없어도 `a`와 `b`의 LV는 모두 켜 둔다

### Requirement: 게스트의 TRIM을 LV까지 내린다

노드는 공유 LVM 풀의 디스크를 형식과 상관없이 `discard=unmap`으로 QEMU에 붙여야 한다(SHALL).

#### Scenario: 공유 LVM 디스크와 다른 디스크

- **WHEN** 공유 LVM 풀의 디스크와 디렉터리 풀의 디스크를 가진 VM을 켠다
- **THEN** 공유 LVM 디스크의 블록 노드에만 `discard=unmap`이 붙는다

### Requirement: 같은 저장소 판정은 sanlock VG의 UUID로 한다

API는 기능 `lvm-shared-identity`의 풀 정체를 잠금 종류가 `sanlock`이고 UUID를 아는 공유 VG에만 `lvm-shared://<VG UUID>`로 주어야 한다(SHALL).

#### Scenario: sanlock VG

- **WHEN** 대상 노드가 잠금 종류 `sanlock`과 VG UUID를 알렸다
- **THEN** 정체는 그 UUID를 대소문자 그대로 담은 `lvm-shared://<VG UUID>`다

#### Scenario: dlm이거나 모르는 VG

- **WHEN** 잠금 종류가 `dlm`이거나 노드가 `shared_vg`를 알리지 않았다
- **THEN** 정체가 없다

### Requirement: 같은 VG에서 host_id가 겹치면 경보를 낸다

리더는 경보 조건 `pool_lock_host_conflict`를 공유 LVM 풀마다 평가해, 같은 sanlock VG UUID에 같은 host_id를 알린 노드가 둘 이상이면 참으로
보아야 한다(SHALL).

#### Scenario: 두 노드가 같은 host_id를 쓴다

- **GIVEN** 노드 `b`와 `c`가 같은 sanlock VG에 host_id 2를 알렸다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 대상은 그 풀이고 설명에 `- host_id 2: b, c`가 있다
- **AND** 잠금 종류가 `dlm`이거나 VG UUID가 다르면 겹침으로 보지 않는다

#### Scenario: 오프라인 노드와 지운 풀

- **GIVEN** `b`가 host_id 2를 알린 채 오프라인이 되고 `c`가 host_id 2를 알린다
- **WHEN** 리더가 규칙을 평가한다
- **THEN** 노드 상태에 남은 `b`의 값도 세어 겹침으로 본다
- **AND** 그 풀을 지우면 경보는 `The storage pool was deleted.`로 끝난다

#### Scenario: 섞인 판의 규칙

- **GIVEN** `lvm-shared-identity`를 알리지 않은 노드가 있다
- **WHEN** 이 조건으로 경보 규칙을 만든다
- **THEN** 409 `cluster_upgrading`이다
- **AND** 기본 규칙 `default-pool-lock-host-conflict`(warning, 0초)는 모든 노드가 알릴 때 깔린다

### Requirement: CLI는 비밀을 인자로 받지 않는다

CLI는 CHAP 비밀을 파일(`--chap-secret-file`, `--mutual-chap-secret-file`)이나 표준 입력(`--chap-secret-stdin`)으로만 받아야 한다(SHALL).

#### Scenario: 비밀 없이 사용자만 준다

- **WHEN** `orbivisorctl pool create … --chap-user node`를 비밀 옵션 없이 실행한다
- **THEN** 요청을 보내지 않고 오류로 끝난다
- **AND** `--chap-secret plain` 같은 옵션은 없다
- **AND** `pool create`에서 `--iscsi-portal` 없이 `--chap-user`를 주면 `--chap-user needs --iscsi-portal and --iscsi-target`으로 끝난다

#### Scenario: 자격을 끈다

- **WHEN** `orbivisorctl pool set san --no-chap`을 실행한다
- **THEN** `{"iscsi_chap": null}`을 보낸다

### Requirement: 웹은 CHAP 비밀을 보이지 않고 모든 노드가 알 때만 CHAP과 추가 포털을 받는다

웹 화면은 모든 노드가 `iscsi-chap`을 알릴 때만 CHAP과 추가 포털을 넣거나 바꾸게 하고, CHAP 비밀을 요청 보기에 보이거나 비슷하게 만들기에
베끼지 않아야 한다(SHALL).

#### Scenario: 요청 보기

- **WHEN** 풀 작성기에서 CHAP과 상호 CHAP을 넣고 요청 보기를 연다
- **THEN** 두 `secret`은 `***`로 보이고, 만들기가 보내는 본문에는 넣은 값이 든다

#### Scenario: 비슷하게 만들기

- **WHEN** CHAP과 상호 CHAP이 있는 풀에서 비슷하게 만들기를 연다
- **THEN** 두 사용자와 추가 포털은 채워지고 두 비밀 칸은 비어 있다
- **AND** 비밀을 다시 넣기 전에는 연결 창이 적용되지 않는다

#### Scenario: 섞인 판의 화면

- **GIVEN** `iscsi-chap`을 알리지 않은 노드가 있다
- **WHEN** 풀 작성기와 풀 서랍의 설정 탭을 연다
- **THEN** 작성기에는 CHAP과 추가 포털 칸이 없고, 설정 탭은 CHAP 상태만 보이고 바꾸기 단추가 없다

### Requirement: CLI와 웹은 노드마다 경로와 VG를 보인다

CLI의 `pool get`과 웹의 풀 서랍은 iSCSI 풀이면 노드마다 이니시에이터와 세션 수를, 공유 LVM 풀이면 노드마다 VG UUID·잠금 종류·host_id를
보이고 같은 sanlock VG에서 겹친 host_id를 경고해야 한다(SHALL).

#### Scenario: 포털이 둘인 풀

- **WHEN** 추가 포털이 하나이고 노드의 세션이 0인 풀에 `orbivisorctl pool get san`을 실행한다
- **THEN** 그 노드의 SESSIONS는 `0/2`다

#### Scenario: 겹친 host_id

- **WHEN** 노드 `a`와 `b`가 같은 sanlock VG에 host_id 1을 알렸다
- **THEN** `warning: host_id 1 is used by a, b`로 시작하는 줄이 나온다

#### Scenario: 웹 풀 서랍

- **GIVEN** 포털이 둘인 풀에서 노드 `node-b`의 세션이 1이다
- **WHEN** 웹에서 풀 서랍을 연다
- **THEN** `node-b`의 줄은 `1/2 sessions — a path is missing`이다
- **AND** `node-a`와 `node-c`가 같은 sanlock VG에 host_id 1을 알렸으면 `host_id 1 is used by node-a, node-c on the same volume group.` 띠가 뜬다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 공유 LVM 풀은 늘 공유 풀이다 | `crates/orbivisor-api/src/resources.rs::check_pool_spec` `crates/orbivisor-api/src/resources.rs::patch_pool` `crates/orbivisor-types/src/storage.rs::is_shared` | `crates/orbivisor-api/tests/pools.rs::lvm_shared_pools_are_always_shared_and_hold_qcow2_or_raw_volumes` | 시험 |
| VG 이름과 iSCSI 접속 값을 검사한다 | `crates/orbivisor-types/src/storage.rs::validate` `crates/orbivisor-types/src/storage.rs::valid_portal` `crates/orbivisor-types/src/storage.rs::valid_iscsi_target` `crates/orbivisor-types/src/storage.rs::MAX_EXTRA_PORTALS` | `crates/orbivisor-types/src/storage.rs::validates_lvm_shared_vg_portal_and_target` `crates/orbivisor-types/src/storage.rs::validates_chap_and_extra_portals` `crates/orbivisor-api/tests/pools_chap.rs::bad_chap_values_are_rejected_and_old_pools_keep_their_bytes` | 시험 |
| CHAP과 추가 포털은 모든 노드가 알 때만 받는다 | `crates/orbivisor-api/src/resources.rs::create_pool` `crates/orbivisor-api/src/resources.rs::patch_pool` `crates/orbivisor-types/src/node.rs::ISCSI_CHAP` | `crates/orbivisor-api/tests/pools_chap.rs::new_iscsi_fields_wait_for_every_node` | 시험 |
| iSCSI 자격과 추가 포털은 통째로 바꾼다 | `crates/orbivisor-api/src/resources.rs::patch_pool` `crates/orbivisor-api/src/resources.rs::require_host_admin` `crates/orbivisorctl/src/cli.rs::pool_set_body` | `crates/orbivisor-api/tests/pools_chap.rs::patch_replaces_or_clears_chap_and_portals` `crates/orbivisorctl/src/cli.rs::pool_chap_and_extra_portals` | 시험 |
| CHAP 비밀은 쓰기만 한다 | `crates/orbivisor-api/src/pools.rs::redact` `crates/orbivisor-api/src/pools.rs::redact_json` `crates/orbivisor-api/src/ai/redact.rs::mask_secrets` | `crates/orbivisor-api/tests/pools_chap.rs::chap_secrets_are_write_only_everywhere` `crates/orbivisor-api/src/pools.rs::history_masks_every_field_the_view_drops` `crates/orbivisor-api/src/ai/redact.rs::chap_secrets_are_masked_for_audit_excerpts` | 시험 |
| 선언형 적용은 보낼 곳이 바뀐 비밀을 채우지 않는다 | `crates/orbivisor-api/src/declarative/kinds/storage_pool.rs::SECRET_TARGETS` `crates/orbivisor-api/src/declarative/kinds/storage_pool.rs::fixed_backend` | `crates/orbivisor-api/tests/pools_chap.rs::declarative_keeps_chap_secrets_by_reference` | 시험 |
| 노드는 잠금이 시작된 공유 VG만 준비됐다고 알린다 | `crates/orbivisord/src/pools.rs::lvm_shared_check` `crates/orbivisord/src/pools.rs::run_pools` `crates/orbivisord/src/config.rs::default_pools_refresh_secs` `crates/orbivisord/src/pools.rs::keep_capacity` `crates/orbivisord/src/pools.rs::vg_in_use` | `crates/orbivisord/src/pools.rs::records_lvm_shared_pool_states` `crates/orbivisord/src/pools.rs::a_different_vg_of_the_same_name_is_not_ready` `crates/orbivisord/src/pools.rs::lvm_shared_is_not_checked_where_unsupported` | 시험 |
| 공유 VG에 빠진 LUN이나 옛 크기가 있으면 다시 읽는다 | `crates/orbivisord/src/pools.rs::lvm_shared_check` `crates/orbivisord/src/pools.rs::lvm_vg` `crates/orbivisord/src/pools.rs::catch_up_luns` `crates/orbivisord/src/pools.rs::IMPORT_AGAIN` `crates/orbivisor-driver/src/storage/lvm.rs::vg_has_old_size` `crates/orbivisor-driver/src/storage/lvm.rs::parse_vgs` | `crates/orbivisord/src/pools.rs::a_lun_added_elsewhere_is_registered` `crates/orbivisord/src/pools.rs::a_lun_enlarged_elsewhere_is_read_again` `crates/orbivisord/src/pools.rs::fc_pools_show_their_paths_and_why_they_are_not_combined` `crates/orbivisor-driver/src/storage/lvm.rs::parses_vgs_json` | 시험 (실기 미확인) |
| CHAP이나 추가 포털이 있으면 정적 기록으로 로그인한다 | `crates/orbivisord/src/pools.rs::iscsi_login_static` `crates/orbivisord/src/pools.rs::iscsi_login_discovery` `crates/orbivisord/src/pools.rs::write_applied` | `crates/orbivisord/src/pools.rs::the_static_login_writes_records_and_auth_only_when_changed` `crates/orbivisord/src/pools.rs::the_discovery_login_keeps_its_commands` | 시험 |
| 포털 하나라도 붙으면 풀을 쓴다 | `crates/orbivisord/src/pools.rs::repair_san` `crates/orbivisord/src/pools.rs::iscsi_login_static` `crates/orbivisord/src/pools.rs::lvm_shared_check` | `crates/orbivisord/src/pools.rs::a_missing_portal_does_not_hold_a_degraded_pool_back` `crates/orbivisord/src/pools.rs::one_logged_in_portal_is_enough` | 시험 |
| 세션이 둘 이상이면 다중 경로 장치여야 한다 | `crates/orbivisord/src/pools.rs::lvm_shared_check` `crates/orbivisord/src/pools.rs::vg_multipath` | `crates/orbivisord/src/pools.rs::lvm_shared_pools_pass_chap_and_need_multipath_for_many_sessions` `crates/orbivisord/src/pools.rs::iscsi_pools_with_many_portals_turn_multipathd_on` | 시험 |
| 오래 걸리는 준비는 죽이지 않고 기다린다 | `crates/orbivisord/src/pools.rs::tick` `crates/orbivisord/src/pools.rs::CHECK_TIMEOUT` `crates/orbivisord/src/pools.rs::LVM_SHARED_STARTING` | `crates/orbivisord/src/pools.rs::slow_lock_start_does_not_hold_up_other_pools` `crates/orbivisord/src/pools.rs::one_late_check_does_not_take_a_ready_shared_pool_down` | 시험 |
| 준비 실패는 고칠 곳을 알린다 | `crates/orbivisord/src/pools.rs::iscsi_login_static` `crates/orbivisord/src/pools.rs::iscsi_login_result` `crates/orbivisord/src/pools.rs::failure` `crates/orbivisord/src/pools.rs::devices_file_hint` `crates/orbivisord/src/pools.rs::iscsi_login_discovery` `crates/orbivisord/src/pools.rs::lvm_shared_check` | `crates/orbivisord/src/pools.rs::login_failures_name_chap_and_never_the_secret` `crates/orbivisord/src/pools.rs::an_unprepared_node_says_so` `crates/orbivisord/src/pools.rs::a_missing_vg_after_the_iscsi_login_points_at_the_devices_file` `crates/orbivisord/src/pools.rs::a_missing_vg_with_many_sessions_points_at_multipathd` `crates/orbivisord/src/pools.rs::the_discovery_login_keeps_its_commands` | 시험 |
| 임대를 잃은 잠금 공간은 켜진 LV가 없을 때만 버린다 | `crates/orbivisord/src/pools.rs::recover_lost_leases` `crates/orbivisord/src/pools.rs::lvm_lockstart` | `crates/orbivisord/src/pools.rs::a_lock_space_that_lost_its_leases_is_dropped_when_no_lv_is_active` | 시험 |
| 풀을 지우거나 접속을 바꿔도 세션과 잠금 공간은 남는다 | `crates/orbivisord/src/pools.rs::tick` `crates/orbivisord/src/pools.rs::iscsi_login_static` | — | 코드 |
| 노드는 이니시에이터와 VG의 정체를 알린다 | `crates/orbivisord/src/pools.rs::lvm_shared_check` `crates/orbivisord/src/pools.rs::parse_lvm_host_id` `crates/orbivisor-types/src/node.rs::SharedVgState` `crates/orbivisord/src/pools.rs::not_ready` | `crates/orbivisord/src/pools.rs::records_the_shared_vg_identity_and_host_id` `crates/orbivisord/src/pools.rs::lvm_shared_pools_need_the_iscsi_login` | 시험 |
| 공유 LVM 볼륨은 qcow2나 raw다 | `crates/orbivisor-api/src/volumes.rs::check_volume_format` `crates/orbivisor-api/src/volumes.rs::pool_default` `crates/orbivisor-types/src/storage.rs::pool_formats` | `crates/orbivisor-api/tests/pools.rs::lvm_shared_pools_are_always_shared_and_hold_qcow2_or_raw_volumes` | 시험 |
| qcow2 디스크의 VM은 기능을 아는 노드에만 놓는다 | `crates/orbivisor-types/src/storage.rs::pool_format_known_on` `crates/orbivisor-api/src/scheduler.rs::node_fits` | `crates/orbivisor-api/src/scheduler.rs::shared_lvm_qcow2_disks_skip_nodes_without_the_feature` | 시험 |
| 새 볼륨은 지운 볼륨의 옛 데이터를 내주지 않는다 | `crates/orbivisor-driver/src/storage/lvm.rs::create_lv` `crates/orbivisor-driver/src/storage/lvm.rs::lv_bytes` `crates/orbivisor-types/src/storage.rs::snapshot_reserve` `crates/orbivisor-driver/src/storage/lvm.rs::delete_volume` | `crates/orbivisor-driver/src/storage/lvm.rs::shared_creates_zeroed_thick_lvs` `crates/orbivisor-driver/src/storage/lvm.rs::shared_create_removes_the_lv_when_zeroing_fails` `crates/orbivisor-driver/src/storage/lvm.rs::shared_creates_qcow2_volumes_without_zeroing` `crates/orbivisor-driver/src/storage/lvm.rs::shared_delete_removes_the_lv` | 시험 |
| 늘린 raw 볼륨은 새 부분을 0으로 채운 뒤에만 내준다 | `crates/orbivisor-driver/src/storage/lvm.rs::zero_pending` `crates/orbivisor-driver/src/storage/lvm.rs::activate_ready` `crates/orbivisor-driver/src/storage/lvm.rs::resize_volume` | `crates/orbivisor-driver/src/storage/lvm.rs::shared_resize_zeroes_the_new_part_again_after_a_failure` `crates/orbivisor-driver/src/storage/lvm.rs::shared_activation_finishes_a_pending_zero` `crates/orbivisor-driver/src/storage/lvm.rs::shared_source_finishes_a_pending_zero` | 시험 |
| qcow2 볼륨 늘리기는 LV를 먼저 늘린다 | `crates/orbivisor-driver/src/storage/lvm.rs::resize_qcow2` `crates/orbivisor-driver/src/storage/lvm.rs::set_vsize` | `crates/orbivisor-driver/src/storage/lvm.rs::shared_qcow2_resize_grows_the_lv_then_the_image` | 시험 |
| 공유 LVM qcow2의 LV는 스냅샷마다 디스크 한 벌의 자리를 갖는다 | `crates/orbivisor-types/src/storage.rs::snapshot_reserve` `crates/orbivisor-types/src/storage.rs::qcow2_fully_allocated` `crates/orbivisor-api/src/snapshot_reserve.rs::reserves` `crates/orbivisor-driver/src/storage/lvm.rs::reserve_snapshot` `crates/orbivisor-driver/src/storage/lvm.rs::snapshot_revert` | `crates/orbivisor-types/src/storage.rs::snapshot_reserve_table` `crates/orbivisor-driver/src/storage/lvm.rs::shared_reserve_extends_only_when_short` `crates/orbivisor-driver/src/storage/lvm.rs::shared_reserve_waits_for_an_earlier_lvm_command` `crates/orbivisor-driver/src/storage/lvm.rs::shared_qcow2_snapshots_activate_the_lv_around_qemu_img` `crates/orbivisor-api/tests/snapshot_tasks.rs::running_vm_lvm_shared_qcow2_snapshots_reserve_the_lv_first` | 시험 |
| LV는 쓰는 노드 하나에서만 켠다 | `crates/orbivisor-driver/src/storage/lvm.rs::held_elsewhere` `crates/orbivisor-reconciler/src/resolve.rs::resolve_activated` `crates/orbivisor-reconciler/src/resolve.rs::set_disks_shared` `crates/orbivisor-reconciler/src/worker.rs::deactivate_disks` `crates/orbivisor-reconciler/src/resolve.rs::disk` `crates/orbivisor-driver/src/storage/lvm.rs::share_volume` `crates/orbivisor-driver/src/storage/lvm.rs::exclusive_volume` | `crates/orbivisor-driver/src/storage/lvm.rs::shared_activation_is_exclusive` `crates/orbivisor-driver/src/storage/lvm.rs::shared_delete_removes_the_lv` `crates/orbivisor-reconciler/tests/reconcile.rs::stopped_vm_deactivates_its_disks` `crates/orbivisor-api/tests/two_nodes.rs::shared_disks_are_shared_during_the_migration` `crates/orbivisor-driver/src/storage/lvm.rs::shared_volume_for_a_migration` `crates/orbivisor-driver/src/storage/lvm.rs::exclusive_volume_after_a_migration` `crates/orbivisor-driver/src/storage/lvm.rs::locks_held_by_other_hosts_are_transient` | 시험 |
| 켜진 채 남은 LV는 정리가 끈다 | `crates/orbivisor-api/src/tasks.rs::deactivate_idle_volumes` `crates/orbivisor-api/src/tasks.rs::volumes_in_use` `crates/orbivisor-api/src/tasks.rs::TaskRunnerConfig::new` `crates/orbivisor-api/src/tasks.rs::deactivate_idle_volumes_every` `crates/orbivisor-api/src/tasks/ft_protect.rs::held` | `crates/orbivisor-api/tests/tasks.rs::volumes_left_active_are_deactivated` `crates/orbivisor-api/tests/tasks.rs::a_volume_taken_up_during_the_sweep_is_not_deactivated` | 시험 |
| 게스트의 TRIM을 LV까지 내린다 | `crates/orbivisor-reconciler/src/resolve.rs::disk` `crates/orbivisor-qemu/src/cmdline.rs::build` | — | 코드 |
| 같은 저장소 판정은 sanlock VG의 UUID로 한다 | `crates/orbivisor-types/src/storage.rs::pool_identity` | `crates/orbivisor-types/src/storage.rs::lvm_shared_identity_is_the_vg_uuid_of_sanlock_vgs` | 시험 |
| 같은 VG에서 host_id가 겹치면 경보를 낸다 | `crates/orbivisor-types/src/storage.rs::pool_lock_host_clashes` `crates/orbivisor-api/src/alerts/engine.rs::lock_host_findings` `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` | `crates/orbivisor-types/src/storage.rs::lock_host_ids_and_clashes` `crates/orbivisor-types/src/alert.rs::pool_lock_host_conflict_condition` | 시험 |
| CLI는 비밀을 인자로 받지 않는다 | `crates/orbivisorctl/src/cli.rs::ChapArgs` `crates/orbivisorctl/src/cli.rs::chap_body` | `crates/orbivisorctl/src/cli.rs::pool_chap_and_extra_portals` | 시험 |
| 웹은 CHAP 비밀을 보이지 않고 모든 노드가 알 때만 CHAP과 추가 포털을 받는다 | `web/src/storage/create/pool.ts::maskChap` `web/src/storage/san.ts::clusterHas` `web/src/storage/SanParts.tsx::SanSettings` | `web/src/storage/SanParts.test.tsx` `web/src/storage/create/pool.test.ts` | 시험 |
| CLI와 웹은 노드마다 경로와 VG를 보인다 | `crates/orbivisorctl/src/cli.rs::pool_iscsi_node_rows` `crates/orbivisorctl/src/cli.rs::write_shared_vg` `web/src/storage/SanParts.tsx::SanNodeFacts` `web/src/storage/SanParts.tsx::LockHostClash` | `crates/orbivisorctl/src/cli.rs::pool_get_shows_iscsi_initiators_and_sessions` `crates/orbivisorctl/src/cli.rs::shared_vg_table_and_host_id_warning` `web/src/storage/SanParts.test.tsx` | 시험 |

## 확인 메모

- **계보**:
  - 계획 19(설계 `docs/superpowers/specs/2026-10-30-shared-storage-iscsi-lvm-design.md`)가 공유 LVM 풀·iSCSI 로그인·raw LV·배타 활성화를 만들었다.
    이번에는 계획 문서를 통독하지 않았다.
  - 계획 91(설계 `docs/superpowers/specs/2026-12-07-san-design.md`)이 CHAP·추가 포털(`iscsi-chap`), LV 위 qcow2(`lvm-shared-qcow2`), 클러스터
    사이 같은 저장소와 host_id 경보(`lvm-shared-identity`)를 더했다.
  - 계획 181(`docs/superpowers/specs/2026-12-28-plan181-san-connect-design.md` §4·§10)이 VG UUID 대조와 준비된 풀의 첫 지연 처리를 더했다.
  - 계획 189(`docs/superpowers/specs/2026-12-29-plan189-fc-san-design.md` §4–§5)는 공유 VG 변경 후 다시 읽기를 더했다. 안내서의 스냅샷 공간 회수와 실행 중 공간 부족 처리는 계획 190·191의 별도 경로다.
- **실기 확인** — 실제 FC HBA·스위치·배열은 미확인이다(`U-170`).
- **기존 확인 범위** — 계획 91의 실험실 기록(2026-12-08)은 CHAP 로그인·거절 글, 임대를 잃은 잠금 공간 버리기(켜진 LV가 없을 때), qcow2 볼륨, 라이브
  마이그레이션을 확인했다고 적었다. 켜진 LV가 있는 채 임대를 잃은 경우는 단위 시험만이라고 밝혔다. 기존 다중 경로와 TRIM은 안내서가 2026-12-23에
  확인했다고 적었다. 계획 181의 새 multipathd 자동 설정에 대한 실기 확인 범위는 `san-connect`에 적었다. `dlm` 잠금의 실기 확인 기록은 찾지 못했다. 계획 91의 91-3 기록은 켜진 VM의 LV를 늘린 뒤
  QEMU가 옛 끝을 넘어 쓰는지 보는 탐침(`running_qemu_writes_past_the_old_end_after_lvextend`)을 확인하지 못했다고 적었고, 뒤에 돌린 기록은 찾지
  못했다.
- **문서와 코드의 차이**:
  - `docs/guide/storage.md` 공유 LVM(iSCSI·NVMe/TCP) 풀 — "`orbivisorctl`·웹·API는 형식을 생략하면" 기본 형식을 정한다 — `POST /volumes`의 `spec.format`은
    필수 칸이라 서버가 기본을 정하지 않는다. 기본은 가져오기·내려받기 요청에서만 서버가 정하고, `volume create`는 CLI가 풀과 기능을 읽어 정한다.
  - 같은 절 — 노드가 "그 타깃의 세션이 없을 때 `iscsiadm`으로 찾아 로그인"한다 — CHAP이나 추가 포털이 없는 풀만 그렇다(같은 절의 CHAP
    항목은 맞게 적었다).
  - 같은 절 — 웹 경고 띠가 경보 조건과 "같은 판단"이다 — 웹은 잠금 종류를 보지 않아 `dlm` VG의 겹침도 보인다(아래 의문).
  - 같은 절 — CHAP을 끄면 노드가 "다음 다시 로그인부터 새 자격을 쓴다" — 추가 포털이 없는 풀에서 끄면 노드 기록의 인증 칸을 고치지 않는다(아래
    의문).
  - 같은 절 — 복제·복사의 "대상 풀이 블록 풀이면 raw"다 — 대상이 공유 LVM이면 모든 노드가 `lvm-shared-qcow2`를 알 때 qcow2다.
  - 같은 절 — 크기 늘리기가 "늘린 부분을 `blkdiscard -z`로 0으로 채우"고 태그를 단다 — raw만 그렇다. qcow2는 0 채우기 없이 이미지와 가상 크기
    태그를 바꾼다.
  - `crates/orbivisor-types/src/storage.rs`의 `PoolBackend::LvmShared` 주석 — 볼륨이 raw LV라고만 적었다 — qcow2도 담는다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 공유 LVM 풀은 늘 공유 풀이다: "만든 뒤 shared를 바꾼다"는 공유 LVM 풀로 단언하는 시험을 확인하지 못했다.
  - iSCSI 자격과 추가 포털은 통째로 바꾼다: 403의 코드 `forbidden`(시험은 상태만 본다).
  - 노드는 잠금이 시작된 공유 VG만 준비됐다고 알린다: 15초 주기와 두 노드가 이미 준비됐을 때 더 큰 id에서 본 결과(시험은 더 작은 id 쪽만 본다).
  - 포털 하나라도 붙으면 풀을 쓴다: 첫 로그인이 끝나기 전에는 준비됨이 아니라는 것.
  - 빠진 LUN이나 옛 크기 갱신의 300초 간격과 실제 vgs 경고 문자열 판별은 코드로 확인했다.
  - 준비 실패는 고칠 곳을 알린다 — "로그인과 노드 준비가 함께 실패한다"(시험은 CHAP 거절과 잠금 미준비 안내를 따로 확인한다), VG가 없을 때 NVMe/TCP의 안내, "VG 조회가 느리다", 포털과 타깃만 적은 풀의 로그인 실패(시험은 발견 실패의 글만 단언한다).
  - 노드는 이니시에이터와 VG의 정체를 알린다: 진행 중인 상태에 `iscsi`가 없다는 것은 `iscsi`가 없는 풀로만 단언한다.
  - 공유 LVM qcow2의 LV는 스냅샷마다 디스크 한 벌의 자리를 갖는다: 끝나지 않은 풀 백업과 지금 내용 복사를 세는 것.
  - CLI는 비밀을 인자로 받지 않는다: `--iscsi-portal` 없이 `--chap-user`를 준 때.
  - LV는 쓰는 노드 하나에서만 켠다: 다른 노드가 켠 LV의 거절은 가짜 LVM으로만 본다. 실제 lvmlockd의 거절은 실험실 기록뿐이다.
  - 켜진 채 남은 LV는 정리가 끈다: 30분 주기(시험은 주기를 줄여 돌린다), "VM이 정지해도 이중화가 쓰는 LV를 남긴다".
  - 같은 VG에서 host_id가 겹치면 경보를 낸다: 시험은 겹침 판정과 조건의 꼴만 단언한다(기본 규칙의 이름은 `crates/orbivisor-api/tests/alerts.rs`의 목록에
    있다). 리더가 풀을 대상으로 평가하는 것, 설명 글, "오프라인 노드와 지운 풀", 섞인 판의 409, 기본 규칙을 까는 조건은 코드로만 확인했다.
- **근거가 `코드`인 요구사항**: 풀을 지우거나 접속을 바꿔도 세션과 잠금 공간은 남는다 — 제품 코드에 로그아웃과 잠금 멈추기가 없다. 자격이 바뀌어도
  로그아웃하지 않는 것만 시험이 단언한다. 게스트의 TRIM을 LV까지 내린다 — `crates/orbivisor-qemu/src/cmdline.rs`의 시험
  `discard_disks_pass_guest_trim_down`은 QEMU 인자만 단언한다. 공유 LVM 디스크에만 켜는 결정을 단언하는 시험은 찾지 못했다.
- **시험을 돌리는 조건**: `crates/orbivisor-driver/tests/lvm_shared_storage.rs`, `crates/orbivisord/tests/lvm_shared.rs`,
  `crates/orbivisord/tests/lvm_shared_chap.rs`는 실제 공유 VG와 기능 `lvm-shared-it`이 있어야 돌아서 근거로 적지 않았다. 이 작업에서는 어떤
  시험도 돌리지 않았다.
- **다루지 않는 것**:
  - FC 포트·경로와 수락은 `san-fc`, 공유 VG 용량 변경은 `san-grow`, 스냅샷 공간 회수는 `volume-reclaim`, 실행 중 부족한 LV 공간 확장은 `volume-autogrow`
  - 잠금 데몬 준비, LUN 찾기, VG 생성과 자동 등록, NVMe/TCP 접속, iSCSI 다중 경로 자동 설정, 경로 경보 — `san-connect`
  - 풀의 조회·지우기·풀 사용률 경보와 다른 백엔드 — `storage-pools`
  - 볼륨 만들기·늘리기·지우기 API와 볼륨 Task를 맡는 노드(공유 LVM은 준비된 온라인 노드 가운데 id가 가장 작은 노드) — `volumes`
  - 스냅샷을 찍기 전에 자리를 잡는 때와 VG가 모자랄 때의 507 `insufficient_storage`, raw 볼륨의 `snapshot_unsupported` — VM 스냅샷은
    `vm-snapshots`, 볼륨 스냅샷은 `volume-snapshots`(이 스펙은 크기 셈만 적는다)
  - 연결 복제를 만들지 못해 전체 복사로 바꾸기 — `templates-clones`
  - 라이브 마이그레이션의 단계와 실패 처리 — `live-migration`
  - 같은 VG를 넘기는 예약과 409 `lock_host_conflict`·`same_volume_group` — `fleet-incoming`, 보내는 쪽에 `lvm-shared-identity`를 모르는 노드가 있을
    때의 409 `cluster_upgrading`과 받는 쪽이 모를 때의 409 `remote_upgrading` — `fleet-move`
  - 공유 디스크(`spec.shared`)의 LV를 여러 노드에서 공유로 켜고, 같은 노드의 다른 VM이 쓰면 끄지 않는 규칙 — `shared-disks`
  - 자리가 없어 멈춘 디스크를 알리는 VM 상태 글(`disk N (volume V) ran out of space in volume group G; …`, 풀 종류에 공통) — `vm-power`
  - 풀 경로 HA 상태 검사 — `ha-checks`, 암호화 볼륨의 LUKS 머리 — `disk-encryption`
  - 경보 규칙과 알림 보내기 — `alert-rules`·`alerts`, 기본 규칙 깔기의 공통 규칙 — `alert-defaults`
- **남은 의문**(결함 의심은 모두 코드로만 확인, 재현하지 않음):
  - 대장 `Q-1681`(`declarative-compare`): 비밀 칸을 적지 않은 매니페스트가 CHAP 비밀과 함께 쓰는 사용자만 바꾸면 막히지 않는다. 추가 포털이 없는 풀의 문서에 빈 `portals`를 적으면 CHAP 비밀의 참조가 막히는 것은 `Q-1693`이다.
  - 결함 의심: 추가 포털을 다른 것으로 바꾸면 새 포털에 로그인하지 않는다. 지금 동작 — 세션을 포털이 아니라 타깃 이름으로 세므로, 뺀 포털의
    세션이 남아 있으면 세션 수가 이미 포털 수와 같아 로그인을 건너뛴다. 의심하는 까닭 — `PoolPatch.iscsi_portals`는 "더 로그인할" 목록이라고
    설명하고, 상태의 세션 수도 `2/2`로 보여 빠진 경로가 드러나지 않는다. 앵커 — `crates/orbivisord/src/pools.rs::iscsi_login_static`,
    `crates/orbivisord/src/pools.rs::iscsi_session_count`.
  - 결함 의심: 포털 하나인 풀에서 CHAP을 끄면 노드 기록의 인증 칸을 지우지 않는다. 지금 동작 — CHAP도 추가 포털도 없으면 옛 길을 타고, 세션이
    있으면 바로 끝난다. `.applied` 파일도 남아, 같은 자격을 다시 켰을 때 그사이 기록이 바뀌었어도 인증 칸을 쓰지 않을 수 있다. 의심하는 까닭 —
    `iscsi_auth_args`의 주석은 CHAP이 없으면 `authmethod None`을 쓴다고 하지만 추가 포털이 있을 때만 그 길에 닿는다. `sendtargets` 발견이
    기록을 되돌리는지는 확인하지 않았다. 앵커 — `crates/orbivisord/src/pools.rs::iscsi_login`,
    `crates/orbivisord/src/pools.rs::iscsi_login_discovery`.
  - 결함 의심: 기본 포트를 적은 포털과 적지 않은 포털을 겹침으로 보지 않는다. 지금 동작 — `10.0.0.5`와 `10.0.0.5:3260`을 함께 받는다.
    같은 포털이면 세션은 하나뿐이라 노드가 확인할 때마다 빠진 경로로 보고 다시 로그인할 것이다. 의심하는 까닭 — 검사의 목적이 같은 포털을 두 번
    적는 것을 막는 데 있다. 앵커 — `crates/orbivisor-types/src/storage.rs::validate`.
  - 결함 의심: 웹의 host_id 겹침 띠가 `dlm` VG에도 뜬다. 지금 동작 — 웹은 VG UUID와 host_id만 본다. 의심하는 까닭 — 함수 주석은 서버 경보와 같은
    판단이라고 하지만 서버와 CLI는 `sanlock`만 본다. 앵커 — `web/src/storage/san.ts::lockHostClashes`.
  - 결함 의심: 복사 원본을 켠 뒤 장치 노드를 찾지 못하면 LV를 끄지 않고 오류로 끝난다. 남은 활성화는 30분마다 도는 정리가 끈다. 의심하는 까닭 —
    바로 앞의 가상 크기 읽기 실패는 켠 LV를 끈다. 앵커 — `crates/orbivisor-driver/src/storage/lvm.rs::volume_source`.
  - 결함 의심: 0 채우기가 남은 공유 디스크를 채우지 않고 VM에 내준다. 지금 동작 — 쓰는 VM이 모두 꺼진 공유 디스크(`spec.shared`)를 늘리다 0 채우기가
    실패하면 `opl-zero-from-` 태그가 남는데, 다음 VM 시작은 `share_volume`을 타서 태그를 보지 않고 `lvchange -asy`만 한다. 의심하는 까닭 — 다른
    켜는 길은 지운 볼륨의 옛 데이터를 내주지 않으려고 먼저 채우고, `share_volume`의 주석은 원본이 시작할 때 이미 채웠다고 전제하지만 공유 디스크는
    그 길을 지나지 않는다. 앵커 — `crates/orbivisor-driver/src/storage/lvm.rs::share_volume`, `crates/orbivisor-reconciler/src/resolve.rs::disk`,
    `crates/orbivisor-api/src/volumes.rs::resize_volume`.
  - 결함 의심: CHAP 비밀을 문자열이 아닌 값으로 보내면 400 글에 그 값이 담길 수 있다. 지금 동작 — JSON을 푸는 오류의 글을 그대로 돌려주고, serde의 형
    오류 글은 받은 숫자나 문자열을 적는다. 의심하는 까닭 — `IscsiChap::validate`의 주석은 오류 글에 비밀을 넣지 않는다고 한다. 앵커 —
    `crates/orbivisor-api/src/resources.rs::create_pool`, `crates/orbivisor-api/src/error.rs::from`, `crates/orbivisor-types/src/secret.rs::Secret`.
  - 결함 의심: 웹의 추가 포털 겹침 검사가 대소문자를 구분한다. 지금 동작 — `SAN-b`와 `san-b`를 함께 넣으면 웹은 받고 서버가 400으로 거절한다. 의심하는
    까닭 — 함수 주석은 서버 400과 같다고 한다. 앵커 — `web/src/storage/san.ts::extraPortalError`.
  - host_id 겹침 경보가 두 노드가 함께 켜져 있을 때 울리는지 모른다. 경보는 준비된 풀의 `shared_vg`만 견주는데, 설계 §9.6은 겹친 두 번째 노드의
    거절을 sanlock에 맡긴다. 거절된 노드의 풀은 준비되지 않아 host_id를 알리지 않는다. 앵커 — `crates/orbivisord/src/pools.rs::lvm_shared_check`,
    `crates/orbivisor-api/src/alerts/engine.rs::lock_host_findings`.
  - 임대를 잃은 뒤 켜진 LV가 있는 노드에서 도는 VM의 쓰기가 어떻게 되는지는 sanlock의 동작이라 코드로 확인하지 못했다.

- **추가 대조** — 앞선 LVM 명령이 남은 경우 `shared_reserve_waits_for_an_earlier_lvm_command`가 직접 확인하는 것은 일시 오류 분류다. 재시도 흐름과 대기 이유는 코드로 대조했다.
