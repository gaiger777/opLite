# security-baseline

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 access · 계보 계획 104, 178·105·106·122·123, 172, 175, 176, 201 · 안내서 `docs/guide/security.md#보안-기준-점검`, `docs/guide/security.md#점검-항목과-고치는-법`

## Purpose

보안 기준 점검은 클러스터 설정, 노드, VM을 정해진 38개 항목과 견주어 점수 하나와 항목마다의 결과를 낸다. 운영자는 CLI나 웹 화면에서 무엇이
빠졌는지 보고 고칠 곳으로 간다. 점검은 읽기만 하고 아무것도 바꾸지 않으며, 점수가 낮아도 경보를 울리지 않는다. 점검이 보는 노드의 보안 사실을
노드가 모으는 일도 여기서 다룬다.

## Requirements

### Requirement: 점검은 부를 때마다 지금 상태로 셈해 정해진 차례로 답한다

API는 `GET /security-baseline`을 받으면 저장해 둔 결과가 없이 그때의 클러스터 상태로 점검해, `score`와 `items`를 담고 `items`를 클러스터, 이름 순의
노드, 이름 순의 VM 차례로 늘어놓아 200으로 답해야 한다(SHALL).

#### Scenario: 사용자가 바꿀 수 없는 프록시 VM이 있다

- **WHEN** `appliance`가 설정된 부하 분산 프록시와 일반 VM이 보안 기준 조회 범위에 있다
- **THEN** 프록시는 VM 가시성 검사 전 대상 목록에서 빠지고 일반 VM만 읽기 권한에 따라 평가한다

#### Scenario: 항목 하나의 꼴

- **WHEN** 노드 `n1`의 시계가 맞아 `time-sync`가 통과한다
- **THEN** 그 항목은 `{"check": "time-sync", "target": {"kind": "node", "name": "n1"}, "result": "pass", "weight": 1}` 꼴이다
- **AND** `target.kind`는 `cluster`·`node`·`vm` 가운데 하나이고, 클러스터 항목의 `target.name`은 `cluster`다
- **AND** 까닭이 있는 항목에만 짧은 영어 글 `detail`이 더 있다

#### Scenario: 차례

- **GIVEN** VM `plain`과 `hard`가 있다
- **WHEN** 점검한다
- **THEN** `hard`의 `vm-secure-boot`, `vm-tpm`, `vm-encryption`, `vm-hardened`, `vm-confidential`이 먼저 나오고 `plain`의 같은 다섯 항목이 뒤따른다

#### Scenario: 상태가 바뀐 뒤

- **GIVEN** 노드가 아직 보안 사실을 알리지 않아 `time-sync`가 `unknown`이다
- **WHEN** 노드 상태에 `time_synced: true`가 적힌 뒤 다시 부른다
- **THEN** `time-sync`는 `pass`다

#### Scenario: 오프라인 노드

- **GIVEN** 보안 사실을 알린 노드가 오프라인이 되었다
- **WHEN** 점검한다
- **THEN** 그 노드의 항목도 나오고, 결과는 마지막으로 적힌 노드 상태로 정한다

### Requirement: 부른 주체가 볼 수 있는 대상만 담는다

API는 루트 `cluster.read` 권한이 있는 주체에게만 클러스터와 노드 항목을 주고, VM 항목은 그 주체가 볼 수 있으며 템플릿과 관리 어플라이언스를 제외한 VM의 것만 주어야
한다(SHALL).

#### Scenario: 관리자

- **GIVEN** 노드 `node1`, VM `a1`·`r1`, 템플릿 `tmpl`이 있다
- **WHEN** 관리자가 `GET /security-baseline`을 부른다
- **THEN** 대상은 클러스터, `node1`, `a1`, `r1`이고 `tmpl`은 없다

#### Scenario: 폴더 하나만 맡은 사용자

- **GIVEN** 전역 역할이 `none`인 사용자가 `a1`이 든 폴더에서만 `operator`다
- **WHEN** 그 사용자가 부른다
- **THEN** 200이고 대상은 `a1` 하나다
- **AND** 점수도 `a1`의 항목만으로 셈한다

#### Scenario: 아무것도 볼 수 없는 사용자

- **WHEN** 전역 역할이 `none`이고 받은 권한이 없는 사용자가 부른다
- **THEN** 403이 아니라 200이고 `items`는 빈 배열, `score`는 100이다

#### Scenario: 위임받은 노드만 볼 수 있는 사용자

- **GIVEN** 루트 `cluster.read`가 없는 사용자가 호스트 폴더로 노드 `n1`을 위임받아 `GET /nodes`에서 `n1`을 본다
- **WHEN** 그 사용자가 부른다
- **THEN** 200이고 `n1`의 항목은 없다

### Requirement: 점수는 모름을 뺀 무게 가운데 통과한 무게의 비율이다

API는 `score`를 `pass`인 항목의 무게 합을 `unknown`이 아닌 항목의 무게 합으로 나눈 백분율의 반올림 값으로 하고, 셀 항목이 없으면 100으로 해야
한다(SHALL).

#### Scenario: 경고도 통과가 아니다

- **WHEN** 무게 1인 항목이 `pass`이고 무게 2인 항목이 `warn`이다
- **THEN** 점수는 33이다

#### Scenario: 모름은 세지 않는다

- **WHEN** 무게 1의 `pass`, 무게 1의 `fail`, 무게 5의 `unknown`이 있다
- **THEN** 점수는 50이다

#### Scenario: 반올림

- **WHEN** 무게 1의 `pass`와 무게 7의 `fail`이 있다(12.5%)
- **THEN** 점수는 13이다

#### Scenario: 셀 항목이 없다

- **WHEN** 항목이 없거나 모두 `unknown`이다
- **THEN** 점수는 100이다

### Requirement: 항목마다 무게가 정해져 있고 가벼운 항목의 실패는 경고다

API는 고정된 항목 표의 무게를 항목의 `weight`에 담고, 표에서 경고형으로 정한 18개 항목의 실패를 `fail`이 아니라 `warn`으로 답해야 한다(SHALL).

#### Scenario: 무게 3과 2

- **WHEN** 항목의 무게를 본다
- **THEN** `lockdown`, `node-lockdown`, `ssh-root-login`, `qemu-seccomp`, `qemu-user`, `node-trust`는 3이다
- **AND** `two-factor`, `host-trust`, `api-token-expiry`, `stored-secrets`, `selinux`, `qemu-mcs`, `core-scheduling`, `cpu-vulnerabilities`, `kernel-lockdown`, `module-sig`는 2다
- **AND** 나머지 22개는 1이고, 표의 38개 무게 합은 60이다

#### Scenario: 경고형 항목

- **WHEN** 경고형 항목이 실패한다
- **THEN** `cvm-firmware-same`, `api-token-expiry`, `pdu-legacy`, `ssh-password-auth`, `ksm-shared`, `host-secure-boot`, `host-firewall`, `updates`,
  `swap-encryption`, `host-tpm`, `measured-boot`, `cvm-support`, `container-node`, `container-isolation-emulated`, `vm-tpm`, `vm-hardened`, `vm-confidential`, `container-nesting`은 `warn`이다

#### Scenario: 정도에 따라 갈리는 항목

- **WHEN** 경고형이 아닌 `host-trust`와 `ima`를 판단한다
- **THEN** 일부만 갖춘 상태(`host-trust`의 `audit`, `ima`의 측정만·기록만)는 `warn`이고 꺼진 상태는 `fail`이다

### Requirement: 노드가 알리지 않은 값은 실패가 아니라 모름이다

API는 노드 항목이 볼 값이 노드 상태에 없으면, 잠금 모드나 다른 사실만으로 정해지는 항목(`node-lockdown`, SSH 두 항목, `qemu-mcs`, `container-node`, `container-isolation-emulated`)이 아닌 한 그 항목을
`unknown`으로 하고 `detail`에 까닭을 담아야 한다(SHALL).

#### Scenario: 보안 사실이 없는 노드

- **GIVEN** 잠금 모드가 `normal`이고 호스트 신뢰가 `audit`인데 노드 상태에 격리·잠금·업데이트·보안 사실이 하나도 없다(예: 이 칸들을 모르는 옛 판)
- **WHEN** 점검한다
- **THEN** 커널을 공유하는 컨테이너가 없다면 `container-node`와 `container-isolation-emulated`는 `pass`, 나머지 22개는 `unknown`이다
- **AND** `detail`은 `updates`가 `updates are not checked on this node`, `node-trust`가 `no attestation verdict yet`이고 나머지는 `not reported by the node`다

#### Scenario: 섞인 판

- **GIVEN** 롤링 업그레이드 중이라 새 칸을 모르는 노드가 있다
- **WHEN** 점검한다
- **THEN** 409로 거절하지 않고 200으로 답하며, 그 노드의 항목은 알리지 않은 것만 `unknown`이다
- **AND** 그 노드가 기능 `disk-encryption`을 알리지 않으면 클러스터 항목 `default-key-provider`도, `api-token-policy`를 알리지 않으면 `api-token-expiry`도 `unknown`이다

#### Scenario: 위트니스

