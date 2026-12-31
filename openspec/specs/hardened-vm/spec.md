# hardened-vm

> 기준 main `439f0bb0` (2026-12-31) · 도메인 access · 계보 계획 104, 106, 177, 194 · 안내서 `docs/guide/security.md#강화-vm`

## Purpose

강화 VM은 스펙의 `hardened`를 켠 VM이다. UEFI, Secure Boot, TPM, 암호화를 모두 갖추고 GPU를 쓰지 않아야 저장되고, QEMU 격리가 갖춰진 강화
노드에만 놓인다. 민감한 VM을 다루는 운영자가 보안 장치를 하나씩 챙기는 대신 표시 하나로 요구하고, 그 뒤의 고치기가 요구를 몰래 깨지 못하게
하려고 쓴다. 이 스펙은 요구의 전체 목록과 강화 노드의 판정, CLI와 웹이 그 표시를 다루는 방식을 적는다.

## Requirements

### Requirement: 강화 표시는 모든 노드가 알 때만 받는다

API는 `POST /vms`, `PUT /vms/{key}`, 스냅샷 되돌리기로 쓸 스펙의 `hardened`가 참이고 `hardened-vm`을 알리지 않은 노드가 하나라도 있으면, 요구
칸을 보기 전에 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 강화 VM을 모르는 노드가 있다

- **GIVEN** 롤링 업그레이드 중이라 `hardened-vm`을 알리지 않은 노드가 남아 있다
- **WHEN** 요구 칸을 모두 갖춘 강화 VM으로 `POST /vms`를 부른다
- **THEN** 409 `cluster_upgrading`이다
- **AND** 강화하지 않은 VM은 그대로 201이다

#### Scenario: 요구 칸도 빠졌다

- **GIVEN** 같은 클러스터다
- **WHEN** TPM, Secure Boot, 암호화가 없는 스펙에 `"hardened": true`만 더해 만든다
- **THEN** 400 `hardened_requires`가 아니라 409 `cluster_upgrading`이다

#### Scenario: 이미 있는 강화 VM을 고친다

- **GIVEN** 강화 VM이 있는 클러스터에 `hardened-vm`을 알리지 않는 노드가 생겼다
- **WHEN** 그 VM의 메모리만 바꾸는 `PUT /vms/{key}`를 `hardened`를 켠 채 부른다
- **THEN** 409 `cluster_upgrading`이다

#### Scenario: 만들기 전에 확인한다

- **GIVEN** 같은 클러스터다
- **WHEN** 강화 VM으로 `POST /vm-checks`를 부른다
- **THEN** 409가 아니라 200이고 `problems`에 코드 `cluster_upgrading`이 있다

### Requirement: 강화하지 않은 VM의 스펙에는 칸이 없다

API는 `hardened`를 적지 않은 스펙을 강화하지 않은 VM으로 읽고, 거짓인 `hardened`는 저장하는 스펙과 답에 쓰지 않아야 한다(SHALL).

#### Scenario: 강화를 끈다

- **GIVEN** 강화 VM `v1`이 있다
- **WHEN** `"hardened": false`로 `PUT /vms/v1`을 부른다
- **THEN** 200이고 답의 `spec`에 `hardened` 칸이 없다

#### Scenario: 강화 VM을 읽는다

- **WHEN** `"hardened": true`로 VM을 만든다
- **THEN** 201이고 답의 `spec.hardened`는 `true`다

### Requirement: 강화 VM은 요구 칸을 모두 갖춰야 한다

API는 `POST /vms`, `PUT /vms/{key}`, 스냅샷 되돌리기로 쓸 `hardened` 스펙이 칸 검증, GPU 청구 검증, 디스크 암호화 검사, 기밀 VM 검사를 지났는데
`firmware`가 `uefi`이고, `secure_boot`와 `tpm`이 참이고, `encryption`이 있고, `gpus`가 비어 있다는 조건 가운데 하나라도 어기면 400
`hardened_requires`로 거절하고 `details.missing`에 어긴 칸을 모두 이 차례로 적어야 한다(SHALL).

#### Scenario: 강화 VM과 공유 폴더

- **WHEN** 공유 폴더가 있는 VM의 강화 요건을 검사한다
- **THEN** `shares`를 충족하지 못한 항목으로 돌려준다

#### Scenario: 여러 칸이 빠졌다

- **WHEN** `firmware`가 `bios`이고 Secure Boot, TPM, 암호화가 없는 강화 VM을 만든다
- **THEN** 400 `hardened_requires`이고 `details.missing`은 `["firmware", "secure_boot", "tpm", "encryption"]`이다

#### Scenario: 한 칸만 빠졌다

- **WHEN** 다른 칸은 모두 갖추고 `tpm`만 `false`인 강화 VM을 만든다
- **THEN** 400 `hardened_requires`이고 `details.missing`은 `["tpm"]`이다
- **AND** 메시지는 `a hardened VM needs UEFI firmware, secure_boot, tpm and encryption and no gpus; fix tpm (or turn off hardened first)`다

#### Scenario: GPU를 쓴다

- **WHEN** 네 칸이 모두 빠지고 GPU 풀 `a100`을 청한 스펙의 어긴 칸을 센다
- **THEN** `firmware`, `secure_boot`, `tpm`, `encryption`, `gpus` 차례의 다섯이다

#### Scenario: 만들기 전에 확인한다

- **WHEN** 요구 칸이 빠진 강화 VM으로 `POST /vm-checks`를 부른다
- **THEN** 200이고 `problems`의 코드는 `hardened_requires` 하나다

#### Scenario: BIOS에 TPM을 켰다

- **WHEN** `firmware`가 `bios`인데 `tpm`이 `true`인 강화 VM을 만든다
- **THEN** 칸 검증에 먼저 걸려 400 `invalid_request`다

#### Scenario: 암호화하지 않은 디스크를 붙였다

- **WHEN** 평문 볼륨 `data`를 붙이고 `"encryption": {}`를 적은 강화 VM을 TPM 없이 만든다
- **THEN** 400 `disk_not_encrypted`다(빠진 TPM은 그다음에 본다)

