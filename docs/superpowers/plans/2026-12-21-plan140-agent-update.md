<!-- 상태: 완료(140-1~5, 실험실 12-21) — 남은 일: cloud-init 게스트의 다시 깔기가 설치 부분을 다시 돌리지 않음(계획 96 문제) -->
# Orbivisor 계획 140: 게스트 에이전트를 호스트에서 업데이트

**Goal:** 이미 깔린 Orbivisor 게스트 에이전트를 호스트에서 새 판으로 바꾼다. 도는 Linux VM은 다시 켜지 않고(라이브), 그 밖에는
"다시 깔기 + 다시 시작"이 실제로 바이너리를 바꾸게 한다.

**배경(12-21 실험실):** `vm guest reinstall` 뒤 다시 켜도 `install.sh`가 "orbivisor-agent is already installed"로 끝나 옛 바이너리가
남았다. 에이전트에는 서명 확인 업데이트(`orbivisor-update {path}`, 계획 96-5)가 있지만 호스트에서 부르는 길이 없다.

**선행 계획:** 96(게스트 도구), 129(게스트 에이전트 2), 128(NIC IP — 새 에이전트의 `networkctl reconfigure`).

## 설계 결정(추천안)

1. **다시 시작 길(모든 에이전트, 서명 없어도):** `linux/install.sh`는 에이전트가 깔려 있어도 CD의 바이너리와 SHA-256이 다르면
   바이너리만 원자적으로 바꾸고(`.new` → `mv`) 서비스를 다시 시작한다. 정책·훅·서비스 파일은 덮지 않는다(정책은 게스트 주인 것).
   같으면 지금처럼 아무것도 하지 않는다. 로그 `updated orbivisor-agent`. FreeBSD·Windows는 이번에 하지 않는다(FreeBSD 에이전트는
   ISO에 없음, Windows는 MSI MajorUpgrade — 한계에 적음).
2. **라이브 길(도는 Linux VM, Orbivisor 에이전트):** 새 API `POST /vms/{key}/guest/tools/update` → 작업(task). VM을 돌리는 노드가
   자기 도구 ISO에서 `VERSION`·`SHA256SUMS`·`SHA256SUMS.sig`·`linux/orbivisor-agent.<arch>`를 읽어(Joliet 읽개, 하위 디렉터리) 게스트
   파일 API로 고정 경로 `/var/lib/orbivisor-agent/update/`에 같은 배치로 쓰고 `orbivisor-update {"path": 그 경로}`를 부른다. 에이전트가
   박힌 공개 키로 서명·체크섬을 확인하고 바꾼 뒤 다시 시작한다. 노드는 새 에이전트의 첫 답(hello·info 판)을 기다리고(시간 상한) 임시
   파일을 지운다. 이 길은 이미 배포된 에이전트도 그대로 쓴다(에이전트 코드 변경 없음).
3. **서명 없는 ISO는 라이브 길을 거절**(409 `guest_tools_unsigned`) — 에이전트도 거절하지만 미리 알린다. 에이전트가 키 없는 빌드거나
   정책이 `orbivisor-update`를 막으면 409 `agent_update_unsupported`(문구: 다시 깔기 + 다시 시작을 쓰라). qemu-ga·Windows·FreeBSD VM도 같은
   409(문구 다르게).
4. 업데이트할지 보이기: 게스트 정보의 에이전트 판과 그 노드 도구 ISO의 판이 다르면 게스트 탭에 "새 판 있음". 같은 판 번호에 바이너리만
   다른 개발 빌드는 표시하지 못한다(한계).
5. 기능 플래그 `guest-agent-update` — 모든 노드가 알아야(409 `cluster_upgrading`). 권한은 `reinstall`과 같은 것.

## 보안
- 바이너리 진위는 게스트 안 에이전트가 박힌 Ed25519 릴리스 키로 확인한다(호스트·전송로를 믿지 않음). 호스트는 서명 없는 ISO를 보내지 않는다.
- 게스트 쓰기 경로는 고정(사용자 입력 없음), 파일 크기 상한(에이전트의 `MAX_BINARY_BYTES`와 같거나 작게), 끝나면 지움.
- 게스트 주인은 `policy.toml`의 `deny = ["orbivisor-update"]`로 막을 수 있다(그대로 존중).
- ISO 읽개는 경계 검사·크기 상한·패닉 없음(잘못된 ISO는 오류).
- 감사 기록 `vm guest tools update <vm>`, 작업 기록에 옛 판 → 새 판.
- install.sh 바꾸기는 CD의 `SHA256SUMS` 확인을 지금처럼 거친 뒤에만.

## 단계 (가지 `feat/plan140-agent-update`, 작업 폴더 `~/ai-pjt/opLite-wt/ws140`)
| 단계 | 내용 | 시험 |
|---|---|---|
| 140-1 | `linux/install.sh` 바뀐 바이너리 바꾸기 + README·문서 | `ORBIVISOR_TOOLS_ROOT` 가짜 루트로 셸 시험(같음 → 그대로, 다름 → 바뀜·정책 그대로, 체크섬 틀림 → 그대로) |
| 140-2 | Joliet 읽개(`orbivisor_qemu::iso9660::read_file`, 하위 디렉터리) | 단위(만든 ISO, 잘린·엉터리 ISO), xorriso로 만든 고정물(작게) |
| 140-3 | 타입·기능 플래그·peer 일(`GuestAgentOp::UpdateAgent`)·노드 처리·API 작업·CLI `vm guest update` | API 시험(FakeStorage·가짜 에이전트), reconciler/노드 단위 |
| 140-4 | 웹 게스트 탭 "에이전트 업데이트"·"새 판 있음"·확인 창·ko/en·감사 문구·`schema.d.ts` | vitest |
| 140-5 | 실험실: 시험 키로 서명한 ISO·키 박은 에이전트로 (a) 옛 에이전트 VM → 다시 깔기+다시 시작으로 바뀜 (b) 판 올린 ISO → 라이브 업데이트, 다시 켜지 않고 판 바뀜. 화면 | 손 확인, `shots-p140` |
