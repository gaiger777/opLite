# 라이선스와 텔레메트리

라이선스 키 발급·적용과 텔레메트리. 처음 보는 사람은 [README](../../README.md)의 빠른 시작부터.

## 라이선스

라이선스는 기능을 막지 않는다. 키가 없거나 끝나도 모든 기능이 돌고, **도는 VM이나 VM 조작은 라이선스 때문에 멈추지
않는다.** 라이선스 키는 지원과 `enterprise` 업데이트 채널에 대한 권리이고, 노드가 빌드에 들어 있는 공개 키로 오프라인
검증한다(어떤 서버에도 묻지 않는다).

```bash
orbivisorctl license show                     # 상태(기준, 사용/권리, 끝, 유예, 업데이트 권리, 앞으로의 부족)와 키 표
orbivisorctl license preview --file key.txt   # admin. 넣으면 무엇이 바뀌는지(저장하지 않는다)
orbivisorctl license add --file key.txt       # admin. 키를 더한다(--file -는 표준 입력, 키를 셸 기록에 두지 않으려면)
orbivisorctl license remove acme-2026         # admin. 키 id나 지문(12자)
orbivisorctl license join-check --sockets 2 --cores 48   # 노드를 더하면 모자라는지
orbivisorctl license cluster-id               # 키를 이 클러스터에 묶을 때 공급자에게 보낼 값
orbivisorctl license report --out usage.json  # admin. 서명한 사용 보고서
orbivisorctl settings set updates.channel=enterprise  # admin. 라이선스가 active일 때만
```

옛 `orbivisorctl subscription show|set|remove`도 그대로 된다(`set`은 키 목록을 그 키 하나로 바꾸고, `remove`는 모든 키를 지운다).

### 키

`opl2.<payload>.<signature>` 한 줄이다. `payload`는 JSON의 base64url(패딩 없음), `signature`는 `opl2.<payload>` 바이트에
대한 Ed25519 서명의 base64url이다. 시각은 유닉스 초이고 모르는 필드는 무시한다.

| 필드 | 뜻 |
|---|---|
| `id` | 영문자·숫자·`.`·`_`·`-`로 된 1~64자(영문자나 숫자로 시작, APT 인증 파일의 로그인이 된다) |
| `customer`, `level` | 고객 이름(1~200자), `standard`·`premium` |
| `metric`, `quantity` | 세는 기준 `node`(위트니스가 아닌 노드 수) 또는 `core`(물리 코어), 수량(1 이상) |
| `term` | `subscription`(구독형: `expires_at`이 있어야 한다) 또는 `perpetual`(영구형: `expires_at` 없음, `support_until`이 있어야 한다) |
| `issued_at`, `starts_at` | 발급 시각, 권리가 시작하는 시각(없으면 `issued_at`) |
| `expires_at` | 구독형의 끝(시작보다 뒤, 9999-12-31T23:59:59Z를 넘지 않는다) |
| `support_until` | 업데이트·지원 권리의 끝(구독형은 없으면 `expires_at`) |
| `cluster_id` | 있으면 이 클러스터에서만 쓴다(아래 "클러스터 ID", `sha256:`을 붙여도 받는다) |
| `replaces` | 이 키가 시작하는 날 내릴 옛 키 id들(갱신·증설 — 겹친 동안 두 번 세지 않는다, 최대 64개) |

옛 키 `opl1.…`(계획 33)도 그대로 받는다: `metric=node`, `term=subscription`, `starts_at=issued_at`으로 읽는다.

### 권리 계산

- **쌓기.** 키는 여러 개 넣을 수 있고, 권리는 지금 유효한 키 수량의 합이다. 키마다 상태가 있다: `active`(센다),
  `pending`(아직 시작 전), `expired`(끝남), `replaced`(새 키의 `replaces`로 내려감), `wrong_cluster`(다른 클러스터에 묶임),
  `wrong_metric`(다른 기준), `invalid`(형식·서명이 맞지 않음 — 공개 키가 다른 빌드로 바꾼 경우).