- **GIVEN** 잠금 모드가 켜져 있고 위트니스가 잠금을 맞춰 `status.lockdown.ssh`를 `off`로 알렸다
- **WHEN** 점검한다
- **THEN** 위트니스도 노드 항목 24개로 나온다
- **AND** `node-lockdown`, `ssh-root-login`, `ssh-password-auth`, `container-node`, `container-isolation-emulated`는 `pass`이고 나머지는 `unknown`이다

### Requirement: 클러스터 설정 항목은 보호 장치가 켜져 있는지 본다

API는 클러스터 설정과 키 공급자 목록으로 `lockdown`, `two-factor`, `host-trust`, `default-key-provider`를 판단해, 켜거나 정한 것이 없으면 `fail`로
해야 한다(SHALL).

#### Scenario: 잠금 모드

- **WHEN** 잠금 모드 설정이 없거나 `off`다
- **THEN** `lockdown`은 `fail`이고, `normal`이나 `strict`면 `pass`다

#### Scenario: 2단계 인증 정책

- **GIVEN** `two_factor` 설정이 있지만 `roles`와 `realms`가 모두 비어 있다
- **WHEN** 점검한다
- **THEN** `two-factor`는 `fail`이다(아무에게도 요구하지 않는다)
- **AND** 둘 가운데 하나에 값이 있으면 `pass`다

#### Scenario: 호스트 신뢰 모드

- **WHEN** 호스트 신뢰 모드가 `enforce`, `audit`, `off`다
- **THEN** `host-trust`는 차례로 `pass`, `warn`, `fail`이다

#### Scenario: 기본 키 공급자

- **WHEN** 키 공급자가 있지만 기본으로 정한 것이 없다
- **THEN** `default-key-provider`는 `fail`이고, 기본 공급자가 있으면 `pass`다
- **AND** 기능 `disk-encryption`을 알리지 않은 노드가 하나라도 있으면 공급자와 상관없이 `unknown`이다

### Requirement: 오래 살거나 약한 자격이 남아 있으면 경고한다

API는 기한 없는 API 토큰이 있거나 정책이 그것을 허락하면 `api-token-expiry`를, SNMP v2c나 SHA-1 인증을 쓰는 스마트 PDU가 있으면 `pdu-legacy`를
`warn`으로 하고 `detail`에 수나 이름을 담아야 한다(SHALL).

#### Scenario: 기한 없는 토큰이 남아 있다

- **GIVEN** 정책 `api_tokens.allow_no_expiry`가 거짓이고 기한 없는 토큰이 2개 있다
- **WHEN** 점검한다
- **THEN** `api-token-expiry`는 `warn`이고 `detail`은 `2 API token(s) never expire`다

#### Scenario: 정책이 기한 없음을 허락한다

- **GIVEN** 기한 없는 토큰은 없고 `api_tokens.allow_no_expiry`가 참이다
- **WHEN** 점검한다
- **THEN** `api-token-expiry`는 `warn`이다
- **AND** 토큰이 남아 있기도 하면 `detail`에 두 까닭이 `; `로 이어진다

#### Scenario: 토큰 정책을 모르는 노드가 있다

- **GIVEN** 기능 `api-token-policy`를 알리지 않은 노드가 하나 있다
- **WHEN** 점검한다
- **THEN** `api-token-expiry`는 `unknown`이다

#### Scenario: 약한 프로토콜의 PDU

- **GIVEN** SHA-1 인증을 쓰는 PDU `b`와 SNMP v2c를 쓰는 PDU `a`가 있다
- **WHEN** 점검한다
- **THEN** `pdu-legacy`는 `warn`이고 `detail`은 `PDUs use SNMP v2c or SHA-1: a, b`다
- **AND** 그런 PDU가 없으면 `pass`다

### Requirement: 잠금과 SSH 항목은 잠금 결과를 sshd 설정보다 먼저 본다

API는 노드가 알린 잠금 결과로 `node-lockdown`을 판단하고, 잠금이 SSH를 껐으면 `ssh-root-login`과 `ssh-password-auth`를, 예외 사용자만 받게 했으면
`ssh-root-login`을 `pass`로 하며, 그 밖에는 두 항목을 노드가 읽은 sshd 설정으로 판단해야 한다(SHALL).

#### Scenario: 비상 해제한 노드

- **GIVEN** 노드의 `status.lockdown.overridden`이 참이다
- **WHEN** 점검한다
- **THEN** 잠금 모드 설정이 `off`가 아니면 `node-lockdown`은 `fail`이고, `off`면 `pass`다

#### Scenario: 맞추지 못한 노드

- **GIVEN** 노드의 `status.lockdown.error`에 까닭이 있다
- **WHEN** 점검한다
- **THEN** 잠금 모드 설정이 `off`여도 `node-lockdown`은 `fail`이고 `detail`은 `lockdown failed: <까닭>`이다

#### Scenario: 잠금 결과가 없는 노드

- **WHEN** 노드 상태에 `lockdown`이 없다
- **THEN** 잠금 모드 설정이 `off`면 `node-lockdown`은 `pass`이고, 아니면 `unknown`이다

#### Scenario: 잠금이 SSH를 껐다

- **GIVEN** 노드의 `status.lockdown.ssh`가 `off`이고 sshd 설정은 root와 비밀번호 로그인을 모두 받는다
- **WHEN** 점검한다
- **THEN** `ssh-root-login`과 `ssh-password-auth`는 모두 `pass`다

#### Scenario: 예외 사용자만 남겼다

- **GIVEN** 노드의 `status.lockdown.ssh`가 `restricted`이고 sshd 설정은 비밀번호 로그인을 받는다
- **WHEN** 점검한다
- **THEN** `ssh-root-login`은 `pass`이고 `ssh-password-auth`는 `warn`이다

### Requirement: QEMU 격리 항목은 노드가 알린 격리 상태로 판단한다

API는 `status.qemu_isolation`으로 `qemu-seccomp`, `qemu-user`, `qemu-mcs`, `core-scheduling`, `ksm-shared`를 판단하되, SELinux가 `permissive`나 `disabled`인
노드의 `qemu-mcs`는 격리 상태와 상관없이 `pass`로 해야 한다(SHALL).

#### Scenario: 격리가 빠진 노드

- **WHEN** `seccomp`가 거짓이거나, `error`에 까닭이 있거나, SELinux가 `enforcing`인데 `mcs`가 거짓이거나, `core_scheduling`이 `unsupported`다
- **THEN** 차례로 `qemu-seccomp`, `qemu-user`, `qemu-mcs`, `core-scheduling`이 `fail`이다
- **AND** `qemu-user`의 `detail`은 노드가 알린 까닭 그대로다

#### Scenario: root로 도는 QEMU

- **WHEN** `user`가 없고 `error`도 없다
- **THEN** `qemu-user`는 `fail`이고 `detail`은 `QEMU runs as root`다

#### Scenario: 코어 스케줄링

- **WHEN** `core_scheduling`이 `on`이거나 `no_smt`다
- **THEN** `core-scheduling`은 `pass`이고, `off`면 `fail`이다

#### Scenario: 메모리 합치기를 켠 노드

- **WHEN** `ksm`이 참이다(노드 설정 `[hypervisor] ksm`)
- **THEN** `ksm-shared`는 `warn`이다

#### Scenario: SELinux가 꺼진 노드

- **GIVEN** SELinux가 `disabled`이고 `mcs`가 거짓이다
- **WHEN** 점검한다
- **THEN** `qemu-mcs`는 `pass`다

#### Scenario: VM을 SELinux로 가르지 못하는 노드

- **GIVEN** SELinux가 `enforcing`이고 `mcs`가 거짓이다
- **WHEN** 점검한다
- **THEN** 실패한 `qemu-mcs`의 `detail`은 노드가 알린 `mcs_error`이고, 그것이 없으면 `QEMU is not confined with SELinux MCS`다
- **AND** 노드가 SELinux 상태를 알리지 않았으면 `mcs`가 거짓이어도 `unknown`이다

### Requirement: 호스트 항목은 노드 OS의 보안 설정과 밀린 업데이트를 본다

API는 노드의 보안 사실과 업데이트 확인 결과로 `selinux`, `cpu-vulnerabilities`, `host-secure-boot`, `time-sync`, `host-firewall`, `updates`를 판단해야
한다(SHALL).

#### Scenario: 강제 접근 제어

- **WHEN** SELinux가 `enforcing`이거나 AppArmor가 켜져 있다
- **THEN** `selinux`는 `pass`다
- **AND** SELinux가 `permissive`이고 AppArmor가 꺼져 있으면 `fail`이고 `detail`은 `SELinux is permissive and AppArmor is off`다

#### Scenario: 막지 못한 CPU 취약점

- **WHEN** `cpu_vulnerable`에 `mds`가 있다
- **THEN** `cpu-vulnerabilities`는 `fail`이고 `detail`에 그 이름이 있다
- **AND** 목록이 비어 있으면 `pass`다

#### Scenario: 참거짓 사실

- **WHEN** `secure_boot`, `time_synced`, `host_firewall`이 거짓이다
- **THEN** `host-secure-boot`는 `warn`, `time-sync`는 `fail`, `host-firewall`은 `warn`이다

#### Scenario: 밀린 패키지

- **WHEN** 업데이트 확인이 끝났고 올릴 패키지가 있다
- **THEN** `updates`는 `warn`이고 `detail`은 `<수> packages can be upgraded`다(목록이 잘렸으면 수 뒤에 `+`)
- **AND** 아직 확인하지 않았거나 확인이 오류로 끝났으면 `unknown`이다