### Requirement: 기밀 VM은 Secure Boot와 TPM 없이 강화한다

API는 `hardened`와 `confidential`을 함께 켠 스펙에 `secure_boot`와 `tpm`을 요구하지 않고, UEFI와 암호화와 GPU 없음만 요구해야 한다(SHALL).

#### Scenario: 강화한 기밀 VM

- **GIVEN** `sev-snp`가 준비된 노드와 키 공급자 `main`이 있다
- **WHEN** Secure Boot와 TPM이 없는 `sev-snp` VM에 `hardened`와 `"encryption": {}`를 더해 `POST /vm-checks`를 부른다
- **THEN** `problems`가 비어 있다

#### Scenario: 기밀을 뺀다

- **WHEN** 같은 스펙에서 `confidential`만 빼고 확인한다
- **THEN** 문제는 `hardened_requires`이고 메시지에 `fix secure_boot, tpm`이 있다

#### Scenario: 암호화가 없는 기밀 VM

- **WHEN** `hardened`와 `confidential`을 켜고 `encryption`을 적지 않은 UEFI 스펙의 어긴 칸을 센다
- **THEN** `encryption` 하나다

### Requirement: 강화를 끄기 전에는 요구 칸을 뺄 수 없다

API는 `PUT /vms/{key}`의 결과가 여전히 강화 VM인데 요구 칸이 빠지면 400 `hardened_requires`로 거절하고, 같은 요청에서 `hardened`도 끄면 강화를
까닭으로 막지는 않아야 한다(SHALL).

#### Scenario: TPM만 끈다

- **GIVEN** 요구 칸을 모두 갖춘 강화 VM `v1`이 있다
- **WHEN** `tpm`만 `false`로 바꿔 `PUT /vms/v1`을 부른다
- **THEN** 400 `hardened_requires`이고 `details.missing`은 `["tpm"]`이다

#### Scenario: 강화와 TPM을 함께 끈다

- **WHEN** 같은 요청에 `"hardened": false`를 더해 부른다
- **THEN** 200이고 답의 `spec`에 `hardened`와 `tpm`이 모두 없다

#### Scenario: 강화와 Secure Boot를 함께 끈다

- **GIVEN** 한 번 켠 적이 있어 UEFI 변수가 있는 꺼진 강화 VM이 있다
- **WHEN** `hardened`와 `secure_boot`를 함께 꺼서 `PUT /vms/{key}`를 부른다
- **THEN** `hardened_requires`가 아니라 Secure Boot의 규칙에 걸려 409 `firmware_reset_required`다

### Requirement: 도는 VM도 강화를 켜고 끈다

API는 무중단 이중화에 따른 편집 제한이 없고 강화 조건을 갖춘 VM이 같은 노드에서 계속 돌 때 `PUT /vms/{key}`로 `hardened`만 바꾸는 요청을
정지나 현재 노드의 강화 여부 확인 없이 받아야 한다(SHALL).

#### Scenario: 도는 VM을 강화한다

- **GIVEN** 이중화와 무관한 암호화 VM이 UEFI, Secure Boot, TPM을 쓰며 강화 노드가 아닌 노드에서 돌고 있다
- **WHEN** `"hardened": true`만 더해 `PUT /vms/{key}`를 부른다
- **THEN** 200이고 답의 `spec.hardened`는 `true`이며 VM은 그대로 돈다

#### Scenario: 도는 VM의 강화를 끈다

- **GIVEN** 이중화에 따른 편집 제한이 없는 강화 VM이 돌고 있다
- **WHEN** `hardened`만 꺼서 `PUT /vms/{key}`를 부른다
- **THEN** 200이고 답의 `spec`에 `hardened` 칸이 없다

#### Scenario: Secure Boot도 함께 켜야 한다

- **GIVEN** Secure Boot만 꺼진 채 도는 암호화 VM이 있다
- **WHEN** `hardened`와 `secure_boot`를 함께 켜서 `PUT /vms/{key}`를 부른다
- **THEN** Secure Boot를 바꾸기 때문에 409 `vm_running`이다

#### Scenario: 이중화를 설정한 VM에서 강화를 켠다

- **GIVEN** 모든 노드가 `vm-ft`와 `hardened-vm`을 알리고 `spec.ft`가 있는 VM `web`이 돌고 있다
- **WHEN** `hardened`만 `true`로 바꿔 `PUT /vms/web`을 부른다
- **THEN** 409 `ft_conflict`이고 `details.conflicts`에 `hardened`가 있다
- **AND** 이 검사는 강화에 필요한 칸과 이중화 중의 편집 제한을 검사하기 전에 이뤄진다

#### Scenario: 이중화 설정을 지웠지만 보조 디스크 기록이 남았다

- **GIVEN** `spec.ft`는 없고 `status.ft.replicas`에 볼륨 id가 남은 VM에서 강화 조건 등 스펙 검사를 통과했다
- **WHEN** API가 `hardened` 변경을 저장하기 전에 편집할 수 있는지 확인한다
- **THEN** 409 `ft_active`이고 `hardened`는 바뀌지 않는다

### Requirement: 복제와 되돌리기는 원본 스펙의 강화 표시를 따른다

API와 복제 Task는 `POST /vms/{key}/clone`으로 만드는 VM과 스냅샷으로 되돌린 VM의 `hardened`를 지금 VM의 값이나 요청이 아니라 원본 스펙(복제할
VM이나 템플릿, 고른 스냅샷)의 값으로 두어야 한다(SHALL).

#### Scenario: 강화 VM을 복제한다

- **GIVEN** 꺼진 강화 VM `v1`이 있다
- **WHEN** `v1`을 `c1`로 복제한다
- **THEN** `c1`의 `spec.hardened`는 `true`이고 `encryption`은 새 데이터 키로 채워진다

#### Scenario: 강화 템플릿을 켜면서 배포한다

