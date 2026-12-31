# alert-defaults

> 기준 main `8c7a58b3` (2026-12-31) · 도메인 observe · 계보 계획 67, 75, 76, 79, 81, 82, 151, 170, 171, 172, 177, 178, 181, 182, 183, 184, 185, 189, 193, 194, 195 · 안내서 `docs/guide/cluster.md#기본-안전-규칙`

## Purpose

새 클러스터에서도 처음부터 경보가 울리도록 리더가 기본 안전 규칙을 알림 대상 없이 한 번 깐다. 운영자는 그 규칙 모두에 알림 대상을 한 번에
붙이고, 권하는 규칙 묶음을 한 번에 만든다. SDN·링크·DR 묶음은 API와 CLI에, SDN·링크 묶음은 웹에도 있다. 만든 뒤에는 모두 보통 경보 규칙이라 고치고 끄고 지울 수 있다.

## Requirements

### Requirement: 모든 노드가 기능을 알린 뒤에 리더가 기본 안전 규칙을 깐다

리더의 경보 엔진은 꺼진 노드까지 모든 노드가 기능 `alert-safety`를 알리기 전에는 기본 안전 규칙을 깔지 않고, 모두 알리면 다음 평가(5초마다)에서
사람의 요청 없이 깔아야 한다(SHALL).

#### Scenario: 새 클러스터

- **GIVEN** 이 판의 노드 하나로 막 만든 클러스터이고 경보 규칙이 하나도 없다
- **WHEN** 노드가 기능을 모두 알린 뒤 리더가 평가한다
- **THEN** 관리자가 아무것도 부르지 않아도 기본 안전 규칙 65개가 생긴다

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** 노드 `old1`이 `alert-safety`를 알리지 않는다
- **WHEN** 리더가 경보를 평가한다
- **THEN** 라벨 `orbivisor.io/default`가 붙은 규칙이 생기지 않고 설정의 `status.alerts`도 쓰지 않는다

#### Scenario: 업그레이드가 끝났다

- **GIVEN** 위 클러스터에서 `old1`이 새 판이 되어 모든 기능을 알린다
- **WHEN** 리더가 다시 평가한다
- **THEN** 기본 안전 규칙이 생기고 `status.alerts.defaults_installed`가 `true`가 된다

#### Scenario: 꺼진 옛 노드

- **GIVEN** `alert-safety`를 알리지 않은 노드가 오프라인인 채 클러스터에 남아 있다
- **WHEN** 리더가 평가한다
- **THEN** 깔지 않으며, 그 노드를 클러스터에서 빼면 다음 평가에서 깐다

#### Scenario: 리더가 막 바뀌었다

- **WHEN** 새 리더의 경보 엔진이 처음 평가한다
- **THEN** 앞 리더가 쓴 것까지 읽었는지 확인만 하고, 기본 안전 규칙은 그다음 평가부터 본다

### Requirement: 기본 안전 규칙은 정해진 꼴로 만든다

리더는 기본 안전 규칙을 이름이 `default-<조건>`(조건 이름의 `_`를 `-`로 바꾼 것)이고 라벨이 `orbivisor.io/default: "true"`이며 켜져 있고 알림 대상과
노드·VM 거르기가 빈 규칙으로 만들어야 한다(SHALL).

#### Scenario: 이중화 VM 장애 전환은 한 번 알린다

- **WHEN** 리더가 `default-ft-failover`를 깐다
- **THEN** `repeat_secs`는 0이고 `send_resolved`는 `false`다

#### Scenario: 깐 규칙의 모양

- **WHEN** 리더가 조건 `node_offline`의 기본 안전 규칙을 깐다
- **THEN** 이름은 `default-node-offline`, `targets`는 `[]`, `repeat_secs`는 14400, `send_resolved`는 `true`다(뒤의 둘과 `enabled` `true`는
  기본값이라 응답의 JSON에는 나오지 않는다)
- **AND** `GET /alert-rules`의 응답에서 그 규칙의 `labels`에 `"orbivisor.io/default": "true"`가 있다

#### Scenario: 노드 합류 규칙

- **WHEN** 리더가 `default-node-joined`를 깐다
- **THEN** `repeat_secs`는 0이고 `send_resolved`는 `false`다

#### Scenario: 용량 예측 규칙

- **WHEN** 리더가 `default-capacity-runway`를 깐다
- **THEN** `repeat_secs`는 86400(하루)이고 조건의 `days`는 30이다

### Requirement: 기본 안전 규칙마다 심각도와 지속 시간이 정해져 있다

리더는 기본 안전 규칙 65개를 아래 시나리오의 심각도와 지속 시간(`for_secs`)으로 만들어야 한다(SHALL).

#### Scenario: S3 기능별 기본 규칙 네 개

- **WHEN** 모든 노드가 `ceph-s3`와 `s3-buckets`를 각각 알린다
- **THEN** 전자에 `default-s3-down`(critical, 60초)·`default-s3-gateway-down`(warning, 300초), 후자에 `default-bucket-nearly-full`·`default-bucket-key-expiring`(warning, 0초)을 추가한다
- **AND** 한 기능만 준비됐다면 미지원 기능의 두 규칙은 기다린다

#### Scenario: 노드 메모리 부족을 따로 센 critical 규칙 23개

- **WHEN** 모든 노드가 이 판인 클러스터에 기본 안전 규칙이 깔린다
- **THEN** 다음 15개는 `critical`·0초다. `default-ft-seed-failed`, `default-dr-source-returned`, `default-backup-suspicious`, `default-sdn-quorum-lost`,
  `default-hw-memory-errors`, `default-node-wake-failed`, `default-gpu-xid`, `default-gpu-ecc-uncorrectable`, `default-gpu-missing`,
  `default-node-untrusted`, `default-token-reuse-detected`, `default-audit-chain-broken`, `default-node-exec-log-tampered`, `default-audit-write-failed`, `default-share-failed`다
- **AND** `default-node-link-down`은 `critical`·30초, `default-node-offline`, `default-key-provider-unreachable`, `default-node-secrets-locked`, `default-ceph-fs-down`은 `critical`·60초다
- **AND** `default-wire-encryption-failed`는 `critical`·180초, `default-router-bgp-down`·`default-evpn-down`은 `critical`·60초다

#### Scenario: USB와 VM 되읽기를 따로 센 warning 규칙 35개

- **WHEN** 같은 클러스터에 기본 안전 규칙이 깔린다
- **THEN** 다음 20개는 `warning`·0초다. `default-ft-failover`, `default-vm-failed`, `default-dr-rpo-exceeded`, `default-dr-run-failed`, `default-backup-verify-failed`,
  `default-certificate-expiring`, `default-node-joined`, `default-capacity-runway`, `default-sdn-auto-failed`, `default-hw-disk-failing`,
  `default-pool-lock-host-conflict`, `default-gpu-pool-exhausted`, `default-node-lockdown-overridden`, `default-node-trust-unapproved`,
  `default-node-unstable`, `default-remote-token-expiring`, `default-security-advisory`, `default-audit-retention-short`, `default-realm-credential-expiring`, `default-share-nearly-full`이다
- **AND** `default-bond-degraded`, `default-hw-psu-redundancy-lost`, `default-hw-raid-degraded`, `default-pool-path-down`, `default-node-fc-port-down`은 `warning`·60초다
- **AND** `default-backup-store-unavailable`, `default-ha-capacity-insufficient`, `default-overcommit-exceeded`, `default-gpu-temperature`,
  `default-dhcp-failing`, `default-ca-request-waiting`, `default-node-unknown-executable`, `default-ft-unprotected`, `default-ceph-fs-no-standby`는 `warning`·300초다
- **AND** `default-port-mirror-failed`는 `warning`·300초다

#### Scenario: 조건에 문턱이 있는 규칙

- **WHEN** 같은 클러스터에 기본 안전 규칙이 깔린다
- **THEN** `default-node-link-down`의 `role`은 `uplink`, `speed_drop`은 `false`이고 `ports`가 없어 포트 이름으로 거르지 않는다(`uplink`가 보는 포트는
  `physical-network`)
- **AND** `default-certificate-expiring`과 `default-remote-token-expiring`의 `days`는 14다
- **AND** `default-ha-capacity-insufficient`의 `level`은 `insufficient`, `default-hw-disk-failing`의 `level`은 `warning`이고 `wear_percent`는 90이다
- **AND** `default-overcommit-exceeded`의 `resource`는 `any`, `default-hw-memory-errors`의 `corrected_per_hour`는 0이다
- **AND** `default-gpu-xid`의 `critical_set`과 `default-capacity-runway`의 `resources`는 비어 있고, `default-gpu-temperature`에는 `celsius`가 없다
- **AND** DR 규칙 셋의 `plans`는 비어 있어 모든 복구 계획을 본다

#### Scenario: USB 연결과 메모리 부족을 포함한 전체 심각도

- **WHEN** 모든 노드가 새 기능을 지원하고 기본 안전 규칙을 설치한다
- **THEN** 아래 세 규칙까지 합치면 `critical` 24개와 `warning` 37개다. `default-usb-disconnected`는 USB 미연결 300초, `default-vm-memory-refault`는 초당 10 MiB를 초과하는 되읽기 300초에 경고한다. `default-node-memory-low`는 노드 메모리 사용률 93% 초과가 60초 이어지면 심각으로 알린다

### Requirement: 조건의 기능을 모르는 노드가 있으면 그 기본 안전 규칙은 기다린다

리더는 조건을 평가하는 데 따로 기능이 필요한 기본 안전 규칙을 그 기능을 알리지 않은 노드가 하나라도 있는 동안에는 깔지 않고 깐 것으로도 적지 않아야
한다(SHALL).

#### Scenario: VM 공유 폴더의 기본 규칙 두 개

