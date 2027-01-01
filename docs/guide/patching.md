# 패치와 업그레이드

운영 중인 클러스터에서 보안 패치(CVE)를 어떻게 올리는지, 무엇을 올리면 VM이 멈추는지, 업그레이드 전에 무엇을 남기고
잘못되면 어떻게 되돌리는지 적는다(계획 143). 노드 비우기와 클러스터 업그레이드 명령 자체는 [클러스터 › 노드 유지보수와 비우기](cluster.md#노드-유지보수와-비우기)·
[클러스터 업그레이드](cluster.md#클러스터-업그레이드)에, 상태 백업 설정은 [백업 › 클러스터 상태 백업](backup.md#클러스터-상태-백업)에 있다.

- [구성 요소별로 무엇이 멈추나](#구성-요소별로-무엇이-멈추나)
- [알려진 취약점 보기](#알려진-취약점-보기)
- [OS 보안 패치(호스트와 게스트)](#os-보안-패치호스트와-게스트-계획-199-기능-os-patching)
- [업그레이드 전에](#업그레이드-전에)
- [롤링 업그레이드 순서](#롤링-업그레이드-순서)
- [업데이트 파일로 올리기](#업데이트-파일로-올리기)
- [QEMU 올리기](#qemu-올리기)
- [되돌리기](#되돌리기)
- [redb 판이 바뀔 때](#redb-판이-바뀔-때)
- [스키마 판 규칙](#스키마-판-규칙)
- [상태 백업에서 클러스터 되살리기](#상태-백업에서-클러스터-되살리기)

## 구성 요소별로 무엇이 멈추나

| 구성 요소 | 올리는 길 | 도는 VM | 노드 비우기 |
| --- | --- | --- | --- |
| orbivisord(Rust 의존성·redb 포함) | 패키지(apt·rpm) 또는 바이너리 → `systemctl restart orbivisord` | 그대로 돈다(`KillMode=process` — 다시 뜬 데몬이 QEMU에 다시 붙는다) | 필요 없음(HA VM이 있으면 watchdog 때문에 비우기를 권함) |
| QEMU | 패키지 또는 `/opt/qemu` 손 빌드 | 옛 QEMU 프로세스 그대로 — 패치는 VM이 새로 켜지거나 새 QEMU가 도는 노드로 옮겨질 때 든다 | 필요(아래 [QEMU 올리기](#qemu-올리기)) |
| 커널 | OS 패키지 → 재부팅 | 재부팅이면 멈춘다 | 필요 |
| OVN·OVS | OS 패키지 → 서비스 다시 시작 | 다시 시작하는 동안 그 노드 VM의 네트워크가 잠깐 끊길 수 있다 | 권함 |
| swtpm | OS 패키지 | vTPM VM은 다시 켜거나 옮길 때 새 판 | 필요(vTPM VM만) |
| 웹 UI | orbivisord와 함께 | 영향 없음 | — |

클러스터 업그레이드(`orbivisorctl cluster upgrade`)는 위 표의 "노드 비우기 → 패키지 → 다시 켜기(데몬 또는 재부팅) → 확인 → 되돌리기"를 노드마다
차례로 한다. 다시 켜기 `auto`는 커널 패키지가 바뀌었으면 재부팅, 아니면 데몬만이다.

## 알려진 취약점 보기

노드는 구성 요소 판(`qemu`·`kernel`·`ovs`·`ovn`·`swtpm`·`redb`·`orbivisord`)을 켤 때와 하루 한 번 알린다 — 노드 개요의 "구성 요소" 카드,
`orbivisorctl node get <노드>`. 릴리스와 함께 나오는 서명된 권고 파일(`advisories.json` + `advisories.json.sig`)을 가져오면 리더가 노드 판과 견준다.

```bash
orbivisorctl advisories import advisories.json advisories.json.sig   # 서명이 맞지 않으면 버린다(1 MiB·5000개 상한), 지금 것보다 옛 파일은 409
orbivisorctl advisories list                                         # 가져온 때·항목 수·이 노드에 확인 키가 있는지
orbivisorctl advisories findings                                     # 노드·구성 요소·지금 판·고친 판·CVE·심각도
```

웹은 **보안 패치**의 **구성 요소** 탭(노드별 줄, 권고 파일 올리기). 높음 이상이 걸리면 노드마다 경보 `security_advisory`가 한 건 뜬다.
권고는 인터넷에서 저절로 받지 않는다(망 분리 사이트) — 업데이트와 같은 길로 파일을 받아 가져온다. 서명 확인 키는 빌드에 박힌 릴리스 키이고,
설정 `[security] advisory_public_key = "<16진 32바이트>"`가 있으면 그것을 쓴다(개발·시험 빌드). 둘 다 없으면 가져오기를 거절한다.
파일 꼴은 `{"generated_at": "<RFC 3339>", "items": [{"id", "component", "affected", "fixed", "severity", "summary"}…]}`이고, 서명은
`orbivisor-advisories-v1\n` ‖ 파일 바이트의 Ed25519 서명이다(같은 릴리스 키가 도구 ISO의 `SHA256SUMS`에도 서명하므로 앞 글로 쓰임을 가른다).
지금 둔 파일보다 `generated_at`이 이른 파일은 서명이 맞아도 **409** `advisories_older`로 거절한다 — 옛 서명 파일로 새 권고를 덮어 숨기지 못한다.
권고 파일을 만드는 쪽은 `scripts/advisories-sign.sh`로 서명한다. 커널·OS 패키지 전체의 취약점은 아래 [OS 보안 패치](#os-보안-패치호스트와-게스트-계획-199-기능-os-patching)로 본다.

개발 쪽은 `scripts/test-all.sh`의 `deny` 단계(cargo-deny, RustSec)와 `web` 단계(`pnpm audit --prod`)가 의존성의 알려진 취약점을 잡는다.

## OS 보안 패치(호스트와 게스트, 계획 199, 기능 `os-patching`)

웹 **보안 점검·패치 › 보안 패치**(`/patches`, 관리자만)나 `orbivisorctl patch …`로 노드(호스트 OS)와 VM(게스트 OS)의 보안 업데이트를 찾고 설치한다. dnf(Rocky·Alma·RHEL·
Oracle)와 apt(Debian·Ubuntu)를 쓰는 Linux만 된다. dnf5를 쓰는 Fedora는 공지의 꼴이 달라 아직 지원하지 않는다("확인 실패"로 보인다). Windows 게스트는 Windows Update나 WSUS로 패치한다.

### 확인

노드는 켠 뒤 몇 분 안에, 그 뒤로 하루 한 번 배포판의 보안 공지를 설치된 패키지와 비교한다. 게스트는 켜져 있고 Orbivisor 게스트 에이전트가 있으면 리더가
차례로 확인한다. 화면은 심각도별 수, 공지(CVE, 패키지 → 수정된 버전), 재부팅 필요를 보인다. 확인하지 못하면 그 까닭과 할 일이 상태 아래에 나온다. apt는
심각도를 알려 주지 않으므로 "보안 업데이트 N"으로 센다.

**공지 보기**는 공지를 펼쳐 취약점(CVE)마다 위치(커널의 어느 기능인지, 어느 패키지인지), 문제, 피해, 공지 원문을 보인다. 피해가 큰 것부터 나오고, CVE 번호·
패키지·설명으로 찾을 수 있다. 원문은 배포판 공지에 적힌 한 줄이라 인터넷이 없어도 보인다(패치 파일에도 들어 있다). 위치와 문제는 그 원문의 낱말로
분류한 것이고, 분류할 수 없으면 그렇다고 적는다. 공지에 피해가 적혀 있지 않으면 그 종류에서 흔한 피해를 보이고 어림한 것임을 적는다. NVD와 Red Hat 링크는
화면을 보는 PC가 인터넷에 연결되어 있을 때만 열린다.

설명은 크기 때문에 클러스터의 상태에 저장하지 않고 확인한 노드가 가지고 있다(`GET /nodes/{key}/os-patches`, `GET /vms/{key}/os-patches`의 `flaws`). 노드를
다시 시작한 직후처럼 설명이 없으면 CVE 번호만 나오고, **지금 확인**을 선택하면 다시 보인다. apt는 CVE와 설명을 주지 않는다.

```bash
orbivisorctl patch status                 # 요약과 다음에 할 일
orbivisorctl patch nodes svc01            # 노드 하나의 공지 목록과 CVE별 설명
orbivisorctl patch nodes svc01 | grep CVE-2025-21737
orbivisorctl patch vms                    # 게스트
orbivisorctl patch check --node svc01     # 지금 다시 확인(--vm web-1 [--source <ISO>])
```

경보 조건 `os_security_updates`("노드에 설치할 보안 패치 있음")로 규칙을 만들면 심각·중요 공지(심각도를 모르는 apt는 모든 보안 업데이트)가 남은 노드와,
설치했지만 재부팅하지 않아 옛 커널이 도는 노드를 알린다.
기본 규칙은 없다.

**인터넷이 없는 환경의 "지금 확인"**은 고른 원본만 본다.

- 노드: 패치 파일을 원본으로 고르면 그 파일로만 확인하고 밖으로 접속하지 않는다. 사내 미러를 쓰면 노드의 저장소 설정을 따른다. 둘 다 없으면 "확인 실패"와
  패치 파일 안내가 나온다 — 이름을 찾지 못하면 바로, 방화벽이 답 없이 버리면 2~6분 뒤다.
- 게스트: 지난번에 패치 파일로 확인했으면 그 파일로 다시 확인한다. 저장소나 다른 파일로 바꾸려면 **원본을 선택해 확인**을 쓴다. 저장소에 닿지 못한 게스트는 하루 한
  번만 다시 시도한다.
- 패치 파일의 공지는 만든 날까지의 것이다. 만든 지 30일이 지난 파일로 확인해 남은 공지가 없으면 "최신" 대신 **패치 파일 오래됨**으로 보이고,
  보안 점검의 "업데이트 설치" 항목은 모름이 된다(`orbivisorctl patch nodes`는 `unknown (old patch file)`).

### 노드 패치(멈추지 않고)

롤링 업그레이드의 패키지 단계 `os`다: 노드마다 비우기(유지보수 모드) → 패치 → 필요하면 재부팅 → 확인 → VM 되돌리기. 확인에 실패하면 그 노드에서 멈추고 다음
노드로 가지 않는다. **노드 패치**를 누르면 시작하기 전에 멈추는 VM의 이름과 까닭이 나온다.

- 라이브 마이그레이션할 수 있는 VM은 멈추지 않는다. 로컬 디스크·장치를 쓰는 VM은 그 노드가 재부팅되는 동안 멈춘다(콜드 마이그레이션이나 노드에서 일시 중지를 고른다).
- 재부팅은 커널·glibc처럼 필요한 패키지가 바뀌었을 때만 한다(`dnf needs-restarting -r`, `/run/reboot-required`). 재부팅한 뒤 새 커널로 켜졌는지도 본다.
- 투표 노드가 2대뿐이면 재부팅하는 동안 과반이 없으므로 "투표 노드가 3대 미만이어도 진행"을 직접 골라야 한다. 위트니스를 두면 필요 없다.
- `orbivisor*` 패키지는 빼고 설치한다(제품은 [업데이트 파일](#업데이트-파일로-올리기)로 올린다).
- 예약하면 그 시각에 사전 점검을 다시 하고, 막히면 시작하지 않고 까닭을 남긴다(90일까지). 예약한 뒤에 옮길 수 없게 되어 새로 멈추는 VM이 생겨도
  시작하지 않는다.
- Debian·Ubuntu 노드의 재부팅 여부는 `/run/reboot-required`로 안다. libc6만 바뀌면 이 표시가 없을 수 있으므로, 그때는 `--restart reboot`를 준다.

```bash
orbivisorctl cluster upgrade start --packages os                              # 보안 업데이트만
orbivisorctl cluster upgrade start --packages os --scope all --at 2027-01-09T02:00:00+09:00
```

### 게스트 패치

VM마다 스냅샷 → 설치 → 다시 확인 → 재부팅(고르고 필요할 때)을 한다. 하나가 실패하면 남은 VM은 시작하지 않는다. 같은 로드 밸런서의 VM은 동시에 패치하지 않는다.

- 실패한 VM의 스냅샷은 남긴다. 저절로 되돌리지 않는다(그 사이의 자료를 잃는다) — VM의 스냅샷 탭에서 되돌린다. 성공하면 고른 날(기본 7일) 뒤에 지운다.
- raw 디스크처럼 스냅샷을 만들 수 없는 VM은 "생성하지 않음"을 골라야 한다.
- 재부팅을 고르지 않으면 커널 패치는 다음 재부팅 때 적용된다(그때까지 "재부팅 필요"로 보인다).
- 설치하는 동안 그 VM의 디스크·전원·위치를 바꾸는 요청은 409 `vm_busy`다(스냅샷과 백업 Task는 패치가 끝난 뒤 시작한다). 이중화(FT)를 켠 VM은 먼저 꺼야
  한다. 같은 로드 밸런서의 다른 VM을 패치하는 중이어도 409 `vm_busy`다.
- 스냅샷으로 되돌리면 지난 확인 결과를 지운다. 되돌린 디스크에는 패치가 없으므로 다시 확인한다(폐쇄망이면 패치 파일을 골라서).
- 스냅샷이 남아 있는 동안 로컬 디스크를 쓰는 VM은 라이브 마이그레이션할 수 없다. 이어서 노드를 패치할 계획이면 보관 기간을 짧게 하거나 스냅샷을 먼저 지운다.
- 설치하는 동안 노드의 orbivisord나 게스트의 에이전트가 다시 시작해도 게스트의 설치는 끝까지 돈다. Task는 실패로 끝나고, 게스트가 끝낸 뒤에 패치 디스크를
  뗀다. 다시 확인해서 남은 공지를 본다.
- 권한: 관리자만(루트 `cluster.admin`, 0.1.62) 확인하고 설치한다. 패치 파일은 볼 수 있는 저장소의 ISO만 고를 수 있다(볼 수 없으면 없는 것과 같은
  404). 게스트 관리자는 에이전트 정책으로 막을 수 있다
  ([게스트 도구](guest-tools.md#orbivisor-게스트-에이전트)).

```bash
orbivisorctl patch install web-1 web-2 --reboot                # 하나씩
orbivisorctl patch install db-1 --source orbivisor-patch-debian-13-x86-64-20261230
```

### 폐쇄망: 패치 파일

인터넷이 없는 환경에서 올리는 파일은 셋이고, 점검하는 것과 설치하는 것이 다르다. 클러스터 설정을 보는 보안 점검은 파일 없이 돈다.

| 파일 | 점검하는 것 | 설치하는 것 | 준비 | 올리는 곳 |
|---|---|---|---|---|
| OS 패치 파일 `orbivisor-patch-<OS>-<날짜>.iso` | 노드와 VM의 OS에 깔지 않은 보안 패치(CVE·심각도) | 노드와 VM의 OS 패키지 | 아래 순서로 직접 만든다(OS와 주 버전마다 하나) | 보안 패치 › **패치 파일 업로드** |
| 업데이트 파일 `orbivisor-<버전>.orbu` | 없음 | Orbivisor 데몬·웹 콘솔·명령줄 도구 | 릴리스와 함께 나온다 | [설정 › 업데이트](#업데이트-파일로-올리기) |
| 권고 파일 `advisories.json`·`advisories.json.sig` | 노드에서 도는 구성 요소(QEMU·커널·OVS·OVN 등)의 알려진 취약점 | 없음(점검만) | 릴리스와 함께 나온다 | 보안 패치 › 구성 요소 |

패치 파일은 필요한 패키지와 보안 공지를 담은 ISO 하나다. **ISO 저장소에 한 번만 올리면** 노드는 다른 노드에서 받아 읽기 전용으로 마운트하고, 게스트에는 읽기
전용 디스크로 잠깐 연결한다 — 게스트에 네트워크가 없어도 된다. 사내 미러(Satellite·Nexus 등)가 있으면 노드와 게스트의 저장소 설정을 미러로 바꾸면 되고
패치 파일은 필요 없다.

1. **스크립트 다운로드**: 보안 패치 › 패치 파일에서 OS마다 받는다(`orbivisorctl patch script --os rocky-10-x86_64 -O patch.sh`). 설치된 패키지의 이름만
   들어 있다. 목록에는 한 번이라도 확인한 OS가 나온다(인터넷이 없어 확인에 실패한 것도 된다).
2. **인터넷이 되는, 같은 OS의 PC·VM·컨테이너에서 실행**: `sudo sh orbivisor-patch-rocky-10-x86_64.sh` →
   `orbivisor-patch-rocky-10-x86_64-<날짜>.iso`. 주 버전과 CPU 아키텍처도 같아야 한다. 크기는 깔린 패키지 수에 따라
   수백 MB에서 1 GB 남짓이다(실험실에서 Rocky 10 노드와 게스트의 패키지로 1.1 GB, Debian 12는 171 MB). PC의 OS가 다르면 스크립트가 있는 폴더에서 컨테이너로 만든다:
   `podman run --rm -v "$PWD":/out:z -w /out docker.io/rockylinux/rockylinux:10 sh orbivisor-patch-rocky-10-x86_64.sh`.
3. **업로드**: 제목 줄의 **패치 파일 업로드**(`orbivisorctl iso upload orbivisor-patch-rocky-10-x86-64-20261230 --pool <저장소> --file <파일>`).
4. **올린 파일로 점검**: 노드는 **원본으로 사용**을 누르면 그 파일로 다시 확인한다(`orbivisorctl patch source <ISO>`, 되돌리기 `--repositories`).
   게스트는 행 메뉴의 **원본을 선택해 확인**으로 파일을 고른다.
5. **결과를 보고 패치**: 호스트 OS·게스트 OS 탭에서 공지와 심각도를 보고 **노드 패치**나 **VM 패치**를 누른다. 파일에는 만든 날까지의 공지만 있으므로 한 달에 한
   번 새로 만든다.

배포판의 설치 DVD(예: Rocky 10.x)도 원본으로 쓸 수 있지만 보안 공지가 없어 "모든 업데이트"만 된다.

패키지는 **배포판의 서명을 확인한 뒤에만** 설치하고, 패치 파일을 쓸 때는 노드와 게스트에 이미 설치된 배포판의 키만 믿는다. 저장소를 쓸 때 어느 키를 믿는지는 그 OS의
저장소 설정이 정한다(dnf의 `gpgkey=`, apt의 `signed-by=`) — apt 저장소에 `trusted=yes`를 적어 두었으면 서명을 확인하지 않으므로 지운다. 패치 파일의 공지 목록
자체는 서명되어 있지 않으므로, 바뀐 파일이 할 수 있는 일은 공지를 숨기거나 옛 목록을 보이는 것뿐이다. 파일은 믿는 PC에서 만들고, 화면의 "생성한 패치 파일 기준" 날짜가
오래되었으면 새로 만든다.

사내 미러는 보안 공지(dnf의 `updateinfo`)도 함께 동기화해야 한다. 공지가 없는 저장소는 "최신"이 아니라 "공지 정보 없음"으로 보인다.

## 업그레이드 전에

1. **상태 백업이 최근에 성공했는지.** 클러스터 업그레이드 사전 점검이 24시간 안에 성공한 상태 백업이 없으면 `state_backup` 주의를 낸다(막지는
   않음). `orbivisorctl state-backup run`으로 지금 하나 만든다. 복구 키가 클러스터 밖에 있는지 확인한다.
2. **업그레이드 전 사본은 저절로.** orbivisord는 켤 때 데이터 디렉터리의 `last-version`과 지금 판이 다르면 `cluster.redb`를 열기 전에
   `cluster.redb.before-upgrade-<옛판>-<unix초>`(0600)로 복사한다. 최근 둘만 남는다. 복사가 실패하면(디스크 부족 등) **열지 않고 멈춘다** —
   자리를 비우고 다시 켜거나, 사본 없이 열려면 `orbivisord --skip-upgrade-copy`. 새 판이 켜지다 죽어 다시 떠도 사본은 업그레이드마다
   하나다(업그레이드 전의 것이 밀려나지 않는다). 0.1.8까지의 orbivisord는 `last-version`에 늘 `0.1.0`을 적어 사본을 만들지 않았다 —
   그 뒤 판으로 처음 올릴 때부터 생기고, 그 첫 사본의 이름에는 옛판이 `0.1.0`으로 나온다.
3. 대기 노드를 모두 깨우고(`orbivisorctl node wake --all`) `orbivisorctl cluster upgrade check`로 사전 점검을 본다.

## 롤링 업그레이드 순서

```bash
orbivisorctl state-backup run                 # 업그레이드 직전 상태 백업
orbivisorctl cluster upgrade check
orbivisorctl cluster upgrade start --wait     # 위트니스 → 일반 노드 → 리더, 노드마다 비우기·패키지·다시 켜기·확인
orbivisorctl advisories findings              # 끝난 뒤 걸린 것이 남았는지
```

패키지를 다른 길로 까는 노드(RPM·손 빌드)는 `--packages skip`으로 비우기·다시 켜기·확인만 맡긴다. 손으로 하려면 노드마다
`node drain <노드> --wait` → 패키지 → 다시 켜기 → `node maintenance <노드> off`.

판이 섞인 동안(일부 노드만 올라감) 새 기능은 모든 노드가 알 때까지 꺼져 있고, 옛 노드가 모르는 쓰기는 **409** `cluster_upgrading`으로
거절된다 — 업그레이드를 끝내면 풀린다.

## 업데이트 파일로 올리기

인터넷이나 APT 저장소에 닿지 않는 클러스터, RPM 계열 노드(Rocky·Alma·RHEL 10)는 서명된 **업데이트 파일** 하나(`orbivisor-<판>.orbu`)로
올린다. 파일 하나에 deb·rpm, x86_64·aarch64 패키지가 함께 들어 있고 노드마다 맞는 것만 쓴다.

1. 설정 › 업데이트의 **업데이트 파일 업로드**로 올린다. 서명이 릴리스 키와 맞지 않으면 패키지를 받지 않고 거절한다.
2. 노드마다 맞는 패키지를 가져가 서명·해시를 다시 확인하고 설치를 시험한다 — "준비됨"이 될 때까지 기다린다. "실패"면 까닭이 보인다
   (모자란 의존성 등). 고친 뒤, 또는 꺼져 있던 노드를 켠 뒤 **다시 준비**를 누른다.
3. "패키지"에서 올린 파일을 고르고 계획을 본 뒤 시작한다. 그다음은 위의 롤링 업그레이드와 같다.

```bash
orbivisorctl cluster upgrade upload orbivisor-0.2.0.orbu
orbivisorctl cluster upgrade bundles                        # 노드마다 ready·failed와 까닭
orbivisorctl cluster upgrade prepare-bundle 0.2.0           # 실패했거나 꺼져 있던 노드만 다시
orbivisorctl cluster upgrade start --bundle 0.2.0 --wait
orbivisorctl cluster upgrade delete-bundle 0.2.0
```

- **의존성은 받아 오지 않는다.** 새 판이 새 OS 패키지를 요구하면 준비 단계에서 그 이름을 보이고 실패한다. 먼저 노드에 깐다.
- 이미 그 판인 노드는 건너뛴다. 앞 판으로 내려가는 것은 [되돌리기](#되돌리기)로만 한다.
- **이전 버전의 파일을 남겨 둔다.** 현재 버전 바로 앞 버전에는 "롤백용"이 붙는다. 저절로 지우지 않으며, 지우면 그 버전으로 되돌릴 수 없다.
- **릴리스 노트.** 파일마다 **릴리스 노트** 버튼이 있다. 새 버전이면 지금 버전 뒤에 추가·변경·수정·제거된 것을 모든 버전에 걸쳐 보이고, 이전 버전이면 롤백으로
  되돌아가는 것을 보인다. 노트는 서명된 목록에 들어 있어 올린 뒤 업그레이드하기 전에 읽을 수 있다. 0.1.60까지의 파일에는 노트가 없으므로 지금 도는 버전에 든 노트를 보인다.
- 업데이트 파일은 3개까지, 하나에 2 GiB까지다. 노드의 `/var/lib/orbivisor/updates`에 두고, 지우면 모든 노드에서 치운다.
  노드에 파일 크기보다 1 GiB 더 비어 있어야 한다.
- 올리기·지우기·시작은 클러스터 관리자만 하고 감사 기록에 남는다(올리기는 목록의 SHA-256도).
- 확인 키는 권고 파일과 같다: 빌드에 박힌 릴리스 키, 또는 노드마다 `[security] advisory_public_key`. 키가 없으면 올릴 수 없고, 서명을
  무시하는 길은 없다.
- **RPM 서명도 본다(계획 169).** 노드에 깔린 판이 서명 공개 키를 싣고 있으면 다음 판의 RPM이 그 키로 서명됐는지 준비와 설치 직전에
  확인하고, 아니면 "is not signed with the package key of the installed version"으로 실패한다. 키를 싣지 않은 옛 판에서는 묶음 서명만 본다.
- 이 기능을 모르는 옛 노드가 있으면 **409** `cluster_upgrading`이다. 이 기능이 든 첫 판까지는 지금까지의 방법으로 올린다.
- 커널·QEMU 같은 OS 패키지는 들어 있지 않다. 다시 켜기 "자동"은 데몬만 다시 켠다.

파일을 만드는 쪽은 el10에서 `packaging/rpm/build-rpm.sh <판> <out>`, Debian에서 `packaging/deb/build-deb.sh <판> <out>`으로 패키지를 만들고(정식 빌드는
[SBOM](security.md#sbom소프트웨어-구성-목록)과, RPM이면 [도우미 이미지](backup.md#도우미-이미지-설치)의 `ORBIVISOR_RESTORE_IMAGE_DIR`도)
`ORBIVISOR_TOOLS_KEY=<비밀 키.pem> scripts/update-bundle.sh <판> <out> <패키지>…`로 묶는다. 릴리스 노트
`web/src/releases/notes/<판>.md`를 먼저 쓴다(없으면 묶지 않는다). RPM은 묶기 전에
[서명](security.md#rpm과-실행-파일-서명)한다. 처음 RPM으로 까는 노드는
`dnf install ./orbivisor-<판>-1.el10.<arch>.rpm` 뒤 설정을 쓰고 `systemctl enable --now orbivisord`로 켠다.

## QEMU 올리기

QEMU 패치는 VM을 끄지 않고 노드마다 올린다: 노드 비우기 → QEMU 패키지(apt·dnf) 또는 `/opt/qemu` 손 빌드 올리기 → 유지보수 풀기. 비우는
동안 VM은 이미 올린 노드로 라이브 마이그레이션된다.

- **옛 QEMU → 새 QEMU 이동.** 소스는 VM이 실제로 도는 판 있는 머신 꼴(`pc-q35-9.2`, `virt-9.2` — 켤 때 QMP로 읽어 둔다)을 보내고, 대상은
  그 이름으로 받는다. 대상 판 ≥ 소스 판이고 대상 QEMU가 그 머신 꼴을 알면 받는다. 대상이 더 옛 판이면 거절한다(그래서 되돌리기 이동은
  같은 판끼리만). 판은 `MAJOR.MINOR.PATCH` 숫자로 견주고 배포판 꼬리(`(qemu-9.2.0-3.el10)`)는 뗀다 — 못 읽으면 같은 판만.
- **이 규칙은 143이 깔린 다음 업그레이드부터.** 모든 노드가 기능 `migrate-machine-pin`을 알려야 한다. 계획 143을 처음 까는 업그레이드
  자체에서는 지금처럼 같은 QEMU 판끼리만 옮긴다 — orbivisord를 먼저 모든 노드에 올리고, QEMU는 그다음 차례에 올린다.
- 스케줄러는 VM이 지금 도는 QEMU 판보다 옛 판인 노드를 이동 대상에서 뺀다.
- 다른 클러스터로의 이동(fleet)은 같은 판끼리만이다.
- 다음 콜드 시작은 그 노드의 최신 머신 꼴을 쓴다.

## 되돌리기

### 화면이나 CLI로 되돌리기

올린 뒤 문제가 있으면 앞 판의 업데이트 파일로 노드를 하나씩 되돌린다(계획 179). VM은 업그레이드 때처럼 다른 노드로 옮기거나 그 자리에서 계속
돈다.

1. 설정 › 업데이트에서 이전 버전 파일의 **이 버전으로 롤백**을 누른다. 이전 버전을 apt나 손으로 깔았다면 그 버전의 업데이트 파일을 먼저 올린다.
2. 노드마다 앞 판의 프로그램을 꺼내 지금 상태(설정·기록·이 노드의 파일)를 읽어 보게 한다. 상태 백업이 설정돼 있으면 하나 만든다.
3. 결과를 보고 시작한다. 이미 앞 판인 노드는 건너뛴다.

업그레이드가 어느 노드에서 멈췄으면 **중단하고 롤백**이 그 업그레이드를 끝내고 같은 창을 연다.

```bash
orbivisorctl cluster upgrade check-rollback 0.1.24 --wait     # 읽지 못하거나 설정을 잃을 기록
orbivisorctl cluster upgrade start --bundle 0.1.24 --rollback --wait
orbivisorctl cluster upgrade history                          # 올리기·되돌리기의 기록
```

| 확인 결과 | 뜻 | 할 일 |
|---|---|---|
| 읽지 못함(`rollback_unreadable`) | 앞 판이 그 기록을 풀지 못한다. 시작할 수 없다 | 이름이 나온 기록을 지우거나 그 새 기능을 끄고 다시 확인한다. 지운 기록의 흔적(로그·설정 이력)은 막지 않는다 |
| 설정 잃음(`rollback_lossy`) | 앞 판이 그 기록을 다시 쓸 때 모르는 설정이 없어진다. 앞 판이 모르는 종류의 **끝난 작업** 기록은 깔기 직전에 지운다 | 잃어도 되면 받아들인다(`--accept-loss`) |
| 확인하지 않음(`rollback_unchecked`) | 한 시간 안의 확인이 없거나 그 뒤 노드의 판이 바뀌었다 | 다시 확인한다 |
| 알려진 취약점(`rollback_vulnerable`) | 가져온 권고 파일에 앞 판의 취약점이 있다. 막지는 않는다 | 되돌린 뒤 고친 판으로 곧 다시 올린다 |

- **되돌릴 수 없는 때.** 0.1.24보다 낮은 판(이 확인이 없다), 읽지 못하는 기록이 남았을 때. 새 판에만 있는 설정 절(예: `[ft]`)이
  `orbivisord.toml`에 있어도 앞 판이 켜지지 않으므로 `config`로 막는다 — 그 절을 지운다.
- 되돌리는 동안에는 앞 판에 없는 기능을 쓰지 못한다(**409** `cluster_upgrading`). 노드마다 깔기 직전에 다시 확인하고, 걸리면 그 노드는 지금
  판 그대로 멈춘다.
- 받아들인 손실은 확인 창에 보인 것만이 아니다: 확인한 뒤 새로 생긴 같은 꼴의 손실도 묻지 않고 넘어간다. 확인한 뒤에는 설정을 바꾸지 말고
  곧 시작한다.
- 기록의 이름은 관리자만 본다. 다른 사용자에게는 수만 보인다.
- 되돌리다 중단했는데 앞 판을 깐 노드가 아직 꺼져 있으면, 그 노드가 돌아올 때까지 새 기능을 쓰지 않는다.
- 되돌린 뒤 지난 사용량 그래프의 일부가 보이지 않을 수 있다.
- 실행 파일 감시를 켠 노드를 올린 뒤 재부팅했으면, 확인만 해도 `/var/lib/orbivisor/updates/…/.check-…/orbivisord`가 모르는 파일로 나올 수 있다.
  서명을 확인한 앞 판 묶음에서 꺼낸 데몬이다. 그 해시를 승인하면 된다.

### 데몬이 뜨지 않는 노드

화면의 되돌리기는 데몬이 떠 있어야 한다. 새 판이 아예 켜지지 않는 노드에서는 root로:

```bash
systemctl stop orbivisord
orbivisord rollback-local          # 확인하고 할 일만 보인다
orbivisord rollback-local --yes    # 앞 판을 깔고 데몬을 켠다
```

이 노드에 온전히 남은 앞 판 가운데 가장 높은 것을 고르고, 서명과 "앞 판이 읽을 수 있는지"를 화면과 똑같이 확인한다. 설정을 잃는 기록이 있으면
`--accept-loss`를 더해야 깐다. 되돌린 일은 저널에 남는다(`journalctl -t orbivisord`).

**이 노드가 멈출 때까지 받은 것만 확인한다.** 그 뒤 다른 노드가 새 기능으로 만든 기록은 보지 못하므로, 다른 노드가 돌고 있으면 거기서
`orbivisorctl cluster upgrade check-rollback <판> --wait`를 먼저 돌려 읽지 못하는 기록이 없는지 본다. 멈춘 노드의 로그나 끝난 작업에 앞 판이
모르는 것이 남아 막히면 이 명령으로는 내려갈 수 없다: 그 노드를 클러스터에서 빼고 앞 판으로 새로 깔아
[다시 합류](cluster.md#정족수를-잃었을-때-되살리기)시킨다.

### 저장소와 QEMU

- **저장소 되돌리기.** 데몬을 멈추고 `cluster.redb`를 옆으로 옮긴 뒤 `cluster.redb.before-upgrade-<옛판>-<초>`를 `cluster.redb`로 복사하고
  옛 판으로 켠다. 이 노드만 그 시점으로 돌아가므로, 다른 노드가 살아 있으면 Raft가 새 로그를 다시 보낸다. 모든 노드가 같은 문제면 한 노드만
  사본으로 되돌리고 나머지는 [다시 합류](cluster.md#정족수를-잃었을-때-되살리기)하거나, 상태 백업에서 되살린다(아래).
- **QEMU 되돌리기.** 옛 패키지를 깐 노드로는 새 판에서 도는 VM이 라이브로 오지 못한다 — 콜드 마이그레이션하거나 VM을 그 노드에서 다시 켠다.

## redb 판이 바뀔 때

orbivisord는 Raft 상태를 redb 파일(`cluster.redb`)에 둔다. redb가 파일 형식을 바꾸는 판(예: 4 → 5)을 쓰는 orbivisord가 나오면:

- orbivisord가 못 여는 형식을 만나면 날 오류 대신 "this cluster store is in redb file format N; this orbivisord cannot open it — install the
  earlier orbivisord again or follow docs/guide/patching.md"로 멈춘다.
- 저장소에 지금 형식의 작은 `cluster.redb`(`crates/orbivisor-cluster/tests/fixtures/`)가 있어, redb를 올렸을 때 형식이 바뀌면 시험이 먼저
  깨진다. 그때 릴리스는 둘 중 하나로 옮긴다:
  1. **제자리 옮기기.** 옛 판의 마지막 릴리스가 redb의 `Database::upgrade`로 파일을 새 형식으로 바꾼다 — 업그레이드 경로에 그 릴리스를 반드시
     거치게 한다(지원 정책의 업그레이드 경로).
  2. **Raft로 다시 받기.** 노드마다 차례로 데몬을 멈추고 `cluster.redb`를 비우고(업그레이드 전 사본은 남는다) 새 판으로 다시 합류해 리더의
     스냅숏을 받는다. 마지막 한 대는 받을 곳이 없으므로 상태 백업 → [되살리기](#상태-백업에서-클러스터-되살리기)로 옮긴다(상태 백업은 redb가
     아니라 직렬화한 Raft 스냅숏이라 redb 판과 무관하다).

## 스키마 판 규칙

Raft 상태의 스키마 판(`SCHEMA_VERSION`)은 상태 백업 머리에 남는다. 복구는 머리의 `schema_version`이 그 orbivisord의 판과 같을 때만 한다 —
다르면 "이 백업은 스키마 N — 그 백업을 만든 orbivisord를 깔고 복구한 뒤 업그레이드하라"로 멈춘다. 그래서 **스키마를 올리는 판은 스냅숏 설치
(`install`)에 옛 스키마 옮기기를 넣는다**(개발 규칙).

## 상태 백업에서 클러스터 되살리기

투표 멤버를 모두 잃었을 때(또는 마지막 한 대를 옮길 때) 다른 저장소의 상태 백업 파일과 복구 키로 빈 노드 하나에서 클러스터를 되살린다.
노드가 아직 과반을 이룰 수 있으면 이 절이 아니라 [정족수를 잃었을 때 되살리기](cluster.md#정족수를-잃었을-때-되살리기)를 쓴다.

1. **파일 받기.** 클러스터가 살아 있을 때 `orbivisorctl state-backup download <이름>`으로 받아 둔 것, 또는 저장소(NFS·S3)의
   `state/<클러스터 id>/<시각>.osb`(같은 초에 또 쓴 것은 `<시각>-1.osb`). S3면 `--s3`로 바로 읽는다 — 자격은 `--s3-credentials FILE`
   (`access_key_id = …`, `secret_access_key = …` 두 줄) 또는 환경 변수 `AWS_ACCESS_KEY_ID`·`AWS_SECRET_ACCESS_KEY`.
2. **복구.** 데몬을 멈춘 노드에서(이미 클러스터 상태가 있으면 `--force` — 지금 것을 옆 사본으로 밀어 둔다). 복구 키는 파일
   (`--recovery-key-file`)이나 표준 입력(한 줄)으로만 받는다 — 명령 줄 인자는 `ps`·셸 기록에 남는다:

   ```bash
   systemctl stop orbivisord
   orbivisord restore-state --file 20261222T023000Z.osb --recovery-key-file /root/state-recovery-key
   # 표준 입력으로: orbivisord restore-state --file 20261222T023000Z.osb < /root/state-recovery-key
   # S3에서: orbivisord restore-state --s3 https://s3.example --bucket bk --s3-credentials /root/s3.cred --list
   #         orbivisord restore-state --s3 https://s3.example --bucket bk --s3-credentials /root/s3.cred \
   #           --file state/<클러스터 id>/<시각>.osb   # 버킷 접두사가 있으면 --prefix, MinIO·RGW는 --path-style
   #         사설 CA 끝점은 --s3-ca-file ca.pem, http:// 끝점은 --insecure-http(백업 저장소 설정의 ca_pem·insecure_http와 같게)
   # CA 키를 잠근 클러스터의 백업은 CA 복구 코드도 묻는다. 파일로: --ca-recovery-code-file /root/ca-code
   # 백업 안 노드 목록에 없는 새 기계면: --as <백업 안의 노드 이름>
   systemctl start orbivisord
   ```

   복구 키로 풀고 머리(클러스터 id·스키마 판)와 SHA-256을 확인한 뒤 새 `cluster.redb`를 만들어 스냅숏을 넣고, 멤버십을 **이 노드 하나(투표)**로
   바꾼다. 다른 클러스터의 노드면(또는 이 노드의 인증서를 읽지 못하면) `--yes`가 있어야 한다. `--as`는 그 노드 id를 맡고, 노드 상태와 호스트 신뢰
   증명을 비우며 노드 인증서를 백업 안 CA로 새로 낸다 — 강제 차단(펜싱)·PDU 설정이 새 기계에 맞는지 확인한다. 바꿔 넣다 실패하면 옛 인증서·`node-id`를
   되돌리고 저장소는 옛것 그대로다 — 까닭을 고치고 다시 돌린다.
3. **복구 보류.** 되살린 클러스터는 **복구 보류** 상태로 켜진다 — 백업은 최대 하루 옛 상태라 그 뒤 옮기거나 지운 VM의 자리가 틀릴 수 있다.
   보류 동안 옛 상태를 믿고 켜거나 옮기거나 지우는 일은 하지 않는다:
   - HA 다시 켜기, 노드의 자동 시작(원하는 상태가 켜짐인 VM, 멈춘 채 남은 QEMU 이어서 실행 포함), 자동 배치·균형
   - 전원 관리(노드 깨우기·끄기)와 두 노드 자동 넘겨받기의 강제 차단(펜싱)
   - 예약 작업: VM 백업·스냅샷 일정·상태 백업·복제·정기 복구 테스트·DR 실행·백업 저장소 GC·검증
   - 클러스터 업그레이드 진행, VMware 이전 동기화·전환
   - 옛 상태로 고르는 정리: Task 없는 볼륨·스냅샷, 남은 디스크 태그·마이그레이션 QEMU·VM 상태 디렉터리, 받는 중이던 백업, 시간이 지난 클러스터
     사이 받기 예약, 오프라인 노드의 Task 끝내기
   - 백업에 있던 끝나지 않은 Task(스냅샷 되돌리기·백업 복원·볼륨 지우기·마이그레이션·재시작 등)는 돌리지 않고 `not run: the cluster was
     restored…`로 실패 처리한다 — 아직 필요하면 다시 요청한다.

   VM 켜기(동작·`PUT`·켜진 채 만들기·여러 대 만들기)는 루트 `cluster.admin`만 된다(다른 사용자는 409 `restore_hold`). 끄기와 보류 중 새로 요청한
   Task는 된다. 웹 머리에 경고 띠가 보인다. VM과 디스크가 맞는지 확인한 뒤 푼다:

   ```bash
   orbivisorctl cluster restore-confirm      # API POST /api/v1/cluster/restore-confirm (cluster.admin, 감사)
   ```

4. **나머지 노드.** 살아남은 노드는 `cluster.redb`를 비우고 [합류](cluster.md)한다. 도는 VM은 데몬을 다시 띄워도 그대로 돌고, 합류한
   데몬이 다시 붙는다. 백업 뒤 옮겨 되살린 상태에서는 다른 노드에 배정된 VM이 이 노드에서 돌면, 노드가 보류에 적는다(`running_on`,
   기능 `restore-running-on`을 모든 노드가 알릴 때만): 그 VM은 보류 중 손으로 켜지 못하고(409 `vm_running_elsewhere`), 확인하면 도는
   노드에 켜진 채 배정된다 — 옛 기록대로 두면 확인 뒤 배정된 노드가 켜 한 디스크를 두 노드에서 돌린다. 확인 대화상자에 그 수가 보이고
   감사 설명에 `assigned N VM(s) …: VM→노드`가 붙는다. 그 노드에서 VM이 꺼지면 노드가 항목을 지우고, 없어진 노드의 항목은 건너뛴다.
   두 노드가 같은 VM을 돌리면 먼저 적은 쪽만 남기고 다른 쪽은 오류 로그를 남긴다 — 하나를 끈다. 그래서 **살아남은 노드를 모두 다시
   붙인 뒤에** 손으로 켜거나 확인한다(붙기 전의 노드는 아직 적지 못했다). 백업 시각 뒤에 만든 VM은 되살린 상태가 모른다. 보류 동안 되살린 노드는 지금 멤버십 밖 노드(저장소를 비우지 않은 옛
   노드, 같은 노드 id를 단 옛 기계)의 Raft 요청을 거절한다 — 비우지 않고 띄운 노드는 되살린 로그를 덮지 못하고 따라오지도 못한다.
5. **암호화된 VM 디스크.** 내장 키 공급자의 KEK는 노드의 `keys` 디렉터리에만 있고 상태 백업에 넣지 않는다(백업 하나로 디스크까지 풀리지
   않게). 모든 노드를 잃었으면 [키 공급자 복구](encryption.md#복구-키)(`orbivisorctl key-provider restore`)를 따로 한다 — `restore-state`가 끝에 암호화 디스크 수를 알린다. KMIP면 그대로 된다.
6. **컨테이너의 격리.** 백업한 뒤에 [강한 격리로 바꾼](containers.md#강한-격리로-바꾸기) 컨테이너는 되살린 기록에 다시 일반으로 적혀 있다. 그대로 켜면 노드의
   커널이 그 디스크를 마운트하므로, 켜기 전에 `orbivisorctl vm set <이름> --isolation vm`으로 다시 바꾼다. `restore-state`가 끝에 일반 격리로 적힌 컨테이너를 알린다.

감사 기록에 `cluster.restore`(복구한 파일 머리)가 남는다.