- **GIVEN** 강화 노드가 아닌 노드 `n1`이 있다
- **WHEN** 강화 템플릿을 `"node": "n1"`, `"start": true`로 `c2`에 배포한다
- **THEN** `c2`는 꺼진 채 만들어지고 Task의 경고에 `not_hardened`와 `start "c2" later`가 있다

#### Scenario: 강화하기 전의 스냅샷으로 되돌린다

- **GIVEN** 암호화 VM의 스냅샷 `s1`을 찍은 뒤 강화를 켰다
- **WHEN** `s1`로 되돌린다
- **THEN** 202이고 되돌린 VM에는 `hardened` 칸이 없다

#### Scenario: 강화했을 때의 스냅샷으로 되돌린다

- **GIVEN** 강화 VM의 스냅샷 `s2`를 찍은 뒤 강화와 TPM을 껐다
- **WHEN** `s2`로 되돌린다
- **THEN** 202이고 되돌린 VM의 `hardened`와 `tpm`은 다시 `true`다

### Requirement: 있는 VM의 암호화는 저장된 값으로 판정한다

API는 있는 VM을 고치는 요청에서 강화의 암호화 요구를 요청 본문의 `encryption`이 아니라 그 VM에 저장된 `encryption`으로 판정해야 한다(SHALL).

#### Scenario: 평문 VM을 강화로 바꾼다

- **GIVEN** UEFI, Secure Boot, TPM을 쓰고 암호화하지 않은 VM이 있다
- **WHEN** `"hardened": true`와 `"encryption": {}`를 더해 `PUT /vms/{key}`를 부른다
- **THEN** 400 `hardened_requires`이고 `details.missing`은 `["encryption"]`이다

#### Scenario: 본문에 암호화를 적지 않았다

- **GIVEN** 나머지 요구 칸을 갖춘 암호화 VM이 있다
- **WHEN** `encryption`을 뺀 본문에 `"hardened": true`를 적어 고친다
- **THEN** 저장된 암호화가 남아 200이다

### Requirement: 강화 노드는 QEMU 격리를 모두 갖춘 노드다

스케줄러는 노드 상태의 `qemu_isolation`에서 `seccomp`가 참이고, `user`가 있고, `error`와 `mcs_error`가 없고, `core_scheduling`이 `on`이나
`no_smt`일 때만 그 노드를 강화 노드로 보아야 한다(SHALL).

#### Scenario: 하나라도 빠진 노드

- **GIVEN** 다른 값은 모두 갖춘 노드다
- **WHEN** `seccomp`가 거짓이거나, `user`가 없거나, `error`나 `mcs_error`가 있거나, `core_scheduling`이 `unsupported`이거나 없다
- **THEN** 그 노드는 강화 노드가 아니다

#### Scenario: SMT가 없는 노드

- **WHEN** 다른 값을 모두 갖춘 노드의 `core_scheduling`이 `no_smt`다
- **THEN** 강화 노드다

#### Scenario: SELinux로 가르지 않는 노드

- **WHEN** `mcs`가 거짓이고 `mcs_error`가 없으며 다른 값을 모두 갖췄다
- **THEN** 강화 노드다

#### Scenario: 격리를 알리지 않은 노드

- **WHEN** 노드 상태에 `qemu_isolation`이 없다
- **THEN** 강화 노드가 아니다

### Requirement: 강화 VM은 강화 노드에만 놓는다

스케줄러는 강화 VM을 켜거나 옮기거나 복구할 노드를 고를 때 강화 노드가 아닌 노드를 `not_hardened` 까닭으로 후보에서 빼야 한다(SHALL).

#### Scenario: 강화 노드가 하나 있다

- **GIVEN** 강화 노드 `hard`와 강화 노드가 아닌 `plain`이 있다
- **WHEN** 강화 VM을 놓을 노드를 고른다
- **THEN** `hard`를 고른다

#### Scenario: 강화 노드가 없다

- **GIVEN** 클러스터의 하나뿐인 노드 `n1`이 강화 노드가 아니다
- **WHEN** 관리자가 노드를 정하지 않고 켜진 강화 VM을 만든다
- **THEN** 409 `no_node`이고 `details.nodes.n1`은 `node "n1" is not hardened for the hardened VM (not_hardened: needs seccomp, a QEMU user, SELinux
  labels without errors and core scheduling)`이다

#### Scenario: 보통 VM

- **WHEN** 같은 노드에 강화하지 않은 VM을 켠다
- **THEN** 강화 노드인지 보지 않고 놓는다

#### Scenario: 노드가 죽은 뒤의 복구

- **GIVEN** 강화 HA VM이 돌던 노드가 죽었다
- **WHEN** 리더가 복구할 노드를 고른다
- **THEN** 강화 노드가 아닌 노드는 고르지 않는다

### Requirement: 켠 채 노드를 정한 요청도 강화 노드여야 한다

API는 강화 VM을 켠 채 만드는 `POST /vms`나 켜는 `PUT /vms/{key}`가 `spec.node`를 정했고 그 노드가 강화 노드가 아니면 409 `no_node`로 거절해야
한다(SHALL).

#### Scenario: 강화 노드가 아닌 노드를 정했다

- **GIVEN** 노드 `n1`이 강화 노드가 아니다
- **WHEN** `power`가 `running`이고 `node`가 `n1`인 강화 VM을 만든다
- **THEN** 409 `no_node`이고 메시지에 `not_hardened`가 있다

#### Scenario: 꺼진 채 만든다

- **WHEN** 같은 노드를 정해 `power`가 `stopped`인 강화 VM을 만든다
- **THEN** 강화 노드인지 보지 않고 201이다

#### Scenario: 이미 그 노드에서 도는 VM

- **GIVEN** 강화 VM이 도는 노드가 나중에 강화 노드가 아니게 됐다
- **WHEN** 그 VM의 레이블을 `PUT /vms/{key}`로 바꾼다
- **THEN** 노드 때문에 막지 않고 200이다

### Requirement: CLI의 강화 옵션은 빠진 보안 장치를 함께 켠다