- **GIVEN** 다른 기능이 모두 공통인 새 클러스터에 `shared-folders`를 알리지 않는 노드가 있다
- **WHEN** 리더가 기본 규칙을 설치한다
- **THEN** `default-share-nearly-full`과 `default-share-failed`의 설치와 완료 표기를 보류한다
- **AND** 기능이 공통이 되면 두 규칙을 설치한다. 둘 다 지속 시간은 0초다

#### Scenario: CephFS를 알리지 않는 노드가 남아 있다

- **GIVEN** 새 클러스터의 한 노드만 `ceph-fs`를 알리지 않고 나머지 기능은 공통이다
- **WHEN** 리더가 기본 규칙을 설치한다
- **THEN** `default-ceph-fs-down`과 `default-ceph-fs-no-standby`를 설치하지 않고 완료 목록에도 넣지 않는다
- **AND** 모두 기능을 알린 뒤 두 규칙을 각각 `critical` 60초와 `warning` 300초로 설치한다

#### Scenario: 영역의 마지막 자격이 만료되기 전 경고

- **GIVEN** 다른 기능은 모두 알려졌지만 한 노드가 `saml-scim`을 알리지 않는다
- **WHEN** 리더가 기본 규칙을 설치한다
- **THEN** `default-realm-credential-expiring`은 설치나 설치 완료 표시에 넣지 않는다
- **AND** 모든 노드가 기능을 알린 뒤 `realm_credential_expiring`을 30일 기준으로 설정한다. 심각도는 `warning`이고 지속 시간은 0초다

#### Scenario: FC 포트 경보를 받을 준비가 됐다

- **WHEN** 이름 목록을 지원하는 구성에서 모든 대상 노드가 `fc-san`을 알리고 이 규칙을 설치한 적이 없다
- **THEN** `default-node-fc-port-down`을 경고, 60초로 추가한다. FC 장치 보유 여부는 규칙 설치 후 실제 평가 대상에 반영한다

#### Scenario: 감사 연결 기능을 뒤늦게 알린다

- **GIVEN** `rule-builder`를 포함해 `audit-chain` 이외의 기능을 모두 알렸고 리더가 지금 깔 수 있는 기본 규칙을 설치했다
- **WHEN** 마지막 노드가 `audit-chain`을 알린다
- **THEN** 같은 엔진이 후속 평가에서 감사 연결 규칙을 추가한다

#### Scenario: 하드웨어 기능을 모르는 노드

- **GIVEN** 한 노드만 `hardware-health`를 알리지 않고 나머지 기능은 모든 노드가 알린다
- **WHEN** 리더가 기본 안전 규칙을 깐다
- **THEN** `default-hw-*` 넷을 뺀 61개만 생기고 `status.alerts.defaults`에도 그 넷이 없다
- **AND** 그 노드가 `hardware-health`를 알리면 넷만 더 생겨 65개가 된다

#### Scenario: 마지막 노드가 올라왔다

- **GIVEN** 한 노드만 `lockdown`을 알리지 않은 채 나머지 기본 안전 규칙이 깔렸고 리더는 바뀌지 않았다
- **WHEN** 그 노드가 `lockdown`을 알린다
- **THEN** 같은 리더가 `default-node-lockdown-overridden` 하나를 더 깐다

#### Scenario: 규칙마다 필요한 기능

- **WHEN** 리더가 깔 수 있는 규칙을 고른다
- **THEN** `capacity-forecast`는 용량 규칙 둘(`default-ha-capacity-insufficient`, `default-capacity-runway`), `hardware-health`는 `default-hw-*` 넷, `gpu`는
  `default-gpu-*` 다섯, `host-trust`는 `default-node-untrusted`와 `default-node-trust-unapproved`, `api-token-policy`는
  `default-remote-token-expiring`과 `default-token-reuse-detected`에 필요하다
- **AND** 하나씩 필요한 것은 `overcommit`(`default-overcommit-exceeded`), `sdn-builtin`(`default-sdn-auto-failed`), `lvm-shared-identity`(`default-pool-lock-host-conflict`),
  `dpm`(`default-node-wake-failed`), `disk-encryption`(`default-key-provider-unreachable`), `lockdown`(`default-node-lockdown-overridden`),
  `kernel-ipam`(`default-dhcp-failing`), `ha-flap`(`default-node-unstable`), `audit-chain`(`default-audit-chain-broken`),
  `security-advisories`(`default-security-advisory`)다
- **AND** `exec-watch`는 `default-node-unknown-executable`과 `default-node-exec-log-tampered`, `audit-hardening`은 `default-audit-write-failed`와 `default-audit-retention-short`에 필요하다
- **AND** `ca-lock`은 `default-ca-request-waiting`, `sealed-secrets`는 `default-node-secrets-locked`에 필요하다
- **AND** `vm-ft`는 `default-ft-unprotected`, `default-ft-failover`, `default-ft-seed-failed`에 필요하다
- **AND** USB 미연결은 `usb-redirect`, VM 되읽기는 `memory-reclaim`이 필요하다. 노드 메모리 부족은 일반 노드 지표로 이름 목록을 지원하는 노드 구성에서 설치된다. 설정의 회수 켜짐 여부로 설치를 결정하지 않는다
- **AND** `default-pool-path-down`은 `san-connect`가 있어야 한다
- **AND** `default-wire-encryption-failed`·`default-port-mirror-failed`·`default-router-bgp-down`·`default-evpn-down`은 각각 `wire-encryption`·`port-mirror`·`router-bgp`·`evpn-zone`이 필요하다
- **AND** 계획 79의 13개는 `alert-safety`만 있으면 된다

### Requirement: 이름 목록을 모르는 노드가 있으면 처음 규칙들만 깐다

리더는 기능 `rule-builder`를 알리지 않은 노드가 있는 동안에는 `alert-safety`만 필요한 13개와 용량 규칙 둘만 깔고 `status.alerts.defaults`를 쓰지 않아야
한다(SHALL).

#### Scenario: 여러 기능을 모르는 옛 노드

- **GIVEN** 한 노드가 `alert-safety`는 알리지만 `capacity-forecast`·`rule-builder`·`hardware-health`는 알리지 않는다
- **WHEN** 리더가 기본 안전 규칙을 깐다
- **THEN** 13개만 생기고 `defaults_installed`는 `true`, `capacity_defaults_installed`는 쓰지 않는다
- **AND** 그 노드가 모든 기능을 알리면 나머지가 더해져 65개가 되고 `capacity_defaults_installed`가 `true`가 된다

### Requirement: 한 번 깐 기본 안전 규칙은 다시 깔지 않는다

리더는 깐 기본 안전 규칙의 이름을 설정의 `status.alerts.defaults`에 적고, 거기 적힌 이름의 규칙은 지워졌더라도 다시 만들지 않아야 한다(SHALL).

#### Scenario: 관리자가 지운 기본 규칙

- **GIVEN** 기본 안전 규칙이 모두 깔려 있다
- **WHEN** 관리자가 `default-node-joined`를 지우고, 경보 엔진이 새로 떠 다시 평가한다
- **THEN** `GET /alert-rules/default-node-joined`는 404이고 나머지 60개는 그대로다

#### Scenario: 고치거나 끈 기본 규칙

- **GIVEN** 관리자가 `default-node-offline`의 `for_secs`를 바꾸거나 규칙을 껐다
- **WHEN** 리더가 다시 평가한다
- **THEN** 리더는 그 규칙을 처음 값으로 되돌리지 않는다

### Requirement: 앞 판이 남긴 표지를 깐 것으로 읽는다

리더는 `status.alerts.defaults`가 비어 있으면 `defaults_installed`가 `true`일 때 `alert-safety`만 필요한 13개를 깐 것으로 읽고,
`capacity_defaults_installed`가 `true`이면 용량 규칙 둘도 깐 것으로 읽어야 한다(SHALL).

#### Scenario: 13개만 깔던 판에서 올라왔다

- **GIVEN** 설정에 `defaults_installed: true`만 있고 기본 안전 규칙은 하나도 없다(관리자가 지웠다)
- **WHEN** 모든 노드가 이 판이 되어 리더가 평가한다
- **THEN** 13개는 다시 만들지 않고 나머지 48개만 만든다
- **AND** `status.alerts.defaults`에는 65개의 이름이 모두 적힌다

#### Scenario: 용량 규칙까지 깔던 판에서 올라왔다

- **GIVEN** 설정에 `defaults_installed`와 `capacity_defaults_installed`가 모두 `true`다
- **WHEN** 모든 노드가 이 판이 되어 리더가 평가한다
- **THEN** 용량 규칙 둘도 만들지 않고 46개만 만들며, 두 표지는 `true`로 남는다

### Requirement: 같은 이름의 규칙이 있으면 건드리지 않고 깐 것으로 적는다

리더는 기본 안전 규칙과 같은 이름의 규칙이 이미 있으면 그 규칙의 값과 라벨을 바꾸지 않고 그 이름을 깐 것으로 적어야 한다(SHALL).

#### Scenario: 관리자가 먼저 만든 규칙

- **GIVEN** 관리자가 `default-vm-failed`를 심각도 `critical`, 대상 `ops`로 만들어 두었다
- **WHEN** 리더가 기본 안전 규칙을 깐다
- **THEN** 그 규칙은 `critical`이고 `targets`는 `["ops"]`이며 라벨 `orbivisor.io/default`가 붙지 않는다
- **AND** `status.alerts.defaults`에는 `default-vm-failed`가 있다

### Requirement: 깔다가 실패하면 표지를 남기지 않고 다시 한다

리더는 기본 안전 규칙을 만들거나 표지를 쓰지 못하면 깐 것으로 적지 않고 다음 평가에서 아직 없는 규칙부터 다시 만들어야 한다(SHALL).

#### Scenario: 몇 개를 만든 뒤 쓰기가 실패했다

- **GIVEN** 기본 안전 규칙 몇 개를 만든 뒤 과반수를 잃어 다음 규칙을 쓰지 못했다
- **WHEN** 쓰기가 다시 되어 리더가 평가한다
- **THEN** 이미 만든 규칙은 이름으로 건너뛰고 나머지를 만든 뒤 표지를 쓴다

