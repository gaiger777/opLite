# 계획 138 설계: 노드·VM 로그 화면과 "원인 찾기"

## 문제(사용자, 2026-12-19)

"노드의 Orbivisor 로그와 VM 로그를 볼 수 있는 화면, 그리고 장애가 났을 때 어디를 봐야 하는지 원인을 찾아 주는 화면이 필요."
2026-12-19 승인: 설계 ①~④ 그대로 + 로컬 LLM "요약·원인 추정" 단추 넣기.

지금 모습:

- orbivisord는 tracing으로 stdout → journald에만 쓴다(`crates/orbivisord/src/main.rs:105-112`). 읽는 API가 없다 — 노드에 SSH로 들어가
  `journalctl -u orbivisord`를 봐야 한다.
- QEMU stderr는 `{run_dir}/vm/.../qemu.log`에 쓰이는데 켤 때마다 덮어쓴다(`crates/orbivisor-driver/src/qemu.rs:480-500`). 지난 실행의
  실패 까닭이 다음 켜기에서 사라진다.
- 보통 VM은 직렬 콘솔 기록이 없다(VNC뿐) — 부팅이 멈춘 곳을 나중에 볼 수 없다.
- 경보·감사·작업 실패 까닭·설정 바뀜 기록·노드 상태 기록은 있지만 화면마다 흩어져 있어, 장애 때 무엇부터 볼지 운영자가 안다고 가정한다.

## 범위

1. 노드 상세 **로그** 탭 — 정해진 로그 출처만(아래 표), 수준·시간·찾기·따라 보기.
2. VM 상세 **로그** 탭 — QEMU 로그 이번·지난 실행, 직렬 콘솔 기록(크기 제한).
3. **원인 찾기** 화면 — 경보·실패 작업·노드·VM에서 연다. 앞뒤 15분의 사건을 한 줄 시간표로 모으고, 증상별 점검 순서를 자동으로 확인해
   "여기를 보세요"를 링크와 함께 보인다.
4. **요약·원인 추정**(AI 도우미가 켜진 곳만) — 원인 찾기 결과를 AI 도우미(계획 84·125, 로컬 Ollama 권장)에게 넘겨 요약·추정을 받는다.
5. 보안(아래 §보안).

범위 밖: 지원 묶음 zip 내려받기, 로그를 클러스터 밖(syslog·Loki)으로 보내기, 로그 보관 기간 설정, Windows 이벤트 로그.

## 1. 노드 로그

### 출처(고정 목록 — 사용자가 유닛 이름을 줄 수 없다)

| id | 화면 이름 | journalctl 인자 |
|---|---|---|
| `orbivisord` | Orbivisor | `-u orbivisord` |
| `kernel` | 커널 | `-k` |
| `network` | 네트워크(OVN·OVS) | `-u ovn-controller -u ovn-northd -u ovs-vswitchd -u ovsdb-server` |
| `storage` | 저장소(잠금·iSCSI·다중 경로) | `-u sanlock -u wdmd -u iscsid -u multipathd` |
| `ceph` | Ceph | `-u 'ceph-*'`가 아닌, 노드에 있는 `ceph-mon@*`·`ceph-osd@*`·`ceph-mgr@*` 유닛을 systemd에서 찾아 넘긴다 |
| `system` | 시스템(부팅·systemd) | `-u systemd -u NetworkManager -u chronyd` |

없는 유닛은 journalctl이 조용히 빈 결과를 준다. 출처 목록은 API로 준다(`GET /nodes/{node}/logs/sources`) — 각 출처에 `available`(노드가
그 유닛을 가졌는지).

### 읽기

- 데몬이 `journalctl -o json --no-pager --output-fields=...` 를 **인자 배열**로 부른다(셸 없음). 인자: 출처 인자 + `-S`/`-U`(RFC 3339 →
  journalctl 형식으로 데몬이 바꿈) + `-p`(수준: error·warning·info·debug → 3·4·6·7) + `-n limit`(기본 200, 많아야 1000) +
  `--after-cursor`/`--cursor`(따라 보기·더 보기). 찾기 글은 journalctl에 넘기지 않고 데몬이 받은 줄에서 **글자 그대로 포함**으로 거른다
  (정규식 아님, 대소문자 무시, 많아야 200자).
