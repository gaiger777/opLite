<!-- 상태: 완료(141-1~3, 실험실 12-22) -->
# Orbivisor 계획 141: cloud-init 게스트의 다시 깔기가 설치를 다시 돌게

**Goal:** "게스트 도구 다시 깔기 + 다시 시작"이 cloud-init Linux 게스트에서도 도구 CD의 설치 스크립트를 다시 돌게 한다(계획 140
실험실에서 찾은 문제). 계획 140부터 `linux/install.sh`가 다른 바이너리를 바꾸므로 설치를 다시 돌기만 하면 된다.

**배경:** 설치 부분은 vendor-data의 셸 스크립트 부분(cloud-init `scripts_vendor`, 인스턴스마다 한 번)이고 다시 깔기는 instance-id를
바꾸지 않아 다시 돌지 않는다. instance-id를 바꾸면 인스턴스마다 하는 일(SSH 호스트 키 다시 만들기, 비밀번호·사용자 runcmd)이 다시
돌아 망가지므로 바꾸지 않는다.

## 설계 결정(추천안)

1. **다시 깔기 표(token):** `POST /vms/{key}/guest/tools/reinstall`이 무작위 16자 16진 표를 `status.guest_tools.reinstall`에 함께
   쓴다(`pending`). 노드가 켤 때 `installing`으로 옮기며 표를 그대로 둔다. `done`·`failed`에서는 빠진다.
2. **부팅마다 도는 부분:** 표가 있으면 vendor-data의 첫 설치 셸 부분 대신 `text/cloud-boothook` 부분
   (`orbivisor-tools-reinstall.sh`)을 넣는다. cloud-init은 boothook을 **부팅마다** 돌리고(22.4 `BootHookPartHandler` = PER_ALWAYS,
   NoCloud는 부팅마다 씨앗 CD를 다시 읽음), cloud-config가 아니라 사용자 user-data의 `bootcmd`·`runcmd`에 덮이지 않는다.
   부분은 `/var/lib/orbivisor-agent/reinstall`(마지막으로 끝낸 표)이 이 표와 같으면 아무것도 하지 않고, 아니면 같은 설치 몸통
   (`bootstrap.sh`)을 떼어서 돌린다(systemd면 `systemd-run --no-block --unit=orbivisor-tools-reinstall`, 아니면 `nohup … &` —
   cloud-init을 막지 않음). 설치가 성공한 뒤에만 표를 적으므로 실패하면 다음 부팅에 다시 한다. 표가 없으면 지금과 바이트까지 같다.
3. **instance-id는 그대로:** 표는 `render`가 아닌 `add_guest_tools`에서 vendor-data에 들어가므로 instance-id(내용 해시)·meta-data와
   마이그레이션 씨앗 견주기(`seed_matches`, instance-id만 견줌)에 들지 않는다. 설치 중(`installing`) 마이그레이션은 지금처럼 409.
4. **상태:** 켤 때 `installing` → 에이전트의 첫 답으로 `done`(옛 에이전트가 먼저 답할 수 있다). 표가 있던 켜기는 `done`이 되어도
   도구 CD를 빼지 않는다(떼어 돈 설치가 CD를 읽는 중일 수 있음 — QEMU가 꺼질 때까지 남고, 다음 켜기에는 CD·부분 없음). `done` 뒤
   같은 종류의 에이전트가 다른 판을 알리면 판을 고쳐 쓴다(다시 돈 설치가 바꾼 판이 보이게).
5. **기능 플래그 `guest-tools-rerun`:** `GuestToolsStatus`는 `deny_unknown_fields`라 옛 노드가 새 칸을 풀지 못한다. 모든 노드가 알
   때만 표를 쓰고, 아니면 지금처럼 표 없이 `pending`(409 아님 — 다시 깔기는 그대로 됨).
6. **Windows(cloudbase-init)·cloud-init 없는 VM은 그대로:** cloudbase-init user-data 스크립트도 인스턴스마다 한 번이라 다시 돌지
   않는다 — 한계에 적음(Windows는 MSI를 손으로 다시 깔거나 CD의 `install.ps1`). qemu-ga만 쓰는 VM(`kind: qemu_ga`)도 같은 길(깔린
   꾸러미면 install.sh가 아무것도 하지 않음). FreeBSD는 같은 boothook이 `nohup`으로 돈다(실험실 확인 없음).