#### Scenario: 업데이트를 확인하지 않는 노드

- **GIVEN** 노드 설정 `[updates] enabled`가 `false`이거나, 그 값이 없고 `[updates] apt_get`(기본 `/usr/bin/apt-get`)의 파일도 없다
- **WHEN** 점검한다
- **THEN** 노드 상태에 `updates`가 없어 항목 `updates`는 늘 `unknown`이고 `detail`은 `updates are not checked on this node`다

### Requirement: 부팅 무결성 항목은 커널 사실과 신뢰 판정을 본다

API는 노드의 TPM, 측정 부팅, IMA, 커널 lockdown, 모듈 서명 사실로 `host-tpm`, `measured-boot`, `ima`, `kernel-lockdown`, `module-sig`를, 리더가 적은 호스트 신뢰
판정으로 `node-trust`를 판단해야 한다(SHALL).

#### Scenario: TPM

- **WHEN** TPM이 없거나 판이 `1.2`다
- **THEN** `host-tpm`은 `warn`이다
- **AND** 판이 `2.0`이면 `pass`, TPM은 있는데 판을 모르면 `unknown`이다

#### Scenario: IMA

- **WHEN** `ima`가 `appraise_enforce`, `appraise_log`, `measure`, `off`다
- **THEN** 항목 `ima`는 차례로 `pass`, `warn`, `warn`, `fail`이다

#### Scenario: 커널 잠금과 모듈 서명

- **WHEN** `kernel_lockdown`이 `integrity`나 `confidentiality`다
- **THEN** `kernel-lockdown`은 `pass`이고, `none`이면 `fail`이다
- **AND** `module_sig_enforce`가 거짓이면 `module-sig`는 `fail`이고, `measured_boot`가 거짓이면 `measured-boot`는 `warn`이다

#### Scenario: 신뢰 판정

- **GIVEN** 호스트 신뢰 모드가 `audit`다
- **WHEN** 노드의 판정이 `trusted`다
- **THEN** `node-trust`는 `pass`다
- **AND** `untrusted`, `unapproved`, `unavailable`이면 `fail`이고, 판정이 `unknown`이거나 아직 없으면 `unknown`이다

#### Scenario: 호스트 신뢰가 꺼져 있다

- **GIVEN** 노드의 마지막 판정이 `untrusted`다
- **WHEN** 호스트 신뢰 모드를 `off`로 바꾸고 점검한다
- **THEN** `node-trust`는 `unknown`이다

### Requirement: VM 항목은 VM 스펙의 보안 칸을 본다

API는 VM 스펙으로 `vm-secure-boot`, `vm-tpm`, `vm-encryption`, `vm-hardened`를 판단하되, Secure Boot를 켜지 않은 VM이 놓인 노드(놓이지 않았으면 스펙 `node`에 정한
노드, 그것도 없으면 모든 노드)에 Secure Boot 펌웨어가 없으면 `vm-secure-boot`를 `unknown`으로 해야 한다(SHALL).

#### Scenario: 아무것도 켜지 않은 VM

- **GIVEN** 노드에 Secure Boot 펌웨어가 있다
- **WHEN** BIOS로 부팅하고 vTPM·암호화·강화를 쓰지 않는 VM을 점검한다
- **THEN** `vm-secure-boot`와 `vm-encryption`은 `fail`, `vm-tpm`과 `vm-hardened`는 `warn`이다

#### Scenario: 모두 켠 VM

- **WHEN** VM이 UEFI와 Secure Boot, vTPM, 암호화, `hardened`를 모두 쓴다
- **THEN** 네 항목은 모두 `pass`다

#### Scenario: Secure Boot를 켤 수 없는 노드

- **GIVEN** 노드 `n1`에는 Secure Boot 펌웨어가 있고 `n2`에는 없다
- **WHEN** Secure Boot를 켜지 않은 VM이 `n2`에 놓여 있다
- **THEN** `vm-secure-boot`는 `unknown`이다
- **AND** 그 VM이 `n1`에 놓였거나, 놓이지도 노드를 정하지도 않았으면 `fail`이다

#### Scenario: 노드를 정해 두고 아직 놓이지 않은 VM

- **GIVEN** 노드 `n1`에는 Secure Boot 펌웨어가 있고 `n2`에는 없다
- **WHEN** Secure Boot를 켜지 않은 VM이 아직 놓이지 않았고 스펙 `node`가 `n2`다
- **THEN** `vm-secure-boot`는 `n2`만 보고 `unknown`이다

### Requirement: 기밀 컴퓨팅 항목은 기밀 VM을 켤 준비가 된 노드를 본다

API는 노드가 알린 SEV-SNP·TDX 상태로 `cvm-support`, `cvm-firmware-same`, `vm-confidential`을 판단하고, 기밀 VM의 `vm-secure-boot`와 `vm-tpm`은 `pass`로 해야
한다(SHALL).

#### Scenario: 노드의 지원

- **WHEN** 노드의 SEV-SNP가 `disabled`(까닭 `no firmware`)이고 TDX가 `unsupported`다
- **THEN** `cvm-support`는 `warn`이고 `detail`은 `SEV-SNP: no firmware`다
- **AND** 둘 가운데 하나라도 `ready`면 `pass`, 둘 다 `unsupported`면 `unknown`이다

#### Scenario: 노드마다 다른 펌웨어

- **GIVEN** SEV-SNP가 `ready`인 노드 `a`, `b`, `c` 가운데 `c`의 펌웨어 해시만 다르다
- **WHEN** 점검한다
- **THEN** `cvm-firmware-same`은 `warn`이고 `detail`은 `SEV-SNP firmware differs: a, b, c`다
- **AND** SEV-SNP 노드와 TDX 노드의 해시가 서로 다른 것과 `ready`가 아닌 노드의 해시는 세지 않는다

#### Scenario: 준비된 노드가 없는 클러스터

- **WHEN** `ready`인 노드가 하나도 없다
- **THEN** `cvm-firmware-same`과 보통 VM의 `vm-confidential`은 `unknown`이다

#### Scenario: 보통 VM

- **WHEN** 기밀 VM이 아닌 VM이 `ready`인 노드에 놓여 있다(놓이지 않았으면 스펙 `node`에 정한 노드가 `ready`이고, 정한 노드도 없으면 `ready`인 노드가 하나라도 있다)
- **THEN** `vm-confidential`은 `warn`이고 `detail`은 `could run as a confidential VM`이다
- **AND** 놓이거나 정한 노드가 `ready`가 아니면 다른 노드가 `ready`여도 `unknown`이다

#### Scenario: 기밀 VM

- **WHEN** 기밀 VM을 점검한다
- **THEN** `vm-confidential`은 `pass`다
- **AND** `vm-secure-boot`와 `vm-tpm`은 `pass`이고 `detail`은 `confidential VM: the launch measurement covers firmware`다

### Requirement: Linux 노드는 보안 사실을 5분마다 읽어 바뀔 때만 적는다

위트니스가 아닌 Linux 노드는 시작한 뒤와 그 뒤 5분마다 보안 사실을 읽어, 노드 상태의 `status.security`와 다를 때만 그 칸에 써야 한다(SHALL).

#### Scenario: 처음 읽은 뒤

- **WHEN** 노드가 시작해 첫 읽기가 끝난다
- **THEN** 다음 점검 회차(5초마다)에 `status.security`가 적힌다

#### Scenario: 달라진 것이 없다

- **WHEN** 읽은 값이 이미 적힌 값과 같다
- **THEN** 노드 상태를 쓰지 않아 노드의 `revision`이 그대로다

#### Scenario: 설정을 고친 직후

- **WHEN** 관리자가 노드의 방화벽을 켜고 곧바로 점검한다
- **THEN** 노드가 다시 읽기 전까지(최대 5분 남짓) `host-firewall`은 앞 결과 그대로다

#### Scenario: 위트니스와 Linux가 아닌 노드

- **WHEN** 위트니스나 macOS 노드의 상태를 본다
- **THEN** `status.security`가 없다

#### Scenario: 노드를 다시 시작한다

- **WHEN** 보안 사실을 적은 노드의 orbivisord가 다시 시작해 노드를 다시 등록한다
- **THEN** 적힌 `status.security`는 지워지지 않고 남는다

### Requirement: 읽지 못한 보안 사실은 비워 둔다

노드는 보안 사실을 커널이 내는 파일과 시스템 명령에서 읽고, 칸의 바탕이 되는 파일, 디렉터리, 명령을 읽지 못했거나 그 값의 뜻을 모르면 거짓으로 적지 않고 그 칸을
비워야 한다(SHALL).

#### Scenario: Rocky 노드

- **GIVEN** SELinux가 강제 모드이고, UEFI Secure Boot로 부팅했고, 커널이 `l1tf`와 `mds`를 `Vulnerable`로 시작하는 글로 알리고 `spectre_v2`는
  `Mitigation:`으로 알리며, NTP가 맞고 firewalld가 돈다
- **WHEN** 노드가 보안 사실을 읽는다
- **THEN** `selinux`는 `enforcing`, `apparmor`는 `false`, `secure_boot`·`time_synced`·`host_firewall`은 `true`다
- **AND** `cpu_vulnerable`은 `["l1tf", "mds"]`다

