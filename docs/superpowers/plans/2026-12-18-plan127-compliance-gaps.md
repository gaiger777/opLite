# 계획 127 — 인증 준비의 빈 곳 메우기: 감사 기록 해시 사슬·비밀번호 정책·유휴 세션 끊기·로그인 경고문·지울 때 잔여 데이터 지우기·SBOM (구현 계획)

출발점: [CC·CSAP 준비 자료](../../compliance/cc-csap-readiness.md)의 "빈 곳" 가운데 코드로 메울 수 있는 것. 브랜치
`feat/plan127-compliance`(작업 트리 `~/ai-pjt/opLite-wt/ws127`), 하위 브랜치 `feat/plan127-audit-chain`·`feat/plan127-wipe`는
따로 작업 트리에서 만들어 합친다.

이번에 하지 않는 것(문서만): 검증필 암호 모듈(KCMVP·FIPS 140-3) — 검증을 받은 모듈을 끼우는 일이라 코드만으로 못 한다. 감사 전용
역할·읽기 요청 기록·저장 실패 시 막기·기간 기준 보존은 이번 범위 밖(준비 자료에 남김).

## 이미 있던 것과 빈 곳

| 빈 곳 | 이미 있던 것 | 이번에 더하는 것 |
|---|---|---|
| 감사 기록 보호 | 노드마다 `audit.log`(0600, 회전), journald·rsyslog로 내보내기(`opl_audit` 대상) | 줄마다 `seq`·`prev`·`hash`(SHA-256 사슬), Raft 닻(노드 상태 `audit`), `GET /audit/verify`·`orbivisorctl audit verify [--path]`, 경보 `audit_chain_broken` |
| 비밀번호 품질 | 8자 이상(`MIN_PASSWORD_LEN`) | 길이·문자 종류·재사용 막기·최대 사용 기간(강제 변경)·연속 실패 잠금(관리자 풀기) — 로컬 사용자만 |
| 실패 처리 | 노드 메모리의 시도 제한(5회 30초, 두 배씩 최대 15분) | 클러스터 전체 계정 잠금(`UserStatus.lockout`), `POST /users/{key}/unlock` |
| 세션 | 절대 수명 12시간(`SESSION_TTL`), 비밀번호 바꾸면 모두 끊김 | 유휴 시간 끊기(기본 30분, 서버 판정) + 웹 1분 전 경고·자동 로그아웃. 절대 수명은 이미 있어 그대로 |
| 접근 전 안내문 | 없음 | 로그인 경고문(문구·동의 받기), 노드 SSH·콘솔 배너(`/etc/issue`·`/etc/issue.net`·sshd `Banner`) |
| 잔여 데이터 | 지우면 파일·LV·zvol·RBD 이미지를 지우기만 | 풀마다 `wipe_on_delete`(`none`·`zero`·`discard`), 암호화 볼륨은 늘 LUKS 머리 지우기 + 키 파기, 진행률·감사 |
| SBOM | cargo-deny(라이선스·권고) | CycloneDX SBOM(Rust 작업 공간·웹) CI 산출물 |

## 127-1 감사 기록 해시 사슬 (하위 브랜치 `feat/plan127-audit-chain`)

- 형식(orbivisor-types `audit.rs`): `AuditEntry`에 `seq: Option<u64>`, `prev: Option<String>`, `hash: Option<String>`(옛 줄은
  없음, 쓰지 않음). 해시는 **쓴 바이트 그대로**를 덮는다: 쓰기는 `hash` 없이 직렬화한 줄 `B`(끝 `}`)를 만들고
  `hash = hex(SHA-256(B))`를 `B`의 끝 `}` 앞에 `,"hash":"…"`로 붙인다. 확인은 줄에서 마지막 `,"hash":"<64자>"}`를 떼어 `}`로
  되돌린 바이트를 해시한다 — 새 판이 칸을 더해도 옛 확인기가 다시 직렬화하지 않으므로 맞다. `prev`는 앞 줄의 `hash`, 사슬 첫 줄은
  `prev: ""`. 확인 함수 `verify_lines(…) -> ChainReport`는 types에 둬 API·CLI가 함께 쓴다.
- 판정: 고침(해시 다름), 지움(seq 건너뜀·prev 다름), 순서 바꿈(prev 다름·seq 거꾸로), 꼬리 자름(닻보다 짧음 — 닻 비교).
  회전으로 지워진 가장 오래된 파일은 정상(첫 줄의 prev를 볼 수 없음 → `starts_after_rotation`). 사슬 앞의 옛 줄(해시 없음)은
  `unchained` 수로 알린다. 사슬 중간의 해시 없는 줄은 끼워 넣기로 본다.
