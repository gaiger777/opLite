# 계획 168 설계: 호스트 신뢰 강화 1단계 — TPM 신원 확인

상태: 승인(2026-12-25 — 범위 1~3단계, 방식 "가", 바뀐 기본값). [계획 105 설계](2026-12-14-host-trust-design.md) §8의 "EK 인증서
체인·credential activation 없음"을 닫는다. 2단계(RPM·실행 파일 서명)와 3단계(IMA 허용 목록)는 따로 설계한다.

## 1. 지금과 목표
- 지금: 리더는 노드가 알린 AK 공개 키를 그대로 믿는다. 소프트웨어로 만든 P-256 키도 quote를 흉내 내 첫 승인을 받을 수 있다.
- 목표:
  1. **키 증명**: AK가 노드가 알린 EK와 같은 TPM 안에 있고, 그 TPM이 만든 값에만 서명하는 키(restricted)임을 리더가 확인한다.
     승인의 필수 조건이다.
  2. **제조사 확인**: EK 인증서가 관리자가 넣은 TPM 제조사 CA로 이어지는지 본다. 확인되지 않으면 관리자가 따로 받아들여야 승인된다.
  3. 설정을 켜면 제조사가 확인되지 않은 노드는 승인할 수 없다.
- 키 증명만으로는 소프트웨어 TPM(swtpm)을 가려내지 못한다. 그것은 제조사 확인의 일이다 — 화면과 안내서에 그대로 적는다.
- 하지 않는 것: RSA EK·P-384 EK, 인증서 폐기 목록(CRL), 인터넷에서 인증서 받기(AMD·Intel 펌웨어 TPM 일부), 제조사 CA를 제품에 넣어 내기.

## 2. 방식 비교
| | 방식 | 얻는 것 | 잃는 것 |
|---|---|---|---|
| **가(고름)** | 리더가 Rust로 `MakeCredential`을 계산 | 리더에 TPM 도구가 필요 없고 비밀이 메모리에만 있음. `ring`·`aes`가 이미 있음 | ECC P-256 EK만 |
| 나 | 리더가 `tpm2_makecredential`을 부름 | RSA·ECC | 리더가 될 모든 노드에 도구, 비밀이 임시 파일을 거침 |
| 다 | Keylime | 완성된 등록기 | 계획 105 §9에서 뺀 까닭 그대로(서비스 셋) |

## 3. 흐름
1. 노드는 quote에 신원을 함께 싣는다(`NodeAttestation.identity`): AK의 `TPMT_PUBLIC`, EK 공개 키, EK 인증서(NV `0x01c0000a`에 있으면).
2. 리더는 quote 서명을 확인한 뒤 신원을 본다. `TPMT_PUBLIC`이 ECC P-256·이름 해시 SHA-256이고 속성에 fixedTPM·fixedParent·
   sensitiveDataOrigin·restricted·sign이 있고 decrypt가 없으며, 그 안의 점이 `ak_public`과 같아야 한다.
3. 아직 증명하지 않은 (AK, EK)면 32바이트 비밀을 EK와 AK 이름으로 잠가 `NodeTrustStatus.credential`에 쓴다: 잠근 값과 **비밀의
   sha256**. 비밀 자체는 저장하지 않는다(Raft는 모든 노드가 읽는다).
4. 노드는 `tpm2_activatecredential`로 풀어 다음 attestation의 `activation`에 싣는다. TPM은 그 EK와 그 이름의 AK를 함께 가졌을 때만 푼다.
5. 리더가 해시를 견주어 맞으면 `proven{ak, ek, at}`을 쓰고 credential을 지운다. AK나 EK가 바뀌면 1부터 다시 한다.
- 10분마다 하는 PCR 검사는 그대로다. credential은 증명이 없을 때만, challenge마다 새로 낸다.

## 4. 승인과 판정
- 승인: 최신 quote가 맞고 **`proven`이 그 AK의 것**이어야 한다(409 `key_not_proven`).
- 제조사가 확인되지 않았으면 본문 `accept_unverified_tpm: true`가 있어야 한다(409 `tpm_unverified`, `details.reason`). 감사에
  `tpm=verified` 또는 `tpm=unverified(accepted)`. 설정 `require_tpm_cert`면 받아들일 수 없다(409 `tpm_cert_required`).
