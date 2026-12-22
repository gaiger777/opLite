<!-- 상태: 103-1~103-5 완료, main 합침·실험실 확인(2026-12-14) — HA 노드 죽이기는 남음. 블록 풀 암호화 복사는 2026-12-23(계획 144)에 더함 -->
# Orbivisor 계획 103: VM 디스크 암호화와 키 공급자

**Goal:** VM 볼륨·vTPM을 LUKS로 암호화하고, 디스크 키(DEK)를 키 공급자(내장 builtin·외부 KMIP)의 KEK로 감싸 Raft에 둔다.
평문 키는 노드·QEMU 메모리에만. 암호화 VM도 켜기·이주·HA·스냅샷·복제·백업·복원·클론이 된다.

**설계:** `docs/superpowers/specs/2026-12-14-disk-encryption-design.md`. 로드맵: `2026-12-04-remaining-work.md` "보안 로드맵" 3번.

## 단계
순서 원칙: 키 계층(103-1) → 디스크를 실제로 암호화하는 드라이버 길(103-2) → 생애 작업들(103-3) → KMIP(103-4) → 보이기(103-5).
각 단계 끝에 `cargo build --workspace --tests --all-features`, clippy `--all-targets --all-features`, 바뀐 크레이트 시험.

| 단계 | 내용 | 시험 |
|---|---|---|
| 103-1 | 타입 `KeyProvider`(builtin·kmip)·`VolumeEncryption{provider,kek_id,wrapped,nonce,shared_from?}`·`VmSpec.encryption`(있으면 암호화 VM, vTPM DEK를 감쌈), DEK 감싸기(`ring` AES-256-GCM, 붙는 자료 = 볼륨 id·용도), builtin KEK(노드 `{state_dir}/keys/<kek_id>.key` 0600, 피어 `KekFetch`, 복구 키 `OPK1`), 노드 키 캐시(`KeyRing` — KEK·풀린 DEK, zeroize), 노드 상태 `crypto.ready_keks`, 기능 `disk-encryption`, API `/key-providers`(만들기·기본·회전·복원), 권한 `cluster.admin`(새 권한 없음), 가리기(`secret_paths`) | 감싸기 단위, API(FakeStorage: 만들기·게이트·권한·가리기·회전), 기능 목록·upgrade 섞인 판 |
| 103-2 | 비밀 넘기기(`/run/orbivisor/vm/<id>/master.key` tmpfs·VM uid·MCS 꼬리표, 디스크마다 `secret` 객체 `keyid=master0` AES-256-CBC, QMP 준비 뒤 지움), qemu-img·qemu-nbd `--object secret`(tmpfs 파일, 끝나면 지움), 암호화 볼륨 만들기(파일 qcow2 `encrypt.format=luks`, raw는 `-f luks`·블록 장치 크기 + 머리), 명령줄 blockdev `encrypt.key-secret`/`driver=luks`(사슬 층마다), QMP 핫플러그 `object-add`, swtpm `--key fd=` | cmdline 단위(평문 바이트까지 같음), storage 단위(인자), qemu-it 만들기·켜기·쓰고 읽기·파일에 평문 없음 |
| 103-3 | 암호화 VM·볼륨 만들기, 이주(받는 볼륨 같은 DEK)·HA·KEK 없는 노드 거르기(배치기), 로컬·원격 복제, 스냅샷, 링크드 클론(파일 층마다 DEK·블록 `shared_from`), 늘리기, 풀 백업 암호화 qcow2·기록 `encryption`·복원 새 DEK, 백업 저장소 기록·경고, 파일 복원 도우미 secret, `vm encrypt|decrypt` 작업, 내보내기 감사 표시, fleet 받는 쪽 새 DEK | API·작업자 시험, qemu-it 스냅샷·늘리기·풀 백업 복원·encrypt 작업 |
| 103-4 | KMIP: TTLV 부호화·Create/Activate/Get·mTLS(rustls)·여러 주소·시간 한도, 노드 시작 시 `Get`, 경보 `key_provider_unreachable` | TTLV 단위(명세 예문), 가짜 TTLV 서버로 공급자 시험 |
| 103-5 | 웹(설정 › 보안 › 키 공급자, 복구 키 한 번, VM 만들기 암호화 칸, 자물쇠 칩, 암호화/풀기 메뉴), CLI, `pnpm gen:api`, 안내서 `guide/encryption.md`, 실험실(builtin·PyKMIP) | vitest, 실험실 |