7. **한계:** 사용자가 user-data에서 vendor-data를 끄거나(`vendor_data: {enabled: false}`) `disabled_handlers`에 boothook을 넣으면 돌지
   않는다. 다시 깔기 뒤 첫 답이 옛 에이전트면 `done`이 잠깐 옛 판을 보인다.

## 보안
- 표는 서버가 만든 16자 16진(소문자)만. 노드는 씨앗에 넣기 전에 다시 검사하고(아니면 표를 버리고 지금 길), 셸에는 따옴표 없는
  16진 낱말로만 들어간다 — 셸 주입 없음. 종류(`auto|qemu_ga|orbivisor`)는 열거형 이름이다.
- 표는 비밀이 아니다(게스트 안 표시 파일과 견주기만 함). 표시 파일은 root가 쓰는 고정 경로, 사용자 입력이 경로에 들지 않는다.
- 부팅마다 도는 부분은 표가 있는 켜기(다시 깔기를 청한 VM)에만 들어간다. 설치 스크립트는 지금처럼 CD의 `SHA256SUMS`를 확인한다.
- 다시 깔기 API의 권한·감사(`vm guest tools reinstall <vm>`)는 그대로.

## 단계 (가지 `feat/plan141-reinstall-rerun`, 작업 폴더 `~/ai-pjt/opLite-wt/ws141`)
| 단계 | 내용 | 시험 |
|---|---|---|
| 141-1 | 타입(표 칸·검사·기능 상수)·`add_guest_tools` boothook 부분·`linux/reinstall.sh`·API 표·작업자(표 넘기기, CD 남기기, 판 고치기)·data-format | 단위(씨앗·instance-id·잘못된 표), reconciler·API 시험(FakeStorage), 셸 시험·shellcheck |
| 141-2 | 문서(게스트 도구 한계·다시 깔기, 계획 140 409 문구 확인) | — |
| 141-3 | 실험실: Debian 12 VM 첫 설치 → 에이전트 바꿔 두기 → 다시 깔기 + 다시 시작 → 설치가 다시 돎(판·SHA 바뀜, SSH 호스트 키·instance-id 그대로, 표시 파일) → 한 번 더 다시 시작해도 다시 안 돎 | 손 확인 |

## 실험실 결과(12-22, svc01, Debian 12 genericcloud aarch64, cloud-init 22.4.2)
- 첫 설치: `installed orbivisor-agent`(0.1.0), `done`.
- 게스트 안 에이전트 바이너리를 바꿔 둠(SHA-256 `4ae03469…` → `d7882e71…`), 노드 도구 ISO는 이 가지의 `install.sh`로 다시 만든
  서명 없는 ISO(같은 에이전트 바이너리)로 잠시 바꿈 — 실험실 ISO 0.1.0의 `install.sh`는 계획 140 전 것이라 바이너리를 바꾸지 않는다.
- 다시 깔기(표 `39bc840e0ee14fec`) + 끄고 켜기: cloud-init이 boothook을 돌림 → `systemd-run` 단위 `orbivisor-tools-reinstall`
  → 기록 `reinstall 39bc840e0ee14fec (orbivisor)`·`updated orbivisor-agent`, 바이너리 SHA-256 `4ae03469…`(CD 것)으로 돌아옴, 표시 파일에
  표, instance-id `iid-835a2bf6e637d429`·SSH 호스트 키 4개·`/etc/shadow`가 그대로. `done`이 된 뒤에도 도구 CD가 남음.
- 게스트 안 다시 시작(같은 QEMU, 같은 씨앗): boothook은 돌았지만(`cloud-init.log`) 표가 같아 설치를 다시 하지 않음.
- 다시 끄고 켜기(`done`): 씨앗에 vendor-data가 없고 도구 CD도 없음, instance-id 그대로, 설치 기록 그대로.
- 본 것(이 계획 밖, 계획 96부터): 게스트가 다시 켜지는 동안 Orbivisor 에이전트 포트가 답하지 않으면 드라이버가 5분(`AGENT_RECHECK`)
  qemu-ga 포트를 쓰므로 `kind: orbivisor` VM은 다시 켠 뒤 `done`까지 5분쯤 걸릴 수 있다.
