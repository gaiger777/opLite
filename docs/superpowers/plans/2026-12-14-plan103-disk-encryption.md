<!-- 상태: 설계·계획 작성(2026-12-14), 103-1부터 -->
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
- [ ] builtin 공급자 만들기·복구 키·노드 사이 KEK 나눔·회전 — 103-1
- [ ] 암호화 볼륨이 모든 풀 종류에서 만들어지고 QEMU가 연다, 명령줄·파일에 평문 키 없음 — 103-2
- [ ] 암호화 VM의 이주·HA·스냅샷·복제·백업/복원·클론·encrypt/decrypt — 103-3
- [ ] KMIP 공급자(PyKMIP) — 103-4
- [ ] 웹·CLI·안내서, fmt·clippy·전체 Rust·웹·main CI·실험실 배포 — 103-5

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