## 완료 기준
- [x] builtin 공급자 만들기·복구 키·노드 사이 KEK 나눔·회전 — 103-1
- [x] 암호화 볼륨이 모든 풀 종류에서 만들어지고 QEMU가 연다, 명령줄·파일에 평문 키 없음 — 103-2
- [x] 암호화 VM의 이주·HA·스냅샷·복제·백업/복원·클론·encrypt/decrypt — 103-3(HA는 배치 거르기까지, 노드 죽이기는 실험실 남음)
- [x] KMIP 공급자(PyKMIP) — 103-4
- [x] 웹·CLI·안내서, fmt·clippy·전체 Rust·웹·main CI·실험실 배포 — 103-5

## 실행 후 기록

### 103-1 (2026-12-14)
- builtin `kek_id`는 무작위가 아니라 KEK에서 셈한 지문(`kek-` + HMAC-SHA256(KEK, 고정 글) 앞 12바이트 16진)이다 — 복구 키로 되살린
  KEK가 공급자의 것인지 칸을 더하지 않고 본다. KMIP은 103-4에서 KMS 고유 식별자를 그대로 쓴다.
- 복구 키는 지금 KEK의 것이다: 회전하면 새 복구 키를 한 번 더 돌려주고, `restore`는 지금 `kek_id`와 맞는 복구 키만 받는다
  (400 `recovery_key_mismatch`). 옛 키 파일은 지우지 않는다.
- 만들기 본문은 `{name, kind, default?, labels?}`(kek_id는 서버가 정함), 바꾸기 `PUT /key-providers/{key}`는 `{default}`만.
  기본을 거짓으로 하기는 400(다른 것을 기본으로), 다른 공급자가 있는 동안 기본 지우기는 409 `key_provider_default`.
  kmip 만들기·회전·복원은 400.
- 보기의 감싼 DEK는 칸을 빈 값으로 두어 뺀다(`wrapped`·`nonce`는 비면 쓰지 않음 — Raft 기록은 늘 차 있음). VM 보기는
  `mask_password`가, 볼륨 목록·조회는 공통 핸들러가, watch는 VM·볼륨·키 공급자 사건을, 이력은 `secret_paths`가 가린다.
- VM 스펙의 `encryption`은 아직 본문으로 넣거나 바꾸지 못한다: `vms::prepare`가 저장된 값을 둔다(103-3에서 암호화 VM 만들기와
  함께 연다). 볼륨 만들기 본문에는 칸이 없다.
- 키 파일은 날 32바이트, `{data_dir}/keys`(드라이버 state_dir = 데이터 디렉터리). 모든 노드의 `KeyRingKeeper`가 10초마다 builtin
  공급자의 지금 KEK가 없으면 온라인 노드에게 `KekFetch`로 받고(받은 키의 id 확인), 공급자가 있으면 노드 상태
  `crypto.ready_keks`를 쓴다. `crypto.provider_errors`는 103-4(KMIP)에서.

### 103-2 (2026-12-14)
- 평문 문구는 실행 정의의 `RuntimeDisk.secrets`(볼륨·qcow2 backing 층마다)·`VmRuntimeSpec.tpm_key`에 `#[serde(skip)]`로만 있다
  (`DiskSecret` — `Debug` 가림·zeroize). reconciler·받는 마이그레이션·핫플러그가 노드 `KeyRing`(새 트레이트 `KekLookup`)으로
  풀고, 그 노드에 KEK가 없으면 `KeyUnavailable`로 켜지 않고 풀 미준비처럼 잠시 뒤 다시 본다(켤 때 피어에게 받지 않음 —
  `KeyRingKeeper`가 10초마다 받아 둔다). 연결 복제는 파일 풀에서만 backing 층 하나(기반 볼륨)의 문구를 푼다.
- 마스터 키 파일 `master.key`는 VM uid가 아니라 root 0600이다: QEMU는 root인 채 초기화하며 `-object secret,file=`을 읽고 그
  뒤 사용자를 내리므로(계획 98-5) root 소유가 svirt에 DAC override를 요구하지 않는다. 라벨은 실행 디렉터리와 함께 VM 범주.
  QMP가 붙으면 지운다.