- 줄 하나: `{at, level, unit, pid?, message, cursor}`. message는 많아야 8 KiB(넘으면 자르고 `truncated: true`).
- 따라 보기: 웹이 2초마다 마지막 `cursor` 뒤를 묻는다(SSE·웹소켓 없음 — 새 길 없이 기존 API 규칙 그대로).
- 다른 노드: 기존 peer RPC 꼴(`ReadAudit` — `crates/orbivisor-peer/src/audit.rs`, `AuditSource` trait, fan_out)을 따라 `ReadLogs` RPC를
  더한다. 요청을 받은 노드가 대상 노드로 넘긴다. 대상이 꺼져 있으면 503 `node_unreachable`.
- journald가 없는 곳(macOS 개발 노드 `hvf`)은 409 `logs_unavailable`.
- 기능 상수 `node-logs`(섞인 판에서 옛 노드로 넘기지 않음 — 옛 노드면 409 `node_too_old`).

### 화면

노드 상세에 **로그** 탭(탭 차례: … 네트워크 다음). 위 줄: 출처 고르기(단추 묶음), 수준(오류·주의 이상·정보 이상·전부, 기본 주의 이상),
시간(지난 15분·1시간·6시간·24시간·직접), 찾기 칸, **따라 보기** 켜기, 새로 읽기. 본문: 고정폭 글 목록(시간 · 수준 표 · 유닛 · 글),
오류는 빨강 표, 주의는 노랑 표(색만으로 알리지 않음 — "오류"·"주의" 글자). 맨 아래 "더 앞 보기". 줄을 누르면 글 전체·복사.
비었을 때: "이 시간에 이 수준 이상의 로그가 없습니다."

## 2. VM 로그

- **QEMU 로그 돌리기**: 켤 때 `qemu.log`가 있으면 `qemu.log.1`로 옮기고(앞 `.1`은 지움) 새로 쓴다. 이번·지난 실행 둘을 둔다.
- **직렬 콘솔 기록**: VM에 직렬 포트가 이미 있으면(aarch64 virt의 pl011, x86에서 직렬 포트를 단 VM) 그 chardev에 `logfile=serial.log,logappend=off`를
  단다. 직렬 포트가 없는 VM에 새 장치를 더하지 않는다(게스트가 보는 하드웨어·라이브 이동 호환이 바뀌므로). 기록은 켤 때 돌린다(`serial.log.1`).
  크기: 데몬의 VM 점검 주기마다 4 MiB를 넘으면 뒤 2 MiB만 남긴다(복사 후 자르기). 기능 상수 `vm-serial-log`.
- **읽기**: `GET /vms/{vm}/logs?kind=qemu|qemu_previous|serial|serial_previous&tail_bytes=` — VM이 있는 노드에서 끝 쪽만(기본 64 KiB,
  많아야 1 MiB). 다른 노드는 peer RPC `ReadVmLog`. 파일이 없으면 빈 글과 `exists: false`. 경로는 VM id로 데몬이 만든다(요청에 경로 없음).
- **화면**: VM 상세 **로그** 탭. 고르기: QEMU(이번 실행)·QEMU(지난 실행)·직렬 콘솔(이번)·직렬 콘솔(지난). 고정폭 본문, 새로 읽기,
  따라 보기(도는 VM, 2초), 내려받기(.txt — 받은 글 그대로). 직렬 포트가 없는 VM: "이 VM에는 직렬 포트가 없어 콘솔 기록이 없습니다."

## 3. 원인 찾기

### 여는 곳

경보 상세·경보 행 메뉴, 실패한 작업 서랍, 노드 상세(머리 메뉴), VM 상세(머리 메뉴)에서 **원인 찾기**. 주소 `/diagnose?kind=vm|node|task|alert&id=…`.