#### Scenario: 없는 것이 확실한 값

- **GIVEN** SELinux가 없는 커널이고, EFI로 부팅하지 않았고, TPM이 없으며, firewalld와 nftables가 모두 꺼져 있다
- **WHEN** 읽는다
- **THEN** `selinux`는 `disabled`, `secure_boot`와 `host_firewall`은 `false`, `tpm`은 `{"present": false}`다

#### Scenario: 읽지 못한 값

- **GIVEN** SELinux 상태 파일에 `0`도 `1`도 아닌 글이 있고, `timedatectl`과 `systemctl`이 없으며, CPU 취약점 디렉터리가 없다
- **WHEN** 읽는다
- **THEN** `selinux`, `time_synced`, `host_firewall`, `cpu_vulnerable` 칸이 비어 있다

#### Scenario: 끝나지 않는 명령

- **WHEN** 부른 명령이 10초 안에 끝나지 않는다
- **THEN** 그 명령으로 읽는 칸이 비어 있다

#### Scenario: 커널 무결성 사실의 없음과 모름

- **GIVEN** securityfs가 붙어 있고 커널 lockdown 파일, 측정 부팅 로그, 모듈 서명 강제(`sig_enforce`) 파일이 없다
- **WHEN** 읽는다
- **THEN** `kernel_lockdown`은 `none`, `measured_boot`와 `module_sig_enforce`는 `false`다
- **AND** securityfs가 붙어 있지 않으면 `kernel_lockdown`과 `measured_boot`는 비어 있고 `module_sig_enforce`만 `false`다
- **AND** TPM 장치의 판이 `2`면 `tpm.version`은 `2.0`, `1`이면 `1.2`이고, 그 밖이거나 읽지 못하면 `present`만 참이고 `version`이 없다

### Requirement: SSH 사실은 sshd가 설정 파일을 풀어 낸 값에서 읽는다

노드는 sshd가 설치돼 있으면 `sshd -T`를 새로 불러 나온 설정으로 root 로그인과 비밀번호 로그인을 받는지 적고, 설치되지 않았으면 부르지 않고 둘 다
`false`로 적어야 한다(SHALL).

#### Scenario: 키로만 받는 root 로그인

- **GIVEN** `sshd -T`의 결과가 `permitrootlogin prohibit-password`, `passwordauthentication no`다
- **WHEN** 노드가 읽는다
- **THEN** `ssh_root_login`은 `true`이고(`no`가 아니면 모두 받는 것이다) `ssh_password_auth`는 `false`다

#### Scenario: sshd가 없는 노드

- **WHEN** sshd가 설치되지 않은 노드에서 읽는다
- **THEN** `sshd -T`를 부르지 않고 두 칸은 `false`이며, 점검의 `ssh-root-login`과 `ssh-password-auth`는 `pass`다

#### Scenario: 설정을 내지 못한다

- **WHEN** `sshd -T`가 아무것도 내지 않고 실패한다
- **THEN** 두 칸이 비어 있다

### Requirement: IMA 모드는 커널 인자를 정책보다 먼저 본다

노드는 커널에 IMA가 있으면 커널 인자 `ima_appraise`의 값으로, 그 인자가 없으면 평가 정책이 있는지로 IMA의 평가 모드를 정하고, 평가하지 않으면 측정 목록이 있는지로
`measure`와 `off`를 가려야 한다(SHALL).

#### Scenario: 커널 인자가 있다

- **WHEN** 커널 인자가 `ima_appraise=enforce`다
- **THEN** `ima`는 `appraise_enforce`다
- **AND** `log`와 `fix`는 평가 정책이 있어도 `appraise_log`다

#### Scenario: 정책만 있다

- **GIVEN** `ima_appraise` 인자가 없다
- **WHEN** `ima_policy`에 `appraise_tcb`가 있거나 읽은 정책에 `appraise`로 시작하는 줄이 있다
- **THEN** `ima`는 `appraise_enforce`다

#### Scenario: 평가하지 않는다

- **WHEN** 평가 인자도 평가 정책도 없거나, `ima_appraise`의 값이 `enforce`, `log`, `fix`가 아니다(예: `off` — 평가 정책이 있어도 같다)
- **THEN** 측정 목록이 있으면 `measure`, 없으면 `off`다
- **AND** 정책 파일을 읽지 못하면 그 파일에는 평가 정책이 없는 것으로 본다
- **AND** securityfs는 있는데 IMA 디렉터리가 없으면 커널 인자를 보지 않고 `off`다

#### Scenario: 알 수 없다

- **WHEN** securityfs가 붙어 있지 않거나, IMA 디렉터리는 있는데 커널 인자를 읽지 못한다
- **THEN** `ima` 칸이 비어 있다

### Requirement: CLI는 점수 한 줄과 항목 표를 찍는다

CLI의 `security` 묶음은 `security baseline`으로 점수 줄과 대상·항목·결과·무게·설명의 표를 찍고, `--failed`를 주면 `fail`과 `warn`인 항목만 남겨야
한다(SHALL).

#### Scenario: 표

- **GIVEN** 점수가 62이고 클러스터 `lockdown`이 `fail`, 노드 `svc01`의 `time-sync`가 `pass`, VM `web`의 `vm-tpm`이 `warn`이다
- **WHEN** `orbivisorctl security baseline`을 부른다
- **THEN** 첫 줄은 `score: 62 (fail 1, warn 1, unknown 0, pass 1)`이다
- **AND** 표의 열은 TARGET, CHECK, RESULT, WEIGHT, DETAIL이고 대상은 `cluster`, `node/svc01`, `vm/web`으로 나온다

#### Scenario: 고칠 것만

- **WHEN** `--failed`를 준다
- **THEN** 표에는 `lockdown`과 `vm-tpm`만 있고, 점수는 거르기 전과 같은 62다

#### Scenario: JSON

- **WHEN** `-o json`을 준다
- **THEN** API의 답을 JSON으로 찍는다(`--failed`를 함께 주면 `items`가 걸러져 있다)

#### Scenario: 실패한 항목이 있다

- **WHEN** 답에 `fail`이나 `warn`인 항목이 있다(`--failed`를 주어도 같다)
- **THEN** 명령은 그것을 오류로 치지 않고 끝 코드 0으로 끝난다

### Requirement: 웹 화면은 점수와 결과 수, 대상마다의 항목을 보인다

웹은 루트 `cluster.admin`이 있는 사용자에게만 설정의 보안 점검 화면 `/security`를 열어 점수 고리와 결과마다의 수를 보이고, 노드·VM·클러스터 탭마다 대상 한 줄에 그 대상의 항목을 칩으로 늘어놓아야 한다(SHALL).

#### Scenario: VM 한 대만 볼 수 있는 사용자

- **WHEN** 루트 `cluster.admin` 없이 특정 VM의 조회 권한만 받은 사용자가 `/security`를 직접 연다
- **THEN** 접근할 수 없다는 안내가 나오고 점수와 VM 항목을 표시하지 않는다. API가 돌려주는 결과의 범위는 별개다

#### Scenario: 요약

- **GIVEN** 점수가 40이고 `fail`이 3개, `warn`이 1개다
- **WHEN** 화면을 연다
- **THEN** 점수 40과 "실패 3", "경고 1"이 보인다

#### Scenario: 점수의 색

- **WHEN** 점수가 90 이상, 70 이상 90 미만, 70 미만이다
- **THEN** 점수 고리는 차례로 통과 색, 경고 색, 위험 색이다

#### Scenario: 탭의 괄호

- **GIVEN** 노드 `node-a`에는 실패한 항목이 있고 `node-b`에는 없다
- **WHEN** 화면을 연다
- **THEN** 노드 탭의 이름은 "노드(1)"이다(괄호는 `fail`이나 `warn`이 있는 대상의 수)

#### Scenario: 처음 열리는 탭

- **WHEN** 답에 VM 항목만 있다
- **THEN** VM 탭이 먼저 열린다(노드, VM, 클러스터 차례로 항목이 있는 첫 탭)

#### Scenario: 새 결과

- **WHEN** 화면을 열어 둔다
- **THEN** 1분마다 점검을 다시 부른다

#### Scenario: 웹이 모르는 항목

- **WHEN** 답에 웹의 문구에 없는 `check` id가 있다
- **THEN** 칩의 이름은 그 id 그대로다

#### Scenario: 대상의 이름

- **WHEN** 탭의 줄을 본다
- **THEN** 노드와 VM의 이름은 `/nodes/<이름>`과 `/vms/<이름>`으로 가는 링크이고, 클러스터 줄의 "클러스터 설정"은 링크가 아니다

#### Scenario: 아직 받지 못한 점검

- **WHEN** 화면을 열고 첫 답을 아직 받지 못했다
- **THEN** 점수와 탭 대신 읽는 중이라는 글만 보이고, 요청이 실패했으면 오류 글만 보인다

### Requirement: 실패와 경고 칩은 고치는 법과 갈 곳을 연다

웹은 결과가 `fail`이나 `warn`인 칩만 누를 수 있게 하고, 누르면 서버가 찾은 것과 고치는 법, 그 항목을 고치는 화면으로 가는 단추를 보여야 한다(SHALL).

#### Scenario: 노드의 SSH root 로그인