- 실행 중 붙이기·복제 받는 QEMU의 secret은 `keyid=master0` 대신 QMP `object-add`의 `data`(raw)로 준다 — opld는 켠 뒤 마스터
  키를 버리고(다시 시작하면 없음) QMP 소켓은 opld만 닿는다(RBD 키 secret과 같은 길). 명령줄에는 늘 봉한 값만 있다.
- swtpm_setup에는 `--key`가 없어 `--keyfile-fd N --cipher aes-256-cbc`(16진 글)로, swtpm은 `--key fd=N,mode=aes-256-cbc,
  format=binary,remove=true`(날 32바이트)로 파이프를 넘긴다.
- 저장소 트레이트는 새 메서드 `create_encrypted_volume(…, key)`(기본은 지원 안 함 — 시험의 가짜 저장소는 그대로)와
  `VolumeSource.key`(convert·내보내기·VMDK·qemu-nbd 원본/대상·`write_to_nbd`가 비밀 파일로 연다)만 늘렸다. `copy_volume`·
  늘리기·스냅샷·`check_in_place`의 키는 부르는 쪽(생애 작업)과 함께 103-3에서. `qemu-img info`는 문구 없이 머리만 읽는다(실험 11.1).
- raw LUKS 장치 크기는 `qemu-img measure -O luks`(문구 객체가 있어야 함)로 셈한다. LVM-thin·ZFS·공유 LVM은 장치를 그 크기로
  만들고 `qemu-img create -f luks`로 머리를 쓴다. RBD는 있는 이미지에 만들기를 거절하므로 QEMU가 이미지를 만든다(`rbd:` 옛
  이름). 블록 풀의 `volume_info`는 아직 장치 크기(가상 + 머리)를 알린다 — 103-3.
- 비밀 파일 디렉터리는 `{run_dir}/secrets`(opld가 `set_secret_dir`로 정함, 시험은 임시 디렉터리).
- 복제 받기의 secret 채우기(`replica_receive`)·증분 겹층·플리싱 이미지·라이브 복원 겹층(로컬 임시 qcow2, 평문)·파일 복원
  도우미는 103-3.

### 103-3 (2026-12-14)
- 만들기 본문은 `spec.encryption: {}`·`{"provider": "…"}`(볼륨·VM 모두 — `VolumeEncryption.provider`·`kek_id`를 serde 기본값으로
  두고 `is_request()`로 알아본다, 서버가 정하는 칸이 있으면 400). 공급자가 없으면 400 `no_key_provider`, 기능 게이트 409.
  암호화 볼륨의 복사본(`POST /volumes {source}`)은 요청이 없어도 원본 공급자로 새 DEK. 암호화 VM의 디스크(`disks`)는 모두
  암호화 볼륨이어야 한다(400 `disk_not_encrypted` — 만들기·고치기·붙이기 공통 `prepare`). 고치기는 `encryption`을 넣거나
  빼거나 바꾸지 못하고, 스냅샷 되돌리기도 지금 VM의 `encryption`을 둔다.
- 배치: `base_fits`가 VM의 vTPM·디스크 볼륨 KEK 가운데 노드 `status.crypto.ready_keks`에 없는 것이 있으면 거른다(배치기·HA·
  마이그레이션 대상·균형 조정이 같은 길, 까닭 "does not have the key encryption key …").
- 저장소 키 넘기기: 저장소 트레이트 인자를 늘리지 않고 프로세스 단위 문구 찾기(`orbivisor_driver::VolumeKeys`, 볼륨 id → Raft 볼륨
  기록의 감싼 DEK를 노드 KEK로 — `ClusterVolumeKeys`, opld가 `add_volume_keys`로 한 번 등록, API 시험 환경은 클러스터마다)를
  둔다. 파일 풀은 내부 스냅샷·비트맵·늘리기·복사(대상 새 DEK)·가져오기(대상 암호화)·연결 복제(겹층 자기 DEK, `-u`+기반 가상
  크기)·평탄화(두 층 문구)·`volume_source.key`가 이것으로 키를 붙인다. 암호화 백업 체인 원본 문구는 task-local
  `with_source_key`. 시험은 task-local `with_volume_keys`.
