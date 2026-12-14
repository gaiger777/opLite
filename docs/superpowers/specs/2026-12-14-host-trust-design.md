# 계획 105 설계: 호스트 신뢰 — 측정 부팅·TPM 원격 증명·IMA·서명 체인

상태: 설계(2026-12-14). 보안 로드맵 5번(`../plans/2026-12-04-remaining-work.md`).
주인 지침 "추천방식으로 끝까지 진행" — 물음은 권고안으로 정했다(§9).

## 1. 지금과 목표
- 지금: 노드가 무엇으로 부팅했는지 클러스터는 모른다. 계획 104 보안 사실은 `secure_boot`(펌웨어 변수)만 본다 — 노드 root가 된 공격자는
  커널·부트 로더·orbivisord를 바꾸고도 "정상"으로 보인다. 새 노드는 합류 토큰만 있으면 VM을 받는다.
- 목표(VMware vSphere Trust Authority·Keylime 수준의 첫 판):
  1. **측정 부팅 증명**: 노드의 TPM이 서명한 PCR 값(quote)을 리더가 검증하고, 관리자가 승인한 값과 견준다. 결과는 노드마다
     `trusted`·`untrusted`·`unapproved`·`unavailable`·`unknown`.
  2. **신뢰 정책**: 클러스터 설정 `host_trust.mode` — `off`(기본)·`audit`(경보·점검만)·`enforce`(신뢰되지 않은 노드는 VM을 새로
     받지 않는다 — 배치·옮기기·HA 되살리기·fleet 받기 대상에서 빠짐). 새 노드는 승인 전까지 `unapproved`라 enforce에서 VM을 받지 않는다
     ("합류·VM 받기 조건").
  3. **커널 무결성 사실**: TPM 유무·판, 측정 부팅 이벤트 로그, IMA 모드(측정·평가 강제), 커널 lockdown, 모듈 서명 강제를 노드가 읽어
     보안 기준 점검에 넣는다.
  4. **서명 체인**: 설치 ISO가 Secure Boot를 켠 펌웨어(Microsoft 키)에서 부팅됨을 CI가 확인하고, 패키지 저장소 서명·IMA 서명 정책
     설정법을 안내서에 적는다.
- 막는 것: 부트 로더·커널·펌웨어·Secure Boot 정책을 바꾸고 다시 켠 노드(PCR 0~7이 바뀜), TPM 없이 흉내 낸 노드(승인한 AK로 서명 못 함),
  옛 quote 되풀이(리더 난수). 막지 않는 것(첫 판 한계, §8): 켜진 채 root가 된 공격자의 실행 중 변조(IMA 런타임 허용 목록 검증은 다음),
  승인 순간 이미 변조된 노드(TOFU), EK 인증서 체인 검증, 물리 TPM 공격.

## 2. 노드 사실(계획 104 `NodeSecurity` 늘리기)
`NodeSecurity`에 칸을 더한다(모두 `Option`, 못 읽으면 None, 5분마다·바뀔 때만 — 수집은 `orbivisord/src/security.rs`).
- `tpm: Option<TpmInfo>` — `{present: bool, version: Option<String>("2.0"|"1.2")}`. `/sys/class/tpm/tpm0`가 없으면
  `present: false`, 있으면 `tpm_version_major`(없으면 version None). 뿌리를 못 읽으면 칸 전체 None.
- `measured_boot: Option<bool>` — `/sys/kernel/security/tpm0/binary_bios_measurements`가 있고 비어 있지 않음.
- `ima: Option<ImaMode>` — `off`·`measure`·`appraise_log`·`appraise_enforce`. `/sys/kernel/security/ima/ascii_runtime_measurements`가
  있으면 측정 중, `/proc/cmdline`의 `ima_appraise=enforce|log|fix|off`(없고 평가 정책이 있으면 enforce가 기본 — `ima_policy=appraise_tcb`
  또는 `/sys/kernel/security/ima/policy`를 읽을 수 있고 `appraise` 줄이 있으면).