### Requirement: 대상 없는 묶음은 모든 노드가 기능을 알 때만 받는다

API는 `alert-safety`를 알리지 않은 노드가 하나라도 있으면 `targets`가 빈 권하는 묶음을 409 `cluster_upgrading`으로 거절해야 한다(SHALL).

#### Scenario: 섞인 판에서 대상 없는 묶음

- **GIVEN** `old1`이 `alert-safety`를 알리지 않는다
- **WHEN** 관리자가 `{"targets": []}`로 `POST /alert-rules/dr-defaults`를 부른다
- **THEN** 409 `cluster_upgrading`이다

### Requirement: 기본 안전 규칙과 겹친 정족수 규칙은 리더가 걷는다

리더의 경보 엔진은 데몬이 뜬 뒤 한 번 살펴, 권하는 그대로(대상만 다를 수 있음)인 규칙 `sdn-quorum-lost`와 조건이 같은 켜진 `default-sdn-quorum-lost`가 함께
있으면 앞 규칙의 대상을 기본 규칙에 더한 뒤 앞 규칙을 지워야 한다(SHALL).

#### Scenario: 앞 판이 만든 겹친 규칙

- **GIVEN** 앞 판에서 `POST /alert-rules/sdn-defaults`로 만든 대상이 `ops`인 `sdn-quorum-lost`가, 리더의 경보 엔진이 처음 평가할 때 이미 있다
- **WHEN** 리더가 기본 안전 규칙을 깐다
- **THEN** `sdn-quorum-lost`는 없어지고 `default-sdn-quorum-lost`의 `targets`는 `["ops"]`가 되며 기본 라벨은 그대로다
- **AND** `sdn-chassis-down` 같은 나머지 SDN 규칙은 남는다

#### Scenario: 기본 규칙이 아직 없다

- **GIVEN** 대상이 `ops`인 `sdn-quorum-lost`가 있고, `alert-safety`를 알리지 않은 노드가 있어 `default-sdn-quorum-lost`가 아직 없다
- **WHEN** 리더가 평가한다
- **THEN** `sdn-quorum-lost`를 그대로 두고 평가마다 다시 보며, 기본 규칙이 깔리면 그때 대상을 옮기고 지운다

#### Scenario: 손으로 고친 규칙

- **GIVEN** `sdn-quorum-lost`의 심각도가 `warning`이다
- **WHEN** 리더가 기본 안전 규칙을 깔고 다시 평가한다
- **THEN** 두 규칙이 모두 남는다

#### Scenario: 기본 규칙이 꺼졌거나 대상이 넘친다

- **GIVEN** `default-sdn-quorum-lost`가 꺼져 있거나, 두 규칙의 대상을 합치면 16개가 넘는다
- **WHEN** 리더가 평가한다
- **THEN** 두 규칙을 그대로 둔다

#### Scenario: 감사 기록

- **WHEN** 리더가 대상이 `ops`인 `sdn-quorum-lost`를 걷는다
- **THEN** 감사 로그에 사용자가 없는 항목이 남고, 동작은 `alert-rule.fold`, 대상 키는 `sdn-quorum-lost`다
- **AND** 설명은 `removed duplicate alert rule sdn-quorum-lost; default-sdn-quorum-lost covers it (targets moved: ops)`다

### Requirement: SDN 묶음은 지원하는 조건에 따라 최대 열두 개의 규칙을 만든다

API는 `POST /alert-rules/sdn-defaults`에서 기본 여덟 개에 공통 기능에 따라 최대 네 개를 더하고, 기존 이름과 기본 안전 규칙이 맡은 것을 제외해 요청의 대상으로 만든 뒤 200으로 `created`와 `existing`을 답해야 한다(SHALL).

#### Scenario: SDN 경보를 처음 켠다

- **GIVEN** 모든 노드가 `lb-metrics`·`lb-tls`·`lb-proxy`를 지원하고 SDN 규칙도 `default-sdn-quorum-lost`도 없다
- **WHEN** 관리자가 `{"targets": ["ops"]}`로 부른다
- **THEN** 200이고 `created`에 열두 개의 규칙이 있으며 모두 대상이 `["ops"]`, `repeat_secs` 14400, `send_resolved` `true`다(뒤의 둘은
  기본값이라 응답의 JSON에는 나오지 않는다)
- **AND** `sdn-quorum-lost`는 `critical`·0초, `sdn-gateway-unavailable`은 `critical`·30초, `sdn-gateway-failover`는 `info`·0초다
- **AND** `sdn-central-down`·`sdn-chassis-down`·`sdn-physnet-not-ready`는 `warning`·60초, `sdn-sync-failed`는 `warning`·120초,
  `sdn-lb-member-down`은 `warning`·30초다
- **AND** `sdn-lb-no-members`는 `sdn_lb_no_members`에 `critical`·30초, `sdn-lb-autoscale-max`는 `sdn_lb_autoscale_max`에 `warning`·0초다
- **AND** `lb-tls`의 `sdn-lb-certificate-expiring`은 14일·`warning`·0초, `lb-proxy`의 `sdn-lb-server-errors`는 5 %·`warning`·60초다

#### Scenario: 부하 분산 지표를 지원하지 않는 노드가 있다

- **GIVEN** `lb-metrics`만 모르는 노드가 있고 SDN 규칙과 정족수 기본 안전 규칙이 없다
- **WHEN** 유효한 대상으로 SDN 묶음을 부른다
- **THEN** 200이고 열 개를 만들며 `sdn-lb-no-members`와 `sdn-lb-autoscale-max`는 `created`와 `existing` 어디에도 없다
- **AND** 모든 노드가 지원하더라도 진행 중인 롤백의 대상 판이 `lb-metrics`를 모르면 두 규칙을 똑같이 뺀다

#### Scenario: 앞 판에서 만든 규칙에 두 개를 더한다

- **GIVEN** `lb-tls`와 `lb-proxy`까지 지원해 기존 열 개가 있고 이제 모든 노드가 `lb-metrics`도 지원한다
- **WHEN** 관리자가 `alert rule add-sdn-defaults --target ops`로 다시 요청한다
- **THEN** 두 개만 새로 만들고 기존 열 개는 `existing`에 넣어 원래 대상을 유지한다

### Requirement: 정족수의 기본 안전 규칙이 있으면 SDN 묶음은 정족수 규칙을 만들지 않는다

API는 `default-sdn-quorum-lost`가 켜져 있으면 `POST /alert-rules/sdn-defaults`에서 `sdn-quorum-lost`를 만들지 않고 그 이름을 `existing`에 넣어야 한다(SHALL).

#### Scenario: 기본 안전 규칙이 깔린 클러스터

- **GIVEN** `default-sdn-quorum-lost`가 켜져 있고 SDN 묶음의 규칙 가운데 `sdn-chassis-down`과 `sdn-quorum-lost`만 없다
- **WHEN** 관리자가 `{"targets": ["ops"]}`로 부른다
- **THEN** 200이고 `created`는 `sdn-chassis-down` 하나이며 `existing`에 `sdn-quorum-lost`가 있다
- **AND** `GET /alert-rules/sdn-quorum-lost`는 404다

### Requirement: 링크 묶음은 권하는 규칙 둘을 만든다

API는 `POST /alert-rules/link-defaults`를 받으면 `node-link-down`과 `bond-degraded`를 요청의 대상으로 만들고 200으로 `created`와 `existing`을 답해야
한다(SHALL).

#### Scenario: 링크 경보를 처음 켠다

- **GIVEN** `node-link-down`과 `bond-degraded`도, 같은 조건의 기본 안전 규칙도 없다
- **WHEN** 관리자가 `{"targets": ["ops"]}`로 부른다
- **THEN** 200이고 `created`는 `node-link-down`, `bond-degraded` 차례다
- **AND** `node-link-down`은 `critical`·30초이고 조건의 `role`은 `uplink`이며, `bond-degraded`는 `warning`·60초다

### Requirement: DR 묶음은 권하는 규칙 셋을 만든다

API는 `POST /alert-rules/dr-defaults`를 받으면 `dr-rpo-exceeded`, `dr-run-failed`, `dr-source-returned`를 요청의 대상으로 만들고 200으로 `created`와
`existing`을 답해야 한다(SHALL).

#### Scenario: DR 경보를 처음 켠다

- **GIVEN** 세 규칙도, 같은 조건의 기본 안전 규칙도 없다
- **WHEN** 관리자가 `{"targets": ["ops"]}`로 부른다
- **THEN** 200이고 `created`는 `dr-rpo-exceeded`, `dr-run-failed`, `dr-source-returned` 차례다
- **AND** 앞의 둘은 `warning`, `dr-source-returned`는 `critical`이고, 셋 모두 0초이며 모든 복구 계획을 본다

### Requirement: 권하는 묶음은 이미 있는 규칙을 바꾸지 않는다

API는 권하는 묶음의 규칙과 같은 이름의 규칙이 이미 있으면 그 규칙을 그대로 두고 이름을 `existing`에 넣으며 없는 것만 만들어야 한다(SHALL).

#### Scenario: 묶음을 다시 부른다

- **GIVEN** 링크 묶음의 두 규칙이 이미 있다
- **WHEN** 관리자가 `{"targets": ["ops"]}`로 `POST /alert-rules/link-defaults`를 다시 부른다
- **THEN** 200이고 `created`는 `[]`, `existing`은 `["node-link-down", "bond-degraded"]`다

#### Scenario: 다른 대상으로 다시 부른다

- **GIVEN** 대상이 `ops`인 `node-link-down`이 있다
- **WHEN** 관리자가 `{"targets": ["pager"]}`로 다시 부른다
- **THEN** `node-link-down`의 `targets`는 `["ops"]` 그대로다

#### Scenario: 그사이 누가 같은 이름을 만들었다