- 같은 EK를 다른 노드가 이미 승인받아 쓰면 거절한다(409 `tpm_in_use`) — TPM 하나로 두 노드를 흉내 내지 못하게.
- **이미 승인한 노드**: 관리자가 할 일은 없다. 리더가 자동으로 증명을 받는다. 24시간 안에 증명하지 못하면 `untrusted`
  ("the TPM key is not proven")와 경보. 그동안 판정은 바뀌지 않는다 — 롤링 업그레이드 중 노드가 배치에서 빠지지 않게.
- `require_tpm_cert`는 새 승인에만 쓴다. 이미 승인한 노드를 되돌리지 않는다(화면에 "제조사 미확인"으로 보임).

## 5. 저장·설정·호환
- `NodeAttestation`: `identity{ak_area, ek_public, ek_cert?}`, `activation?`. `NodeTrustStatus`: `credential?`, `proven?`,
  `unproven_since?`. 모두 `Option`이고 모르는 칸을 받는 자료형이라 옛 노드가 읽을 수 있다.
- `TrustApproval.ek`(EK 지문)·`HostTrustSettings.tpm_ca_pem`·`require_tpm_cert`는 모르는 칸을 거절하는 자료형이다. 새 기능
  `tpm-identity`를 **위트니스까지 모든 노드**가 알릴 때만 쓴다(아니면 409 `feature_unavailable`). 롤링 업그레이드 동안 승인은 막힌다.
- `tpm_ca_pem`: 64KiB·64개까지, 모두 CA 인증서여야 한다(400). 넣은 인증서는 저마다 신뢰 뿌리다(중간 CA도 됨). `require_tpm_cert`는
  CA가 하나라도 있어야 켠다.
- 체인 검증은 `rustls-webpki`(이미 트리에 있음), 용도 `tcg-kp-EKCertificate`(2.23.133.8.1).

## 6. 화면
- 노드 카드: "TPM 키"(증명됨·확인 중)와 "TPM 제조사"(확인됨·미확인과 까닭). 미확인이면 승인 창에 "제조사를 확인하지 못한 TPM임을 알고
  승인합니다" 체크가 있고, 체크해야 승인 단추가 켜진다.
- 설정: "TPM 제조사 CA"(PEM)와 "제조사 확인 필수".
- CLI: `node trust approve --accept-unverified-tpm`, `settings host-trust --tpm-ca <파일>|--clear-tpm-ca --require-tpm-cert true|false`.

## 7. 보안
- 막는 것: 소프트웨어 키로 quote 흉내(키 증명), 다른 노드의 EK·AK 공개 값을 베끼기(그 TPM 없이 풀 수 없음), TPM 하나를 두 노드가 나눠 쓰기.
- 비밀은 한 번 쓰고 버리는 난수다. 답이 Raft에 남아도 다시 쓸 수 없다(credential마다 새 비밀, 증명 뒤 지움).
- 노드가 보내는 값(신원·인증서·답)은 모두 믿지 않는 입력이다: 길이 한도, 푸는 중 오류는 거절, 패닉 없음. 비밀 비교는 해시끼리 한다.
- 남는 것: 제조사 CA를 넣지 않으면 swtpm과 실제 TPM을 가리지 못한다. 켜진 채 root가 된 공격자의 실행 중 변조(3단계), 물리 TPM 공격.

## 8. 확인
- 단위: `MakeCredential`을 시험의 소프트웨어 EK로 풀어 왕복, 속성·점·잘린 바이트 거절, 인증서(맞는 CA·다른 CA·용도 없음·다른 키).
- API: 승인 거절 넷과 받아들이기, 이미 승인한 노드의 자동 증명과 24시간, 옛 노드가 섞인 클러스터.
- 실제 `swtpm`(`tpm-it`): 우리가 만든 credential을 `tpm2_activatecredential`이 푸는지, 다른 AK 이름으로 잠근 것은 거절하는지.
- 실험실: `swtpm`과 시험용 CA로 만든 P-256 EK 인증서를 NV에 넣어 확인됨·미확인·필수. **실제 제조사 인증서는 장비가 없어 확인하지 못한다.**