- 쓰기(api `audit.rs` `Writer`): 열 때 마지막 줄에서 `seq`·`hash`를 이어받는다(없거나 해시 없는 옛 줄이면 새 사슬 —
  `audit.chain_started` 항목). 회전해도 사슬은 이어진다. `opl_audit` tracing 줄(journald·rsyslog로 나가는 것)도 같은 해시가 든 줄이라
  바깥 SIEM의 사본이 그대로 증거가 된다.
- 닻: 노드가 1분마다(바뀌었을 때만) `NodeStatus.audit = {seq, hash, at, checked_at, broken?}`을 Raft에 쓴다. 노드는 켤 때와 1시간마다
  자기 로그를 확인하고(지난 닻과도 견줌) 깨졌으면 `broken`에 까닭과 `audit.chain_broken` 항목을 남긴다. 리더 경보 조건
  `audit_chain_broken`(기본 규칙, 심각)이 그것을 본다.
- API: `GET /audit/verify`(admin — 감사 읽기와 같은 권한), 노드 사이 RPC로 노드마다 확인 → `{nodes: [{node, state: ok|broken|
  unsupported|unreachable|disabled, entries, first_seq, last_seq, unchained, starts_after_rotation, anchor, problems[]}]}`.
- CLI: `orbivisorctl audit verify`(API), `orbivisorctl audit verify --path <파일|디렉터리>`(서버 없이 — SIEM 사본·복사본 확인), 깨졌으면
  종료 코드 1.
- 웹: 감사 화면 머리 오른쪽 "무결성 확인" 단추 → 노드별 결과 서랍.
- 기능 `audit-chain`: 옛 노드는 새 RPC·노드 상태 칸·경보 조건을 모른다. 사슬 쓰기 자체는 노드 로컬이라 기능과 상관없이 늘 한다.

## 127-2 비밀번호 정책과 계정 잠금

- 설정 `passwords: Option<PasswordPolicy>`(없으면 기본값):
  `min_length` 10(8~128), `min_classes` 2(1~4 — 영대문자·영소문자·숫자·특수문자), `history` 5(0~24),
  `max_age_days` 90(0 = 끔, 1~3650), `lockout_threshold` 5(0 = 끔, 3~100), `lockout_minutes` 30(0 = 관리자가 풀 때까지, ~1440).
  기본값은 KISA "2종류 10자 이상"을 채운다.
- 로컬 사용자만(LDAP·OIDC는 IdP 몫). 정책은 **새로 정하는 비밀번호**에 건다 — 업그레이드해도 지금 비밀번호로 그대로 로그인한다.
- `UserSpec`에 `password_changed_at`(0 = 모름), `password_history`(argon2 해시, 최대 24), `must_change_password`(관리자가 남의
  비밀번호를 정하면 참 — 다음 로그인에서 바꿈). 옛 노드가 풀지 못하므로 모든 노드가 `login-policy`를 알 때만 쓴다.
- 최대 사용 기간: `password_changed_at`이 0인 사용자(업그레이드 전부터 있던 사용자)는 기능이 켜진 뒤 첫 로그인 때 그 시각을 적어
  시계를 시작한다(90일 유예). 기간이 지났거나 `must_change_password`면 로그인은 되지만 세션은 "비밀번호 바꾸기 필요" —
  `whoami`·`logout`·자기 비밀번호 바꾸기·정책 읽기 밖은 403 `password_change_required`. API 토큰은 걸지 않는다(토큰은 따로 기한).
- 잠금: 로컬 로그인 실패마다 `UserStatus.lockout.failures`를 늘리고 문턱에 닿으면 `locked_at`(·`until`). 잠긴 동안은 비밀번호를
  보지 않고 틀린 비밀번호와 같은 401(맞는 비밀번호로 잠금을 알아내지 못하게, 없는 사용자와 구별되지 않게 — 보안 검토 M2). 성공하면 0. 관리자 `POST /users/{key}/unlock`,
  `orbivisorctl user unlock`. 감사 `user.locked`. 노드 메모리 시도 제한은 그대로 앞에 선다.
- 웹: 관리 › 보안 "비밀번호 정책" 카드, 사용자 목록 잠김 칩·풀기, 강제 변경 화면(로그인 뒤 바로).

## 127-3 유휴 세션 끊기