CLI는 `vm create`나 `vm set`에 `--hardened`를 받으면 `hardened`를 켜고, 주지 않은 `--tpm`과 `--secure-boot`을 켠 값으로 보내고, 스펙에
`encryption`이 없으면 기본 키 공급자를 쓰는 요청 `{}`를 더해야 한다(SHALL).

#### Scenario: 만들 때 강화한다

- **WHEN** `vm create web --disk w --hardened`를 부른다
- **THEN** 본문의 `spec`에 `"hardened": true`, `"tpm": true`, `"secure_boot": true`, `"encryption": {}`가 실린다

#### Scenario: 공급자를 정했다

- **GIVEN** 스펙에 이미 `"encryption": {"provider": "kms"}`가 있다
- **WHEN** `--hardened`를 준다
- **THEN** 암호화 요청은 `kms` 그대로다

#### Scenario: 끈 값을 함께 줬다

- **WHEN** `--hardened --tpm off`로 기밀이 아닌 VM을 만든다
- **THEN** CLI는 TPM을 켜지 않고 보내고, 서버가 400 `hardened_requires`로 답한다

#### Scenario: UEFI 변수가 있는 VM을 강화한다

- **GIVEN** Secure Boot 없이 한 번 켠 꺼진 암호화 VM `web`이 있다
- **WHEN** `vm set web --hardened`를 부른다
- **THEN** Secure Boot까지 켜 보내므로 서버가 409 `firmware_reset_required`로 답한다
- **AND** `vm set web --hardened --secure-boot on --reset-uefi-vars`는 UEFI 변수 초기화를 먼저 끝낸 뒤 강화한다

#### Scenario: 강화를 끈다

- **WHEN** `vm set web --hardened=false`를 부른다
- **THEN** 본문에서 `hardened`만 빼고 TPM, Secure Boot, 암호화는 그대로 둔다
- **AND** `vm web: hardened off`를 찍는다

### Requirement: 웹 만들기는 강화할 수 있는 클러스터에서만 스위치를 보인다

웹 VM 만들기 화면은 용도를 골랐고 바탕이 템플릿이 아니고 모든 노드가 `hardened-vm`을 알릴 때만 "강화 VM" 스위치를 보이고, `disk-encryption`을
알리지 않은 노드가 있으면 켜지 못하게 막아야 한다(SHALL).

#### Scenario: 모르는 노드가 있다

- **WHEN** `hardened-vm`을 알리지 않은 노드가 있는 클러스터에서 만들기 화면을 연다
- **THEN** "강화 VM" 스위치가 없다

#### Scenario: 모든 노드가 안다

- **GIVEN** 모든 노드가 `hardened-vm`과 `disk-encryption`을 알린다
- **WHEN** 만들기 화면에서 용도로 빈 VM을 고른다
- **THEN** 스위치가 보이고 켤 수 있다
- **AND** 용도를 고르기 전에는 스위치가 없다

#### Scenario: 템플릿에서 배포한다

- **WHEN** 바탕으로 템플릿을 고른다
- **THEN** 스위치가 없다

#### Scenario: 디스크 암호화를 모르는 노드가 있다

- **WHEN** 모든 노드가 `hardened-vm`을 알리지만 `disk-encryption`은 그렇지 않다
- **THEN** 스위치는 보이지만 막혀 있고 풍선이 까닭을 알린다

#### Scenario: 키 공급자가 없다

- **GIVEN** 모든 노드가 두 기능을 알리지만 키 공급자가 하나도 없다
- **WHEN** 만들기 화면을 연다
- **THEN** 암호화 칸은 막혀 있지만 "강화 VM" 스위치는 켤 수 있다

### Requirement: 웹 고치기는 암호화 VM만 강화하게 한다

웹 VM 고치기의 보안 칸은 VM이 암호화되지 않았거나 `hardened-vm`을 알리지 않은 노드가 있으면 "강화 VM" 스위치를 켜지 못하게 막고, 기밀 VM이 아닌
VM에서 켜면 UEFI, TPM, Secure Boot를 켠 채 잠가야 한다(SHALL).

#### Scenario: 평문 VM

- **GIVEN** 모든 노드가 `hardened-vm`을 알린다
- **WHEN** 암호화하지 않은 VM `app`의 보안 칸을 연다
- **THEN** 스위치가 막혀 있고 먼저 VM을 암호화하라는 글이 보인다

#### Scenario: 암호화 VM을 강화한다

- **WHEN** 꺼진 암호화 VM `sec`의 스위치를 켜고 저장한다
- **THEN** TPM 스위치는 켜진 채, Secure Boot 스위치도 함께 잠긴다
- **AND** `PUT` 본문의 `spec`은 `hardened`, `tpm`, `secure_boot`가 `true`이고 `firmware`가 `uefi`다

#### Scenario: 펌웨어 칸

- **WHEN** 강화 VM의 고치기 화면에서 펌웨어 고르기를 본다
- **THEN** 막혀 있고 풍선이 먼저 강화를 끄라고 알린다

### Requirement: 웹에서 강화를 끄면 잠금만 풀린다

웹 만들기와 고치기 화면은 "강화 VM" 스위치를 끄면 `hardened`만 끄고, 켤 때 채운 UEFI, TPM, Secure Boot, 암호화 값은 바꾸지 않은 채 잠금을 풀어야
한다(SHALL).

#### Scenario: 만들기에서 켰다 끈다

- **GIVEN** 만들기 화면에서 스위치를 켜 암호화가 켜지고 TPM과 Secure Boot가 잠겼다
- **WHEN** 스위치를 끈다
- **THEN** 암호화, TPM, Secure Boot는 켜진 채 남고 이제 끌 수 있다

### Requirement: 웹은 기밀 VM을 강화할 때 TPM과 Secure Boot를 켜지 않는다

웹 화면은 기밀 VM의 강화 스위치를 켜면 UEFI만 맞추고, 강화 VM의 기밀을 끄면 TPM과 Secure Boot를 다시 켜야 한다(SHALL).

#### Scenario: 강화한 뒤 기밀을 고른다