- **GIVEN** `ssh-root-login`이 `detail` `sshd permits root login`으로 실패했다
- **WHEN** 그 칩을 누른다
- **THEN** 찾은 것 `sshd permits root login`과 잠금 모드를 켜라는 글이 보인다
- **AND** 단추는 잠금 모드 설정(`/settings#card-lockdown`)으로 간다

#### Scenario: 항목마다 갈 곳

- **WHEN** 실패하거나 경고인 다른 칩을 누른다
- **THEN** `host-trust`는 호스트 신뢰 설정으로, `two-factor`는 `/settings/security`로, `api-token-expiry`는 `/settings/tokens`로,
  `default-key-provider`는 `/settings/key-providers`로 간다
- **AND** `vm-secure-boot`, `vm-tpm`, `vm-hardened`, `vm-confidential`은 그 VM의 `/vms/<이름>/edit?section=security`로, 그 밖의 노드 항목은 그 노드의 화면으로 간다
- **AND** `pdu-legacy`와 `cvm-firmware-same`에는 고치는 법만 있고 단추가 없다

#### Scenario: VM 암호화

- **WHEN** VM `web`의 `vm-encryption` 칩에서 "VM 암호화…"를 누른다
- **THEN** 화면을 옮기지 않고 `web`의 암호화 대화상자가 열린다
- **AND** 대화상자를 닫으면 점검을 다시 부른다

#### Scenario: 통과와 모름

- **WHEN** 결과가 `pass`나 `unknown`이다
- **THEN** 칩은 단추가 아니다

#### Scenario: 모름의 까닭

- **WHEN** 결과가 `unknown`이고 `detail`이 있는 칩을 본다
- **THEN** 까닭은 칩의 풍선 글(`title`)로만 나오고 고치는 법과 갈 곳은 없다

### Requirement: 문제만 보기는 실패와 경고만 남긴다

웹은 "문제만" 스위치를 켜면 모든 탭에서 `fail`과 `warn`인 항목과 그런 항목이 있는 대상만 남기고, 남은 줄이 없으면 그 까닭을 알려야 한다(SHALL).

#### Scenario: 통과한 항목을 숨긴다

- **GIVEN** 클러스터의 `lockdown`은 실패, `two-factor`는 통과다
- **WHEN** 클러스터 탭에서 "문제만"을 켠다
- **THEN** `two-factor` 칩이 사라지고 `lockdown` 칩은 남는다
- **AND** VM 탭으로 옮겨도 통과한 항목은 보이지 않는다

#### Scenario: 고칠 것이 없는 탭

- **GIVEN** 노드 항목이 모두 `pass`나 `unknown`이다
- **WHEN** "문제만"을 켠다
- **THEN** 노드 탭에는 "고칠 것이 없습니다."만 있다

#### Scenario: 점검할 대상이 없는 탭

- **GIVEN** 답에 노드 항목이 없다
- **WHEN** 노드 탭을 연다
- **THEN** "점검할 노드가 없습니다."가 보인다

### Requirement: 비밀 잠금은 실제 평문과 현재 키를 함께 확인한다

API는 `ca_key_pem`이 비었고 `secrets.current`가 있으며 평문으로 남은 비밀 기록이 없을 때만 `stored-secrets`를 통과시켜야 한다(SHALL).

#### Scenario: 잠그기 완료

- **WHEN** 현재 키를 정하고 모든 비밀을 잠근 뒤 평문 CA 개인 키도 없는 클러스터를 점검한다
- **THEN** `stored-secrets`는 `weight=2`, `result=pass`다

#### Scenario: 기존 값이 한 건 남음

- **WHEN** 현재 키는 있지만 평문인 기록이 1건 남아 있다
- **THEN** `result=fail`이다

### Requirement: 커널을 공유하는 컨테이너를 노드별로 센다

API는 조회자에게 보이는 템플릿과 관리 어플라이언스를 제외한 VM 중 노드 커널을 공유하는 컨테이너가 해당 노드에 배정돼 있으면 `container-node`로 경고해야 한다(SHALL).

#### Scenario: 한 노드에 두 개가 배정됨

- **WHEN** `n1`에 공유 컨테이너 두 개가 있고 `n2`에는 없다
- **THEN** `n1`의 `container-node`는 `warn`이고 `detail`에 2개가 나오며 `n2`는 `pass`다

### Requirement: 강한 격리를 에뮬레이션하면 경고한다

API는 노드의 `containers.isolation.emulated`가 참이면 `container-isolation-emulated`를 `warn`으로 표시해야 한다(SHALL).

#### Scenario: 하드웨어 가상화 없이 강한 격리 사용

- **WHEN** `emulated=true`인 노드와 격리 정보가 없는 노드를 점검한다
- **THEN** 앞은 `warn`, 뒤는 `pass`다

### Requirement: 컨테이너에는 중첩 허용 여부만 묻는다

API는 컨테이너 대상에 일반 VM 점검 다섯 항목을 생략하고 `container-nesting` 한 항목만 표시해야 한다(SHALL).

#### Scenario: 컨테이너 두 개와 일반 VM 한 개

- **WHEN** 컨테이너 `a`는 `nesting=false`, `b`는 `nesting=true`다
- **THEN** `a`는 `pass`, `b`는 `warn`이고 일반 VM에는 `container-nesting`이 없다

### Requirement: 노드 스왑의 암호화 점검

노드가 보고한 `swap_plaintext`로 무게 1의 경고형 `swap-encryption`을 판정해야 한다(SHALL).

#### Scenario: 보호하지 않는 스왑이 있다