- **WHEN** 묶음이 이름이 없는 것을 확인한 뒤 쓰기 전에 다른 요청이 같은 이름의 규칙을 만든다
- **THEN** 오류로 끝나지 않고 그 이름을 `existing`에 넣는다

#### Scenario: 몇 개를 만든 뒤 쓰기가 실패했다

- **GIVEN** 묶음이 앞의 규칙 몇 개를 만든 뒤 과반수를 잃어 다음 규칙을 쓰지 못했다
- **WHEN** 쓰기가 다시 되어 관리자가 같은 묶음을 다시 부른다
- **THEN** 앞의 부름은 오류로 끝나고 만든 규칙은 남아 있으며, 다시 부른 답은 그 규칙을 `existing`에 넣고 나머지만 만든다

### Requirement: 권하는 묶음은 규칙을 만들기 전에 기능과 대상을 확인한다

API는 권하는 묶음에서 규칙을 하나도 만들기 전에 모든 노드가 필요한 기능을 알리지 않으면 409 `cluster_upgrading`으로, 이어서 대상의 형식이 틀렸거나 없는
대상이 있으면 400 `invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 기능을 모르는 노드가 있다

- **GIVEN** 한 노드가 `link-alerts`를 알리지 않는다
- **WHEN** 관리자가 `POST /alert-rules/link-defaults`를 부른다
- **THEN** 409 `cluster_upgrading`이고 규칙을 만들지 않는다
- **AND** 같은 때 `POST /alert-rules/sdn-defaults`는 200이다

#### Scenario: 묶음마다 필요한 기능

- **WHEN** 관리자가 묶음을 부른다
- **THEN** 셋 모두 `notifications`가 필요하고, SDN 묶음은 `sdn-services`, 링크 묶음은 `link-alerts`, DR 묶음은 `dr-plans`가 더 필요하다

#### Scenario: 없는 대상

- **GIVEN** SDN 묶음의 규칙 열두 개가 이미 모두 있다
- **WHEN** 관리자가 없는 알림 대상으로 `{"targets": ["nobody"]}`를 보낸다
- **THEN** 만들 규칙이 없어도 400 `invalid_request`다

#### Scenario: 대상 목록의 형식

- **WHEN** `targets`에 이름이 17개이거나 같은 이름이 두 번 있다
- **THEN** 400 `invalid_request`다
- **AND** 본문에 `targets`가 없거나 모르는 칸이 있으면 기능을 보기 전에 400 `invalid_request`다

#### Scenario: 대상 없이 만든다

- **GIVEN** 모든 노드가 `alert-safety`를 알리고, 링크 조건의 규칙이 하나도 없다
- **WHEN** 관리자가 `{"targets": []}`로 `POST /alert-rules/link-defaults`를 부른다
- **THEN** 200이고 만든 규칙의 `targets`는 `[]`다

### Requirement: 대상 붙이기는 기본 라벨이 붙은 규칙 모두에 없는 대상만 더한다

API는 `POST /alert-rules/attach-defaults`를 받으면 라벨 `orbivisor.io/default`가 붙은 모든 규칙에 요청의 대상 가운데 아직 없는 것만 더하고, 바꾼 규칙의
이름을 `updated`에, 이미 다 있던 규칙의 이름을 `unchanged`에 이름순으로 담아 200으로 답해야 한다(SHALL).

#### Scenario: 일부 규칙에는 이미 있다

- **GIVEN** 기본 라벨이 붙은 `default-node-offline`(대상 없음)과 `default-vm-failed`(대상 `ops`), 라벨이 없는 `mine`(대상 없음)이 있다
- **WHEN** 관리자가 `{"targets": ["ops"]}`로 부른다
- **THEN** 200이고 `updated`는 `["default-node-offline"]`, `unchanged`는 `["default-vm-failed"]`다
- **AND** `mine`의 `targets`는 `[]` 그대로다

#### Scenario: 대상을 더 붙인다

- **GIVEN** 위 두 기본 규칙의 대상이 `ops`다
- **WHEN** 관리자가 `{"targets": ["ops", "pager"]}`로 부른다
- **THEN** 두 규칙의 `targets`가 `["ops", "pager"]`가 되고 라벨은 그대로다

#### Scenario: 같은 대상을 두 번 적었다

- **GIVEN** `default-node-offline`의 대상이 비어 있다
- **WHEN** 관리자가 `{"targets": ["ops", "ops"]}`로 부른다
- **THEN** 200이고 `default-node-offline`의 `targets`는 `["ops"]`다

#### Scenario: 라벨로 고른다

- **GIVEN** 관리자가 기본 안전 규칙 하나에서 라벨을 떼고, 자기 규칙 하나에 `orbivisor.io/default` 라벨을 달았다
- **WHEN** 대상 붙이기를 부른다
- **THEN** 라벨을 뗀 규칙은 바뀌지 않고 라벨을 단 규칙에는 대상이 더해지며, 꺼진 규칙도 라벨이 있으면 더해진다

### Requirement: 대상 붙이기는 붙일 수 없는 규칙이 하나라도 있으면 아무것도 바꾸지 않는다

API는 대상 붙이기에서 대상이 비었거나, 더하면 대상이 16개를 넘는 규칙이 있거나, 바꿀 규칙에 없는 대상을 붙이게 되면 어느 규칙도 바꾸지 않고 400
`invalid_request`로 거절해야 한다(SHALL).

#### Scenario: 빈 목록과 없는 대상

- **GIVEN** `default-node-offline`의 대상이 `ops`, `pager`다
- **WHEN** 관리자가 `{"targets": []}`와 `{"targets": ["nope"]}`를 차례로 보낸다
- **THEN** 둘 다 400이고 `default-node-offline`의 대상은 그대로다

#### Scenario: 한 규칙만 넘친다

- **GIVEN** 기본 안전 규칙 하나에 이미 대상이 16개 있고 나머지는 비어 있다
- **WHEN** 관리자가 그 규칙에 없는 대상 하나를 붙인다
- **THEN** 400이고 메시지에 그 규칙의 이름과 `would have 17 targets; give at most 16`이 있으며, 나머지 규칙에도 붙지 않는다

#### Scenario: 섞인 판

- **GIVEN** `notifications`를 알리지 않은 노드가 있거나, 바꿀 규칙의 조건을 풀지 못하는 노드가 있다
- **WHEN** 관리자가 대상 붙이기를 부른다
- **THEN** 409 `cluster_upgrading`이고 어느 규칙도 바뀌지 않는다

### Requirement: 대상을 붙이는 사이 바뀐 규칙은 덮어쓰지 않는다

API는 대상 붙이기에서 읽은 뒤 다른 쪽이 바꾼 규칙을 만나면 그 규칙을 덮어쓰지 않고 412 `revision_mismatch`로 끝내야 한다(SHALL).

#### Scenario: 쓰는 동안 다른 관리자가 규칙을 고쳤다

- **GIVEN** 이름순으로 앞선 규칙 몇 개에는 이미 대상을 더했다
- **WHEN** 다음 규칙의 리비전이 읽은 때와 다르다
- **THEN** 412 `revision_mismatch`이고 앞서 더한 대상은 남는다
- **AND** 같은 요청을 다시 부르면 남은 규칙에만 더한다

### Requirement: 묶음과 대상 붙이기는 경보 관리 권한이 있어야 한다

API는 권하는 묶음 셋과 대상 붙이기를 루트의 `alert.manage`가 없는 사용자에게 403 `forbidden`으로 거절해야 한다(SHALL).

#### Scenario: operator와 viewer

- **WHEN** 내장 역할 `operator`인 사용자가 `POST /alert-rules/link-defaults`나 `POST /alert-rules/dr-defaults`를, `viewer`인 사용자가
  `POST /alert-rules/attach-defaults`를 부른다
- **THEN** 403이다

#### Scenario: 사용자 역할

- **GIVEN** 내장 `admin`이 아닌 사용자가 `alert.manage`를 담은 역할을 루트에 받았다
- **WHEN** 권하는 묶음을 부른다
- **THEN** 권한으로는 막히지 않는다

### Requirement: 묶음과 대상 붙이기의 감사 기록은 고른 대상을 남긴다

API는 권하는 묶음과 대상 붙이기의 감사 설명에 어느 일인지와 요청한 대상 이름을 남겨야 한다(SHALL).

#### Scenario: 대상 둘로 부른다

- **WHEN** 관리자가 `{"targets": ["ops", "pager"]}`로 네 API를 부른다
- **THEN** 감사 설명은 각각 `alert-rule sdn-defaults -> ops,pager`, `alert-rule link-defaults -> ops,pager`,
  `alert-rule dr-defaults -> ops,pager`, `alert-rule attach-defaults -> ops,pager`다

### Requirement: CLI는 대상을 받아 한 번 부르고 결과를 규칙마다 알린다

CLI는 `alert rule add-sdn-defaults`, `alert rule add-link-defaults`, `alert rule add-dr-defaults`, `alert rule attach-defaults`에서 `--target`을 하나 이상 받아
짝이 되는 API를 한 번 부르고 결과를 규칙마다 한 줄로 출력해야 한다(SHALL).

#### Scenario: 권하는 묶음

- **WHEN** `alert rule add-sdn-defaults --target ops --target pager`를 실행하고 서버가 `sdn-quorum-lost`를 만들고 `sdn-sync-failed`는 있었다고 답한다
- **THEN** 본문 `{"targets": ["ops", "pager"]}`로 한 번 부르고 `alert rule sdn-quorum-lost created`와
  `alert rule sdn-sync-failed already exists; kept`를 출력한다

#### Scenario: 대상 붙이기

- **WHEN** `alert rule attach-defaults --target ops`를 실행하고 `default-node-offline`이 바뀌고 `default-vm-failed`는 그대로다
- **THEN** `alert rule default-node-offline now notifies ops`와 `alert rule default-vm-failed already notifies them; kept`를 출력한다

#### Scenario: 대상을 주지 않았다

- **WHEN** 네 명령 가운데 하나를 `--target` 없이 실행한다
- **THEN** 서버를 부르지 않고 인자 오류로 끝난다

#### Scenario: JSON 출력

- **WHEN** `--output json`을 준다
- **THEN** 줄 대신 서버의 응답을 JSON으로 출력한다

### Requirement: 홈은 링크 규칙이 알리지 못하는 동안 링크 경보 카드를 보인다

웹 홈은 루트의 `cluster.read`와 `alert.manage`가 있는 사용자에게 경보 위젯 아래에서, 링크 조건(`node_link_down`·`bond_degraded`)의 규칙이 없으면 "링크 경보 활성화"를,
대상 없는 기본 안전 규칙뿐이면 기본 규칙에 대상 붙이기를 권하고, 켜진 링크 규칙에 대상이 있으면 카드를 보이지 않아야 한다(SHALL).

#### Scenario: 링크 규칙이 없다

- **WHEN** 관리자가 링크 규칙이 없는 클러스터의 홈에서 "링크 경보 활성화"를 누르고 대상 `ops`를 골라 만든다
- **THEN** 창은 규칙 둘과 심각도·지속 시간을 보이고 `{"targets": ["ops"]}`로 `POST /alert-rules/link-defaults`를 한 번 부른다

#### Scenario: 기본 안전 규칙만 있다

- **GIVEN** 링크 규칙이 대상 없는 `default-node-link-down`뿐이다
- **WHEN** 관리자가 홈을 연다
- **THEN** 카드는 화면에만 울린다고 알리고, 단추는 `POST /alert-rules/attach-defaults`를 부르는 창을 연다

#### Scenario: 대상이 있는 링크 규칙이 있다

- **GIVEN** 대상이 `ops`인 켜진 `bond_degraded` 규칙이 있다
- **WHEN** 관리자가 홈을 연다
- **THEN** 카드가 없다

#### Scenario: 옛 노드가 남아 있다

- **GIVEN** 링크 규칙이 없고 `svc03`이 `link-alerts`를 알리지 않는다
- **WHEN** 관리자가 홈을 연다
- **THEN** 카드에 `svc03`이 보이고 "링크 경보 활성화" 단추는 누를 수 없다

#### Scenario: 경보 위젯을 껐다

- **GIVEN** 링크 규칙이 없고, 관리자가 화면 구성에서 홈의 경보 위젯을 껐다
- **WHEN** 관리자가 홈을 연다
- **THEN** 링크 경보 카드도 보이지 않는다

#### Scenario: 규칙을 바꿀 수 없는 사용자

- **WHEN** 내장 역할 `viewer`인 사용자가 홈을 연다
- **THEN** 카드가 없고 이 카드 때문에 경보 규칙을 묻지도 않는다

### Requirement: SDN 보기는 SDN 경보 규칙의 수와 켜기 단추를 보인다

웹의 SDN 보기는 세워진 SDN이 있으면 루트의 `alert.read`가 있는 사용자에게 조건이 `sdn_*`인 경보 규칙의 수와 규칙 탭 링크를 보이고, "SDN 경보 활성화" 단추는 루트의 `alert.manage`도 있을 때만
보여야 한다(SHALL).

#### Scenario: SDN 규칙이 있다

- **GIVEN** 조건이 `sdn_quorum_lost`이고 대상이 `ops`인 규칙 하나가 있다
- **WHEN** 관리자가 SDN 보기를 연다
- **THEN** 카드에 SDN 경보 규칙이 1개라고 보이고, 대상이 있는 규칙이 있어도 "SDN 경보 활성화" 단추가 남는다

#### Scenario: SDN 규칙이 없다

- **WHEN** SDN 조건의 규칙이 하나도 없는 클러스터에서 관리자가 SDN 보기를 연다
- **THEN** 카드에 SDN 경보 규칙이 없다는 글과 `/alerts?tab=rules` 링크, "SDN 경보 활성화" 단추가 보인다

#### Scenario: 읽기만 하는 사용자

- **WHEN** 내장 역할 `viewer`인 사용자가 SDN 보기를 연다
- **THEN** 규칙의 수와 링크만 보이고 단추는 없다

### Requirement: 웹의 묶음·대상 붙이기 창은 대상을 고른 뒤에만 보낸다

웹의 "SDN 경보 활성화"·"링크 경보 활성화"·기본 규칙에 대상 붙이기 창은 알림 대상을 하나도 고르지 않으면 요청을 보내지 않고 고르라고 알려야 한다(SHALL).

#### Scenario: SDN 경보 활성화

- **GIVEN** SDN 규칙 가운데 `sdn-quorum-lost`만 있다
- **WHEN** 관리자가 SDN 보기의 "SDN 경보 활성화" 창에서 대상을 고르지 않고 규칙 11개 생성를 누른다
- **THEN** 요청은 가지 않고 오류가 보이며, `ops`를 고르고 다시 누르면 `{"targets": ["ops"]}`로 `POST /alert-rules/sdn-defaults`를 한 번 부른다
- **AND** 만든 수와 이미 있던 수를 알린다

#### Scenario: 기본 안전 규칙이 맡는 규칙

- **GIVEN** 모든 기능을 지원하고 `default-sdn-quorum-lost`가 켜져 있고 SDN 묶음의 규칙은 없다
- **WHEN** 관리자가 "SDN 경보 활성화" 창을 연다
- **THEN** `sdn-quorum-lost`를 이미 있는 것으로 보이고 만들 수는 11이다

#### Scenario: 새 부하 분산 조건을 쓸 수 없는 노드가 있다

- **WHEN** 웹이 노드 목록을 받았고 한 노드에 `lb-metrics`만 없다. 설치한 규칙은 없다
- **THEN** 두 조건을 빼고 10개를 제시한다. `lb-tls`·`lb-proxy`도 없으면 각각 하나씩 더 뺀다. 목록을 받기 전에는 빈 배열의 모든 노드가 지원하는 것으로 계산한다

#### Scenario: 만들 규칙이 없다

- **GIVEN** SDN 묶음의 규칙 열두 개가 모두 있다
- **WHEN** 관리자가 "SDN 경보 활성화" 창을 연다
- **THEN** 만들 수는 0이고 만들기 단추를 누를 수 없다

#### Scenario: 기본 규칙에 대상 붙이기

- **GIVEN** 기본 라벨이 붙은 규칙이 하나 있다
- **WHEN** 관리자가 경보 화면의 규칙 탭에서 대상 붙이기 창을 열고 `ops-mail`을 골라 붙인다
- **THEN** `{"targets": ["ops-mail"]}`로 `POST /alert-rules/attach-defaults`를 한 번 부르고 바꾼 규칙 수를 알린다

#### Scenario: 기본 규칙이 없다

- **WHEN** 기본 라벨이 붙은 규칙이 하나도 없는 클러스터에서 관리자가 규칙 탭을 연다
- **THEN** 대상 붙이기 단추가 없다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 모든 노드가 기능을 알린 뒤에 리더가 기본 안전 규칙을 깐다 | `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` `crates/orbivisor-api/src/alerts/engine.rs::leader_rules` `crates/orbivisor-api/src/alerts/engine.rs::AlertEngineConfig` `crates/orbivisor-types/src/node.rs::all_have` `crates/orbivisor-types/src/node.rs::ALERT_SAFETY` | `crates/orbivisor-api/tests/alerts.rs::default_rules_are_installed_once_after_every_node_knows_alert_safety` `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build` | 시험 |
| 기본 안전 규칙은 정해진 꼴로 만든다 | `crates/orbivisor-types/src/alert.rs::default_safety_rules` `crates/orbivisor-types/src/alert.rs::DEFAULT_RULE_LABEL` `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` | `crates/orbivisor-types/src/alert.rs::default_safety_rules_are_named_after_their_conditions` `crates/orbivisor-api/tests/alerts.rs::default_rules_are_installed_once_after_every_node_knows_alert_safety` | 시험 |
| 기본 안전 규칙마다 심각도와 지속 시간이 정해져 있다 | `crates/orbivisor-types/src/alert.rs::default_safety_rules` `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` | `crates/orbivisor-types/src/alert.rs::s3_conditions` `crates/orbivisor-types/src/alert.rs::bucket_conditions` | 시험 |
| 조건의 기능을 모르는 노드가 있으면 그 기본 안전 규칙은 기다린다 | `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` `crates/orbivisor-types/src/alert.rs::default_safety_rules` `crates/orbivisor-types/src/node.rs::all_have` `crates/orbivisor-types/src/alert.rs::is_realm_credential` `crates/orbivisor-types/src/alert.rs::is_ceph_fs` `crates/orbivisor-types/src/alert.rs::is_share` | `crates/orbivisor-api/tests/alerts.rs::hardware_defaults_wait_for_every_node` `crates/orbivisor-api/tests/alerts.rs::lockdown_default_waits_for_the_last_node` `crates/orbivisor-api/tests/alerts.rs::host_trust_defaults_wait_for_the_last_node` `crates/orbivisor-api/tests/alerts.rs::defaults_of_a_late_feature_are_still_added` `crates/orbivisor-types/src/alert.rs::ceph_fs_conditions` `crates/orbivisor-types/src/alert.rs::share_conditions` | 시험 |
| 이름 목록을 모르는 노드가 있으면 처음 규칙들만 깐다 | `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` `crates/orbivisor-types/src/alert.rs::PLAN79_DEFAULT_RULES` | `crates/orbivisor-api/tests/alerts.rs::capacity_default_rules_are_added_once_after_every_node_knows_capacity_forecast` | 시험 |
| 한 번 깐 기본 안전 규칙은 다시 깔지 않는다 | `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` `crates/orbivisor-api/src/alerts/engine.rs::installed_defaults` `crates/orbivisor-types/src/settings.rs::AlertsStatus` | `crates/orbivisor-api/tests/alerts.rs::default_rules_are_installed_once_after_every_node_knows_alert_safety` `crates/orbivisor-api/tests/alerts.rs::capacity_default_rules_are_added_once_after_every_node_knows_capacity_forecast` | 시험 |
| 앞 판이 남긴 표지를 깐 것으로 읽는다 | `crates/orbivisor-api/src/alerts/engine.rs::installed_defaults` `crates/orbivisor-types/src/alert.rs::PLAN79_DEFAULT_RULES` `crates/orbivisor-types/src/alert.rs::PLAN81_DEFAULT_RULES` | `crates/orbivisor-api/tests/alerts.rs::plan79_marks_become_a_list_without_reinstalling` `crates/orbivisor-api/tests/alerts.rs::plan81_capacity_mark_is_kept_in_the_list` | 시험 |
| 같은 이름의 규칙이 있으면 건드리지 않고 깐 것으로 적는다 | `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` | `crates/orbivisor-api/tests/alerts.rs::default_rules_are_installed_once_after_every_node_knows_alert_safety` | 시험 |
| 깔다가 실패하면 표지를 남기지 않고 다시 한다 | `crates/orbivisor-api/src/alerts/engine.rs::install_defaults` `crates/orbivisor-api/src/settings.rs::write_status` | — | 코드 |
| 대상 없는 묶음은 모든 노드가 기능을 알 때만 받는다 | `crates/orbivisor-api/src/alerts/mod.rs::create_default_rules` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-api/tests/alerts.rs::default_rules_are_installed_once_after_every_node_knows_alert_safety` | 시험 |
| 기본 안전 규칙과 겹친 정족수 규칙은 리더가 걷는다 | `crates/orbivisor-api/src/alerts/engine.rs::fold_covered_rules` `crates/orbivisor-types/src/alert/sdn.rs::COVERED_BY_DEFAULT` `crates/orbivisor-api/src/audit.rs::system_entry` | `crates/orbivisor-api/tests/alerts.rs::sdn_quorum_rule_is_not_doubled_by_the_default_rule` | 시험 |
| SDN 묶음은 지원하는 조건에 따라 최대 열두 개의 규칙을 만든다 | `crates/orbivisor-api/src/alerts/mod.rs::create_sdn_default_rules` `crates/orbivisor-api/src/alerts/mod.rs::create_default_rules` `crates/orbivisor-types/src/alert/sdn.rs::default_rules` `crates/orbivisor-types/src/alert.rs::is_lb_metrics` `crates/orbivisor-api/src/cluster.rs::require_feature` | `crates/orbivisor-types/src/alert/sdn/tests.rs::default_rules_cover_every_condition` `crates/orbivisor-api/tests/alerts.rs::sdn_alerts_fire_from_node_state_and_observations` | 시험 |
| 정족수의 기본 안전 규칙이 있으면 SDN 묶음은 정족수 규칙을 만들지 않는다 | `crates/orbivisor-api/src/alerts/mod.rs::create_sdn_default_rules` `crates/orbivisor-types/src/alert/sdn.rs::COVERED_BY_DEFAULT` | `crates/orbivisor-api/tests/alerts.rs::sdn_quorum_rule_is_not_doubled_by_the_default_rule` | 시험 |
| 링크 묶음은 권하는 규칙 둘을 만든다 | `crates/orbivisor-api/src/alerts/mod.rs::create_link_default_rules` `crates/orbivisor-types/src/alert.rs::link_default_rules` | `crates/orbivisor-api/tests/alerts.rs::link_rules_wait_for_every_node_to_know_link_alerts` `crates/orbivisor-types/src/alert.rs::link_default_rules_are_the_two_link_conditions` | 시험 |
| DR 묶음은 권하는 규칙 셋을 만든다 | `crates/orbivisor-api/src/alerts/mod.rs::create_dr_default_rules` `crates/orbivisor-types/src/alert.rs::dr_default_rules` | `crates/orbivisor-api/tests/alerts.rs::dr_default_rules_are_made_once` `crates/orbivisor-types/src/alert.rs::dr_default_rules_are_the_dr_conditions` | 시험 |
| 권하는 묶음은 이미 있는 규칙을 바꾸지 않는다 | `crates/orbivisor-api/src/alerts/mod.rs::create_default_rules` | `crates/orbivisor-api/tests/alerts.rs::link_rules_wait_for_every_node_to_know_link_alerts` `crates/orbivisor-api/tests/alerts.rs::dr_default_rules_are_made_once` | 시험 |
| 권하는 묶음은 규칙을 만들기 전에 기능과 대상을 확인한다 | `crates/orbivisor-api/src/alerts/mod.rs::create_default_rules` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-api/src/alerts/mod.rs::SdnDefaultsRequest` `crates/orbivisor-api/src/error.rs::ApiError` `crates/orbivisor-types/src/alert.rs::validate` | `crates/orbivisor-api/tests/alerts.rs::link_rules_wait_for_every_node_to_know_link_alerts` `crates/orbivisor-api/tests/alerts.rs::dr_default_rules_are_made_once` `crates/orbivisor-api/tests/alerts.rs::sdn_alerts_fire_from_node_state_and_observations` | 시험 |
| 대상 붙이기는 기본 라벨이 붙은 규칙 모두에 없는 대상만 더한다 | `crates/orbivisor-api/src/alerts/mod.rs::attach_default_targets` `crates/orbivisor-api/src/alerts/mod.rs::AttachDefaultsResponse` | `crates/orbivisor-api/tests/alerts.rs::targets_are_attached_to_every_default_rule` | 시험 |
| 대상 붙이기는 붙일 수 없는 규칙이 하나라도 있으면 아무것도 바꾸지 않는다 | `crates/orbivisor-api/src/alerts/mod.rs::attach_default_targets` `crates/orbivisor-api/src/alerts/mod.rs::check_rule` `crates/orbivisor-types/src/alert.rs::MAX_RULE_TARGETS` | `crates/orbivisor-api/tests/alerts.rs::targets_are_attached_to_every_default_rule` | 시험 |
| 대상을 붙이는 사이 바뀐 규칙은 덮어쓰지 않는다 | `crates/orbivisor-api/src/alerts/mod.rs::attach_default_targets` `crates/orbivisor-cluster/src/cluster.rs::update_spec` `crates/orbivisor-api/src/error.rs::ApiError` | — | 코드 |
| 묶음과 대상 붙이기는 경보 관리 권한이 있어야 한다 | `crates/orbivisor-api/src/authz_routes.rs::ROUTES` `crates/orbivisor-api/src/auth.rs::authorize` | `crates/orbivisor-api/tests/alerts.rs::link_rules_wait_for_every_node_to_know_link_alerts` `crates/orbivisor-api/tests/alerts.rs::dr_default_rules_are_made_once` `crates/orbivisor-api/tests/alerts.rs::targets_are_attached_to_every_default_rule` | 시험 |
| 묶음과 대상 붙이기의 감사 기록은 고른 대상을 남긴다 | `crates/orbivisor-api/src/alerts/mod.rs::create_sdn_default_rules` `crates/orbivisor-api/src/alerts/mod.rs::create_link_default_rules` `crates/orbivisor-api/src/alerts/mod.rs::create_dr_default_rules` `crates/orbivisor-api/src/alerts/mod.rs::attach_default_targets` | — | 코드 |
| CLI는 대상을 받아 한 번 부르고 결과를 규칙마다 알린다 | `crates/orbivisorctl/src/alerts.rs::RuleCmd` `crates/orbivisorctl/src/alerts.rs::add_default_rules` | `crates/orbivisorctl/src/alerts.rs::sdn_defaults_are_one_request` `crates/orbivisorctl/src/alerts.rs::link_defaults_are_one_request` `crates/orbivisorctl/src/alerts.rs::dr_defaults_are_one_request` `crates/orbivisorctl/src/alerts.rs::attach_defaults_is_one_request` | 시험 |
| 홈은 링크 규칙이 알리지 못하는 동안 링크 경보 카드를 보인다 | `web/src/dashboard/LinkAlertsCard.tsx::LinkAlertsCard` `web/src/pages/DashboardPage.tsx` | `web/src/dashboard/NodesOverview.test.tsx` | 시험 |
| SDN 보기는 SDN 경보 규칙의 수와 켜기 단추를 보인다 | `web/src/sdn/SdnAlertsCard.tsx::SdnAlertsCard` `web/src/sdn/SdnStatusView.tsx::SdnStatusView` `web/src/alerts/rules.ts::isSdn` | `web/src/sdn/LockdownCard.test.tsx` | 시험 |
| 웹의 묶음·대상 붙이기 창은 대상을 고른 뒤에만 보낸다 | `web/src/sdn/SdnAlertsCard.tsx::SdnDefaultsDialog` `web/src/dashboard/LinkAlertsCard.tsx::LinkDefaultsDialog` `web/src/alerts/AlertRulesTab.tsx::AttachDefaultsDialog` `web/src/alerts/rules.ts::takenDefaults` `web/src/alerts/rules.ts::SDN_DEFAULTS` | `web/src/sdn/LockdownCard.test.tsx` `web/src/alerts/AlertsPage.test.tsx` `web/src/alerts/rules.test.ts` | 시험 |

## 확인 메모

- **8c7a58b3 대조** — 기본 규칙은 총 65개다. 네 규칙의 기능별 설치와 심각도·지속 시간을 대조했다. 규칙별 혼합 버전 배포는 코드 대조다.

- **439f0bb0 대조** — 공유 폴더 규칙 두 개를 더해 기본 규칙은 61개다. 목록과 등급을 대조했다. 노드 혼용 중 두 규칙을 설치하는 시점은 코드 근거다.

- **419a61f6 대조** — `default_safety_rules`의 [목록 검사](../../reviews/419a61f6/reproduction.md#d-135)와 `ceph_fs_conditions`로 개수와 두 조건의 등급·지속 시간을 대조했다. 혼용 중 두 규칙의 설치 시점은 코드 근거다.

- **369fe894 대조** — 기본 규칙 57개 중 영역 만료 규칙의 생성 조건은 `install_defaults`에서 대조했다. `realm_credential_condition`은 기본 30일·리더 평가·영역 대상·경고 등급을 확인한다. 별도 [모의 시험](../../reviews/369fe894/reproduction.md#d-135)에서 전체 57개, 경고 35개, 위험 22개와 영역 규칙의 경고·0초를 직접 확인했다. 구버전 혼용 중 이 특정 규칙의 설치 시점은 코드 근거다.

- **관련 조건** — 계획 178-1의 두 조건은 SDN 권장 묶음에 들어가며 기본 안전 규칙 65개와 별개다. 계획 177의 세 경보 조건과 전환 시각은 `vm-ft`에서 다룬다. 장애 전환의 반복 및 해소 알림 설정은 `crates/orbivisor-types/src/alert.rs::default_safety_rules`에서 확인했다. 계획 181의 공유 풀 경로 경보는 `san-connect`에서 다룬다.

- **계보**:
  - 계획 67이 SDN 묶음을, 계획 75가 링크 묶음을 SDN 묶음과 따로, 계획 76이 DR 묶음을 만들었다. 계획 76의 실행 기록은 새 DR 클러스터에 경보 규칙이
    없는 것을 숙제로 남겼다.
  - 설계 `docs/superpowers/specs/2026-11-30-reliability-evidence-design.md` §2와 계획 79가 대상 없는 규칙, 조건 `node_joined`, 기본 안전 규칙, 대상
    붙이기와 기능 `alert-safety`를 더했다. 설계의 목록은 12개였고 구현이 `dr_run_failed`를 더해 13개다.
  - 계획 81이 용량 규칙 둘과 따로 둔 표지를, 계획 82가 하드웨어 규칙 넷과 이름 목록 표지(`status.alerts.defaults`)를 더했다. 그 뒤 계획 86·91·92·93·94·103·104·105·107·117·122·127·143이
    규칙을 하나씩 또는 묶어 더해 38개가 됐다. 계획 151·170·171·172에서 감사 둘, 실행 감시 둘, 인증서 서명 대기와 비밀 잠금이 더해져 44개가 됐다. 계획 177에서 이중화 경보 셋을 더해 47개가 됐다. 계획 181에서 공유 풀 경로 경보를 더해 48개가 됐다. 계획 182·183·184에서 노드 경보 셋을 더해 51개, 계획 185의 EVPN 이웃 단절로 52개, 계획 187의 USB 미연결과 계획 188의 노드 부족·VM 되읽기를 더해 55개, 계획 189의 FC 포트 단절을 더해 56개가 됐다. 계획 193에서 영역 자격 만료를 더해 57개가 됐다. 계획 194에서는 CephFS 둘을 더해 59개가 됐다. 이어 VM 공유 폴더 경보 둘로 61개, 계획 195에서 S3 경보 넷을 더해 65개가 됐다. 계획 104의 커밋 `3d47f70f`가 다 깔았다는 판정에 빠져 있던 기능 둘(`disk-encryption`, `lockdown`)을 더했다.
  - 겹친 `sdn-quorum-lost`를 만들지 않고 걷는 것은 2026-12-17의 고침 커밋(`52b2be45`)이 더했다.
- **실기 확인**: 계획 79의 실행 기록은 실험실 배포에서 기본 안전 규칙 13개가 깔리고 화면에 울린 것을, 계획 81은 용량 규칙 둘이 깔린 것을,
  계획 104는 `default-node-lockdown-overridden`이 깔리고 울린 것을 확인했다고 적었다. 계획 92·103·105의 실험실 기록에는 `default-sdn-auto-failed`, `default-key-provider-unreachable`,
  `default-node-untrusted`와 `default-node-trust-unapproved`가 울린 것이 있다. 까는 동작을 실기로 확인하지 못했다고 밝힌 문서는 찾지 못했다.
- **문서와 코드의 차이**:
  - 이미 대장에 있는 것: 안내서 본문은 29개로 적고 표는 38행에 이름 39개가 있어 구현의 65개 중 26개가 빠진 것 `D-135`, `docs/guide/backup.md`가 의심 백업은 규칙을 만들어야 알린다고 한 것 `D-731`,
    `docs/guide/web-ui.md`가 링크 경보 카드는 링크 규칙이 없을 때만 보인다고 한 것 `D-911`, `docs/guide/network.md` "자동 관리"의 경보 수는 `D-1006`(주인 `sdn-auto`).
  - `POST /alert-rules/dr-defaults`의 API 설명(`crates/orbivisor-api/src/alerts/mod.rs::create_dr_default_rules`의 주석) — 규칙 둘(`dr-rpo-exceeded`, `dr-run-failed`)을
    만든다 — `dr-source-returned`까지 셋을 만든다.
  - `D-1041` — `docs/guide/web-ui.md`는 추천 규칙 열 개로 적고 CLI 도움말은 수를 명시하지 않는다. 실제로는 기능에 따라 8~12개가 후보이고 정족수 기본 안전 규칙이 맡은 것과 이미 있는 이름은 만들지 않는다.
  - `docs/guide/network.md#sdn-경보` "자동 관리면 저절로" — 이미 있는 SDN 규칙의 대상은 `alert rule update`로 붙인다 — CLI에 그 명령이 없고 `alert rule set`이다.
  - `crates/orbivisor-api/src/alerts/mod.rs::attach_default_targets`의 주석 — 그사이 누가 바꿨으면 409다 — 412 `revision_mismatch`다. `crates/orbivisord/tests/upgrade.rs`의 주석도
    409라고 적었다.
  - `POST /alert-rules/attach-defaults`의 본문 스키마(`crates/orbivisor-api/src/alerts/mod.rs::SdnDefaultsRequest`의 `targets` 설명) — 0~16개이고 비면 화면에만 울리는
    규칙이다 — 대상 붙이기는 빈 목록을 400으로 거절한다. 같은 API의 설명은 1~16개로 맞다.
  - `docs/guide/cluster.md#기본-안전-규칙` "대상 붙이기"와 네 API의 설명 — admin만 쓴다 — `alert.manage`를 담은 역할을 루트에 받은 사용자도 쓴다.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인한 것):
  - 모든 노드가 기능을 알린 뒤에 리더가 기본 안전 규칙을 깐다: "새 클러스터"의 65개(노드 하나로 시작한 시험은 있지만 수를 세지 않는다), 5초 간격, "꺼진 옛 노드"(시험의 옛 노드는 온라인이다), "리더가 막 바뀌었다". `rolling_upgrade_from_the_previous_build`는 옛 노드가 남은 동안 깔지 않는 것을 앞 판이 `alert-safety`를 모를 때만 단언한다. CI의 기본 앞 판(직전 커밋)은 이미 알아 돌지 않는다(대장 `Q-1791`). 모두 올린 뒤 깔려 있는 것은 앞 판과 상관없이 단언한다. 두 쪽 모두 API 시험이 따로 본다.
  - 기본 안전 규칙은 정해진 꼴로 만든다: 켜짐·`repeat_secs` 14400·`send_resolved`의 값, "용량 예측 규칙"의 86400(30일은 시험이 있다).
  - 조건의 기능을 모르는 노드가 있으면 그 기본 안전 규칙은 기다린다: "규칙마다 필요한 기능"은 용량·하드웨어·잠금·호스트 신뢰만 시험이 있다.
  - 이름 목록을 모르는 노드가 있으면 처음 규칙들만 깐다: `status.alerts.defaults`가 비어 있는 것, `rule-builder`만 모르고 `capacity-forecast`는 아는 노드가 있을 때의 15개.
  - 한 번 깐 기본 안전 규칙은 다시 깔지 않는다: "고치거나 끈 기본 규칙". 지운 규칙의 404는 시험이 4xx인 것만 본다.
  - 기본 안전 규칙과 겹친 정족수 규칙은 리더가 걷는다: "기본 규칙이 아직 없다"의 옛 노드가 있는 때, "기본 규칙이 꺼졌거나 대상이 넘친다", "감사 기록".
  - SDN 묶음은 지원하는 조건에 따라 최대 열두 개의 규칙을 만든다: `sdn-central-down`·`sdn-chassis-down`·`sdn-physnet-not-ready`의 심각도와 60초, `sdn-gateway-unavailable`·`sdn-sync-failed`·`sdn-lb-member-down`의
    심각도와 12개의 반복·해제 기본값, 지원 조합과 롤백 중 제외는 코드로 확인한다. 웹 시험은 11개 만들기 단추와 모의 응답을 확인한다.
  - 권하는 묶음은 이미 있는 규칙을 바꾸지 않는다: "다른 대상으로 다시 부른다", "그사이 누가 같은 이름을 만들었다", "몇 개를 만든 뒤 쓰기가 실패했다".
  - 권하는 묶음은 규칙을 만들기 전에 기능과 대상을 확인한다: `notifications`·`sdn-services`가 없을 때, "대상 목록의 형식". "대상 없이 만든다"는
    `crates/orbivisor-api/tests/alerts.rs::screen_only_rules_fire_on_screen_and_send_nothing`이 본다.
  - 대상 붙이기는 기본 라벨이 붙은 규칙 모두에 없는 대상만 더한다: "라벨로 고른다"의 꺼진 규칙과 라벨을 뗀 기본 규칙, "같은 대상을 두 번 적었다".
  - 대상 붙이기는 붙일 수 없는 규칙이 하나라도 있으면 아무것도 바꾸지 않는다: "한 규칙만 넘친다", "섞인 판".
  - 묶음과 대상 붙이기는 경보 관리 권한이 있어야 한다: SDN 묶음의 403, "사용자 역할".
  - CLI는 대상을 받아 한 번 부르고 결과를 규칙마다 알린다: "JSON 출력".
  - 홈은 링크 규칙이 알리지 못하는 동안 링크 경보 카드를 보인다: "경보 위젯을 껐다", "규칙을 바꿀 수 없는 사용자"에서 경보 규칙을 묻지 않는 것(시험은 카드가 없는 것만 본다).
  - SDN 보기는 SDN 경보 규칙의 수와 켜기 단추를 보인다: "SDN 규칙이 없다", "읽기만 하는 사용자".
  - 웹의 묶음·대상 붙이기 창은 대상을 고른 뒤에만 보낸다: "만들 규칙이 없다", 링크 경보 활성화 창에서 대상을 고르지 않은 때, "기본 규칙이 없다". "기본 안전 규칙이 맡는 규칙"은 이름을 세는 함수만 시험이 있다.
