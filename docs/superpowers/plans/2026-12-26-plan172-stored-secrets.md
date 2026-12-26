# 계획 172 — 저장된 비밀을 클러스터 상태 밖의 키로 잠그기

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Raft 로그·스냅샷·`cluster.redb`에 저장된 비밀의 평문을 새로 쓰지 않고, 푸는 키를 위트니스에 주지 않는다.

**Architecture:** `Cluster`의 쓰기·읽기 한곳에서 정한 칸만 AES-256-GCM으로 잠그고 푼다. 키는 계획 103의 노드 키 고리(`{data_dir}/keys`)에 두고
`KekFetch`로 나눈다. 상태 기계는 키 없이 돈다. 켜기·교체는 리더의 되풀이 작업이 상태만 보고 이어 간다.

**Tech Stack:** Rust(`ring`), `systemd-creds`, React

**Spec:** [설계](../specs/2026-12-26-plan172-stored-secrets-design.md)

## Global Constraints

- 켜지 않은 클러스터의 저장 형식과 동작은 그대로다. 새 칸은 없으면 쓰지 않고, 위트니스까지 모든 노드가 기능 `sealed-secrets`를 알릴 때만 쓴다.
- 키와 비밀 값은 로그·감사·오류·응답·인자에 내지 않는다. 메모리에서는 `Zeroizing`.
- 키가 없는 노드는 비밀 칸을 빈 문자열로 읽고, 그 종류의 쓰기는 `secrets_locked`로 거절한다.
- 키를 받지 못해도 VM과 Raft는 막지 않는다.
- GitHub CI를 시작하지 않는다. 무거운 시험은 실험실 노드에서(`JOBS=1`). `git commit -a` 금지. Task마다 실패하는 시험 먼저, 커밋.

## Review Focus

1. 비밀이 아닌 칸만 고친 저장: 비밀의 암호문이 그대로이고 이력에 `same`으로 남는다. → Task 2
2. 키 없는 노드가 리소스를 읽어 고쳐 쓰기: 비밀을 지우지 않고 거절된다. → Task 2
3. 켜기 도중 리더가 바뀌거나 노드가 꺼짐: 이어 가고, 키 없는 노드가 있으면 잠그기 시작하지 않는다. → Task 6
4. 교체 직후 뒤처진 노드의 쓰기가 옛 키로 잠겨 옴: 읽히고 다시 잠긴다. → Task 7
5. 상태 백업만 남은 복구: 백업 저장소·BMC·로그인이 된다. → Task 8

## 172-1 잠금

### Task 1: 잠금과 칸 목록 (`orbivisor-types/src/sealed.rs`)
- `seal(kind, id, &mut spec, &mut status, key, stored)`, `open(kind, id, &mut spec, &mut status, keys) -> bool`(풀지 못한 칸은 빈 글자로 두고 거짓).
  값 `oplsec1:<키 id>:<base64(nonce‖암호문‖태그)>`, AAD = 머리 ‖ 종류 ‖ id ‖ 칸 경로(맵이면 그 이름 포함), 길이를 앞에 붙인다.
- `stored`(저장된 값)의 칸이 같은 평문이고 **같은 키**로 잠겼으면 그 암호문을 쓴다. 빈 글자·없는 칸은 그대로 둔다.
- [ ] 시험: 왕복, 다른 id·종류·칸·키·변조, 같은 값은 같은 암호문, `oplsec1:`로 시작하는 사용자 값, 종류마다 표식을 넣어 남지 않는지

### Task 2: `Cluster`의 쓰기·읽기 (`orbivisor-cluster/src/cluster.rs`)
- `with_secret_keys(Arc<dyn KekLookup>)`. `create`·`update_spec`·`update_status*`에서 잠그고 `get`·`get_by_name`·`list`에서 푼다.
  `ClusterSpec.secrets: Option<SecretKeys>`가 있고 `current`가 있을 때만 잠근다. 키가 없으면 `ClusterError::SecretsLocked`(API 503 `secrets_locked`).
- [ ] 시험: redb 파일 바이트에 표식 없음, 이력 `same`, 키 없는 노드의 읽기·쓰기, `Cluster` 자기 칸

### Task 3: 원본으로 읽는 곳
- `history_mask`의 `Url`: 잠근 값이면 비밀 표시로. watch의 알림 대상: 풀어서 줄인 URL. 빈 비밀 거절(TOTP 확인, LDAP bind, `shared_secret`).
- [ ] 시험: 이력에 암호문이 없음, watch와 GET의 URL이 같음, 빈 TOTP 비밀로 만든 코드 거절, 빈 비밀번호로 LDAP bind를 보내지 않음

## 172-2 키 나누기

### Task 4: `KekFetch` 좁히기
- 위트니스, 멤버십 전의 노드, 복구 보류 중 멤버가 아닌 노드를 거절한다.
- [ ] 시험: 위트니스 인증서로 부르면 `permission_denied`, 보통 멤버는 받음

### Task 5: 받기와 시작 순서
- 키 고리를 저장소를 연 직후에 열어 붙인다. `sync_once`가 `current`·`next`도 받고 `ready_keks`로 알린다. 받지 못하면 경보 `node_secrets_locked`.
- [ ] 시험: 늦게 온 노드가 키를 받음, 받지 못한 노드에서도 VM 목록을 읽음

## 172-3 켜기·교체·복구

### Task 6: 켜기
- `POST /cluster/secrets/seal`: `next`를 만든다. 리더의 되풀이 작업이 모두 가졌으면 `current`로 올리고, `current`로 잠기지 않은 기록을 하나씩 다시 쓴다.
  새 클러스터는 `cluster init`이 켠다.
- [ ] 시험: 도중 끊김, 키 없는 노드가 있으면 시작 안 함, 옛 판이 섞이면 409

### Task 7: 교체
- `POST /cluster/secrets/rotate`. 옛 키는 `retired`에 두고 1시간 뒤 쓰는 기록이 없으면 모든 노드가 파일을 지운다.
- [ ] 시험: 옛 키로 늦게 온 쓰기, 디스크 암호화 KEK 파일은 지우지 않음

### Task 8: 상태 백업과 복구
- `.osb`의 봉인된 본문에 키를 함께 넣고 `restore-state`가 키 파일을 되살린다. 옛 판이 만든 파일도 읽는다.
- [ ] 시험: 빈 노드에서 되살려 백업 저장소의 비밀 키를 읽음, 파일의 봉인 안 된 머리에 키가 없음

## 172-4 TPM

### Task 9: 키 파일 봉인
- TPM 2.0이 있으면 `systemd-creds encrypt --with-key=tpm2 --tpm2-pcrs=`. 1노드 클러스터는 상태 백업이 성공한 뒤에만.
- [ ] 시험: 풀지 못하면 다른 노드에서 다시 받음. 실험실 swtpm으로 봉인과 TPM 초기화

## 172-5 보이기

### Task 10: CLI·보안 점검·노출 목록
- `cluster secrets status|seal|rotate|exposure <노드>`. 보안 점검 항목과 경보. 노출 목록은 이름만.
### Task 11: 웹 — 잠금·신뢰·감사 화면의 카드
### Task 12: 안내서(남는 위험 그대로), `data-format.txt`, 섞인 판 시험
### Task 13: 전체 검토와 보안 검토 → 수정 → 전체 시험 → 합치기 → 배포 → 실험실에서 켜기