- 설정 `sessions: Option<SessionPolicy>` — `idle_minutes` 30(0 = 끔, 5~1440). 쿠키 세션만(API 토큰은 기한·자동 교체로 따로).
- 서버 판정: 세션의 마지막 **사용자 활동**(`SessionStatus.last_used`, 메모리 세션은 `last_active`)이 유휴 한도보다 오래면 401
  `session_idle` 후 세션을 지운다. 웹은 사용자가 1분 넘게 입력이 없을 때 보내는 요청(자동 새로 고침)에 머리글
  `Orbivisor-Idle: 1`을 단다 — 그런 요청은 활동으로 치지 않는다. 머리글 없는 요청(옛 웹·CLI)은 활동이다.
- 웹: 남은 시간 1분이면 "곧 로그아웃됩니다" 대화상자(계속 쓰기·로그아웃), 0이면 로그아웃하고 로그인 화면에 까닭.
  `whoami.session.idle_minutes`로 정책을 받는다. 입력은 캡처 단계(`window`, capture)로 들어 콘솔 화면의 키 입력도 활동이다.
- 절대 수명 12시간은 이미 있다(그대로).

## 127-4 로그인 경고문

- 설정 `login_notice: Option<LoginNotice>` — `text`(최대 2000자, 빈 값이면 끔), `require_ack`(로그인 전에 동의 체크),
  `nodes`(참이면 노드 SSH·콘솔에도). 인증 없는 `GET /auth/login-notice` → `{text, require_ack}`(없으면 빈 값).
- `LoginRequest.acknowledge_notice`(동의가 필요한데 없으면 400 `notice_not_acknowledged`, 감사 detail에 `notice=ack`). SSO
  버튼도 동의 뒤에만.
- 노드: `nodes`가 참이면 orbivisord가 `/etc/issue`·`/etc/issue.net`과 sshd drop-in `/etc/ssh/sshd_config.d/00-orbivisor-banner.conf`
  (`Banner /etc/issue.net`)을 쓰고 sshd를 다시 읽힌다(잠금 모드 drop-in과 같은 길, `sshd -t` 통과할 때만). 끄면 지운다.

## 127-5 지울 때 잔여 데이터 지우기 (하위 브랜치 `feat/plan127-wipe`)

- 풀 `wipe_on_delete: none|zero|discard`(기본 `none`), 클러스터 설정 기본값은 두지 않는다(풀마다).
- 지우기 Task(`VolumeDelete`)가 지우기 전에: `zero` — 볼륨 전체에 0을 쓰고 `fsync`(진행률을 Task에), `discard` — 블록 장치는
  `BLKDISCARD`(`blkdiscard`), 파일은 구멍 뚫기(`fallocate PUNCH_HOLE`). 암호화 볼륨(계획 103)은 모드와 상관없이 LUKS 머리
  (키 슬롯 구역)를 0으로 덮고 감싼 DEK를 지운다(암호 지우기).
- 백엔드별 보장(안내서 표): dir·NFS 파일(덮어쓰기는 파일 시스템이 제자리에 쓸 때만 — CoW·스냅샷·NFS 서버 쪽 스냅샷은 보장 못 함),
  LVM thin(thin 풀 블록 — 0쓰기 보장, discard는 thin이 블록을 돌려줌), 공유 LVM(두꺼운 LV — 0쓰기 보장), ZFS zvol(CoW — 스냅샷이
  없을 때만, discard 권장), Ceph RBD(discard는 객체를 지움 — 복제본까지, 0쓰기는 느림). 암호화 볼륨의 암호 지우기가 가장 강하다.
- 감사 `volume.wiped`(모드·바이트·걸린 시간), Task 진행률. 기능 `volume-wipe`(옛 노드는 풀의 새 칸을 풀지 못함).

## 127-6 SBOM

- CI `sbom` 작업: `scripts/sbom.sh` — `cargo cyclonedx --all-features`(크레이트마다, JSON CycloneDX 1.5) + 웹 cdxgen(`pnpm-lock.yaml`만
  읽음, 웹이 pnpm이라 cyclonedx-npm 대신) → 산출물 `orbivisor-sbom`. 꾸러미에는 아직 넣지 않는다(그 판 커밋의 CI 산출물을 준다 —
  꾸러미 안에 넣기는 남은 일). 안내: `docs/guide/security.md`.

## 127-7 문서

- `docs/compliance/cc-csap-readiness.md` 표·빈 곳 고치기, `docs/guide/security.md`(감사 무결성·SBOM·잔여 데이터)·`access.md`
  (비밀번호 정책·잠금·유휴·경고문)·`storage.md`(지울 때 지우기), `docs/index.md`.