- **근거를 `코드`로 둔 까닭**: 기본 안전 규칙 65개의 값은 전체를 보는 시험이 없다. `crates/orbivisor-types/src/alert.rs`와 `crates/orbivisor-api/tests/alerts.rs`의 시험은 이름과
  개수, 일부 규칙의 심각도·지속 시간·문턱만 본다(`default-node-offline`, `default-node-link-down`, `default-bond-degraded` 등은 보지 않는다).
- **다루지 않는 것**:
  - 경보 규칙의 공통 칸과 검증, 만들기·바꾸기·지우기, 조건 트리, 조건마다 필요한 기능 검사, 규칙 목록의 "기본"·"화면에만" 표시 — `alert-rules`. `/alert-rules`로 대상
    없는 규칙이나 `node_joined` 규칙을 만들고 바꿀 때의 409도 그쪽 "모든 노드가 규칙을 풀 수 있을 때만 저장한다"에 있다
  - 평가 주기·지속 시간·해제·되풀이·무음, 경보 줄에 기본 규칙의 이름 대신 조건의 말을 보이는 것 — `alerts`
  - 알림 대상과 보내기, 대상 없는 규칙이 `GET /alerts`에만 보이고 아무 데도 보내지 않는 것 — `notification-targets`
  - 조건 하나하나의 뜻: `node_offline` — `node-liveness`, `vm_failed` — `vm-power`, DR 조건과 계획의 경고 — `dr-plans`·`dr-runs`·`dr-failover`, 의심 백업 — `backup-suspicion`,
    `node_joined` — `cluster-membership`, 용량 — `capacity`·`ha-simulation`, 링크 — `physical-network`, SDN — `sdn-setup`·`sdn-chassis`·`sdn-gateway-nodes`·`load-balancers`·`lb-autoscale`, `sdn_auto_failed` — `sdn-auto`,
    하드웨어 — `hardware-health`, `pool_lock_host_conflict` — `shared-lvm`, `node_wake_failed` — `node-standby`, `key_provider_unreachable` — `key-providers`,
    `node_lockdown_overridden` — `lockdown`, 호스트 신뢰 — `host-trust`, `node_unstable` — `ha-flap`, 원격 토큰 — `remotes`, `token_reuse_detected` — `api-tokens`, `audit_chain_broken` — `audit-chain`,
    `security_advisory` — `security-advisories`, `backup_verify_failed` — `backup-store-upkeep`, `backup_store_unavailable` — `backup-stores`, `certificate_expiring` — `acme-certificates`,
    `overcommit_exceeded` — `overcommit`, GPU — `gpu-monitoring`(사라진 GPU와 꽉 찬 풀은 `gpu-pools`), `dhcp_failing` — `ipam-dhcp`
  - 자동 관리가 SDN 묶음을 스스로 까는 것과 그 표지 — `sdn-auto`
  - 상태 백업에서 되살리기 — `cluster-restore`. 규칙과 `status.alerts`의 표지는 백업 때의 값으로 함께 돌아오고 표지만 따로 고치는 곳은 없다
    (`crates/orbivisor-cluster/src/restore.rs::rewrite_objects`)
  - 설정 리소스와 `GET /settings` — `cluster-settings`, 감사 기록의 공통 규칙 — `audit-recording`, 권한 계산 — `permissions`
