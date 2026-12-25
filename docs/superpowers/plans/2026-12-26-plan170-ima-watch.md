# 계획 170 호스트 신뢰 강화 3단계 — 실행 파일 감시

**설계:** [2026-12-26-plan170-ima-watch-design.md](../specs/2026-12-26-plan170-ima-watch-design.md). 한 세션에서 차례로 하고 Task마다 커밋한다.
시험은 실험실 노드에서 돌린다(GitHub CI를 시작하지 않음).

**지킬 것:** 막지 않고 경보만 낸다. 기본은 꺼짐. 켜지 않은 노드의 커널 정책은 건드리지 않는다. 새 의존성을 넣지 않는다(`ring`으로 확인). 모르는 칸을
거절하는 자료형의 새 칸은 기능 `exec-watch`가 위트니스까지 모든 노드에 있을 때만 쓴다. **실험실 노드에서 감시를 켜는 것은 사용자의 답을 받은 뒤에만.**

## 170-1 노드 판정

1. **RPM 헤더** — `crates/orbivisor-types/src/rpm_header.rs`(새 파일).
   - `PgpKey::parse(armored) -> Result<PgpKey{fingerprint, name, ..}, String>`(v4 RSA 기본 키만), `split_export(&[u8]) -> Result<Vec<&[u8]>, String>`,
     `verify(&[u8], &[PgpKey]) -> Result<Package{nevra, digests: Vec<[u8; 32]>}, String>`.
   - 시험: 실제 Rocky 헤더와 키, 영역 안 한 바이트를 바꾸면 거절, 영역 밖에 덧붙인 `FILEDIGESTS`는 읽지 않음, 모르는 키·잘림·터무니없는 길이 거절.
2. **IMA 기록** — `crates/orbivisor-types/src/ima.rs`(새 파일).
   - `parse(&[u8]) -> Result<Vec<Entry{template_sha256, file_sha256: Option<[u8; 32]>, path, violation}>, String>`,
     `extend(pcr, &Entry) -> [u8; 32]`.
   - 시험: 게스트에서 받은 실제 기록이 TPM 값과 같음, 줄바꿈 든 이름은 한 줄, 잘림·모르는 꼴 거절, 위반 줄.
3. **설정·상태·승인·경보** — `host_trust.rs`(types·api), `settings.rs`, `declarative/kinds/settings.rs`, `alert.rs`, `alerts/engine.rs`, `node.rs`.
   - `HostTrustSettings.exec_watch: Option<ExecWatchSettings{rpm_keys: Vec<String>}>`(있으면 켜짐, 지문 40자 hex 1~16개),
     `NodeStatus.exec_watch: Option<NodeExecWatch{state, reason, entries, unknown_total, unknown(100개까지), keys}>`,
     `NodeTrustSpec.approved_files: Vec<ApprovedFile{sha256, path, approved_at, approved_by}>`(4096개까지).
   - API `POST`·`DELETE /nodes/{key}/trust/files`(`{files, all_nodes}`), 경보 조건 `node_unknown_executable`(기본 규칙 경고, 5분).
   - 시험: 옛 노드가 있으면 409, 승인·거둠·감사, TPM 승인이 파일 승인을 지우지 않음(거꾸로도), 권한, 경보가 뜨고 승인하면 풀림.
4. **노드** — `crates/orbivisord/src/exec_watch.rs`(새 파일), `checks.rs`.
   - 정책 쓰기(비었을 때나 우리 것일 때만), 처음 한 번 `/proc/*/maps`, 기록 수가 바뀔 때만 읽기, rpm DB가 바뀔 때만 헤더 읽기, 근거 보관.
   - 시험: 가짜 경로·가짜 `rpmdb`로 — 다른 정책이 있으면 쓰지 않음, 끄면 판정만 멈춤, 업데이트로 옛 헤더가 사라져도 통과, 다시 시작해도 통과,
     손댄 근거 파일은 버림, 제어 문자가 든 경로.
5. **CLI·웹·안내서** — `node trust files`(목록·승인·거둠), `settings host-trust --exec-watch`, 설정 칸(노드가 알린 키에서 고름), 노드 카드의 모르는 파일
   표. 안내서에 남는 규칙·한계(`sh 파일`)를 적는다.

## 170-2 리더 확인

6. **노드 사이 통로** — 요청 `{nonce, 이어 받을 자리, 이미 확인한 헤더}` → 답 `{PCR 10 quote, 기록 조각, 헤더 조각}`. 크기 한도.
7. **리더 판정** — 다시 계산이 quote와 맞는 앞부분을 찾고, 헤더 서명을 다시 확인해 스스로 판정한다. `NodeTrustStatus.exec_log`(확인됨·맞지 않음·TPM
   없음)와 경보 `node_exec_log_tampered`.
   - 시험: 한 줄 고침·지움·순서 바꿈 거절, quote 뒤에 늘어난 줄 허용, 노드 재시작(기록이 짧아짐), 리더 바뀜, 답 재사용 거절.

## 확인

8. 일회용 QEMU 게스트(노드 커널 + `swtpm`), 보안 검토, 데이터 형식 지문, 전체 시험, 병합, 0.1.13 배포(감시는 꺼진 채), 사용자의 답 뒤 실험실에서 켜 보기.

**놓치기 쉬운 것(시험을 둔다):** 롤링 업그레이드 도중의 옛 노드, `dnf update` 도중의 판정, 노드에서 컴파일해 모르는 파일이 수천 개일 때, 같은 해시의
다른 경로, 키를 거둔 뒤의 판정.
