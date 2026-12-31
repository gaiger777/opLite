# 계약 목록

생성된 파일이다. 고치지 말고 `python3 openspec/tools/extract_contracts.py`로 다시 만든다.

기준: `8c7a58b3 (2026-12-31)`

| 파일 | 내용 | 개수 | 설명 |
|---|---|---:|---|
| `api-routes.tsv` | API 경로 | 712 | (메서드, 경로)마다 태그·권한 규칙·핸들러. `rule`은 경로표의 규칙(Public·Handler·List·Root·Read·Object·Scim) |
| `privileges.tsv` | 권한 | 42 | 권한 이름과 뜻 |
| `kinds.tsv` | 리소스 종류 | 74 | 클러스터 저장소의 종류. `manifest`는 선언형 매니페스트로 다루는지 |
| `alert-conditions.tsv` | 경보 조건 | 97 | 경보 규칙의 조건 종류 |
| `task-ops.tsv` | Task 종류 | 131 | 비동기 작업의 종류 |
| `features.tsv` | 기능 플래그 | 177 | 노드가 알리는 기능(섞인 판에서 새 동작을 막는 데 쓴다) |
| `settings.tsv` | 클러스터 설정 칸 | 37 | `SettingsSpec`의 최상위 칸 |
| `metrics.tsv` | Prometheus 지표 | 63 | `/metrics`가 내는 지표 이름(글자 그대로 적힌 것만) |
| `cli-commands.tsv` | CLI 명령 | 843 | `orbivisorctl`의 명령 나무와 긴 옵션 |
| `web-routes.tsv` | 웹 화면 경로 | 124 | `App.tsx` 경로표의 전체 경로와 화면 컴포넌트. 옛 주소 넘기기와 원격 들어가기는 표를 펼쳐 넣는다 |
| `terraform.tsv` | Terraform | 27 | 공급자의 리소스·데이터 소스 |
| `socket-paths.tsv` | 로컬 소켓 경로 | 14 | `orbivisord` 유닉스 소켓의 경로(`test`는 시험 고리) |
| `error-codes.tsv` | 오류 코드(보조) | 604 | 정적 추정 — 빠진 것이 있을 수 있어 전수 지표의 분모로 쓰지 않는다 |
| `task-failures.tsv` | Task 실패 코드(보조) | 52 | `TaskStatus.failure.code`의 값. 여러 capability가 함께 쓰므로 `uses`로만 적고 분모에 넣지 않는다 |

## 추출 메모

- 문서화된 경로 702개, 경로표 712개
- 경로표에만 있음(문서화되지 않음) 10개: * /remotes/{key}/api/{*path}, * /scim/v2/{realm}/Groups, * /scim/v2/{realm}/Groups/{id}, * /scim/v2/{realm}/ResourceTypes, * /scim/v2/{realm}/Schemas, * /scim/v2/{realm}/ServiceProviderConfig, * /scim/v2/{realm}/Users, * /scim/v2/{realm}/Users/{id}, * /scim/v2/{realm}/{*path}, GET /fleet/incoming/{vm}/tunnel/{channel}
- CLI 명령 843개(잎 687개) — 바이너리 orbivisorctl 도움말
- 웹 경로: 표를 펼친 것 — 옛 폴더 주소 3개, 옛 주소 넘기기 22개, 원격 들어가기 9개