- **WHEN** 한 곳이라도 보호되지 않은 스왑이 확인된다
- **THEN** `warn`이다. 값이 거짓이면 `pass`이고 보고가 없으면 `unknown`이다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 점검은 부를 때마다 지금 상태로 셈해 정해진 차례로 답한다 | `crates/orbivisor-api/src/security_baseline.rs::get_security_baseline` `crates/orbivisor-types/src/baseline.rs::evaluate` `crates/orbivisor-types/src/baseline.rs::BaselineItem` | `crates/orbivisor-api/tests/security_baseline.rs::the_baseline_shows_only_what_the_caller_can_see` `crates/orbivisor-types/src/baseline.rs::vm_checks_and_templates` `crates/orbivisor-types/src/baseline.rs::an_item_serializes_with_snake_case_names` | 시험 |
| 부른 주체가 볼 수 있는 대상만 담는다 | `crates/orbivisor-api/src/security_baseline.rs::get_security_baseline` `crates/orbivisor-api/src/resources.rs::visible` `crates/orbivisor-api/src/authz/mod.rs::allows` `crates/orbivisor-api/src/authz_routes.rs::ROUTES` | `crates/orbivisor-api/tests/security_baseline.rs::the_baseline_shows_only_what_the_caller_can_see` | 시험 |
| 점수는 모름을 뺀 무게 가운데 통과한 무게의 비율이다 | `crates/orbivisor-types/src/baseline.rs::score` | `crates/orbivisor-types/src/baseline.rs::the_score_rounds_and_skips_unknown_items` | 시험 |
| 항목마다 무게가 정해져 있고 가벼운 항목의 실패는 경고다 | `crates/orbivisor-types/src/baseline.rs::CHECKS` `crates/orbivisor-types/src/baseline.rs::evaluate` | `crates/orbivisor-types/src/baseline.rs::the_table_has_unique_ids_and_the_designed_weights` `crates/orbivisor-types/src/baseline.rs::each_node_check_fails_or_warns` | 시험 |
| 노드가 알리지 않은 값은 실패가 아니라 모름이다 | `crates/orbivisor-types/src/baseline.rs::node_check` `crates/orbivisor-types/src/baseline.rs::fact` `crates/orbivisor-types/src/baseline.rs::NOT_REPORTED` `crates/orbivisor-types/src/baseline.rs::evaluate` `crates/orbivisord/src/lockdown.rs::witness_pass` | `crates/orbivisor-types/src/baseline.rs::a_node_without_facts_is_unknown` | 시험 |
| 클러스터 설정 항목은 보호 장치가 켜져 있는지 본다 | `crates/orbivisor-types/src/baseline.rs::cluster_check` `crates/orbivisor-types/src/baseline.rs::lockdown_mode` | `crates/orbivisor-types/src/baseline.rs::cluster_checks` | 시험 |
| 오래 살거나 약한 자격이 남아 있으면 경고한다 | `crates/orbivisor-types/src/baseline.rs::api_token_expiry` `crates/orbivisor-types/src/baseline.rs::cluster_check` `crates/orbivisor-api/src/security_baseline.rs::get_security_baseline` `crates/orbivisor-types/src/pdu.rs::legacy` | `crates/orbivisor-types/src/baseline.rs::cluster_checks` `crates/orbivisor-types/src/baseline.rs::legacy_pdus_warn` `crates/orbivisor-api/tests/pdu.rs::the_registry_hides_secrets_and_is_admin_only` | 시험 |
| 잠금과 SSH 항목은 잠금 결과를 sshd 설정보다 먼저 본다 | `crates/orbivisor-types/src/baseline.rs::node_check` | `crates/orbivisor-types/src/baseline.rs::linked_rules` `crates/orbivisor-types/src/baseline.rs::each_node_check_fails_or_warns` | 시험 |
| QEMU 격리 항목은 노드가 알린 격리 상태로 판단한다 | `crates/orbivisor-types/src/baseline.rs::node_check` | `crates/orbivisor-types/src/baseline.rs::each_node_check_fails_or_warns` `crates/orbivisor-types/src/baseline.rs::linked_rules` | 시험 |
| 호스트 항목은 노드 OS의 보안 설정과 밀린 업데이트를 본다 | `crates/orbivisor-types/src/baseline.rs::node_check` `crates/orbivisord/src/config.rs::UpdatesSection` `crates/orbivisord/src/bootstrap.rs::record_node` | `crates/orbivisor-types/src/baseline.rs::each_node_check_fails_or_warns` `crates/orbivisor-types/src/baseline.rs::linked_rules` | 시험 |
| 부팅 무결성 항목은 커널 사실과 신뢰 판정을 본다 | `crates/orbivisor-types/src/baseline.rs::node_check` `crates/orbivisor-api/src/host_trust.rs::verdicts` | `crates/orbivisor-types/src/baseline.rs::host_trust_items` `crates/orbivisor-types/src/baseline.rs::each_node_check_fails_or_warns` `crates/orbivisor-api/tests/host_trust.rs::the_baseline_shows_the_trust_verdict` | 시험 |
| VM 항목은 VM 스펙의 보안 칸을 본다 | `crates/orbivisor-types/src/baseline.rs::vm_check` | `crates/orbivisor-types/src/baseline.rs::vm_checks_and_templates` | 시험 |
| 기밀 컴퓨팅 항목은 기밀 VM을 켤 준비가 된 노드를 본다 | `crates/orbivisor-types/src/baseline.rs::cvm_firmware_same` `crates/orbivisor-types/src/baseline.rs::node_check` `crates/orbivisor-types/src/baseline.rs::vm_check` | `crates/orbivisor-types/src/baseline.rs::cvm_support_item` `crates/orbivisor-types/src/baseline.rs::cvm_firmware_same_item` `crates/orbivisor-types/src/baseline.rs::confidential_vm_items` | 시험 (실기 미확인) |
| Linux 노드는 보안 사실을 5분마다 읽어 바뀔 때만 적는다 | `crates/orbivisord/src/checks.rs::SecurityWatch` `crates/orbivisord/src/checks.rs::SECURITY_EVERY` `crates/orbivisord/src/checks.rs::CHECK_INTERVAL` `crates/orbivisord/src/bootstrap.rs::register_witness` | `crates/orbivisord/src/checks.rs::security_facts_are_read_every_five_minutes_and_written_on_change` | 시험 |
| 읽지 못한 보안 사실은 비워 둔다 | `crates/orbivisord/src/security.rs::collect` `crates/orbivisord/src/security.rs::output` `crates/orbivisord/src/security.rs::COMMAND_TIMEOUT` `crates/orbivisord/src/security.rs::kernel_lockdown` `crates/orbivisord/src/security.rs::measured_boot` `crates/orbivisord/src/security.rs::module_sig_enforce` `crates/orbivisord/src/security.rs::tpm` | `crates/orbivisord/src/security.rs::a_rocky_node_reports_every_fact` `crates/orbivisord/src/security.rs::a_node_without_sshd_does_not_run_it` `crates/orbivisord/src/security.rs::unreadable_facts_are_unknown` `crates/orbivisord/src/security.rs::tpm_and_boot_facts` | 시험 |
| SSH 사실은 sshd가 설정 파일을 풀어 낸 값에서 읽는다 | `crates/orbivisord/src/security.rs::sshd_facts` `crates/orbivisord/src/security.rs::installed` | `crates/orbivisord/src/security.rs::a_rocky_node_reports_every_fact` `crates/orbivisord/src/security.rs::a_node_without_sshd_does_not_run_it` `crates/orbivisord/src/security.rs::unreadable_facts_are_unknown` | 시험 |
| IMA 모드는 커널 인자를 정책보다 먼저 본다 | `crates/orbivisord/src/security.rs::ima` | `crates/orbivisord/src/security.rs::ima_modes` | 시험 (실기 미확인) |
| CLI는 점수 한 줄과 항목 표를 찍는다 | `crates/orbivisorctl/src/security.rs::security` `crates/orbivisorctl/src/security.rs::write_baseline` `crates/orbivisorctl/src/security.rs::failed` `crates/orbivisorctl/src/main.rs::run` | `crates/orbivisorctl/src/security.rs::baseline_table_shows_score_and_items` `crates/orbivisorctl/src/cli.rs::lockdown_and_hardened_commands_parse` | 시험 |
| 웹 화면은 점수와 결과 수, 대상마다의 항목을 보인다 | `web/src/security/SecurityPage.tsx::SecurityPage` `web/src/security/SecurityPage.tsx::ScoreRing` `web/src/security/SecurityPage.tsx::byTarget` `web/src/security/SecurityPage.tsx::countResults` `web/src/security/SecurityPage.tsx::TargetName` `web/src/components/ListPending.tsx::ListPending` `web/src/layout/nav.ts::GROUPS` `web/src/layout/nav.ts::pageVisible` `web/src/layout/AppLayout.tsx::AppLayout` | `web/src/security/SecurityPage.test.tsx` `web/src/layout/nav.test.ts` | 시험 |
| 실패와 경고 칩은 고치는 법과 갈 곳을 연다 | `web/src/security/SecurityPage.tsx::CheckChip` `web/src/security/SecurityPage.tsx::FixAction` | `web/src/security/SecurityPage.test.tsx` | 시험 |
| 문제만 보기는 실패와 경고만 남긴다 | `web/src/security/SecurityPage.tsx::SecurityPage` | `web/src/security/SecurityPage.test.tsx` | 시험 |
| 비밀 잠금은 실제 평문과 현재 키를 함께 확인한다 | `crates/orbivisor-api/src/security_baseline.rs::get_security_baseline` `crates/orbivisor-types/src/baseline.rs::cluster_check` | `crates/orbivisor-api/tests/stored_secrets.rs::sealing_waits_for_every_node_and_rotation_drops_the_old_key` | 시험 |
| 커널을 공유하는 컨테이너를 노드별로 센다 | `crates/orbivisor-api/src/security_baseline.rs::get_security_baseline` `crates/orbivisor-types/src/baseline.rs::container_node` | `crates/orbivisor-types/src/baseline.rs::containers_are_shown_on_their_node` | 시험 |
| 강한 격리를 에뮬레이션하면 경고한다 | `crates/orbivisor-types/src/baseline.rs::node_check` | `crates/orbivisor-types/src/baseline.rs::emulated_isolation_is_a_warning` `crates/orbivisor-types/src/baseline.rs::a_node_without_facts_is_unknown` | 시험 |
| 컨테이너에는 중첩 허용 여부만 묻는다 | `crates/orbivisor-types/src/baseline.rs::evaluate` `crates/orbivisor-types/src/baseline.rs::vm_check` | `crates/orbivisor-types/src/baseline.rs::containers_are_shown_on_their_node` | 시험 |
| 노드 스왑의 암호화 점검 | `crates/orbivisor-types/src/baseline.rs::node_check` `crates/orbivisord/src/security.rs::swap_plaintext` | — | 코드 |

## 확인 메모

- **계보**:
  - 계획 201에서 보안 점검을 포함한 설정 목차 전체가 관리자 전용이 됐다.
  - 설계 `docs/superpowers/specs/2026-12-14-lockdown-baseline-design.md` §3~§4와 계획 104가 점검 API·CLI·웹 화면과 처음 21개 항목, 노드의 보안 사실 수집을 만들었다.
  - 계획 105가 부팅 무결성과 호스트 신뢰의 7개 항목(`host-trust`, `host-tpm`, `measured-boot`, `ima`, `kernel-lockdown`, `module-sig`, `node-trust`)과 그 사실의 수집을 더했다.
  - 계획 106이 기밀 컴퓨팅의 3개 항목과 기밀 VM의 `vm-secure-boot`·`vm-tpm` 예외를 더했다.
  - 계획 122가 `api-token-expiry`를, 계획 123이 `pdu-legacy`를 더했다. 계획 172는 저장된 비밀, 175와 176은 컨테이너의 커널 공유·중첩·가상화 방식을 더했다.
- **실기 확인**:
  - 계획 104의 실험실 기록(2026-12-14)이 노드 사실, 점수(잠그기 전 60, `strict`일 때 74), 잠금에 따른 항목을 실제 노드에서 확인했다. 계획 105의 기록은 swtpm을 쓴 신뢰 판정을 확인했지만
    점검의 `node-trust` 항목을 봤다는 말은 없다.
  - 기밀 컴퓨팅은 `docs/guide/security.md` 기밀 VM 절("실기 검증 전")과 계획 106의 상태 줄이 SEV-SNP·TDX 하드웨어에서 확인하지 않았다고 적어 그 요구사항에 `(실기 미확인)`을 붙였다(대장
    `U-61`. 그 하드웨어에서 켜기와 증명 쪽은 `confidential-vm`의 `U-63`이다). 계획
    106의 실험실은 능력이 없는 노드에서 세 항목이 나오는 것까지만 봤다.
  - IMA는 `docs/hcl.md` "IMA 측정·평가" 줄이 실험실 커널에서 측정 목록을 읽는 것까지만 확인했고 서명 체인 평가는 시험하지 않았다고 적었다. 이 제품이 IMA로 하는 일은 모드를 읽어 점검에 쓰는 것뿐이라
    평가를 켠 노드에서 `appraise_enforce`와 `appraise_log`를 읽는 일이 그 범위에 든다. 그래서 IMA 요구사항에 붙였다. `measure`는 확인한 쪽이다.
  - 부팅 무결성 항목은 붙이지 않았다. 같은 문서의 "호스트 TPM 2.0(원격 증명)" 줄이 미시험이라고 한 것은 실제 TPM으로 증명하는 일이고(`host-trust`), 여기의 규칙은 알려진 사실과 판정을 결과로 바꾸는 것뿐이다.
    실제 TPM의 sysfs와 측정 부팅 로그를 읽은 기록은 찾지 못했다.