- 블록 풀(LVM-thin·공유 LVM·ZFS·RBD): `volume_info`·`volume_source`는 가상 크기(장치 − LUKS 머리, 머리는 `qemu-img measure`로
  2 068 480바이트 고정), 늘리기는 장치를 머리만큼 더, 공유 LVM qcow2는 스냅샷·비트맵·늘리기에 문구. 블록 풀로의 복사·가져오기
  (복사·전체 복사 클론·풀 백업 복원·백엔드 사이 복사)는 처음에 대상이 암호화면 거절했고, 2026-12-23(계획 144)부터 대상에 LUKS
  머리를 먼저 쓰고 `convert -n --object sec1 --target-image-opts driver=luks|qcow2,…`로 LUKS를 거쳐 쓴다(`luks::Target`). `vm
  encrypt|decrypt`는 모든 풀에 같은 길(새 볼륨 만들기 + 쓰기 `qemu-nbd` + `qemu-img convert -n`)이다.
- 로컬 디스크 이주·복제 받기·fleet 받기(꺼진 채)는 볼륨 기록의 DEK로 `create_encrypted_volume`. 복제 증분 겹층은 같은 DEK로
  암호화(`-u`, raw 복제본 backing은 `luks`), 합치기는 겹층·backing 같은 문구, 받는 QEMU의 겹층 blockdev도 같은 secret.
- 원격 클러스터: fleet 예약은 이 클러스터 기본 공급자로 VM·볼륨 새 DEK(없으면 409 `no_key_provider`). vTPM이 있는 암호화 VM의
  클러스터 사이 옮기기는 409 `vtpm_encrypted`(TPM 상태가 원본 vTPM DEK로 암호화). 암호화 디스크의 풀 백업은 다른 클러스터로
  복제하지 않는다(그 KEK로만 풀림 — 저장소 백업을 쓰라는 오류).
- 클론: 파일 풀 겹층·전체 복사는 원본 공급자로 새 DEK, 블록 풀 원래 클론은 기반의 감싼 DEK 사본 + `shared_from`. 복제 VM은 새
  vTPM DEK. 평문 템플릿에서 암호화 클론을 청하는 API는 아직 없다(클론은 원본을 따른다). 템플릿·평탄화는 기록 그대로.
- 풀 백업: 같은 DEK의 암호화 qcow2 — **qemu-img는 압축과 암호화를 함께 못 해 압축하지 않는다**. 증분 대상 파일은 QEMU가 평문으로
  쓰므로 **암호화 디스크는 늘 전체 백업**(`full_reason` "the VM's disks are encrypted"). `BackupDisk.encryption` = 감싼 DEK 사본
  (`shared_from` = 원래 볼륨 id — 붙는 자료), 보기·watch에서 뺀다, 키 회전이 백업 기록(디스크 사본·`vm_spec.encryption`)도 다시
  감싼다(매니페스트 대조는 `encryption`을 빼고). 복원은 새 DEK 볼륨(한 파일도 체인으로 원본 문구), VM의 vTPM DEK는 백업한 VM
  것을 새 VM id로 다시 감싼다(TPM 상태가 그 DEK로 암호화). 암호화 백업의 라이브 복원은 거절(겹층이 평문).
- 저장소 백업: `vm_spec.encryption`이 "원래 암호화 VM" 표시. 복원은 새 DEK의 암호화 볼륨(가져오기 대상 암호화)과 다시 감싼 vTPM DEK.
  암호화하지 않은 저장소에 담으면 Task 경고·로그(막지 않음).
- 플리싱 이미지(실행 중 저장소 백업·복제·따라잡기의 옛 블록 사본)는 암호화 VM이면 tmpfs 실행 디렉터리(`{run}/vm/<id>`, 켤 때 표시
  파일 `encrypted`)에 둔다 — 임시 DEK로 암호화하기보다 단순. 크기가 메모리를 쓴다.
- 파일 복원 도우미: 풀 백업 원본 문구를 실행 마스터 키(tmpfs `master.key`, 채널이 열리면 지움)로 봉해 `-object secret`, 버리는
  덮개도 같은 문구로 암호화.
