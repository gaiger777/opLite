# 계획 168 호스트 신뢰 강화 1단계 — TPM 신원 확인

**설계:** [2026-12-25-plan168-tpm-identity-design.md](../specs/2026-12-25-plan168-tpm-identity-design.md). 한 세션에서 차례로 하고
Task마다 커밋한다. 시험은 svc01에서 돌린다(GitHub CI를 시작하지 않음).

**지킬 것:** 비밀은 Raft에 쓰지 않는다(sha256만). 모르는 칸을 거절하는 자료형의 새 칸은 기능 `tpm-identity`가 위트니스까지 모든 노드에 있을 때만
쓴다. 노드가 보낸 값은 믿지 않는다. 이미 승인한 노드의 판정은 업그레이드만으로 바뀌지 않는다.

## Task

1. **types** — `crates/orbivisor-types/src/tpm_identity.rs`(새 파일), `host_trust.rs`, `node.rs`(기능).
   - `TpmIdentity{ak_area, ek_public, ek_cert}`, `Credential{blob, secret_sha256, ak, ek, issued_at}`, `KeyProof{ak, ek, at}`.
   - `check_identity(&TpmIdentity, ak_public) -> Result<CheckedIdentity{ak_name, ak, ek, ek_point}, String>`,
     `make_credential(&CheckedIdentity, secret) -> Result<Vec<u8>, String>`(tpm2-tools `cred.blob` 꼴).
   - 시험: 소프트웨어 EK로 풀어 왕복, 다른 이름이면 HMAC이 틀림, 속성(restricted 없음·decrypt 있음)·다른 점·잘린 바이트·너무 긴 값 거절.
2. **인증서** — `crates/orbivisor-api/src/tpm_cert.rs`: `parse_ca_pem(&str) -> Result<Vec<CertificateDer>, String>`,
   `verify_ek_cert(der, ek_point, cas, now) -> Result<(), String>`.
   - 시험(rcgen): 맞음, 다른 CA, 용도 없음, 다른 키, 만료, NV의 뒤 채움 바이트, CA가 아닌 인증서·빈 PEM·한도 거절.
3. **리더·승인·설정** — `host_trust.rs`, `settings.rs`, `declarative/kinds/settings.rs`.
   - 시험: 가짜 키로 `key_not_proven`, 증명 뒤 `tpm_unverified` → 받아들이기, CA로 확인됨, `tpm_cert_required`, `tpm_in_use`, 이미 승인한
     노드의 자동 증명·24시간 뒤 `untrusted`, 옛 노드가 있으면 409, 답 재사용 거절.
4. **노드** — `orbivisord/src/attest.rs`, `checks.rs`: 신원 읽기, 활성화. 시험: 가짜 도구, 실제 `swtpm`(`tpm-it`).
5. **CLI·웹·안내서** — 승인 체크, 신원 줄, 설정 칸. 시험: vitest, CLI 본문.
6. **확인** — 보안 검토, 데이터 형식 지문, svc01 전체 시험, 병합, 0.1.11 배포, 실험실 확인.

**놓치기 쉬운 것(시험을 둔다):** 옛 노드가 섞인 업그레이드 도중의 판정, TPM을 비운 뒤(EK·AK 바뀜), credential을 받은 뒤 challenge가 바뀜,
리더가 바뀜, 인증서가 없는 TPM.

## 실행 후 기록 (2026-12-26)

- 커밋 `4de78b25`(구현), `8496d714`(아래 결함), `main` 병합. 전체 시험은 svc01·svc02에 나눠 모두 통과(GitHub CI는 시작하지 않음).
- **찾은 결함**: 호스트 신뢰를 껐다 켠 직후 승인하면 모드가 꺼지기 전의 옛 challenge에 답한 quote와 옛 키 증명으로 통과했다. 이제 challenge가
  12분(묻는 간격 + 답을 기다리는 시간)보다 오래되면 409 `no_fresh_quote`. 시험 `an_old_quote_is_not_approved`.
- 실험실(0.1.10 → 0.1.11, `swtpm`, svc01만 시험 CA로 만든 P-256 EK 인증서):
  - 앞에 승인한 두 노드가 업그레이드 뒤에도 `trusted`로 남고, 조작 없이 키가 증명됨(challenge 두 번 안).
  - 제조사를 모르는 TPM: 승인이 409 `tpm_unverified`, `--accept-unverified-tpm`이면 승인됨.
  - CA를 넣으면 svc01은 `verified`로 바로 승인됨. 인증서가 없는 svc02는 까닭이 "the TPM has no ECC P-256 EK certificate"로 바뀜.
  - 제조사 확인 필수: 이미 승인한 svc02는 `trusted`로 남고, 거둔 뒤 다시 승인하면 받아들임을 줘도 409 `tpm_cert_required`.
- 확인하지 못한 것: 실제 제조사의 EK 인증서(장비 없음).