- **문서와 코드의 차이**:
  - `D-1337` `docs/guide/security.md`의 점검 표에는 `stored-secrets`, `container-node`, `container-isolation-emulated`, `container-nesting`이 없다. `crates/orbivisor-types/src/baseline.rs::CHECKS`에는 네 항목이 있다.
  - `docs/guide/security.md` 점검 항목과 고치는 법 — 항목 표에도, 같은 안내서의 호스트 신뢰와 기밀 VM 절에도 `api-token-expiry`와 `pdu-legacy`가 없다(각각
    `docs/guide/folders.md`와 `docs/guide/energy.md`에만 이름이 나온다) — 코드는 둘 다 클러스터 항목으로 답한다.
  - 같은 표의 `ksm-shared` — 통과는 "KSM 꺼짐", 고치는 법은 "노드에서 KSM 끄기"이고 웹의 고치는 글도 같다 — 코드는 커널의 KSM 상태가 아니라 노드 설정 `[hypervisor] ksm`을
    시작할 때 읽은 값을 본다. 커널 KSM을 꺼도 결과가 바뀌지 않고, 설정이 `false`면 커널 KSM이 켜져 있어도 통과다(이때 VM 메모리는 합쳐지지 않는다 — `qemu-isolation`).
  - `docs/guide/security.md` 보안 기준 점검 — 고친 뒤 점검에 보이기까지 5분까지 걸린다 — `status.security`에서 읽는 항목만 그렇다. QEMU 격리, 기밀 컴퓨팅, VM의 Secure Boot
    펌웨어는 orbivisord가 시작할 때 한 번 정하므로 다시 시작해야, 업데이트 항목은 업데이트를 다시 확인해야 바뀐다. `node-lockdown`은 60초마다 맞춘 결과를, `node-trust`는 리더의 판정을 따른다.
  - 설계 §3 — sshd가 없으면 SSH 두 칸은 모름(None) — 코드는 둘 다 `false`로 적어 점검이 통과한다(계획 104 실행 기록이 바꾼 까닭을 적었다).
  - 설계 §4.2 — `vm-secure-boot`의 모름은 Arm `virt`일 때 — 코드는 아키텍처를 보지 않고 Secure Boot 펌웨어가 있는 노드가 있는지만 본다.
  - `docs/guide/security.md` 웹 — 이동 단추 목록에 API 토큰 화면이 없다 — 코드는 `api-token-expiry`에서 `/settings/tokens`로 간다.
  - `docs/guide/security.md` 점검 항목과 고치는 법 — `updates`는 아직 확인 전이거나 확인 오류면 모름 — 업데이트 확인이 꺼진 노드도 늘 모름이고, `apt-get`이 없는 노드는 기본으로 꺼져 있다.
  - `docs/guide/security.md` 보안 기준 점검 — 위트니스는 값이 없어 `unknown` — 위트니스도 잠금을 맞춘 결과를 알려, 잠금이 켜져 있으면 `node-lockdown`과 SSH 항목이 판단된다.
  - `docs/guide/security.md` 점검 항목과 고치는 법과 웹의 고치는 글 — `core-scheduling`은 커널이나 SMT를, `qemu-mcs`는 SELinux 정책 꾸러미를 고치라고 한다 — 노드 설정 `[hypervisor] core_scheduling`이나
    `selinux`를 `false`로 둔 노드도 실패하는데 그 설정을 되돌리라는 말이 없다.
  - `docs/guide/security.md` IMA 평가와 서명 체인과 웹의 고치는 글 — 평가를 강제하려면 `ima_policy=tcb ima_appraise=enforce`로 부팅한다 — 코드가 평가 정책으로 치는 것은 `ima_policy`의 `appraise_tcb`나 정책
    파일의 `appraise` 줄이고 `tcb`는 아니다. 이 인자로 부팅한 노드의 `ima`는 `ima_appraise=enforce`만으로 통과한다(아래 의문).
- **점검이 말하지 않는 것**(코드로 확인):
  - `ssh-root-login`은 노드가 알린 `restricted`를 그대로 믿고 통과로 친다. sshd에 설정을 다시 읽히지 못했는데도 `restricted`로 알리는 경우(대장 `Q-825`)에는 도는 sshd가 앞의 설정을 써도 통과다. 접속 조건에 따라
    달라지는 설정도 `restricted`에 드러나지 않는다(대장 `Q-839`). 둘 다 고칠 곳은 `lockdown`이다.
  - SSH 사실은 도는 sshd에게 묻지 않고 `sshd -T`를 새로 불러 얻는다. 파일만 고치고 다시 읽히지 않은 sshd와 다를 수 있다. 비밀번호 로그인은 `passwordauthentication` 한 줄만 본다(계획 104가 정함). sshd 실행 파일은
    데몬의 `PATH`에서 찾으므로 다른 자리나 다른 이름의 SSH 서버는 설치되지 않은 것으로 본다(계획 104가 정함).
  - 답에는 사실을 읽은 때와 노드가 오프라인인지가 없다. `ksm`은 켰을 때만 상태에 적히므로 이 칸을 모르는 판의 노드도 `ksm-shared`가 통과다.
  - 항목을 끄거나 예외로 두는 설정, 결과 보관과 점수 이력, 점수 지표나 경보, 자동 고침은 없다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 현재 키는 있지만 평문이 남은 경우 `stored-secrets` 실패와 위트니스의 컨테이너 항목은 코드로 확인했다.
  - 점검은 부를 때마다…: "오프라인 노드", `detail`이 있는 항목의 직렬화(없는 항목만 시험이 본다), 노드끼리의 이름 순.
  - 부른 주체가…: "위임받은 노드만 볼 수 있는 사용자".
  - 항목마다 무게가…: 항목 하나하나의 무게(시험은 경고형 목록과 합 60만 본다).
  - 노드가 알리지 않은…: `detail` 글(`cvm-support`의 것만 시험이 본다), "섞인 판"이 409가 아닌 것과 `api-token-policy` 쪽의 노드가 섞인 때, "위트니스".
  - 오래 살거나…: 두 까닭을 `; `로 잇는 것, 토큰 수를 저장된 토큰에서 세는 것(시험은 셈에 수를 직접 넣는다).
  - 잠금과 SSH…: `detail` 글.
  - QEMU 격리…: "root로 도는 QEMU", "코어 스케줄링"의 `no_smt`와 `off`, `qemu-user`의 `detail`, "VM을 SELinux로 가르지 못하는 노드".
  - 호스트 항목…: `detail` 글, 잘린 목록의 `+`, 확인이 오류로 끝난 업데이트, "업데이트를 확인하지 않는 노드"의 노드 설정 쪽(상태가 없을 때 모름인 것은 시험이 본다).
  - VM 항목은…: "노드를 정해 두고 아직 놓이지 않은 VM". 기밀 컴퓨팅 항목은…: "보통 VM"에서 정한 노드만 있는 경우.
  - Linux 노드는…: "설정을 고친 직후"(시험은 다시 읽을 때까지 남은 회차 수만 본다), "위트니스와 Linux가 아닌 노드", "노드를 다시 시작한다".
  - 읽지 못한 보안 사실은…: "끝나지 않는 명령", "커널 무결성 사실의 없음과 모름"의 lockdown 파일이 없는 때.
  - IMA 모드는…: 정책 파일을 읽지 못하는 때.
  - CLI…: `--failed`에서 점수가 그대로인 것, "JSON"(시험은 표와 거르는 함수만 본다), "실패한 항목이 있다".
  - 클러스터 설정 항목은…: 정책의 `roles`에만 값이 있을 때(시험은 `realms`만 채운다), 잠금 모드 `normal`(시험은 `strict`만 본다).
  - 웹 화면은…: "점수의 색", "새 결과", "웹이 모르는 항목", "대상의 이름", "아직 받지 못한 점검". 관리 화면별 역할 판정은 `nav.test.ts`에서 확인했고 VM 한 대의 조회 권한만 가진 사용자에 대한 안내는 코드로 대조했다.
  - 실패와 경고 칩은…: "항목마다 갈 곳"의 `two-factor`, `api-token-expiry`, `default-key-provider`, 단추가 없는 두 항목, 대화상자를 닫은 뒤 다시 부르는 것, "모름의 까닭".
  - 문제만 보기는…: "고칠 것이 없는 탭".