- `kernel_lockdown: Option<KernelLockdown>` — `none`·`integrity`·`confidentiality`(`/sys/kernel/security/lockdown`의 `[..]`).
- `module_sig_enforce: Option<bool>` — `/sys/module/module/parameters/sig_enforce`가 `Y`.
- `attest_ready: Option<bool>` — 노드가 TPM으로 quote를 만들 수 있음(아래 §3.2 AK가 있음).
수집 뿌리는 계획 104처럼 `SecurityEnv.sys`(+ `proc` 뿌리 하나 더) — 시험은 가짜 디렉터리.

## 3. 원격 증명
### 3.1 저장
- 새 내부 종류 `NodeTrust`(Raft, 키 = 노드 id; 이력·선언형·Terraform 밖 — 내부 상태라 `Task`처럼). 노드 지우기 때 함께 지움.
  - `spec`(관리자가 씀): `approved: Option<TrustApproval>` = `{ak_public: String(PEM, P-256), pcrs: BTreeMap<u8, String(hex sha256)>,
    approved_at, approved_by}`.
  - `status`(리더가 씀): `challenge: Option<Challenge{nonce: hex 32바이트, issued_at}>`, `verdict: TrustVerdict`, `reason: Option<String>`,
    `checked_at`, `changed_pcrs: Vec<u8>`, `last_quote_at`.
- 노드가 쓰는 것: `NodeStatus.attestation: Option<NodeAttestation>` = `{ak_public, nonce, quote: base64(TPMS_ATTEST), signature:
  base64(ECDSA r||s 또는 DER — 구현이 하나로 고정), pcrs: BTreeMap<u8, hex>, at}` — 새 quote일 때만 쓴다.
- 이력: `NodeTrust`는 설정 리소스가 아니라 변경 기록에 넣지 않는다(10분마다 바뀌는 난수가 기록을 채우지 않게). 승인·승인 취소는
  감사 기록에 남는다.

### 3.2 노드(`orbivisord/src/attest.rs`, Linux)
- `tpm2-tools` 명령을 부른다(계획 104처럼 경로·TCTI를 바꿀 수 있는 `AttestEnv` — 시험은 가짜 셸 스크립트, 통합 시험·실험실은
  `swtpm`). 설정 `orbivisord.toml [attest] tcti = "device:/dev/tpmrm0"`(기본) 또는 `"swtpm:host=127.0.0.1,port=2321"`.
- AK: 처음 한 번 EK(ECC P-256, 표준 템플릿) 아래 AK(ECC P-256, ECDSA-SHA256, restricted sign)를 만들어 영구 핸들
  `0x81010002`에 둔다(`tpm2_createek`·`tpm2_createak`·`tpm2_evictcontrol`). 이미 있으면 그대로 쓴다. AK 공개 키는 PEM으로.
- 리더가 `NodeTrust.status.challenge`를 새로 쓰면(노드는 이를 읽기 루프에서 본다) `tpm2_quote -c 0x81010002 -l sha256:<선택> -q <nonce>
  -g sha256`로 quote·서명·PCR 값을 얻어 `NodeStatus.attestation`에 쓴다. 같은 nonce에는 다시 하지 않는다.
- TPM이 없거나 tpm2-tools가 없으면 `attest_ready: false`, attestation 없음.

### 3.3 리더(`orbivisor-api/src/host_trust.rs`)
- 10분마다(그리고 `host_trust.mode`가 off가 아닌 동안만) 노드마다 새 challenge(32바이트 난수)를 쓴다. 노드가 2분 안에 그 nonce로
  quote를 쓰면 검증한다. 위트니스·기능 `host-trust`를 알리지 않는 노드는 `unknown`.