## 보안

- 사슬은 노드 파일을 고친 사람을 드러낸다. 그 노드의 root는 사슬 전체를 다시 쓸 수 있다 — 그래서 Raft 닻(다른 노드에 남음)과
  바깥 전송(SIEM 사본에 같은 해시)으로 묶는다. 닻 뒤의 꼬리를 다시 쓰는 것은 닻·바깥 사본과 어긋나 드러난다.
- 잠금은 계정 잠금 DoS가 될 수 있다 — 기본은 30분 뒤 저절로 풀림, 관리자 풀기, 노드 메모리 시도 제한이 앞에 선다. 잠긴 동안은
  비밀번호를 보지 않는다.
- 비밀번호 이력은 argon2 해시만 둔다(평문 없음), 사용자 목록·API로 내보내지 않는다.
- 유휴 머리글은 클라이언트가 붙인다 — 머리글을 빼는 클라이언트는 활동으로 쳐져 끊기지 않을 뿐(위험은 그 사용자 자신의 세션).
- 경고문은 인증 없이 읽힌다(로그인 화면에 보이는 글이라 비밀 아님) — 길이 제한, 웹은 글로만 그림(HTML 아님).
- 지우기는 되돌릴 수 없다(지우기 자체가 그렇다). 0쓰기는 오래 걸릴 수 있어 진행률·취소 없이 끝까지 — Task가 실패하면 볼륨은
  남고 다시 지울 수 있다.
- SBOM은 공개해도 되는 정보(의존성 목록).

## 보안 검토

병합 전 따로 읽은 검토(127-2·3·4·6 — 비밀번호 정책·잠금·유휴·경고문·SBOM). 위험·높음은 없었다.

| # | 찾은 것 | 처리 |
|---|---|---|
| M1 | 실패 수를 읽은 값 위에 그냥 써서, 여러 노드·IP에서 한꺼번에 틀리면 수를 잃고 관리자가 푼 것을 옛 값으로 덮을 수 있다 | revision을 보고 쓰고(`update_status_checked`) 어긋나면 다시 읽어 다시 |
| M2 | 잠긴 계정의 403과 Raft 쓰기 시간으로 사용자가 있는지 드러난다 | 잠겨도 틀린 비밀번호와 같은 401·같은 해시 시간, 실패 쓰기는 뒤에서 |
| M3 | 기본 켬인 잠금으로 남이 로컬 관리자를 모두 잠그면 API로 풀 길이 없다 | 노드 root의 `orbivisorctl user unlock NAME --local`(제어 소켓) |
| M4 | 쓰지 않는 탭이 유휴로 로그아웃해 일하는 탭의 세션까지 끝낸다 | 마지막 입력 시각을 localStorage로 탭끼리 나눔 |
| L1 | 관리자가 남의 비밀번호를 정할 때 재사용 검사로 옛 비밀번호를 맞춰 볼 수 있다 | 관리자가 정할 때는 재사용을 보지 않음 |
| L2 | 동의를 요구하는 경고문을 SSO 시작이 서버에서 보지 않는다 | `/auth/oidc/{realm}/start?ack=1` 없으면 로그인 화면으로 |
| L3 | 세션이 끝나도(유휴·로그아웃) 열린 콘솔이 남는다 | 콘솔의 2초 재확인에 세션 살아 있음을 더함 |
| L4 | 잠금을 지운 뒤 옛 revision으로 써서 사용 기간 시작이 빠진다 | 상태 쓰기의 새 revision으로 |
| L5 | 섞인 판에 노드가 들어오면 바꿔도 기록되지 않아 "바꿔야 함"이 풀리지 않는다 | 모든 노드가 `login-policy`일 때만 막음 |
| L6 | 경고문 파일을 링크를 따라 덮고, 반쯤 쓴 채 남을 수 있다 | 옆에 쓰고 rename, 링크는 링크로 남겼다 되살림 |
| L7 | SBOM 작업이 떠도는 cdxgen 판을 쓰기 권한 토큰 곁에서 돌린다 | `contents: read`, `persist-credentials: false`, cdxgen 판 고정, `--no-install-deps` |
| L8 | 실패 수가 시간이 지나도 줄지 않는다 | 그대로(성공하거나 풀리면 0) — 문서에 적음 |
| L9 | 2단계를 마친 메모리 세션의 마지막 활동이 첫 로그인 때라 짧은 유휴 한도에서 곧 끊길 수 있다 | 마칠 때 지금으로 |