- **다루지 않는 것**(점검이 읽는 대상의 규칙은 그 주인에게 있다):
  - 비밀 잠그기와 교체는 `stored-secrets`, 컨테이너 격리 설정은 `containers`가 다룬다.
  - 잠금 모드의 뜻, 예외 사용자, 비상 해제, 노드가 잠금을 맞추는 일과 `status.lockdown`, `settings lockdown` — `lockdown`
  - 2단계 인증 정책의 뜻과 대상 — `two-factor`, 비밀번호·세션 정책과 로그인 경고문 — `login-policy`, 감사 로그의 해시 사슬 — `audit-chain`(둘 다 점검 항목이 없다)
  - 호스트 신뢰의 모드, 판정(`trusted`·`untrusted`…), 승인, 노드가 TPM으로 답할 수 있는지(`attest_ready`), `[attest] tcti`가 장치가 아닐 때 TPM 2.0으로 알리는 것, 노드 화면의 호스트
    신뢰 카드가 보이는 커널 무결성 사실 — `host-trust`
  - 강화 VM의 요구 칸과 배치 — `hardened-vm`, 기밀 VM의 배치와 노드 능력을 정하는 일 — `confidential-vm`
  - 토큰의 발급·기한·정책 — `api-tokens`, 키 공급자와 기본 공급자 — `key-providers`, VM 암호화 — `disk-encryption`, VM의 Secure Boot와 vTPM — `vm-firmware`
  - `status.qemu_isolation`의 칸을 정하는 일 — `qemu-isolation`, `status.updates` — `node-updates`, PDU의 등록과 `allow_legacy` — `pdu`
  - 권한의 계산과 폴더 상속 — `effective-permissions`, 노드의 온라인 판정 — `node-liveness`
  - 같은 화면 아래의 "알려진 취약점" 칸과 `GET /advisories` — `security-advisories`
  - 설정 목차와 옛 카드 주소(`/settings#card-…`)를 새 장으로 보내기 — `settings-ui`, 메뉴와 권한 없는 화면의 안내 — `web-shell`
  - 점검을 감사하는 일은 없다(읽기 요청) — 무엇을 남기는지는 `audit-recording`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 결함 의심(높음): SSH 유닛을 읽지 못한 노드에서 SSH 두 항목이 통과로 나온다. 지금 동작 — 노드가 잠금을 맞춘 뒤 `systemctl show`로 SSH 유닛을 읽다 실패하면 도는 유닛이 없는 것으로 쳐 `status.lockdown.ssh`를
    `off`로 알린다. 점검은 `error`를 함께 보지 않고 `ssh-root-login`(무게 3)과 `ssh-password-auth`를 `pass`로 한다. 까닭이 `error`에 남으면 `node-lockdown`은 `fail`이지만, 첫 조회(`ssh.service`)의
    실패는 `error`에 남지 않는다. 의심하는 까닭 — 읽지 못한 값은 모름이라는 이 점검의 규칙과 다르고, systemd가 없는 노드는 같은 칸을 `on`과 오류로 알린다. 고칠 곳은 `lockdown`이다(대장 `Q-867`). 앵커 —
    `crates/orbivisord/src/lockdown.rs::ssh_units`, `crates/orbivisord/src/lockdown.rs::present`, `crates/orbivisord/src/lockdown.rs::observe`, `crates/orbivisor-types/src/baseline.rs::node_check`.
  - 결함 의심(중간): 기능 `host-trust`를 알리지 않는 일반 노드가 하나라도 있으면 `node-trust`가 옛 `trusted`에 머문다. 지금 동작 — 그동안 리더가 모든 노드의 판정을 멈추고, 점검은 판정의 나이를 보지 않아 멈추기 전에
    `trusted`였던 노드를 15분 유예가 지난 뒤에도 `pass`로 센다. 그사이 부팅 상태가 바뀌어도 같다. 의심하는 까닭 — 호스트 신뢰 설계 §3.3은 그 기능을 알리지 않는 노드만 `unknown`이라고 했다. 판정을 멈추는 쪽은
    `host-trust`의 결함 의심 `Q-853`과 뿌리가 같다. 앵커 — `crates/orbivisor-api/src/host_trust.rs::tick_at`, `crates/orbivisor-api/src/host_trust.rs::verdicts`.
  - Q-869 · 계획 201의 의도 확인 — VM만 볼 수 있는 사용자는 API에서 그 VM의 결과를 받을 수 있지만 웹의 점검 화면에는 들어갈 수 없다. 루트 `cluster.read`만 가진 사용자도 같다.
    `docs/superpowers/specs/2026-12-31-plan201-admin-menus-info-panel-design.md`는 설정 전체를 관리자에게만 연다고 정했다. VM 항목만 받은 화면에서 VM 탭을 먼저 여는 분기는 진입 조건을 바꾸지 않는다.
    근거는 `web/src/layout/nav.ts::pageVisible`, `web/src/layout/AppLayout.tsx::AppLayout`, `web/src/security/SecurityPage.tsx::SecurityPage`다.
  - 결함 의심(낮음): `security baseline --failed`의 점수 줄이 모름과 통과를 늘 0으로 센다. 지금 동작 — 항목을 거른 뒤에 결과 수를 세므로 점수는 전체의 것인데 수는 거른 뒤의 것이다. 의심하는 까닭 — 한 줄 안의 점수와
    수가 서로 다른 항목을 가리켜 통과한 항목이 없는 것으로 읽힌다. 앵커 — `crates/orbivisorctl/src/security.rs::security`, `crates/orbivisorctl/src/security.rs::write_baseline`.
  - 의문: 평가 정책이 없어도 커널 인자 `ima_appraise=enforce`만 있으면 `ima`가 통과한다. 설계와 시험이 인자를 먼저 보게 정했고 안내서가 권하는 인자도 이 경우다. 정책이 없을 때 커널이 실제로 파일을 평가하는지는
    저장소에서 확인하지 못했고, 점검도 보지 않는다. 앵커 — `crates/orbivisord/src/security.rs::ima`.
  - 의문: `pdu-legacy`의 `detail`이 PDU 이름을 `cluster.read`만 가진 주체에게도 보인다. 계획 123의 설계가 이름을 `detail`에 넣기로 했지만 `GET /pdus`는 이름을 포함한 목록을 `cluster.admin`에게만 준다. 자격 증명은
    나가지 않는다. 앵커 —
    `crates/orbivisor-types/src/baseline.rs::cluster_check`, `crates/orbivisor-api/src/authz_routes.rs::ROUTES`.
  - 의문: `node-lockdown`은 노드가 맞춘 모드(`status.lockdown.mode`)를 설정과 견주지 않는다. `normal`에 맞춘 노드는 설정을 `strict`로 바꾼 뒤 아직 맞추지 않았거나 오프라인이어도 통과다. 설계의 통과 조건은
    "`overridden`·`error` 없음"이라 의도일 수 있다. 앵커 — `crates/orbivisor-types/src/baseline.rs::node_check`.
  - 의문: CPU 취약점 파일 하나를 읽지 못하면 그 이름만 빠지고, 모두 읽지 못하면 목록이 비어 `cpu-vulnerabilities`가 통과다. 디렉터리가 없을 때만 모름이다. 앵커 — `crates/orbivisord/src/security.rs::cpu_vulnerable`.
  - 의문: 오프라인 노드의 옛 사실이 계속 통과로 세어진다. 답에 읽은 때도 오프라인 표시도 없어 언제의 통과인지 알 수 없다. 설계와 안내서에 오프라인 노드에 대한 말이 없다. 앵커 —
    `crates/orbivisor-types/src/baseline.rs::evaluate`.
  - 의문: 고칠 길이 없는 VM 항목이 점수를 깎는다. VM의 노드가 vTPM을 달지 못하거나 `disk-encryption`을 모르는 노드가 있어도 `vm-tpm`은 `warn`, `vm-encryption`은 `fail`이다. 같은 처지의 `vm-secure-boot`와
    `default-key-provider`는 `unknown`으로 빠진다. 앵커 — `crates/orbivisor-types/src/baseline.rs::vm_check`.
  - 의문: 위임받은 노드를 볼 수 있는 사용자도 그 노드의 점검은 받지 못한다. `GET /node-trust`는 볼 수 있는 노드마다 판정을 준다. 설계 §4.1이 노드 항목을 `cluster.read`로 정했으므로 의도일 수 있다. 앵커 —
    `crates/orbivisor-api/src/security_baseline.rs::get_security_baseline`.
  - 의문: 섞인 판에서 `lockdown`, `ssh-root-login`, `host-trust` 칩의 단추가 카드 없는 장으로 간다. 잠금 카드는 모든 노드가, 호스트 신뢰 카드는 위트니스가 아닌 모든 노드가 기능을 알 때만 그려진다. 앵커 —
    `web/src/settings/SettingsPage.tsx::LockdownSlot`, `web/src/settings/SettingsPage.tsx::HostTrustSlot`, `web/src/security/SecurityPage.tsx::FixAction`.
  - 의문(대장 `Q-486`과 같은 뿌리): 권한 플러그인을 쓰면 클러스터·노드 항목과 VM 항목을 줄지를 플러그인이 아니라 내장 권한이 정한다. 플러그인을 쓰는 곳은 시험뿐이다. 앵커 —
    `crates/orbivisor-api/src/security_baseline.rs::get_security_baseline`.
- **이번 증분** — `crates/orbivisor-api/src/security_baseline.rs::get_security_baseline`에서 관리 VM 제외를 코드로 확인했다.