- `vm encrypt|decrypt`(`POST /vms/{key}/encrypt` `{provider?}`·`/decrypt`, `vm.config`, 202 Task `vm-encrypt`·`vm-decrypt`): 꺼짐
  409 `vm_running`, 스냅샷 409 `vm_has_snapshots`, 이미 그 상태 409 `vm_encrypted`·`vm_not_encrypted`. 새 볼륨 이름은
  `{옛}-enc`·`{옛}-plain`, 연결 복제 디스크는 평탄화 먼저, 실패하면 새 볼륨을 지운다(옛 것 그대로), 진행률은 아직 없다.
  vTPM: 암호화는 swtpm이 평문 상태를 키와 함께 읽고 다음 저장부터 암호화한다고 보았다(이 Mac에 swtpm 없음 — 103-5 실험실 확인),
  풀기는 TPM 상태가 있으면 409 `vtpm_encrypted`(TPM 초기화 뒤).
- OVF/VMDK 내보내기: 감사 설명에 "(plaintext export of encrypted VM)". `check_in_place`는 업로드가 늘 평문 볼륨이라 할 일 없음.
- LUKS 키 슬롯 PBKDF를 `iter-time=10`(ms)으로 만든다: 문구가 무작위 32바이트라 늦출 까닭이 없고, QEMU 기본(2초)이면 이미지를
  열 때마다(켜기·qemu-img) 2초씩 들었다(103-2에서 만든 볼륨은 기본값 그대로 — 열 때만 느림). 백업 파일 확인
  (`check_import_source`)은 원본 문구를 받았을 때만 암호화 이미지를 받는다.
- 시험: API `encryption`(6 — 만들기·기본 공급자·400·게이트·암호화 디스크만·KEK 없는 노드·encrypt/decrypt·스냅샷 409·권한),
  `backup_tasks`(storage-it: 암호화 풀 백업 기록·평문 없음·보기 가림·새 DEK 복원), 드라이버 storage-it 생애, 도우미 명령줄.
  실제 QEMU로 암호화 VM 켜기·플리싱·복제 받기 겹층은 이 단계에서 다시 돌리지 않았다(103-5 실험실).
### 103-4 (2026-12-14)
- KMIP: 새 모듈 `orbivisor-api/src/kmip.rs`(의존성 더하지 않음 — TTLV 부호/해독, KMIP 1.4 요청·답 머리, 묶음 하나). 동작은
  `Create`(대칭 키·AES·256·쓰임 Encrypt|Decrypt — KEK로 노드에서 AES-GCM 감싸기만 함, 이름 속성)·`Activate`·`Get`(Raw,
  Transparent의 `Key`도 읽음). 감싼 키(Key Wrapping Data)·32바이트가 아닌 키는 거절. TLS 1.2 이상 + 클라이언트 인증서(rustls
  ring), 서버는 `ca_pem`만 믿음. 주소는 앞부터 — 연결·TLS 맺기 실패만 다음 주소로(KMS가 답한 실패는 그대로), 포트 없으면 5696,
  연결·요청마다 10초. 실패 답은 상태·까닭·글을 그대로 오류에 옮긴다.
- 자격: 설정에 사용자 이름만 있다. KMIP 1.4의 Username and Password 자격은 암호가 선택이라 `username`이 있으면 암호 없이
  보낸다(mTLS가 본 인증). 암호 칸은 두지 않았다.
- 설계 §3의 "KEK id = KMIP 고유 식별자"와 달리 `kek_id`는 builtin처럼 받은 키의 지문(`Kek::id()`)이다 — `Kek::wrap`이 쓰는
  id와 같고 KMS가 엉뚱한 키를 주면 노드가 알아챈다. KMIP 고유 식별자는 스펙 `kind.kmip.keys: [{kek_id, key_id}]`(서버가 채움,
  만들기 본문에 넣으면 400, 보기에 보임)에 둔다. KMS 키 이름은 `orbivisor-<클러스터 id 앞 8자>-<공급자>-<n>` — 한 KMS를 여러
  클러스터·공급자가 써도 겹치지 않게 공급자 이름을 더했다.
