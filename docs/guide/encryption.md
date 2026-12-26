# 디스크 암호화

VM 디스크와 vTPM 상태를 LUKS로 암호화하고, 디스크 키를 **키 공급자**의 키로 감싸 둔다(계획 103). 암호화 VM도 켜기·라이브
마이그레이션·HA·스냅샷·복제·백업·복원·클론이 그대로 된다. 처음 보는 사람은 [README](../../README.md)의 빠른 시작부터. 설계는
[디스크 암호화 설계](../superpowers/specs/2026-12-14-disk-encryption-design.md).

- [무엇을 막고 무엇을 막지 않나](#무엇을-막고-무엇을-막지-않나)
- [키 계층](#키-계층)
- [키 공급자: 내장과 KMIP](#키-공급자-내장과-kmip)
- [복구 키](#복구-키)
- [KMIP 설정 예(PyKMIP)](#kmip-설정-예pykmip)
- [암호화 VM·볼륨 만들기](#암호화-vm볼륨-만들기)
- [있는 VM 암호화·풀기](#있는-vm-암호화풀기)
- [되는 것과 안 되는 것](#되는-것과-안-되는-것)
- [백업과 복원](#백업과-복원)
- [키 바꾸기(회전)](#키-바꾸기회전)
- [노드 준비와 경보](#노드-준비와-경보)
- [CLI·API 요약](#cliapi-요약)
- [웹](#웹)

```bash
orbivisorctl key-provider create builtin local      # 복구 키를 한 번 보인다 — 지금 클러스터 밖에 보관
orbivisorctl volume create web-disk0 --pool nfs --size 20G --encrypt
orbivisorctl vm create web --disk web-disk0 --nic lan --encrypt
orbivisorctl vm encrypt db                          # 꺼진 VM을 암호화(디스크마다 새 볼륨으로 복사)
orbivisorctl key-provider list                      # NAME KIND DEFAULT KEK READY(KEK를 가진 노드 수)
```

## 무엇을 막고 무엇을 막지 않나

- **막는다**: 저장 매체를 가져간 사람이 VM 데이터를 읽기 — 떼어 간 노드 디스크, NFS 공유·SAN LUN·Ceph 풀, 풀 백업 파일,
  Raft DB 사본. 볼륨 파일·장치에는 LUKS 암호문만 있고, 디스크 키(DEK)는 감싼 꼴로만 Raft에 있다.
- **막지 않는다**: 켜진 노드의 root(QEMU 메모리에 풀린 키가 있다 — 기밀 VM은 보안 로드맵 6번), 게스트 안의 공격, 웹·API의
  권한을 가진 사람(평문 OVF 내보내기는 `vm.export` 권한으로 된다 — 감사 로그에 "plaintext export of encrypted VM").
- **내장 공급자의 한계**: 내장 공급자의 KEK는 각 노드의 `{data_dir}/keys/<kek_id>.key`(0600 root)에 있다. TPM 2.0이 있는 노드는 이 파일을
  [TPM으로 봉인](cluster.md#tpm-봉인)한다(다른 노드도 그 KEK를 가졌을 때). TPM이 없는 노드의 디스크 **하나를 통째로** 가져가면 KEK와 감싼
  DEK(Raft DB)가 함께 있어 풀 수 있다. 그런 노드까지 지키려면 KMIP 공급자(KEK는 노드 메모리에만)를 쓴다.
- ISO·도구 CD는 평문이다(읽기 전용 매체). 노드 OS·Raft DB 자체는 암호화하지 않는다.

## 키 계층

- **DEK**(데이터 키): 볼륨마다 무작위 32바이트. qcow2 볼륨(파일 풀·공유 LVM qcow2)은 qcow2 안의 LUKS, raw 볼륨(LVM-thin·ZFS·
  RBD·공유 LVM raw)은 QEMU `luks` 형식으로 쓴다 — 모든 풀 종류가 된다. 블록 장치는 LUKS 머리만큼(약 2 MiB) 더 크다.
- **KEK**(키 암호화 키): 키 공급자가 가진 AES-256 키. DEK는 KEK로 AES-256-GCM 감싸 볼륨 스펙에 둔다(보기·watch·이력·감사에서는
  뺀다). 암호화 VM은 vTPM 상태용 DEK도 VM 스펙에 감싸 둔다.
- 평문 DEK는 노드와 QEMU 메모리에만 있다. QEMU 명령줄에는 켤 때마다 만드는 실행 마스터 키(tmpfs, QMP가 붙으면 지움)로 봉한
  값만 있다.

## 키 공급자: 내장과 KMIP

공급자는 여럿 둘 수 있고 하나가 **기본**이다(첫 공급자는 늘 기본). 암호화를 청하며 공급자를 말하지 않으면 기본을 쓴다.
보기는 루트 `cluster.read`, 만들기·기본 바꾸기·회전·복원·지우기는 `cluster.admin`이고 모두 감사 로그에 남는다. 모든 노드가
기능 `disk-encryption`을 알 때만 만들 수 있다(409 `cluster_upgrading`).

| | 내장(builtin) | KMIP |
|---|---|---|
| KEK가 있는 곳 | 각 노드의 키 파일(Raft에는 없음), 노드 사이는 피어 gRPC(mTLS)로 나눔 | 외부 KMS. 노드는 켤 때와 처음 필요할 때 받아 메모리에만 둔다 |
| 백업 | 종이 복구 키(`OPK1-…`, 만들 때·회전할 때 한 번) | KMS가 백업(복구 키 없음) |
| 새 노드 | 합류 뒤 10초 안에 다른 노드에게 받는다 | KMS에서 받는다 |
| 노드 디스크 도난 | 못 막음(위 한계) | 막음 |

```bash
orbivisorctl key-provider create builtin local
orbivisorctl key-provider create kmip kms --address kms1.lab:5696 --address kms2.lab \
  --ca kms-ca.pem --cert orbivisor.crt --key orbivisor.key [--username orbivisor] [--default]
orbivisorctl key-provider default kms               # 기본을 바꾼다
orbivisorctl key-provider delete kms                # 쓰는 볼륨·VM이 있으면 409 key_provider_in_use(목록과 함께)
```

- KMIP는 1.4 이상의 `Create`(AES-256)·`Activate`·`Get`만 쓴다. 주소는 앞부터 시도하고(연결·TLS가 안 될 때만 다음으로), 포트를
  빼면 5696, 요청마다 10초 한도. TLS 1.2 이상 + 클라이언트 인증서이고, 서버는 준 CA로만 믿는다. 사용자 이름은 암호 없이 보낸다.
- KMS 키 이름은 `orbivisor-<클러스터 id 앞 8자>-<공급자>-<n>`이다. KMS에 닿지 않으면 502 `kms_unreachable`, KMS가 거절하면 502
  `kms_error`.
- 공급자를 지워도 노드의 키 파일과 KMS의 키는 남긴다(옛 백업이 가리킬 수 있다 — 필요 없으면 사람이 지운다). 기본 공급자는
  다른 공급자가 있는 동안 지울 수 없다(먼저 다른 것을 기본으로).

## 복구 키

내장 공급자를 만들거나 키를 바꾸면 **복구 키**(`OPK1-…`, 백업 저장소와 같은 꼴)를 **한 번만** 보인다. 다시 볼 수 없다.

- 웹은 복사·인쇄·`.txt` 내려받기를 주고 "보관했습니다"를 고르기 전에는 창이 닫히지 않는다. CLI는 `recovery key: …`를 찍는다.
- 클러스터와 떨어진 곳(금고·비밀 관리 도구)에 둔다. 복구 키가 있으면 KEK를 되살릴 수 있으므로 그만큼 지킨다.
- **언제 쓰나**: 모든 노드가 KEK를 잃었을 때만(예: 모든 노드를 다시 설치). 한 노드라도 KEK가 있으면 다른 노드는 거기서 받는다.

```bash
orbivisorctl key-provider restore local --recovery-key-file local-recovery-key.txt
# key provider local: key restored on this node — 다른 노드는 이 노드에게서 받는다
```

복구 키는 **지금** KEK의 것이다. 키를 바꾸면 새 복구 키를 다시 보관해야 하고, 옛 복구 키로는 지금 KEK를 되살리지 못한다(400
`recovery_key_mismatch`).

## KMIP 설정 예(PyKMIP)

KMIP 1.4를 말하는 KMS면 된다(Thales CipherTrust, Entrust KeyControl, Fortanix, HashiCorp Vault Enterprise KMIP, PyKMIP 등).
실험실은 PyKMIP 서버로 확인한다.

TLS는 1.2 이상의 AEAD(AES-GCM·ChaCha20) ECDHE 묶음만 쓴다(CBC 묶음 없음). PyKMIP `auth_suite=TLS1.2`는 RSA 서버 인증서에
CBC 묶음만 내놓아 손잡기가 실패하므로(실험실에서 `HandshakeFailure` 확인) **서버 인증서는 ECDSA**로 만든다(아래 P-256).

```bash
# CA·서버·클라이언트 인증서(예 — 운영에서는 조직의 CA를 쓴다)
openssl req -x509 -newkey rsa:3072 -nodes -days 3650 -subj /CN=kmip-ca -keyout ca.key -out ca.pem
openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -subj /CN=kms.lab -addext subjectAltName=DNS:kms.lab \
  -keyout server.key -out server.csr
openssl x509 -req -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 825 \
  -copy_extensions copy -out server.crt
openssl req -newkey rsa:3072 -nodes -subj /CN=orbivisor -keyout orbivisor.key -out orbivisor.csr
openssl x509 -req -in orbivisor.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 825 \
  -extfile <(echo extendedKeyUsage=clientAuth) -out orbivisor.crt
```

```ini
# /etc/pykmip/server.conf
[server]
hostname=0.0.0.0
port=5696
certificate_path=/etc/pykmip/server.crt
key_path=/etc/pykmip/server.key
ca_path=/etc/pykmip/ca.pem
auth_suite=TLS1.2
enable_tls_client_auth=True
database_path=/var/lib/pykmip/pykmip.db
policy_path=/etc/pykmip/policies
logging_level=INFO
```

```bash
pykmip-server -f /etc/pykmip/server.conf &          # 모든 노드가 5696에 닿아야 한다
orbivisorctl key-provider create kmip kms --address kms.lab:5696 --ca ca.pem --cert orbivisor.crt --key orbivisor.key
orbivisorctl key-provider list                      # READY가 모든 노드(예: 2/2)가 되면 준비 끝
```

클라이언트 키는 Raft에만 있고 보기·watch·이력·감사에서 뺀다. 인증서를 바꾸려면 지금은 새 공급자를 만들고 VM을 그쪽으로
옮겨야 한다(`vm decrypt` 뒤 `vm encrypt --provider`).

## 암호화 VM·볼륨 만들기

암호화 VM은 모든 디스크와 vTPM이 암호화다. 암호화 VM의 디스크는 모두 암호화 볼륨이어야 한다(400 `disk_not_encrypted` — 만들기·
고치기·붙이기 공통). 평문 VM은 암호화 볼륨을 붙여도 된다.

```bash
orbivisorctl volume create web-disk0 --pool nfs --size 20G --encrypt          # 기본 공급자
orbivisorctl volume create web-disk1 --pool thin --size 50G --encrypt=kms     # 그 공급자
orbivisorctl vm create web --disk web-disk0 --disk web-disk1 --nic lan --encrypt
```

- API: `POST /volumes`·`POST /vms`의 `spec.encryption`에 `{}`(기본 공급자) 또는 `{"provider": "kms"}`. 공급자가 없으면 400
  `no_key_provider`. 고치기(`PUT /vms/{key}`)는 `encryption`을 넣거나 빼거나 바꾸지 못한다 — `vm encrypt|decrypt`를 쓴다.
- 암호화 볼륨의 복사본(`volume create --from-volume`)은 요청하지 않아도 원본 공급자로 새 DEK다.
- 웹 VM 만들기의 "암호화" 칸, 볼륨 카드의 "암호화" 칩이 같은 요청을 보낸다(아래 [웹](#웹)).

## 있는 VM 암호화·풀기

```bash
orbivisorctl vm encrypt db [--provider kms] [--no-wait]   # Task vm-encrypt
orbivisorctl vm decrypt db [--no-wait]                    # Task vm-decrypt
```

- **꺼진 VM만**(409 `vm_running`). **스냅샷이 있으면 먼저 지운다**(409 `vm_has_snapshots` — VMware와 같다). 이미 그 상태면 409
  `vm_encrypted`·`vm_not_encrypted`.
- 디스크마다 같은 풀에 새 볼륨(`{옛 이름}-enc`·`{옛 이름}-plain`)을 만들어 복사하고 바꿔 끼운 뒤 옛 볼륨을 지운다. 복사하는 동안
  풀에 디스크 하나만큼 자리가 더 있어야 한다. 실패하면 새 볼륨을 지우고 옛 볼륨은 그대로다. 연결 복제 디스크는 먼저 평탄화한다.
  진행률은 아직 없다.
- vTPM: TPM 상태가 있으면 Task가 그 상태를 옛 키에서 새 키로 바꿔 쓴다(암호화는 평문 → 새 vTPM DEK, 풀기는 DEK → 평문 — swtpm은
  키가 바뀐 상태를 읽지 못해 영구 상태를 꺼내 새 키의 swtpm에 넣는다). 상태가 다른 노드(`tpm_node`)에 있으면 먼저 받아 오고, 바꾼 뒤
  Task를 돈 노드가 TPM 노드가 되며 기록된 해시(`tpm_sha256`)가 새 파일의 것으로 바뀐다. 옛 키의 펌웨어 사본은 쓰지 않고 새로 밀어
  둔다 — 다만 다른 노드에 남은 옛 사본 파일(암호화 전이면 평문)은 지금은 지우지 않는다(쓰이지는 않음). 한 번도 켜지 않은 VM(TPM 상태 없음)은 바꿀 것이 없다. 키는 fd로만 넘기고, 꺼낸 평문 블롭은 tmpfs 실행 디렉터리에만 두고
  지운다.

## 되는 것과 안 되는 것

| 동작 | 암호화 VM·볼륨에서 |
|---|---|
| 켜기·라이브 마이그레이션·HA·로컬 디스크 마이그레이션 | 된다. 받는 노드가 스스로 DEK를 푼다. 배치기·HA·최적 배치는 KEK가 없는 노드를 거른다 |
| 스냅샷(메모리 포함)·되돌리기·볼륨 늘리기 | 된다(qcow2 내부 스냅샷은 암호화된 이미지 안, 블록 풀은 장치 스냅샷) |
| 로컬 디스크 복제(HA·DR 안 클러스터) | 된다. 받는 쪽 볼륨이 같은 DEK |
| 클론·템플릿 배포 | 된다. 파일 풀은 원본 공급자로 새 DEK, 블록 풀 원래 클론은 바탕 볼륨의 키를 함께 쓴다(`shared_from`). 평문 템플릿에서 암호화 클론을 청하는 길은 아직 없다(클론은 원본을 따른다) |
| 블록 풀로 복사·가져오기 | 된다(2026-12-23부터 — 전에는 거절). LVM-thin·공유 LVM·ZFS·RBD를 대상으로 하는 복사·전체 복사 클론·풀 백업 복원·백엔드 사이 복사는 대상 볼륨에 LUKS 머리를 먼저 쓰고 `qemu-img convert`가 LUKS를 거쳐 써서 장치에 평문이 닿지 않는다. 대상은 0으로 읽히지 않아 빈 곳도 써서(암호문) 평문 대상보다 오래 걸리고 thin 풀이면 공간을 다 쓴다 |
| 다른 풀로 옮기기(`volume move`) | 된다(2026-12-23부터 — 전에는 409 `volume_encrypted`). 켜진 디스크는 같은 DEK로 LUKS 머리를 쓴 새 볼륨을 QEMU가 그 문구로 열어 미러하고, 꺼진 디스크는 위 복사와 같다. 볼륨 id와 감싼 DEK는 그대로, 원본 사본은 원본 풀 정책대로 지운다. 모든 노드가 `encrypted-disk-move`를 알 때만(섞인 판 409 `cluster_upgrading`) |
| 다른 클러스터로 옮기기(fleet) | 받는 클러스터의 기본 공급자로 새 DEK(없으면 409 `no_key_provider`). **vTPM이 있는 암호화 VM은 안 된다**(409 `vtpm_encrypted`) |
| OVF/VMDK 내보내기 | 평문을 만든다(`vm.export`, 감사 로그에 표시) |
| 실행 중 저장소 백업·복제의 옛 블록 사본 | 노드 tmpfs(메모리)에 둔다 — 디스크에 평문을 쓰지 않는 대신 메모리를 쓴다 |

## 백업과 복원

- **풀 백업**(백업 풀): 같은 DEK의 암호화 qcow2로 쓴다. qemu-img가 압축과 암호화를 함께 하지 못해 **압축하지 않고**, 증분 대상
  파일은 QEMU가 평문으로 쓰므로 **늘 전체 백업**이다(`full_reason` "the VM's disks are encrypted"). 백업 기록에 감싼 DEK 사본이
  있어 VM을 지워도 복원할 수 있다. 복원은 새 DEK 볼륨(대상은 파일 풀)이다.
- **암호화 백업의 라이브 복원은 안 된다**(겹층이 평문이 되므로) — 보통 복원을 쓴다.
- 암호화 디스크의 풀 백업은 다른 클러스터로 복제하지 않는다(그 KEK로만 풀린다 — 백업 저장소 백업을 쓴다).
- **백업 저장소 백업**: 저장소가 청크를 암호화한다(QEMU가 푼 평문을 읽는다). 기록에 "원래 암호화 VM"이 남고 복원은 새 DEK의
  암호화 VM이다. **암호화하지 않은 저장소에 암호화 VM을 담으면 Task 경고**(막지는 않는다).
- 파일 단위 복원은 풀 백업 원본에도 된다(도우미 VM에 키를 봉해 넘긴다).

## 키 바꾸기(회전)

```bash
orbivisorctl key-provider rotate local
# key provider local: new kek kek-…, re-wrapped 12 keys
# recovery key: OPK1-…   ← 새 복구 키, 지금 보관
```

새 KEK를 만들고 이 공급자를 쓰는 모든 볼륨·VM·**백업 기록**의 DEK를 다시 감싼다. 디스크 데이터는 다시 쓰지 않는다(DEK 자체 바꾸기는
범위 밖). 옛 키 파일·옛 KMS 키는 남긴다. KMIP는 KMS에 새 키를 만들어 먼저 목록에 더한 뒤 다시 감싼다(도중에 멈춰도 노드가 새
키를 받는다). 웹: 설정 › 키 공급자 › 행 메뉴 "키 바꾸기".

## 노드 준비와 경보

- 노드 상태 `crypto.ready_keks`(가진 KEK)와 `crypto.provider_errors`(받지 못한 공급자와 까닭). 웹 노드 목록 "펌웨어" 칸의
  "디스크 키: n개 준비"와 빨간 까닭 줄, 설정 › 키 공급자의 "노드 n개 가운데 m개 준비"가 이것이다.
- 노드마다 10초마다 지금 KEK를 확인한다. 내장은 다른 온라인 노드에게 받고, KMIP는 KMS에 묻는다 — KMS가 실패하면 묻는 간격을
  10초에서 두 배씩 5분까지 늘린다.
- KMS에 닿지 않아도 메모리에 KEK가 있는 노드는 계속 일한다(재시작 전까지). 없는 노드에서는 암호화 VM을 켜지 못하고 배치기가 거른다.
- 경보 `key_provider_unreachable`(KMIP에 닿지 않음·어느 노드에도 KEK 없음). 기본 규칙 `default-key-provider-unreachable`
  (critical, 1분)은 모든 노드가 기능을 알 때 깔린다.

## CLI·API 요약

| CLI | API |
|---|---|
| `key-provider list`·`show NAME` | `GET /key-providers`·`/key-providers/{key}` |
| `key-provider create builtin NAME [--default]` | `POST /key-providers` `{name, kind: {builtin: {}}}` → `recovery_key` 한 번 |
| `key-provider create kmip NAME --address … --ca F --cert F --key F [--username U]` | `POST /key-providers` `{name, kind: {kmip: {addresses, ca_pem, client_cert_pem, client_key, username?}}}` |
| `key-provider default NAME` | `PUT /key-providers/{key}` `{default: true}` |
| `key-provider rotate NAME` | `POST /key-providers/{key}/rotate` → `rewrapped`, `recovery_key`(내장) |
| `key-provider restore NAME --recovery-key-file F` | `POST /key-providers/restore` `{name, recovery_key}` |
| `key-provider delete NAME` | `DELETE /key-providers/{key}` |
| `volume create … --encrypt[=P]`·`vm create … --encrypt[=P]` | `spec.encryption: {}`·`{provider}` |
| `vm encrypt VM [--provider P]`·`vm decrypt VM` | `POST /vms/{key}/encrypt` `{provider?}`·`/decrypt` (202 Task) |

## 웹

- **설정 › 보안 › 키 공급자**: 공급자 목록(종류·기본 배지·KEK·노드마다 준비와 까닭), "키 공급자 더하기" 서랍(내장·KMIP — 주소·
  서버 CA·클라이언트 인증서·키·사용자 이름), 복구 키 창(복사·인쇄·`.txt` 내려받기, "보관했습니다"), 행 메뉴(기본으로·키 바꾸기·
  복구 키로 되살리기·지우기 — 지우기가 거절되면 쓰는 볼륨·VM을 보인다). 바꾸기는 admin만, 보기는 `cluster.read`.
- **VM 만들기**: 구성도 선 아래 "암호화" 칸 — 켜면 기본 공급자를 미리 고르고, 새 디스크는 암호화 볼륨으로 만든다. 노드가 기능을
  모르거나 공급자가 없으면 칸을 막고 까닭을 보인다. 템플릿 배포에는 없다(원본을 따른다).
- **볼륨 만들기 카드**: "암호화" 칩(평문·공급자). 원본에서 복사하면 원본을 따른다.
- **자물쇠 칩**: VM 목록·VM 머리(모든 탭)·볼륨 목록에 "암호화"(풍선에 공급자).
- **꺼진 VM 메뉴**(목록 ⋯·VM 머리 ⋮): "암호화"/"암호화 풀기" — 디스크마다 복사한다는 것과 스냅샷을 먼저 지워야 한다는 것을
  알리고, 켜진 VM은 막는다. 서버의 거절(예: `vtpm_encrypted`)은 창에 그대로 보인다.