- **GIVEN** 만들기 화면에서 "강화 VM" 스위치를 켰다
- **WHEN** 기밀 VM으로 SEV-SNP를 고르고 만든다
- **THEN** `POST /vms`의 `spec`에 `hardened`가 `true`, `confidential`이 `sev-snp`, `encryption`이 `{}`이고 `tpm`과 `secure_boot`는 없다

#### Scenario: 기밀을 끈다

- **GIVEN** 고치기 화면에서 강화 VM의 기밀을 SEV-SNP로 골랐다
- **WHEN** 기밀을 끈다
- **THEN** 강화 스위치는 켜진 채이고 TPM과 Secure Boot가 다시 켜진다

#### Scenario: 기밀 VM을 강화한다

- **WHEN** 이미 기밀인 VM의 강화 스위치를 켠다
- **THEN** UEFI만 맞추고 TPM과 Secure Boot는 켜지 않는다

### Requirement: 웹 고치기는 강화 표시를 지킨 채 저장한다

웹 VM 고치기 화면은 읽은 VM의 `hardened`를 폼에 담아, 강화 VM이면 `"hardened": true`를 보내고 강화하지 않은 VM이면 `hardened` 칸을 보내지 않아야
한다(SHALL).

#### Scenario: 강화 VM의 다른 칸을 고친다

- **WHEN** 강화 VM을 폼으로 읽어 그대로 요청 스펙으로 바꾼다
- **THEN** `hardened`가 `true`로 남는다

#### Scenario: 보통 VM

- **WHEN** 강화하지 않은 VM을 폼으로 읽어 요청 스펙으로 바꾼다
- **THEN** `hardened` 칸이 없다

### Requirement: 웹은 강화 VM에 배지를 붙인다

웹 화면은 VM 목록의 이름 옆과 VM 상세의 머리에 `hardened`가 참인 VM마다 "강화" 배지를 보여야 한다(SHALL).

#### Scenario: 목록과 상세