- **기준 하나.** 클러스터는 한 기준으로만 센다(처음 넣은 키의 기준). 다른 기준의 키를 넣으면 **409**
  `license_metric_mismatch`("this cluster counts nodes; the key counts cores"), 같은 id가 이미 있으면 **409**
  `license_exists`, 형식·서명이 틀리거나 이미 끝났거나 다른 클러스터에 묶인 키는 **400** `invalid_subscription_key`다.
- **코어 세기.** 위트니스가 아닌 노드마다 `max(물리 코어, 16 × CPU 소켓)`의 합. 물리 코어는 노드 토폴로지의 온라인 CPU에서
  하이퍼스레드 형제를 뺀 수다. 토폴로지를 모르는 노드(옛 orbivisord 등)는 소켓 1, 논리 CPU 수로 센다.
- **상태.** 키가 없으면 `none`, 쓸 키가 없으면 `invalid`, 유효한 키가 없고 끝난 키가 있으면 `expired`, 사용이 권리보다
  많으면 `over_limit`(같으면 괜찮다), 그 밖은 `active`다. 저장소의 개발 키로 검증된 키는 `development: true`다.
- **앞으로의 부족.** 앞으로 키가 끝나거나 내려가 권리가 지금 사용보다 작아지는 날을 `shortfalls`로 미리 보인다(API는 모두, 웹 설정의
  경고는 90일 안의 것만).

### 유예와 막는 것

부족(`over_limit`·`expired`)이 시작된 때부터 **30일은 유예**다. 그 시각은 저장하지 않고 키의 시작·끝·대체 시각과 노드가
합류한 시각(노드 id의 시각)으로 거꾸로 계산한다(가장 이른 키의 시작보다 앞으로는 가지 않는다). 유예가 지나면 두 가지만 막는다:

1. **노드 더하기.** 위트니스가 아닌 새 노드의 `POST /api/v1/cluster/join`이 **409** `license_exceeded`("the license has been
   short since … and the 30-day grace period is over; …")다. 위트니스와 다시 합류하는 같은 노드는 막지 않는다.
   `GET /api/v1/license/join-check?sockets=2&cores=48[&witness=true]`가 미리 알려 준다(`allowed`, `after`, `shortfall`).
2. **enterprise 업데이트.** 채널이 enterprise이면 APT 인증 파일을 쓰지 않고(있으면 지운다) `POST /api/v1/nodes/{node}/upgrade`가
   **409** `license_required`다. 영구형만 있으면 `support_until` + 30일 뒤부터 같다. 빌드 날짜가 모든 영구형 키의
   `support_until`보다 뒤이고 구독형 권리가 없으면 상태에 `build_after_support`(경고)가 선다.

키가 하나도 없는 클러스터는 아무것도 막지 않는다(지금까지와 같다).

### API와 웹

- `GET /api/v1/license`(로그인한 누구나): 상태, 기준, `used`/`entitled`, 고객·수준, 가장 이른 끝 `ends_at`, `over_since`·
  `grace_until`·`join_blocked`, `updates_until`·`updates_blocked`, `shortfalls`, 키 목록(id·수량·형태·기간·상태·지문 —
  키 문자열은 돌려주지 않는다), 노드별 세기, `cluster_id`.
- admin만: `POST /api/v1/license/keys/preview`(`{"key":"opl2.…"}` → `ok`, 넣기 전후 `before`·`after`, 내릴 키 `retires`, 안 되면
  `code`·`error`), `POST /api/v1/license/keys`(넣기), `DELETE /api/v1/license/keys/{id 또는 지문}`(없으면 404),
  `GET /api/v1/license/report`.
- 옛 경로 `GET`·`PUT`·`DELETE /api/v1/subscription`은 그대로다(`GET`은 노드 기준일 때 `nodes`·`used_nodes`를, 코어 기준이면
  `nodes` 없이 돌려준다).
- 키 문자열은 클러스터 설정(`Settings.spec.licenses`)에 저장하지만 API(설정 응답, watch, 변경 기록, AI 도구)로는 내보내지
  않는다. 감사 로그와 orbivisord 로그에는 키 id만 남는다.
- **웹.** 관리 › 라이선스(`/settings/license` — 설정 목차의 한 항목, 옛 `/settings/subscription`은 넘긴다): 요약(상태·기준·
  사용/권리·끝·유예·업데이트), 부족 경고, 키 표(admin은 지우기), 키 넣기(붙여 넣기·파일 고르기·끌어 놓기 → "미리 보기"로
  "이 키를 추가하면" 바뀌는 것을 본 뒤 "키 추가"), 클러스터 ID 복사, 사용 보고서 내려받기. 상태가 `active`가 아니거나 90일
  안에 키가 끝나거나 권리가 모자라게 되면 홈의 "확인 필요"에 안내가 선다("7일 동안 숨기기").
- **옛 노드.** 키 넣기·지우기(옛 `PUT`·`DELETE /subscription` 포함)는 모든 노드가 기능 `license-keys`를 알 때만 된다. 아니면
  **409** `cluster_upgrading` — 롤링 업그레이드를 끝낸 뒤 쓴다. enterprise 채널, 텔레메트리 바꾸기도 옛 노드가 있으면 409다.

### 클러스터 ID와 사용 보고서

- **클러스터 ID**는 클러스터를 만들 때의 CA 인증서의 SHA-256 16진수 64자다(`cluster status`의 `ca_fingerprint`에서 `sha256:`을 뺀 것.
  [CA를 교체](cluster.md#ca-교체)하면 지문은 바뀌지만 ID는 그대로다 — `orbivisorctl license report`의 `cluster_id`로 본다).
  폐쇄망에서도 공급자에게 이 값을 보내면 그 클러스터에만 쓰는 키(`cluster_id`)를 받는다.
- **사용량 보고서**(`GET /api/v1/license/report`, `orbivisorctl license report`)는 `{"payload","signature","certificate"}`다.
  `payload`는 JSON(`schema` 1, `cluster_id`, `cluster`, `generated_at`, `version`, `state`, `metric`, `used_nodes`, `used_cores`,
  `entitled`, 키 id·상태, 노드별 소켓·코어)의 base64, `signature`는 그 바이트에 대한 클러스터 CA 키의 ECDSA P-256 SHA-256
  서명(DER)의 base64, `certificate`는 클러스터 CA 인증서 PEM이다. 공급자는 이렇게 확인한다:

  ```bash
  jq -r .payload usage.json | base64 -d > payload.json
  jq -r .signature usage.json | base64 -d > payload.sig
  jq -r .certificate usage.json | openssl x509 -pubkey -noout > ca.pub
  openssl dgst -sha256 -verify ca.pub -signature payload.sig payload.json   # Verified OK
  ```

  위는 CA 키를 잠그지 않은 클러스터의 형식 1이다. [CA 키를 잠근 클러스터](cluster.md#클러스터-ca와-복구-코드)는 형식 2(`schema` 2)를
  낸다: 보고서를 만든 노드의 키로 `orbivisor-usage-report-v2` 줄(줄바꿈까지)과 `payload` 바이트를 이은 것에 서명하고(ECDSA P-256
  SHA-256, r‖s 64바이트의 base64url), `certificate`는 그 노드의 인증서, `ca_certificate`는 그것을 낸 클러스터 CA다. 확인하려면
  `certificate`가 `ca_certificate`로 이어지는지 보고, 그 공개 키로 서명을 확인한다.

### enterprise 채널

`updates.channel=enterprise`는 라이선스가 `active`일 때만 바꿀 수 있다(아니면 **400** `subscription_required`, 이미
enterprise여도 다시 보내면 검사한다). 채널이 enterprise이고 업데이트가 막히지 않았으면 노드마다 orbivisord가 소스 파일
(`Components: enterprise`)과 함께 APT 인증 파일 `/etc/apt/auth.conf.d/oplite.conf`(0600)를 쓴다:

```
# managed by opld; edits are overwritten
machine apt.example.com login <키 id> password <키 문자열의 SHA-256 16진수>
```

키는 `active`인 첫 키(없으면 끝났거나 시작 전이거나 대체된 키 — 유예 동안)다. `machine`은 `apt_url`의 호스트(포트가 있으면
`호스트:포트`)다. 프로토콜 없는 `machine` 항목을 apt는 https에만 쓰므로 `apt_url`이 `http://`면 인증이 가지 않는다. 다른 채널로
바꾸거나 키를 지우거나 유예가 끝나면 orbivisord가 쓴 파일을 지운다(주기 확인 때 다시 맞춘다. 첫 줄의 표시가 없는 파일은
건드리지 않고 경고만). 저장소가 거절하면(401 등) `node updates`의 확인 오류에 보인다. 저장소 쪽 인증 확인은 Orbivisor 밖이다.

### 키 발급

발급 도구 `orbivisor-license`는 패키지에 넣지 않는다. 발급하는 쪽에서 저장소를 빌드해 쓴다.

```bash
cargo build --release -p orbivisor-api --bin orbivisor-license
# 발급 키 쌍(한 번). 비밀 키(PKCS#8 base64 한 줄)는 --out 파일(0600, 있으면 거절)에, 공개 키 base64는 표준 출력에
target/release/orbivisor-license keygen --out license.key
# 노드 기준 구독형 1년
target/release/orbivisor-license issue --key license.key --id acme-2026 --customer 'Acme Corp' \
    --level premium --metric node --quantity 3 --days 365
# 코어 기준 영구형(유지보수 2027-12-31까지), 이 클러스터에만
target/release/orbivisor-license issue --key license.key --id acme-perp --customer 'Acme Corp' \
    --metric core --quantity 64 --term perpetual --support-until 2027-12-31 --cluster-id <클러스터 ID>
# 갱신: 새 키가 2027-01-01에 시작하며 acme-2026을 내린다
target/release/orbivisor-license issue --key license.key --id acme-2027 --customer 'Acme Corp' \
    --metric node --quantity 4 --starts-at 2027-01-01 --days 365 --replaces acme-2026
# 비밀 키 파일의 공개 키(ORBIVISOR_LICENSE_KEYS의 항목)를 다시 보기
target/release/orbivisor-license pubkey --key license.key
```

- `--nodes N`은 `--metric node --quantity N`의 옛 이름이다(이제 opl2를 낸다). 이 판보다 오래된 클러스터에 줄 키는
  `--format opl1`(노드 기준 구독형만)로 낸다.
- 시각(`--starts-at`, `--support-until`)은 `YYYY-MM-DD`(UTC 자정)나 유닉스 초, `--days`는 시작부터의 날 수다(구독형은 필수,
  영구형은 `--support-until` 대신 쓸 수 있다). `--issued-at <유닉스 초>`로 발급 시각을 정한다(기본은 지금). `--replaces`는
  여러 번 또는 쉼표로 준다.
- 틀리면 멈춘다: "give --quantity (or --nodes)", "--days must be at least 1", "give --days for a subscription", "give
  --support-until (or --days) for a perpetual key", 내용이 키 규칙에 맞지 않으면 "invalid license: …".

**빌드 값.** `ORBIVISOR_LICENSE_KEYS`(base64 공개 키를 쉼표로)를 주고 빌드한 orbivisord만 그 키로 서명한 라이선스 키를 믿는다.
주지 않으면 저장소의 개발 키(`crates/orbivisor-types/keys/dev-license.pub`) 하나를 믿는데, 그 비밀 키가 시험 견본
(`crates/orbivisor-types/tests/fixtures/dev-license.key`)으로 저장소에 있어 누구나 키를 만들 수 있다. 그래서 정식 패키지는
반드시 `ORBIVISOR_LICENSE_KEYS`를 주고(`cargo build`와 `build-deb.sh`에 함께), `build-deb.sh`는 이 값이 없으면
`ORBIVISOR_DEV_LICENSE=1`(개발 패키지, CI의 패키지가 이렇다)이 아닌 한 "build-deb: ORBIVISOR_LICENSE_KEYS is not set; …"로
멈춘다. 값이 있으면 항목마다 정규 base64 32바이트 Ed25519 공개 키인지, 하나 이상인지, 개발 키가 없는지, orbivisord 바이너리에
그 값이 그대로 들어 있는지 본다. 빌드 값이 공백뿐이면 없는 것과 같지만, 공백이 아닌 글자가 있는데 풀리는 키가 없으면 어떤
키도 믿지 않는다. 발급 키를 바꿀 때는 옛 공개 키와 새 공개 키를 함께 넣으면 이미 낸 키도 계속 풀린다.

정식 빌드는 **`ORBIVISOR_BUILD_DATE`**(유닉스 초, 없으면 `SOURCE_DATE_EPOCH`)도 `cargo build`에 준다
(예: `ORBIVISOR_BUILD_DATE=$(date +%s)`). 영구형 키의 유지보수 기간 뒤에 만든 빌드를 알아보는 데 쓴다. 값이 없는 개발
빌드는 이 검사를 하지 않는다.

## 텔레메트리

기본으로 꺼져 있다. 켜면 클러스터 리더가 하루에 한 번 사용 보고(수와 버전만)를 보낸다.

```bash
orbivisorctl telemetry preview                     # admin. 지금 보낼 JSON 그대로(꺼져 있어도)
orbivisorctl telemetry enable                      # admin. 저장된 끝점, 없으면 빌드 기본 끝점(ORBIVISOR_TELEMETRY_URL)으로
orbivisorctl telemetry enable --endpoint https://telemetry.example.com/v1/report
orbivisorctl telemetry show                        # enabled, endpoint, id, last sent, last error
orbivisorctl telemetry disable
orbivisorctl telemetry reset-id                    # 보고 id를 새로 만든다
```

- **설정.** `PATCH /api/v1/settings`의 `{"telemetry":{"enabled":true,"endpoint":"https://…"}}`(admin)다. 끝점은
  호스트가 있는 `https://` 주소여야 하고 사용자 정보(`user:pass@`)를 넣을 수 없다(설정은 로그인한 누구나 읽는다.
  아니면 **400** `invalid_request`). `""`를 보내면 지워 빌드 값
  `ORBIVISOR_TELEMETRY_URL`을 쓴다. 켰는데 끝점도 빌드 값도 없으면 **400** `telemetry_endpoint_required`. 처음 켤 때 무작위
  UUID v4 보고 id를 만든다(클러스터 이름·CA와 관계없다). 꺼도 id는 남고, `POST /api/v1/telemetry/reset-id`(admin)가
  새로 만든다. 웹 관리 › 설정 › 일반·업데이트의 텔레메트리 칸은 "활성화…"를 누르면 보낼 JSON(`GET /api/v1/telemetry/preview`, admin)을 대화상자로
  보이고 확인해야 켠다(끝점 입력란에 저장하지 않은 값이 있으면 함께 보낸다).
- **보내기.** 리더가 `[telemetry] tick`마다 확인해, 켜져 있고 마지막 전송(`status.telemetry.last_sent_at`)에서
  `interval`이 지났으면 끝점에 JSON을 `POST`한다(시간 제한 30초, https만, 리다이렉트는 따르지 않는다). 2xx면
  `last_sent_at`을 적고 `last_error`를 지운다. 아니면 `last_error`("HTTP 500 Internal Server Error", 3xx면 "HTTP 307
  Temporary Redirect" 같은 상태, 또는 연결 오류)를 적고 `retry` 뒤에 다시 보낸다. 켜져 있는데 설정 끝점도 빌드 기본
  끝점도 없으면(다른 빌드가 켠 경우) `last_error`가 "no telemetry endpoint: set telemetry.endpoint"다. 마지막 전송
  시각은 Raft에 있어 리더가 바뀌어도 `interval` 전에는 다시 보내지 않는다. 보낸 뒤 그 기록을 쓰지 못해도 같은 리더는
  메모리의 전송 시각으로 다시 보내지 않는다. 다만 다시 보낼 시각과 그 전송 시각은 리더의 메모리에 있어, 실패 뒤
  리더가 바뀌면 새 리더가 곧 다시 보낼 수 있고, 보낸 뒤 기록하기 전에 리더가 바뀌면 새 리더가 한 번 더 보낼 수 있다.
  이 빌드보다 오래된 노드가 남아 있으면 보내지 않는다.
- **프록시.** reqwest가 `HTTPS_PROXY` 환경 변수를 따른다. 패키지의 orbivisord는 systemd 서비스 `orbivisord`이므로
  `systemctl edit orbivisord`로 덮어쓰기 파일에 다음을 넣고 `systemctl restart orbivisord` 한다:

  ```ini
  [Service]
  Environment=HTTPS_PROXY=http://proxy.example.com:3128
  ```

- **보내는 내용**(`schema` 1). 이름, 주소, MAC, 키, 사용자, 고객 이름은 넣지 않는다:

  ```json
  {
    "schema": 1,
    "id": "6f0c3b7e-8d2a-4c1e-9b5f-0a1b2c3d4e5f",
    "sent_at": 1793923200,
    "versions": { "0.2.0": 3 },
    "nodes": { "total": 3, "witness": 1 },
    "arch": { "x86_64": 2 },
    "hypervisor": { "qemu-kvm": 2 },
    "cpus": 64,
    "memory_gib": 251,
    "vms": { "total": 40, "running": 31, "ha": 6 },
    "pools": { "dir": 1, "nfs": 1, "rbd": 1 },
    "networks": { "bridge": 1, "vlan": 2, "vxlan": 1 },
    "security_groups": 3,
    "backup_jobs": 2,
    "imports": { "esxi": 5, "ova": 1 },
    "subscription": "premium"
  }
  ```

  `versions`는 버전별 노드 수(위트니스 포함, 버전을 모르면 `unknown`), `arch`·`hypervisor`·`cpus`·`memory_gib`(MiB 합을
  GiB로 내림)는 위트니스를 뺀 노드, `vms.running`은 지금 도는 VM, `vms.ha`는 HA를 켠 VM이다. `pools`는 백엔드 종류
  (`dir`, `nfs`, `lvm-thin`, `zfs`, `rbd`, `lvm-shared`), `networks`는 VXLAN이면 `vxlan`, 아니고 VLAN 태그가 있으면
  `vlan`, 그 밖은 `bridge`, `imports`는 가져오기의 원본 종류(`ova`, `esxi`)별 수다. `subscription`은 서명이 맞는
  라이선스 키의 수준(끝나도), 키가 없거나 서명이 맞지 않으면 `none`이다.

설정(노드마다, 생략하면 아래 기본값):

```toml
[telemetry]
tick = "60s"         # 리더가 보낼 때가 됐는지 보는 간격
interval = "24h"     # 보고 간격
retry = "1h"         # 보내지 못한 뒤 다시 보내기까지
# ca_file = "/etc/orbivisor/telemetry-ca.pem"   # 시스템 루트에 더해 믿는 CA 인증서(PEM, 여럿 가능). 사설 수집 서버에 쓴다.
#                                         # 읽지 못하거나 인증서가 없으면 orbivisord가 시작하지 않는다
```

수집 서버는 Orbivisor 밖이다. 끝점의 기본값은 빌드할 때 `ORBIVISOR_TELEMETRY_URL`로 넣는다(없으면 기본 끝점이 없다).