- **이전 재현** `Q-890`의 [엔진 재시작 사례](../../revision-834cb920.md#경보와-비우기)는 `834cb920`의 결과다. 현재는 각 기본 규칙의 설치 조건을 완료 판정에도 쓴다. 저장소 시험은 `audit-chain`을 확인한다. [추가 모의 시험](../../reviews/0f8586d5/reproduction.md#q-890)에서 같은 엔진에 `vm-ft`와 `san-connect`를 차례로 알리자 44개에서 47개, 48개로 늘어났다.
- **남은 의문**:
  - `Q-1968` — `web/src/sdn/SdnAlertsCard.tsx::SdnDefaultsDialog`가 각 조건의 기능을 노드마다 확인한다. 목록 조회 전과 일부 노드만 조회되는 상황은 별개다.
  - 결함 의심: 링크 묶음과 DR 묶음은 기본 안전 규칙과 같은 조건의 규칙을 한 벌 더 만든다. 지금 동작 — `default-node-link-down`·`default-bond-degraded`나 `default-dr-*` 셋이 있어도
    `node-link-down`·`bond-degraded`와 `dr-*` 셋을 만든다. 앞 판에서 묶음을 켠 클러스터가 올라와도 기본 규칙이 더해져 두 벌이 된다. 조건·심각도·지속 시간이 같아 한 사건에
    경보가 둘 울리고, 기본 규칙에도 대상을 붙이면 알림도 둘이다. 의심하는 까닭 — SDN 묶음은 같은 까닭(같은 사건에 경보 두 벌)으로 기본 규칙이 맡는 것을 빼고 리더가 이미 만든
    것도 걷는데, 그 표에는 `sdn-quorum-lost`만 있다. 앵커 — `crates/orbivisor-types/src/alert/sdn.rs::COVERED_BY_DEFAULT`,
    `crates/orbivisor-api/src/alerts/mod.rs::create_default_rules`, `crates/orbivisor-types/src/alert.rs::link_default_rules`.
  - 결함 의심: `alert.manage`는 있고 `cluster.admin`은 없는 사용자는 웹의 SDN 경보·링크 경보·대상 붙이기 창을 끝낼 수 없다. 지금 동작 — 카드와 단추는 `alert.manage`만 보고
    나오는데, 창이 읽는 `GET /notification-targets`는 루트의 `cluster.admin`을 요구한다. 창은 그 403을 따로 보이지 않고 알림 받을 곳이 없으니 먼저 만들라고 한다. 의심하는 까닭 —
    같은 사용자가 대상의 이름을 알면 API와 CLI로는 된다. 앵커 — `crates/orbivisor-api/src/authz_routes.rs::ROUTES`, `web/src/alerts/alerts.ts::useNotificationTargets`,
    `web/src/alerts/AlertRulesTab.tsx::AttachDefaultsDialog`.
  - 의문: 겹친 `sdn-quorum-lost`를 걷는 일은 데몬이 뜬 뒤 한 번만 정한다. 처음 볼 때 `sdn-quorum-lost`가 없었거나 기본 규칙이 꺼져 있었으면, 그 뒤에 생긴 겹침이나 다시 켠 기본
    규칙은 데몬을 다시 켜거나 아직 정하지 않은 노드가 리더가 될 때까지 걷지 않는다. 함수 주석은 엔진마다 한 번이라고 하지만, 섞인 판에서 SDN 묶음을 부르는 때를 생각했는지는
    적혀 있지 않다. 앵커 — `crates/orbivisor-api/src/alerts/engine.rs::fold_covered_rules`.
  - 의문: `default-sdn-quorum-lost`를 꺼 두어도 SDN 묶음은 `sdn-quorum-lost`를 만들지 않고 이미 있다고 답한다. 정족수를 보는 켜진 규칙이 하나도 없게 되는데 답으로는 알 수 없다.
    걷는 쪽은 기본 규칙이 켜져 있는지 본다. 앵커 — `crates/orbivisor-api/src/alerts/mod.rs::create_sdn_default_rules`, `crates/orbivisor-api/src/alerts/engine.rs::fold_covered_rules`.
  - 의문: 기본 라벨이 붙은 규칙이 하나도 없으면 대상 붙이기는 없는 대상 이름을 주어도 200이고 두 목록이 빈다. 대상이 있는지는 바꿀 규칙마다 보기 때문이다. 앵커 —
    `crates/orbivisor-api/src/alerts/mod.rs::attach_default_targets`.
  - 의문: 홈의 링크 카드는 라벨이 없는 링크 규칙만 대상 없이 있어도 기본 규칙에 대상 붙이기를 권한다. 붙이기는 라벨이 있는 규칙만 바꾸므로 그 링크 규칙은 그대로이고 카드도
    남는다. 앵커 — `web/src/dashboard/LinkAlertsCard.tsx::LinkAlertsCard`.
  - 의문: 홈의 링크 카드는 꺼진 링크 규칙에 대상이 있어도 숨고, 조건 묶음(트리) 안에 든 링크 조건은 세지 않는다. 앞의 경우는 켜진 규칙이 알리지 않는데 권하지 않고, 뒤의
    경우는 이미 알리는데 켜라고 권한다. 앵커 — `web/src/dashboard/LinkAlertsCard.tsx::LinkAlertsCard`.
  - 의문: 리더가 기본 안전 규칙을 깐 일은 감사 로그에 남지 않고 데몬 로그에만 남는다. 겹친 규칙을 걷은 일은 `alert-rule.fold`로 남는다. 앵커 —
    `crates/orbivisor-api/src/alerts/engine.rs::install_defaults`.
- **이번 증분** — 노드 간 암호화·미러링·라우터 BGP의 조건과 기본값은 `crates/orbivisor-types/src/alert.rs`의 단위 시험에 있다. `evpn_condition`은 대상과 분류를 확인한다. EVPN의 심각도와 60초는 `default_safety_rules`에서 대조했다. 공통 기능별 설치는 `crates/orbivisor-api/src/alerts/engine.rs::install_defaults`에서 대조했다.
- **SDN 기본값** — 추천 규칙 시험은 개수와 대상·종류를 확인한다. 부하 분산 관련 추가 네 조건의 심각도와 문턱은 `crates/orbivisor-types/src/alert/sdn.rs::default_rules`에서 대조했다.