- 만들기: PEM·주소 확인(400) → 이름 겹침 확인(KMS에 남는 키를 줄임, 409 `name_taken`) → Create·Activate·Get → 이 노드
  메모리에만. KMS에 닿지 않으면 502 `kms_unreachable`, KMS 거절·이상한 답은 502 `kms_error`. 복구 키는 없다(답의
  `recovery_key`가 선택 칸이 됨 — builtin만 있음). 복원은 400(그대로).
- 회전: 103-1 길을 그대로 쓰되 KMS에 새 키를 만들면 먼저 `keys`에 더해 Raft에 쓰고 다시 감싼다 — 도중에 멈춰도 새 키로 감싼
  볼륨을 노드가 KMS에서 받을 수 있다. 옛 KMIP 키는 목록에 남긴다(옛 백업 기록이 가리킬 수 있음, KMS에서 지우지 않음). 옛
  KEK가 필요하면(`key_ring::kek`) 목록에서 찾아 그때 `Get`한다.
- 노드: `KeyRing`에 메모리 전용 칸을 두었다 — kmip KEK는 파일에 쓰지 않고 노드 사이 `KekFetch`로도 주지 않는다(노드마다
  KMS에서 받음). `KeyRingKeeper`가 10초마다 지금 KEK가 없으면 `Get`(켤 때 첫 tick이 바로 돎)하고, 실패하면 다시 묻는 간격을
  10초에서 두 배씩 5분까지 늘린다(미루는 동안 마지막 오류를 그대로 알림). `crypto.provider_errors: [{provider, error}]`(비면
  쓰지 않음)는 builtin의 "어느 온라인 노드에도 없음"도 적는다.
- 경보 `key_provider_unreachable`: 리더가 노드 상태로 평가(대상 노드, 꺼진 노드는 거짓), 트리에 넣을 수 있다, 기능
  `disk-encryption`. 기본 규칙 `default-key-provider-unreachable`(critical, 1분 — 합류한 노드가 키를 받는 사이에 울리지
  않게), 모든 노드가 기능을 알 때 깐다. CLI `--condition key_provider_unreachable`, 웹은 조건 대상 표와 실패 안내 글만(나머지는
  103-5).
### 103-5 (2026-12-14)
- 웹 키 공급자는 보안 화면 안 카드가 아니라 설정 목차 "보안" 묶음의 제 화면 `/settings/key-providers`(설정 틀의 카드 하나)다 —
  목차는 제 화면만 둔다는 규칙(설정 틀). 보기는 루트 `cluster.read`(권한 종류 `key-provider`), 바꾸기·더하기는 `cluster.admin`만
  보인다. 더하기는 칸이 5개를 넘어 옆 서랍(`CreateSheet` — 종류 선택 카드·이름·기본으로·KMIP 주소/CA/인증서/키 붙여 넣기·사용자
  이름). 공급자 목록은 watch로 받지 않고 화면을 열 때·내 동작 뒤에 다시 읽는다(`VIEW_KINDS`에 넣지 않음).
- 복구 키 창은 백업 저장소의 `RecoveryKeyView`를 그대로 쓰고 선택 칸 셋(`warning`·`printTitle`·`downloadName` — `.txt` 내려받기)을
  더했다. "보관했습니다" 전에는 Esc·바깥 누름으로 닫히지 않는다. 되살리기는 붙여 넣거나 `.txt`를 불러와 `OPK1-` 줄을 쓴다.
- 기능 문은 `GET /cluster/features`가 아니라 노드 `status.features`의 `disk-encryption`(다른 화면과 같은 `clusterHas`).
- VM 만들기는 VM 빌더 하나뿐이라(폼은 고치기만) 빌더의 선 아래 "암호화" 칸(`BuilderState.encryption` — 폼 칸 `VmFormValues`에는
  넣지 않음)이 새 디스크 볼륨 요청과 VM 스펙에 `encryption`을 얹는다(요청 미리 보기·서버 미리 확인·CLI 미리 보기 `--encrypt[=P]`도).
  템플릿 배포에는 칸이 없다(클론은 원본을 따름). 붙이는 기존 평문 디스크는 브라우저가 거르지 않고 서버의 400 `disk_not_encrypted`.