- 검증(순수 함수 `orbivisor-types::attest::verify(approval, challenge, attestation, selection) -> Verdict`):
  1. `quote`를 TPMS_ATTEST로 풀기: magic `0xff544347`, type `TPM_ST_ATTEST_QUOTE(0x8018)`, `extraData == nonce`, PCR 선택이 정책과 같음,
     `pcrDigest == sha256(선택한 PCR 값을 번호 차례로 이은 것)`.
  2. 서명: AK 공개 키(P-256)로 `quote` 바이트의 ECDSA-SHA256 검증(`ring` — 새 의존성 없음).
  3. AK가 승인한 AK와 같음(아니면 `untrusted` "TPM key changed").
  4. PCR 값이 승인한 값과 같음(다르면 `untrusted`, `changed_pcrs`).
  - 승인이 없으면 1·2만 보고 `unapproved`. TPM 없으면 `unavailable`. nonce에 답이 없으면 `unknown`("no quote for the latest
    challenge") — 앞 판정이 trusted였으면 15분까지는 유지(노드 재시작·느린 TPM).
- PCR 선택: 설정 `host_trust.pcrs`(기본 `[0,1,2,3,4,5,6,7]` — 펌웨어·부트 로더·Secure Boot 정책). 커널을 PCR 8·9에 재는 배포판
  (GRUB)은 넣을 수 있다. PCR 10(IMA)은 계속 바뀌므로 넣지 않는다(§8).
- 상태 쓰기는 바뀔 때만(판정·이유·changed_pcrs). challenge 쓰기는 10분에 한 번.

### 3.4 승인
- `POST /nodes/{name}/trust/approve` — 권한 `cluster.admin`(루트). 본문 `{confirm: <노드 이름>}`. 지금 검증된 최신 attestation
  (nonce가 현재 challenge이고 서명이 맞는 것)의 AK와 PCR을 `approved`로 쓴다. 없으면 409 `no_fresh_quote`.
- `DELETE /nodes/{name}/trust/approve` — 승인 취소(→ `unapproved`).
- `GET /nodes/{name}/trust` — NodeTrust 뷰 + 현재 PCR 값과 승인 값의 차이(번호마다 승인/지금). 읽기 권한은 노드 읽기.
- 커널·펌웨어 업그레이드 뒤에는 PCR이 바뀐다 → `untrusted` 경보 → 관리자가 차이를 보고 다시 승인. 안내서에 "업그레이드 → 다시 승인" 순서.

### 3.5 설정과 강제
- `SettingsSpec.host_trust: Option<HostTrustSettings>` = `{mode: off|audit|enforce, pcrs: Vec<u8>}`. 모든 노드(위트니스 빼고)가 기능
  `host-trust`를 알릴 때만 off가 아닌 값(409 `feature_unavailable`). `enforce`로 바꿀 때 VM이 돌고 있는 노드 가운데 trusted가 아닌
  노드가 있으면 400 `untrusted_nodes`(목록) — 본문 `force: true`면 받는다(이미 도는 VM은 그대로, 새로 받지 않을 뿐).
- `enforce`: 스케줄러의 노드 거르기(배치·옮기기 대상·HA 되살리기·DRS·fleet 받기·복원 대상)에 "trusted만"을 더한다 — 유지보수
  거르기와 같은 자리. 거절 이유 `node_untrusted`("node X is not trusted: PCR 4 changed"). 수동 `--node X` 배치도 같다.
- `audit`: 강제 없음. 경보와 점검만.
- 경보 `node_untrusted`(critical, 기본 규칙 `default-node-untrusted`): 모드가 off가 아니고 판정이 `untrusted`인 동안. `unapproved`는
  경고 수준 경보 `node_trust_unapproved`(warn) — 합류한 새 노드를 승인하라는 알림.

## 4. 보안 기준 점검(계획 104에 더함)
노드 항목: `node.tpm`(TPM 2.0 있음), `node.measured_boot`, `node.ima`(appraise_enforce면 통과, measure면 경고, off면 실패 — warn 항목),
`node.kernel_lockdown`(integrity 이상), `node.module_sig`(강제), `node.trust`(trusted면 통과, unapproved·untrusted면 실패, off면 "모름 —
호스트 신뢰가 꺼짐"). 클러스터 항목: `cluster.host_trust`(enforce 통과, audit 경고, off 실패). 가중치는 계획 104 표와 같은 방식.

## 5. CLI·웹
- CLI: `orbivisorctl node trust <node>`(판정·이유·PCR 표), `node trust approve <node>`(이름 확인 물음, `--yes`), `node trust revoke`,
  `settings host-trust --mode audit|enforce|off [--pcrs 0,1,...] [--force]`. 노드 목록에 `TRUST` 열.
- 웹: 노드 상세 개요에 "호스트 신뢰" 카드(판정 칩·이유·마지막 검사·TPM·측정 부팅·IMA·lockdown), "PCR 비교" 서랍(번호·승인 값·지금 값,
  바뀐 줄 강조)과 "승인…" 대화상자(이름 입력). 노드 목록에 신뢰 칩 열(모드가 off면 숨김). 설정 › 보안 점검 옆 "호스트 신뢰" 칸(모드·PCR
  선택·enforce 경고). 보안 점검 화면에 새 항목.
- 선언형·Terraform: `settings.host_trust`는 설정이라 선언형에 들어간다(계획 104 `lockdown`과 같은 길). `NodeTrust`는 넣지 않는다.

## 6. 서명 체인(설치 매체·패키지)
- CI `install-media`: 지금 ISO 부팅 시험을 Secure Boot 켠 OVMF(`OVMF_CODE_4M.secboot.fd` + `OVMF_VARS_4M.ms.fd`)로도 한 번 돌려
  shim→GRUB→커널 체인이 서명 검증을 통과해 설치기 커널까지 가는지 본다(설치 전체는 기존 시험이 함). 리마스터가 EFI 부트 이미지를
  바꾸지 않음을 시험으로 고정.
- 안내서 `docs/guide/security.md` "호스트 신뢰" 절: 위협 모형, TPM·swtpm, 승인·다시 승인 순서, enforce 영향, IMA 평가 켜기(커널 인자
  `ima_policy=tcb ima_appraise=enforce`, `evmctl`로 서명 — 배포판별), 패키지 저장소 서명 확인(`InRelease`·`signed-by`), 한계.

## 7. 기능·호환
- 기능 문자열 `host-trust`(노드가 attest 루프와 새 상태 칸을 알 때). 데이터 형식 지문 새 줄(새 종류·새 칸).
- 옛 노드: 새 칸은 `Option`·`skip_serializing_if`. 모드는 기능 검사로 막는다.
- 성능: 노드마다 10분에 Raft 쓰기 둘(challenge·attestation) + 판정이 바뀔 때만 하나.

## 8. 한계(첫 판)
- IMA 런타임 허용 목록 검증 없음(PCR 10 비교·로그 재생은 다음) — IMA는 노드 사실·점검으로만.
- EK 인증서 체인·credential activation 없음: AK가 EK와 같은 TPM에 있다는 증명 없이 첫 승인을 믿는다(TOFU — 승인은 사람이 노드를
  설치한 직후에). 안내서에 적는다.
- 승인 값은 노드마다다(같은 하드웨어 묶음의 공용 기준값 없음).
- 실험실(UTM aarch64)은 물리 TPM·측정 부팅이 없어 `swtpm`으로 quote·검증·PCR 바뀜·승인·enforce 거르기를 확인한다.

## 9. 정한 것(권고안)
1. Keylime을 붙이지 않고 내장 검증(의존성·운영 부담 — Keylime은 별도 등록 기관·검증기·에이전트 셋). 프로토콜은 같은 방식(quote+nonce).
2. TPM 접근은 `tpm2-tools` 명령(`tss-esapi` 크레이트는 C 라이브러리 링크 — 새 의존성 피함). 검증은 `ring`.
3. 판정 저장은 새 내부 종류(설정 리소스에 넣으면 변경 기록·선언형이 10분마다 바뀜).
4. 기본 PCR 0~7, 커널 PCR은 선택.
5. enforce는 새 VM 받기만 막고 도는 VM은 건드리지 않는다(갑작스런 대량 이주 피함). 옮겨 내기는 관리자가(경보가 알림).
6. 합류 자체는 막지 않는다(합류 토큰이 이미 관리자 승인 — 합류 뒤 승인 전에는 VM을 받지 않음).