- **GIVEN** 강화 VM `sec`과 보통 VM `app`이 있다
- **WHEN** VM 목록과 `sec`의 상세를 연다
- **THEN** `sec`에만 "강화" 배지가 있고, 풍선은 강화 노드에서만 돌고 메모리를 합치지 않는다고 알린다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 강화 표시는 모든 노드가 알 때만 받는다 | `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/cluster.rs::require_feature` `crates/orbivisor-types/src/node.rs::HARDENED_VM` `crates/orbivisor-api/src/vm_checks.rs::check_planned_in` | `crates/orbivisor-api/tests/hardened.rs::hardened_vm_waits_for_every_node_to_know_hardened_vm` | 시험 |
| 강화하지 않은 VM의 스펙에는 칸이 없다 | `crates/orbivisor-types/src/vm.rs::VmSpec` | `crates/orbivisor-api/tests/hardened.rs::hardened_vm_keeps_its_requirements_until_hardened_is_off` `crates/orbivisor-types/src/vm.rs::hardened_missing_lists_every_missing_field_in_order` | 시험 |
| 강화 VM은 요구 칸을 모두 갖춰야 한다 | `crates/orbivisor-types/src/vm.rs::hardened_missing` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vms.rs::check_hardened` `crates/orbivisor-api/src/vms.rs::hardened_requires` | `crates/orbivisor-api/tests/hardened.rs::hardened_vm_lists_every_missing_requirement` `crates/orbivisor-types/src/vm.rs::hardened_missing_lists_every_missing_field_in_order` `crates/orbivisor-types/src/vm.rs::a_vm_without_shares_is_unchanged` | 시험 |
| 기밀 VM은 Secure Boot와 TPM 없이 강화한다 | `crates/orbivisor-types/src/vm.rs::hardened_missing` | `crates/orbivisor-api/tests/confidential.rs::hardened_confidential_vm_needs_no_secure_boot_or_tpm` `crates/orbivisor-types/src/vm.rs::hardened_confidential_does_not_need_secure_boot_or_tpm` | 시험 |
| 강화를 끄기 전에는 요구 칸을 뺄 수 없다 | `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/vms.rs::check_hardened` | `crates/orbivisor-api/tests/hardened.rs::hardened_vm_keeps_its_requirements_until_hardened_is_off` | 시험 |
| 도는 VM도 강화를 켜고 끈다 | `crates/orbivisor-api/src/vms.rs::write_spec` `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vm_firmware.rs::check_secure_boot_change` `crates/orbivisor-api/src/vms.rs::update_vm` `crates/orbivisor-api/src/ft_api.rs::check_conflicts` `crates/orbivisor-types/src/ft.rs::VmSpec::ft_conflicts` `crates/orbivisor-api/src/ft_api.rs::holds` `crates/orbivisor-api/src/ft_api.rs::check_edit` `crates/orbivisor-api/src/vms.rs::check_hardened` | — | 코드 (실기 미확인) |
| 복제와 되돌리기는 원본 스펙의 강화 표시를 따른다 | `crates/orbivisor-api/src/snapshots.rs::clone_vm` `crates/orbivisor-types/src/template.rs::apply_overrides` `crates/orbivisor-api/src/tasks/clone.rs::clone` `crates/orbivisor-api/src/tasks/clone.rs::start_node` `crates/orbivisor-api/src/snapshots.rs::revert_snapshot` `crates/orbivisor-api/src/tasks/snapshot.rs::write_reverted_spec` | — | 코드 |
| 있는 VM의 암호화는 저장된 값으로 판정한다 | `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/vms.rs::check_hardened` | — | 코드 |
| 강화 노드는 QEMU 격리를 모두 갖춘 노드다 | `crates/orbivisor-types/src/node.rs::QemuIsolation` `crates/orbivisor-api/src/scheduler.rs::not_hardened` | `crates/orbivisor-api/src/scheduler.rs::hardened_vm_goes_only_to_hardened_nodes` | 시험 |
| 강화 VM은 강화 노드에만 놓는다 | `crates/orbivisor-api/src/scheduler.rs::base_fits` `crates/orbivisor-api/src/scheduler.rs::not_hardened` `crates/orbivisor-api/src/vms.rs::starts_on` `crates/orbivisor-api/src/vms.rs::no_node_error` | `crates/orbivisor-api/tests/hardened.rs::hardened_vm_runs_only_on_hardened_nodes` `crates/orbivisor-api/src/scheduler.rs::hardened_vm_goes_only_to_hardened_nodes` | 시험 (실기 미확인) |
| 켠 채 노드를 정한 요청도 강화 노드여야 한다 | `crates/orbivisor-api/src/vms.rs::prepare_with` `crates/orbivisor-api/src/scheduler.rs::not_hardened` | `crates/orbivisor-api/tests/hardened.rs::hardened_vm_runs_only_on_hardened_nodes` | 시험 (실기 미확인) |
| CLI의 강화 옵션은 빠진 보안 장치를 함께 켠다 | `crates/orbivisorctl/src/firmware.rs::firmware_update` `crates/orbivisorctl/src/firmware.rs::firmware_done` `crates/orbivisorctl/src/firmware.rs::FirmwareArgs` `crates/orbivisorctl/src/cli.rs::VmSet` | `crates/orbivisorctl/src/firmware.rs::firmware_update_makes_a_vm_hardened` `crates/orbivisorctl/src/cli.rs::lockdown_and_hardened_commands_parse` | 시험 |
| 웹 만들기는 강화할 수 있는 클러스터에서만 스위치를 보인다 | `web/src/vmBuilder/HardenedSwitch.tsx::HardenedSwitch` `web/src/vmBuilder/BuilderPage.tsx::BuilderPage` `web/src/storage/san.ts::clusterHas` `web/src/encryption/model.ts::encryptionReady` | `web/src/vmBuilder/EncryptSlot.test.tsx` | 시험 |
| 웹 고치기는 암호화 VM만 강화하게 한다 | `web/src/vms/form/FirmwareSection.tsx::SecuritySection` `web/src/vms/form/GeneralSection.tsx::GeneralSection` `web/src/vms/hardened.ts::hardenedFields` | `web/src/vms/VmFormPage.test.tsx` | 시험 |
| 웹에서 강화를 끄면 잠금만 풀린다 | `web/src/vmBuilder/HardenedSwitch.tsx::HardenedSwitch` `web/src/vms/form/FirmwareSection.tsx::SecuritySection` `web/src/vmBuilder/EncryptSlot.tsx::EncryptSlot` | — | 코드 |
| 웹은 기밀 VM을 강화할 때 TPM과 Secure Boot를 켜지 않는다 | `web/src/vms/hardened.ts::hardenedFields` `web/src/vms/form/FirmwareSection.tsx::ConfidentialField` | `web/src/vmBuilder/Confidential.test.tsx` `web/src/vms/form/SecuritySection.test.tsx` | 시험 |
| 웹 고치기는 강화 표시를 지킨 채 저장한다 | `web/src/vms/form.ts::fromVm` `web/src/vms/form.ts::toSpec` | `web/src/vms/form.test.ts` | 시험 |
| 웹은 강화 VM에 배지를 붙인다 | `web/src/vms/VmListPage.tsx::VmListPage` `web/src/vms/detail/VmHeader.tsx::VmHeader` | — | 코드 |

## 확인 메모

- **439f0bb0 대조** — 강화 VM과 공유 폴더 조건을 반영했다. 공유를 넣은 경우와 비운 경우의 자료형 시험을 대조했다.

- **계보**:
  - 설계 `docs/superpowers/specs/2026-12-14-lockdown-baseline-design.md` §5와 계획 104의 104-3이 표시, 요구 칸, 강화 노드, 배치를, 104-4가 CLI와
    웹, 미리 확인의 암호화 요청을 더했다.
  - 계획 106(설계 `docs/superpowers/specs/2026-12-15-confidential-vm-design.md` §2)이 기밀 VM의 요구에서 Secure Boot와 TPM을 뺐다.
- **실기 미확인**: 계획 `docs/superpowers/plans/2026-12-14-plan104-lockdown-baseline.md`의 상태 줄과 "실험실" 절은 실험실 노드에 Secure Boot
  펌웨어가 없어 강화 VM을 켜 보지 못했고 `not_hardened`도 나오지 않았다고 적었다. `docs/superpowers/plans/2026-12-04-remaining-work.md`도 강화 VM
  켜기를 남은 확인으로 든다. 켜는 노드를 고르는 두 요구사항과 도는 VM의 강화를 바꾸는 요구사항에 붙였다. 요구 칸의 400과 꺼진 채 만들기는
  실험실에서 확인했다고 적혀 있다.
- **문서와 코드의 차이**:
  - `docs/guide/security.md#강화-vm`의 "배치" — 맞는 노드가 없으면 409 `no_node`다 — 노드가 정해진 꺼진 VM의 `start`, 대상을 정한 옮기기, 꺼서
    옮기기는 409 `no_capacity`이고 메시지에 `not_hardened`가 있다. `start`는 그 노드가 유지보수 중이면 409 `node_unavailable`, hard 규칙을 어기면 409
    `placement_rule`이다(`crates/orbivisor-api/src/vms.rs::start_spec`, `crates/orbivisor-api/src/vms.rs::check_migration`,
    `crates/orbivisor-api/src/vms.rs::cold_move_fits`).
  - 같은 문서의 "웹" 절 — 만들기의 스위치는 빈 VM 바탕이고 모든 노드가 `hardened-vm`을 알 때 쓴다 — 모든 노드가 `disk-encryption`도 알려야 켤 수
    있다(`web/src/vmBuilder/HardenedSwitch.tsx::HardenedSwitch`).
  - `docs/guide/security.md#강화-vm`의 "있는 VM" — `vm set VM --hardened`에서 UEFI 변수가 이미 있는 VM의 Secure Boot는 `--reset-uefi-vars`다 — 이
    옵션은 `--secure-boot`을 함께 줄 때만 받으므로 `--hardened --secure-boot on --reset-uefi-vars`로 적어야 한다
    (`crates/orbivisorctl/src/cli.rs::VmSet`).
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 강화 표시는 모든 노드가 알 때만 받는다: "요구 칸도 빠졌다"(`crates/orbivisord/tests/upgrade.rs`가 옛 판이 있을 때만 단언한다), "이미 있는 강화
    VM을 고친다", "만들기 전에 확인한다"
  - 강화 VM은 요구 칸을 모두 갖춰야 한다: 메시지 전문, "BIOS에 TPM을 켰다", "암호화하지 않은 디스크를 붙였다"
  - 강화를 끄기 전에는 요구 칸을 뺄 수 없다: "강화와 Secure Boot를 함께 끈다"
  - 강화 VM은 강화 노드에만 놓는다: `details.nodes`의 글 전문(시험은 `not_hardened`만 본다), "노드가 죽은 뒤의 복구"
  - 켠 채 노드를 정한 요청도 강화 노드여야 한다: "꺼진 채 만든다"(시험은 노드를 정하지 않은 꺼진 VM만 만든다), "이미 그 노드에서 도는 VM"
  - CLI의 강화 옵션은 빠진 보안 장치를 함께 켠다: "끈 값을 함께 줬다", "UEFI 변수가 있는 VM을 강화한다", "강화를 끈다"의 나머지 칸이 남는 것
  - 웹 만들기는 강화할 수 있는 클러스터에서만 스위치를 보인다: 용도를 고르기 전, "템플릿에서 배포한다", "디스크 암호화를 모르는 노드가 있다",
    "키 공급자가 없다"의 스위치
  - 웹 고치기는 암호화 VM만 강화하게 한다: `hardened-vm`을 모르는 노드가 있을 때의 막음, "펌웨어 칸"
  - 웹은 기밀 VM을 강화할 때 TPM과 Secure Boot를 켜지 않는다: "기밀 VM을 강화한다"