- 볼륨 카드의 "암호화" 칩은 원본 복사가 아닐 때만(복사본은 원본을 따름). 자물쇠 칩은 VM 목록·VM 머리(개요 포함 모든 탭)·볼륨 목록.
- VM ⋯ 메뉴·VM 머리 ⋮의 "암호화"/"암호화 풀기"(`vm.config`, 템플릿 빼고): 켜진 VM은 막고 까닭, 확인 창은 스냅샷 수를 세어 막고
  공급자가 둘 이상이면 고르기. 노드 크립토 줄은 노드 목록 "펌웨어" 칸(격리 줄 아래 — 노드 상세에는 격리 줄이 없다).
- 오류 문구(`no_key_provider`·`key_provider_in_use`·`key_provider_default`(고정 설명)·`recovery_key_mismatch`·`kms_*`·
  `vm_encrypted`·`vm_not_encrypted`·`vtpm_encrypted`·`disk_not_encrypted`), Task 이름 `vm-encrypt|decrypt`, 감사 경로 이름
  7개(`/key-providers…`·`/vms/{key}/encrypt|decrypt` — 103-1~4에서 빠져 `describe.test`가 실패하던 것)를 더했다.
- `KeyProviderWithRecovery.provider`의 생성 타입이 utoipa 제네릭 이름 겹침으로 `GrantSpec`이 됐다 — 칸에 `#[schema(inline)]`을
  달아 바로잡음(웹의 형 변환 우회는 뺌).
- CLI: `--encrypt[=PROVIDER]`는 `=`이 있어야 값을 받는다(띄어 쓴 다음 인자를 먹지 않게). `vm encrypt VM [--provider P]
  [--no-wait]`·`vm decrypt VM [--no-wait]`(기본은 Task를 기다림). `key-provider list`의 READY는 KEK를 가진 노드 / 위트니스를 뺀 노드.
  `create kmip`은 PEM 파일을 읽어 넣고 PEM이 아니면 보내기 전에 오류. `restore --recovery-key-file`은 `OPK1-` 줄(없으면 첫 줄).
- 안 한 것: 웹 ⓘ 도움말 주제(암호화 칸·카드에 ⓘ 없음), 암호화/풀기 진행률(서버에 아직 없음), KMIP 인증서 파일 고르기(붙여 넣기만).

### 103-5 실험실 고침 (2026-12-14)
- 실험실(swtpm 0.9.0, Rocky 10 aarch64): TPM 상태가 있는 VM을 `vm encrypt`하면 다음 켜기가 `tpm-emulator: TPM result for
  CMD_INIT: 0x101`로 실패했다(swtpm 로그 `SWTPM_NVRAM_GetDecryptedData rc = 40`). swtpm은 `--key`를 주면 평문 상태를 읽지 못한다 —
  "평문을 읽고 다음 저장부터 암호화"라는 103-3의 가정이 틀렸다.
- 고침: 드라이버 `tpm::convert_state`(Hypervisor `convert_tpm_state`)가 옛 키의 swtpm에서 `swtpm_ioctl -i` 뒤 `--save permanent`로
  블롭을 꺼내고, 새 키의 swtpm에 `-i` 전에 `--load permanent`, `-s`로 새 `tpm2-00.permall`을 쓴다. 키는 fd(`--key fd=N`), 블롭은
  `{run}/tpm-convert-{id}`(tmpfs, 0700)에만 두고 지운다. 새 파일은 곁 디렉터리 `tpm.convert`에 쓴 뒤 옛 파일의 주인·SELinux 라벨·
  0600으로 맞춰 rename(실패하면 옛 파일 그대로). `swtpm_ioctl`은 `swtpm`과 같은 디렉터리(설정 칸 없음).
- Task: TPM 상태(`tpm_sha256`)가 있으면 디스크를 옮기기 전에 `current_tpm`으로 이 노드에 맞추고(`tpm_node`·사본에서 해시 확인하며
  받기), 바꿔 끼우기 직전에 이 노드의 KEK로 DEK를 풀어 바꾼다. 스펙 쓰기가 실패하면 거꾸로 되돌린다. 끝나면 `tpm_sha256` = 새 해시,
  `tpm_node` = 이 노드, `firmware_copies` 비움(옛 키 사본 — reconciler가 새로 밀어 둔다). 풀기의 409 `vtpm_encrypted` 거절을 뺐다
  (`vtpm_encrypted`는 fleet에만 남음). 다른 노드에 남은 옛 키 파일은 해시가 달라 쓰이지 않는다(지우지는 않음).
