# 클러스터 운영

제어부 가용성, 앞단 프록시·VIP, API 인증서(ACME), 대규모 클러스터, 다중 링크, 노드 유지보수, 클러스터 CPU 기준, 호스트 준비(예약·전용 CPU와 hugepages), 지표 기록·대시보드, 알림, Prometheus. 처음 보는 사람은 [README](../../README.md)의 빠른 시작부터.
GPU 노드 준비(IOMMU·vfio·NVIDIA vGPU·MIG)·GPU 풀·노드 그룹은 [GPU](gpu.md)에.

- [제어부 가용성](#제어부-가용성)
- [앞단 프록시와 VIP (API 가용성)](#앞단-프록시와-vip-api-가용성)
- [API 인증서(ACME)](#api-인증서acme)
- [클러스터 이름 바꾸기](#클러스터-이름-바꾸기)
- [클러스터 CA와 복구 코드](#클러스터-ca와-복구-코드)
- [저장된 비밀 잠그기](#저장된-비밀-잠그기)
- [노드 2대 자동 넘겨받기](#노드-2대-자동-넘겨받기)
- [대규모 클러스터](#대규모-클러스터)
- [클러스터 통신 다중 링크](#클러스터-통신-다중-링크)
- [노드 유지보수와 비우기](#노드-유지보수와-비우기)
- [클러스터 CPU 기준](#클러스터-cpu-기준)
- [호스트 준비: 예약·전용 CPU와 hugepages](#호스트-준비-예약전용-cpu와-hugepages)
- [지표](#지표)
- [알림](#알림)
- [Prometheus](#prometheus)

## 제어부 가용성

API·작업·느린 디스크가 Raft 하트비트와 HA 리스 갱신을 늦춰 멀쩡한 노드가 강제 차단되지 않게, orbivisord는 한
프로세스 안에서 일을 서로 다른 스레드에 나눈다([설계 문서](../superpowers/specs/2026-11-11-availability-scale-design.md) §3·§11).

| 실행기·스레드 | 스레드 이름 | 도는 것 |
|---|---|---|
| `core`(2개 고정) | `orbivisor-core` | Raft, 노드 간 서버(모든 연결의 TLS·HTTP/2 처리와 Raft·리스·전달 요청), 다른 노드로 가는 Raft·리스·전달 연결, HA 리스 갱신, HA 복구(리더), 노드 감시, 제어 소켓 |
| `api` | `orbivisor-api` | HTTPS API(웹 콘솔·watch 포함) |
| `work` | `orbivisor-work` | reconciler, 작업(Task) 실행기, 스케줄러, 정리, 지표, 풀, 텔레메트리, 원격 확인, 업데이트, 노드 간 서버가 받은 무거운 요청의 처리기(들어오는 마이그레이션, 콘솔 중계, UEFI 변수, 감사 로그·지표 읽기), 다른 노드로 가는 콘솔·마이그레이션·감사·지표 연결 |
| OS 스레드 | `orbivisor-watchdog` | HA watchdog 장치 쓰다듬기(1초마다, 실행기가 막혀도 리스 규칙대로) |
| OS 스레드 | `orbivisor-store` | 클러스터 저장소(redb)의 쓰기와 fsync, 차례대로 하나씩 |
| OS 스레드 | `orbivisor-notify` | 실행기 확인과 systemd 알림 |

```toml
# /etc/orbivisor/orbivisord.toml (노드마다, 생략하면 아래 기본값)
[runtime]
# api_threads = 4     # api 실행기의 작업자 수(기본: CPU 수의 절반, 최소 2)
# work_threads = 4    # work 실행기의 작업자 수(기본: CPU 수의 절반, 최소 2)
# store_cache_mib = 64 # 클러스터 저장소(cluster.redb) 페이지 캐시(기본: 물리 메모리의 1/64, 32~256 MiB). 상태가 수백 MB인 큰 클러스터는 올린다
```

- **노드 간 연결.** 노드 간 서버의 연결마다의 TLS·HTTP/2 처리는 `core`에서 돈다. 그래서 콘솔의 VNC 바이트와
  UEFI 변수 조각을 틀에 넣고 암호화하는 일은 `core` 스레드가 하고, `work`에서는 그 요청의 처리기만 돈다. 팔로어가
  리더에게 전달하는 큰 API 쓰기도 `core`의 연결로 가므로 `core`에서 암호화된다. 다른
  노드로 가는 연결은 둘로 나눈다: Raft·리스 갱신·리더 전달·생존 확인은 `core`의 연결, 콘솔·마이그레이션 보내기·UEFI
  변수·감사 로그·지표 읽기는 `work`의 연결이다(처음 연 쪽 실행기와 관계없이). 노드 간 연결을 여러 망으로 잇는
  것은 아래 [클러스터 통신 다중 링크](#클러스터-통신-다중-링크)(계획 49)다. 대량 전송용 포트를 따로 두는 것은 아직 없다.
- **systemd watchdog.** 유닛(`orbivisord.service`)은 `Type=notify`, `NotifyAccess=main`, `WatchdogSec=30s`,
  `WatchdogSignal=SIGKILL`이다. orbivisord는 시작이 끝나면 `READY=1`을 보낸다(클러스터에 속하지 않은 노드는 제어
  소켓을 열었을 때, 멤버는 작업 실행기가 이전 프로세스의 고아를 정리하기 직전과 API가 듣기 시작했을 때, 위트니스는
  노드 간 서버가 떴을 때). 고아 정리는 정족수가 없으면 지우기마다 10초까지 기다리므로, 클러스터 전체를 다시 켤 때
  시작 제한(90초)에 걸리지 않게 그 전에 보낸다. `orbivisor-notify` 스레드가 10초(`WATCHDOG_USEC`의 1/3, 1초~10초)마다
  세 실행기에 빈 작업을 보내 `core`와 `api`가 2초(간격의 절반이 더 짧으면 그만큼) 안에 돌리면 `WATCHDOG=1`을 보낸다.
  늦으면 보내지 않고 경고("runtimes did not run a task within 2s; not petting the systemd watchdog", 늦은 실행기
  이름)를 남긴다. `work`만 늦으면 경고("…; still petting the systemd watchdog")만 남기고 계속 보낸다(데몬을 다시
  띄우는 동안 HA VM이 있는 노드가 재부팅될 수 있으므로 리스와 API가 도는 한 끄지 않는다). `core`나 `api`가 20초 넘게
  막히면 쓰다듬기가 30초 넘게 끊겨 systemd가 orbivisord를 SIGKILL로 끝내고(코어 덤프로 늦어지지 않게, 진단은 경고
  로그로) 2초 뒤 다시 띄운다(`Restart=on-failure`, `RestartSec=2`. 60초에 10번까지 — `StartLimitIntervalSec=60`·
  `StartLimitBurst=10`). `KillMode=process`라 VM은 그대로 돌고, 다시 뜬 orbivisord가 VM에
  다시 붙는다. `systemctl status orbivisord`가 `activating`에 머물면 `READY=1`이 아직 오지 않은 것이다(로그를 본다).
- **HA watchdog과의 관계.** HA watchdog 장치(노드 재시작)는 HA VM이 도는데 리스를 잃었을 때의 것이고, systemd
  watchdog(데몬 재시작)은 데몬이 멈췄을 때의 것이다. 데몬이 다시 시작되는 동안 HA VM이 있으면 장치 쓰다듬기도
  멈춘다(죽은 프로세스가 닫은 장치의 타이머는 그대로 돈다). 새 프로세스가 장치를 다시 열면(arm) Linux 드라이버가
  타이머를 다시 시작하므로, 마지막 쓰다듬기부터 다시 arm하기까지가 `watchdog_timeout_secs`(기본 `fast` 10초, `safe` 30초)보다
  짧아야 노드가 재시작되지 않는다. 그 사이에 드는 것: 죽은 프로세스 뒤의 `ExecStopPost`(`orbivisord --release-vips`, VIP 떼기),
  `RestartSec`(2초), 프로세스 시작과 클러스터 저장소 열기, 도는 VM마다
  차례로 QMP에 다시 붙기(VM 수에 비례, 붙지 못하는 VM은 하나에 5초까지), 첫 리스 갱신(리더가 있어야 한다),
  reconciler가 도는 HA VM에 붙으며 하는 arm. `fast`에서는 `RestartSec`을 빼면 약 8초가 남고 나머지가 그 안에 들어야 하므로 HA VM이
  많은 노드는 배포 뒤 이
  시간을 재 보고, 넘으면 `profile = "safe"`(또는 `watchdog_timeout_secs`만 늘림)를 둔다. systemd의 `WatchdogSec=30s`는 그대로다 —
  `core`가 `fence_after_secs`(10초)보다 오래 막히면 리스가 먼저 끝나 HA VM 강제 차단(장치 제한 10초 뒤 노드 재시작)이 데몬 재시작보다
  먼저 온다.
- **Raft가 멈추면.** 저장소 쓰기가 실패하거나 저장소 스레드가 멈춰 Raft(openraft)가 멈추면 orbivisord는
  "Raft stopped: …"로 0이 아닌 코드로 끝나고 systemd가 다시 띄운다(API만 답하는 채로 남지 않는다).
- **느린 디스크.** 저장소 쓰기는 `orbivisor-store` 스레드에서 하므로 fsync가 실행기 스레드를 막지 않는다. 다만
  Raft(openraft)는 자기 로그 쓰기가 끝나기를 기다리므로, 디스크가 아주 느린 노드의 Raft 루프는 멈춘다. 그 노드가
  팔로어면 그 노드만 멈칫하고(선거를 시작할 수 있다) 다른 노드는 영향을 받지 않는다. 그 노드가 **리더**면 리더의
  Raft 루프가 멈춰 리스 갱신에 필요한 리더 확인(`confirm_leader`)이 실패하므로 **모든 노드의 리스 갱신이 실패**하고,
  다른 노드가 선거로 리더가 된 뒤에 회복한다.
- **끄기.** 장애를 조사하느라 systemd watchdog을 잠시 끄려면 `systemctl edit orbivisord`로 `[Service]`에 `WatchdogSec=0`을
  둔다.
- **시험.** `cargo test -p orbivisord --features starve-it --test starve`가 orbivisord 셋의 리더의 `api` 실행기를 15초 동안 막고
  그동안 리더·임기가 그대로이고 모든 노드의 리스 나이가 3초 미만이며 `WATCHDOG=1`이 멈추는지 본다. `starve-it`
  기능은 시험 빌드에만 있는 고리(`[test] block_api_ms`, 제어 소켓의 `/v1/test/…`)를 넣으므로 배포 빌드에 켜지 않는다.

### 정족수를 잃었을 때 되살리기

투표 멤버 과반을 영영 잃었거나(셋 중 둘의 디스크가 죽음), 리더가 새 투표 멤버를 올리는 중(공동 구성 — 옛 구성과 새 구성 모두의
과반이 필요)에 리더를 영영 잃으면 Raft는 새 리더를 뽑지 못한다. 쓰기는 모두 막히고 읽기는 남은 노드의 마지막 상태다. 그 노드가
돌아올 수 있으면 돌려놓는 것이 먼저다. 돌아올 수 없으면 손으로 남은 노드 하나를 유일한 투표 멤버로 만든다(계획 111-4 — etcd
`--force-new-cluster`, Proxmox `pvecm expected 1`과 같은 자리):

```bash
# 1. 남은 노드마다 멈추고 지금 상태를 본다(바꾸지 않음): 마지막 로그(임기·번호)·투표·투표 멤버(joint면 두 구성)·learner
systemctl stop orbivisord
orbivisord recover-quorum
# 2. 마지막 로그가 가장 긴(번호가 가장 큰) 노드 하나에서만
orbivisord recover-quorum --yes      # cluster.redb를 cluster.redb.before-recover-<시각>으로 베낀 뒤 고친다
systemctl start orbivisord           # 혼자 과반 → 리더, 앞의 커밋되지 않았던 항목까지 커밋
# 3. 나머지 노드를 켠다: learner로 따라잡고 투표 멤버 관리가 다시 올린다
```

- 데몬이 돌고 있으면 `cluster.redb`를 열지 못해 거절한다(먼저 멈춘다). 이 노드가 저장된 멤버십에 없으면 거절한다.
- 고친 노드보다 **더 긴 커밋된 로그**를 가진 노드가 돌아오면 로그가 맞지 않아 따르지 못한다 — 그 노드는 데이터 디렉터리를 옆으로 옮기고
  새 조인 토큰으로 다시 합류한다. 그래서 1번에서 가장 긴 노드를 고른다. 고친 노드가 갖지 못한 마지막 쓰기는 잃는다(정족수를 잃은 값).
- 시험: `crates/orbivisor-cluster/tests/recover.rs`(셋 중 둘을 멈추고 남은 하나를 고침 → 리더·쓰기, 앞 자료 그대로, 돌아온 노드가 따라잡음),
  `recover.rs` 단위 시험(끊긴 공동 구성 위에서도 한 투표 멤버로). 실험실 노드에서는 돌리지 않았다.

## 앞단 프록시와 VIP (API 가용성)

모든 노드가 같은 API를 연다: 읽기는 받은 노드의 복제본에서, 쓰기는 리더로 전달된다. 그래서 브라우저·CLI·자동화가
한 노드 주소 대신 **로드 밸런서(HAProxy 등)나 VIP**를 부르게 하면 노드 하나가 죽어도 API가 이어진다. 이 절의 기능은
그 앞단을 위한 것이다([설계 문서](../superpowers/specs/2026-11-11-availability-scale-design.md) §4·§13).

### 헬스 체크

`GET /api/v1/health`는 인증 없이 부른다. 기본(`?ready`)은 이 노드에 요청을 보내도 되는지 보고 200이나 503(같은 모양,
실패한 확인은 `failed`)으로 답한다. `?live`는 프로세스가 답하는지만 보고 늘 200이다(쿠버네티스의 liveness). 로그인하지
않은 요청에는 `status`·`failed`만 답하고, 로그인(세션·API 토큰)하면 노드 id·리더 같은 자세한 상태도 답한다.

```bash
curl -s --cacert ca.pem https://node1:8006/api/v1/health
# {"status":"ok","failed":[]}
curl -s --cacert ca.pem -H "Authorization: Bearer $TOKEN" https://node1:8006/api/v1/health
# {"status":"ok","node":"…","leader":"…","quorum":true,"apply_lag_ms":0,"lease":"none",
#  "runtimes":"ok","maintenance":false,"api":true,"failed":[]}
curl -s --cacert ca.pem 'https://node1:8006/api/v1/health?live'
```

| `failed` 항목 | 뜻 |
|---|---|
| `quorum` | 리더를 모르거나, 리더인데 과반수가 5초 넘게 답하지 않았다 |
| `apply_lag` | 이 노드가 받은 로그를 5초 넘게 적용하지 못했다(어림: 리더보다 뒤처져 아직 받지 못한 로그는 보지 못한다) |
| `lease` | HA 강제 차단(`[ha] fencing`)을 쓰는데 리스가 fresh가 아니다 |
| `runtimes` | 마지막 실행기 확인(10초마다)에서 `core`나 `api`가 늦었다("제어부 가용성"). 한 번 늦으면 다음 확인까지 10초 동안 503이다 |
| `maintenance` | 노드가 유지보수(비우기) 중이다 |
| `role` | 노드가 `api` 역할이 아니다 |

### API 노드

앞단이 부를 노드를 노드 역할 `api`로 정한다. 기본은 위트니스가 아닌 모든 노드다. 노드가 많으면 장애 영역마다
고르게 3~5대만 두고 나머지는 `none`으로 둔다(그 노드의 `?ready`가 503이 되어 앞단이 저절로 뺀다). 역할을 바꾸려면
모든 노드가 이 판 이상이어야 한다.

```bash
orbivisorctl node roles node4 none      # "node node4: roles none"
orbivisorctl node roles node4 api
orbivisorctl node roles node4 default   # 기본으로(위트니스가 아니면 api)
orbivisorctl node list                  # ROLES 열
orbivisorctl cluster api-endpoints      # NAME ADDRESS ZONE(노드 레이블 zone, 없으면 -)
orbivisorctl cluster api-endpoints -o haproxy
# server node1 10.0.0.11:8006 check ssl verify required ca-file /etc/haproxy/orbivisor-ca.pem
# server node2 10.0.0.12:8006 check ssl verify required ca-file /etc/haproxy/orbivisor-ca.pem
orbivisorctl cluster ca > /etc/haproxy/orbivisor-ca.pem   # 클러스터 CA(PEM). 프록시가 노드 인증서를 확인한다
```

노드를 더하거나 빼면 `-o haproxy`로 다시 만들어 넣는다(또는 HAProxy 런타임 API·DNS `server-template`). API는
`GET /api/v1/cluster/api-endpoints`(로그인 필요)다.

### 세션 공유

웹 로그인 세션은 Raft(클러스터 저장소)에 있어 앞단이 어느 노드로 보내도 이어진다. 고정 연결(sticky)이 필요 없고, 노드가
죽어도 다시 로그인하지 않는다. 저장하는 것은 쿠키 값의 SHA-256뿐이다. 로그아웃·만료·비밀번호 변경·사용자 비활성화는
모든 노드에 곧바로 반영된다. 정족수가 없을 때(장애 중)는 로컬 사용자 로그인이 그 노드에서만 쓰는 세션으로 된다(경고 로그).
한 사용자의 세션은 32개까지이고, 넘으면 가장 오래된 세션이 끝난다. 그 노드에서만 쓰는 세션(정족수가 없을 때나 옛 노드가
남았을 때 만든 것)을 다른 노드에서 로그아웃하면 Raft에 로그아웃 표시를 남겨 그 노드에서도 끝난다(표시는 12시간 뒤 지운다).
로그아웃은 인증 없이 부르므로 표시는 2,000개까지이고, 표시를 쓰는 로그아웃(어디서도 찾지 못한 쿠키)은 로그인 실패처럼
IP마다 센다. 막힌 IP의 로그아웃은 표시 없이 쿠키만 지운다(응답은 그대로 204).

알려진 한계:
- 정족수가 없는 소수 쪽 노드는 그 노드가 가진 옛 사용자 정보로 로그인을 받는다. 다른 쪽에서 비밀번호를 바꿨거나 사용자를
  비활성화했어도 그 노드가 따라잡을 때까지는 옛 비밀번호로 로그인된다(그 세션은 그 노드에서만).
- 로그인 시도 제한([로그인과 세션](access.md#로그인과-세션))은 노드마다 따로 센다. 앞단이 요청을 여러 노드로 나누면 노드 수만큼 더
  시도할 수 있다.

### 믿는 프록시와 허용 출처

프록시 뒤에서는 연결 주소가 프록시라서 감사 로그와 로그인 시도 제한이 프록시 주소를 본다. 믿는 프록시를 적으면 그
주소에서 온 요청의 `X-Forwarded-For`(클라이언트 주소, 오른쪽부터 믿지 않는 첫 주소)와 `X-Forwarded-Host`·
`X-Forwarded-Proto`(같은 출처 검사, OIDC 콜백 주소)를 믿는다. 적지 않으면 아무 헤더도 믿지 않는다.

```toml
# /etc/orbivisor/orbivisord.toml (API 노드마다)
[api]
trusted_proxies = ["10.0.0.0/24", "192.0.2.10"]
```

웹 포털을 API와 **다른 호스트 이름**에 두면 그 출처를 허용 출처로 적는다(관리자). 그 출처의 쿠키 요청에 CORS로 답하고,
그 출처에서 로그인하면 세션 쿠키가 `SameSite=None; Secure`다. 비우면 지금처럼 같은 출처만이다. 비우지 않으려면 모든
노드가 이 판 이상이어야 한다. 허용 출처는 `https://`만 된다(개발용 `http://localhost`·`127.0.0.1`·`[::1]`은 예외).
허용 출처를 쓰면 쿠키가 다른 사이트의 요청에도 붙을 수 있으므로, 쿠키로 인증한 쓰기 요청(GET·HEAD가 아님)과 WebSocket이
`Origin` 없이 `Sec-Fetch-Site`로 다른 사이트(`same-origin`·`same-site`·`none`이 아님)라고 알리면 받지 않는다. 그 헤더를
보내는 브라우저는 쓰기에 `Origin`도 보내므로, 둘 다 없는 브라우저 밖의 클라이언트(`orbivisorctl login`, curl)는 그대로
된다. 로그아웃도 같은 출처나 허용 출처에서만 받는다.

```bash
orbivisorctl settings set web_origins=https://portal.example.com
orbivisorctl settings set web_origins=          # 같은 출처만
```

다른 호스트의 포털에서 OIDC로 로그인하면 로그인이 끝난 뒤 API 호스트의 `/`로 돌아간다(포털로 돌아가지 않는다). 포털과
API를 같은 호스트 이름에 두면(아래 쿠버네티스 예) 이 문제가 없다.

### API 이름

앞단·VIP의 이름(DNS 이름·IP)을 API 인증서에 더한다(관리자). 노드마다 클러스터 CA로 API 인증서를 다시 서명해 끊김 없이
바꿔 끼운다(노드 간 mTLS 인증서는 그대로). API 인증서는 서버 인증만 되고 CN이 `orbivisor-api`라 키가 새어도 노드 간
mTLS에 쓸 수 없다. **내장 VIP 주소도 여기에 넣어야** 클러스터 CA를 믿는 클라이언트가 VIP로 TLS 확인을 통과한다.

```bash
orbivisorctl settings set api_names=orbivisor.example.com,192.168.0.200
orbivisorctl settings set api_names=            # 노드 인증서로 돌아감
```

`api_names`는 HAProxy·keepalived·내부 클라이언트(`orbivisorctl` 등)가 클러스터 CA를 핀으로 쓸 때를 위한 것이다.
**클러스터 CA를 브라우저나 OS 신뢰 저장소에 넣지 않는다.** 이름 제한이 없어 그 키를 가진 쪽은 아무 사이트의 인증서나 만들 수
있다. [CA 키를 잠그지 않은 클러스터](#클러스터-ca와-복구-코드)에서는 모든 노드가 그 키를 갖고 있다. 브라우저용으로는 HAProxy에서 공인 인증서로 TLS를 끝내거나(아래 예), 노드에
관리자 인증서(공인·사내 CA)를 둔다.

```toml
# /etc/orbivisor/orbivisord.toml (API 노드마다)
[api]
tls_cert = "/etc/orbivisor/api.crt"   # PEM, 중간 인증서를 이어 붙여도 된다
tls_key = "/etc/orbivisor/api.key"    # 둘 다 있어야 한다
```

관리자 인증서가 있으면 API 리스너가 그것을 쓰고 `api_names`로 다시 발급하지 않으며 ACME 인증서도 끼우지 않는다(파일을 읽지 못하면 시작하지 못한다). 공인 인증서를 자동으로 받으려면 아래 [API 인증서(ACME)](#api-인증서acme)를 쓴다.
파일은 시작할 때만 읽는다. 인증서를 갱신하면(certbot 등) `systemctl restart orbivisord`로 다시 읽게 한다(VM은 그대로 돈다,
갱신 훅 예: certbot `--deploy-hook "systemctl restart orbivisord"`).

`orbivisorctl`은 처음 로그인할 때 클러스터 CA를 받아 핀으로 둔다. 관리자 인증서를 둔 노드(또는 공인 인증서로 끝내는
프록시)에는 `--system-ca`로 로그인한다. 그러면 클러스터 CA 대신 OS 신뢰 저장소로 서버를 확인하고, 그 방식을 설정 파일에
저장해 다음 명령과 같은 서버에 다시 로그인할 때도 쓴다(`--ca-fingerprint`로 로그인하면 클러스터 CA로 돌아간다).

```bash
orbivisorctl login --server https://orbivisor.example.com --system-ca
```

### 내장 VIP (Linux)

로드 밸런서 없이 VIP 하나(또는 여럿)를 API 노드 사이로 옮겨 다니게 한다. 같은 L2 서브넷 안에서만 된다.

```toml
# /etc/orbivisor/orbivisord.toml (VIP를 가질 API 노드마다 같게)
[vip]
addresses = ["192.168.0.200/24"]   # 여럿이면 VIP마다 다른 노드가 갖는다(DNS에 모두 적어 짐을 나눈다)
interface = "vmbr0"                # VIP를 붙일 인터페이스
```

- 리더가 VIP마다 주인을 정해 클러스터 저장소에 적는다(`?ready`가 200인 `api` 노드 가운데, VIP가 가장 적은 노드).
  주인은 1초마다 리더에게 VIP 리스(3초)를 갱신하고 `ip addr add`와 gratuitous ARP 세 번(`arping -U -c 3`, 패키지
  `iputils-arping`, 없으면 경고만 하고 이웃의 ARP 캐시가 늦게 바뀐다)으로 알린다. VIP를 떼면 아직 끝나지 않은 알림도
  멈춘다.
- 주인은 5초마다 쥔 VIP를 다시 붙여 본다. `ifreload`·브리지 다시 시작·networkd 다시 읽기 등으로 인터페이스에서 지워졌으면
  다시 붙이고(경고 로그) 다시 알린다.
- 주인이 준비되지 않으면(헬스 503) 곧바로 떼고, 리더와 끊기면 리스가 끝나기 0.5초 전에 스스로 뗀다(멈췄다 늦게 깨면
  갱신하기 전에 먼저 뗀다). 리더는 리스가 끝난 뒤에야(리더 시계) 다른 노드에 주므로 **orbivisord가 도는 동안에는** 두
  노드가 같은 VIP를 갖지 않는다(겹칠 수 있는 경우는 아래 알려진 한계). 주인이 죽으면 약 3~4초 뒤 옮겨 간다.
- 주인이 살아 있으면 리더가 바뀌거나 노드가 더해져도 옮기지 않는다. 새 리더는 리더가 된 뒤 3초 동안 옮기지 않는다.
- 붙인 VIP는 `/var/lib/orbivisor/vips`(`data_dir`)에 적어 둔다. `systemctl stop`은 VIP를 먼저 뗀다. orbivisord가 kill -9·
  watchdog SIGKILL 등으로 죽으면 VIP가 인터페이스에 남고, systemd의 `ExecStopPost=/usr/bin/orbivisord --config
  /etc/orbivisor/orbivisord.toml --release-vips`가 기록한 VIP를 뗀다(다시 시작할 때도 리스를 받기 전에 지금 설정과 관계없이 뗀다).
  `--release-vips`는 데이터 디렉터리 잠금을 쥔 orbivisord가 돌고 있으면 아무것도 떼지 않는다. 인터페이스가 없어져 뗄 수
  없는 기록은 경고하고 지운다.
- 모든 노드(위트니스 포함)가 이 판 이상이어야 VIP를 쓴다(옛 노드는 VIP 주인 기록을 읽지 못한다). 업그레이드 중에는
  경고만 하고 VIP를 붙이지 않는다.
- IPv4만 된다. macOS·위트니스는 `[vip]`을 쓸 수 없다(시작할 때 설정 오류). VIP 주소를 `api_names`에 넣는다.
- keepalived를 쓰면 같은 주소를 `[vip]`에 두지 않는다.

알려진 한계(내장 VIP):
- 두 노드가 같은 VIP를 잠깐 함께 가질 수 있다: orbivisord가 kill -9·SIGKILL로 죽은 뒤 `ExecStopPost`(또는 재시작)가
  떼기 전까지, 프로세스나 VM(노드가 VM이면)이 멈춘 뒤 watchdog이 SIGKILL하기까지, 호스트가 절전한 동안(리스 마감을 재는
  단조 시계가 절전 중 멈춘다). `[vip] addresses`에서 뺀 주소는 기록(`vips`)으로 뗀다.
- 헬스 체크의 `apply_lag`는 어림이라 리더보다 뒤처진 노드를 잡지 못한다. 실행기 확인이 한 번 늦으면 헬스가 10초 동안
  503이 되어 VIP가 다른 노드로 옮겨 갈 수 있다.
- VIP 리스 갱신마다 리더가 과반수의 리더인지 확인하므로(`confirm_leader`) 노드 수의 제곱만큼 메시지가 든다(계획 47의 리스
  확인 묶기에서 함께 줄인다).
- 설정에서 VIP를 빼도 클러스터 저장소의 그 VIP 주인 기록(`VipHolder`)은 남는다(해롭지 않다).

### 내장 웹 UI 끄기

웹 UI를 따로 둔 포털(nginx)이 주면 노드는 API만 연다.

```toml
[web]
enabled = false     # 기본 true. 끄면 /api/ 밖의 경로는 404
```

웹 정적 파일 묶음과 포털 컨테이너 예는 `packaging/portal/`에 있다.

```bash
V=0.1.0   # 노드 패키지와 같은 버전
pnpm -C web build
packaging/portal/build-web.sh "$V" packaging/portal        # packaging/portal/orbivisor-web-$V.tar.gz
docker build --build-arg VERSION="$V" -t "orbivisor-portal:$V" packaging/portal   # nginx(비root), 8080
```

### 예: HAProxy

TLS를 HAProxy에서 끝내고 노드로 다시 암호화해 보낸다. 노드에는 `[api] trusted_proxies`에 HAProxy 주소를 적고, 앞단의
이름은 `api_names`에 넣는다(HAProxy가 노드 인증서의 이름을 확인하지 않으면 없어도 된다).

```haproxy
# /etc/haproxy/haproxy.cfg
defaults
    mode http
    timeout connect 5s
    timeout client  60s
    timeout server  60s
    timeout tunnel  1h          # 콘솔(WebSocket)·watch 스트림
frontend orbivisor
    bind :443 ssl crt /etc/haproxy/orbivisor.example.com.pem
    option forwardfor
    http-request set-header X-Forwarded-Proto https
    http-request set-header X-Forwarded-Host %[req.hdr(host)]
    default_backend orbivisor_api
backend orbivisor_api
    balance leastconn
    option httpchk GET /api/v1/health
    http-check expect status 200
    default-server inter 2s fall 2 rise 2
    # orbivisorctl cluster api-endpoints -o haproxy
    server node1 10.0.0.11:8006 check ssl verify required ca-file /etc/haproxy/orbivisor-ca.pem
    server node2 10.0.0.12:8006 check ssl verify required ca-file /etc/haproxy/orbivisor-ca.pem
    server node3 10.0.0.13:8006 check ssl verify required ca-file /etc/haproxy/orbivisor-ca.pem
```

노드의 API는 ALPN으로 HTTP/2와 HTTP/1.1을 함께 알린다(계획 100-1 — 브라우저가 연결 하나로 요청을 다중화하고 WebSocket은 h2 확장
CONNECT로 연다). 위 예처럼 `bind … ssl`에 `alpn`이 없으면 브라우저와 HAProxy 사이는 HTTP/1.1이고 그대로 동작한다. 브라우저 쪽도 h2로
하려면 `bind :443 ssl crt … alpn h2,http/1.1`을 쓴다(HAProxy 2.4 이상이 h2 WebSocket을 넘긴다 — 실험실에서 확인하지 않음). `mode tcp`로
TLS를 노드까지 넘기면 브라우저가 노드와 바로 h2를 고른다. nginx는 `proxy_http_version 1.1`로 노드에 붙으므로 바꿀 것이 없다.

### 예: keepalived

내장 VIP 대신 keepalived로 VIP를 둘 때. 헬스 체크가 실패한 노드는 우선순위를 잃어 VIP를 넘긴다.

```conf
# /etc/keepalived/keepalived.conf (API 노드마다, priority만 다르게)
vrrp_script orbivisor_ready {
    # 노드 인증서에는 127.0.0.1도 들어 있다. listen을 바꿨으면 그 주소로 부른다.
    script "/usr/bin/curl -sf --max-time 2 --cacert /var/lib/orbivisor/pki/ca.crt https://127.0.0.1:8006/api/v1/health"
    interval 2
    fall 2
    rise 2
    weight -50
}
vrrp_instance orbivisor {
    interface vmbr0
    virtual_router_id 46
    priority 100
    advert_int 1
    virtual_ipaddress {
        192.168.0.200/24
    }
    track_script {
        orbivisor_ready
    }
}
```

### 예: 쿠버네티스(포털 nginx + HAProxy)

포털(nginx) pod가 웹 UI를 주고, 같은 호스트 이름의 `/`는 포털, `/api/`는 노드로 보낸다(같은 출처라 `web_origins`가
필요 없다). 노드에는 `[web] enabled = false`와 HAProxy pod 주소 범위의 `trusted_proxies`를 둔다.

```yaml
apiVersion: apps/v1
kind: Deployment
metadata: {name: orbivisor-portal}
spec:
  replicas: 2
  selector: {matchLabels: {app: orbivisor-portal}}
  template:
    metadata: {labels: {app: orbivisor-portal}}
    spec:
      containers:
        - name: nginx
          image: registry.example.com/orbivisor-portal:0.1.0   # packaging/portal/Dockerfile
          ports: [{containerPort: 8080}]
          readinessProbe: {httpGet: {path: /, port: 8080}}
---
apiVersion: v1
kind: Service
metadata: {name: orbivisor-portal}
spec:
  selector: {app: orbivisor-portal}
  ports: [{port: 8080, targetPort: 8080}]
```

```haproxy
# HAProxy(쿠버네티스 안의 Deployment, ConfigMap) — 위 HAProxy 예의 frontend에 경로 나눔만 더한다
frontend orbivisor
    bind :443 ssl crt /etc/haproxy/tls/orbivisor.example.com.pem
    option forwardfor
    http-request set-header X-Forwarded-Proto https
    use_backend orbivisor_api if { path_beg /api/ }
    default_backend orbivisor_portal
backend orbivisor_portal
    server portal orbivisor-portal.default.svc.cluster.local:8080 check
# backend orbivisor_api는 위 HAProxy 예와 같다(노드 주소는 클러스터 밖의 노드 IP)
```

## API 인증서(ACME)

공개 API·웹 리스너(8006)의 인증서를 Let's Encrypt·ZeroSSL·Google Trust Services·사내 ACME 서버(step-ca 등)에서 받는다(계획 73,
[설계 문서](../superpowers/specs/2026-11-25-declarative-design.md) §11). 주문은 리더가 Raft로 조율하고(인증서 하나에 주문 하나),
노드는 받은 인증서를 다시 시작 없이 끼운다(열린 연결은 그대로, 새 연결부터). 모든 노드가 기능 `acme`를 알아야 한다(409
`cluster_upgrading`). 노드 사이 mTLS(8007) 인증서는 건드리지 않는다.

**인증서 차례.** 노드는 (1) `[api] tls_cert` 파일이 있으면 그것만 쓴다(ACME·`api_names`를 보지 않는다 — 위 [API 이름](#api-이름)),
(2) 아니면 살아 있는 ACME 인증서(`install: api`)를 끼운다 — 이 노드의 노드마다 인증서가 기본이고, 모든 ACME 인증서를 TLS SNI 이름
(정확히 같거나 `*.` 한 레이블)으로 골라 낸다. 그래서 노드 이름 인증서와 VIP 이름 공유 인증서를 함께 낼 수 있다. (3) 끼울 것이 없으면
내부 CA가 서명한 인증서(`api_names`)로 돌아간다. 공인 인증서로 로그인할 때는 `orbivisorctl login --system-ca`다.

### 계정

```bash
orbivisorctl cert account add le --directory letsencrypt --email ops@example.com --agree-tos   # 곧 CA에 등록한다
orbivisorctl cert account add zs --directory zerossl --email ops@example.com --agree-tos \
  --eab-kid KID --eab-hmac-file eab-hmac.txt        # EAB: 파일(base64url, `-`면 ORBIVISOR_ACME_EAB_HMAC)
orbivisorctl cert account add corp --directory https://ca.corp.example/acme/acme/directory --agree-tos \
  --ca-bundle corp-root.pem                         # 사내 ACME: 그 루트만 믿는다
orbivisorctl cert account list
orbivisorctl cert account get le                    # 계정 URL·약관·CA가 주는 프로필
orbivisorctl cert account check le                  # CA에 다시 묻는다
orbivisorctl cert account delete le                 # 쓰는 인증서가 있으면 409 account_in_use
```

- 디렉터리 별명은 `letsencrypt`·`letsencrypt-staging`·`zerossl`·`google`, 그 밖은 `https://` URL이다. 계정 키(ES256)는 서버가 만들어
  Raft에 비밀로 둔다(보기·watch·감사·설정 기록에서 뺀다). 나중에 바꿀 수 있는 것은 `email`·`ca_bundle`뿐이다(디렉터리·EAB는 새 계정).
- 등록 오류: CA가 EAB를 요구하는데 없으면 400 `acme_rejected`, 닿지 않으면 502 `acme_unreachable`, 속도 한도 429.

### 인증서

```bash
orbivisorctl cert add nodes --account le --name '{node}.pve.example.com'        # 노드마다(기본), HTTP-01(기본)
orbivisorctl cert add vip --account le --name api.example.com --shared --dns01 cf   # VIP 이름: 한 번 받아 모든 노드가 낸다
orbivisorctl cert add wild --account le --name '*.example.com' --name example.com --shared --dns01 cf --profile shortlived
orbivisorctl cert list
# NAME   SCOPE     CHALLENGE    NODE        SERIAL  EXPIRES           RENEW             ERROR
# nodes  per-node  http-01      0193a7c2-…  04a1…   2027-02-23 10:00  2027-01-24 08:12
# vip    shared    dns-01 cf    shared      03ff…   2027-02-23 10:02  2027-01-24 11:40
orbivisorctl cert renew vip --wait                  # 곧 주문한다(물러서기를 지움, 그 인증서·노드의 주문이 돌고 있으면 409 acme_order_running)
orbivisorctl cert get vip                           # 가린 JSON(노드마다 발급·다음 갱신·실패 수·오류)
orbivisorctl cert delete vip
```

- **칸.** `--name`(여러 번), `--per-node`(기본)·`--shared`, `--node ID`(노드마다 받을 노드 id, 여러 번 — 없으면 모든 노드),
  `--http01`(기본)·`--dns01 DNS`, `--key p256|p384`(기본 ECDSA P-256), `--profile`, `--days-before N`, `--preferred-chain CN`(고를
  사슬의 루트 CN), `--no-install`(받기만 — 리스너에 끼우지 않음), `--for-load-balancer`(부하 분산기의 TLS 리스너에 붙일 공유
  인증서, `--shared`와 함께 — [HTTPS](network.md#https)), `--no-precheck`. 리더가 다음 틱(60초)에 주문한다.
- **노드마다와 공유.** 노드마다 인증서는 그 노드에서 주문 Task가 돌고 키가 **그 노드 디스크에만** 있다(`{data_dir}/pki/acme/{인증서
  id}.{일련번호}.key`, 0600 — Raft에 없다. 새 키는 새 사슬을 status에 적은 뒤에야 옛 키를 지우므로, 적기가 실패해도 끼운 인증서는
  그대로다). 이름 자리 `{node}`(노드 이름)·`{node_address}`(노드 주소)는 노드마다 인증서에서만 쓴다. 꺼진 노드는
  건너뛰고 돌아오면 잇는다. **공유** 인증서는 리더(위트니스면 id가 가장 작은 온라인 노드)가 한 번 받고, 키는 Raft status의 비밀이라
  (보기·watch·감사·기록에서 뺀다) 모든 노드가 읽어 끼운다. 같은 이름 묶음을 노드 수만큼 주문하지 않으므로 CA 속도 한도(Let's Encrypt는
  같은 이름 묶음 주에 5장)에 걸리지 않는다 — VIP·로드밸런서 이름은 공유로 받는다.
- **키.** ECDSA P-256·P-384만 된다. `rsa2048`은 400이다(이 빌드의 rcgen은 ring 백엔드라 RSA 키를 만들지 못한다).
- **와일드카드**(`*.`)는 DNS-01만이다.
- **프로필**(`--profile`)은 디렉터리의 `meta.profiles`에 있을 때만 보낸다(Let's Encrypt `classic`·`tlsserver`·`shortlived`).
- **갱신.** 기본은 CA가 알려 주는 갱신 창(ARI, RFC 9773) 안의 무작위 시각이고(설정 `acme.renew_jitter`, 기본 켬), 리더가 하루 한 번 창을
  다시 묻는다. 창이 없으면 유효 기간의 1/3이 남았을 때, `--days-before N`이면 만료 N일 전이다(N일이 받은 인증서의 수명 이상이면 — 예: 6일짜리
  `shortlived`에 7 — 받자마자 다시 주문하지 않게 1/3 규칙으로 하고 그 인증서의 `error`에 알린다). 갱신 주문은 옛 인증서를 `replaces`로
  알린다. 리더 `AcmeRenewer`가 60초마다 할 일(받은 것 없음·이름 바뀜·키 종류 바뀜·갱신 시각 지남)을 보고 Task `acme-order`를 만든다
  (클러스터 전체에 동시 2개). 실패하면 5분 × 2^(n−1)(6시간까지, 속도 한도면 `Retry-After`) 물러서고, 받은 인증서가 살아 있으면 계속 쓴다.
  노드마다 인증서는 실패·물러서기를 **노드마다** 센다(status `node_failures` — 한 노드가 실패해도 다른 노드의 주문은 막히지 않고, 다른
  노드가 성공해도 그 실패는 남는다). `failures`·`error`는 가장 많이 실패한 노드의 요약(`노드 이름: …`)이다. CA가 ARI를 주지 않으면
  하루 한 번만 다시 묻는다.
- 지운 인증서의 노드 키 파일은 각 노드가 한 시간 뒤에 지운다. 키와 사슬이 맞지 않는 인증서는 경고하고 끼우지 않는다.

### HTTP-01

```toml
# /etc/orbivisor/orbivisord.toml (HTTP-01로 받을 노드마다 — 공유 인증서면 모든 노드)
[api]
http_listen = "0.0.0.0:80"     # listen·cluster_listen과 다른 포트
```

- 이 리스너는 `GET /.well-known/acme-challenge/{token}`에만 Raft에 적힌 도전 값으로 답한다 — 그래서 이름이 VIP나 DNS 라운드 로빈으로
  **어느 노드를 가리켜도** 답한다. 그 밖의 요청은 설정 `acme.http_redirect`(기본 켬)면 `308 https://{Host}:{listen 포트}{경로}`, 끄면
  404다. 본문을 읽지 않고, 머리 8 KiB·연결당 요청 하나·10초·동시 256이다. 초당 100 한도는 도전 경로가 아닌 요청에만 건다(누가
  포트 80을 두드려도 CA의 검증 요청은 503을 받지 않는다). 경로에 보이는 ASCII가 아닌 글자가 있으면 400이다. 밖에서 포트 80이 닿아야 한다(방화벽).
- `http_listen`을 켠 노드는 노드 기능에 `http01`을 알린다. HTTP-01 인증서를 만들거나 바꿀 때 대상 노드(공유면 모든 노드)가
  `http01`을 알리지 않으면 400 `http01_unavailable`(노드 이름)이다.
- **스스로 확인.** 주문 전에 노드가 `http://{이름}/.well-known/acme-challenge/{token}`을 스스로 불러 보고, 안 되면 CA에 묻지 않고 실패한다
  (CA의 실패 검증 속도 한도를 아낌 — 이름이 아직 답을 적용하지 않은 다른 노드를 가리킬 수 있어 5초쯤 다시 해 본다). 밖에서만 닿는
  이름이면 `--no-precheck`.
- `acme.http_redirect`·`acme.renew_jitter`는 `orbivisorctl settings set`에 아직 키가 없어 `PATCH /api/v1/settings {"acme":
  {"http_redirect": false}}`나 `Settings` 매니페스트([선언형 운영](declarative.md))로 바꾼다.

### DNS-01

와일드카드와 포트 80이 밖에서 닿지 않는 클러스터는 DNS-01을 쓴다. TXT `_acme-challenge.{이름}`을 공급자에 쓰고 지운다.

```bash
orbivisorctl cert dns add cf --provider cloudflare --secret-file cf-token.txt --zones example.com   # API 토큰(Zone.DNS 편집)
orbivisorctl cert dns add r53 --provider route53 --access-key-id AKIA… --secret-file aws-secret.txt \
  --hosted-zone-id Z123 --region us-east-1
orbivisorctl cert dns add ns1 --provider rfc2136 --dns-server 192.0.2.53:53 --key-name acme-key \
  --algorithm hmac-sha256 --secret-file tsig.b64 --zone example.com                 # DNS UPDATE + TSIG(TCP 53)
orbivisorctl cert dns add pdns --provider pdns --url https://pdns.example.com:8081 --secret-file pdns-key.txt
orbivisorctl cert dns add lego --provider hook --path /etc/orbivisor/acme-hooks/nsupdate.sh
orbivisorctl cert dns list
orbivisorctl cert dns delete cf                     # 쓰는 인증서가 있으면 409 dns_in_use
```

- 비밀(Cloudflare 토큰·Route 53 비밀 키·TSIG 비밀(base64)·PowerDNS API 키)은 인자로 받지 않는다: `--secret-file` > 환경 변수
  `ORBIVISOR_ACME_DNS_SECRET` > 터미널에서 묻기. 저장한 뒤 다시 보이지 않는다. Cloudflare `--zone-id`·Route 53 `--hosted-zone-id`·RFC 2136
  `--zone`은 없으면 이름으로 찾는다. PowerDNS `--server-id` 기본은 `localhost`. API 꼴의 공급자 이름은 `cloudflare`·`route53`·
  `rfc2136`·`power_dns`·`hook`이다.
- **전파 확인.** 도전을 알리기 전에 영역의 권한 서버(NS)들에 직접 TXT를 묻고 모두 보일 때까지 기다린다(기본 180초 —
  `--propagation-timeout`, 끄려면 `--no-propagation-check`). 사내·분리 DNS면 노드 설정으로 물을 서버를 정한다:

  ```toml
  # /etc/orbivisor/orbivisord.toml
  [acme]
  dns_resolver = "10.0.0.53:53"   # 이 서버만 권한 서버로 보고 묻는다(없으면 SOA → NS → A를 찾아 모두)
  ```

- **위임.** `_acme-challenge.web.example.com CNAME web.acme.example.net`이 있으면 CNAME을 따라가 그 이름에 쓴다(쓰기 권한을 좁힌
  영역에 맡김). `--zones`가 있으면 따라간 이름도 그 영역 안이어야 한다(아니면 주문 실패 — 다른 영역의 TXT를 건드리지 않게).
  와일드카드와 기본 이름처럼 같은 TXT 이름의 값 둘은 한 번에 넣는다. Route 53·PowerDNS는 지금 TXT rrset을 읽어 **우리 값만** 더하고
  빼므로(다 비면 rrset을 지움) 같은 이름의 다른 TXT(다른 주문·다른 ACME 클라이언트·SPF)는 남는다. Route 53은 읽은 rrset을 그대로
  DELETE하고 고친 것을 CREATE하는 한 묶음이라 그 사이 바뀌면 거절되어 다시 읽는다. PowerDNS API에는 조건부 쓰기가 없어 읽기와 쓰기
  사이에 다른 쪽이 쓴 값은 잃을 수 있다. 그래서 리더는 같은 DNS 공급자의 같은 TXT 이름을 쓰는 주문을 한 번에 하나만 만든다(노드마다
  인증서에 모든 노드가 같은 이름을 넣은 경우). `cert renew`는 노드마다 Task를 한꺼번에 만들므로 이 경우 한 노드의 검증이 실패할 수
  있다 — 5분 물러서기 뒤 리더가 하나씩 다시 한다. 클러스터 밖의 다른 ACME 클라이언트와의 겹침은 막지 못한다.
- **훅.** `{path} add|remove {fqdn} {value}`(예: `add _acme-challenge.example.com Abc…`)를 **주문을 도는 노드에서** 부른다(노드마다
  인증서는 각 노드, 공유는 고른 노드 — 그러니 모든 노드에 같은 파일을 둔다). 경로는 `/etc/orbivisor/acme-hooks/` 아래 파일만(`..` 없음 —
  만들 때 검사), 주인은 root(또는 orbivisord를 돌리는 사용자), 그룹·다른 사용자가 쓸 수 없고 실행할 수 있어야 한다(부를 때마다 검사).
  환경은 비우고 `PATH`만 주며 60초 한도, 표준 출력·오류는 4 KiB까지만 이 노드 로그(debug)에 남는다. 실패하면 끝 상태와 표준 오류
  **첫 줄**(200자까지)이 인증서 status `error`에 실린다 — `cluster.read` 사용자와 경보 알림이 보므로 첫 줄에 비밀을 찍지 않는다. 그래서
  자격 증명은 파일에서 읽는다. acme.sh·
  lego의 많은 공급자를 이 길로 잇는다. 예(BIND `nsupdate`):

  ```sh
  #!/bin/sh
  # /etc/orbivisor/acme-hooks/nsupdate.sh — root:root 0755, 모든 노드에. 키 파일은 root 0600
  set -eu
  action=$1 fqdn=$2 value=$3
  case "$action" in
    add)    line="update add $fqdn. 60 TXT \"$value\"" ;;
    remove) line="update delete $fqdn. TXT \"$value\"" ;;
    *)      exit 2 ;;
  esac
  nsupdate -k /etc/orbivisor/acme-hooks/tsig.key <<EOT
  server 192.0.2.53
  $line
  send
  EOT
  ```

### 만료 경보

경보 조건 둘이 있다(계획 60 [경보 규칙](#경보-규칙)과 같은 평가·보내기).

| 조건 | 무엇 | 누가 평가 | 대상 |
|---|---|---|---|
| `certificate_expiring {days: 14}` | 이 노드 리스너가 낼 수 있는 인증서(기본 + SNI — 출처가 무엇이든)와 **내부 노드 인증서**(824일, 자동 갱신 없음), 이 노드의 S3 게이트웨이가 쓰는 올린 인증서·ACME 인증서 가운데 가장 이른 만료가 `days`일 안(값은 남은 날) | 그 노드 | 노드 |
| `certificate_renew_failed {failures: 3}` | ACME 인증서의 연속 실패가 `failures`번 이상(노드마다 인증서는 노드마다 세고 알림에 그 노드들을 적는다) | **리더** | 인증서 |

부하 분산기에 붙은 인증서는 노드의 리스너가 쓰지 않으므로 `certificate_expiring`이 아니라 `sdn_lb_certificate_expiring`이 본다
([경보 규칙](#경보-규칙)).

`orbivisorctl alert rule create`와 웹 규칙 폼에는 아직 없다. API나 `AlertRule` 매니페스트로 만든다:

```bash
curl --cacert cluster-ca.pem -H "Authorization: Bearer $ORBIVISOR_TOKEN" -H 'Content-Type: application/json' \
  https://node1:8006/api/v1/alert-rules -d '{"name":"cert-expiry","spec":{"condition":
  {"kind":"certificate_expiring","days":21},"severity":"critical","targets":["ops-mail"]}}'
```

### 웹·권한

관리 › 설정 › 보안·인증서의 "인증서" 탭(`/settings/certificates`)가 계정·DNS 공급자·인증서 목록(노드마다 만료·다음 갱신·오류 칩, "지금 갱신",
계정·DNS 공급자는 빠른 카드, 인증서는 작성기 서랍 — HTTP-01이면 `http_listen`이 없는 노드 경고)이다([웹 화면](web-ui.md#변경-기록코드로-관리yaml인증서-화면)). 읽기는 루트
`cluster.read`(가린 보기 — 비밀 칸은 없다), 쓰기·지금 갱신은 루트 `cluster.admin`이다. 감사는 `acme-account create le (letsencrypt,
tos agreed)`·`certificate create …`·`acme-order NAME issued (serial …, until …)` 꼴이고 EAB·계정 키·DNS 비밀·공유 키는 적지 않는다.
API는 `/acme-accounts`·`/acme-dns`·`/certificates`(GET·POST, `{key}` GET·PATCH·DELETE), `/certificates/{key}/actions/renew`,
`/acme-accounts/{key}/actions/check`. 선언형 종류 `AcmeAccount`·`AcmeDns`·`Certificate`로도 다룬다.

### Let's Encrypt 스테이징으로 손 확인

CI는 Pebble·pebble-challtestsrv·BIND로만 시험한다(아래 한계). 실제 CA는 스테이징으로 노드 하나에서 이렇게 본다(이 절차의 결과는 아직
확인하지 않았다):

1. 노드 이름 `node1.example.com`의 공인 A(또는 AAAA) 레코드가 그 노드를 가리키고 밖에서 포트 80이 닿게 한다. `[api] http_listen =
   "0.0.0.0:80"`을 넣고 `systemctl restart orbivisord`, `orbivisorctl -o json node get node1`의 `features`에 `http01`이 있는지 본다.
2. `orbivisorctl cert account add stg --directory letsencrypt-staging --email ops@example.com --agree-tos`.
3. HTTP-01: `orbivisorctl cert add stg-http --account stg --name node1.example.com --node <node1 id>` → `orbivisorctl cert renew stg-http
   --wait` → `cert list`에 일련번호·만료가 보이고 오류가 없다. `openssl s_client -connect node1.example.com:8006 -servername
   node1.example.com </dev/null | openssl x509 -noout -issuer -dates`의 발급자가 `(STAGING)`으로 시작한다(스테이징 루트는 브라우저가 믿지
   않는다 — 맞는 동작).
4. DNS-01 훅: 위 `nsupdate.sh`(또는 쓰는 DNS의 훅)를 노드에 두고 `orbivisorctl cert dns add hook --provider hook --path
   /etc/orbivisor/acme-hooks/nsupdate.sh` → `orbivisorctl cert add stg-dns --account stg --name '*.example.com' --shared --dns01 hook` →
   `cert renew stg-dns --wait` → `openssl s_client -servername x.example.com …`가 와일드카드 인증서를 받는다.
5. `orbivisorctl cert renew stg-http --wait`를 한 번 더 해 새 일련번호가 끼워지는지(열린 연결은 그대로) 본다.
6. 치우기: `cert delete stg-http`·`cert delete stg-dns`·`cert dns delete hook`·`cert account delete stg`, `http_listen` 줄을 지운다
   (`{data_dir}/pki/acme/`의 키 파일은 한 시간 뒤 노드가 지운다. CA 쪽 스테이징 계정은 남는다).

### 한계

- 실제 Let's Encrypt·ZeroSSL·Google과 실제 Cloudflare·Route 53·PowerDNS는 시험하지 않았다 — Pebble 2.10.1(`-strict`, badNonce 5%)·
  challtestsrv·BIND 9(RFC 2136 TSIG)와 가짜 Cloudflare·Route 53·PowerDNS로만 본다.
- RFC 2136은 응답의 TSIG 서명을 확인하지 않고 rcode만 본다(속인 성공 응답은 CA 검증 실패로 끝난다).
- RSA 키, TLS-ALPN-01, 내부 노드 인증서(8007 mTLS, 824일)의 갱신은 없다 — 내부 인증서는 만료 경보만 있다.
- `[api] tls_cert` 손 파일은 시작할 때만 읽는다(ACME와 함께 쓰지 않는다).
- `cert` 명령은 아직 `--reason`이 없다. 인증서 작성기(웹)에는 노드 고르기·`preferred_chain`·갱신 정책·`install`이 없다(CLI·매니페스트로).
- 인증서 경보 조건은 CLI 경보 명령·웹 폼에 아직 없다.

## 클러스터 이름 바꾸기

계획 174. 관리 › 설정 › 일반의 **클러스터 이름** 카드에서 바꾼다(관리자, `PUT /api/v1/cluster/name`). 영문 소문자·숫자·`-`만, 63자까지다.

- **바뀌는 것.** 화면, 알림, 다른 클러스터의 화면, 새로 만드는 백업과 토큰에 적히는 이름.
- **바뀌지 않는 것.** 쿠버네티스 region(`GET /cluster/features`의 `name`)은 만들 때의 이름 그대로다. 이미 만든 볼륨이 그 region에 묶여 있기
  때문이다. 이미 만든 백업·토큰에 적힌 이름도 그대로다. 백업 저장소의 주인은 이름이 아니라 CA로 가리므로 저장소는 계속 쓸 수 있다.
- **섞인 판.** 모든 노드가 이 기능을 아는 판이어야 카드가 보인다. 이름을 바꾼 뒤 옛 판으로 되돌리려면 먼저 처음 이름으로 되돌린다.

## 클러스터 CA와 복구 코드

노드 사이 통신과 API의 인증서는 클러스터 CA가 낸다. `cluster init`은 그 CA의 개인 키를 **복구 코드**로 잠그고 코드를 한 번만
보인다(계획 171). 클러스터에는 잠근 키만 있으므로 노드 하나나 상태 백업이 새도 다른 노드의 인증서를 만들 수 없다.

- **코드를 클러스터 밖에 적어 둔다**(비밀번호 관리자나 금고). `OCA1-`로 시작한다. 다시 볼 수 없다. 노드를 더할 때, 노드 인증서를
  갱신할 때, CA를 교체할 때, `restore-state`로 되살릴 때 쓴다. 잃어도 클러스터와 VM은 돌지만, 아래 `--confirm-on-nodes` 교체로 새
  코드를 만들어야 한다.
- 코드는 관리자의 컴퓨터(CLI나 브라우저) 안에서만 쓰고 서버로 보내지 않는다. **관리자 컴퓨터의 CLI를 권한다**: 뚫린 노드가 준 웹
  화면은 거기 넣은 코드를 빼돌릴 수 있다.
- 명령은 코드를 묻는다. 묻지 않게 하려면 `--recovery-code-file FILE`을 준다. 명령줄 인자나 환경 변수로는 받지 않는다.

```bash
orbivisorctl cluster join-token --name node2 --address 10.0.0.12     # 새 노드의 인증서에 미리 서명한 합류 URL
orbivisorctl cluster ca status                                       # 잠겼는지, 서명을 기다리는 노드 인증서
orbivisorctl cluster ca sign                                         # 확인하고 이 컴퓨터에서 서명
orbivisorctl cluster ca rotate                                       # CA 교체(준비까지)
orbivisorctl cluster ca rotate --finish                              # 옛 CA를 버리고 끝내기
```

### 노드 더하기와 인증서 갱신

- 합류 URL에는 그 노드만의 인증서가 토큰의 비밀로 감싸여 있다. `--name`·`--address`·`--cluster-address`(여러 번)·`--witness`는
  새 노드의 설정(`name`·`address`·`cluster_addresses`·`witness`)과 같아야 한다. **URL은 그 노드의 개인 키와 같다** — 한 번 쓰고 기본
  1시간이면 끝나지만, 남에게 보이지 않는다.
- 노드 인증서가 끝나 가거나 주소·API 이름이 바뀌면 그 노드가 새 인증서를 요청하고 기본 경보 `ca_request_waiting`이 뜬다.
  `cluster ca sign`이 이름과 주소를 보이고 묻는다. 다른 노드의 주소를 달라는 요청은 거절한다. 인증서가 끝나면 그 노드가 클러스터에서
  떨어지므로 경보를 미루지 않는다.

### CA 교체

옛 판에서 만든 클러스터는 모든 투표 노드가 CA 키를 평문으로 갖고 있다. 모든 노드를 이 판으로 올린 뒤 한 번 교체하면 잠긴다. 코드나
키가 샜을 때도 교체한다. VM은 계속 돌고, 노드가 하나씩 데몬을 몇 번 다시 시작한다.

1. `orbivisorctl cluster ca rotate` — 새 CA와 **새 복구 코드**를 만들고, 모든 노드가 두 CA를 함께 믿게 한 뒤 노드 인증서를 새 CA의
   것으로 바꾼다. 끊기면 같은 명령으로 이어 간다. 노드마다 직접 묻기 때문에 모든 노드의 API에 닿는 곳에서 돌린다.
2. 새 지문을 이 클러스터를 믿는 곳마다 **옛 지문 옆에** 더한다.
   - 다른 클러스터: `orbivisorctl remote set NAME --next-ca-fingerprint sha256:…`(토큰을 다시 넣는다)
   - Terraform `ca_fingerprint`, 쿠버네티스 Secret의 `ca_fingerprint`: 쉼표로 둘을 적는다.
   - HAProxy `ca-file`, Prometheus `ca_file`: 새 CA의 PEM을 옛 것 뒤에 이어 붙이고 다시 읽게 한다. 끝낸 뒤 옛 것은 지운다.
     `curl --cacert orbivisor-ca.pem https://<노드>:8006/api/v1/cluster/ca/next >> orbivisor-ca.pem`
3. `orbivisorctl cluster ca rotate --finish` — 옛 CA를 버린다. 되돌릴 수 없다. 옛 지문만 믿는 클라이언트는 끊긴다. 다른
   `orbivisorctl` 사용자는 새 지문으로 다시 로그인한다.

- **되돌리기**: `--finish` 앞이면 `rotate --abort`.
- 교체하는 동안에는 노드가 합류하거나 업그레이드할 수 없다. 꺼진 노드나 도는 VM 이동이 있으면 시작하지 않는다.
- SDN(OVN)은 끊기지 않는다. 노드가 새 인증서로 자기 [OVN 인증서](network.md)를 다시 보증할 때까지 `--finish`가 기다린다.
- `rotate`는 클러스터 CA를 고정한 로그인(`login --ca-fingerprint`)에서만 돈다. 서버가 말하는 옛 CA를 그대로 믿지 않으려는 것이다.
- 노드가 지금 인증서에 없는 이름이나 주소를 달라고 하면 `rotate`가 보이고 묻는다(`--yes`면 멈춘다).
- **코드를 잃었거나 옛 CA 키가 샜으면** `rotate --confirm-on-nodes`를 쓴다. 옛 CA의 서명을 믿지 않는 길이다.
  1. `rotate --confirm-on-nodes`가 새 지문을 보인다. 노드마다 root가 `orbivisord trust-ca <새 지문>`을 돌려야 그 노드가 새 CA를 믿는다.
  2. `trust-ca`는 그 노드가 새 인증서를 받을 키의 지문을 `--node-key <노드 id>=sha256:…` 꼴로 찍는다. `rotate`는 이 키에만 서명한다.
     인증서를 바꾸는 단계에서 키를 보이고 물으면 그 노드에서 찍힌 것과 견주거나, 찍힌 `--node-key`를 모두 붙여 다시 부른다.
  3. 끊겨 이어 갈 때도 `--confirm-on-nodes`를 붙인다. 묻는 키가 노드에서 찍힌 것과 다르면 `n`으로 답한다 — 옛 키를 훔친 사람의
     요청이다. 진짜 요청은 계속 기다린다.
- 클러스터 ID(라이선스)는 교체해도 그대로다. 교체 앞의 감사 기록은 교체 때 남긴 노드 키로 확인한다.
  `orbivisorctl audit verify --ca`에는 옛 CA와 새 CA를 이어 붙인 파일을 준다.
- **앞서 만든 상태 백업에는 옛 키가 평문으로 있다.** 교체한 뒤 새로 백업하고 옛 것은 지운다. 옛 백업으로 되살렸으면 다시 교체한다.
  노드의 `{data_dir}/cluster/cluster.redb.before-*` 사본(업그레이드·넘겨받기 때 남긴 것)도 같다.

웹에서는 설정 › 잠금·신뢰·감사의 "클러스터 CA" 카드가 상태와 다음에 돌릴 명령을 보인다.

### 막지 못하는 것

- 투표 노드의 root는 여전히 클러스터 상태를 고칠 수 있다(Raft의 성질).
- 옛 CA 키를 이미 훔친 사람이 보통의 교체 도중에 끼어드는 것은 확실히 막지 못한다. `--confirm-on-nodes`가 그 틈을 없앤다.
- 클러스터에 저장한 다른 비밀은 [저장된 비밀 잠그기](#저장된-비밀-잠그기)가 지킨다. 복구 코드가 아니라 노드가 가진 키로 잠근다.

## 저장된 비밀 잠그기

BMC·PDU 비밀번호, iSCSI CHAP, 백업 저장소의 접속 키와 암호화 키, LDAP·OIDC 비밀, 알림 토큰, TOTP 비밀, Ceph 키는 클러스터 상태에
저장된다. 상태는 위트니스까지 모든 노드에 복제된다. 잠그기(계획 172)를 켜면 이 값들을 AES-256-GCM으로 잠그고, 키는 상태 밖의 파일로
**위트니스가 아닌 노드만** 갖는다.

```bash
orbivisorctl cluster secrets status      # 켰는지, 남은 일, 키가 없는 노드, 키 파일을 TPM으로 봉인하지 않은 노드
orbivisorctl cluster secrets seal        # 켜기
orbivisorctl cluster secrets rotate      # 키 바꾸기
orbivisorctl cluster secrets exposure    # 저장된 비밀의 이름(값 없음)
```

- **새 클러스터**는 처음부터 켜져 있다.
- **있는 클러스터**는 모든 노드를 이 판으로 올린 뒤 `seal`로 켠다. 모든 노드가 키를 받은 뒤에 저절로 잠그고, VM은 계속 돈다. **켠 뒤에는 이
  기능이 없는 옛 판으로 되돌릴 수 없다**: 옛 판의 데몬은 클러스터 정보를 읽지 못해 시작하지 않는다(이 판으로 다시 올리면
  낫는다). 그래서 업그레이드가 저절로 켜지 않는다. 꺼져 있으면
  보안 점검의 `stored-secrets`가 실패한다.
- **클러스터 CA의 키가 평문이면 켜지 않는다**(409 `ca_key_not_locked`). 위트니스도 가진 그 키로 다른 노드의 인증서를 만들면 비밀의 키를 받아 갈 수
  있다. 먼저 [CA를 교체](#ca-교체)한다.
- **새 키를 만든 노드를 다른 노드가 받기 전에 잃었으면** `status`가 알린다. `seal`이나 `rotate`를 다시 하면 다른 새 키로 갈음한다.
- **상태 백업을 함께 쓴다.** 상태 백업 파일에는 이 키가 들어가고(파일은 백업의 복구 키로 암호화된다) `restore-state`가 키도 되살린다. 상태
  백업이 없는데 모든 노드를 잃으면 잠근 비밀도 잃는다.
- **노드가 하나만 남게 뺐으면** 상태 백업을 새로 만든다. TPM으로 봉인한 키의 다른 사본이 거기에만 있다.
- **노드를 뺀 뒤에는 `rotate`로 키를 바꾼다.** 옛 키는 한 시간 뒤 모든 노드에서 지운다. 다만 빠지거나 뚫린 노드는 이미 비밀을 읽었을 수 있다.
  `exposure`가 보이는 비밀번호와 토큰 자체를 바꿔야 확실하다.
- **키가 없는 노드**는 다른 노드에게 저절로 받는다. 받지 못하면 경보 `node_secrets_locked`가 뜨고, 그 노드에서는 강제 차단·iSCSI CHAP·백업
  저장소·LDAP처럼 비밀번호가 필요한 일이 실패한다. 도는 VM은 그대로다. 비밀이 든 설정 바꾸기는 503 `secrets_locked`로 거절한다.

### TPM 봉인

TPM 2.0과 `systemd-creds`가 있는 노드는 키 파일(`{data_dir}/keys/<키 id>.key`)을 TPM으로 봉인해 `.cred`로 바꾼다. 그 노드의 디스크만 가져가서는
키를 얻지 못한다. [디스크 암호화](encryption.md)의 내장 KEK 파일도 같이 봉인한다.

- 켜거나 설정할 것은 없다. TPM을 잃어도 되찾을 수 있는 키만 봉인한다: 온라인인 다른 노드가 가졌거나 마지막 상태 백업에 든 키다. 그래서
  노드 하나짜리 클러스터에서 디스크 암호화 KEK 파일은 평문으로 남는다.
- PCR에 묶지 않으므로 펌웨어 업데이트로 잠기지 않는다. TPM을 비우거나 메인보드를 바꾸면 다른 노드에게 다시 받는다. **모든 노드의 TPM을 한꺼번에
  비우지 않는다.** 한 노드씩 하고 `secrets status`에 그 노드가 없는지 본다.
- 처음에 평문으로 쓴 파일의 조각은 디스크의 빈 자리에 남을 수 있다.

### 막지 못하는 것

- **위트니스가 아닌 노드의 root**는 비밀을 읽는다. 강제 차단과 로그인을 어느 노드나 해야 하기 때문이다.
- **투표 노드의 root**는 상태를 고칠 수 있다. BMC 주소를 자기 서버로 바꿔 비밀번호를 받아 낼 수 있다.
- **켜기 전의 사본에는 옛 값이 평문으로 있다**: `cluster.redb`의 빈 페이지, `cluster.redb.before-*` 사본, 빠진 디스크, 그리고 옛 상태 백업(백업의
  복구 키가 있어야 열린다). 비밀번호와 토큰 자체를 바꾸면 이 사본은 쓸모가 없어진다.
- VM의 cloud-init 사용자 데이터는 잠그지 않는다. 비밀번호 대신 SSH 키를 쓴다.

## 노드 2대 자동 넘겨받기

노드가 꼭 2대(위트니스 없이)면 투표 멤버는 하나(주 노드)이고 다른 하나는 대기 노드(learner)다(계획 142). 대기 노드는 모든 변경
기록을 실시간으로 받아 두고, 주 노드가 꺼지면 넘겨받는다. 노드가 3대 이상이 되거나 위트니스를 더하면 이 모드는 저절로 꺼지고
보통의 과반 투표로 돈다.

```bash
orbivisorctl --server https://<노드>:8006 cluster failover   # 그 노드의 자리(주·대기·붙잡힘), 상대가 답하는지, 넘겨받지 못하는 까닭
orbivisorctl node fence set <주 노드> -f fence.json           # 넘겨받으려면 주 노드에 강제 차단 방법(IPMI·Redfish·명령)이 있어야 한다
orbivisorctl --server https://<대기 노드>:8006 cluster promote --confirm <주 노드>   # 손으로 올리기(주 노드가 꺼진 것을 확인한 뒤에만)
```

- **넘겨받기.** 대기 노드가 주 노드에게 2초마다 묻다가 HA `fence_after` + 30초(최소 60초) 동안 답이 없으면 주 노드의 강제 차단
  방법으로 전원을 끄고, 꺼진 것을 확인한 뒤 데몬을 다시 시작하며 단독 투표 노드가 된다(올리기 전 `cluster.redb.before-promote-<때>`
  사본을 남긴다). 리더가 된 뒤 감사 기록 `cluster.takeover`(누가·어떻게)를 남긴다.
- **넘겨받지 않는 경우.** 주 노드에 강제 차단 방법이 없거나(`problem: no_fencing`), 전원을 끄지 못했거나 꺼진 것을 확인하지
  못하면(`fence_failed`) 넘겨받지 않는다 — 두 노드가 함께 주 노드가 되는 것(갈라짐)보다 멈춤이 낫다. 대기 노드가 켜진 뒤 주 노드의
  답을 한 번도 받지 못했어도(`not_seen` — 주 노드가 옛 버전이거나, 대기 노드가 오래 꺼져 있다 켜져 기록이 낡았을 수 있음) 저절로
  넘겨받지 않는다. 답 없음은 연결 실패·시간 초과뿐이다: 상대가 거절로 답하면(빠진 노드 등) 살아 있는 것으로 본다. 롤링 업그레이드
  중 옛 버전 상대도 살아 있는 것으로 본다. 넘겨받지 않을 때는 주 노드가 꺼진 것을 직접 확인한 뒤 손으로 올린다:
  `cluster promote --confirm <주 노드 이름>`(권한 `cluster.admin`, 상대가 10초 넘게 답하지 않을 때만 — 아니면 409
  `failover_not_now`). 웹은 **설정 → 가용성 → 클러스터 정족수** 카드에 이 노드의 자리와 **이 노드로 역할 인계** 단추를 보인다.
- **옛 주 노드가 돌아오면.** 켜질 때 Raft를 열기 전에 상대에게 묻는다: 상대가 이미 주 노드면 자기 저장소를
  `cluster.redb.before-rejoin-<때>`로 옮기고 빈 저장소로 열어 대기 노드(learner)로 돌아온다. 돌아오는 동안은 선거를 끈 채
  열고(`rejoin` 표시), 새 주 노드를 따르는 learner가 된 것을 본 뒤에 켠다 — 새 주 노드가 보내는 스냅숏은 넘겨받기 전에 만든
  것이라 옛 멤버십(돌아오는 노드가 단독 투표)을 담을 수 있기 때문이다. 새 주 노드가 옛 버전이면(롤링 업그레이드 중) 따라잡았는지
  확인하지 못해 선거를 끈 채 기다리고 `problem: rejoin_old_leader`를 알린다 — 새 주 노드를 업그레이드하면 마저 끝난다. `rejoin`
  표시를 지우지 못하면(디스크 오류) 선거를 켜지 않는다. 빈 저장소로 돌아오는 동안은 상대 노드의 노드 간 호출만 받는다
  (`join-peers`). 돌고 있는 주 노드도 상대가 이미
  단독 투표 노드라고 답하면 데몬을 다시 시작해 같은 길로 물러난다. 상대가 답하지 않으면 선거를 끈 채
  열고(붙잡힘, `held`) 상대를 끌 수 있으면 끈 뒤에야 주 노드로 돈다. 둘 다 붙잡혔으면 임기가 높은 쪽(같으면 id가 작은 쪽)이 이긴다.
- **떠나기.** 주 노드의 `cluster leave`는 대기 노드가 로그를 따라잡기를 기다려 투표 자리를 넘기고 빠진다(따라잡지 못하면
  아무것도 지우지 않고 거절).
- **한계.** 주 노드가 꺼져 넘겨받으면 대기 노드가 받지 못한 마지막 기록(보통 1초 이내)을 잃을 수 있다. 두 노드 사이 링크만
  끊기고 대기 노드가 주 노드의 BMC에는 닿으면 대기 노드는 살아 있는 주 노드를 끄고 넘겨받는다 — 이때 링크가 끊긴 뒤 주 노드가
  저장한 변경(넘겨받기까지의 기다림, 60초 이상)은 잃는다. 클러스터 링크를 둘 이상 두면([클러스터 통신 다중 링크](#클러스터-통신-다중-링크)) 이
  경우가 드물다. 서버 전원이 통째로 끊기면 BMC도 답하지 않으므로, 이때도 저절로 넘겨받으려면 [PDU 콘센트
  방법](ha.md)을 BMC 방법 뒤에 더한다. 두 노드가 모두 상대의 BMC·PDU에 닿지 못하는 갈라짐에서는 아무도 넘겨받지 않는다. 1대 장애를 저절로, 기록 손실 없이 견디려면
  위트니스를 더한다([위트니스 노드](ha.md#위트니스-노드)).

## 대규모 클러스터

노드를 수백 대 더해도 리더가 느려지지 않게 하는 것들이다([설계 문서](../superpowers/specs/2026-11-11-availability-scale-design.md)
§5·§6·§14·§15).

```bash
orbivisorctl settings set voters=5   # 투표 멤버 상한 3|5(기본 3, 위트니스도 센다, 옛 7은 5로·옛 1은 3으로 봄)
orbivisorctl node list               # VOTER 열: true 투표 멤버, false learner·관찰 노드, - 멤버십에 없음
orbivisorctl cluster status          # ROLE 열: voter | learner | observer
```

기본 상한은 3이다(2026-12-23 전 판은 5). 상한을 고른 적 없는 클러스터를 이 판으로 올리면 리더가 투표 멤버를 한 번에
하나씩, 과반을 지키며 3으로 줄인다. 5대로 두려면 업그레이드 전에 `settings set voters=5`로 고른다.

```toml
# /etc/orbivisor/orbivisord.toml (노드마다, 선택)
[node]
zone = "rack-a"   # 장애 영역(랙·전원·방). 노드 레이블 zone으로 등록된다
```

- **투표 멤버 상한.** 클러스터 변경의 저장(쓰기 확정)과 리더 선거는 투표 멤버의 과반만 기다린다. 투표 멤버는 **늘 홀수**다:
  상한과 노드 수(위트니스·관찰 노드·꺼진 노드 포함) 가운데 작은 것 이하의 가장 큰 홀수(노드 2대면 1, 4대면 3). 짝수는 하나 적은
  홀수와 견디는 장애 수가 같고 응답만 더 기다린다 — 노드 2대가 둘 다 투표하면 어느 쪽이 죽어도 멈추지만, 하나만 투표하면 다른
  하나가 죽어도 돈다(2026-12-21). 노드 2대 이하는 상한과 상관없이 1이고, 주 노드가 꺼지면 대기 노드가 넘겨받는다
  ([노드 2대 자동 넘겨받기](#노드-2대-자동-넘겨받기)). 그래서 상한은 3·5만 고른다(계획 142 — 3대 이상에서 1은 노드 하나만
  꺼져도 관리가 멈춘다). 노드가 2대 이하일 때도 웹에서 3·5를 미리 고를 수 있고, 3대 이상이 되면 그 상한을 따른다. 권장: 노드 1~2대 저절로 1(위트니스를 더하면 3), 3~6대 3, 7대 이상이거나 랙·zone 3곳 이상 5.
  웹 **설정 → 가용성 → 클러스터 정족수**의 **정족수 미리 보기**는 노드 수·상한·위트니스·강제 차단 방법을 바꿔 보며 멤버 역할과
  경우(노드 1대·2대 꺼짐, 2대가 차례로 꺼짐, 리더 꺼짐, 네트워크 갈라짐)마다의 결과를 보인다(저장하지 않음).
  과반을 잃으면(투표 멤버 3대 중 2대) 이미 도는 일반 VM은 계속 돌지만 VM 만들기·바꾸기·이동·HA 다시 켜기가 멈추고, 리스를 잃은
  노드의 HA VM은 스스로 꺼진다([HA](ha.md)). 리더의 `VoterKeeper`가 1초마다 투표 멤버를
  상한에 맞춘다: 모자라면 건강하고(10초 안에 갱신) 로그를 따라잡은 learner를 투표 멤버가 적은 zone의 것부터 올리고, 많으면
  오프라인·응답 없는 것, 붐비는 zone의 것부터 내린다. 30초 넘게 리스를 갱신하지 않은 투표 멤버는 올릴 수 있는 learner가
  있을 때만 그 learner로 한 번에 바꾼다. 대신할 노드가 없으면 투표 멤버로 남긴다: 노드 둘과 위트니스에서
  꺼진 노드를 내리면 그 뒤 다른 노드가 죽었을 때 정족수가 없다. 한 번에 하나씩, 바꾸기 전과 뒤의 구성 모두에서 살아 있는
  (3초 안에 리더에 리스를 갱신한) 투표 멤버가 과반일 때만 바꾸고, 새 리더는 처음 10초 동안 개수 때문에 내리지 않는다.
  멤버십 변경은 두 단계(중간 구성을 커밋한 뒤 최종 구성)라 그 사이에 리더가 바뀌거나 시간이 지나 끊기면 다음
  `VoterKeeper`가 마무리한다(중간 구성이 바뀌지 않은 채 2초 넘게 보일 때만; 노드 삭제·`cluster leave`가 지운 노드는 그
  요청이 learner로 남지 않게 다시 확인해 지운다). 리더와 위트니스는 내리지 않는다(위트니스는 늘 투표 멤버). 나머지 노드는 대기 learner 둘과
  관찰 노드(아래)이고 VM·API 일은 투표 멤버와 같다. 모든 멤버가 새 버전이 되기 전(롤링 업그레이드)에는 예전처럼 모든 노드가 투표
  멤버로 올라온다(합류하자마자 죽어 등록하지 못한 learner는 기다리지 않는다; 기다리는 동안 막는 노드를 임기마다 한 번
  경고한다). 합류·재시작한 노드가 스스로 승격을 요청할지도 `VoterKeeper`와 같은 규칙으로 정한다. `[node] zone`의 앞뒤
  공백은 잘라 적는다. 웹의 클러스터 지도(홈 대시보드와 큰 지도 서랍 `/?map=1`)는 레이블 `zone`마다 바닥 판, 그 안에서 `rack`마다 줄로 노드를
  늘어놓는다([클러스터 지도 화면](web-ui.md#클러스터-지도-화면)).
- **리스로 노드 감시.** 노드의 `online`은 리더가 리스 표로 정한다(마지막 갱신에서 10초 넘으면 오프라인). 모든 노드는
  2초마다 리더에 리스를 갱신한다: HA 강제 차단을 켠 노드는 `HaGuard`가, `[ha] fencing = "off"`인 노드와 위트니스는 강제 차단 없이
  생존 표시만 갱신한다. 새 리더는 한 리스(10초)를 기다린 뒤 판단한다. 옛 노드가 남아 있으면 예전의 ping 감시를 쓴다
  (클러스터에서 빠진 노드의 남은 기록은 보지 않고, 막는 노드는 임기마다 한 번 경고한다).
- **리더 확인 묶기와 모으기 상한.** 리스 갱신(HA·VIP)마다 하던 리더 확인(과반 왕복)을 같은 때에 온 갱신끼리 나눠 쓴다.
  확인 왕복이 갱신 간격보다 길 때만 많이 줄어든다(갱신이 몰릴 때와 지연이 큰 네트워크에서 효과가 크다; 한 컴퓨터 안의
  규모 시험처럼 왕복이 아주 짧으면 거의 줄지 않는다). 지표·감사 로그를 노드마다 모을 때는 동시에 32개까지 묻고, 끝난
  자리부터 다음 노드를 물어 느린 노드 하나가 나머지를 막지 않는다.
- **관찰 노드(계획 48).** 투표 멤버와 대기 learner 둘(`STANDBY_LEARNERS`) 말고 나머지 노드는 Raft 구성원이 아니다.
  learner에게도 리더가 하트비트(200 ms)와 로그를 보내므로 계획 47까지는 리더의 RPC가 노드 수에 비례했다(노드 300대에서
  초당 약 1,500~2,100). 관찰 노드는 리더가 아닌 투표 멤버 하나(노드마다 해시로 골라 고르게 퍼진다)에 노드 간 gRPC
  `Follow`로 붙어 스냅샷(처음·뒤처졌을 때)과 적용 묶음을 받아 자기 저장소에 쓴다. 그래서 리더의 Raft 일은 투표 멤버와
  learner 수에만 비례한다.
  - 읽기는 자기 복제본에서 한다(팔로워처럼 조금 늦을 수 있다). 쓰기와 HA·VIP 리스 갱신은 리더로 전달하고, 쓰기는 그
    리비전이 자기 복제본에 적용되기를 쓰기 제한 시간 가까이까지 기다린 뒤 돌려주므로 자기가 쓴 것은 보통 곧바로 읽힌다(적용이
    늦어도 쓰기는 성공으로 돌려주므로 잠깐 옛 값이 읽힐 수 있다). 늦은 적용이나 다른 노드에서 쓴 것을 확실히 읽으려면 쓴
    리소스의 `revision`을 요청 헤더 `Orbivisor-Min-Revision: <리비전>`으로 보낸다(그 리비전까지 5초 기다리고, 못
    따라잡으면 503). 응답 헤더 `Orbivisor-Revision`은 답할 때 그 노드가 적용한 리비전이다(쓰기 응답이라도 적용이 늦으면
    그 쓰기의 리비전보다 낮다). 기다린 뒤에는 다시 인증하므로 다른 노드에서 막 만든 토큰·사용자·비밀번호도 그
    리비전을 주면 쓸 수 있고, 기다리는 사이 폐기된 것은 거절된다. 인증되지 않은 요청은 그 노드가 있다고 아는 리비전일
    때만 기다리고 응답 헤더도 없다. 허용 출처(`web_origins`)의 웹 포털도 이 헤더를 읽을 수 있다
    (`Access-Control-Expose-Headers`).
  - 붙은 투표 멤버가 죽거나 3초 넘게 진행(1초마다 오는 `Progress`)이 없으면 다른 투표 멤버로 마지막 리비전부터 다시
    붙는다. 살아 있지만 리더를 따라가지 못하는 투표 멤버(전달한 쓰기·리스 갱신에 리더가 돌려준 리비전을 3초 넘게 알리지
    않는 노드)도 떠난다. 적용 기다림이 제한 시간보다 조금 일찍 끝나면 곧바로 다시 본다. 스냅샷을 받는 동안은 이 검사를
    하지 않아 오래 걸리는 스냅샷도 끝까지 받는다. 자기보다 뒤인 투표 멤버에는 붙지 않는다(상태가 뒤로 가지 않는다).
    기록(묶음 1024개)보다 뒤처졌으면 스냅샷을 다시 받는다. 지운 관찰 노드는 열린 스트림도 자기를 목록에서 빼는 묶음부터
    받지 못하고 끊긴다.
  - 리더의 `VoterKeeper`가 정한다: learner가 대기 둘보다 많고 모든 노드가 기능 `observer`를 알리면 건강한 learner를
    관찰 노드 목록(클러스터 정보)에 적고 멤버십에서 뺀다. 투표 멤버가 죽어 대기 learner가 모자라면 관찰 노드를 learner로
    되돌리고, 따라잡으면 보통의 승격으로 투표 멤버가 된다. 노드마다 `RoleKeeper`가 목록을 보고 Raft를 끄거나 다시 띄우며
    (관찰 노드가 되면 Raft 로그를 지우고 투표 기록은 남긴다. 다시 멤버가 될 때는 지운 로그의 마지막 인덱스까지 따라잡은
    뒤 Raft를 띄운다), 모드는 `cluster.redb`에 적혀 다시 시작해도 그대로다. 꺼진
    동안 내려진 노드는 적용이 30초 멈춘 것을 보고 투표 멤버에게 역할을 물어 관찰 노드가 된다. 새 노드는 지금처럼
    learner로 들어와 따라잡은 뒤 내려간다.
  - 헬스 체크(`GET /api/v1/health`)에서 관찰 노드는 붙은 투표 멤버의 진행이 5초 안에 왔고 리더를 알면 `quorum`이다.
    웹의 노드 목록 역할 열("관찰 노드", learner는 "예비 멤버")과 `orbivisorctl cluster status`의 역할에 `observer`로 보인다.
  - 예외: HA·VIP 리스 갱신은 강제 차단 안전 때문에 관찰 노드도 리더로 보낸다. 리더에는 노드당 초당 약 0.5 RPC(2초마다
    갱신)와 그 리더 확인(묶임)이 남는다.
  - 내리기 주의: 관찰 노드의 `cluster.redb`는 Raft 로그가 비어 있다(모드 `observer`). 계획 48 전 orbivisord는 이 모드를
    몰라 빈 로그로 Raft를 시작하므로 관찰 노드를 옛 버전으로 내리지 않는다. 내려야 하면 먼저 그 노드를 클러스터에서
    빼고(`cluster leave`) 옛 버전으로 다시 합류한다.
- **남은 것.** 리더 장애 뒤 새 리더까지는 노드 수와 관계없이 3~4초다(openraft가 마지막 하트비트 뒤 리더 리스 2초와 선거
  제한 시간 1~2초를 기다린다). 리스 갱신을 투표 멤버가 묶어 리더에 전달하는 것과 처음부터 관찰 노드로 합류하는 것은
  나중이다.
- **데몬 규모 시험(계획 112).** 한 기계에 `orbivisord` 32~64개를 가짜 하이퍼바이저로 띄우고 VM 2,000~5,000대를 만들고 켜고
  읽고 지켜보고 끄고 지운다(`--features fleet-it --test fleet`). 숫자와 다시 재는 법은 [규모](../scale.md)다. 대기 learner를
  관찰 노드로 내리는 것은 노드마다 약 4.4초라 노드 64대를 한꺼번에 합류시키면 역할이 자리 잡기까지 4~5분 걸린다.
- **규모 시험.** `cargo test -p orbivisor-cluster --features scale-it --test scale -- --nocapture`가 한 프로세스에 노드
  300개(투표 5, 대기 learner 2, 나머지 관찰 노드, `ORBIVISOR_SCALE_NODES`로 바꿈(20 이상), CI는 100)를 띄우고 모든 노드가 리스를
  갱신하며 `VoterKeeper`·`RoleKeeper`를 띄운 채로 잰다. 관찰 노드는 learner로 따라잡지 않고 빈 저장소로 바로 관찰 노드로
  연다(시작 시간을 줄임). 저장소는 메모리에 둔다(한 디스크에 수백 노드의 fsync가 몰리지 않게). 기준과 잰 값(Apple
  Silicon 10코어, 시험 빌드, 두 번):

  | 항목 | 기준 | 노드 30 | 노드 100 | 노드 300 |
  |---|---|---|---|---|
  | 리더의 초당 RPC(하트비트·리스 갱신과 그 확인, 아래 지연을 넣고) | 35 + 노드당 4.5 미만(계획 47은 노드당 10) | 93(노드당 3.1) | 254~255(2.5) | 352~355(1.2) |
  | 그 가운데 비투표 구성원(대기 learner 둘)에게 | 15 미만(노드 수와 관계없이) | 7 | 7 | 7 |
  | 그 가운데 투표 멤버에게(묶지 않은 최악 = 하트비트 + 갱신 수 × 2 × 투표 멤버 수) | 최악의 0.6 미만 | 72(최악 171, 0.42) | 198(최악 523~525, 0.38) | 200~201(최악 1,479~1,499, 0.13~0.14) |
  | 쓰기 지연 p99(리더에서 하나씩) | 50 ms 미만(`ORBIVISOR_SCALE_P99_MS`, CI 200 ms) | 1.7~1.8 ms | 4.2~4.4 ms | 11.7~12.6 ms |
  | 관찰 노드의 뒤처짐 p99(리더가 쓰기를 마친 뒤 관찰 노드마다 적용하기까지) | 500 ms 미만 | 0.8~0.9 ms | 2.3~2.4 ms | 6.8~7.1 ms |
  | 노드 하나 추가(learner로 따라잡기까지) | 2초 미만 | 1 ms | 3 ms | 5~8 ms |
  | 투표 멤버 장애 뒤 모든 관찰 노드가 다시 붙어 새 쓰기를 받기까지 | 5초 미만 | 0.2초(10개가 붙어 있었음) | 1.2초(24개) | 1.2초(82개) |
  | 리더 장애 뒤 새 리더 | 5초 미만(설계 3초, `ORBIVISOR_SCALE_FAILOVER_MS`, §14; 10초면 그 자리에서 실패) | 3.2초 | 3.3~3.6초 | 3.4~3.6초 |

  계획 47(나머지가 learner)의 같은 구간 리더 RPC는 노드 100에서 570, 노드 300에서 1,320이었고 그 3분의 2가 learner
  하트비트였다. 지금 노드 수에 따라 느는 것은 전달받은 리스 갱신(노드당 0.5)과 그 리더 확인뿐이다.

  CI 러너(코어 3~4개)는 노드 100개를 한 프로세스에서 돌리므로 쓰기 지연이 CPU에 묶여 흔들린다. 그래서 CI는 쓰기 p99
  기준만 `ORBIVISOR_SCALE_P99_MS=200`으로 둔다(쓰기가 멈추거나 노드 수에 따라 크게 느려지는 것만 잡는다). 다른 기준은 CI의
  노드 100에서도 같게 검사한다.

  리더 RPC를 재는 5초 동안은 투표 멤버로 가는 `append_entries`(하트비트·리더 확인)에 지연(2초/노드 수, 20 ms 이상 —
  노드 30에서 67 ms, 100부터 20 ms)을 넣는다. 한 컴퓨터 안에서는 확인 왕복이 갱신 간격보다 짧아 묶이는 정도가 기계·빌드
  속도에 따라 달랐다. 지연을 넣으면 확인은 초당 많아야 1/지연번이라 확인 요청(초당 노드 수)의 절반 이하로 묶이고, 묶기를
  빼면 노드 30·100 모두 0.79~0.80으로 실패한다. 계획 47은 노드 수와 관계없이 20 ms였고, 그러면 확인 요청이 초당 50번이
  안 되는 노드 50 미만에서는 묶일 까닭이 없어 노드 30에서 이 검사가 실패했다. 지연이 하트비트 간격(200 ms)에 가까워지면
  선거가 나므로 노드는 20 이상이어야 한다. 쓰기 지연·뒤처짐·노드 추가·장애는 지연 없이 잰다.

  투표 멤버 장애는 시험의 memnet이 끊긴 노드의 다음 프레임(1초마다 `Progress`)에서 연결을 끊어 1초 안에 알아챈다. 실제
  gRPC에서 연결이 끊기지 않고 멈추면 3초 동안 진행이 없는 것으로 알아채므로 다시 붙기까지 3초 남짓이다.

  같은 컴퓨터에서 투표 멤버 다섯을 파일 저장소에 두면 노드 여섯에서도 쓰기 p99가 64 ms다(다섯이 디스크 하나에서 fsync를
  줄 서기 때문, 노드 300에서 67 ms). 실제 노드의 쓰기 지연에는 그 노드 디스크의 fsync 시간이 더해진다.

## 클러스터 통신 다중 링크

노드 사이의 모든 통신(`cluster_listen`으로 가는 Raft·리스 갱신·쓰기 전달·관찰 노드의 Follow·콘솔·마이그레이션 준비)을
망 여럿으로 잇는다. 한 망(스위치·케이블·NIC)이 끊겨도 다른 망으로 클러스터가 그대로 돈다([설계 문서](../superpowers/specs/2026-11-11-availability-scale-design.md)
§7·§16).

```toml
# /etc/orbivisor/orbivisord.toml (노드마다)
address = "10.0.0.11"                           # API 주소와 인증서 이름(그대로)
cluster_listen = "0.0.0.0:8007"                 # 모든 링크에서 받게
cluster_addresses = ["10.0.0.11", "10.1.0.11"]  # 앞이 우선 링크. 호스트만(IP나 DNS 이름), 포트는 cluster_listen의 것
```

- **값.** 없거나 비면 `address` 하나다(계획 49 전과 같다). 호스트만 적고 포트·중복(같은 IP의 다른 표기, 대소문자만 다른
  이름 포함)은 거절한다. 호스트 규칙은 합류 API와 같다(특수 주소·끝의 점·와일드카드 안 됨). `address`도 같은 규칙이다.
  `address`가 목록에 없어도
  된다(예: API는 관리망, 노드 사이는 전용망 둘). `cluster_listen`은 모든 링크에서 받아야 하므로 `0.0.0.0`이나 `::`로
  둔다. 한 주소로 두고 링크가 둘 이상이면 시작할 때 경고만 남긴다.
- **넘어가기.** 노드마다 첫 링크(우선 링크)를 쓴다. 연결이 안 되면 곧바로, 답이 늦으면 그 링크에서 연속 두 번이거나 그
  링크의 마지막 성공에서 400 ms가 지났을 때 다음 링크로 넘어간다(하트비트 하나가 늦은 살아 있는 링크는 버리지 않는다.
  조용히 죽은 링크에서 마지막 성공 뒤 첫 하트비트가 다음 링크로 가기까지 약 600 ms로, 선거 제한 시간(1~2초)에 걸리지
  않는다; 리스 갱신은 3초 제한 시간 한 번). 연결하지 못한 호출은 같은 호출 안에서 다음 링크로 한 번 더 보낸다(보내지
  않았으므로 안전하다; 답이 늦은 호출, 이미 보낸 뒤 연결이 끊긴 호출은 상대가 받았을 수 있어 다시 보내지 않는다). 모두 안 되면 돌아가며 시도한다. 우선 링크가 아닌 동안
  30초마다 짧은 노드 간 호출(Raft·ping·리스 갱신·Follow 열기) 하나를 우선 링크로 보내 보고, 성공하면 돌아간다(그동안 다른
  호출은 지금 링크로; 콘솔·마이그레이션·쓰기 같은 크거나 긴 호출은 늘 지금 링크로). 넘어가면 `warn` 로그("cluster link failed;
  switching to the next link"), 돌아오면 `info` 로그를 남긴다. 링크 상태는 아직 헬스·지표·웹에 없다(나중에 관리망 검사와
  함께). 링크마다 따로 TCP 연결이라, 죽은 연결 위에서 이미 기다리던 긴 요청(투표 멤버 승격의 따라잡기 같은)은 keepalive
  (30초)까지 걸릴 수 있다(다음 호출은 새 링크로 간다).
- **인증서.** 노드 인증서에 `address`, 모든 `cluster_addresses` 호스트, localhost 셋이 들어간다(만들기·합류). 기존 노드에
  링크를 더하고 다시 시작하면 노드가 클러스터 CA로 같은 키에 인증서를 다시 서명해 쓴다("node certificate signed again
  with the new names" — 나갔다 다시 합류할 필요가 없다). 다시 서명하지 못해 인증서에 이름이 없는 링크는 클러스터에
  알리지 않는다(경고 "the node certificate does not name these cluster links").
- **잘못된 링크.** 다른 노드의 주소를 링크로 적으면(오타, 다시 쓴 IP) 그 노드에 갈 요청을 이 노드가 받게 된다. 그래서
  다른 노드의 링크와 겹치는 링크로는 합류하지 못하고(400), 리더도 그런 링크로 멤버십을 고치지 않는다(경고 "not updating
  the cluster links of a node"). 노드 간 호출은 가려는 노드의 id(`orbivisor-target` 메타데이터)를 실어 보내고, 받은 노드가
  다른 노드면 거절해 보내는 쪽이 다음 링크로 넘어간다(옛 노드는 싣지 않으므로 그대로 받는다).
- **보기.** `GET /api/v1/cluster`의 `members[].cluster_addresses`(모든 링크, 첫 것이 `cluster_address`)와
  `orbivisorctl -o json cluster status`에 보인다(표는 우선 링크만). 웹 노드 목록의 클러스터 주소 열은 둘째 링크부터 우선
  링크 아래 작게 보인다.
- **마이그레이션.** VM 메모리·디스크 스트림은 대상 노드에 지금 쓰는 링크의 호스트로 간다(우선 링크가 죽었어도 옮긴다).
  그래서 `[migration] ports`를 모든 링크의 망에서 연다.
- **업그레이드.** 노드 기능 `multi-link`다. 모든 노드(위트니스·관찰 노드 포함)가 이 버전이 되기 전에는 링크가 멤버십에
  들어가지 않아 첫 링크 하나로 돈다(옛 노드는 여러 링크 항목을 첫 링크 하나로 읽는다). 모든 노드가 알리면 리더가 1초마다
  노드 하나씩 멤버십(관찰 노드는 관찰 노드 목록)의 링크를 그 노드가 적은 것으로 고친다. 여러 링크로 합류(`cluster
  join`)는 업그레이드가 끝난 뒤에 된다(그 전에는 409 `cluster_upgrading`; 새 노드는 첫 링크가 죽어 있어도 로그를 받도록
  합류 때 모든 링크를 싣는다). 조인 URL의 노드가 아직 옛 버전이면 모르는 필드(`cluster_addresses`)로 거절하고, 합류하는
  노드는 "upgrade every node first"로 알린다 — 모든 노드를 먼저 올리거나 링크 하나로 합류한 뒤 링크를 더한다. **주의:** 이때 설정의 링크가 멤버십의 주소와 다른 기존 노드(예: `address`를 바꾸고 다시
  시작한 노드)는 첫 링크도 그 노드의 설정 값으로 바뀐다. 업그레이드 전에 노드마다 `address`(또는 `cluster_addresses`)가
  다른 노드가 닿는 주소인지 본다. `address`도 이제 합류 API와 같은 호스트 규칙으로 검사하므로(끝의 점·멀티캐스트 등은
  거절되어 노드가 시작하지 않는다) 올리기 전에 확인한다.
- **시험.** `cargo test -p orbivisord --test cluster`가 우선 링크를 아무도 듣지 않는 127.0.0.2로 둔 세 노드(`cluster_listen`은
  127.0.0.1)로 합류·쓰기 전달·리더 kill -9 뒤 새 리더를 확인하고(macOS는 연결이 응답 없이 시간 초과, Linux는 거절이라
  두 가지 모두 "죽은 우선 링크"다), 링크 하나로 만든 노드에 `cluster_addresses`를 더해 다시 시작하면 인증서와 멤버십이
  바뀌는지 본다. 링크를 도중에 끊고 되살리기는 memnet(`cargo test -p orbivisor-cluster --test links`)과 gRPC
  (`cargo test -p orbivisor-peer --test grpc`) 시험이 본다.

## 노드 유지보수와 비우기

노드를 끄기 전에 옮겨질 VM과 끊길 통신을 볼 수 있다: [저장하기 전에 미리 보기](flows.md#저장하기-전에-미리-보기).

커널·펌웨어를 올리거나 하드웨어를 손보기 전에 노드를 **유지보수 모드**로 두고 실행 중인 VM을 다른 노드로 옮긴다
(Proxmox의 노드 유지보수, vSphere의 유지보수 모드와 같은 자리). 유지보수 노드에는 새 VM을 놓지 않는다: 스케줄러의
자동 배치, HA 복구 대상, 마이그레이션 대상에서 빠진다. **비우기**는 노드를 유지보수로 바꾸고 그 노드의 실행 중인
VM을 스케줄러가 고른 노드로 하나씩 라이브 마이그레이션한다. 로컬 디스크 VM은 복제본이 있는 노드를 먼저 고른다(위
"로컬 디스크 복제와 HA").

```bash
orbivisorctl node drain node1 --wait     # 유지보수로 바꾸고 모두 옮길 때까지 기다린다: "node node1 drained"
orbivisorctl node drain node1            # 기다리지 않는다: "drain of node1 started (task …); follow it with `orbivisorctl task get …`"
orbivisorctl node list                   # MAINTENANCE 열
orbivisorctl node maintenance node1 off  # 유지보수 끝: "node node1: maintenance off"
orbivisorctl node maintenance node1 on   # VM은 옮기지 않고 배치만 막는다
```

웹은 노드 화면 행 메뉴의 "노드 비우기…"(확인 대화상자에 옮길 실행 중 VM 수와 로컬 디스크 복사 안내, 그 뒤 작업을
따라감 — 오프라인·macOS(HVF)·비우는 중인 노드는 이유와 함께 막힘)와 "유지보수 시작/끝"이다. API는 `POST /api/v1/nodes/{key}/drain`(본문 없음, admin, 202와 작업
`node-drain`)이고, 유지보수 켜기·끄기는 노드 수정 `PUT /api/v1/nodes/{key}`의 `spec.maintenance`(admin, If-Match)다.

VM 몇 대를 원하는 노드로 한 번에 옮기려면 노드 상세 VM 탭에서 골라 일괄 막대의 "마이그레이션"을 쓴다(계획 148, `vm.migrate` — admin이
아니어도 된다). VM 하나의 마이그레이션처럼 라이브·콜드를 고른다. 4개씩 요청하고 서버의 [이동 입장 제어](vms.md#이동-입장-제어)가 차례를 정한다.
대상은 한 노드이고 **노드를 유지보수로 두지 않으므로** 그동안 새 VM이나 HA 복구가 이 노드에 놓일 수 있다 — 하드웨어 작업 전에는 비우기를 쓴다.

**절차.** 한 노드씩:

1. `orbivisorctl node drain <노드> --wait`(어느 노드에서 해도 된다 — 옮기는 일은 비우는 노드의 실행기가 한다). 실패하면
   옮기지 못한 VM과 이유가 나온다 — 그 VM을 끄거나 손으로 옮긴 뒤 다시 `drain`한다.
2. 노드를 손본다(업그레이드 `orbivisorctl node upgrade <노드> --wait` — 다른 노드에 로그인해서, 커널 업데이트, 재부팅,
   하드웨어). 비우기가 성공했으면 그 노드에 HA VM이 없으므로 orbivisord를 멈춰도 watchdog이 꺼져 재시작되지 않는다(위
   "HA VM과 자기 강제 차단").
3. `orbivisorctl node list`에서 ONLINE을 확인하고 `orbivisorctl node maintenance <노드> off`. 옮긴 VM은 돌아오지 않는다(필요하면
   `vm migrate`).

- **비우기 요청.** 거절: 노드가 없으면 **404**, 위트니스(`node "X" is a witness node and runs no VMs`)나 오프라인
  노드(`node "X" is offline; HA recovers the HA VMs of an offline node` — 꺼진 노드의 HA VM은 HA 복구가 맡는다)는
  **409** `node_unavailable`, 그 노드의 비우기 작업이 끝나지 않았으면 **409** `node_busy`, 비우기를 모르는 노드(위트니스
  포함)가 남았으면 **409** `cluster_upgrading`("some nodes do not support node drain yet (…); upgrade them first"). 버전이
  아니라 노드가 등록할 때 적는 기능 표시(`status.features`의 `node-drain`)를 보므로, 비우기가 처음 들어간 버전으로 올리는
  동안은 못 쓰고(그때는 `vm migrate`와 유지보수 시작으로) 그 뒤의 롤링 업그레이드에서는 버전이 섞여도 된다. 옛 버전
  리더가 노드 상태를 다시 쓰며 이 표시를 지워도 노드가 1분마다 다시 적으므로 다음 주기에 되살아난다 — 새 버전 노드의
  이름이 `cluster_upgrading`에 나오면 1분쯤 뒤 다시 하거나 그 노드의 orbivisord를 다시 시작한다. 노드를
  유지보수로 바꾼 뒤(이미면 그대로) 작업을 만든다. 작업이 실패해도 노드는 유지보수로 남는다.
- **무엇을, 어떻게.** 비우는 노드의 실행기가 그 노드에 배정되고(`spec.node`) 원하는 상태가 running인 VM을 HA 우선순위가 높은
  VM, 메모리가 작은 VM, 이름 순으로 노드당 보내기 수(설정 › 마이그레이션, 기본 2)만큼 함께 옮긴다(계획 118). 꺼서 옮기는
  VM(GPU·기밀 VM의 `restart`, 업그레이드의 콜드)도 같은 수 안에서 함께 가고, 함께 도는 옮기기가 대상에 잡은 자리(메모리·GPU·기밀
  VM 자리)를 센다(계획 149). 친화 묶음만 혼자 간다. VM에 다른 작업(전원·스냅샷·마이그레이션 등)이 있으면 끝나기를 `[migration] timeout`(기본 30분)까지
  기다린다. 대상은 VM 만들기의 스케줄러와 같은 규칙(온라인, 유지보수·위트니스 아님, 아키텍처·디스크 풀·브리지·방화벽, HA
  VM이면 HA 가능 노드)을 지나고 macOS(HVF) 노드가 아니며 남은 메모리가 VM 메모리 이상인 노드 가운데 부하 점수가 가장 좋은
  노드(옮기는 VM 자신의 부하는 모름, 같으면 미할당 메모리가 많은 노드, 그다음 id가 작은 노드 — 위 "최적 배치")다. 비우기
  중에는 최적 배치가 쉰다. 로컬 디스크 VM은 그 디스크의 같은 이름의 풀을 쓸 수 있는 노드만 고르고 디스크를
  그 풀에 복사한다("라이브 마이그레이션"의 "로컬 디스크 복사" — 비우기는 `pool`을 고르지 않는다). 마이그레이션은 `vm
  migrate`와 같은 확인을 거친 보통의 `vm-migrate` 작업이고(작업 목록에 하나씩 보인다), 비우기는 그것이 끝나기를 기다린다
  (`[migration] timeout`의 두 배와 1분까지, 디스크를 복사하면 `disk_timeout`을 더해서 — 넘으면 `migration task did not
  finish`). 그 사이 VM이 꺼지거나 지워지거나 다른 노드로 갔으면 넘어가고(다시 나타나면
  세 번까지 다시 보고, 그 뒤에도 다시 나타나면 `busy`), 확인과 작업 만들기 사이에 다른 작업이 끼면 한 번 더 기다려 다시
  한다. 비우기 작업에는 일반 작업의 시간 제한(600초)이 없다.
- **성공은 노드가 빈 것이다.** 옮길 VM이 없어도 이 노드로 들어오던 마이그레이션(비우기 전에 시작한 `vm migrate`)이
  있으면 끝나기를 `[migration] timeout`까지 기다려(넘으면 `busy`) 들어온 VM도 옮긴다. 비우기가 옮긴 VM이 비우기 중에
  다시 들어오면 한 번 더 옮기지 않고 `moved back during the drain`으로 남긴다.
- **옮기지 못한 VM.** 로컬 디스크 VM인데 디스크 복사를 모르는 노드가 있음(`disks on a local pool (some nodes do not
  support storage migration yet)`)이나 스냅샷이 있음(`disks on a local pool and snapshots`), 로컬 디스크의 같은 이름 풀을
  쓸 수 있는 노드가 없음(`no node can take its local disks` — 디스크 풀만 아니면 받을 노드가 있을 때), macOS(HVF)
  노드(`hvf node`), 받을 노드가 없음(`no node with capacity`), 바쁨(`busy` — VM의 다른 작업이나 이 노드로 들어오는 마이그레이션이 `[migration] timeout`까지
  끝나지 않음, 다시 기다린 뒤에도 마이그레이션 작업 만들기가 다른 작업과 겹침, 사라졌다 다시 나타나기를 세 번 넘게 함),
  마이그레이션 작업이 끝나지 않음(`migration task did not finish`), 다시 들어옴(`moved back during the drain`),
  배치 규칙 때문에 받을 노드가 없음(`placement rule …` — hard affinity로 묶인 같은 노드의 VM은 묶음 전체를 받을 노드로 함께
  옮긴다, "배치 규칙과 HA 정책"), 마이그레이션 실패(그 작업의 오류 — 대상 풀의 공간 부족 등)는 그 노드에 남기고 다음 VM으로 간다. 끝에 작업이 "N VM(s)
  were not moved: db (disks on a local pool and snapshots), …"로 실패한다(`--wait`면 이 오류와 종료 코드 1). 꺼진 VM은 옮기지 않는다 — 노드에 배정된 채 남고, 켤 때 다른 노드로 간다(아래).
- **유지보수를 끄면 멈춘다.** 비우기는 VM마다(VM이 자리 잡기를 기다린 뒤 마이그레이션을 시작하기 직전에도, 들어오는
  마이그레이션을 기다리는 동안에도) 노드를 다시 읽어 유지보수가 끝났으면 "drain stopped: maintenance ended"로
  실패한다(옮기는 중인 마이그레이션은 끝까지 간다). 그래서 `orbivisorctl node maintenance <노드> off`는 끝나지 않은 비우기가
  있으면 stderr에 `warning: the running drain of X stops (task T)`를 알리고, 웹은 "유지보수 종료" 전에 "끝내면 진행 중인
  비우기가 멈춥니다"로 묻는다. orbivisord가 비우기 도중 다시 시작하면 작업은 "interrupted"로 실패한다. 노드는 유지보수로
  남으므로 다시 `drain`하면 남은 VM부터 옮긴다.
- **유지보수 노드에 고정된 VM 켜기.** 꺼진 VM은 노드 배정을 그대로 두므로, 유지보수 노드에 배정된 꺼진 VM을 켜면
  스케줄러가 다른 노드를 골라 VM의 노드를 바꾸고 그곳에서 켠다(UEFI 변수는 옛 노드에서 받아 온다(옛 노드가 꺼져
  있으면 경고 뒤 켜는 노드의 파일·템플릿) — "라이브 마이그레이션"). 고를 노드가 없으면(디스크가 그 노드의 로컬
  풀에만 있는 등) **409** `node_unavailable`("node "X" is in maintenance and no other node can run this VM; end
  maintenance first"). 아직 그 노드에서 돌거나 멈추는 중인 VM은
  옮기지 않는다. VM 만들기·편집에서 유지보수 노드를 새로 고르면 **409** `node_unavailable`("… is in maintenance and
  cannot take VMs; end maintenance first")이고, 이미 그 노드에 있는 VM의 다른 편집은 막지 않는다.
- **SDN 자동 관리와 노드 더하기·빼기(계획 92).** SDN 자동 관리면 합류한 Linux 노드는 손 명령 없이 OVN chassis가 되고(`cluster join` 끝 줄),
  중앙이 목표 수(기본 3)보다 적으면 그 노드가 중앙 후보가 된다. 유지보수 노드는 첫 세우기·중앙 후보에서 빠지고, 꺼진 중앙이라도 유지보수면
  바꾸지 않는다 — 30분(`replace_after_secs`) 넘게 꺼진 중앙만 새 중앙을 먼저 더한 뒤 내쫓는다. OVN 중앙인 노드를 지우거나 `cluster leave`하려면
  먼저 중앙에서 뺀다(409 `sdn_central_on_node` — 웹은 "중앙 역할 이전 후 제거"). 손으로 뺀 중앙은 다시 넣지 않는다. 자세한 것은
  [SDN 자동 관리](network.md#자동-관리-계획-92).
- **대기 노드(계획 93).** DPM이나 `orbivisorctl node standby`가 노드를 비워 OS로 끈 상태다 — 유지보수 그대로(그래서 `node_offline`·노드 경보가 조용하다)이고
  Raft 멤버십에 남는다. 노드 목록·인프라 맵에 "대기" 칩·달 표시, 노드 상세에 대기 띠와 **깨우기** 단추가 보인다. 깨우기는
  `orbivisorctl node wake <노드>`(WoL·BMC·명령 차례로, 방법마다 5분·모두 15분 — 넘으면 `wake_failed`와 경보 `node_wake_failed`). 깨어나면 전원 관리가 켠 유지보수를
  저절로 푼다. **롤링 업그레이드 전에 대기 노드를 모두 깨운다** — 꺼진 노드는 올라가지 않고, 옛 판 대기 노드가 남으면 새 기능이 켜지지 않는다. 한 번에 모두
  깨우려면 `orbivisorctl node wake --all`(대기·깨우기 실패 노드 모두 — 손으로 넣은 대기도), DPM이 다시 끄지 않게 하려면 `orbivisorctl dpm set mode=off`(DPM이
  넣은 대기만 깨움). 업그레이드 Task가 도는 동안 DPM은 끄기를 멈춘다. 관리자가 유지보수로 둔 노드(`node drain`·`maintenance on`)는 DPM이 끄지 않는다. 자세한 것은
  [에너지와 전원 관리](energy.md#손으로-대기깨우기).
- **GPU VM(계획 94).** 라이브로 옮기지 못하므로 VM의 이동 정책대로 한다 — `block`(기본)이면 남기고 "N GPU VM(s) block the drain: …"로 실패, `restart`면
  콜드 마이그레이션으로 옮겨(`vm-move-cold`) 다른 GPU 노드에서 켬, `stop`이면 끔. 비우기 대화상자에서 그 노드 GPU VM의 정책을 한 번에 바꾼다([GPU](gpu.md#옮기기-이동-정책과-콜드-마이그레이션)).
- **함께 옮기기(계획 118).** 비우기는 노드당 보내기 수(설정 `migration.send`, 기본 2)만큼 함께 옮긴다. 차례는 HA 우선순위가
  높은 VM, 그다음 메모리가 작은 VM이다. 친화 묶음·GPU·기밀 VM은 혼자 옮긴다. 각 이동은 [이동 입장 제어](vms.md#이동-입장-제어)를
  거친다 — 몫이 모자라면 줄을 서고, 줄 선 이동이 받을 노드의 자리를 미리 잡아 두 VM이 한 노드의 같은 자리를 노리지 않는다.
- **한계.** 로컬 디스크 VM은 같은 이름의 풀로만 옮기고 스냅샷이 있으면 옮기지 못한다. 디스크 복사는 오래 걸릴 수 있다.
  진행률은 각 `vm-migrate` 작업으로 본다. 손으로 한 비우기는 유지보수가 끝나도 VM을 원래 노드로 되돌리지 않는다(클러스터
  업그레이드는 "되돌리기"를 고를 수 있다 — 아래). 볼륨 만들기·백업 같은 작업의 노드 고르기는 유지보수를 보지 않는다.

## 클러스터 업그레이드

노드를 하나씩 유지보수로 바꾸고 VM을 옮긴 뒤 패키지를 올리고 다시 켜고, 건강을 확인하고 유지보수를 푼다(vSphere Lifecycle
Manager의 롤링 업데이트와 같은 자리, 계획 118). 리더가 지휘하고 상태는 클러스터 기록(`cluster-upgrade` 종류)에 있으므로 리더가
바뀌어도 새 리더가 이어 간다. 위트니스를 처음, 리더를 마지막에 올린다.

```bash
orbivisorctl cluster upgrade check                     # 사전 점검과 기본 계획(노드 차례, 노드마다 VM이 갈 곳·예상 시간)
orbivisorctl cluster upgrade preview --restart daemon --vm db=cold --vm build=skip
orbivisorctl cluster upgrade start --wait              # 노드 단계가 바뀔 때마다 stderr에 "node2: restart" — 끝나지 않고 멈추면 종료 코드 1
orbivisorctl cluster upgrade status                    # 가장 최근 것: 노드마다 상태·단계·전후 판·옮긴 VM 수·까닭
orbivisorctl cluster upgrade pause|resume|abort        # 일시정지(하던 단계는 끝까지)·이어 가기·중단
orbivisorctl cluster upgrade retry|skip                # 멈춘(실패한) 노드: 그 단계를 다시, 또는 그 노드를 건너뛰고 다음으로
orbivisorctl cluster upgrade list
```

웹은 **설정 › 업데이트**의 "클러스터 업그레이드" 카드다: 고를 것(패키지·다시 켜기·되돌리기) → "계획 보기"(점검 목록, 노드 차례와
역할, 노드마다 VM 줄 — 옮길 곳·메모리·예상 시간, 라이브로 못 옮기는 VM은 처리를 고르는 칸) → "업그레이드 시작". 도는 동안은 노드마다
단계 막대(유지보수 → 비우기 → 패키지 → 다시 켜기 → 건강 확인 → 유지보수 풀기 → 되돌리기)와 일시정지·중단, 멈추면 다시 시도·
이 노드 건너뛰기가 보인다. API는 `GET /api/v1/cluster-upgrades/check`, `POST …/preview`, `POST /api/v1/cluster-upgrades`(202),
`GET …/cluster-upgrades[/{name}]`, `POST …/{name}/actions/pause|resume|abort|retry|skip`, `DELETE …/{name}`(끝난 것만)이다. 읽기는
`cluster.read`, 만들기·동작은 admin.

- **고를 것.** 올린 업데이트 파일([업데이트 파일로 올리기](patching.md#업데이트-파일로-올리기)), 패키지 `apt`(기본 — 노드 업그레이드 Task와 같은 `apt-get dist-upgrade`) 또는 `skip`(패키지는 이미 다른 방법으로
  깔았다 — RPM·바이너리 복사 노드, 다시 켜기와 확인만). 다시 켜기 `auto`(기본 — 커널 패키지가 있으면 재부팅, 아니면 orbivisord만),
  `daemon`, `reboot`. `--move-back`이면 노드를 올린 뒤 그 노드에서 옮겼던 VM을 되돌린다. VM별 처리(`--vm VM=…`): `live`(라이브 이동 —
  기본), `cold`(콜드 마이그레이션), `stay`(옮기지 않음 — 노드가 다시 켜지는 동안 그대로·재부팅이면 멈춤), `skip`(그 VM이 있는 노드를 올리지
  않음).
- **사전 점검.** 막음: 끝나지 않은 업그레이드(`upgrade_running`), 투표 노드가 셋보다 적음(`quorum_margin` — 다시 켜는 동안 과반이
  없다, `--allow-no-quorum-margin`이면 주의로), 오프라인 노드, 업데이트 확인을 못 하는 노드(`apt`일 때), 도는 마이그레이션·비우기·
  노드 업그레이드(`busy`), VM이 갈 곳 없음(`evacuation`), 비우면 HA 예비(`ha_reserve`)가 깨짐. 주의: 이미 유지보수인 노드, 지난 업데이트
  확인 실패, 도는 백업, 판 건너뛰기(`version_skip`), 노드마다 다른 데이터 형식(`data_format` — 지난 업그레이드가 덜 끝남), 라이브로 못 옮기는
  VM(`unmovable_vms` — GPU·기밀·노드 로컬 ISO·macOS HVF 노드: 처리를 고른다). 막는 점검이 있으면 시작은 **409**
  `upgrade_precheck_failed`(`details.checks`에 점검 목록)다. 점검마다 `code`·`level`·영어 `message`와, 화면이 제 말로 옮길 값
  `params`(있을 때만 — `upgrade_running`의 `name`, `quorum_margin`의 `voters`, `busy`의 `kinds`, `backups`의 `count`)가 있다.
- **노드마다.** 유지보수 → 비우기(위 "노드 유지보수와 비우기" — VM별 처리를 따른다) → 패키지 → 다시 켜기(Task `node-restart`:
  `systemd-run`으로 2초 뒤 `systemctl restart orbivisord` 또는 `systemctl reboot`) → 건강 확인(노드가 온라인이고 다시 켜진 시각
  `status.started_at`이 바뀌었고 판과 기능을 다시 알림 — 연달아 두 번) → 유지보수 풀기 → (고르면) 되돌리기. 한 단계가 실패하면 그
  노드에서 멈추고(`blocked`) 사람을 기다린다 — 고친 뒤 다시 시도하거나 건너뛰거나 중단한다. 중단은 하던 단계를 끝내고 지금 노드의
  유지보수를 푼다. 끝나면 감사 로그 `cluster-upgrade.finish`에 한 줄 요약("3 node(s) upgraded, … VM(s) moved")이 남는다.
- **섞인 판.** 업그레이드는 모든 노드가 기능 `cluster-upgrade`를 알릴 때만 시작한다(아니면 **409** `cluster_upgrading`) — 이 기능이 처음
  들어간 판으로는 손으로(`node drain`·`node upgrade`) 올린다.
- **한계.** 위트니스는 실행기가 없어 지휘하지 않는다 — 판만 보고 건너뛰므로 직접 올린다. 리더가 다시 켜기 Task를 낸 직후 바뀌면 드물게
  다시 켜기가 두 번 일어날 수 있다. 업그레이드 도중 새로 생긴 VM의 처리는 기본(`live`)이다.

## 클러스터 CPU 기준

CPU 세대가 섞인 클러스터에서 모든 노드가 켤 수 있는 공통 CPU를 정한다(vSphere EVC와 같은 자리). 기준은 **모델이 `cluster`인
VM에만** 쓰인다 — `host`·`max`·`x86-64-v*`·QEMU 모델 VM은 기준과 상관없다(클러스터 숨김 목록 `cpu.mask`만 모든 VM에 걸린다,
[취약점 때문에 CPU 기능 숨기기](vms.md#취약점-때문에-cpu-기능-숨기기)). 모델과 플래그 자체는 [CPU 모델과
플래그](vms.md#cpu-모델과-플래그).

| 모드 | 뜻 |
|---|---|
| `off`(기본) | 기준이 없다. `cluster` VM은 `host`처럼 켠다 |
| `auto` | 리더가 x86_64 노드들이 모두 켤 수 있는 가장 좋은 모델을 고른다(아래 셈) |
| 고정(`cpu.pinned`) | 관리자가 아키텍처마다 모델·플래그를 고정한다. 고정이 있는 아키텍처는 모드가 `off`여도 고정을 쓴다(`off`는 auto 셈만 끈다) |

```bash
orbivisorctl settings set cpu.baseline=auto
orbivisorctl cpu baseline
# mode: auto
# auto flags: on
# mask: avx512vbmi
# ARCH    CPU                MODE  LIMITED-BY  CLUSTER-VMS
# x86_64  Skylake-Server-v5  auto  node4       12
orbivisorctl settings set cpu.auto_flags=false           # 모델 밖의 공통 플래그를 더하지 않는다
orbivisorctl settings set cpu.pinned='x86_64:Skylake-Server-v5,-hle;aarch64:neoverse-n1'   # 아키텍처마다 고정(`;`로 여럿)
orbivisorctl settings set cpu.pinned=                    # 고정을 모두 뺀다
orbivisorctl settings set cpu.pinned=x86_64:Icelake-Server-v7 cpu.force=true   # 켤 수 없는 노드가 있어도 고정
orbivisorctl vm create app --cpu-model cluster ...       # 기준을 쓰는 VM
```

웹은 관리 › 설정 › 일반·업데이트 › **CPU**(모드 끔·자동·고정, 고정 모델·플래그, "공통 플래그 추가", "모든 VM에서 숨기기"), 인프라 › 노드·클러스터 › 노드 ›
클러스터 보기의 **"CPU 기준"** 카드(아키텍처마다 기준·이전·바뀐 때·셈에 든 노드·기준을 낮춘 노드·경고·`cluster` VM 수와 접힌
모델 × 노드 표), 노드 상세의 **"CPU 모델"**(QEMU·가속기·벤더·호스트 CPU·읽은 시각, 모델 표, "CPU 모델 다시 읽기")이다. 기준이
있으면 새 VM은 `cluster`로 시작한다. API는 `GET /api/v1/cpu/baseline`(루트 `cluster.read`), `PATCH /api/v1/settings {"cpu":
{"baseline", "pinned", "auto_flags", "mask", "force"}}`(루트 `cluster.admin`, 준 칸만 바꿈, 응답에 `affected_running_vms`),
`GET /api/v1/nodes/{key}/cpu`·`POST /api/v1/nodes/{key}/cpu/refresh`(**202** Task `node-cpu-probe`, `cluster.admin`)다.

- **노드가 CPU를 알리는 법.** orbivisord가 시작할 때 자기 QEMU를 VM과 같은 머신·가속기로 한 번 띄워 QMP로 모델·플래그를 읽고
  (x86 TCG에서 0.3초 안쪽), 결과(**카탈로그**)를 해시 이름의 클러스터 리소스 하나로 올린다. 같은 QEMU·CPU·가속기인 노드는 같은
  카탈로그를 나눠 쓰고 노드 상태에는 해시만 있다(x86 카탈로그 약 41 KB, aarch64 약 1 KB). 검사 루프가 5초마다 QEMU 바이너리의
  경로·크기·수정 시각을 보고 바뀌면(apt로 QEMU를 올림) 다시 읽는다. 실패한 읽기는 10분마다 다시 하고, 그동안 앞 카탈로그를
  쓴다(`node cpu`의 `error:`). 리더가 어느 노드도 가리키지 않고 1시간 넘은 카탈로그를 지운다. `orbivisorctl node cpu node3`이
  QEMU 버전·가속기·호스트 CPU·읽은 시각과 모델 표(MODEL USABLE MISSING NOTE)를, `--refresh`가 먼저 다시 읽기를 한다(10초
  안팎). 카탈로그가 없는 노드(처음 읽기가 실패, 옛 노드)는 플래그 없는 `host`·`max` VM만 받는다 — 숨김 목록이 있으면 그
  이름을 QEMU가 아는지 확인할 수 없어 아무 VM도 켜지 않는다(숨김을 빼고 켜서 감춘 기능을 드러내지 않는다).
- **auto 셈(x86_64).** 위트니스가 아닌 이 아키텍처의 **등록된 노드 모두**가 대상이다 — 꺼진 노드·유지보수 노드도 센다(잠깐
  꺼진 노드 때문에 기준이 오르내리지 않게). 카탈로그가 아직 없는 노드는 빼고 경고(`node "x" has no CPU catalog yet and is left
  out`)로 적는다. 노드가 알린 해시의 카탈로그 리소스가 클러스터에 없으면(올리기가 실패했거나 정리 작업과 겹침) 리더는 그 노드가
  **온라인이고 그 읽기가 10분 안일 때만** 그 아키텍처의 auto 기준을 앞 기록 그대로 붙잡고(경고 `… the previous baseline is
  kept for up to 10 minutes`), 그 뒤에는 그 노드를 빼고 셈한다(경고 `node "n5" announced a CPU catalog that is missing from the
  cluster and is left out`, 리더 로그에도). 붙잡기는 그 노드의 아키텍처만이고 auto끼리만이다 — 고정·끔·auto로 바꾸기와 숨김
  목록은 곧바로 적용된다. 노드는 카탈로그를 올리지 못하면 새 해시를 알리지 않고 앞 것을 둔 채 다음 검사 회차에 다시 한다. 후보는 모든 대상 노드가 켤 수 있는 버전 모델(별칭이 아님, migration-safe, deprecated 아님) 가운데 모델 벤더가
  모든 노드의 호스트 벤더와 같은 것이고, 정적 확장의 기능이 가장 많은 것(같으면 이름순 뒤, 곧 높은 버전)을 고른다. 호스트
  벤더가 섞였거나(Intel + AMD) TCG 노드가 있으면 QEMU 모델 후보가 없어 모두 켤 수 있는 가장 높은 `x86-64-v*`, 그것도 없으면
  `qemu64-v1`이다. `auto_flags`(기본 켬)면 모든 노드가 줄 수 있고 QEMU가 어느 모델 정의에든 쓰는 플래그를 더한다. 마지막에
  숨김 목록을 끈다.
- **리더가 기록한다.** 리더가 10초마다(정리 작업의 틱) 다시 셈해 결과를 클러스터 상태에 쓰고, 모든 노드가 켤 때 이 기록만
  읽는다 — 그래서 모든 노드가 같은 기준을 쓴다. 모델·플래그가 바뀌면 기록 Task **`cpu-baseline`**(아키텍처, 이전 → 새 모델·
  플래그, 기준을 낮춘 노드 `limited_by`, 영향 받는 실행 중 `cluster` VM 수)이 개요 › 작업과 알림 센터에 보이고(처음부터 성공인
  기록이다 — 실행되는 작업이 아니다), 감사 로그에 `cpu.baseline`(`cpu baseline x86_64 auto: Icelake-Server-v7 ->
  Skylake-Server-v5 (node n4)`)이 남는다. 기준이 없어지면(끔·고정 빼기·그 아키텍처 노드가 모두 빠짐) 새 값 없는 기록이다.
  노드 목록·경고만 바뀌면 기록은 고치지만 Task는 남기지 않는다. 기준 바뀜에 걸리는 경보 규칙 조건은 없다.
- **약한 노드가 들어오면(auto).** 기준이 내려간다 — 합류를 거부하지 않는다(VMware EVC와 다름). **실행 중인 `cluster` VM은
  그대로다**: 켤 때 기록한 CPU로 계속 돌고, 보류 `cpu`(`Icelake-Server-v7 → Skylake-Server-v5 (cluster baseline changed)`)를
  얻으며, 약한 노드로는 옮겨지지 않고(`vm migrate`는 **409** `no_capacity` `node "n4" cannot run CPU model Icelake-Server-v7
  (missing …)`, 웹 마이그레이션 대화상자는 그 노드를 막음) 나머지 노드 사이에서는 지금처럼 옮겨진다. 전원을 껐다 켜면 새
  기준으로 켜져 어디로든 옮길 수 있다. 새로 켜는 `cluster` VM은 처음부터 새 기준이다. 약한 노드를 빼면 기준이 다시 오를 수 있고
  (같은 기록 Task), 실행 중 VM은 "다음 전원 껐다 켜기 때 더 나은 CPU" 보류를 얻는다.
- **고정에서 약한 노드.** 기준은 바뀌지 않는다. 그 노드는 `cluster` VM을 받지 않고, `cpu baseline`의 경고와 LIMITED-BY,
  노드 상세의 "이 노드는 클러스터 기준 VM을 받지 않습니다" 띠로 보인다. 고정을 설정할 때 켤 수 없는 노드가 있으면 **409**
  `cpu_baseline_unsupported`(`details.nodes`·`warnings`)이고 `cpu.force=true`(웹 "강제 고정")로 넘는다. 숨김 목록이 빠진
  플래그를 끄면 그 노드도 켤 수 있으므로 409가 아니다.
- **마이그레이션·HA·배치가 기준을 쓰는 법.** 켜기·배치·복제 배치·HA 복구는 **새로 켜는 것**이라 스펙을 대상 노드에서 지금
  기준·숨김 목록으로 해석해 그 노드의 카탈로그로 켤 수 있는지 본다 — 기준이 내려가도 HA 복구는 새 기준으로 어디서든 켠다.
  라이브 마이그레이션·비우기·최적 배치·HA 되돌아가기는 **도는 VM을 옮기는 것**이라 켤 때 기록한 CPU를 대상이 켤 수 있어야
  한다. 비우기는 갈 곳이 없는 VM을 지금처럼 "옮길 곳 없음"으로 남기되, 모든 후보가 CPU 때문에 받지 못하면 "no node with
  capacity" 대신 그 CPU 까닭을 적는다(라이브 마이그레이션을 막는 `+invtsc`로 도는 VM은 `the VM runs with the CPU flags +invtsc
  that QEMU cannot live-migrate; power cycle it on another node instead`). 꺼진 VM이 고정된 노드가 그 CPU를 켤 수 없으면 켜기가
  켤 수 있는 다른 노드를 고르고, 없으면 **409** `no_capacity`와 노드마다의 까닭이다. 스케줄러가 먼저 거르므로 노드가 켜다가
  실패하는 일은 보통 없다(그래도 노드는 켜기 전에 다시 보고, 못 켜면 `failed to start: the VM's node cannot run CPU model …` —
  VM 상태는 노드 이름을 볼 수 없는 폴더 사용자도 읽으므로 노드 이름을 적지 않는다). **작업자가 스스로 다시 켜는 VM**(크래시,
  호스트의 SIGTERM, 게스트 감시가 멈춘 게스트를 다시 켬)은 다르다: 보류된 새 CPU(바뀐 기준·고정, 실행 중에 바꾼 모델)를 그
  노드가 켤 수 없으면 꺼지기 전에 쓰던 CPU(`cpu_resolved`)로 다시 켜고 바뀜은 보류로 남긴다(로그 `restarting the VM with the
  CPU it ran with; the new CPU stays pending`). 사용자가 하지 않은 전원 껐다 켜기 때문에 VM이 꺼진 채 남지 않게 한 것이다. 그
  CPU도 이 노드가 켤 수 있어야 하고(그 사이 QEMU를 올렸으면 안 될 수 있다) 숨긴 기능을 새로 드러내지 않아야 한다 — 아니면
  지금처럼 꺼진다. 새 CPU는 사용자의 전원 껐다 켜기(`vm reboot`, 정지 후 시작, 켤 수 있는 노드로 옮긴 뒤)에서 적용된다.
- **aarch64.** auto 셈을 하지 않는다(QEMU가 aarch64 모델의 버전·못 쓰는 기능·정적 확장을 주지 않는다). 고정만 되고, QEMU
  모델은 모든 대상 노드가 TCG일 때만 받는다(svc01·svc02 같은 `qemu-tcg` 노드 — 예 `aarch64:neoverse-n1`). KVM·HVF aarch64는
  `host`·`max`뿐이라 `cluster` VM은 `host`로 켜고 `cpu baseline`이 `host (no baseline)`로 적는다. aarch64 QEMU 모델에는
  `enforce`가 없고, 숨김 이름이 그 모델에 없는 속성이면(`neoverse-n1`의 `pauth`) QEMU가 켜지 않는다.
- **업그레이드.** 모든 노드(위트니스 포함)가 기능 `cpu-models`를 알릴 때까지 노드는 카탈로그를 올리지 않고 리더는 기준을
  기록하지 않으며, 설정 `cpu`와 `host`·`max` 밖의 모델은 **409** `cluster_upgrading`이다. 그동안 VM은 지금과 바이트까지 같은
  `-cpu host|max`로 켠다. 올린 뒤 숨김 목록을 더하면 업그레이드 전에 켠 VM에도 보류가 생긴다.
- **한계.** 기준은 클러스터에 하나(아키텍처마다)다 — VM별 기준(vSphere per-VM EVC)·폴더 범위 숨김 목록은 없다. VMware VMX의
  EVC 모드는 가져오지 않는다. 노드의 마이크로코드·CPU 취약점 상태(`/sys/devices/system/cpu/vulnerabilities`)는 보이지 않는다.
  노드 목록에 "CPU 모델" 열은 없다(노드 상세에서 본다).

## 호스트 준비: 예약·전용 CPU와 hugepages

[전용 CPU·hugepages VM](vms.md#numa전용-cpuhugepages)을 받을 노드를 준비한다. **아무 설정이 없는 노드는 지금과 같다** — 모든
CPU가 공유이고, VM에 친화·`AllowedCPUs`를 걸지 않는다. 노드는 자기 NUMA 토폴로지를 스스로 읽어 알리므로, 관리자가 정하는 것은
CPU를 어떻게 나눌지와 hugepages를 얼마나 예약할지다. **Orbivisor는 커널 명령줄과 다른 호스트 서비스를 고치지 않는다** — 그것은
아래 길로 관리자가 하고, Orbivisor는 어긋남을 경고로 알린다.

**노드가 알리는 토폴로지.** Linux orbivisord가 등록할 때와 30초마다(검사 루프 여섯 회차, 노드 설정이 바뀐 회차에는 곧바로)
`/sys/devices/system/{cpu,node}`를 읽어 소켓·코어당 스레드·온라인 CPU, 호스트 NUMA 노드마다 CPU·메모리·hugepages 풀(크기마다
전체 수), 노드 사이 거리, SMT 형제 묶음, L3 캐시 묶음, 커널이 아는 페이지 크기, `isolcpus`·`nohz_full`을 노드 상태에 쓴다(바뀔
때만, 2소켓 256 CPU에서 약 1.9 KB). 빈 자원(빈 전용 CPU·빈 hugepages)은 VM을 켤 때마다 바뀌므로 노드 상태에 넣지 않고 VM 기록에서
셈한다. 커널에 NUMA가 없으면 노드 0 하나로 본다. CPU를 오프라인으로 만들거나 hugepages 수를 바꾸면 30초 안에 보인다. macOS
노드·위트니스는 토폴로지가 없다(게스트 vNUMA만 되는 노드). 모든 노드가 기능 `numa`를 알릴 때까지는 읽기만 하고 쓰지 않는다.

### 세 CPU 집합

| 집합 | 무엇이 도나 | 정하는 법 |
|---|---|---|
| **예약**(`reserved_cpus`) | 호스트 OS·orbivisord. VM 스레드는 두지 않는다 | 관리자가 준다. 비우면 없음 |
| **전용**(`dedicated_cpus`) | 전용 VM의 vCPU와 `emulator isolate`의 에뮬레이터 스레드만. 한 pCPU에 한 vCPU | 관리자가 준다. 비우면 이 노드는 전용 VM을 받지 않는다 |
| **공유**(나머지) | 공유 VM 전체와 전용 VM의 `emulator shared` 에뮬레이터 스레드 | 온라인 CPU − 예약 − 전용. 비면 안 된다 |

- 예약이 있으면 orbivisord가 자기 모든 스레드의 친화를 예약 CPU로 둔다(시작할 때와 바뀔 때, 빼면 orbivisord가 뜰 때의 친화로
  되돌림). QEMU·swtpm은 띄울 때 공유 집합(전용 VM은 에뮬레이터 집합)으로 다시 걸므로 예약 CPU에 갇히지 않는다.
- 노드 설정이 없으면 Orbivisor는 VM 스레드의 친화를 건드리지 않는다: QEMU는 orbivisord의 친화를 물려받고, 검사 루프는 고정한 적
  없는 VM을 보지 않는다. 관리자가 `orbivisord.service`의 `CPUAffinity=`나 `taskset`, 컨테이너 cpuset으로 VM을 좁혀 둔 것은 그대로다.
  설정을 지우면 Orbivisor가 고정했던 VM만 한 번 orbivisord가 뜰 때의 친화로 풀고 그 뒤로는 손대지 않는다. cgroup cpuset(컨테이너,
  슬라이스 `AllowedCPUs`)이 자른 친화는 맞은 것으로 본다.
- 공유 집합이 바뀌면 검사 루프가 도는 공유 VM의 스레드 친화와 스코프 `AllowedCPUs`를 곧바로 다시 건다(swtpm은 켤 때의 집합에
  남는다). 전용 VM은 기록된 pCPU 그대로다.
- 검증(**400** `invalid_host_resources`, `node "n1": …`): 온라인 CPU의 부분집합, 예약·전용이 겹치지 않음, 공유가 비지 않음, 예약의
  호스트 노드가 있음, 같은 (크기, 호스트 노드)를 두 번 주지 않음. 토폴로지가 없는 노드(macOS·위트니스·아직 알리지 않음)에는 줄 수
  없다.
- **바꾸기와 도는 VM.** 도는 전용 VM의 pCPU가 새 전용 집합 밖으로 나가면 **409** `host_cpus_in_use`(`details.vms`), 예약을 Orbivisor
  VM이 쓰는 hugepages 아래로 줄이면 **409** `hugepages_in_use`(`details.short`, `2M@0: 100 reserved, 128 used`)다. `--force`(웹 "그래도
  저장")면 쓰고 응답 머리 `orbivisor-warning`에 VM과 밖으로 나간 CPU를 적는다 — 그 VM은 기록된 pCPU에 그대로 있다가 다음 전원 껐다
  켜기 때 새 전용 집합에서 다시 고른다.
- `PUT /nodes/{key}`에서 `host_resources` 칸이 **없으면 그대로 둔다**(이 칸을 모르는 옛 클라이언트가 노드 설정을 조용히 지우지
  않게). 지우기는 `{}`(CLI `--clear`)다. 감사 설명 예: `node set n1 host_resources dedicated=4-31 reserved=0-1 hugepages=2M:1024@0`.

```bash
orbivisorctl node topology node1               # 토폴로지·세 집합·호스트 노드마다 사용·도는 VM의 고정·경고
orbivisorctl node topology node1 --live        # 노드에 직접 물은 빈 메모리·빈/남는 hugepages·orbivisord 친화도
orbivisorctl node resources node1              # 지금 설정(없으면 none)
orbivisorctl node resources node1 --reserved-cpus 0,16,32,48 --dedicated-cpus 4-15,20-31,36-47,52-63 \
  --hugepages 2M:4096@0,2M:4096@1             # 준 칸만 바꾼다(If-Match로 쓴다)
# node node1: dedicated=4-15,20-31,36-47,52-63 reserved=0,16,32,48 hugepages=2M:4096@0,2M:4096@1
orbivisorctl node resources node1 --dedicated-cpus 8-15,24-31,40-47,56-63 --force   # 도는 전용 VM이 있어도
orbivisorctl node resources node1 --clear      # 설정 지우기(공유 = 모든 CPU, 지금과 같다)
orbivisorctl node resources node1 --reserved-memory 4096   # 호스트 예약 메모리(MiB, auto = 자동 — 용량 계획의 호스트 예약)
```

웹은 인프라 › 노드·클러스터 › 노드 › 노드 상세의 **"NUMA 토폴로지"**(격자·호스트 노드 표·거리·경고)와 관리자의 **"호스트 리소스 설정"** 대화상자,
노드 목록의 "전용 CPU"·"Hugepages" 열이다([웹 화면 둘러보기](web-ui.md#numa-화면)). API는 `GET /api/v1/nodes/{key}/topology`·
`GET /api/v1/topology/usage`(루트 `cluster.read`), `PUT /api/v1/nodes/{key}`의 `host_resources`(`cluster.admin`, `?force=true`)다.

### hugepages: 부팅 때와 실행 중 예약

Orbivisor VM은 hugepages를 memfd hugetlb로 쓰므로 **hugetlbfs 마운트는 필요 없다**. 노드가 가진 풀(크기·호스트 노드마다 전체
수)을 스케줄러가 세고, VM을 켤 때 미리 잡는다(prealloc). 풀은 두 길로 만든다.

- **부팅 때(커널 명령줄, 1G에 권함).** 1G 페이지는 연속된 1 GiB가 있어야 해서 부팅 뒤에는 조각 때문에 모자라기 쉽다.
  `hugepagesz=1G hugepages=64`(커널이 노드에 고르게 나눔) 또는 노드마다 `hugepagesz=1G hugepages=0:32,1:32`. 2M도 이렇게 해도 된다.
- **실행 중(노드 설정, 2M에 알맞음).** `node resources --hugepages 2M:4096@0,1G:8@1`(크기:페이지 수[@호스트 노드])을 주면
  orbivisord가 시작할 때와 설정이 바뀔 때 `/sys/devices/system/node/node<N>/hugepages/hugepages-<kB>kB/nr_hugepages`(호스트 노드를
  안 정하면 `/sys/kernel/mm/hugepages/…`)에 그 수를 쓴다. 커널이 덜 잡으면 다시 시도하지 않고 경고로 남긴다(다시 하려면 설정을
  바꾸거나 orbivisord를 다시 시작). 설정에서 뺀 예약은 커널의 수를 **그대로 둔다**(다른 쓰임새일 수 있다 — 되돌리려면 직접
  `echo 0 > …/nr_hugepages`). 부팅 때 예약한 수와 같은 값이면 쓰지 않는다.
- **메모리 셈.** hugepages 풀은 보통 VM이 쓸 수 없으므로 스케줄러의 빈 메모리(순위·비우기·마이그레이션 확인)는 노드 메모리에서
  풀을 뺀 값이고, hugepages VM의 메모리는 풀에서 센다. 풀을 크게 잡으면 공유 VM이 들어갈 메모리가 그만큼 준다.

### 호스트 프로세스 떼어 두기: isolcpus와 cgroup

전용 CPU에서 VM의 vCPU만 돌게 하려면 다른 호스트 프로세스와 인터럽트를 그 CPU 밖으로 보내야 한다. Orbivisor가 하는 것과 하지
않는 것:

- **Orbivisor가 하는 것.** VM마다 systemd 스코프(`opl-vm-<id>`)에 `AllowedCPUs=`(cgroup v2 `cpuset.cpus` — 전용 VM은 자기 pCPU ∪
  에뮬레이터 CPU, 공유 VM은 공유 집합)를 걸고, QEMU의 모든 스레드에 `sched_setaffinity`를 건다(vCPU는 자리마다 pCPU 하나, 나머지는
  에뮬레이터 집합). `AllowedCPUs`는 cgroup v2에 `cpuset` 컨트롤러가 있고 `[hypervisor] systemd_scope`가 켜져 있을 때만이다(노드
  토폴로지의 `cpuset`). 없으면 친화만 건다 — root는 친화를 넓힐 수 있으므로 상한은 스코프가 쥔다. 커널 일꾼 스레드(`kvm-nx-lpage-
  recovery`·`vhost-*`, `PF_USER_WORKER` 등)는 커널이 친화를 정하므로 건드리지 않는다(스코프 cpuset 안에 있다). 검사 루프가 30초마다
  스레드 친화를 기록과 견줘 다르면 되돌린다.
- **관리자가 하는 것(권함).**
  1. **모든 서비스를 예약 ∪ 공유로**: `/etc/systemd/system.conf`의 `CPUAffinity=`(재부팅 뒤 PID 1과 모든 서비스가 물려받음).
     orbivisord는 그 안에서 다시 예약 CPU로 좁히고, QEMU는 root로 친화를 넓혀 전용 CPU에 vCPU를 둔다.
  2. **지연이 중요하면 커널에서 떼기**: `isolcpus=domain,managed_irq,<전용>`(스케줄러 부하 분산과 관리 인터럽트에서 뺌)과
     `irqaffinity=<예약>`. 선택으로 `nohz_full=<전용>`·`rcu_nocbs=<전용>`(타이머 틱·RCU 콜백 떼기). `isolcpus`의 CPU는 커널이 부하를
     옮기지 않으므로 고정한 스레드만 돌 곳에만 준다 — 공유 CPU에 주면 공유 VM의 스레드가 한 CPU에 몰린다.
  3. **`system.slice`를 묶지 않는다.** VM 스코프가 `system.slice` 안에 있으므로 `systemctl set-property system.slice AllowedCPUs=`는
     VM까지 묶는다(VM 스코프를 따로 된 슬라이스로 옮기는 것은 하지 않았다).
- **"전용 CPU가 하는 일"과 SMT.** 한 코어의 두 스레드는 실행 장치를 나눠 쓴다. 전용 집합은 형제 짝을 통째로 넣는다(나누면 경고).
  같은 코어의 형제를 다른 VM과도 나누기 싫으면 VM에 `--cpu-threads isolate`(vCPU마다 코어 하나, 형제는 비워 둠)를 준다.

### orbivisord가 보이는 경고

`node topology`의 `warning:` 줄, 노드 상세의 경고 띠에 그대로 보인다. 노드 설정이 있을 때만 셈한다.

| 경고 | 뜻과 할 일 |
|---|---|
| `host processes may run on the dedicated CPUs 4-5; see the host preparation guide` | 그 전용 CPU가 `isolcpus`에 없고 PID 1의 `Cpus_allowed_list`에 들어 있다. 위 1·2를 한다 |
| `dedicated CPUs 7 are offline` (예약도 같은 꼴) | 설정의 CPU가 오프라인이다. 켜거나 설정에서 뺀다 |
| `the dedicated CPUs split SMT sibling groups 0,32 1,33` | 전용 집합이 코어의 형제 짝을 나눈다. 짝을 함께 넣거나 함께 뺀다 |
| `node 0: 2M hugepages 4096 wanted, 3900 reserved` | 실행 중 예약이 모자란다(조각). 수를 줄이거나 부팅 때 예약한다 |
| `nr_hugepages`를 쓰지 못한 까닭, orbivisord 친화를 걸지 못한 까닭 | 권한·커널 문제. 로그와 함께 본다 |
| (`--live`) `live: orbivisord does not run on the reserved CPUs` | orbivisord의 친화가 예약 CPU와 다르다(웹 "orbivisord가 아직 예약 CPU에서 돌지 않습니다") |

### 예: 2소켓 호스트

소켓 2 × 코어 16 × 스레드 2 = 64 CPU, 메모리 512 GiB(호스트 노드마다 256 GiB). Linux 번호는 노드 0이 `0-15,32-47`, 노드 1이
`16-31,48-63`이고 CPU i와 i+32가 형제다(`node topology`로 확인한다 — 번호 매김은 기계마다 다르다).

| 쓰임 | CPU | 메모 |
|---|---|---|
| 예약 | `0,16,32,48` | 소켓마다 코어 하나(형제 포함) — 호스트·orbivisord·인터럽트 |
| 공유 | `1-3,17-19,33-35,49-51` | 소켓마다 코어 셋 — 공유 VM, 전용 VM의 에뮬레이터 |
| 전용 | `4-15,20-31,36-47,52-63` | 소켓마다 코어 열둘(형제 포함, 48 CPU) |
| hugepages | 1G 64장(노드마다 32), 2M 8192장(노드마다 4096) | 1G는 부팅 때, 2M은 실행 중. 보통 메모리로 남는 것은 노드마다 약 216 GiB |

```bash
# 1) 커널 명령줄(/etc/default/grub의 GRUB_CMDLINE_LINUX에 더한 뒤 update-grub, 재부팅)
#    hugepagesz=1G hugepages=0:32,1:32 isolcpus=domain,managed_irq,4-15,20-31,36-47,52-63 irqaffinity=0,16,32,48
# 2) 모든 서비스를 예약 ∪ 공유로(/etc/systemd/system.conf, 재부팅 뒤)
#    CPUAffinity=0-3 16-19 32-35 48-51
# 3) Orbivisor 노드 설정
orbivisorctl node resources node1 --reserved-cpus 0,16,32,48 --dedicated-cpus 4-15,20-31,36-47,52-63 --hugepages 2M:4096@0,2M:4096@1
orbivisorctl node topology node1
# cpus: 0-63 (2 socket(s), 2 thread(s) per core)
# reserved: 0,16,32,48  dedicated: 4-15,20-31,36-47,52-63  shared: 1-3,17-19,33-35,49-51
# isolcpus: 4-15,20-31,36-47,52-63
# HOST-NODE  CPUS         MEMORY   DEDICATED(USED/ALL)  HUGEPAGES(USED/ALL)
# 0          0-15,32-47   256 GiB  -/4-15,36-47         1G 0/32, 2M 0/4096
# 1          16-31,48-63  256 GiB  -/20-31,52-63        1G 0/32, 2M 0/4096
# distances: 10 21 | 21 10
```

이 노드에는 전용 VM의 vCPU가 노드 하나에 24개까지(`prefer`), `isolate`면 코어 단위라 12개까지 들어간다. 게스트 노드가 둘인 VM은
두 호스트 노드에 하나씩 놓인다.

### OpenStack·Proxmox VE와 견주기

| | OpenStack Nova | Proxmox VE 8 | Orbivisor |
|---|---|---|---|
| 노드 CPU 나누기 | `nova.conf` `[compute] cpu_dedicated_set`·`cpu_shared_set` | 없음 | 노드 설정 `reserved_cpus`·`dedicated_cpus`, 공유는 나머지 |
| VM CPU 정책 | flavor `hw:cpu_policy=shared\|dedicated\|mixed` | 없음(`affinity`: QEMU 프로세스 전체의 CPU 목록) | `cpu.policy` `shared`·`dedicated`(mixed 없음) |
| 스레드·에뮬레이터 | `hw:cpu_thread_policy=prefer\|isolate\|require`, `hw:emulator_threads_policy=share\|isolate` | 없음 | `--cpu-threads` 같은 셋, `--emulator-threads shared\|isolate` |
| vNUMA | `hw:numa_nodes`, `hw:numa_cpus.N`·`hw:numa_mem.N` | `numa: 1`, `numaN: cpus=,hostnodes=,memory=,policy=` | `--numa auto\|N\|CPUS:MIB,…`(노드는 소켓 단위) |
| 메모리 묶기 | NUMA VM은 늘 strict | `policy=bind\|preferred\|interleave` | `--numa-memory strict\|preferred`(전용·hugepages는 strict) |
| hugepages | `hw:mem_page_size=small\|large\|any\|2MB\|1GB`, 커널 명령줄로 예약 | `hugepages: 2\|1024\|any`, 켤 때 노드마다 할당·끌 때 반납 | `--hugepages 2M\|1G\|any`, 커널 명령줄이나 노드 설정의 실행 중 예약 |
| 자원 세기 | placement `PCPU`·`VCPU` + NUMATopologyFilter | 없음(사람이 고름) | Raft 받아들이기 검사 + 스케줄러 NUMA 맞춤 + 노드 할당기 |
| 마이그레이션 | 대상에서 고정을 다시 셈 | 같은 설정 그대로 | 게스트 모양은 기록 그대로, 대상이 pCPU를 다시 고름 |

- OpenStack에서 오면: `cpu_dedicated_set` → `--dedicated-cpus`, `cpu_shared_set` → 남는 것(예약을 뺀), flavor 속성 → VM 플래그(값 이름이
  거의 같다 — 에뮬레이터의 `share`는 `shared`). 호스트 예약 메모리(`reserved_host_memory_mb`)에 해당하는 것은 없다.
- Proxmox VE에서 오면: `affinity`는 QEMU 프로세스 전체를 한 CPU 목록에 두는 것이라 vCPU마다 고정하지 않고 다른 VM도 막지 않는다 —
  가장 가까운 것은 `dedicated`다. `hugepages`는 켤 때 할당하지 않고 노드 풀에서 쓴다(1G를 켤 때 할당하면 조각으로 실패하기 쉽고,
  풀이어야 스케줄러가 셀 수 있다). `numaN: hostnodes=`처럼 호스트 노드를 손으로 고르지 않는다 — 켜는 노드가 고른다.

- **한계.** 커널 명령줄·`CPUAffinity=`·IRQ 친화를 Orbivisor가 쓰지 않는다(보고만). VM 스코프를 따로 된 슬라이스로 옮겨 호스트를
  cgroup으로 떼는 것, 호스트 예약 메모리, HA 용량 예약의 전용 CPU 셈, 노드 안 조각 모음(전용 VM 다시 고정), 메모리 대역폭·캐시
  나누기(Intel RDT·AMD PQoS), 자동 NUMA 균형(`numa_balancing`) 상태 보이기는 없다. aarch64 64K 커널의 512M 풀은 세지 않는다(2M·1G만).

## 지표

노드마다 5초마다 그 노드와 그 노드에서 도는 VM의 사용량을 재어 메모리에 1시간(시리즈마다 720점) 두고, 분마다
`{data_dir}/metrics`의 **기록 파일**(노드 로컬, 크기가 정해진 RRD)에 옮겨 1년까지 남긴다(Proxmox VE의 RRD 그래프,
vSphere의 성능 차트와 같은 자리). Raft에는 쓰지 않는다. 다른 노드의 지표는 읽을 때 노드 사이 RPC로 묻는다(감사 로그와
같은 방식). 측정기는 이 값으로 부하 요약(1분·5분 CPU, 메모리, VM마다 CPU·RSS)도 만들어 리스 갱신으로 리더에 보낸다(위
"최적 배치"). 기록 조회·클러스터 요약·Prometheus 설정은 모든 노드가 이 버전이어야 한다(노드가 알리는 기능
`metrics-history` — 옛 노드의 기록 조회와 `prometheus` 설정 바꾸기는 **409** `cluster_upgrading`, 클러스터 요약에서는
`unsupported`). 설계는 [지표 기록·대시보드·알림·Prometheus 설계](../superpowers/specs/2026-11-18-dashboard-metrics-notifications-design.md).

### 측정

```bash
orbivisorctl node stats            # 노드마다 마지막 점
# NODE   TIME                  CPU    MEMORY          DISK READ  DISK WRITE  NET RX     NET TX    DATA FS
# node1  2026-11-11T06:30:05Z  12.3%  6.1GiB/31.2GiB  0B/s       1.2MiB/s    15.4KiB/s  3.1KiB/s  41.0GiB/468.0GiB
orbivisorctl vm stats web          # VM의 마지막 점(마이그레이션 앞뒤 노드의 점을 합친 것)
# TIME                  CPU    MEMORY  DISK READ  DISK WRITE  READ IOPS  WRITE IOPS  NET RX    NET TX
# 2026-11-11T06:30:05Z  48.7%  1.1GiB  0B/s       512.0KiB/s  0.0        12.4        2.0KiB/s  1.1KiB/s
orbivisorctl node stats --watch    # 5초마다 새 점만 다시 읽어 새 표를 이어 찍는다(Ctrl-C로 끝냄, vm stats도)
orbivisorctl -o json vm stats web  # 응답 그대로(메모리에 남은 모든 점)
orbivisorctl -o json node stats --watch  # 회차마다 응답 한 줄(JSON Lines)
```

- **노드 값.** CPU %(모든 코어를 합해 100), 쓰는 메모리/전체(Linux `MemTotal − MemAvailable`, macOS active + wired +
  compressor), 실제 디스크의 읽기·쓰기 바이트/초(Linux `/proc/diskstats`에서 파티션과 `loop`·`ram`·`zram`·`dm-`·`md`·`nbd`·
  `zd`·`rbd` 장치를 뺀 합 — LVM·RAID·ZFS 위의 쓰기를 두 번 세지 않는다, macOS는 없음), 실제 NIC의 받기·보내기
  바이트/초(Linux는 `/sys/class/net/<if>/device`가 있는 장치, macOS는 `en*`), 데이터 디렉터리(`data_dir`)의 파일 시스템
  사용/전체.
- **인터페이스 값(계획 75).** 노드 점에 인터페이스마다 받기·보내기 바이트/초와 직전 점 뒤 늘어난 오류·버림 수가 붙는다
  (`interfaces: [{name, rx_bps, tx_bps, rx_errors, tx_errors, rx_dropped, tx_dropped}]`, `/sys/class/net/<if>/statistics`). 대상은 노드
  상태의 이더넷·본딩·VLAN·브리지(veth·tap·dummy 아님), 노드당 64개까지다. **마지막 점에만** 있고(앞 점의 것은 새 점이 오면 지움)
  기록 파일·클러스터 요약에는 들지 않는다 — 홈 자세히 판의 포트 트래픽이 이것을 읽는다.
- **기다림 값(계획 111-3).** 노드 점의 `cpu_steal`·`cpu_iowait`(%, `/proc/stat`의 steal·iowait 몫 — steal은 노드가 VM일 때 하이퍼바이저가
  가져간 시간), `disk_latency_ms`(실제 디스크의 I/O 하나당 평균 ms — `/proc/diskstats`의 읽기·쓰기 시간 ÷ 수, 바이트와 같은 장치 고르기),
  VM 점의 `cpu_wait`(%, vCPU가 돌 준비가 됐는데 호스트 CPU를 기다린 몫 — QEMU 모든 스레드의 `/proc/<pid>/task/*/schedstat` 기다림 ns ÷
  경과 ÷ vCPU 수, vSphere "CPU ready"·Proxmox에는 없음)와 `disk_latency_ms`(QMP `query-blockstats`의 `rd_total_time_ns + wr_total_time_ns`
  ÷ 읽기·쓰기 수). 그 사이 I/O가 없으면 지연은 없고, Linux만이다(macOS·옛 노드는 칸 없음). **실시간 표본에만** 있고 기록 파일(RRD)·클러스터
  요약·경보 지표·AI 도우미 도구에는 아직 없다 — Prometheus(`orbivisor_node_cpu_steal_ratio`·`orbivisor_node_cpu_iowait_ratio`·
  `orbivisor_node_disk_latency_seconds`·`orbivisor_vm_cpu_wait_ratio`·`orbivisor_vm_disk_latency_seconds`)와 웹 노드·VM 지표의 "지금:" 줄이
  읽는다.
- **VM 값.** CPU %는 QEMU 프로세스의 CPU 시간을 vCPU 수(sockets × cores)로 나눈 것이라 vCPU가 모두 바쁘면 100이고
  I/O 스레드 때문에 조금 넘을 수 있다. 메모리는 QEMU 프로세스의 RSS(게스트가 쓰는 양이 아님), 디스크는 QMP
  `query-blockstats`의 모든 VM 디스크 합(바이트/초와 IOPS), 네트워크는 tap NIC 카운터의 합을 게스트 기준으로 바꾼
  것이다(받기 = tap의 보내기). 사용자 모드 NIC(`user`)는 tap이 없어 세지 않고, tap NIC가 없으면(macOS) 네트워크는
  없다. `Running`·`Paused` VM만 잰다.
- **풀 값.** 그 노드에서 준비된(`ready`) 풀의 쓴 양·전체를 분마다 기록한다(풀 마운터가 마지막으로 잰 값). 공유 풀은
  여러 노드가 같은 값을 따로 기록한다.
- **비율과 빈 값.** 비율은 직전 측정과의 차이를 걸린 시간(단조 시계)으로 나눈다. 첫 측정(orbivisord 시작, VM 시작·붙기,
  QEMU pid 바뀜, 카운터가 줄어듦)은 기준만 잡으므로 VM의 첫 점은 켠 뒤 5~10초에 생긴다. 읽지 못한 값은 `null`(표는
  `-`)이다. `query-blockstats`가 1초 안에 답하지 않으면 그 VM의 디스크 값만 `null`이고, 실패 경고는 VM마다 10분에 한 번
  남는다.
- **마지막 점 API.** `GET /api/v1/metrics/nodes?since=`(모든 노드, `{"nodes":[{"node","samples"}],"unreachable","unsupported"}`,
  노드 이름 순), `GET /api/v1/nodes/{key}/metrics?since=`(노드 하나, `{"node","samples"}`), `GET /api/v1/vms/{key}/metrics?since=`
  (`{"vm","samples","unreachable","unsupported"}` — 위트니스를 뺀 모든 노드에 물어 시각 순으로 합친다). 노드 읽기는 노드
  읽기 권한, VM 읽기는 VM 읽기 권한(viewer도 된다)이다. `since`는 그 노드 시계의 유닉스 밀리초 `t`이고 그보다 뒤의
  점만 온다(숫자가 아니면 **400** `invalid_request`). 점의 `t`는 그 노드의 벽시계라 노드 사이 시계 차이가 그대로 보인다.
  다른 노드는 노드 사이 RPC로 3초까지 기다리고, 꺼진 것으로 기록된 노드는 묻지 않는다. 답하지 않거나 꺼진 노드는
  `unreachable`, 지표를 모르는 옛 orbivisord는 `unsupported`에 이름이 들어간다(orbivisorctl은 표 뒤 stderr에
  `warning: no metrics from: …`, `note: these nodes do not report metrics yet: …`를 쓴다). 노드 하나 읽기는 그 노드가
  꺼졌거나(`node "…" is offline`) 닿지 않으면 **503** `node_unreachable`, 옛 노드면 **409** `cluster_upgrading`,
  위트니스면 **409** `node_unavailable`이다. 노드 기능 목록(`status.features`)에 `metrics`가 있다.

### 기록 파일

분마다(`[metrics] flush_secs`) 메모리의 지난 점을 시리즈마다 파일 하나에 옮긴다. 위트니스는 기록하지 않는다.

| 파일 | 내용 | 크기 |
|---|---|---|
| `{data_dir}/metrics/node.rrd` | 이 노드(9칸) | 376 KiB |
| `{data_dir}/metrics/vm/{VM id}.rrd` | 이 노드가 주인인 VM(8칸) | 336 KiB |
| `{data_dir}/metrics/pool/{풀 id}.rrd` | 이 노드에서 준비된 풀(2칸, 풀 id라서 이름을 바꿔도 이어진다) | 92 KiB |

| 층 | 간격 × 칸 | 기간 | 칸마다 |
|---|---|---|---|
| `raw5s` | 5초 × 720 | 1시간 | 값 하나 |
| `min1` | 1분 × 1440 | 1일 | 평균·최대·최소 |
| `min30` | 30분 × 336 | 1주 | 평균·최대·최소 |
| `hour6` | 6시간 × 1460 | 1년 | 평균·최대·최소 |

- **크기가 늘지 않는다.** 파일은 만들 때 전체 크기로 만들고(모르는 값 NaN으로 채움) 그 뒤로는 제자리에서 덮어 쓴다. 칸
  자리는 시각으로 정하므로(칸 번호 = 유닉스 시각 ÷ 간격, 자리 = 번호 mod 칸 수) 모든 노드의 칸 경계가 같다. VM이 100개인
  노드는 약 34 MB다. 디렉터리는 0700, 파일은 0600이다.
- **합치기.** `min1` 칸은 그 분의 5초 점 12개로 만들고, 아는 값이 절반 미만이면 그 칸은 모름이다. `min30`·`hour6` 칸은 닫힐
  때 `min1` 층에서 다시 읽어 만든다(따로 누산기가 없어 재시작 중간에 잃는 것이 없다). 평균은 아는 칸 수로 가중하고, 최대는
  최대의 최대, 최소는 최소의 최소다.
- **빈 칸.** 노드가 꺼졌거나 orbivisord가 멈췄던 구간, 읽지 못한 값은 모름(NaN)으로 남고 API·CLI는 `null`, 차트는 끊어
  그린다. 0과 다르다.
- **전원이 나가도.** 쓰기 순서는 (1) 모든 파일에 새 칸 → (2) 모두 `fdatasync` → (3) 머리(512 B 사본 둘, 번갈아 쓰고 순번과
  SHA-256 검사합을 담음) → 다시 `fdatasync`다. 머리는 데이터가 디스크에 닿은 뒤에만 그 칸을 가리키므로 잃는 것은 마지막
  쓰기 주기(기본 1분)뿐이다. 다만 새 칸은 가장 오래된 칸 자리를 덮으므로, 머리를 쓰기 전에 끊기면 다시 뜬 뒤 층의 가장
  오래된 끝(`raw5s`면 약 1시간 전)에 새 값이 잠깐 보이다가 다음 쓰기가 지운다. 머리 사본이 둘 다 깨졌으면
  `{name}.rrd.corrupt`로 옮기고 새로 만든다(경고).
- **다시 시작.** orbivisord가 뜨면 파일의 `raw5s` 층(지난 1시간)을 메모리로 되돌려 넣는다. 그래서 1시간 차트와 정확한
  p50·p95가 재시작 뒤에도 이어지고, 멈췄던 동안은 `null`이다. 그동안 닫혔어야 할 `min1`·`min30`·`hour6` 칸은 남은 고운
  층에서 메운다. 멈출 때(`systemctl stop`)는 마지막으로 한 번 더 쓴다.
- **시계가 뛰면.** 점의 시각은 노드 벽시계다. 앞으로 뛰면 공백과 같다. 1시간 미만 뒤로 가면 이미 쓴 칸 앞의 점은 파일에
  쓰지 않고(경고 한 번, 메모리 1시간 기록에는 보임) 시계가 따라잡으면 이어 쓴다. 1시간 넘게 뒤로 가면(RTC가 틀렸던
  부팅으로 미래 시각에 쓴 칸) 그 미래 칸을 층마다 지우고 지금부터 다시 쓴다(경고). NTP를 쓰기를 권한다.
- **VM을 따라간다.** VM 기록의 주인은 VM이 도는 노드(`status.node`, 없으면 `spec.node`)다. 각 노드는 10분마다, 그리고 VM이
  이 노드를 떠난 것을 보면 30초 뒤에 자기 `vm/*.rrd`를 훑어, 주인이 다른 노드인 VM의 파일을 그 노드로 보낸다(파일 하나,
  노드 사이 RPC). 받은 노드는 칸 단위로 합치고(자기 칸이 모름일 때만 받은 값을 씀 — 마이그레이션 중 두 노드가 함께 잰
  몇 초를 두 번 세지 않는다) 디스크에 쓴 뒤에 답하고, 그 뒤에만 보낸 노드가 지운다. 받는 노드가 꺼졌거나 옛 버전이거나
  기록을 껐으면 파일을 두고 다음 차례에 다시 한다. 받는 노드가 파일을 받을 수 없다고 거절하면(`Invalid`, 예: 다른 기록
  형식) 거절할 때마다 두 배로(10분부터 하루까지) 늦춰 다시 한다. 보내기는 8개씩 함께 하고 한 차례에 2분까지만 기다리며(남은
  것은 다음 차례), 정리는 기록 쓰기와 따로 돌아 답하지 않는 노드가 분마다 쓰기를 막지 않는다. 보내는 동안 그 파일에 새로
  쓰거나 합친 것이 있으면 지우지 않고 다음 차례에 다시 보낸다. 아직 이 노드에서 재는(마지막 점이 30초 안인) VM은 보내지 않는다.
  라이브·꺼진 마이그레이션, 비우기, HA 복구 뒤 옛 노드가 돌아온 경우, 정해진 노드 바꾸기가 모두 같은 길이다.
- **지우기.** Raft에 없는 VM·풀의 파일은 계획 59의 상태 디렉터리 정리와 같은 규칙으로 지운다: 두 차례 연속 후보이고,
  리더 확인(`read_index`)이 성공하고, 그 id를 대상으로 하는 끝나지 않은 Task가 없을 때다. `node.rrd`는 지우지 않는다. 옆으로
  옮긴 파일(`.corrupt`·`.v{n}`)과 남은 임시 파일(`.tmp`)은 30일이 지나면 지운다(기록 파일 이름 옆의 것만).
- **형식 버전.** 머리에 형식 버전과 칸 목록이 있어, 다음 버전이 칸을 더하면 열 때 새 배치로 옮긴다(같은 칸은 그대로).
  더 새 형식의 파일(orbivisord를 내려 깐 경우)은 `{name}.rrd.v{n}`으로 옮기고 새로 시작한다 — 내려 깔면 기록을 잃는다.

**설정.** `/etc/orbivisor/orbivisord.toml`(노드마다):

```toml
[metrics]
history = true    # false면 파일을 쓰지 않고 메모리 1시간만(조회는 1시간까지만 값이 있다)
flush_secs = 60   # 파일에 옮기는 주기(60~600초). 전원이 나가면 이만큼 잃는다
```

- **디스크 닳음.** VM 파일 하나는 쓰기 주기마다 약 3 × 4 KiB 페이지와 `fdatasync` 둘을 쓴다. VM 100개인 노드는 하루 약
  1.7 GB, 해마다 약 0.6 TB로 보통 SSD(수백 TBW)에는 작고, 파일 크기가 바뀌지 않아 파일 시스템 저널 쓰기는 거의 없다.
  **SD 카드·USB 메모리로 부팅한 노드**는 `flush_secs = 600`(쓰기 약 1/8, 대가로 전원이 나가면 10분을 잃음)이나
  `history = false`를 쓴다. `data_dir`을 SSD에 두면 걱정할 일이 없다.
- **기록을 끈 노드로 옮긴 VM.** 옮기기 전 노드는 그 VM 파일을 지우지 않고 두며, 받는 쪽이 거절할 때마다 10분부터 하루까지
  두 배로 늦춰 다시 보낸다. 나중에 그 노드에서 기록을 켜면 늦어도 하루 안에 넘어간다.

### 기록 조회

```bash
orbivisorctl node stats node1 --range day     # 노드 하나의 하루 요약(--range 없으면 지난 1시간)
# 2026-11-17T09:00:00Z .. 2026-11-18T09:00:00Z (tier min1, step 5m, 288 points)
# FIELD       AVG        MAX        MIN       P50~       P95~
# cpu         12.4%      88.0%      1.2%      9.8%       31.5%
# mem_used    6.1GiB     7.9GiB     5.8GiB    6.0GiB     7.2GiB
# ...
orbivisorctl vm stats web --range week        # VM(주인 노드에 묻는다)
orbivisorctl pool stats nas --range month     # 풀(그 풀이 준비된 노드 하나에 묻는다)
orbivisorctl vm stats web --from 2h           # 2시간 전부터 지금까지. --from·--until은 2h·7d, 유닉스 ms, RFC 3339
orbivisorctl vm stats web --from 2026-11-18T01:00:00Z --until 2026-11-18T03:00:00Z --points 120
orbivisorctl -o json node stats node1 --range year   # 응답 그대로(열 배열)
```

- **범위.** `--range hour|day|week|month|year`(1개월은 30일, 1년은 365일, 지금에서 끝남)이거나 `--from`(+`--until`, 없으면
  지금)이다. `--until` 없는 `--from 1h|24h|1d|7d|30d|365d`는 같은 길이의 `--range`로 보내 서버 시계로 세고, 그 밖의 기간은
  `--until`도 CLI 시계의 지금으로 보낸다(두 시계가 달라도 범위 길이는 그대로). `-2h`처럼 부호가 붙은 기간은 받지 않는다. 범위는 366일까지, `--points`는 1~1000(기본 300)이다. 범위를 주지 않은 `vm stats`·`node stats`(노드 없이)는
  지금처럼 마지막 점이고, `--watch`는 범위와 함께 쓰지 않는다.
- **층 고르기.** 범위가 그 층의 기간 안에 드는 가장 고운 층을 고른다(1시간 → `raw5s`, 1일 → `min1`, 1주 → `min30`, 그 밖 →
  `hour6`, 시작이 층에 남은 기간보다 이르면 한 층 거칠게). 그 뒤 칸을 `points` 안으로 묶는다(평균은 아는 칸의 평균, 최대의
  최대, 최소의 최소). 표의 첫 줄이 고른 층과 한 점의 간격이다.
- **요약 값.** 칸마다 범위 전체의 평균·최대·최소(점 수와 상관없이 고른 층 전체로 셈)와 p50·p95다.
  - **지난 1시간 안의 범위**는 5초 원본으로 셈한 **정확한** 백분위다(`approx: false`, 표 머리 `P50`·`P95`).
  - **더 긴 범위**는 고른 층의 칸 평균으로 셈한 **근사**다(`approx: true`, 표 머리 `P50~`·`P95~`, 웹 `p95 ≈`). 평균으로 셈하므로
    1분보다 짧은 봉우리를 낮게 본다 — 짧은 봉우리는 MAX를 본다.
  - 재시작·마이그레이션 직후처럼 앞쪽 기록이 없으면 `covered_from`이 아는 첫 칸이다(표 끝 `note: no history before …`).
- **API.** `GET /api/v1/nodes/{key}/metrics/history`, `/vms/{key}/metrics/history`, `/storage-pools/{key}/metrics/history`
  (`range=` 또는 `from=`·`until=` 유닉스 ms, `points=`, 둘 다 없으면 지난 1시간 — 그 종류의 읽기 권한). 응답은
  `{"tier","step_ms","start","columns":{"cpu":{"avg":[…],"max":[…],"min":[…]},…},"stats":{…},"pct":{"cpu":{"p50","p95","approx"}},"covered_from"?}`
  이고 점 `i`의 시각은 `start + i × step_ms`, 모름은 `null`이다. 단위는 CPU %, 메모리·파일 시스템·RSS·풀 MiB, 디스크·
  네트워크 바이트/초, IOPS /초다. 노드 기록은 그 노드에, VM 기록은 VM의 주인 노드 **하나에만**, 풀 기록은 그 풀이 준비된
  노드(이 노드 먼저, 그다음 이름 순) 하나에 5초까지 묻는다.
- **오류.** **400** `invalid_request`(`range`와 `from`을 함께, `until`만, 순서가 틀림, 366일 넘음, `points` 범위 밖, 모르는
  매개변수), **404** `not_found`, **409** `cluster_upgrading`(그 노드가 옛 버전 — `node "x" does not keep metrics history yet;
  upgrade it first`), **409** `node_unavailable`(위트니스의 노드 기록), **409** `pool_unavailable`(풀이 준비된 노드가 없음),
  **503** `node_unreachable`(꺼졌거나 5초 안에 답하지 않음 — `node "x" did not answer: …`).

### 클러스터 요약

```bash
orbivisorctl node stats --range day           # 노드 이름 없이 범위를 주면 클러스터 요약
# cluster (3 nodes): 2026-11-17T09:00:00Z .. 2026-11-18T09:00:00Z (tier min1, step 12m, 120 points)
# FIELD       AVG      PEAK
# cpu         18.2%    61.0%
# ...
# NODE    CPUS  CPU    MEMORY           DISK READ  DISK WRITE  NET RX    NET TX
# node1   16    22.1%  24.0GiB/62.0GiB  1.2MiB/s   3.4MiB/s    2.1MiB/s  1.8MiB/s
# ...
# TOP VM  NODE    CPU    MEMORY
# db      node2   71.3%  15.8GiB
# ...
# POOL    KIND    USED     TOTAL    USE
# nas     shared  1.2TiB   4.0TiB   30.0%
```

- `GET /api/v1/metrics/cluster?range=&points=`(기본 120점, 노드 읽기 권한)은 요청을 받은 노드가 위트니스를 뺀 온라인 노드에
  32개씩 함께 묻는다(노드마다 자기 노드 열의 평균과 범위 평균 CPU 상위 VM 10개, 약 5 KB). 리더를 거치지 않는다.
- **클러스터 열**은 노드 열을 칸끼리 더한 것이다: CPU는 코어 수로 가중한 %, 나머지(메모리·디스크·네트워크·파일 시스템)는
  합이다. 최대·최소 열은 없으므로 CLI의 `PEAK`와 웹 범례의 최대·최소는 그 평균 열의 최대·최소다.
- **노드 줄**은 노드마다 범위 평균이고, 20개가 넘으면 범위 평균 CPU 상위 20개다(`node_count`는 더한 노드 수). **상위 VM**은
  모든 노드의 후보를 합친 10개(지운 VM은 뺌), **풀**은 Raft의 지금 값이다(공유 풀은 한 노드의 값, 노드 로컬 풀은 준비된
  노드의 합).
- 같은 조건의 요약은 그 API 노드에서 10초 동안 다시 쓰고, 한 API 노드의 요약은 한 번에 하나만 모은다(홈 대시보드를 연
  사람이 많아도 노드에 묻는 수가 늘지 않는다).
- 답하지 않은 노드는 `unreachable`, 옛 노드는 `unsupported`, 시계가 크게 어긋나 다른 칸 경계로 답한 노드는 `skewed`에 이름이
  들어가고 열·줄에서 빠진다(CLI는 stderr `warning: no metrics history from: …`, `note: these nodes do not keep metrics
  history yet: …`, `warning: left out because their clock is far off: …`). 요약 자체는 노드 문제로 실패하지 않는다.

### 용량 요약

앞날(언제 가득 차나)·N+1·"이것을 더하면?"은 [용량 계획](capacity.md)이다(계획 81 — 이 기록의 6시간 층으로 셈하고 할당·프로비저닝 칸 `vcpus_alloc`·
`mem_alloc`·`pool_prov`를 같은 모양의 따로 둔 파일 `metrics/alloc/`에 기록한다 — 앞 판은 그 디렉터리를 보지 않으므로 기존 기록 파일이 그대로다).

홈의 노드별 할당·사용 표(계획 75, [운영자 대시보드](web-ui.md#운영자-대시보드))가 읽는 값이다. 지표 기록과 달리 Raft의 지금 상태와 배치
부하 요약(리더가 리스로 받은 것)으로 셈한다.

```bash
orbivisorctl capacity
# NODE   ONLINE  SHARED  OVERCOMMIT  DEDICATED  CPU    MEMORY           MEM USED  STORAGE
# svc01  yes     18/10   x1.80       2/4        37.2%  32.0GiB/64.0GiB  16.0GiB   1.0TiB/2.0TiB
# svc02  no      0/14    -           0/0        -      0B/62.0GiB       -         -
#
# POOL  PROVISIONED  USED    TOTAL   VOLUMES  NODES
# ceph  2.1TiB       1.2TiB  4.0TiB  41       2/3
orbivisorctl -o json capacity    # 응답 그대로(NUMA 노드별·hugepages·풀마다)
```

- `SHARED`는 공유 정책 VM의 vCPU / 공유 스레드(스레드 − 예약 − 전용, [호스트 준비](#호스트-준비-예약전용-cpu와-hugepages)), `OVERCOMMIT`은 그 비,
  `DEDICATED`는 도는 전용 VM이 잡은 전용 CPU / 전용 CPU, `CPU`는 지난 1분 노드 전체(모든 스레드) 사용률, `MEMORY`는 자리 잡은 VM(시작·실행·정지 중·옮기는 중)의 메모리 합 / 노드 메모리, `STORAGE`는 로컬 풀의
  프로비전(볼륨 `size_bytes` 합 — 씬 할당) / 전체 합이다. 아래 표는 공유 풀(노드 = 준비된 노드 / 쓰는 노드)이다.
- `GET /api/v1/capacity`(루트 `cluster.read`)는 `{"nodes":[{"node","online","cpu":{threads,reserved,dedicated_total,dedicated_used,
  vcpus_allocated,vcpus_defined?,vcpus_running,vcpus_shared,overcommit?,use_pct?},"memory":{total_mib,reserved_mib,allocated_mib,defined_mib?,allocated_hugepages_mib?,
  used_mib?,hugepages,overcommit?},"numa":[…],"storage":[{pool,ready,total_bytes,used_bytes,provisioned_bytes,volumes}]}],"shared_pools":[…],"totals":{…}}`다.
  수가 둘이다: `vcpus_allocated`·`allocated_mib`는 **자리 잡은**(QEMU가 떠 있는 — 시작·실행·정지 중·옮기는 중) VM의 합이고 오버커밋·배치·HA·
  예측이 쓴다. `vcpus_defined`·`defined_mib`는 **만든 것** — 전원 상태와 상관없이 그 노드에 속한(`status.node`) 모든 VM의 합이고 웹의 "할당"이다
  (꺼진 VM도 지우기 전에는 할당된 것; 템플릿은 켜지 않으므로 뺀다). `totals`의 만든 것은 온라인 노드의 VM + 아직 노드가 없는 VM이다(오프라인
  노드의 VM은 뺀다 — 분모가 온라인 노드의 용량이라 노드마다의 수를 더하면 합이 된다). 이 칸을 모르는
  옛 노드의 답에는 없고, 그때 웹은 VM 목록으로 같은 값을 센다. 디스크 할당(`provisioned_bytes`)은 처음부터 모든 볼륨의 크기 합이다.
  위트니스는 빼고 오프라인 노드는 넣는다(`totals`는 온라인 노드의 합). 부하 요약이 없으면 `use_pct`·`used_mib`가 빈다. 메모리 `overcommit`은
  보통 메모리의 비다: hugepages 아닌 VM의 할당(`allocated_mib − allocated_hugepages_mib`) ÷ (노드 메모리 − hugepages로 떼어 둔 것) — 보통 VM은
  그 풀을 쓰지 못한다.
- **디스크 단위(같은 파일시스템의 풀은 한 번).** 풀마다의 `total_bytes`·`used_bytes`는 그 풀이 놓인 파일시스템의 값이다 — 한 노드의 dir 풀
  여럿이 루트 파일시스템에 있으면 같은 디스크를 여러 번 센 것이다(옛 뜻 그대로 둔다, `totals.storage.total_bytes`·`used_bytes`도 그 합). 노드는
  풀마다 장치(`NodeStatus.pools[].device` — dir 풀은 경로의 `st_dev` `dev:64768`, LVM-thin은 `lvm-thin:{vg}/{thinpool}`, ZFS는
  `zfs:{dataset}`)와 풀 자체의 자료(`data_bytes` — dir 풀은 5분마다 풀 디렉터리 아래 할당 블록 합, 같은 장치 안만·다른 풀 경로는 빼고, 64 MiB·
  1 % 넘게 바뀌어야 다시 씀. LVM-thin·ZFS는 사용)를 알린다. 응답의 새 선택 칸: 풀마다 `device?`·`data_bytes?`·`volumes_used_bytes?`(그 풀
  볼륨의 실제 사용 `status.allocated_bytes` 합)·`backups?`, 노드마다 `disks?: [{device, pools, total_bytes, used_bytes, provisioned_bytes,
  volumes, volumes_used_bytes, backups_shared?}]`(준비된 풀만, 장치를 모르는 풀 — 옛 노드 — 은 `pool:{이름}`으로 풀 하나가 디스크 하나),
  공유 풀마다 `volumes_used_bytes?`, `totals.storage`에 `disk_total_bytes?`·`disk_used_bytes?`·`disks?`·`volumes_used_bytes?`(온라인 노드의 디스크 +
  공유 풀 하나씩 — 공유 풀은 전과 같이 한 번). `backups_shared`는 백업 풀이 VM 디스크 풀(백업 풀이 아니거나 볼륨이 있는 풀)과 한 디스크에 있을
  때다. Btrfs 하위 볼륨처럼 같은 공간을 나누지만 `st_dev`가 다른 경우와, 풀 경로가 다른 풀 경로 안에 있는 경우의 자료는 따로 센다.
- **볼륨의 실제 사용(`Volume.status.allocated_bytes`)은 노드가 다시 잰다.** 준비될 때 적고(`allocated_at` — 잰 시각, 유닉스 ms), 그 뒤 노드마다
  5분(±20 % 흔듦, 켠 뒤 처음은 그 절반)마다 이 노드가 잴 볼륨 — 로컬 풀은 볼륨이 있는 노드(`status.node`), 공유 풀은 한 노드: 그 볼륨을 쓰는 VM이
  떠 있는 노드, 아니면 만든 노드(온라인이고 풀이 준비됐으면), 아니면 풀이 준비된 온라인 노드 가운데 id가 가장 작은 것 — 을 백엔드로 잰다
  (qcow2·raw 파일은 `qemu-img info -U`의 actual-size = 할당 블록, LVM-thin은 data_percent × 크기, RBD는 `rbd du`, ZFS zvol은 `used`, 볼륨마다
  60초 한도). 64 MiB와 앞 값의 1 % 가운데 큰 것보다 많이 바뀌었거나 한 시간이 지났을 때만 쓴다(볼륨마다 한 시간에 한 번 남짓의 status 쓰기 —
  설정 이력 줄이 아니다). 옛 노드는 `allocated_at`을 모른다(그 노드가 status를 쓰면 빠지고 다음 다시 재기에 돌아온다).
- 입력(상태 머신 리비전과 노드 부하)이 같으면 API 노드가 이전 결과를 그대로 준다. 온라인 노드가 모두 기능 `operator-dashboard`를 알아야
  한다(아니면 **409** `cluster_upgrading` — 웹은 지난 홈). 꺼진 옛 노드는 막지 않는다.

### 웹 화면

- **홈.** 건강 띠(노드·VM 수, 울리는 경보) 아래에 운영자 대시보드(지도·자세히 판·노드별 할당·사용 표 — 계획 75), 활성 경보 위젯
  (심각도 순, 30초마다, "모든 경보 보기")·상위 VM(섞인 판이면 지난 홈의 용량·풀 사용률 막대 — 85 %를 넘으면 경고색), **클러스터 부하** 차트 넷(CPU·메모리·디스크·네트워크, 범위 고르기 1시간·1일·1주·1개월·1년),
  **노드 부하**(범위 평균, 20개 넘으면 가장 바쁜 20개)와 **상위 VM** 10개가 있다. 범위를 바꾸면 노드 부하·상위 VM도 그
  범위가 된다(노드 부하는 지난 홈에만). 넣지 못한 노드는 차트 아래 한 줄로 알린다(답하지 않음·옛 버전·시계가 어긋남). 홈의 배치는
  [웹 화면 둘러보기](web-ui.md#홈과-첫-걸음)에 있다.
- **노드 상세**(인프라 › 노드·클러스터 › 노드, `/nodes/{이름}`, 노드 목록·노드 부하 위젯의 이름을 누름). 머리(상태, "유지보수"·"비우기" 단추,
  나머지 업데이트·인터페이스·디스크·레이블·강제 차단·지우기는 동작 메뉴 ⋯), 요약 카드,
  차트 넷(범위 고르기), 그 노드의 VM 표다. 위트니스는 기록이 없다고 안내한다.
- **VM "모니터" 탭**(`/vms/{이름}?tab=monitor`, 상위 VM 위젯의 이름을 누름 — 옛 주소 `?tab=metrics`도 이 탭으로 넘어간다). CPU·메모리(RSS)·디스크(읽기·쓰기)·네트워크 차트
  넷이다. IOPS는 차트에 없고 CLI·API와 경보 규칙에서 쓴다.
- **차트.** 평균 선과 최대~최소 사이의 옅은 띠를 그리고, 모르는 칸은 끊어 그린다. 범례 표에 칸마다 평균·최대·최소와
  (있으면) p50·p95를 둔다 — 근사면 `p50 ≈`·`p95 ≈`와 "평균값으로 셈해 짧은 봉우리를 낮게 봅니다"를 적고, 앞쪽 기록이 없으면
  "… 전의 기록은 없습니다"를 적는다. 1시간 범위는 5초마다, 그 밖은 60초마다 다시 읽는다. 차트마다 요약을 담은 접근성
  이름과 "표로 보기"(같은 값의 표)가 있고, 밝음·어두움 테마를 따른다. 범위는 주소의 `?range=`에 남는다.

### 한계

- 측정 간격(5초)과 층(5초·1분·30분·6시간)은 바꿀 수 없다. 디스크·NIC마다 나눈 값의 기록(노드 인터페이스는 마지막 점뿐), 게스트 안의 지표(파일 시스템 사용량
  등), 기록 내보내기(CSV), 지표 밀어 보내기(Graphite·InfluxDB), 사용자 정의 대시보드는 없다.
- 1시간보다 긴 범위의 p50·p95는 평균으로 셈한 근사다(분 단위보다 짧은 봉우리를 낮게 봄).
- 마이그레이션 직후 기록이 새 주인 노드로 넘어가기 전(최대 약 10분)에는 기록 조회의 앞쪽이 비어 보인다(`covered_from`).
  그동안 지난 1시간은 마지막 점 API(`vm stats`, 모든 노드에 묻는다)로 이어 보인다.
- 꺼진 노드에 있는 기록은 읽을 수 없다. 죽은 노드에서 HA로 복구한 VM의 옛 기록은 그 노드가 돌아와야 새 주인에게 넘어가고,
  돌아오지 않으면 잃는다. 지운 노드의 노드 기록은 함께 사라진다.
- orbivisord를 내려 깔면(더 옛 형식) 기록 파일을 옆으로 옮기고 새로 시작한다.
- 공유 풀은 그 풀을 쓰는 노드마다 같은 기록을 따로 둔다(파일 92 KiB). 노드 로컬 풀의 기록 조회는 노드 하나의 것이다(노드를
  고르는 매개변수가 없다).
- vCPU 수와 NIC 목록은 지금 VM 스펙에서 읽으므로, 다시 시작해야 적용되는 변경(코어 수, NIC 더하기) 뒤 VM을 다시 시작하기
  전까지는 CPU %가 새 vCPU 수로 나뉘고 네트워크가 `null`일 수 있다.

## 알림

**경보 규칙**(무엇을 언제)과 **알림 수신처**(어디로)을 따로 만든다. 규칙이 참인 채 정한 시간이 지나면 그 규칙의 대상들로
알림을 보내고, 풀리면 해제 알림을 보낸다(Proxmox VE의 알림 대상·매처, vSphere의 경보·동작과 같은 자리). 모든 노드가 이
버전이어야 한다(노드가 알리는 기능 `notifications` — 아니면 규칙·대상 만들기·바꾸기·지우기는 **409** `cluster_upgrading`,
목록에 노드 이름). 옛 노드가 섞인 동안 그 노드의 노드 경보는 비어 보인다.

### 알림 대상

```bash
# 메일(SMTP). 비밀번호는 묻는다(터미널이 아니면 표준 입력에서 한 줄)
orbivisorctl notify target create ops-mail smtp --host smtp.example.com --port 587 --tls starttls \
  --user alerts@example.com --password --from alerts@example.com --to ops@example.com --to oncall@example.com
# Slack(들어오는 webhook URL 자체가 비밀이므로 --url -로 묻는다)
orbivisorctl notify target create ops-slack webhook --format slack --url -
# ntfy·Gotify(토큰을 묻는다), 일반 JSON(헤더 값을 묻는다), 사설 CA
orbivisorctl notify target create phone webhook --format ntfy --url https://ntfy.example.com/orbivisor --token
orbivisorctl notify target create hook webhook --url https://hooks.example.com/orbivisor --header X-Api-Key --ca-file corp-ca.pem
orbivisorctl notify target test ops-mail      # 시험 알림을 한 번(꺼진 대상도) — 실패하면 오류로 끝난다
orbivisorctl notify target list               # NAME KIND ENABLED DESTINATION
orbivisorctl notify target get ops-slack      # 비밀은 있는지만(has_password·has_token·헤더 이름), URL은 줄여서
orbivisorctl notify target set ops-mail --to ops@example.com --disable
orbivisorctl notify target delete ops-mail    # 쓰는 규칙이 있으면 409 in_use(규칙 이름)
```

- **SMTP.** `--tls starttls`(기본, `--port` 기본 587)·`tls`(보통 `--port 465`)·`none`(127.0.0.1의 로컬 중계용 평문)이다. 서버 인증서는 OS 신뢰 저장소로
  확인한다. `--user`가 없으면 인증하지 않는다. 받는 주소는 20개까지, 본문은 일반 텍스트, 제목은
  `[Orbivisor {클러스터}] FIRING critical: {규칙} on {대상}`(해제는 `RESOLVED`, 이벤트는 `EVENT`, 시험은 `TEST`)이다.
- **webhook.** HTTPS(또는 HTTP) POST다. `--ca-file`이 있으면 그 CA만 믿고, 없으면 OS 신뢰 저장소다. 사설 주소도 된다(사내
  대상). 헤더는 16개까지(`Host`·`Content-Length`·`Transfer-Encoding`·`Connection`은 안 됨). 형식(`--format`):

| 형식 | 본문 | 비고 |
|---|---|---|
| `json`(기본) | `{"version":1,"cluster","state":"firing\|resolved\|event\|test","severity","rule","subject":{"kind","id","name","node"},"value","threshold","since","at","title","detail"}` | 시각은 유닉스 ms, 없는 칸은 `null` |
| `slack` | `{"text":"*제목*\n본문"}` | Slack 들어오는 webhook, Mattermost·Rocket.Chat도 |
| `teams` | `{"type":"message","attachments":[Adaptive Card]}` | Teams Workflows(Power Automate) webhook |
| `ntfy` | 텍스트 본문 + `Title`·`Priority`(critical 5·warning 4·그 밖 3)·`Tags` 헤더 | `--token`이면 `Authorization: Bearer` |
| `gotify` | `{"title","message","priority"}`(8·5·2) | `--token`은 `X-Gotify-Key` |

- **비밀.** SMTP 비밀번호, webhook 토큰·헤더 값, URL의 경로·질의(Slack·Teams URL은 경로가 비밀이다)는 API 응답에 나오지
  않는다: `has_password`·`has_token`·`header_names`만 보이고 URL은 `https://hooks.slack.com/…`처럼 줄인다. 오류 문구·로그·
  보낸 기록에도 줄인 URL만 쓴다. CLI는 비밀을 명령 인자로 받지 않는다(셸 기록·`ps`에 남지 않게) — 값 없는 `--password`·
  `--token`·`--header NAME`·`--url -`가 묻는다.
- **바꿀 때 비밀 지키기.** `notify target set`(그리고 웹)은 주지 않은 비밀을 보내지 않고 서버가 저장된 값을 지킨다. 다만
  저장된 비밀이 다른 곳으로 가지 않도록 SMTP 서버·포트·사용자·TLS 방식을 바꾸면 비밀번호를, webhook URL을 조금이라도(줄인
  URL에서 경로만 바꿔도) 바꾸거나 CA를 바꾸면 토큰과 헤더 값을 다시 줘야 한다(아니면 **400** `invalid_request` "… must be
  given again …"). `--no-password`·
  `--no-user`·`--no-token`·`--no-ca`·`--rm-header NAME`이 지운다. 대상 이름은 바꾸지 못한다.
- **시험 보내기.** `POST /notification-targets/{key}/test`는 요청을 받은 노드에서 곧바로 한 번 보내고(10초, 다시 하지 않음)
  `{"ok":true}`나 `{"ok":false,"error":"…"}`를 돌려준다. 보낸 기록에 `test`로 남고 감사된다. **보내는 노드가 대상에 닿아야
  한다** — 경보 알림은 경보를 가진 노드가 보내므로(아래), 모든 노드가 메일 서버·webhook에 닿게 한다.

### 경보 규칙

```bash
orbivisorctl alert rule create cpu-hot --node-metric cpu --gt 90 --for 5m --severity critical --target ops-mail
orbivisorctl alert rule create fs-full --node-metric fs-percent --gt 85 --for 10m --target ops-mail --target ops-slack
orbivisorctl alert rule create web-rss --vm-metric mem-rss --gt 7000 --for 15m --vm web --vm api --target ops-slack
orbivisorctl alert rule create pool-full --pool-usage 90 --target ops-mail
orbivisorctl alert rule create node-down --node-offline --severity critical --target ops-mail --target phone
orbivisorctl alert rule create vm-failed --vm-failed --target ops-slack
orbivisorctl alert rule create start-failed --task-failed --op vm-start --op vm-migrate --target ops-slack
orbivisorctl alert rule create ha --ha-recovery --severity critical --target phone
orbivisorctl alert rule create backup --backup-job-failed --target ops-mail
orbivisorctl alert rule create chassis --condition sdn_chassis_down --for 1m --node n2 --target ops-mail
orbivisorctl alert rule add-sdn-defaults --target ops-mail   # 권하는 SDN 규칙을 한 번에(같은 이름은 그대로 둠)
orbivisorctl alert rule add-link-defaults --target ops-mail  # 권하는 링크 규칙 둘(업링크 포트 끊김·본딩 저하)
orbivisorctl alert rule add-dr-defaults --target ops-mail    # 권하는 DR 규칙 셋(RPO 넘음·DR 실행 실패·재해 뒤 운영 쪽이 돌아옴, 계획 76)
orbivisorctl alert rule list                     # NAME ENABLED SEVERITY CONDITION FOR TARGETS
orbivisorctl alert rule set cpu-hot --gt 95      # 준 것만 바꾼다(--gt·--lt만 주면 문턱만)
orbivisorctl alert rule set cpu-hot --disable    # --enable, --all-nodes, --all-vms
orbivisorctl alert rule delete cpu-hot           # 그 규칙의 활성 경보는 알림 없이 사라진다
```

| 조건 | 무엇 | 누가 평가 | 대상 |
|---|---|---|---|
| `--node-metric M --gt\|--lt V` | 노드 지표: `cpu`(%), `mem-percent`, `fs-percent`(%), `disk-read`·`disk-write`·`net-rx`·`net-tx`(바이트/초) | 그 노드 | 노드 |
| `--vm-metric M --gt\|--lt V` | VM 지표: `cpu`(%), `mem-rss`(MiB), 디스크·네트워크(바이트/초), `disk-read-iops`·`disk-write-iops` | VM이 도는 노드 | 실행 중 VM |
| `--pool-usage P` | 풀 사용률이 P %보다 큼 | 노드 로컬 풀은 그 노드, 공유 풀은 그 풀이 준비된 온라인 노드 가운데 id가 가장 작은 노드 | 풀 |
| `--vm-failed` | VM 단계 `failed` | VM의 주인 노드 | VM |
| `--node-offline` | 노드가 오프라인(리스) | **리더** | 노드 |
| `--task-failed [--op OP]…` | Task 실패(이벤트, `--op` 없으면 모든 종류) | Task를 돈 노드 | Task |
| `--ha-recovery` | `vm-ha-recover` Task가 끝남(이벤트, 결과는 본문에) | Task를 돈 노드 | Task |
| `--backup-job-failed` | 백업 작업 실행이 실패(이벤트) | **리더** | 백업 작업 |
| `--condition backup_suspicious` | 저장소 백업이 의심으로 판정됨(계획 78 — 바뀐 양·압축률이 평소와 크게 다름, `backup dismiss-suspicion`이나 백업을 지우면 풀림, [의심 백업 탐지](backup.md#의심-백업-탐지)) | **리더** | 백업 |
| `--condition sdn_quorum_lost` | OVN NB·SB의 리더가 없거나 리더·팔로어인 중앙이 과반 미만(계획 67) | **리더** | SDN |
| `--condition sdn_central_down` | 중앙 노드의 NB·SB가 꺼짐·후보이거나 노드가 오프라인 | **리더** | 노드 |
| `--condition sdn_chassis_down` | 온라인 chassis 노드의 ovn-controller가 꺼짐·구성 중 | **리더** | 노드 |
| `--condition sdn_gateway_unavailable` | 바깥이 있는 라우터에 게이트웨이 후보가 없거나 모두 오프라인 | **리더** | 라우터 |
| `--condition sdn_gateway_failover` | 라우터의 게이트웨이 주인 노드가 바뀜(이벤트, 옛·새 노드) | **리더** | 라우터 |
| `--condition sdn_sync_failed` | OvnSync 오류, 300초 넘게 동기화 없음, 또는 OVN 잠금 표가 맞지 않는 노드 | **리더** | SDN |
| `--condition sdn_physnet_not_ready` | 설정한 physnet(옮기기 다리 포함)이 준비 안 됨 | **리더** | 노드 |
| `--condition sdn_lb_member_down` | 부하 분산기의 건강 검사 멤버 가운데 죽은 것이 있음(LB마다 하나) | **리더** | 부하 분산기 |
| `--condition sdn_lb_no_members` | 리스너 하나의 대상이 모두 죽음(계획 178) | **리더** | 부하 분산기 |
| `--condition sdn_lb_autoscale_max` | 자동 확장이 최대 수인데 늘림 기준을 계속 넘음(계획 178) | **리더** | 부하 분산기 |
| `--condition sdn_lb_server_errors --percent 5` | 부하 분산 프록시가 지난 5분에 보낸 HTTP 답 가운데 5xx가 이 비율 이상(계획 178-4). 답이 20개보다 적으면 보지 않는다. 모든 노드가 `lb-proxy`를 알아야 만든다 | **리더** | 부하 분산기 |
| `--condition sdn_lb_certificate_expiring --days 14` | 부하 분산기의 TLS 리스너에 붙은 인증서(올린 것·ACME)가 `days`일 안에 끝나거나 이미 끝남(계획 178-3 — 부하 분산기마다 하나, 문구에 도메인과 남은 날). 아직 받지 않은 인증서는 세지 않는다. 모든 노드가 `lb-tls`를 알아야 만든다 | **리더** | 부하 분산기 |
| `--condition sdn_auto_failed` | SDN 자동 관리자의 그 노드 일(첫 세우기·chassis·중앙 더하기)이 두 번 이상 잇달아 실패했거나 영구 오류로 멈춤(계획 92, [SDN 자동 관리](network.md#자동-관리-계획-92)). 첫 세우기 중에도 본다. 모든 노드가 `sdn-builtin`을 알아야 만든다 | **리더** | 노드 |
| `--condition node_wake_failed` | 대기 노드를 15분 안에 깨우지 못함(단계 `wake_failed`), 또는 대기 노드가 BMC로 켜졌는데 15분 넘게 들어오지 않음(계획 93, [에너지와 전원 관리](energy.md#경보감사prometheus)). 모든 노드가 `dpm`을 알아야 만든다 | **리더** | 노드 |
| `--when 'gpu_xid'` 등 GPU 조건 다섯 | `gpu_xid`·`gpu_ecc_uncorrectable`·`gpu_temperature`·`gpu_missing`·`gpu_pool_exhausted`(계획 94, [GPU 경보](gpu.md#경보)) — `--condition`이 아니라 `--when`으로, 조건 트리에는 넣지 못한다. 모든 노드가 `gpu`를 알아야 만든다 | 노드(앞 셋)·**리더**(뒤 둘) | 노드·GPU 풀 |
| `node.power_w`(`--when`·웹·API) | 노드 전력 W(계획 93 — 단위 없이 W로 또는 `W`·`kW`, 식 `node.power_w > 600 for 5m`·`node.power_w > 1.5kW`). 전력 원천이 없는 노드는 모름. 모든 노드가 `power-metrics`를 알아야 만든다 | 그 노드 | 노드 |
| `node_link_down`(웹·API) | 노드의 랜 포트 링크가 끊김(계획 75, [링크 경보](#링크-경보)) | **리더** | 노드의 포트 |
| `bond_degraded`(웹·API) | 본딩이 저하(구성 포트 일부가 끊기거나 사라져 이중화를 잃음 — 통째로 끊기면 `node_link_down`이 새로 내고 이 경보는 그대로) | **리더** | 노드의 본딩 |
| `dr_rpo_exceeded`(API) | 복구 계획에 복구 지점이 없거나(검증 실패 포함 — RPO 목표가 0이어도) RPO 목표보다 오래된 VM이 있음(계획 76, [DR 계획](backup.md#보호-상태와-rpo-경보) — 계획마다 하나, `plans`로 거름) | **리더** | 복구 계획 |
| `dr_run_failed`(API) | DR 실행(시험·장애 조치·뒷정리)이 `failed`·`partial`로 끝남, 또는 도는 실행이 30분 넘게 나아가지 않음("stalled", 이벤트) | **리더** | 복구 계획 |
| `dr_replica_failed`(API) | [연속 복제](backup.md#연속-복제)하는 VM의 회차가 3번 잇달아 실패했거나 까닭이 있어 멈춤(일시 중지·장애 조치한 것은 뺌 — 계획마다 하나, `plans`로 거름) | **리더** | 복구 계획 |
| `recovery_proof_failed`(API) | [정기 복구 테스트](backup.md#정기-복구-테스트와-서명한-보고서)의 마지막 시험에 실패한 VM이 있음(일정마다 하나, 문구에 VM과 까닭) | **리더** | 복구 테스트 일정 |
| `recovery_proof_overdue`(API) | 정기 복구 테스트가 `max_age_days` 안에 증명하지 못한 VM이 있음(일정마다 하나) | **리더** | 복구 테스트 일정 |
| `ransomware_suspected`(API) | VM에 열린 [랜섬웨어 인시던트](backup.md#랜섬웨어-대응)가 있음(문구에 까닭과 격리 상태, 종료하면 풀림) | **리더** | VM(`vms`로 거름) |
| `remediation_waiting`(API) | 승인을 기다리는 [AI 조치 제안](assistant.md#경보가-울리면-먼저-조사하기ai-조치-제안)이 있음(제안마다 하나, 문구에 조치와 대상, 승인하거나 거부하면 풀림) | **리더** | 조치 제안 |
| `vm_trust_violated`(API) | [신뢰된 호스트를 요구하는 VM](security.md#신뢰된-호스트에서만-켤-vm)이 신뢰되지 않은 노드에서 돎(VM마다 하나, 문구에 노드와 까닭, 신뢰된 노드로 옮기거나 노드가 다시 신뢰되면 풀림) | **리더** | VM(`vms`로 거름) |
| `dr_source_returned`(API) | 재해 장애 조치 뒤 운영 클러스터가 다시 닿는데 되살린 VM이 운영 쪽에서 아직 멈추지 않음(두 벌 위험 — [fence-source](backup.md#재해-뒤-prod가-돌아올-때두-벌-막기)) | **리더** | 복구 계획 |
| `node_joined`(API) | 노드가 클러스터에 합류함(계획 79 — 합류 토큰은 노드 루트와 같으므로 모르는 합류를 알아차리게). 합류를 받은 API가 노드 라벨 `orbivisor.io/joined-at`과 감사 줄을 남기고, 합류 뒤 1시간 참이라 한 번 울리고 풀린다(클러스터를 만든 첫 노드와 이 판 전에 합류한 노드는 울리지 않음). **실수 합류**(모르는 사이 토큰을 쓴 합류)를 알리는 장치다 — 악의 있는 합류자는 멤버가 된 뒤 리더가 보기(5초) 전에 자기 노드 라벨이나 규칙을 지울 수 있다. 그런 경우는 감사 로그(`node join …`)으로 본다. 노드를 PUT으로 고칠 때 라벨을 비워 보내도 경보가 조용히 풀린다 | **리더** | 노드 |
| `--condition ha_capacity_insufficient [--level insufficient\|degraded]` | HA 대비(N+1)가 모자람(계획 81): 이 노드가 죽으면 켜지 못하는 HA VM이 있음(`insufficient`, 기본), `degraded`면 그에 더해 옮겨 받은 노드의 메모리 넘침·95 % 넘는 추정 사용·`ha_may_violate` 규칙 위반에도. 리더 HA 관리자가 10초마다 미리 고른 결과(`ha readiness`와 같음)로 보고, 문구에 "If svc02 fails, 2 HA VMs cannot start (db1: 이유; web4: 이유)"처럼 무엇이 왜 못 켜지는지 적는다. 리더가 복구 중이거나 결과가 낡았으면 그대로 둔다 | **리더** | 노드(죽는 쪽) |
| `--condition capacity_runway [--days 30] [--resource R]…` | 용량 예측(계획 81 `forecast`, 기본 창 28일)의 80 % 구간 이른 끝이 `--days`일 안이거나 이미 가득 참. 자원은 `cpu`·`memory`·`vcpus-alloc`·`memory-alloc`·`pool-used`·`pool-provisioned`(없으면 실제 셋 `cpu`·`memory`·`pool-used` — 할당·프로비전은 넘쳐도 실패가 아니다). `low_confidence`(자료 7~13일·노드가 빠진 클러스터)·`insufficient_data`·`no_baseline`(기준 0)은 울리지 않는다. 추세가 흔들리면(R² < 0.3 — 시험·백업으로 오르내린 사용) 지금 사용이 주의 선(80 %)을 넘었을 때만 울린다. 리더가 1시간마다 예측을 받고(`GET /forecast`와 같은 15분 캐시), 대상마다 경보 하나에 울린 자원을 모두 적는다("pool ceph used may be full in 21 days (2026-12-22; 80 % range 2026-12-15 ~ 2027-01-09)"). 노드 로컬 풀은 노드마다 따로 보되 풀마다 경보 하나이고 문구에 노드가 붙는다("pool local on svc01 used …" — 대상 노드는 가장 먼저 차는 노드). `--node`를 주면 그 노드의 예측만 보고 클러스터·풀은 보지 않는다. 예측에서 빠진(닿지 않은) 노드·풀의 경보와 노드가 빠진 예측의 클러스터 경보는 그대로 둔다. 경보 값(`value`)은 울린 자원 가운데 가장 이른 "may be full in N days"의 N(이미 가득이면 0 — 홈 "약 N일 남음", 계획 120) | **리더** | 클러스터·노드·풀 |
| `hw_*`·`node_power_off`(`--when`·웹·API) | 노드 하드웨어(계획 82): PSU 이중화 상실·PSU·팬 고장·온도·디스크 고장 징후·메모리 오류·RAID 저하·BMC 닿지 않음·그 밖 센서·하드웨어 이벤트, 오프라인 노드의 BMC 전원 꺼짐 — [하드웨어 경보](hardware.md#하드웨어-경보) | **리더**(하나짜리는 부품마다), 여러 조건 안에서는 노드도 | 노드(의 부품) |

- **칸.** `--for`(조건이 이만큼 이어지면 알림, `0`~`24h`, 기본 0), `--severity info|warning|critical`(기본 warning), `--target`
  (알림 대상 이름 0~16개 — 없으면 **화면에만 울리는 규칙**, 아래), `--repeat`(계속 firing이면 이 간격으로 다시, 기본 `4h`, `0`이면 다시 보내지 않음,
  `1m`~`7d`), `--send-resolved true|false`(기본 true), `--node`·`--vm`(이 노드·VM만, 이름 256개까지, 비면 모두), `--disabled`.
  `--vm`은 VM 조건(`vm-metric`·`vm-failed`·`ha-recovery`)에만, `--node`는 `backup-job-failed`에 쓰지 못한다. 이벤트 조건은
  `--for 0`만 받고 해제 알림이 없다. SDN 조건의 `--node`는 대상이 노드인 넷(`sdn_central_down`·`sdn_chassis_down`·
  `sdn_physnet_not_ready`·`sdn_auto_failed`)에만 쓴다. API 본문은 `POST /alert-rules {"name","spec":{"condition":{"kind":"node_metric","metric":"cpu","op":"gt","value":90},"for_secs":300,"severity":"critical","targets":["ops-mail"]}}`다.
- **대상 없는 규칙.** `--target`을 하나도 주지 않은 규칙은 평가하고 `alert list`·웹 경보 화면에 울리지만 아무 데도 보내지 않는다(웹 규칙
  목록에 "화면에만"). 대상 없는 규칙과 `node_joined`는 모든 노드가 기능 `alert-safety`를 알아야 만든다(아니면 **409**
  `cluster_upgrading`). 용량 조건 둘(`ha_capacity_insufficient`·`capacity_runway`)은 모든 노드가 기능 `capacity-forecast`를 알아야 한다
  (계획 81, 같은 409). 그 뒤 노드 하나를 앞 판으로 내려 깔면 그 노드는 용량 규칙과 설정 표지를 풀지 못한다(계획 79와 같은 판단).
- **유지보수.** 유지보수 노드(`node maintenance NODE on`·`node drain`)의 노드 지표 규칙과 `node-offline`은 평가하지 않고, 들어갈 때 그 노드의
  활성 노드 경보는 알림 없이 풀린다. 그 노드에서 도는 VM의 규칙은 그대로 본다. 기록은 유지보수 중에도 계속한다.

### 여러 조건 규칙(조건 트리)

조건을 **그리고(`all`)·또는(`any`)·아님(`not`)**으로 묶는다(계획 82). "CPU가 5분 동안 90 %를 넘고, 그리고 메모리가 95 %를 넘거나 PSU 이중화가
깨지면" 같은 규칙 하나다. 단일 조건 규칙은 그대로다 — JSON·평가·경보 키·알림 문구가 한 글자도 바뀌지 않는다.

```bash
# 셸에서는 짧은 식(--when). 맨 위의 for는 규칙의 지속 시간이다(--for와 둘 다 주면 오류)
orbivisorctl alert rule create node-overload --when 'node.cpu > 90 for 5m and (node.mem_percent > 95 or hw.psu_redundancy_lost)' \
  --severity warning --target ops-mail
# VM 규칙에서 그 VM이 도는 노드(host.)를 함께 본다
orbivisorctl alert rule create vm-starved --when 'vm.cpu > 95 for 5m and host.cpu > 85' --target ops-slack
# 이벤트는 "지난 N 안에 일어났음"(within)으로 상태가 된다
orbivisorctl alert rule create start-trouble --when 'vm_failed or task_failed(ops=[vm-start]) within 10m' --target ops-slack
orbivisorctl alert rule create -f rule.yaml          # spec 통째(YAML·JSON, 매니페스트처럼 spec: 아래여도 됨). 다른 인자는 그 위에 덮는다
orbivisorctl alert rule preview --when 'node.cpu > 90 and node.mem_percent > 80'   # 저장하지 않고 지금 평가
# SUBJECT     RESULT  MATCHED
# node/svc01  true    cpu 93.4 > 90; mem_percent 84 > 80
# node/svc02  false   -
# note: durations (for ...) are not checked: this shows whether the conditions hold right now
orbivisorctl alert rule preview cpu-hot              # 저장된 규칙을 지금 평가(--node·--vm으로 좁힘)
orbivisorctl alert rule list                         # CONDITION 열은 식 한 줄
```

- **식 언어.** `and`·`or`·`not`·괄호, 지표 잎은 `node.cpu > 90`·`vm.mem_rss > 4096`·`pool.usage > 85`·`host.cpu > 80`(VM 규칙의 호스트), 그 밖은
  조건 이름과 칸(`node_offline`, `node_link_down(ports="eno*", role=any)`, `task_failed(ops=[vm-start, vm-migrate])`, `certificate_expiring(days=14)`,
  하드웨어는 `hw.` 꼴 — `hw.disk_failing(level=warning, wear_percent=90)`). 잎·괄호 뒤에 `for 5m`, 이벤트 잎 뒤에 `within 10m`. 지속 시간은
  `90s`·`5m`·`2h`·`1d`·`1h30m`. 잘못된 식은 글자 위치와 함께 거절한다("at column 12: …"). `alert rule list`·API `expression`·웹 "식" 보기가 같은
  글을 낸다(Rust와 웹이 같은 시험 표 `crates/orbivisor-types/tests/fixtures/rule-expr.json`을 쓴다). 기존 조건 플래그(`--node-metric cpu --gt 90` …)는
  잎 하나를 만들고 `--when`과 함께 쓰지 못한다.
- **JSON 모양.** `condition`이 트리다: `{"kind":"all","of":[{"kind":"node_metric","metric":"cpu","op":"gt","value":90,"for_secs":300},
  {"kind":"any","of":[…]}]}`. 항마다 덧붙임 칸 `for_secs`(0~86400 — 상태 잎과 묶음), `on`(`self` 기본 | `host` — VM 규칙의 노드 잎만),
  `within_secs`(이벤트 잎, 1~3600, 기본 300). `not`은 `{"kind":"not","of":[항 하나]}`. 규칙의 `for_secs`는 맨 위 항의 것과 같은 뜻이라 둘 다 주면
  **400**. 선언형 `AlertRule`, Terraform `orbivisor_alert_rule`(`condition`에 JSON 모양 그대로)도 같은 트리를 싣는다.
- **한도.** 잎 16개, 깊이 4(`not`도 한 단), 묶음 하나에 항 2~16개(`not`은 1개), `not` 아래 `not` 금지, 같은 종류 묶음 겹침(`all` 안의 `all`)은
  "펴서 쓰세요"(웹 편집기는 알아서 편다), JSON 16 KiB. 오류에는 경로가 붙는다(`condition.of[1].of[0]: value must be finite`) — 웹은 그 블록에 단다.
- **대상 하나.** 경보는 대상(노드·VM·풀 …)마다 하나이므로 트리의 잎은 모두 **같은 대상**을 본다. 다른 대상과는 `on: host`(VM이 도는 노드)로만
  잇는다. 이벤트 잎(`task_failed`·`ha_recovery`)은 그 일이 일어난 노드·VM으로 읽는다. "노드 두 대 이상이 …" 같은 대상 사이 셈은 없다.
- **평가 자리 하나.** 잎마다 평가 자리가 있다: **노드**(지표·로컬 풀·`vm_failed`·`certificate_expiring`·이벤트 `task_failed`·`ha_recovery`), **리더**
  (`node_offline`·`node_joined`·`node_power_off`·백업·SDN·DR·인증서 갱신·적용 묶음), **둘 다**(`node_link_down`·`bond_degraded`·`hw_*` — 노드 레코드
  하나로 정하는 순수 판정). 노드 잎과 리더 잎을 섞으면 **400** "… is evaluated on each node and … on the leader; split them into two rules". 리더 이벤트
  (`backup_job_failed`·`dr_run_failed`·`sdn_gateway_failover`)와 `ha_check_observed`, 용량 조건(`ha_capacity_insufficient`·`capacity_runway` — 리더가
  따로 정한 때에 보는 판정)은 트리에 넣지 못한다(400).
- **긍정 잎 하나 이상.** `not`만으로 참이 되는 트리(`not node_offline`)는 모든 노드에서 늘 울리므로 **400** "at least one condition must be a positive
  'if ...' condition".
- **참·거짓·모름(3값).** 값을 모르는 잎(지표가 빠진 회차, 오프라인 노드의 하드웨어 요약)은 거짓이 아니라 **알 수 없음**이다: 그리고(참, 모름) = 모름,
  또는(참, 모름) = 참, 아님(모름) = 모름. 맨 위가 모름이면 단계를 바꾸지 않는다(지금의 "값을 읽지 못한 점"과 같음) — 지표 한 번 빠짐으로 풀리거나
  `not` 아래에서 거짓 경보가 나지 않는다.
- **잎 지속 시간.** `for 5m`은 그 잎(묶음)이 이어서 참인 시간을 잰다. 거짓이면 다시 0부터, 모름이면 멈춘 채 둔다. 잎 타이머는 **메모리에만** 있어
  orbivisord를 다시 시작하거나 리더가 바뀌면 처음부터 다시 잰다 — 늦게 울릴 뿐 두 번 울리지 않는다(규칙 단계 pending·firing은 지금처럼 장부·Raft에
  남는다).
- **포트·부품.** 하나짜리 링크·하드웨어 규칙은 포트·부품마다 경보지만, 트리 안에서는 노드 하나로 접혀 "맞는 포트·부품이 하나라도 있으면 참"이고
  그 이름이 `Matched:`에 간다.
- **알림 문구.** 트리 규칙의 본문은 규칙 줄 바로 뒤에 `Condition:`(식 한 줄)과 `Matched:`(참인 잎과 값·문턱, 8개·한 줄 120바이트까지) 줄을
  더한다. webhook JSON(`json` 형식)은 `"matched": [{"path": "condition.of[0]", "text": "cpu 93.4 > 90 (for 6m 10s)", "value": 93.4}, …]`, Slack·Teams·ntfy·Gotify는 본문 글에 같은 줄이다. 단일 조건
  규칙의 본문은 바이트까지 그대로다. 웹 경보 목록은 행 아래에 맞은 조건을 보이고, API `GET /alerts`의 경보에 `matched`가 있다(`orbivisorctl -o json alert list`).

```
Rule: node-overload (all)
Condition: node.cpu > 90 for 5m and (node.mem_percent > 95 or hw.psu_redundancy_lost)
Matched: cpu 93.4 > 90 (for 6m 10s); PSU redundancy lost (1 of 2 PSUs ok): PSU2: no input power
Severity: warning
```

- **지금 평가(`POST /api/v1/alert-rules/-preview`).** 몸 `{"spec": …}`(저장하지 않음, `alert.read` — 대상을 좁히려면 spec의 `nodes`·`vms`) → `{evaluator, subjects:
  [{subject, truth, matched, tree}], truncated, notes, unreachable, unsupported}`. `tree`는 트리와 같은 모양에 잎마다 참·거짓·모름·값·문턱이다.
  노드 자리 규칙은 받은 API가 온라인 노드마다 노드 사이 RPC로 묻고(3초 — 답 없으면 `unreachable`, 옛 노드는 `unsupported`) 노드가 최신
  표본·자기 레코드로 평가한다. 리더 자리 규칙은 **받은 API가 자기 Raft 사본으로** 그 자리에서 평가한다 — SDN 관찰처럼 리더 메모리에만 있는 값은
  받은 노드가 리더가 아니면 모름이고 `notes`에 적는다(덧말은 `{code, message}` — 코드 `durations_not_checked`·`node_state_unreadable`·`sdn_on_leader`·
  `power_on_leader`, 화면은 코드로 번역). **지속 시간은 따지지 않는다**("지금 참인가"만 — "durations (for ...) are not checked",
  이미 저장된 같은 규칙이면 "지금 참인 채 3분 10초"). 대상 200개까지(`truncated`), 사용자마다 5초에 한 번(**429** `preview_rate_limited`,
  `Retry-After` — 한도는 받은 API 노드의 메모리에 사용자마다 두므로 여러 API 노드로 나눠 보내면 노드마다 따로 센다. 노드마다 묻는 일은 3초 시한·
  대상 200개로 묶여 있어 그대로 둔다). `GET /alert-rules`의 각 규칙에는 응답에만 `status.evaluator`(노드·리더)와 `status.expression`(식)이 붙는다.
- **만들기 서랍의 미리보기**(계획 120). 간단 모드의 경보 규칙 만들기·고치기 서랍은 조건을 바꿀 때마다(멈춘 뒤 0.6초, 사용자마다 5초 한도) 같은
  끝점으로 지금 평가해 오른쪽 요약 아래 "미리 보기"에 "지금 값이면 3곳 가운데 2곳이 울립니다(지속 시간은 따지지 않음)."와 울리는 대상(값·문턱·맞은
  조건, 6곳까지)을 보인다. 조건 나무(빌더)는 나무 옆 "지금 평가"가 그대로 한다.
- **버전.** 트리·`matched`·`-preview`는 모든 노드가 기능 `rule-builder`를 알아야 쓴다(아니면 **409** `cluster_upgrading`). 웹은 그 전에 "조건
  더하기"를 막고 옛 노드를 알린다.

#### 되돌리기 전에 지울 것

> 0.1.24부터는 앞 판이 읽지 못하는 기록을 확인이 찾아 이름으로 보인다([패치 › 되돌리기](patching.md#되돌리기)). 아래는 그 확인이 없는 0.1.23과 그 앞의
> 판에서 손으로 내릴 때의 목록이다.

데이터 형식 번호는 그대로 1이다(새 자료는 기능 `rule-builder`·`hardware-health`로 막혀 섞인 판에서는 쓰이지 않음 — 계획 79·81과 같은 판단).
그래서 **업그레이드하는 동안**(아직 옛 노드가 있음)은 언제든 노드를 앞 판으로 되돌려도 된다. 업그레이드를 마친 뒤 노드를 앞 판으로 내려 깔면
그 노드는 새 자료를 풀지 못하므로, 되돌리기 **전에** 지운다:

- 트리 규칙(`all`·`any`·`not` — `orbivisorctl alert rule list`의 CONDITION 열에 `and`·`or`·`not`이 있는 것)과 하드웨어 조건 규칙(`hw.`·`node_power_off`·
  `node.temp_max`·`node.net_errors`·`speed_drop=true`), 기본 하드웨어 규칙 넷(`default-hw-*`),
- 다중 조건 HA 검사(`when`·`observe`·역할 `node` — `orbivisorctl ha-check list`의 대상 열이 `when:…`인 것, [다중 조건 검사](ha.md#다중-조건-검사)),
- 노드 하드웨어 설정(`orbivisorctl node hardware set NODE --no-bmc`가 아니라 `DELETE /api/v1/nodes/{key}/hardware-settings` — 리소스 `NodeHardware`
  자체를 지운다),
- 에너지(계획 93 — 기능 `power-metrics`·`dpm`·`usage-energy`): 대기 노드를 먼저 깨우고, 노드 전원 관리 설정(`orbivisorctl node power-settings delete NODE`),
  탄소 설정(`PATCH /settings` `{"energy": {"carbon": null}}`)과 DPM 설정(모든 칸을 기본값으로 — 모두 기본이면 `energy`가 빠진다), `node_wake_failed`·`node.power_w`
  규칙(`default-node-wake-failed` 포함), 전력 원천을 둔 노드 하드웨어 설정(위처럼 하드웨어 설정째 지움). 계량 장부에 전력 칸이 쌓였으면 되돌릴 수 없다([에너지](energy.md#쓸-수-있는-때와-권한)).
- GPU(계획 94 — 기능 `gpu`): GPU를 쓰기 시작한 뒤 앞 판으로 내리는 것은 지원하지 않는다. 내려야 하면 VM GPU 칸(`gpus`·`gpu_policy`·`gpu_guest_metrics`·
  `placement.node_group`), GPU 풀, 노드 그룹과 그것을 쓰는 배치 규칙·HA 그룹, 노드 GPU 설정(`node gpu set NODE --no-vfs --no-exclude`), 폴더 할당량 `gpus`,
  GPU 경보 규칙(`default-gpu-*` 포함)을 먼저 지운다. 계량 장부에 GPU 줄(판 3)이 쌓였으면 되돌릴 수 없다([GPU](gpu.md#쓸-수-있는-때와-권한)).

다만 리더가 모든 노드가 `rule-builder`를 알게 된 뒤 쓰는 기본 규칙 표지(`status.alerts.defaults` — 깐 기본 규칙의 이름 목록)는 지울 수 없어, 그
뒤의 앞 판 노드는 설정을 풀지 못한다(계획 79 → 78과 같은 모양 — `GET /settings`가 500, [신뢰성](../reliability.md#알려진-한계)). 그러니 업그레이드를
마친 클러스터는 앞 판으로 내리지 않는 것이 기본이다.

### 기본 안전 규칙

새 클러스터(DR 클러스터 포함)에도 처음부터 안전 경보가 울리도록 리더가 **기본 안전 규칙** 29개를 대상 없이(화면에만) 한 번 깐다(계획 79·81·82·86·91·92·93·94·107).
클러스터를 만들 때, 그리고 업그레이드로 모든 노드가 기능 `alert-safety`를 알게 된 뒤 처음 한 번이다. 용량 규칙 둘은 모든 노드가
`capacity-forecast`를, 하드웨어 규칙 넷은 `hardware-health`를, `default-overcommit-exceeded`는 `overcommit`을([용량](capacity.md)), `default-sdn-auto-failed`는 `sdn-builtin`을, `default-pool-lock-host-conflict`는 `lvm-shared-identity`를, `default-node-wake-failed`는 `dpm`을, GPU 규칙 다섯(`default-gpu-*`)은 `gpu`를, `default-dhcp-failing`은 `kernel-ipam`을 알 때 깐다 — 이미 기본 규칙이 깔린 클러스터도 업그레이드가 끝나면
새로 더해진 것만 한 번 더한다.

| 규칙 | 조건 | 심각도 | `--for` |
|---|---|---|---|
| `default-node-offline` | `node_offline` | critical | 60초 |
| `default-vm-failed` | `vm_failed` | warning | 0 |
| `default-dr-source-returned` | `dr_source_returned`(모든 계획) | critical | 0 |
| `default-dr-rpo-exceeded` | `dr_rpo_exceeded`(모든 계획) | warning | 0 |
| `default-dr-run-failed` | `dr_run_failed`(모든 계획) | warning | 0 |
| `default-dr-replica-failed` | `dr_replica_failed`(모든 계획) | warning | 0 |
| `default-recovery-proof-failed` | `recovery_proof_failed` | warning | 0 |
| `default-recovery-proof-overdue` | `recovery_proof_overdue` | warning | 0 |
| `default-backup-suspicious` | `backup_suspicious` | critical | 0 |
| `default-backup-verify-failed` | `backup_verify_failed` | warning | 0 |
| `default-backup-store-unavailable` | `backup_store_unavailable` | warning | 300초 |
| `default-node-link-down` | `node_link_down`(업링크) | critical | 30초 |
| `default-bond-degraded` | `bond_degraded` | warning | 60초 |
| `default-certificate-expiring` | `certificate_expiring`(14일) | warning | 0 |
| `default-sdn-quorum-lost` | `sdn_quorum_lost` | critical | 0 |
| `default-node-joined` | `node_joined`(다시 보내지 않고 풀림도 알리지 않음) | warning | 0 |
| `default-ha-capacity-insufficient` | `ha_capacity_insufficient`(`insufficient` — 비우기·재시작 중 잠깐 모자란 것으로 울리지 않게 5분) | warning | 300초 |
| `default-capacity-runway` | `capacity_runway`(30일, 실제 셋 — 하루마다 다시 알림) | warning | 0 |
| `default-hw-psu-redundancy-lost` | `hw_psu_redundancy_lost` | warning | 60초 |
| `default-hw-disk-failing` | `hw_disk_failing`(`level: warning`) | warning | 0 |
| `default-hw-memory-errors` | `hw_memory_errors`(정정 불가만 — `corrected_per_hour: 0`) | critical | 0 |
| `default-hw-raid-degraded` | `hw_raid_degraded` | warning | 60초 |
| `default-overcommit-exceeded` | `overcommit_exceeded`(`any` — 한도가 없으면 울리지 않음) | warning | 300초 |
| `default-sdn-auto-failed` | `sdn_auto_failed`(SDN 자동 관리 실패 — 자동 관리가 없으면 대상이 없어 울리지 않음) | warning | 0 |
| `default-pool-lock-host-conflict` | `pool_lock_host_conflict`(같은 sanlock VG에 같은 host_id — [저장소](storage.md), 공유 LVM 풀이 없으면 울리지 않음) | warning | 0 |
| `default-pool-path-down` | `pool_path_down`(공유 LVM 풀로 가는 iSCSI·NVMe 경로가 일부 끊긴 노드 — [저장소](storage.md), 경로가 하나뿐인 풀은 울리지 않음) | warning | 60초 |
| `default-node-wake-failed` | `node_wake_failed`(대기 노드를 15분 안에 깨우지 못함·BMC로 켜졌는데 들어오지 않음 — [에너지](energy.md#경보감사prometheus), 대기 노드가 없으면 울리지 않음) | critical | 0 |
| `default-gpu-xid` · `default-gpu-ecc-uncorrectable` | `gpu_xid`(치명 Xid, 1시간 안) · `gpu_ecc_uncorrectable` — [GPU](gpu.md#경보), GPU가 없으면 울리지 않음 | critical | 0 |
| `default-gpu-temperature` | `gpu_temperature`(NVML 최대 동작 온도 − 5 ℃, 모르면 85 ℃) | warning | 300초 |
| `default-gpu-missing` | `gpu_missing`(풀·VM의 GPU가 노드 목록에서 사라짐) | critical | 0 |
| `default-gpu-pool-exhausted` | `gpu_pool_exhausted`(풀 프로필 자리 0이고 기다리는 VM이 있음) | warning | 0 |
| `default-dhcp-failing` | `dhcp_failing`(노드 내장 DHCP가 VM tap에 붙지 못함 — [내장 DHCP](network.md#내장-dhcp), 서브넷이 있는 브리지·VXLAN 네트워크가 없으면 울리지 않음) | warning | 300초 |
| `default-usb-disconnected` | `usb_disconnected`(켜진 VM의 [USB 장치](vms.md#usb-장치)가 이어지지 않음 — USB 장치를 쓰는 VM이 없으면 울리지 않음) | warning | 300초 |
| `default-node-fc-port-down` | `node_fc_port_down`(링크가 있던 FC 포트가 끊긴 노드 — [저장소](storage.md), 꽂은 적 없는 포트와 유지 보수 중인 노드는 울리지 않음) | warning | 60초 |
| `default-ceph-fs-down` | `ceph_fs_down`(Orbivisor가 만든 CephFS에 active MDS가 없음 — [저장소](storage.md), 그 풀의 읽기·쓰기가 모두 멈춤) | critical | 60초 |
| `default-ceph-fs-no-standby` | `ceph_fs_no_standby`(그 CephFS에 standby MDS가 없음 — active MDS의 노드가 죽으면 풀이 멈춤) | warning | 300초 |
| `default-share-nearly-full` | `share_nearly_full`([공유 폴더](storage.md#vm-공유-폴더계획-194-기능-shared-folders)가 크기 제한의 90 %를 넘음 — 제한이 있는 공유 폴더가 없으면 울리지 않음) | warning | 0 |
| `default-share-failed` | `share_failed`(켜진 VM의 공유 폴더를 잇는 서비스가 끝남 — VM을 껐다 켜야 돌아옴) | critical | 0 |
| `default-s3-down` | `s3_down`(응답하는 [S3 게이트웨이](storage.md)가 없음 — 모든 버킷이 멈춤. 꺼진 노드의 게이트웨이도 응답하지 않는 것으로 보고, S3 주소가 있으면 유지 보수 중인 노드의 것도 그렇게 본다. S3를 켜지 않았으면 울리지 않음) | critical | 60초 |
| `default-s3-gateway-down` | `s3_gateway_down`(응답하지 않는 S3 게이트웨이가 있는 노드 — 유지 보수 중인 노드는 울리지 않음) | warning | 300초 |
| `default-bucket-nearly-full` | `bucket_nearly_full`([버킷](storage.md)이 크기나 객체 수 제한의 90 %를 넘음 — 꽉 차면 올릴 수 없음. 제한이 있는 버킷이 없으면 울리지 않음) | warning | 0 |
| `default-bucket-key-expiring` | `bucket_key_expiring`(버킷의 [접근 키](storage.md)가 7일 안에 만료됨 — 끈 키와 교체로 물러나는 키는 울리지 않음) | warning | 0 |
| `default-realm-credential-expiring` | `realm_credential_expiring`(영역의 SAML 서명 인증서나 SCIM 토큰이 모두 30일 안에 만료됨 — [접근과 보안](access.md#ssosaml과-프로비저닝scim-계획-193-기능-saml-scim), 그런 영역이 없으면 울리지 않음) | warning | 0 |
| `default-vm-memory-refault` | `vm_metric`(`mem_refault` > 10 MiB/초 — [되찾은 메모리](capacity.md#메모리-회수)를 VM이 계속 다시 읽음) | warning | 300초 |
| `default-node-memory-low` | `node_metric`(`mem_percent` > 93 — 메모리 회수로도 여유가 모자람) | critical | 60초 |

- **한 번만.** 깐 뒤 설정 표지 `status.alerts`에 적고, 적힌 규칙은 다시 깔지 않는다 — **지운 기본 규칙은 다시 생기지 않는다**. 표지는 계획 82부터
  깐 이름 목록(`defaults`)이라 뒤 판이 더한 기본 규칙만 한 번 더 깔린다(목록은 모든 노드가 `rule-builder`를 알 때 쓴다). 목록이 없으면 앞 판의
  표지로 읽는다 — `defaults_installed`면 계획 79의 13개, `capacity_defaults_installed`(계획 81)면 용량 규칙 둘을 깐 것으로 본다.
  같은 이름의 규칙이 이미 있으면 그대로 둔다. 기본 규칙은 라벨 `orbivisor.io/default`로 알아보고, 보통 규칙처럼 바꾸고 끄고 지운다.
- **꺼진 노드도 센다.** "모든 노드가 안다"는 꺼진(오프라인) 노드까지 본다. 다시 올리지 않을 죽은 옛 노드가 클러스터에 남아 있으면 기본 규칙(용량 규칙 포함)이
  깔리지 않으므로 그런 노드는 클러스터에서 뺀다(`orbivisorctl cluster remove-node`, 웹 "클러스터에서 빼기" — 빼면 그때 깔린다).
- **대상 붙이기.** 화면에만 울리는 기본 규칙을 알림으로 보내려면 한 번에 붙인다:

```bash
orbivisorctl alert rule attach-defaults --target ops-mail --target phone
# alert rule default-node-offline now notifies ops-mail,phone
# alert rule default-vm-failed already notifies them; kept
```

  API는 `POST /api/v1/alert-rules/attach-defaults {"targets":[…]}` → `{"updated":[…],"unchanged":[…]}`(admin, 감사됨)다. 라벨
  `orbivisor.io/default`가 붙은 규칙 모두에 아직 없는 대상만 더하고, 더해서 16개가 넘는 규칙이 하나라도 있으면 아무것도 바꾸지 않고
  **400**이다. 웹 경보 규칙 화면의 "기본 규칙에 대상 붙이기"가 같은 일을 하고, 홈의 링크 경보 카드는 링크 규칙이 모두 화면에만이면
  대상 붙이기로 이끈다.
- **DR 계획 경고.** 복구 계획을 만들거나 바꿀 때 그 계획을 지켜보는 켠 `dr_source_returned`·`dr_rpo_exceeded`·`dr_run_failed` 규칙이
  없으면(기본 규칙을 지웠거나 껐으면) 응답 `warnings`에 적고 웹 DR 화면이 알린다. 계획은 그대로 저장된다.

### 평가와 상태

- **노드 경보.** 지표·`vm-failed`·`task-failed`·`ha-recovery`·`pool-usage` 규칙은 그 일이 일어난 노드가 자기 메모리 지표와
  자기 VM·Task로 5초마다 평가하고, 그 노드가 보낸다. 일이 노드마다 나뉘므로 노드가 늘어도 한 노드의 일이 늘지 않고,
  Raft에 쓰지 않는다. 상태는 `{data_dir}/alerts/state.json`(0600, 바뀔 때만 임시 파일 → fsync → rename)에 두어 orbivisord를
  다시 시작해도 같은 경보를 다시 보내지 않고, 멈췄던 동안의 Task 이벤트는 처리한 watch 리비전부터 이어 본다(Task id로
  7일 동안 두 번 보내지 않음). 깨진 파일은 `state.json.corrupt`로 옮기고 빈 상태로 시작한다. 장부 디렉터리를 열지 못하면
  (권한 등) 경고하고 메모리에만 두고 시작한다(다시 시작하면 상태와 보낸 기록을 잊는다). 목록을 읽지 못한 tick, 잠깐 준비되지
  않은 로컬 풀, 마이그레이션 중인 VM의 지표 경보는 알림 없이 빼지 않고 그대로 둔다.
- **리더 경보.** `node-offline`·`backup-job-failed`와 SDN 조건 여덟은 그 판단이 이미 리더의 것이므로 리더가 평가하고 리더가 보낸다
  (SDN 조건의 입력은 Raft의 SDN·노드 상태와 리더 OvnSync가 10초마다 읽는 게이트웨이 주인·LB 멤버 건강 — [SDN 경보](network.md#sdn-경보)). 상태는
  규칙의 `status.active`(Raft)에 두고, **상태를 쓴 뒤에만 보내므로** 리더가 바뀌어도 새 리더가 이어받아 다시 보내지 않는다.
  규칙을 만들기 전에 끝난 백업 실행은 알리지 않는다. 지운 노드의 `node-offline` 경보는 해제로 알린다.
- **상태 기계.** 지표·상태 조건은 `pending`(조건이 참) → `firing`(참인 채 `--for`가 지남, 알림) → `--repeat`마다 다시 알림 →
  `resolved`(거짓인 채 **60초**가 지남 — 깜박임 막기, `--send-resolved`면 알림)다. `pending` 중에 거짓이 되면 알림 없이 끝난다.
  값을 읽지 못한 점(`null`)은 상태를 바꾸지 않는다. 대상이 사라지면(VM 지움·멈춤, 노드를 지움) 알림 없이 끝난다. 이벤트
  조건은 일마다 한 번 보내고 끝이다.
- **상한.** 노드마다 활성 경보는 500개까지다. 넘으면 새 경보를 따라가지 않고 `GET /alerts`의 `overflowing`에 그 노드 이름이
  보인다(경고 로그 한 번).

### 보내기와 보낸 기록

- 경보를 가진 노드가 Raft의 대상 설정으로 보낸다: 노드마다 동시에 4개(한 대상에는 1개), 하나에 10초까지. 실패하면 30초·2분·
  10분 뒤 세 번 다시 한다. 대상마다 노드마다 **분당 20개**까지이고, 넘는 것은 그 분이 끝난 뒤 "N more notifications were held
  back by the rate limit of {대상}" 알림 하나로 묶는다. 보낼 대기열은 1000개까지이고 넘으면 버린다(기록에 `dropped: the send
  queue is full`). 바쁜 대상의 차례를 기다리는 알림도 모두 합쳐 1000개까지이고, 넘으면 가장 많이 밀린 대상의 가장 오래된
  것을 버린다 — 답하지 않는 대상 하나가 다른 대상의 알림을 늦추지 않는다. 대상의 차례는 돌아가며 오고, 한 대상의 차례를
  기다리는 알림은 20개까지(넘는 것은 "N more" 알림에 센다)다. 처음 넣은 뒤 15분 안에 보내지 못한 알림은 버린다(`dropped: not
  sent in time` — 살아난 대상에 묵은 알림을 몰아 보내지 않게). 같은 경보의 RESOLVED를 받으면 다시 하기를 기다리는 그 대상의
  FIRING은 버린다(`dropped: the alert was resolved before the retry`). 꺼진 대상(`--disable`)은 조용히 건너뛴다.
- **보낸 기록.** 보낸 노드의 `{data_dir}/alerts/history.log`(JSON Lines, 4 MiB에서 `history.log.1`로 한 번 돌림)에 마지막 결과만
  남는다(성공, 또는 다시 하기를 다 쓴 실패 — `(after N attempts)`).

```bash
orbivisorctl alert list                 # 활성 경보(firing 먼저, 심각도 높은 것 먼저)
# STATE     SEVERITY  RULE     SUBJECT       VALUE  THRESHOLD  SINCE
# firing    critical  cpu-hot  node/node1    97.26  90         2026-11-18T06:00:00Z
# clearing  warning   web-rss  vm/web@node2  -      -          2026-11-18T05:40:00Z
orbivisorctl alert history --since 1h   # 보낸 알림(새 것부터, 기본 지난 24시간, --until, --limit 1~5000 기본 200)
# TIME                  NODE   STATE     RULE     SUBJECT  TARGET    RESULT
# 2026-11-18T06:00:05Z  node1  firing    cpu-hot  node1    ops-mail  ok
```

- `STATE`의 `clearing`은 조건이 풀려 60초 해제 대기 중인 것이다. 노드 대상은 노드 이름, 그 밖은 `종류/이름@노드`로 보인다.
- **API.** `GET /api/v1/alerts`는 Raft의 리더 경보와, 모든 노드에 노드 사이 RPC로 물은 노드 경보(32개씩, 5초)를 합친다
  (`{"alerts":[…],"unreachable","unsupported","overflowing"?}`). 답하지 않는 노드의 노드 경보는 보이지 않지만 그 노드의
  `node-offline` 경보가 대신 보인다. `GET /api/v1/alerts/history?since=&until=&limit=`(유닉스 ms나 RFC 3339)은 노드마다의
  기록을 시각 순으로 합친다(`truncated`면 CLI가 `note: more records match …`). 둘 다 노드 문제로 실패하지 않는다.
  `/watch?kinds=alert-rule`로 규칙(리더 경보 포함) 변경을 받는다. 알림 대상은 watch할 수 없다.

- **SDN 경보 묶음.** `alert rule add-sdn-defaults --target T`(API `POST /api/v1/alert-rules/sdn-defaults {"targets": [...]}` → `{created,
  existing}`, 웹 SDN 보기의 "SDN 경보 활성화")가 `sdn-quorum-lost` critical 0초, `sdn-central-down`·`sdn-chassis-down` warning 60초,
  `sdn-gateway-unavailable` critical 30초, `sdn-gateway-failover` info, `sdn-sync-failed` warning 120초, `sdn-physnet-not-ready` warning 60초,
  `sdn-lb-member-down` warning 30초, `sdn-lb-no-members` critical 30초, `sdn-lb-autoscale-max` warning 0초(뒤의 둘은 모든 노드가
  기능 `lb-metrics`를 알 때만), `sdn-lb-certificate-expiring` warning 0초(모든 노드가 `lb-tls`를 알 때만), `sdn-lb-server-errors` warning 60초(모든 노드가 `lb-proxy`를 알 때만)를 만든다. 같은 이름이 있으면 건드리지 않으므로 다시 불러도 된다. SDN 자동 관리(계획 92)면 SDN이 준비된 뒤
  리더가 같은 규칙을 대상 없이 한 번 깐다(지운 것은 다시 깔지 않음). 모든 노드가 기능 `sdn-services`를
  알아야 SDN 조건을 쓸 수 있다(409 `cluster_upgrading`).

### 경보 무음

정한 시간 동안 맞는 경보의 **알림만** 보내지 않는다(계획 111-2 — Alertmanager의 silence, vSphere의 "경보 동작 끄기"). 평가는
그대로이고 경보는 화면·`alert list`에 보이며 `silenced_by`(무음 이름)가 붙는다. 유지보수 모드(노드의 평가를 끔)와 달리 규칙·대상을
골라 막고, 끝나는 때가 있어 잊고 둬도 풀린다.

```bash
orbivisorctl alert silence add kernel-0112 --for 2h --comment "svc01 kernel update" --node svc01
orbivisorctl alert silence add noisy-cpu --for 1d --comment "batch job" --rule cpu-hot --kind vm --subject etl-1
orbivisorctl alert silence add weekend --for 2d --start-in 12h --comment "DC power work"
orbivisorctl alert silence list          # NAME STATE(active·pending·ended) STARTS ENDS MATCH BY COMMENT
orbivisorctl alert silence end kernel-0112
```

- **맞춤.** `rules`(규칙 이름)·`subject_kind`(`node`·`vm`·`pool` …)·`subjects`(대상 이름, 포트·부품 경보는 `노드/포트`도)·`nodes`(그 일이
  난 노드 — 노드를 모르는 클러스터 경보는 노드를 고른 무음에 맞지 않음). 빈 칸은 모두다. 길이는 30일까지, 까닭(`comment`, 512자)은
  반드시 적는다.
- **보내기.** 켜진 무음에 맞는 첫 울림·반복·해제·이벤트 알림은 보내지 않는다. 울림의 첫 알림을 삼켰으면 그 경보의 해제도 보내지
  않고(알린 적이 없다), 무음이 끝났을 때 **아직 울리면 다음 평가(5초)에서 곧바로 한 번 알린다**. 삼킨 것은 각 노드의 메모리에만
  있다 — 그 사이 orbivisord를 다시 켜거나 리더가 바뀌면 다음 반복 알림(`repeat_secs`)까지 기다린다.
- **끝내기.** `alert silence end`(API `DELETE /alert-silences/{key}`)는 켜진 무음을 지금 끝내고(목록에 남음), 아직 시작하지 않았거나
  이미 끝난 무음은 지운다. 끝난 무음은 7일 뒤 리더 청소가 지운다.
- **API.** `GET/POST /api/v1/alert-silences`, `GET/DELETE /api/v1/alert-silences/{key}`. 읽기는 `alert.read`, 만들기·끝내기는
  `alert.manage`(경보 규칙과 같음), 감사에 남는다. `/watch?kinds=alert-silence`. 모든 노드가 기능 `alert-silence`를 알아야 만든다(옛 노드는
  무음을 모른 채 알림을 보낸다 — **409** `cluster_upgrading`).
- **웹.** 경보 › 무음 탭(켜짐·예정·끝남, 끝내기, 새 무음), 활성 경보 줄의 "무음…"(그 규칙·대상, 1시간·4시간·1일·직접), 무음인 경보의
  무음 칩(누르면 무음 탭).

### 링크 경보

랜 포트·본딩 장애를 그 포트 이름과 영향으로 알린다(계획 75). 입력은 노드 상태의 인터페이스 목록(노드가 30초마다 `ip`·sysfs로 씀 —
[네트워크](network.md#물리-네트워크-포트본딩lldp))이고 **리더**가 다른 리더 경보처럼 평가한다(상태는 규칙의 `status.active`).

- **`node_link_down {ports?, role}`.** 링크가 끊긴 포트(carrier 없음, operstate `down`·`lowerlayerdown`·`notpresent`)마다 경보 하나다(경보
  키에 포트가 들어가 포트마다 따로). 이더넷, dummy 같은 그 밖의 장치, 아래 장치가 살아 있는 VLAN, 네트워크가 실리는데 관리자가 내린
  브리지(`ip link set vmbr0 down` — 네트워크가 없는 브리지는 내려도 장애가 아님), 그리고 **노드가 기억하는 포트**(아래)의 주소 잃음·사라짐을
  센다. 기본(글롭 없음)은 본딩 구성 포트를 따로 세지 않는다: 본딩이 아직 흐르면 이중화만 잃은 것이라 `bond_degraded`가 맡고, 본딩이 통째로
  끊기면 본딩 이름(`bond0`)으로 하나다. `ports`(글롭)를 주면 이름이 맞는 포트만 보되 본딩 구성 포트도 본다 — `eno*` 규칙은 본딩이 끊기면
  `eno1`·`eno2`마다 낸다(본딩 이름 `bond0`은 글롭에 맞을 때만). `role`이 `uplink`(기본)면 쓰이는 포트만 본다 — 브리지·본딩·underlay 아래의
  포트와 전역 주소를 가진 물리 포트(스토리지·복제·관리·클러스터 링크망, 본딩 없이 주소만 가진 `ens1f0` 같은 것)와 그 아래. 쓰지 않는(묶이지
  않고 주소도 없는) 포트는 `any`에서만 본다. `any`도 어디에도 묶이지 않은 가상 장치(`ovs-system`·`br-int` — 늘 down)는 보지 않는다.
  `ports`는 `*`·`?` 글롭(예: `eno*`, 1~64자, 공백·`/`·`:` 없음)이고 비우면 모든 포트다.
- **노드가 기억하는 포트.** 장애 순간 NetworkManager·networkd가 carrier를 잃은 장치의 주소를 떼거나(정적 IP도 `ignore-carrier`가 없으면)
  netdev가 사라지면(PCIe 장애·드라이버 unbind·핫플러그) 역할이 바뀌어 감시 밖으로 빠질 수 있다. 그래서 노드가 역할이 업링크·underlay·
  주소를 가진 포트였던 것을 이름으로 기억하고(노드 상태 `known_ports` — 다시 시작해도 남음), 그 포트가 주소를 잃으면(다른 인터페이스로
  옮겨 가지 않았으면 링크가 살아 있어도) 끊김, 목록에서 사라지면 `missing`(끊김)으로 본다. 본딩 밖 브리지 업링크가 사라지면 그 브리지도
  끊김이다. 경보는 30초 안에 사라져도 pending에서 firing으로 이어진다. 잊는 때: 포트가 다시 나타나 감시 밖 역할이 되면(관리자가 다시 구성),
  본딩에 새 이름의 구성 포트가 들어오면(그 본딩의 사라진 구성 포트), 그리고 **NIC를 교체·뺐거나 주소를 일부러 지웠으면 잊기**:
  `orbivisorctl node forget-ports svc01 eno2`(API `POST /api/v1/nodes/{key}/forget-ports {"ports":["eno2"]}`, admin, 감사에 남음, 웹 홈·지도
  포트 카드의 사라진 포트 "기록 삭제"). 잊으면 그 포트의 경보는 60초 뒤 해제된다. 지금 쓰는 포트는 다음 수집이 다시 기억한다.
- **`bond_degraded`.** 본딩마다 하나 — 구성 포트 일부가 끊기거나 노드에서 사라지거나(기억한 구성 포트가 `missing`) LACP·속도가 어긋나
  이중화를 잃었고 아직 흐름. 본딩이 통째로 끊기면 새로 내지 않고(`node_link_down`이 본딩 이름으로 critical을 새로 냄) 이미 울린 경보는
  **풀지 않고** 그대로 둔다(문구가 `bond0 down on svc01 (eno1 down, eno2 down) — …`로 바뀜 — 장애가 커질 때 "해소"가 가지 않게). 다시 저하로
  돌아오면 `node_link_down`만 풀린다.
- **문구.** 대상은 `node/svc01/eno1`(CLI `alert list`의 SUBJECT, 알림의 이름 `svc01/eno1`), 메시지는 물리 관계로 셈한 영향이다:
  `eno1 down on svc01 — vmbr0, 3 networks, 12 VMs`, 사라진 포트는 `eno1 missing on svc01 — vmbr0, …`, 본딩 경보(대상이 본딩)는 본딩과 그
  구성 포트 상태 `bond0 degraded on svc01 (eno2 missing) — vmbr0, 3 networks, 12 VMs`. 주소만 가진 포트는 노드의 클러스터 링크 주소·API
  주소면 `ens1f0 down on svc01 — cluster link`(`cluster link`·`management`)이고, 그 밖의 주소(스토리지망 등)면 덧말 없이
  `ens1f0 down on svc01`이다. 영향 계산은 `GET /topology/physical`과 같은 함수다. 알림 본문에는 지도에서 그 포트로
  가는 경로 `Map: /cluster/map?focus=port:svc01/eno1`(웹훅 JSON은 `subject.map`)이 붙는다 — 앞에 웹 주소를 붙여 연다.
- **상태.** 지속 조건이라 `--for`·`--repeat`·해제가 있다. 다시 올라온 포트는 60초 뒤 해제다. 기억하는 포트가 사라지면 풀지 않고
  `missing`으로 그대로다(다시 나타나 살아 있거나 잊으면 풀림). 기억에도 목록에도 없는 이름(지운 본딩·VLAN 등)의 경보는 60초 뒤 해제다
  (`eno1.100 is no longer on svc01`). 오프라인·유지보수
  노드의 상태는 낡았거나 일부러 바꾸는 중이므로 그 노드의 링크 경보는 새로 내지도·풀지도·되풀이하지도 않는다(노드 꺼짐은 `node-offline`이
  알림). 노드 거르기(`nodes`)를 받는다.
- **링크 경보 켜기.** `alert rule add-link-defaults --target T`(여러 번 줄 수 있음, API `POST /api/v1/alert-rules/link-defaults
  {"targets": [...]}` → `{created, existing}`, 웹 홈의 "링크 경보 활성화")가 `node-link-down`(업링크 포트, critical, 30초)과
  `bond-degraded`(warning, 60초)를 만든다. SDN 묶음과 따로라 SDN을 쓰지 않는 클러스터에서도 쓴다. 같은 이름이 있으면 건드리지 않고
  만든 것·그대로 둔 것을 줄마다 알린다(`alert rule node-link-down created`, `alert rule bond-degraded already exists; kept`). 만든 뒤로는
  보통 규칙이다.
- **다른 규칙.** 포트 글롭·`role: any`는 웹 규칙 폼(조건 "LAN 포트 링크 끊김" — 볼 포트·포트 이름 칸)이나 API로 만든다:
  `POST /alert-rules {"name":"storage-nic","spec":{"condition":{"kind":"node_link_down","ports":"ens1f*","role":"any"},"for_secs":10,
  "severity":"critical","targets":["phone"]}}`. CLI `--condition`은 링크 조건을 받지 않는다.
- 모든 노드가 기능 `link-alerts`를 알아야 링크 조건 규칙을 만들고 묶음을 쓴다(아니면 **409** `cluster_upgrading`).

### 웹

- **경보**(개요 › 경보 화면 `/alerts`, 홈 경보 위젯이나 종 서랍의 "모든 경보 보기"): **활성** 탭(심각도·대상·단계
  울림/대기/해제 중·값과 문턱·시작 시각, 답하지 않은·옛 노드 안내), **규칙** 탭(누구나 읽음, admin만 만들기·고치기·지우기 —
  조건 종류에 따라 칸이 바뀌는 폼, 조건 고르기에 SDN 묶음과 링크 조건(볼 포트 업링크·underlay만 | 모든 랜 포트, 포트 이름 글롭) — 노드 거르기는 대상이 노드인 SDN 조건에만, 게이트웨이 넘김은 지속 시간 없는 이벤트 — 여러 조건은 "조건 추가"의 규칙 빌더, [웹 화면](web-ui.md#규칙-빌더ha-검사-편집기하드웨어-화면)), **보낸 알림** 탭(지난 24시간·7일, 500개까지). 경보는 화면 알림으로 띄우지 않고 머리줄 종의 숫자와 서랍에 보인다([웹 화면 둘러보기](web-ui.md#알림-센터)).
- **알림 수신처**(관리 › 알림 보낼 곳 `/settings/notifications`, admin — 규칙 탭의 링크로도 간다): SMTP·webhook 폼, 시험 보내기.
  저장된 비밀은 비워 두면 지키고 "지우기"로 지운다. 서버·포트·사용자·TLS나 URL·CA를 바꾸면서 비밀을 다시 넣지 않으면
  폼이 먼저 막는다.

### 권한·감사·오류

- **권한.** 규칙과 활성 경보·보낸 기록은 누구나(viewer 포함) 읽고 admin만 쓴다. 다만 보낸 기록의 대상 이름(`target`)과 오류
  문구(`error`)는 admin에게만 보인다. 알림 대상은 읽기·쓰기·시험 보내기 모두 admin만이다(사용자·인증 영역과 같은 계정 종류 —
  viewer·operator는 `/notification-targets*`에 **403**).
- **감사.** `alert-rule create|update|delete NAME`, `notification-target create|update|delete|test NAME`.
- **오류.** **400** `invalid_request`(규칙·대상 검증, 없는 대상을 쓰는 규칙, 비밀을 다시 줘야 함, 이름 바꾸기, 모르는 칸,
  잘못된 `since`·`until`·`limit`), **403** `forbidden`, **404** `not_found`, **409** `cluster_upgrading`(`notifications`를
  모르는 노드), **409** `in_use`(규칙이 쓰는 대상 지우기 — 규칙 이름), **409** `busy`(대상이 계속 바뀜), **412**
  `revision_mismatch`(`If-Match`가 낡음 — CLI `rule set`은 세 번까지 다시 읽어 한다), **429** `preview_rate_limited`(지금 평가는
  사용자마다 5초에 한 번), **409** `cluster_upgrading`(트리는 `rule-builder`, 하드웨어 조건은 `hardware-health`를 모르는 노드).

### 한계

- 경보 묶기·억제(노드 경보가 그 노드 VM의 경보를 가림), 근무 일정, 개별 경보 확인(ack)·잠시 끄기(silence)는 없다. 잠시
  끄려면 규칙을 `--disable`하거나 노드를 유지보수로 둔다.
- SNMP 트랩, SMS, 스크립트 실행 대상은 없다. 메일 본문은 일반 텍스트다.
- 노드 경보 상태는 쓰기 직후·보내기 전에 orbivisord가 죽으면 그 알림 하나를 보내지 못할 수 있다(다시 보내지 않는 쪽을
  골랐다). 꺼진 노드의 노드 경보는 그 노드가 돌아와야 해제되고, 그동안은 `node-offline` 경보로만 보인다.
- 업그레이드 중 옛 노드의 지표 경보는 없다(그 노드는 평가하지 않는다).
- 여러 조건 규칙(계획 82): 대상 사이 셈("노드 두 대 이상이 …")·지난 기록으로 미리 돌려 보기(백테스트)·자유 산술 식·규칙 사이 참조는 없다. 노드 잎과
  리더 잎은 한 규칙에 섞지 못한다(둘로 나눔). 잎 타이머는 메모리라 다시 시작·리더 교체 뒤 지속 시간을 처음부터 잰다. 지금 평가는 지속 시간을
  따지지 않고, 리더 자리 규칙은 받은 API의 Raft 사본으로 셈한다(리더 메모리에만 있는 SDN 관찰은 리더가 아니면 모름).

## Prometheus

노드마다 `GET /api/v1/metrics`가 Prometheus 텍스트 형식(0.0.4)으로 **그 노드의** 지표를 내보낸다. 클러스터 값은 모든
노드가 같은 것을 낸다. Prometheus는 **모든 노드를 따로** 긁는다. 설정 `prometheus.enabled`가 꺼져 있으면(기본) **404**
`not_found`다. 켜고 끄기는 모든 노드가 기능 `metrics-history`를 알려야 한다(아니면 **409** `cluster_upgrading`).

```bash
orbivisorctl prometheus enable      # PATCH /settings {"prometheus":{"enabled":true}} — 감사 settings prometheus on
# prometheus: enabled
# scrape: https://10.0.0.11:8006/api/v1/metrics (bearer token of a viewer or higher)
orbivisorctl prometheus show        # 켜졌는지(on·off는 enable·disable의 별칭)
orbivisorctl prometheus disable
```

- **인증.** API 토큰(`Authorization: Bearer opl_…`)이나 세션이다. 노드 읽기와 VM 읽기 권한이 있어야 하므로 **viewer 역할의
  토큰**이면 된다(따로 읽기 전용 토큰 종류는 없다 — 폐기·감사도 보통 토큰과 같다). 순서는 401(인증 없음) → 403(권한) →
  404(꺼짐)이다. 응답은 노드마다 5초 동안 다시 쓴다.
- **값.** 모두 gauge이고 노드 메모리의 마지막 5초 점(15초보다 오래되면 그 줄을 뺌)이다. 누적 카운터가 아니라 비율이므로
  `rate()`를 씌우지 않는다. 읽지 못한 값의 줄은 빼고, 줄이 하나도 없는 이름은 HELP·TYPE도 쓰지 않는다.

| 이름 | 레이블 | 값 |
|---|---|---|
| `orbivisor_node_cpu_usage_ratio` | `node` | 0~1(모든 코어 합) |
| `orbivisor_node_memory_used_bytes`, `_memory_total_bytes` | `node` | 바이트 |
| `orbivisor_node_disk_read_bytes_per_second`, `_disk_write_bytes_per_second` | `node` | 바이트/초 |
| `orbivisor_node_network_receive_bytes_per_second`, `_network_transmit_bytes_per_second` | `node` | 바이트/초 |
| `orbivisor_node_fs_used_bytes`, `_fs_total_bytes` | `node` | `data_dir`의 파일 시스템 |
| `orbivisor_vm_info` | `vm_id`, `vm`(이름), `node` | 1(이 노드에서 도는 VM마다) |
| `orbivisor_vm_cpu_usage_ratio` | `vm_id` | 1 = 모든 vCPU가 바쁨(조금 넘을 수 있다) |
| `orbivisor_vm_memory_rss_bytes` | `vm_id` | QEMU RSS |
| `orbivisor_vm_disk_read_bytes_per_second`, `_disk_write_bytes_per_second`, `_disk_read_ops_per_second`, `_disk_write_ops_per_second` | `vm_id` | |
| `orbivisor_vm_network_receive_bytes_per_second`, `_network_transmit_bytes_per_second` | `vm_id` | 게스트 기준 |
| `orbivisor_pool_used_bytes`, `orbivisor_pool_total_bytes` | `pool`(이름) | 이 노드에서 준비된 풀(Raft 값, 1 GiB 단위로 갱신) |
| `orbivisor_cluster_nodes` | `state` = `online`·`offline`·`maintenance` | 노드 수(유지보수가 먼저, 서로 겹치지 않음) |
| `orbivisor_cluster_vms` | `phase` = `stopped`·`starting`·`running`·`stopping`·`failed`·`migrating` | VM 수(0도 냄) |
| `orbivisor_cluster_leader_present` | | 1이면 정족수가 있음 |
| `orbivisor_node_is_raft_leader` | `node` | 1이면 이 노드가 리더 |
| `orbivisor_alerts_firing` | `severity` = `info`·`warning`·`critical` | 이 노드의 firing 노드 경보 + (리더면) 리더 경보 |

- **카디널리티.** 레이블은 `node`·`vm_id`·`pool`·`state`·`phase`·`severity`뿐이다. VM 이름은 `orbivisor_vm_info`에만 있어 이름을
  바꿔도 시리즈가 끊기지 않는다. Task id·사용자·디스크 장치는 레이블로 쓰지 않는다. 위트니스는 클러스터 값과
  `orbivisor_node_is_raft_leader`만 내보낸다.
- **GPU(계획 94).** GPU가 있는 노드는 `orbivisor_gpu_*`(레이블 `gpu` = PCI 주소)·`orbivisor_vm_gpu_*`를, 리더는 `orbivisor_gpu_pool_*`를 더 낸다.
  `orbivisor_gpu_ecc_errors_total`·`orbivisor_gpu_xid_errors_total`은 gauge가 아니라 counter다. DCGM 필드 대응표는 [GPU](gpu.md#prometheus와-dcgm).
- **FC 포트(계획 189).** FC HBA가 있는 노드는 포트마다(레이블 `node`·`wwpn`) `orbivisor_node_fc_port_up`(gauge, 1이면 링크가 있음)과 counter
  `orbivisor_node_fc_link_failures_total`·`orbivisor_node_fc_crc_errors_total`·`orbivisor_node_fc_signal_losses_total`을 더 낸다. CRC 오류나 신호 없음이
  늘면 케이블·SFP를 먼저 본다. 드라이버가 세지 않는 값은 줄이 없다.

**Prometheus 설정 예.** viewer 사용자의 토큰과 클러스터 CA를 Prometheus 서버에 둔다(웹 설정의 "Prometheus" 칸에도 이 노드의
주소로 채운 예와 복사 단추가 있다):

```bash
orbivisorctl user create prometheus --role viewer
# 그 사용자로 로그인해 토큰을 만든다(웹: 그 사용자로 API 토큰 화면). 토큰은 다시 볼 수 없다.
orbivisorctl token create prometheus > /etc/prometheus/orbivisor.token
curl -k https://10.0.0.11:8006/api/v1/cluster/ca -o /etc/prometheus/orbivisor-ca.pem   # 지문을 cluster status와 비교한다
```

```yaml
scrape_configs:
  - job_name: orbivisor
    scheme: https
    metrics_path: /api/v1/metrics
    authorization:
      credentials_file: /etc/prometheus/orbivisor.token
    tls_config:
      ca_file: /etc/prometheus/orbivisor-ca.pem
    static_configs:
      - targets: ["10.0.0.11:8006", "10.0.0.12:8006", "10.0.0.13:8006"]   # 모든 노드(VIP 하나가 아님)
```

VIP나 프록시 하나만 긁으면 그 순간 그 주소가 가리키는 노드의 값만 모인다.

**Grafana 쿼리 예.**

```promql
100 * orbivisor_node_cpu_usage_ratio                                          # 노드 CPU %
orbivisor_node_memory_used_bytes / orbivisor_node_memory_total_bytes          # 노드 메모리 사용률
100 * orbivisor_vm_cpu_usage_ratio * on(vm_id) group_left(vm, node) orbivisor_vm_info   # VM CPU %, VM 이름·노드를 붙여
topk(10, orbivisor_vm_memory_rss_bytes * on(vm_id) group_left(vm) orbivisor_vm_info)
max without(instance) (orbivisor_cluster_nodes)                               # 클러스터 값은 노드마다 같으므로 하나로
max by(pool) (orbivisor_pool_used_bytes) / max by(pool) (orbivisor_pool_total_bytes)   # 공유 풀(노드마다 같은 값)
sum by(severity) (orbivisor_alerts_firing)                                    # 클러스터의 firing 경보
```

- Prometheus 쪽에서 오래 둘 지표와 자기 경보(Alertmanager)를 쓰려면 이 끝점을, 클러스터 안에서 바로 보려면 위 기록·알림을
  쓴다. 둘은 같은 측정 값이다.
- **한계.** 누적 카운터·OpenMetrics·원격 쓰기는 없다(값은 마지막 5초 비율). 지표를 밀어 보내기(Graphite·InfluxDB)와 내장
  Grafana는 없다. 노드마다 따로 긁어야 하고(서비스 찾기 없음 — 노드를 더하면 `targets`에 더한다), 클러스터 값은 노드 수만큼
  중복이다.