- **다루지 않는 것**:
  - 강화 VM의 암호화 풀기 거절, 암호화 요청과 데이터 키, 평문 디스크의 400 `disk_not_encrypted` — `disk-encryption`. 키 공급자 — `key-providers`
  - 강화 VM의 메모리를 KSM으로 합치지 않는 것(`mem-merge=off`), 노드가 `qemu_isolation`의 값을 정하고 모든 VM에 거는 방식 — `qemu-isolation`
  - Secure Boot와 TPM 자체, 둘을 바꿀 수 있는 때(409 `firmware_reset_required`), 펌웨어 초기화, 능력이 없는 노드를 거르는 것 — `vm-firmware`
  - 노드가 정해진 꺼진 VM의 `start`가 다른 노드로 바꾸거나 거절하는 차례 — `vm-power`. 옮기기의 거절 — `live-migration`, `cold-move`
  - 고치기의 공통 규칙과 권한, 칸 검증 — `vm-config`. 만들기 전 확인의 틀 — `vm-create-check`. 만들기 화면이 암호화를 켜고 잠그는 것과 미리 확인의
    문제를 보이는 글 — `vm-create-wizard`
  - 배치 규칙 — `placement-rules`. HA 복구의 차례 — `ha-recovery`. 복제·배포의 나머지와 덮어쓰기 — `templates-clones`. 스냅샷 되돌리기의 나머지 —
    `vm-snapshots`(여기서는 강화 표시가 어떻게 되는지만 적었다)
  - 점검 항목 `vm-hardened`의 판정 — `security-baseline`. 신뢰된 노드 — `host-trust`. 노드의 잠금 모드 — `lockdown`
  - 기밀 VM과 함께 쓸 수 없는 칸(강화를 함께 켜도 400 `confidential_conflicts`가 먼저다), 웹이 기밀을 고를 때 그 칸을 끄고 잠그는 것, 기밀 VM의 노드
    능력 — `confidential-vm`
  - 다른 클러스터가 강화 VM을 받는 것(TPM을 쓰는 암호화 VM은 409 `vtpm_encrypted`) — `fleet-incoming`. 백업 사본 받기 — `backup-copies`. 백업 복원 —
    `backup-restore`. 가져오기(가져온 VM은 늘 강화하지 않은 VM이다) — `vm-import`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심: CLI가 강화한 기밀 VM에 TPM과 Secure Boot를 켜 보낸다. 지금 동작 — `vm create … --hardened --confidential sev-snp`는 주지 않은 두 값을
    켜므로 서버가 400 `confidential_conflicts`로 거절한다. 기밀 VM에 `vm set … --hardened`만 줘도 같다. `--tpm off --secure-boot off`를 함께 주면
    받는다. 의심하는 까닭 — 서버와 웹은 이 조합에 두 값을 요구하지 않고 안내서도 함께 쓸 수 있다고 한다. 웹 만들기의 CLI 미리 보기도 `--preset
    windows11`이 붙지 않으면 끈 값을 적지 않아 거절될 명령을 보인다. 앵커 — `crates/orbivisorctl/src/firmware.rs::firmware_update`,
    `web/src/vmBuilder/model/cli.ts::cliPlan`.
  - 결함 의심: 이미 놓인 강화 VM을 다시 켜는 길은 강화 노드인지 보지 않는다. 지금 동작 — 격리 설정이나 커널이 바뀌어 강화 노드가 아니게 된 노드(또는
    강화 노드가 아닌 노드에서 도는 VM을 강화한 경우)에서 `reboot`, 노드나 게스트가 멈춘 뒤 노드가 스스로 다시 켜기, 메모리 스냅샷으로 되돌리기는 같은
    노드에서 새 QEMU를 띄운다. `qemu_isolation.error`가 있을 때만 켜기가 실패하고, seccomp·QEMU 사용자·SELinux 라벨·core scheduling이 빠진 것은 그대로
    켜져 `running`이 된다. 웹의 "강화" 배지와 점검 `vm-hardened`는 `spec.hardened`만 보므로 강화된 VM으로 보인다. 의심하는 까닭 — 설계 §5는 강화 VM을
    강화 노드에만 둔다고 하고 `start`는 같은 노드를 거절하며, `reboot`은 CPU·NUMA·한도를 끄기 전에 본다. 안내서의 "이미 그 노드에서 도는 VM은 막지
    않는다"가 다시 켜기까지 뜻하는지는 적혀 있지 않다. 라이브 복원도 고른 노드가 강화 노드인지 보지 않지만, 암호화한 디스크가 든 백업의 라이브
    복원은 Task가 거절하므로(`crates/orbivisor-api/src/tasks/backup.rs::restore`) 디스크가 있는 강화 VM은 그 길로 켜지지 않는다. 앵커 — `crates/orbivisor-api/src/vms.rs::act_on_vm`,
    `crates/orbivisor-reconciler/src/worker.rs::start`, `crates/orbivisor-api/src/tasks/snapshot.rs::revert`. 호스트 신뢰의 같은 길은 Q-856·Q-857이다.
  - 결함 의심: 배포의 `gpus` 덮어쓰기로 GPU를 쓰는 강화 VM이 생긴다. 지금 동작 — 강화 VM이나 템플릿을 복제하며 `gpus`를 주면 GPU 풀·프로필 규칙과
    권한만 보고 202로 받고, Task도 요구 칸을 보지 않는다. `hardened`가 참이고 `gpus`가 있는 VM이 남아 켜질 수 있고, 그 뒤의 `PUT`은 다른 칸만 바꿔도 400
    `hardened_requires`다. 의심하는 까닭 — 만들기와 고치기는 같은 스펙을 400으로 막고, API 설명은 덮어쓰기가 VM 만들기와 같은 검사를 한다고 하며,
    안내서는 GPU 통과를 막는다고 한다. 앵커 — `crates/orbivisor-api/src/snapshots.rs::clone_vm`, `crates/orbivisor-types/src/template.rs::apply_overrides`.
    고칠 자리는 `templates-clones`의 몫이다.
  - 결함 의심: 웹 고치기의 강화 스위치가 저장할 수 없는 때도 켜진다. 지금 동작 — 스위치는 기능과 암호화만 보고 막는다. Secure Boot가 꺼지고 기밀이
    아닌 암호화 VM이 돌고 있거나 UEFI 변수가 있으면 스위치가 잠긴 Secure Boot까지 켠 값으로 바꾸고, 저장은 409 `vm_running`이나
    `firmware_reset_required`가 된다. 의심하는 까닭 — 바로 아래 Secure Boot 스위치는 같은 두 때에 잠기고 까닭을 보이는데 강화 스위치는 막지 않는다. 앵커 —
    `web/src/vms/form/FirmwareSection.tsx::SecuritySection`.
  - 의문: 받은 백업의 강화 표시는 기능을 보지 않는다. 다른 클러스터의 백업 사본을 받을 때 TPM, Secure Boot, 게스트 에이전트는 기능을 보지만
    `hardened`는 그대로 담는다. 다만 받기는 먼저 이 빌드보다 버전이 낮거나 버전을 적지 않은 노드가 있으면 409 `cluster_upgrading`으로 끝나므로, 보통의
    롤링 업그레이드에서는 옛 노드가 기록을 풀지 못하는 일이 없다. 남는 것은 버전 값은 같고 기능 목록이 다른 노드가 섞인 때뿐이다. 앵커 —
    `crates/orbivisor-api/src/backup_receive.rs::adapt_spec`, `crates/orbivisor-api/src/cluster.rs::require_current`. 고칠 자리는 `backup-copies`의 몫이다(대장 `Q-918`).
    백업 복원은 앞의 버전 검사도 없다(대장 `Q-882`).
  - 의문: 도는 VM의 강화를 바꾼 것이 보류로 보이지 않는다. 메모리 합치기는 QEMU를 새로 띄울 때 바뀌지만 핫플러그 Task도
    `status.hardware.pending`도 생기지 않아, 다시 켜야 하는지 알 수 없다. `docs/guide/vms.md#vm-무중단-유형-변경`은 실행 중에 할 수 없는 것이 보류로
    남는다고 하지만 표에 강화는 없다. 앵커 — `crates/orbivisor-types/src/hotplug.rs::hardware_changed`, `crates/orbivisor-types/src/vm.rs::RunningHardware`.
  - 의문: `hardened`를 모르는 클라이언트가 그 칸을 뺀 `PUT /vms/{key}`를 보내면 강화가 조용히 꺼진다. 같은 함수는 `template`을 빼먹은 요청에는 저장된
    값을 둔다. 계획 104는 웹 폼에서 같은 일을 찾아 폼만 고쳤다. 앵커 — `crates/orbivisor-api/src/vms.rs::update_vm`.
  - 의문: 강화를 켜고 끈 것이 감사 설명에 남지 않는다. 고치기의 설명은 CPU, NUMA, 속도 제한, GPU, 크기, HA, 주소의 바뀜만 적고, 스냅샷 되돌리기로 강화가
    꺼져도 설명이 없다. 앵커 — `crates/orbivisor-api/src/vms.rs::update_vm`, `crates/orbivisor-api/src/snapshots.rs::revert_snapshot`.
  - 의문: 웹은 `no_node`의 까닭이 기밀 VM, 호스트 신뢰, 내장 DHCP이면 할 일을 덧붙이지만 `not_hardened`에는 덧붙이지 않는다. 앵커 —
    `web/src/i18n/errors.ts::errorMessage`.
  - 이미 대장에 있는 것: 펌웨어 초기화로 강화 VM의 Secure Boot를 끌 수 있다(Q-261), 격리에 실패한 노드를 보통 VM의 후보로 남긴다(Q-318), 쿠키 만들기가
    실패해도 노드 상태는 `on`이라 강화 노드로 판정된다(Q-328), 되돌리기의 추가 권한 검사는 Q-264에서 보완했다. 노드를 정한 요청의 409 `no_node`는
    노드를 볼 수 없는 사용자에게도 노드 이름이 든 글을 그대로 준다 — Q-553과 뿌리가 같다(`crates/orbivisor-api/src/vms.rs::hide_node_reasons`는
    `details`가 있을 때만 가린다).