- 시험: 드라이버 인자 시험, 진짜 swtpm 시험(`swtpm`·`swtpm_setup`·`swtpm_ioctl`이 PATH에 없으면 건너뜀 — 이 Mac은 건너뜀), API
  `encryption`의 TPM 상태 있는 VM 암호화/풀기(해시·`tpm_node`·사본 비움·Mock 호출).

### 실험실 (2026-12-14, svc01·svc02 Rocky 10 aarch64 TCG, QEMU 10.1, swtpm 0.9.0)
- main e714c8ef 배포. 두 노드 기능 `disk-encryption`. builtin `local` 만들기 → 복구 키 한 번, 10초 안에 두 노드 `ready_keks`.
- 암호화 VM `e103`(공유 LVM/iSCSI raw 1 GiB + 로컬 qcow2 1 GiB, UEFI, vTPM): 켜짐. 명령줄 `secret id=master0,file=…/master.key`,
  디스크마다 `data=<봉함>,keyid=master0,iv=…`, raw는 `driver=luks`, qcow2는 `encrypt.format=luks`. 켠 뒤 `master.key` 없음,
  swtpm `--key fd=…`. LV 머리 `LUKS`, LV 크기 1 GiB + 4 MiB(익스텐트 올림).
- 라이브 이주 svc01 → svc02(로컬 디스크 미러 포함) 성공 — 받는 쪽 qcow2 `encrypted: yes`, master.key 지움.
- 스냅샷·켜진 VM 풀 백업은 raw 공유 LVM 디스크 탓에 거절(암호화와 무관한 기존 제약). 끈 뒤 풀 백업 → `disk0/1.qcow2` 둘 다
  `encrypted: yes`, TPM 사본 암호문, 기록에 감싼 DEK 사본. 복원(새 DEK) → 암호화 VM `e103r` 켜짐(vTPM 포함).
- **찾은 것 1 — `vm encrypt` 뒤 vTPM 켜기 실패**(CMD_INIT 0x101): swtpm은 평문 상태를 키와 함께 읽지 못한다. 저장·불러오기로 바꾸게
  고침(fix/p103-tpm-convert, 위 "실험실 고침"). 재배포 뒤 TPM 있는 `t103`: 켜기 → 끄기 → encrypt → 켜기 → 끄기 → decrypt → 켜기 모두 통과
  (TPM 해시가 바뀔 때마다 VM이 뜸).
- **찾은 것 2 — PyKMIP 손잡기 실패**: PyKMIP `TLS1.2` 묶음은 RSA 서버 인증서에 CBC만 내놓고 rustls는 AEAD만 → `HandshakeFailure`.
  서버 인증서를 ECDSA P-256으로 바꾸니 붙음(안내서에 적음 — 코드 변경 없음).
- KMIP 공급자 `kms`(PyKMIP 0.11, 192.168.0.181:5696): KMS 키 id 2, `kek_id` 일치, 보기에 클라이언트 키 없음, 두 노드가 메모리로 받음
  (키 디렉터리에 파일 없음). KMIP 암호화 VM `k103` 켜짐. KMS 멈추고 svc02 opld 재시작 → `provider_errors`(Connection refused),
  경보 `default-key-provider-unreachable` critical(svc02), svc02로 이주 409 `no_capacity`(KEK 없음). KMS 다시 켜니 90초 안에 받음 → 이주 성공.
- 회전 `local` → 11개 다시 감쌈(볼륨·VM·백업 기록), 새 KEK가 두 노드에, `e103r` 끄고 켜기 정상. 복구 키 복원 200, 틀린 키 400, 쓰는
  공급자 지우기 409(쓰는 목록).
- 확인 못 함: HA(노드 죽이기 — 펜싱 위험, 배치 거르기는 이주 거절로 확인), 블록 풀 암호화 볼륨 만들기 중 ZFS·RBD(실험실에 없음, 공유
  LVM만), 웹 화면 실물(vitest만). 시험 VM·볼륨·백업·`kms` 공급자 지움, PyKMIP 멈춤(인증서는 svc01 `~/kmip`).