### API

`GET /diagnose?kind=&id=&at=`(at 없으면 대상의 사건 시각: 경보 시작·작업 끝·지금) → 

```
{ target{kind,id,name}, symptom, at, window{from,to},
  timeline: [{at, source: alert|task|audit|config|node_state|log, level, title_code, params, text, href}],
  checks:   [{id, title_code, state: ok|problem|unknown|skipped, detail_code, params, text, href}] }
```

- 시간표: `at` 앞뒤 15분의 경보(대상과 그 노드), 작업(실패·취소 우선), 감사 기록(설정 바꾸기·전원 동작), 설정 바뀜 기록, 노드 상태 바뀜
  (온라인·오프라인·유지보수), 대상 노드 로그의 **오류 줄**(orbivisord·storage·network, 많아야 50줄). 시각 순. 부르는 사용자가 볼 수 없는
  객체는 빼고(기존 볼 권한 거르기), 볼 수 없는 노드 로그 줄은 넣지 않는다.
- 증상(symptom): 대상과 상태로 고른다 — `vm_wont_start`(꺼진 VM + 실패한 시작 작업), `vm_stopped_unexpectedly`, `migration_failed`,
  `node_offline`, `ha_restart`, `backup_failed`, `storage_problem`, `network_problem`, 모르면 `general`.
- 점검 순서(규칙 — 서버 코드에 표로 둔다). 예:
  - `vm_wont_start`: ① 작업 실패 까닭(코드·첫 줄) ② QEMU 로그 지난 실행의 오류 줄 ③ 노드 메모리·CPU 여유 ④ 디스크 볼륨·풀 상태(준비·가득·잠금)
    ⑤ 네트워크(NIC가 붙을 네트워크·포트 상태) ⑥ 노드 상태(온라인·유지보수) ⑦ 라이선스·한도
  - `node_offline`: ① 마지막으로 본 때·펜싱 기록 ② 정족수 ③ 같은 때의 다른 노드 경보 ④ 전원(PDU·IPMI 기록) ⑤ 네트워크 링크 경보
  - `migration_failed`: ① 작업 까닭 ② 대상 노드 여유 ③ 이동 네트워크 속도·끊김 ④ CPU 모델 호환 ⑤ 로컬 ISO·GPU·기밀 VM
  - `backup_failed`·`storage_problem`·`network_problem`·`ha_restart`도 같은 꼴(구현 계획에서 확정).
  각 점검은 기존 상태에서 바로 읽을 수 있는 것만(새 측정 없음). 읽지 못하면 `unknown`(까닭 글), 증상에 맞지 않으면 `skipped`.
- 권한: 대상을 볼 수 있으면(system.read) 열 수 있다. 노드 로그 줄과 QEMU 로그 점검은 각각 아래 로그 권한이 있을 때만 넣고, 없으면
  그 점검은 `skipped`("로그를 볼 권한 없음").

### 화면

`/diagnose` 한 화면. 머리: 대상 이름·증상 글("VM web이 켜지지 않음")·시각. 왼쪽(넓은 화면) **점검 순서**: 번호·상태 표(문제/정상/모름/건너뜀,
글자와 함께)·한 줄 까닭·"보기" 링크(작업 서랍·로그 탭의 그 시각·노드·풀). 첫 `problem`을 펼쳐 둔다. 오른쪽 **앞뒤 15분**: 시간표(위가 이른 것),
갈래 고르기(경보·작업·변경·노드·로그). 휴대폰은 위아래. 전부 정상이면 "자동 점검에서 문제를 찾지 못했습니다 — 시간표와 로그를 보세요."

## 4. 요약·원인 추정(AI)