| (덧) | 2개 노드 시험에서 정족수 없는 노드의 로그인이 Raft 쓰기(실패 수 지우기·사용 기간 시작)를 기다림 | 성공 기록도 뒤에서 |

괜찮다고 본 것: 강제 변경 중 허용 경로(정확한 경로·자기 이름/id만), 이력 해시가 사용자 보기·설정 이력에 나가지 않음, 새 경로의 권한,
설정 검증, sshd 드롭인 내용 고정(경고문이 sshd 설정에 들어가지 않음), 경고문을 글로만 그림, 유휴 머리글은 세션을 늘리지 못함.

### 127-5 지울 때 지우기 검토

위험은 없었고 높음 둘.

| # | 찾은 것 | 처리 |
|---|---|---|
| H1 | 몇 시간 걸릴 수 있는 지우기 동안 볼륨이 Ready라 붙이기·스냅샷이 되고, 쓰는지 확인은 앞에서 한 번뿐 | 끝나지 않은 지우기 Task가 있으면 붙이기·스냅샷·복사·옮기기·복원 세션을 409 `volume_in_use`, 지운 뒤 확인을 다시 |
| H2 | 암호화 변환의 옛 평문 볼륨, 옮기기 원본은 지우지 않고 지움 | 둘 다 원본 풀 정책으로 지움. 스토리지 마이그레이션 원본 정리는 남음(Task 없는 정리가 마이그레이션 잠금을 쥔 채 오래 걸리게 됨) |
| M1 | 파일 지우기가 링크를 따라감(NFS 서버 쪽이 링크로 바꾸면 노드 파일을 덮음) | `O_NOFOLLOW`·보통 파일만 |
| M2 | 풀 `storage.config`만 가진 사람이 정책을 낮춤 | 낮추기는 루트 `cluster.admin`, 감사에 옛→새 |
| M3 | thin·ZFS의 0쓰기가 볼륨 전체를 할당(풀이 차면 모든 VM 장애) | ZFS는 discard로, thin은 다 쓴 뒤 90%를 넘으면 거절 |
| M4 | 문서·화면이 보장을 넘게 말함 | "CoW·thin은 최선의 노력, 백업·복제본·스냅샷은 지우지 않음"으로 |
| L5 | 실패한 지우기의 감사가 없음 | `volume.wipe-failed` |
| L1·L2·L3·L4·L6 | 반쯤 지운 볼륨 표시 없음, discard 못 하는 저장소면 모든 지우기 실패, NFS 멈춤 제한 시간, LUKS 머리 16 MiB 고정, 떼는 중 쓰기 | 남김(문서에 적음) |

### 127-1 감사 해시 사슬 검토

| # | 찾은 것 | 처리 |
|---|---|---|
| H1 | 가장 오래된 파일의 앞줄을 지우거나 로그를 비우고 이어 쓰면 회전으로 보여 `ok` | 닻에 남은 가장 오래된 줄 `oldest_seq`, 회전이 아닌데 앞이 없으면 `missing` |
| M1 | 잘린 뒤 닻이 낮아져 다음 확인에서 경보가 저절로 풀림 | 닻은 낮아지지 않고, 깨짐은 같은 기준으로 통과해야 풀림 |
| M2 | 디스크가 차서 반쯤 쓴 줄이 남으면 영구 거짓 경보, SIEM 사본이 먼저 나감 | 쓰기 실패면 잘라 되돌리고, 사본은 쓴 뒤에 |
| M3 | 링크·거대한 줄로 메모리 고갈·시작 실패 | `O_NOFOLLOW`·보통 파일만(`not_a_file`), 줄 1 MiB 상한, 시작은 막지 않음 |
| M5 | 멈출 때 닻을 쓰지 않아 마지막 1분이 꺼진 동안 고칠 수 있음 | 멈출 때 마지막 닻 |
| L3·L4 | 확인이 동시에 여러 번, 닻 쓰기 재시도 무한 | 노드마다 한 번에 하나, 5번까지 |
| M4·L1·L2 | 사슬 앞 옛 줄은 확인하지 않음, 내렸다 올리면 깨짐을 다시 잡을 길 없음, 1 MiB 넘는 쓰레기 꼬리 | 남김(문서) |
| 본래 한계 | 키 없는 SHA-256이라 닻 뒤 꼬리는 다시 쓸 수 있고, 노드 root는 자기 닻도 쓴다 | 바깥 사본(SIEM)과 견줌 — 노드 키 서명은 남은 일 |