- AI 도우미가 설정되어 있고(계획 84 `ai` 설정 켜짐) 사용자가 AI 도우미를 쓸 수 있을 때만 단추가 보인다.
- 누르면 AI 도우미 창을 열고 "이 장애를 요약하고 가장 그럴듯한 원인과 다음에 볼 곳을 알려 줘" 질문으로 대화를 시작한다. 도우미에는 새 읽기
  도구 `diagnose`(위 API를 같은 권한으로 부름)와 `read_logs`(노드 로그 오류 줄·VM QEMU 로그 끝, 많아야 200줄)를 더한다 — 도구 결과는 기존
  가리기(`ai/redact.rs` — IP·MAC·사용자·이름 가명, 자유 글은 `untrusted_text`)와 근거(`ai/evidence.rs`)를 그대로 지난다. 로그 글은 자유 글로
  다룬다(프롬프트 주입 방어).
- 공급자가 클러스터 밖(OpenAI 호환 원격)이면 단추 옆에 "로그 일부가 {공급자}로 갑니다"를 보인다. 로컬(Ollama)이면 "클러스터 밖으로 나가지 않음".
- 도우미 답은 추정임을 밝힌다(기존 도우미 답 꼴 그대로).

## 보안

- 노드 로그: 그 노드의 `cluster.admin` 상당 권한(기존 노드 설정을 바꾸는 권한과 같은 검사 — 구현 계획에서 실제 함수 확인). 로그에는 다른
  사용자의 VM 이름·IP·경로가 섞이므로 보기 권한만으로 열지 않는다.
- VM 로그: 그 VM의 `vm.console`(직렬 콘솔 글은 콘솔 화면과 같은 내용).
- 출처는 고정 목록(유닛 이름·경로·journalctl 인자를 요청이 정하지 못함). 찾기는 글자 포함만(정규식·셸 없음). 시간·개수 상한.
- 비밀 같은 값 가림: 줄마다 `password=`·`passwd`·`token=`·`secret=`·`Authorization:`·`api_key`·`-----BEGIN … PRIVATE KEY-----`·
  `AQ[A-Za-z0-9+/]{38}==`(cephx 키) 뒤 값을 `••••`로 바꿔 보낸다(API·AI 도구 모두). 시험으로 지킨다.
- 로그 읽기는 감사 기록(`node.logs.read`·`vm.logs.read` — 대상·출처·시간 범위, 글 내용은 넣지 않음). 따라 보기는 처음 한 번만 기록.
- 직렬 로그 파일은 0600, 소유 root. 원인 찾기는 새 쓰기 없음.
- 속도 제한: 사용자마다 로그 읽기 초당 5회(따라 보기 2초 주기 여럿을 견딤).

## 나눔(하위 계획)

- 138-1 노드 로그: peer RPC `ReadLogs`·API 두 개·가림·감사·노드 로그 탭.
- 138-2 VM 로그: QEMU 로그 돌리기·직렬 기록·크기 줄이기·API·VM 로그 탭.
- 138-3 원인 찾기: `/diagnose` API·증상 규칙·점검·시간표·화면·여는 곳 링크.
- 138-4 AI: 도구 `diagnose`·`read_logs`·단추·외부 공급자 알림.
- 138-5 문서(docs/guide)·lab 확인(일부러 VM 켜기 실패 만들기: 없는 ISO 풀·메모리 부족)·화면 사진.

## 시험

- 단위: journalctl 인자 만들기(출처·수준·시간·커서), JSON 줄 읽기, 찾기 거르기, 가림 규칙, 로그 돌리기, 크기 줄이기, 증상 고르기, 점검 규칙.
- API: 권한(보기만 있는 사용자 403, vm.console 없는 사용자 403), 모르는 출처 400, 섞인 판 409, 감사 기록, 원인 찾기의 볼 수 없는 객체 빼기.
  journalctl은 가짜 실행기(`CommandRunner`)로.
- 웹: 탭·고르기·따라 보기·빈 상태·원인 찾기 화면·AI 단추 보이기 조건·외부 공급자 알림.
- lab: 실제 journald·QEMU로 두 노드에서 다른 노드 로그 읽기, 켜기 실패 VM의 원인 찾기 첫 문제가 맞는지.
