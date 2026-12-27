# terraform-provider

> 기준 main `79184548` (2026-12-27) · 도메인 automation · 계보 계획 73, 74 · 안내서 `docs/guide/declarative.md#terraformopentofu-공급자`

## Purpose

Terraform·OpenTofu 공급자 `orbivisor`가 리소스 종류와 관계없이 지키는 공통 동작이다. 공급자는 리소스 하나를 매니페스트 문서 하나로 다룬다: 계획 때
서버에 미리 보기를 묻고, 적용 때 그 문서를 보내 Task가 끝날 때까지 기다리며, 읽을 때는 설정이 선언한 칸만 견준다. 인프라를 코드로 관리하는 운영자가
쓰고, 비교와 검증은 서버가 하므로 공급자는 연결·값 바꾸기·진단·상태만 맡는다. 종류마다의 칸과 규칙은 그 종류를 가진 스펙이 정한다.

## Requirements

### Requirement: 공급자 설정은 칸, 새 환경 변수, 옛 환경 변수 차례로 정한다

공급자는 `endpoint`·`api_token`·`ca_pem`·`ca_fingerprint`를 공급자 블록의 비지 않은 값에서 먼저 얻고, 없으면 환경 변수 `ORBIVISOR_SERVER`·`ORBIVISOR_TOKEN`·`ORBIVISOR_CA_PEM`·
`ORBIVISOR_CA_FINGERPRINT`에서, 그것도 정해져 있지 않으면 옛 이름 `OPL_SERVER`·`OPL_TOKEN`·`OPL_CA_PEM`·`OPL_CA_FINGERPRINT`에서 경고와 함께 얻어야 한다(SHALL).

#### Scenario: 칸과 환경 변수가 함께 있다

- **GIVEN** 공급자 블록에 값이 있고 같은 설정의 환경 변수도 있다
- **WHEN** 공급자를 설정한다
- **THEN** 블록의 값을 쓰고 경고하지 않는다

#### Scenario: 옛 이름만 있다

- **GIVEN** 블록에 `endpoint`가 없고 환경 변수는 `OPL_SERVER`뿐이다
- **WHEN** 공급자를 설정한다
- **THEN** 그 값을 쓰고 `Deprecated environment variable` 경고로 `environment variable OPL_SERVER is deprecated; use ORBIVISOR_SERVER`를 보인다

#### Scenario: 새 이름과 옛 이름이 함께 있다

- **GIVEN** `ORBIVISOR_TOKEN`과 `OPL_TOKEN`이 모두 정해져 있다
- **WHEN** 공급자를 설정한다
- **THEN** 새 이름의 값을 쓰고 경고하지 않는다. 새 이름의 값이 빈 글자여도 옛 이름을 보지 않는다

#### Scenario: 환경 변수가 없는 칸

- **WHEN** `timeout`이나 `force_conflicts`를 블록에 적지 않는다
- **THEN** 환경 변수를 찾지 않고 `20m`과 `false`를 쓴다

### Requirement: 주소는 http나 https URL이어야 한다

공급자는 `endpoint`를 얻지 못하거나 그 값이 호스트가 있는 `http`·`https` URL이 아니면 리소스를 다루기 전에 설정 오류로 끝내야 한다(SHALL).

#### Scenario: 주소가 없다

- **GIVEN** `endpoint`도 `ORBIVISOR_SERVER`도 `OPL_SERVER`도 없다
- **WHEN** 공급자를 설정한다
- **THEN** 오류 `Missing endpoint`이고 글은 `set endpoint in the provider block or ORBIVISOR_SERVER`다

#### Scenario: 다른 스킴

- **WHEN** `endpoint`가 `ftp://x`다
- **THEN** 오류 `Cannot configure the Orbivisor client`이고 글은 `endpoint "ftp://x" is not an http(s) URL`이다

#### Scenario: 끝에 빗금이 있는 주소

- **WHEN** `endpoint`가 `https://node1.example.net:8006/`다
- **THEN** 끝의 빗금을 떼고 요청을 `https://node1.example.net:8006/api/v1` 아래로 보낸다

### Requirement: 서버 인증서는 준 CA나 시스템 루트로 확인한다

공급자는 지문으로 맞춰 볼 CA를 읽는 요청(다음 요구사항)을 뺀 모든 https 연결에서 `ca_pem`이나 지문으로 받아들인 CA가 있으면 그 CA로만, 없으면 시스템 루트로 서버 인증서를 확인하고,
TLS 1.2보다 낮은 연결을 쓰지 않아야 한다(SHALL).

#### Scenario: 클러스터 CA를 주지 않았다

- **GIVEN** 서버 인증서를 시스템 루트가 모르는 CA가 서명했고 `ca_pem`과 `ca_fingerprint`가 없다
- **WHEN** 공급자가 `GET /nodes`를 부른다
- **THEN** 인증서 확인에서 실패하고 요청은 오류로 끝난다

#### Scenario: 클러스터 CA를 줬다

- **GIVEN** 같은 서버이고 `ca_pem`에 그 CA가 있다
- **WHEN** 공급자가 요청을 보낸다
- **THEN** 연결된다

#### Scenario: PEM이 아닌 값

- **WHEN** `ca_fingerprint` 없이 `ca_pem`에 인증서가 없는 글을 준다
- **THEN** 설정 오류이고 글은 `ca_pem holds no PEM certificate`다

#### Scenario: 확인을 끄는 칸

- **WHEN** 공급자의 스키마를 읽는다
- **THEN** 칸은 `endpoint`·`api_token`·`ca_pem`·`ca_fingerprint`·`timeout`·`force_conflicts` 여섯이고 인증서 확인을 끄는 칸은 없다

### Requirement: 지문을 주면 그 지문의 CA만 받아들인다

공급자는 `ca_fingerprint`가 있으면 `ca_pem`(없으면 서버 인증서를 확인하지 않고 토큰도 싣지 않은 `GET /cluster/ca`로 읽은 CA)의 SHA-256 지문이 쉼표로 구분한 목록에 있을 때만 그 CA로 연결하고,
다르면 토큰을 보내기 전에 설정 오류로 끝내야 한다(SHALL).

#### Scenario: 지문이 맞는다

- **GIVEN** `ca_pem`이 없고 `ca_fingerprint`가 클러스터 CA의 지문이다
- **WHEN** 공급자를 설정한다
- **THEN** 서버에서 CA를 읽어 지문을 맞춰 본 뒤 그 CA로 서버 인증서를 확인하며 연결한다

#### Scenario: 지문이 다르다

- **WHEN** 읽은 CA의 지문이 `ca_fingerprint` 목록에 없다
- **THEN** 설정 오류이고 글은 `the cluster CA's fingerprint is <읽은 지문>, which ca_fingerprint does not list; if the cluster replaced its CA, check the new fingerprint and add it (comma separated)`다

#### Scenario: 지문의 꼴

- **WHEN** `ca_fingerprint`가 `nope`처럼 16진수 64자가 아니다
- **THEN** 설정 오류이고 글은 `ca_fingerprint "nope" is not sha256:<64 hex digits>`다
- **AND** 앞의 `sha256:`은 없어도 되고, 사이의 `:`과 대소문자는 가리지 않는다

#### Scenario: CA를 읽지 못한다

- **WHEN** `GET /cluster/ca`가 200이 아닌 상태(다른 주소로 돌리는 답 포함)로 답하거나 30초 안에 답을 시작하지 않는다
- **THEN** `cannot read the cluster CA`를 담은 설정 오류다. 답의 본문을 읽다가 끊긴 때도 설정 오류지만 이 글은 없다

#### Scenario: 교체할 CA의 지문도 지정했다

- **WHEN** `ca_pem` 없이 쉼표로 구분한 지문 여러 개를 주고 `GET /cluster/ca`의 인증서가 그중 하나와 일치한다
- **THEN** `GET /cluster/ca/next`로 새 CA를 읽어 그 지문도 목록에 있으면 두 CA를 함께 신뢰한다
- **AND** 다음 CA를 읽지 못하거나 그 지문이 목록에 없으면 검증한 현재 CA만 쓴다

#### Scenario: 현재 CA가 맞지 않는다

- **WHEN** 다음 CA의 지문은 맞지만 현재 CA의 지문은 목록에 없다
- **THEN** 토큰을 보내기 전에 실패한다. `ca_pem`을 직접 주면 그 인증서 하나의 지문을 확인하고 다음 CA를 더 읽지 않는다

### Requirement: 지문으로 고정하는 CA는 인증서 하나여야 한다

공급자는 `ca_fingerprint`가 있을 때 직접 주거나 각 경로에서 받은 CA의 PEM마다 `CERTIFICATE` 블록이 정확히 하나이고 다른 블록이나 뒤에 붙은 글이 없을 때만 받아들여야 한다(SHALL).

#### Scenario: 서버가 인증서 둘을 준다

- **GIVEN** 서버가 `GET /cluster/ca`에 지문이 맞는 CA와 다른 CA를 이어 붙여 답한다
- **WHEN** 공급자를 설정한다
- **THEN** `must be exactly one PEM certificate`를 담은 설정 오류이고 토큰은 그 서버로 가지 않는다

#### Scenario: ca_pem에 인증서가 둘이다

- **WHEN** `ca_pem`에 두 인증서를 넣고 첫 것의 지문을 `ca_fingerprint`에 준다
- **THEN** 같은 오류다

#### Scenario: 인증서 뒤에 다른 글이 있다

- **WHEN** 인증서 하나 뒤에 PEM이 아닌 글이 붙어 있다
- **THEN** 받아들이지 않는다

### Requirement: API 요청은 토큰과 도구 이름을 싣는다

공급자는 지문으로 맞춰 볼 CA를 읽는 `GET /cluster/ca`와 `GET /cluster/ca/next`를 뺀 모든 API 요청에 머리 `Orbivisor-Client: terraform/<공급자 판>`을 싣고, 토큰이 있으면 `Authorization: Bearer <토큰>`도 실어야 한다(SHALL).

#### Scenario: 판이 1.2.3인 공급자

- **GIVEN** 공급자의 판이 `1.2.3`이고 `api_token`이 있다
- **WHEN** `POST /apply`와 `GET /tasks/{id}`를 부른다
- **THEN** 두 요청 모두 `Orbivisor-Client: terraform/1.2.3`과 그 토큰의 `Authorization` 머리가 있다

#### Scenario: 판을 정하지 않고 빌드했다

- **WHEN** 판을 넣지 않고 빌드한 공급자가 요청을 보낸다
- **THEN** `Orbivisor-Client`는 `terraform/dev`다

#### Scenario: 토큰이 없다

- **WHEN** `api_token`을 어디에서도 얻지 못한다
- **THEN** 설정은 지나고 `Authorization` 머리 없이 요청을 보낸다

### Requirement: 서버의 오류는 문구와 상태와 코드로 보인다

공급자는 마지막으로 받은 답(다른 주소로 돌리는 답을 따라갔으면 그 뒤의 답)의 상태가 300 이상이면 성공으로 다루지 않고, 404가 아니면 서버의 `message`를 HTTP 상태와 `code`와 함께 진단에 보여야 한다(SHALL).

#### Scenario: 서버의 오류 본문

- **WHEN** 서버가 403과 `{"code": "forbidden", "message": "permission denied"}`로 답한다
- **THEN** 진단의 글은 `permission denied (403 forbidden)`이다

#### Scenario: JSON이 아닌 본문

- **WHEN** 앞단의 프록시가 502와 평문 `bad gateway`로 답한다
- **THEN** 진단의 글은 `bad gateway (502)`다

#### Scenario: 404

- **WHEN** 미리 보기가 404와 `message`로 답한다
- **THEN** 진단의 글은 `not found: <message>`이고 상태와 코드는 들지 않는다

#### Scenario: 어느 리소스의 오류인지

- **WHEN** VM `web01`의 미리 보기 요청이 오류로 끝난다
- **THEN** 진단의 제목은 `Orbivisor could not plan Vm web01`이다(적용은 `could not apply`, 읽기는 `could not read`, 지우기는 `could not delete`)

### Requirement: 수는 정확한 값으로 주고받는다

공급자는 정수를 부동소수로 바꾸지 않고 서버와 설정 사이에서 값 그대로 옮겨야 한다(SHALL).

#### Scenario: 큰 정수를 읽는다

- **WHEN** 서버의 매니페스트에 `"memory_mib": 9007199254740993`이 있다
- **THEN** 읽은 값은 `9007199254740993`이다

#### Scenario: 바이트 크기를 되돌린다

- **WHEN** Dynamic 칸의 `size = 1099511627776`과 `ratio = 0.5`를 JSON으로 바꾼다
- **THEN** `1099511627776`과 `0.5`다(지수 표기가 아니다)

### Requirement: 적용과 지우기는 timeout까지 기다린다

공급자는 적용 하나나 지우기 하나를 요청과 Task 기다리기를 합쳐 `timeout`(Go 기간, 기본 `20m`)까지만 기다리되 요청 하나는 어느 것이든 2분에 끊고, 그 안에 끝나지 않으면 오류로 끝내야 한다(SHALL).

#### Scenario: Task가 끝나지 않는다

- **GIVEN** `timeout = "5m"`이다
- **WHEN** 적용 Task가 5분이 지나도 `running`이다
- **THEN** `context deadline exceeded`를 담은 오류다(다음 읽기를 기다리던 때면 앞에 `waiting for task <id>:`가 붙는다). 공급자는 Task를 취소하지 않는다

#### Scenario: 기간의 꼴이 틀리다

- **WHEN** `timeout = "20"`이다
- **THEN** 칸 `timeout`의 오류 `Invalid timeout`이다

#### Scenario: 0으로 준 기간

- **WHEN** `timeout = "0s"`다
- **THEN** 한도가 없어지거나 바로 끝나지 않고 기본 20분을 쓴다

#### Scenario: 답하지 않는 요청

- **GIVEN** `timeout`이 2분보다 길다
- **WHEN** `POST /apply?dry_run=true`나 `POST /apply`, `DELETE /manifests/{kind}/{key}` 하나가 2분 동안 끝나지 않는다
- **THEN** `timeout`이 남았어도 그 요청을 끊고 계획이나 적용이나 지우기가 오류로 끝난다

### Requirement: 속성은 매니페스트 spec의 칸을 그대로 옮긴다

공급자는 다루는 매니페스트 종류(서버의 30종 가운데 21종)마다 리소스 `orbivisor_<종류>` 하나를 두고 `spec`의 맨 위 칸을 같은 이름의 속성으로 보이되, 문자열·정수·실수·참거짓·문자열 목록·문자열 맵이 아닌 칸은 서버의 JSON 꼴을 그대로 적는 Dynamic 속성으로 두어야 한다(SHALL).

#### Scenario: 공통 속성

- **WHEN** 리소스 21개의 스키마를 읽는다
- **THEN** 모두 `id`, `name`, `labels`와 그 종류의 spec 칸이 있다. VM에는 `state`가, 쓰기 전용 비밀에는 그 칸과 `<칸>_version`이 더 있다
- **AND** `folder`는 폴더·네트워크·라우터·유동 IP·보안 그룹·부하 분산기·VM 일곱에만 있다. 서버에 폴더 칸이 있는 `orbivisor_node_group`은 까닭을 적고 뺐다

#### Scenario: 안이 객체인 칸

- **WHEN** 설정에 `cpu = { cores = 2 }`와 `disks = [{ volume = "v1", bus = "virtio-blk" }]`를 적는다
- **THEN** 매니페스트의 `spec`에 같은 모양의 JSON으로 들어간다. 안쪽 칸의 이름과 값은 공급자가 아니라 서버가 본다

#### Scenario: 안쪽 칸의 null

- **WHEN** 처음 만드는 리소스의 Dynamic 칸 안에 `b = null`을 적는다
- **THEN** 문서에 `b`를 넣지 않는다

#### Scenario: 서버 스키마와 견주기

- **GIVEN** 환경 변수 `ORBIVISOR_OPENAPI`가 서버의 OpenAPI 문서를 가리킨다
- **WHEN** 공급자의 시험을 돌린다
- **THEN** 서버의 칸과 속성의 이름·타입 갈래·필수 여부가 다르면 그 목록과 함께 실패한다. 까닭을 적고 뺀 칸은 견주지 않는다

### Requirement: 리소스 id는 매니페스트 열쇠다

공급자는 리소스의 `id`를 서버의 UUID가 아니라 매니페스트 열쇠(이름, 폴더는 `<트리>:<경로>`, grant는 그 내용)로 두어야 한다(SHALL).

#### Scenario: 이름이 열쇠인 종류

- **WHEN** 폴더 `/prod`에 든 VM `web01`의 `id`를 셈한다
- **THEN** `web01`이다(폴더는 들지 않는다)

#### Scenario: 폴더

- **WHEN** `kind = "vm"`, `folder = "/prod"`, `name = "web"`인 `orbivisor_folder`의 `id`를 셈한다
- **THEN** `vm:/prod/web`이다

#### Scenario: grant

- **WHEN** 사용자 `alice`에게 `vm:/prod`의 `operator`를 주는 grant의 `id`를 셈한다
- **THEN** `user:alice operator vm:/prod`다. `propagate = false`면 뒤에 ` no-propagate`가 붙는다

#### Scenario: 만들기 전의 id

- **GIVEN** 새 리소스이고 칸의 값이 모두 알려져 있다
- **WHEN** `terraform plan`을 한다
- **THEN** 계획에 이미 `id`가 정해져 있어 다른 리소스가 그 값을 쓸 수 있다

### Requirement: 계획은 서버의 미리 보기를 부른다

공급자는 만들거나 제자리에서 바꾸는 리소스마다 `terraform plan`에서 문서 하나로 `POST /apply?dry_run=true`(`"manager": "terraform"`)를 부르고, 서버가 막는 바꿈이면 계획을 오류로 끝내야 한다(SHALL).

#### Scenario: 할당량을 넘는 VM

- **GIVEN** 폴더 `acc-small`의 할당량이 `{ vcpus = 1 }`이다
- **WHEN** 그 폴더에 `cpu = { cores = 2 }`인 VM을 더하고 `terraform plan`을 한다
- **THEN** 계획이 할당량 오류로 실패하고 아무것도 적용하지 않는다

#### Scenario: 함께 만드는 VM 둘

- **GIVEN** 할당량이 `{ vcpus = 4 }`인 폴더가 비어 있고, 설정이 그 폴더에 `cpu = { cores = 3 }`인 VM 둘을 더한다
- **WHEN** `terraform plan`을 한다
- **THEN** 미리 보기는 VM마다 문서 하나로 따로 불러 같은 실행이 만들 다른 VM을 셈에 넣지 않으므로 계획은 지난다. 합쳐서 넘는 것은 적용 때 서버가 막는다

#### Scenario: 바뀌지 않은 리소스

- **WHEN** 계획한 값이 상태와 같다
- **THEN** 그 리소스의 미리 보기를 부르지 않는다

#### Scenario: 지우는 리소스

- **WHEN** 계획이 리소스를 지우기로 했다
- **THEN** 미리 보기를 부르지 않는다. 서버의 거절은 적용 때 나온다

### Requirement: 값을 모르는 동안에는 미리 보기를 건너뛴다

공급자는 문서에 들어갈 값 가운데 아직 알려지지 않은 것(다른 리소스를 만든 뒤에야 정해지는 값)이 하나라도 있으면 그 리소스의 미리 보기를 부르지 않고 진단도 내지 않아야 한다(SHALL).

#### Scenario: 안쪽 값을 모른다

- **GIVEN** Dynamic 칸 안의 값 하나가 다른 리소스를 만든 뒤에야 정해진다
- **WHEN** `terraform plan`을 한다
- **THEN** 이 리소스에는 서버의 문제가 보이지 않고 계획은 이어진다

#### Scenario: 적용할 때도 모른다

- **WHEN** 적용하는 때에도 알려지지 않은 값이 남아 있다
- **THEN** 서버에 보내지 않고 오류 `Unknown value at apply`로 끝낸다

### Requirement: 서버 계획의 문제는 그 칸의 진단으로 보인다

공급자는 계획 때와 적용이 `plan_blocked`로 막힌 때 서버 계획의 문제마다 진단 하나를 내되 수준이 `warning`이면 경고로, 그 밖이면 오류로 내고, 문제의 경로가 맨 위 속성이나 폴더를 가리키면 그 속성에 붙여야 한다(SHALL).

#### Scenario: 칸이 있는 오류

- **GIVEN** 서버 계획에 코드 `lock_policy_decrease`, 경로 `immutability`, 수준 `error`인 문제가 있다
- **WHEN** 저장소 `st`의 계획을 진단으로 바꾼다
- **THEN** 속성 `immutability`의 오류 하나이고 제목은 `BackupStore "st": lock_policy_decrease`, 글은 서버의 문구 뒤에 ` (at immutability)`를 붙인 것이다

#### Scenario: 안쪽 칸과 폴더

- **WHEN** 문제의 경로가 `nics.0.network`이거나 `metadata.folder`다
- **THEN** 앞은 속성 `nics`에, 뒤는 속성 `folder`에 붙는다. 맞는 속성이 없으면 리소스 전체의 진단이다

#### Scenario: 다시 켜야 하는 바꿈

- **WHEN** 서버 계획의 단계에 `restart: true`가 있다
- **THEN** 계획은 막히지 않고 제목이 `restart needed`로 끝나는 경고가 나온다

#### Scenario: 적용 때 막힌다

- **WHEN** `POST /apply`가 409 `plan_blocked`로 답한다
- **THEN** `details`의 계획에 있는 문제를 같은 꼴의 진단으로 보이고 적용은 실패한다

#### Scenario: 성공한 적용의 경고

- **WHEN** 적용의 Task가 `succeeded`이고 답의 계획에 수준 `warning`인 문제가 있다
- **THEN** 같은 제목의 경고로 보이되 속성에 붙이지 않고 ` (at <경로>)`도 붙이지 않는다. `restart needed`는 적용에서 다시 알리지 않는다
- **AND** Task가 실패하면 이 경고 없이 Task의 오류만 나온다

### Requirement: 없는 참조는 계획에서만 경고다

공급자는 코드 `missing_reference`인 오류를 계획에서는 경고로 내리고 적용에서는 오류로 두어야 한다(SHALL).

#### Scenario: 같은 실행이 만들 폴더

- **GIVEN** 한 설정이 폴더 `acc-vm`과 `folder = "/acc-vm"`인 VM을 함께 만들고, 서버에는 아직 폴더가 없다
- **WHEN** `terraform plan`을 한다
- **THEN** VM에는 `If this Terraform run creates it, ignore this; apply checks again.`을 덧붙인 경고만 나오고 계획은 이어진다

#### Scenario: 적용 때도 없다

- **WHEN** 적용하는 때에도 그 참조가 없어 서버가 막는다
- **THEN** 같은 문제가 오류로 나오고 적용은 실패한다

#### Scenario: 참조가 없는 동안 보지 못한 검사

- **GIVEN** 같은 실행이 만들 폴더에 VM을 두는 설정이고, 그 VM은 할당량을 넘거나 만들 권한이 없다
- **WHEN** `terraform plan`을 한다
- **THEN** 서버는 없는 참조에서 멈춰 그 VM의 권한·할당량·용량·MAC/IP를 보지 않으므로 계획에는 `missing_reference` 경고만 나오고, 그 거절은 적용 때 처음 나온다

### Requirement: 만들기와 바꾸기는 문서 하나를 적용하고 Task를 기다린다

공급자는 만들기와 바꾸기에서 문서 하나와 `"manager": "terraform"`으로 `POST /apply`를 부르고, 받은 Task가 `succeeded`가 될 때까지 250ms 간격으로 `GET /tasks/{id}`를 읽어야 한다(SHALL).

#### Scenario: Task가 끝난다

- **GIVEN** 서버가 202와 Task `t1`을 주고 Task는 세 번째 읽기에서 `succeeded`다
- **WHEN** VM `web`을 만든다
- **THEN** Task를 세 번 읽은 뒤 성공으로 끝난다

#### Scenario: Task가 실패한다

- **WHEN** Task의 `state`가 `failed`이고 `error`가 있다
- **THEN** 적용은 `task <id>: <error>`를 담은 오류로 끝난다

#### Scenario: 계획과 적용 사이

- **WHEN** `terraform plan` 뒤에 `terraform apply`를 한다
- **THEN** 계획 때 받은 서버 계획의 id를 보내지 않고 문서를 다시 보내므로 서버가 그때의 상태로 다시 계획한다

#### Scenario: 한 칸만 바꾼다

- **GIVEN** VM `acc-web01`의 `memory_mib`가 256이다
- **WHEN** 512로 고쳐 적용한다
- **THEN** 그 VM만 제자리에서 바뀌고 함께 선언한 볼륨은 그대로다

### Requirement: 성공한 적용만 계획한 값을 상태에 적는다

공급자는 적용이 성공하면 서버에서 다시 읽지 않고 계획한 값과 매니페스트 열쇠를 상태에 적고, 실패하면 계획한 값을 적지 않아야 한다(SHALL).

#### Scenario: 서버가 채운 값

- **GIVEN** 설정의 NIC에 MAC이 없다
- **WHEN** VM을 만든다
- **THEN** 상태에는 설정에 적은 칸만 있고 서버가 고른 MAC은 없다
- **AND** 유동 IP의 `address`도 같다. 계산되는 속성은 `id`(grant는 `name`도)뿐이라 다른 리소스가 서버가 고른 값을 가리킬 수 없다

#### Scenario: 바꾸기가 실패한다

- **WHEN** 바꾸는 적용의 Task가 `failed`로 끝난다
- **THEN** 새 값을 상태에 적지 않는다

### Requirement: 설정에서 뺀 칸은 서버 기본값으로 되돌린다

공급자는 앞 상태에 있던 칸을 설정에서 빼면 그 칸을 JSON `null`로 보내고, 객체 안쪽의 칸도 같게 하되 목록은 통째로 보내야 한다(SHALL).

#### Scenario: 안쪽 칸을 뺀다

- **GIVEN** 앞의 값이 `{"cores":2,"model":"host","flags":{"a":true,"b":true},"list":[1,2]}`다
- **WHEN** `{"cores":2,"flags":{"a":true},"list":[1]}`로 바꾼다
- **THEN** 보내는 값은 `{"cores":2,"flags":{"a":true,"b":null},"list":[1],"model":null}`이다

#### Scenario: 처음부터 적지 않은 칸

- **WHEN** 앞 상태에도 설정에도 없는 칸이 있다
- **THEN** 문서에 넣지 않아 서버의 값이 그대로 남는다

### Requirement: 읽기는 선언한 칸만 견준다

공급자는 읽을 때 spec 칸과 `state`는 앞 상태에 있는 것만 서버의 지금 값으로 바꾸고, 선언하지 않은 spec 칸과 Dynamic 칸의 객체 안에 적지 않은 열쇠는 상태에 넣지 않아야 한다(SHALL).

#### Scenario: 서버가 채운 값은 다름이 아니다

- **GIVEN** 설정이 `cpu = { cores = 1 }`과 NIC의 `network`·`model`만 적었다
- **WHEN** 서버의 값에 `cpu.model`과 NIC의 `mac`이 더 있다
- **THEN** 상태는 선언한 값 그대로여서 계획에 바꿀 것이 없다

#### Scenario: 밖에서 바꾼 값

- **GIVEN** 보안 그룹의 `description`을 선언했다
- **WHEN** 웹에서 그 설명을 바꾼 뒤 `terraform plan`을 한다
- **THEN** 다름으로 보이고, 적용하면 선언한 값으로 돌아간다

#### Scenario: 서버에 없는 선언한 칸

- **WHEN** 선언한 안쪽 칸을 서버가 돌려주지 않는다
- **THEN** 상태에서 그 칸은 null이고 다음 계획이 그 칸을 다시 정하려 한다

#### Scenario: 목록에 더 생긴 원소

- **GIVEN** NIC 하나를 선언했다
- **WHEN** 밖에서 NIC를 하나 더 붙였다
- **THEN** 상태의 목록에 두 번째 원소가 통째로 들어가 다름으로 보인다

#### Scenario: 문자열 맵 칸

- **GIVEN** `orbivisor_node_group`에 `metadata = { rack = "r1" }`을 선언했다
- **WHEN** 밖에서 `metadata`에 `owner`를 더했다
- **THEN** 이 칸은 맵을 통째로 견주므로 상태에 `owner`도 들어가 다름으로 보인다

#### Scenario: 꼴이 바뀐 값

- **GIVEN** `ha = true`를 선언했다
- **WHEN** 서버의 `ha`가 `{"group": "g1"}`이다
- **THEN** 상태에 서버의 객체를 그대로 적어 다름으로 보인다

#### Scenario: 설정에 없는 폴더

- **GIVEN** `folder`를 적지 않은 VM이 서버에서 폴더 `/prod` 안에 있다
- **WHEN** 상태를 읽는다
- **THEN** spec 칸과 달리 선언하지 않았어도 상태의 `folder`는 `/prod`다

### Requirement: 밖에서 지운 객체는 상태에서 뺀다

공급자는 읽기에서 서버가 객체를 찾지 못하면 오류를 내지 않고 그 리소스를 상태에서 빼 다음 계획이 새로 만들게 해야 한다(SHALL).

#### Scenario: 밖에서 지운 보안 그룹

- **GIVEN** `orbivisor_security_group.sg`를 적용한 뒤 누군가 API로 그 그룹을 지웠다
- **WHEN** 같은 설정으로 `terraform apply`를 한다
- **THEN** 계획은 그 리소스를 만들기로 보이고 적용하면 다시 생긴다

#### Scenario: 다른 읽기 오류

- **WHEN** 읽기가 403이나 500으로 끝난다
- **THEN** 상태를 그대로 두고 오류로 끝난다

### Requirement: 레이블은 설정에 적은 것이 전부다

공급자는 객체의 레이블을 선언 여부와 관계없이 서버에서 모두 읽어 상태에 적고, 문서에는 설정의 레이블만 실어야 한다(SHALL).

#### Scenario: 밖에서 붙인 레이블

- **GIVEN** 설정에 `labels`가 없는 리소스에 누군가 레이블 `tier: web`을 붙였다
- **WHEN** `terraform plan`을 한다
- **THEN** 레이블을 떼는 바꿈으로 보인다. 서버가 붙인 `orbivisor.io/`로 시작하는 레이블은 매니페스트에 없어 보이지 않는다

#### Scenario: 레이블을 견주는 규칙

- **WHEN** 레이블이 다른 문서를 `"manager": "terraform"`으로 보낸다
- **THEN** 서버가 선언하지 않은 레이블을 뗀다(`declarative-compare`)

### Requirement: 이름과 폴더가 바뀌면 새로 만들고 데이터가 있는 종류의 spec은 바꿔 만들지 않는다

공급자는 `name`이나 `folder`, 그 종류의 표가 다시 만들기로 표시한 칸이 바뀌면 리소스를 다시 만들기로 계획하고, VM·볼륨·백업 저장소의 spec 칸에는 그 표시를 두지 않아야 한다(SHALL).

#### Scenario: 이름을 바꾼다

- **WHEN** 배치 규칙의 `name`을 바꾼다
- **THEN** 그 자리에서 이름을 바꾸지 않고 리소스를 다시 만들기로 계획한다

#### Scenario: 볼륨의 풀을 바꾼다

- **GIVEN** 볼륨 `data`가 풀 `local`에 있다
- **WHEN** 설정의 `pool`을 `other`로 바꾼다
- **THEN** 다시 만들기가 아니라 바꾸기로 계획하고, 서버의 미리 보기가 막는 까닭을 계획의 오류로 보인다

#### Scenario: grant의 칸

- **WHEN** grant의 `role`을 바꾼다
- **THEN** 다시 만들기로 계획한다. grant는 모든 spec 칸에 그 표시가 있다

#### Scenario: 밖에서 폴더를 옮긴다

- **GIVEN** VM `web01`의 설정이 `folder = "/prod"`다
- **WHEN** 누군가 그 VM을 폴더 `/stage`로 옮기거나 폴더 `prod`의 이름을 `stage`로 바꾼 뒤 `terraform plan`을 한다
- **THEN** 상태의 `folder`가 `/stage`로 읽혀 설정과 다르므로 VM을 다시 만들기로 계획한다. 설정의 경로를 함께 고치면 다름이 없다(속성 `folder`의 설명이 이렇게 안내한다)

### Requirement: 쓰기 전용 비밀은 상태에 남기지 않는다

공급자는 비밀을 쓰기 전용 속성(`…_wo`)으로 받아 만들 때와 `…_wo_version`이 바뀔 때만 서버에 보내고 상태에는 적지 않아야 한다(SHALL).

#### Scenario: 만들 때

- **WHEN** `cloud_init_password_wo`와 `cloud_init_password_wo_version = 1`을 준 VM을 만든다
- **THEN** 서버에는 비밀번호가 저장되고 상태의 어느 속성에도 그 값이 없다

#### Scenario: 판을 올리지 않고 값만 바꾼다

- **WHEN** `…_wo`의 값만 바꾸고 `…_wo_version`은 그대로 둔다
- **THEN** 새 값을 보내지 않고 서버에 저장된 값이 남는다

#### Scenario: 판을 올린다

- **WHEN** `…_wo_version`을 1에서 2로 바꾼다
- **THEN** 바꾸기로 계획하고 계획의 미리 보기와 적용의 요청에 모두 지금의 `…_wo` 값을 싣는다(만들 때도 같다)

#### Scenario: 비밀만 준다

- **GIVEN** `encryption` 없이 `encryption_key_wo`와 `encryption_key_wo_version = 1`만 준 `orbivisor_backup_store`가 있다
- **WHEN** 적용한다
- **THEN** 비밀이 들 객체를 만들어 `encryption.key`로 보내므로 저장소는 암호화된다

#### Scenario: 비밀 칸을 뺀다

- **WHEN** 비밀이 드는 객체(`cloud_init`)는 두고 설정에서 `cloud_init_password_wo`만 뺀다
- **THEN** 비밀을 지우라는 값을 보내지 않아 서버의 비밀번호가 남는다. 밖에서 바꾼 비밀번호도 계획에 보이지 않는다

### Requirement: 보통 칸에 적은 비밀은 설정 검사에서 거절한다

공급자는 쓰기 전용 속성이 있는 비밀을 Dynamic 칸 안에 값으로 적으면 그 칸의 설정 오류로 끝내고 쓸 속성을 알려야 한다(SHALL).

#### Scenario: cloud_init 안의 비밀번호

- **WHEN** `cloud_init = { user = "rocky", password = "<비밀번호>" }`를 적는다
- **THEN** 속성 `cloud_init`의 오류 `Secret in a plain attribute`이고, 글은 값이 Terraform 상태에 저장된다는 것과 `cloud_init_password_wo`를 쓰라는 것을 알린다

#### Scenario: 비밀 참조

- **WHEN** 같은 자리에 값 대신 객체(저장한 값을 가리키는 참조)를 적는다
- **THEN** 이 검사는 막지 않는다

### Requirement: 지우기는 매니페스트 하나를 지우고 이미 없으면 성공이다

공급자는 리소스를 지울 때 `DELETE /manifests/{kind}/{key}`를 부르고, 답에 Task가 있으면 끝날 때까지 기다리며, 객체가 이미 없으면 성공으로 끝내야 한다(SHALL).

#### Scenario: 이미 없는 객체

- **WHEN** 지우기가 404로 답을 받는다
- **THEN** 오류 없이 끝나고 리소스는 상태에서 빠진다

#### Scenario: Task가 있는 지우기

- **WHEN** 볼륨을 지워 답에 `task`가 있다
- **THEN** 그 Task가 `succeeded`가 된 뒤에 끝난다

#### Scenario: 서버가 거절한다

- **WHEN** 붙어 있는 볼륨을 지워 서버가 409로 답한다
- **THEN** `Orbivisor could not delete Volume <이름>` 오류로 끝나고 리소스는 상태에 남는다

### Requirement: 가져오기는 열쇠나 id를 받는다

공급자는 `terraform import`의 글이나 `import` 블록의 정체성 칸 `key`로 매니페스트 열쇠와 서버의 id를 모두 받고,
읽은 뒤에는 이름이나 폴더 경로가 열쇠인 종류의 상태 `id`를 그 열쇠로 적어야 한다(SHALL).

#### Scenario: 서버의 id로 가져온다

- **GIVEN** VM `acc-web01`이 있다
- **WHEN** 그 VM의 UUID로 가져온다
- **THEN** 상태의 `id`는 `acc-web01`이고 `folder`는 `/acc-vm`이다

#### Scenario: 폴더를 가져온다

- **WHEN** 열쇠 `vm:/acc-vm`으로 `orbivisor_folder`를 가져온다
- **THEN** 가져온 상태가 적용한 상태와 같다

#### Scenario: 열쇠가 없다

- **WHEN** 빈 글로 가져온다
- **THEN** 오류 `Missing import key`다

#### Scenario: 서버에 없는 열쇠

- **WHEN** 서버에 없는 이름으로 가져온다
- **THEN** 공급자는 오류를 내지 않고 이어지는 읽기에서 상태를 비운다. 사용자가 보는 글은 Terraform이 정한다

#### Scenario: 가져온 뒤 바꿀 것이 없다

- **WHEN** 가져온 리소스의 계획에 다름이 없다
- **THEN** 가져오기는 서버를 읽기만 하므로 관리 레이블 `orbivisor.io/managed-by=terraform`이 붙지 않는다. 그 레이블은 다음 적용에서 서버가 붙이고, 그때까지 다른 도구의 바꿈은 `managed_elsewhere`로 막히지 않는다

### Requirement: 가져온 상태에는 빈 값과 서버가 채운 주소와 비밀을 넣지 않는다

공급자는 가져올 때 서버의 spec 칸을 모두 상태에 넣되 빈 값(`null`·`false`·빈 글·빈 목록·빈 객체), 서버가 채운 VM NIC의 MAC·IP와 유동 IP의 주소,
쓰기 전용 속성이 있는 비밀의 참조는 빼야 한다(SHALL).

#### Scenario: VM을 가져온다

- **GIVEN** 서버의 spec에 `ha: false`, 빈 `disks`, `mac`과 `ips`가 있는 NIC, 비밀번호 참조가 든 `cloud_init`이 있다
- **WHEN** 그 VM을 가져온다
- **THEN** 상태에는 `cloud_init.user`, `cpu`, NIC의 `network`만 남고 `ha`·`disks`·`mac`·`ips`·비밀번호는 없다

#### Scenario: 비밀만 있던 객체

- **WHEN** `cloud_init`에 비밀번호 참조만 있다
- **THEN** 빈 객체를 남기지 않고 `cloud_init`도 뺀다

#### Scenario: 기본값과 같은 수와 참

- **WHEN** 서버의 값이 `0`이거나 `true`다
- **THEN** 빼지 않으므로, 설정에 그 칸이 없으면 다음 계획에 다름으로 보인다

### Requirement: force_conflicts는 계획과 적용에 함께 싣는다

공급자는 `force_conflicts`가 참이면 미리 보기와 적용의 요청 모두에 `"force_conflicts": true`를 싣고, 아니면 다른 관리자의 객체라는 서버의 거절을 오류로 보여야 한다(SHALL).

#### Scenario: 적용 묶음이 관리하는 객체

- **GIVEN** 적용 묶음 `web`이 관리하는 VM을 설정에 적었고 `force_conflicts`가 없다
- **WHEN** VM의 칸을 바꾸는 `terraform plan`을 한다
- **THEN** 서버의 `managed_elsewhere`가 계획의 오류로 나온다

#### Scenario: 넘겨받는다

- **GIVEN** 같은 설정에 `force_conflicts = true`가 있다
- **WHEN** 적용한다
- **THEN** 두 요청 모두 `force_conflicts`가 참이다. 관리 레이블을 옮기는 규칙은 `declarative-compare`가 정한다

### Requirement: 데이터 소스는 같은 연결로 읽고 없으면 오류다

공급자의 데이터 소스는 리소스와 같은 주소·토큰·CA로 서버를 읽기만 하고, 대상을 찾지 못하거나 읽지 못하면 오류로 끝내야 한다(SHALL).

#### Scenario: 읽는다

- **WHEN** `data.orbivisor_network`로 있는 네트워크의 이름을 준다
- **THEN** 계산된 속성이 채워지고 서버의 상태는 바뀌지 않는다

#### Scenario: 없는 이름

- **WHEN** 없는 네트워크 `nope`을 준다
- **THEN** 리소스의 읽기와 달리 빈 값으로 두지 않고 오류 `Cannot read network nope`으로 끝난다

## 구현 근거 (코드 앵커)

| 요구사항 | 코드 | 시험 | 근거 |
|---|---|---|---|
| 공급자 설정은 칸, 새 환경 변수, 옛 환경 변수 차례로 정한다 | `terraform/internal/provider/provider.go::envOr` `terraform/internal/provider/provider.go::legacyEnv` `terraform/internal/provider/provider.go::Configure` | `terraform/internal/provider/provider_test.go::TestLegacyEnv` `terraform/internal/provider/provider_test.go::TestEnvOr` | 시험 |
| 주소는 http나 https URL이어야 한다 | `terraform/internal/provider/provider.go::Configure` `terraform/internal/client/client.go::New` | `terraform/internal/client/client_test.go::TestFingerprintPin` `terraform/internal/client/client_test.go::TestTwoFingerprints` | 시험 |
| 서버 인증서는 준 CA나 시스템 루트로 확인한다 | `terraform/internal/client/client.go::New` `terraform/internal/provider/provider.go::Schema` | `terraform/internal/client/client_test.go::TestFingerprintPin` `terraform/internal/client/client_test.go::TestTwoFingerprints` `terraform/internal/client/client_test.go::TestApplyWaitsForTheTaskAndSendsHeaders` | 시험 |
| 지문을 주면 그 지문의 CA만 받아들인다 | `terraform/internal/client/client.go::New` `terraform/internal/client/client.go::fetchCA` `terraform/internal/client/client.go::parseFingerprint` `terraform/internal/client/client.go::pinnedCA` `terraform/internal/client/client.go::checkPin` | `terraform/internal/client/client_test.go::TestFingerprintPin` `terraform/internal/client/client_test.go::TestTwoFingerprints` | 시험 |
| 지문으로 고정하는 CA는 인증서 하나여야 한다 | `terraform/internal/client/client.go::Fingerprint` `terraform/internal/client/client.go::New` | `terraform/internal/client/client_test.go::TestFingerprintPinRejectsABundle` | 시험 |
| API 요청은 토큰과 도구 이름을 싣는다 | `terraform/internal/client/client.go::do` `terraform/internal/client/client.go::fetchCA` `terraform/internal/provider/provider.go::Configure` `terraform/main.go` | `terraform/internal/client/client_test.go::TestApplyWaitsForTheTaskAndSendsHeaders` | 시험 |
| 서버의 오류는 문구와 상태와 코드로 보인다 | `terraform/internal/client/client.go::do` `terraform/internal/client/client.go::Error` `terraform/internal/resources/resource.go::ModifyPlan` `terraform/internal/resources/resource.go::apply` | — | 코드 |
| 수는 정확한 값으로 주고받는다 | `terraform/internal/client/client.go::do` `terraform/internal/resources/convert.go::toJSON` `terraform/internal/resources/convert.go::numberJSON` `terraform/internal/resources/convert.go::fromJSON` | `terraform/internal/client/client_test.go::TestFailedTaskAndBlockedPlan` `terraform/internal/resources/convert_test.go::TestJSONRoundTrip` `terraform/internal/resources/convert_test.go::TestToJSONTypedAndUnknown` | 시험 |
| 적용과 지우기는 timeout까지 기다린다 | `terraform/internal/provider/provider.go::Configure` `terraform/internal/client/client.go::ApplyOne` `terraform/internal/client/client.go::DeleteManifest` `terraform/internal/client/client.go::WaitTask` `terraform/internal/client/client.go::New` | — | 코드 |
| 속성은 매니페스트 spec의 칸을 그대로 옮긴다 | `terraform/internal/resources/resource.go::Schema` `terraform/internal/resources/resource.go::fieldAttribute` `terraform/internal/resources/kinds.go::Kind` `terraform/internal/resources/convert.go::mapJSON` | `terraform/internal/resources/schema_test.go::TestSchemasMatchTheServer` `terraform/internal/resources/schema_test.go::TestSchemasAreValid` `terraform/internal/resources/convert_test.go::TestToJSONTypedAndUnknown` | 시험 |
| 리소스 id는 매니페스트 열쇠다 | `terraform/internal/resources/kinds.go::Key` `terraform/internal/resources/kinds.go::grantKey` `terraform/internal/resources/resource.go::ModifyPlan` `terraform/internal/resources/resource.go::apply` | `terraform/internal/resources/convert_test.go::TestKeys` `terraform/internal/provider/acc_test.go::TestAccVmLifecycle` `terraform/internal/provider/acc_test.go::TestAccAccess` | 시험 |
| 계획은 서버의 미리 보기를 부른다 | `terraform/internal/resources/resource.go::ModifyPlan` `terraform/internal/client/client.go::PlanOne` | `terraform/internal/provider/acc_test.go::TestAccQuotaAtPlan` `terraform/internal/provider/acc_test.go::TestAccBackupStoreLockPolicy` | 시험 |
| 값을 모르는 동안에는 미리 보기를 건너뛴다 | `terraform/internal/resources/resource.go::ModifyPlan` `terraform/internal/resources/resource.go::buildDoc` `terraform/internal/resources/resource.go::apply` `terraform/internal/resources/convert.go::toJSON` | — | 코드 |
| 서버 계획의 문제는 그 칸의 진단으로 보인다 | `terraform/internal/resources/resource.go::planDiagnostics` `terraform/internal/resources/resource.go::attrPath` `terraform/internal/resources/resource.go::apply` `terraform/internal/client/client.go::BlockedPlan` | `terraform/internal/resources/plan_test.go::TestLockPolicyDecreaseIsAPlanErrorOnTheAttribute` `terraform/internal/client/client_test.go::TestFailedTaskAndBlockedPlan` | 시험 |
| 없는 참조는 계획에서만 경고다 | `terraform/internal/resources/resource.go::planDiagnostics` `terraform/internal/resources/resource.go::apply` `crates/orbivisor-api/src/declarative/plan.rs::plan_doc` | — | 코드 |
| 만들기와 바꾸기는 문서 하나를 적용하고 Task를 기다린다 | `terraform/internal/client/client.go::ApplyOne` `terraform/internal/client/client.go::WaitTask` `terraform/internal/resources/resource.go::Create` `terraform/internal/resources/resource.go::Update` | `terraform/internal/client/client_test.go::TestApplyWaitsForTheTaskAndSendsHeaders` `terraform/internal/provider/acc_test.go::TestAccVmLifecycle` | 시험 (실기 미확인) |
| 성공한 적용만 계획한 값을 상태에 적는다 | `terraform/internal/resources/resource.go::apply` | — | 코드 |
| 설정에서 뺀 칸은 서버 기본값으로 되돌린다 | `terraform/internal/resources/convert.go::removedKeys` `terraform/internal/resources/resource.go::buildDoc` | `terraform/internal/resources/convert_test.go::TestRemovedKeysResetToDefaults` | 시험 |
| 읽기는 선언한 칸만 견준다 | `terraform/internal/resources/resource.go::fromManifest` `terraform/internal/resources/convert.go::project` `terraform/internal/resources/convert.go::liveOr` `terraform/internal/resources/resource.go::typed` | `terraform/internal/resources/convert_test.go::TestProjectFollowsTheDeclaredShape` `terraform/internal/resources/convert_test.go::TestProjectKeepsPrimitivesAndTypeChanges` `terraform/internal/provider/acc_test.go::TestAccVmLifecycle` | 시험 |
| 밖에서 지운 객체는 상태에서 뺀다 | `terraform/internal/resources/resource.go::Read` `terraform/internal/client/client.go::GetManifest` | `terraform/internal/provider/acc_test.go::TestAccVmLifecycle` `terraform/internal/client/client_test.go::TestFailedTaskAndBlockedPlan` | 시험 |
| 레이블은 설정에 적은 것이 전부다 | `terraform/internal/resources/resource.go::fromManifest` `terraform/internal/resources/resource.go::buildDoc` `crates/orbivisor-api/src/declarative/kinds/mod.rs::manifest_of` | — | 코드 |
| 이름과 폴더가 바뀌면 새로 만들고 데이터가 있는 종류의 spec은 바꿔 만들지 않는다 | `terraform/internal/resources/resource.go::Schema` `terraform/internal/resources/resource.go::fieldAttribute` `terraform/internal/resources/resource.go::fromManifest` `terraform/internal/resources/kinds.go::Field` | — | 코드 |
| 쓰기 전용 비밀은 상태에 남기지 않는다 | `terraform/internal/resources/resource.go::Schema` `terraform/internal/resources/resource.go::buildDoc` `terraform/internal/resources/resource.go::setPath` `terraform/internal/resources/resource.go::fromManifest` `terraform/internal/resources/kinds.go::Secret` | `terraform/internal/provider/acc_test.go::TestAccVmLifecycle` `terraform/internal/provider/acc_test.go::TestAccBackups` | 시험 |
| 보통 칸에 적은 비밀은 설정 검사에서 거절한다 | `terraform/internal/resources/resource.go::ValidateConfig` `terraform/internal/resources/resource.go::getPath` | — | 코드 |
| 지우기는 매니페스트 하나를 지우고 이미 없으면 성공이다 | `terraform/internal/resources/resource.go::Delete` `terraform/internal/client/client.go::DeleteManifest` | `terraform/internal/client/client_test.go::TestFailedTaskAndBlockedPlan` `terraform/internal/provider/acc_test.go::TestAccVmLifecycle` | 시험 |
| 가져오기는 열쇠나 id를 받는다 | `terraform/internal/resources/resource.go::ImportState` `terraform/internal/resources/resource.go::IdentitySchema` `terraform/internal/resources/resource.go::Read` `terraform/internal/resources/resource.go::fromManifest` `crates/orbivisor-api/src/declarative/plan.rs::labels_of` | `terraform/internal/provider/acc_test.go::TestAccVmLifecycle` `terraform/internal/provider/acc_test.go::TestAccAccess` | 시험 |
| 가져온 상태에는 빈 값과 서버가 채운 주소와 비밀을 넣지 않는다 | `terraform/internal/resources/resource.go::minimal` `terraform/internal/resources/resource.go::strip` `terraform/internal/resources/resource.go::deletePath` | `terraform/internal/resources/convert_test.go::TestMinimalImport` `terraform/internal/resources/gpu_test.go::TestMinimalImportKeepsGpus` `terraform/internal/provider/acc_test.go::TestAccVmLifecycle` | 시험 |
| force_conflicts는 계획과 적용에 함께 싣는다 | `terraform/internal/provider/provider.go::Configure` `terraform/internal/client/client.go::PlanOne` `terraform/internal/client/client.go::ApplyOne` | — | 코드 |
| 데이터 소스는 같은 연결로 읽고 없으면 오류다 | `terraform/internal/datasources/datasources.go::Configure` `terraform/internal/datasources/datasources.go::get` `terraform/internal/datasources/datasources.go::Read` | `terraform/internal/provider/acc_test.go::TestAccDataSources` | 시험 |

## 확인 메모

- **계보**: 설계 `docs/superpowers/specs/2026-11-25-declarative-design.md` §10과 §18 "스테이지 5"·"리뷰 1"(CA 지문은 인증서 하나만), 계획 73이 공급자를 만들었다. 계획 74가 환경 변수의 새 이름과 옛 이름의 경고를
  넣었다. 계획 78·82·94·107 등은 종류와 칸을 더했고 공통 틀은 바꾸지 않았다. 계획 102의 옛 열쇠(`vm:/경로`)는 서버가 받아 준다(`folders`·`manifest-export`).
- **시험이 도는 조건**: `terraform/internal/provider/acc_test.go`의 수용 시험은 환경 변수 `TF_ACC`가 있을 때만 돈다(`main_test.go`가 개발 서버 `orbivisor-devserver`를 띄우거나 `ORBIVISOR_SERVER`의 서버를 쓴다).
  `TestSchemasMatchTheServer`는 `ORBIVISOR_OPENAPI`가 없으면 건너뛰고, 그때 남는 `TestSchemasAreValid`는 리소스 수와 속성 수만 본다. 둘을 terraform 1.17.2와 OpenTofu 1.13.9로 돌리는 CI의 `terraform` 작업은 2026-12-20부터 손으로
  시작할 때만 돌고(`workflow_dispatch`), 커밋마다 쓰는 `scripts/test-all.sh`에는 Go 시험이 없다. 근거가 수용 시험뿐인 요구사항은 넷이다: "계획은 서버의 미리 보기를 부른다", "쓰기 전용 비밀은 상태에 남기지 않는다", "가져오기는 열쇠나 id를 받는다",
  "데이터 소스는 같은 연결로 읽고 없으면 오류다". 이 스펙을 쓰고 고치며 시험을 돌리지 않았다.
- **배포**: 레지스트리에 올리지 않아 직접 빌드한 실행 파일을 `dev_overrides`로 쓴다. 안내서는 쓰기 전용 칸 때문에 Terraform 1.11 이상이 필요하다고 한다(저장소 밖의 사실이라 확인하지 않았다).
- **저장소 밖에 달린 것**: 실패한 적용 뒤에 앞 상태가 남는 것, 다시 만들기의 차례, 모르는 값의 전파는 Terraform과 terraform-plugin-framework가 정한다. 보통 요청의 클라이언트에는 다른 주소로 돌리는 답을 막는 설정이 없어 따라가는 규칙은 Go 표준
  라이브러리의 것이다(막는 것은 지문으로 맞춰 볼 CA를 읽는 요청뿐). 같은 라이브러리의 PEM 읽기에 기대므로 인증서 앞에 붙은 PEM이 아닌 글은 거절되지 않는 것으로 보인다(뒤에 붙은 글은 코드가 거절한다).
- **실기 미확인의 까닭**: 계획 73의 실행 기록이 Terraform으로 VM을 만드는 것은 실험실에서 돌리지 않았고 GitHub 작업(가짜 하이퍼바이저의 개발 서버)이 맡았다고 적었다.
- **문서와 코드의 차이**:
  - `docs/guide/declarative.md` "리소스 열여덟"과 한계 절 — 리소스가 열여덟이다 — 스물하나다. 목록에 `orbivisor_network_zone`·`orbivisor_node_group`·`orbivisor_gpu_pool`이 없다. 앵커 `terraform/internal/resources/kinds.go`.
  - `docs/guide/declarative.md` "칸 모양" — 설정에 없는 칸은 상태에도 없다 — `folder`는 설정에 없어도 서버의 경로가 상태에 들어가 다름이 된다(레이블은 같은 절이 따로 설명한다). 앵커 `terraform/internal/resources/resource.go::fromManifest`.
  - `docs/guide/declarative.md` "칸 모양" — 타입이 있는 속성은 문자열·정수·참거짓·문자열 목록이다 — 문자열 맵도 있다(`orbivisor_node_group`의 `metadata`). 앵커 `terraform/internal/resources/resource.go::fieldAttribute`.
  - `docs/guide/development.md` "Terraform 공급자 시험" — 수용 시험이 여덟이다 — 아홉이다(백업 저장소의 잠금 정책 시험이 빠졌다). 앵커 `terraform/internal/provider/acc_test.go`.
  - 설계 §10.2 CRUD — 적용한 뒤 `GET /manifests/{kind}/{id}`로 상태를 채운다 — 다시 읽지 않고 계획한 값을 적는다. 앵커 `terraform/internal/resources/resource.go::apply`.
  - `terraform/docs/resources/vm.md`와 `security_group.md` — 속성 목록에 VM의 `hardened`·`confidential`과 보안 그룹의 `folder`가 없다 — 공급자에는 있다(`D-1239`와 같은 꼴). 앵커 `terraform/internal/resources/kinds.go`.
  - `terraform/main.go`의 `version` 주석 — 판은 릴리스 빌드가 넣는다 — 저장소에 그 빌드가 없고 안내서의 빌드 명령도 판을 넣지 않아 `Orbivisor-Client`는 `terraform/dev`가 된다. 앵커 `terraform/main.go`.
- **시험이 없는 시나리오**(근거가 `시험`인 요구사항 안에서 코드로만 확인):
  - 공급자 설정은 …: "환경 변수가 없는 칸", 새 이름이 빈 글자인 때. 시험은 진짜 이름 대신 시험용 이름을 쓴다.
  - 주소는 …: "주소가 없다", "끝에 빗금이 있는 주소". "다른 스킴"은 오류가 난다는 것만 본다.
  - 서버 인증서는 …: "PEM이 아닌 값", "확인을 끄는 칸", TLS 1.2.
  - 지문을 주면 …: "CA를 읽지 못한다", 지문의 `:`과 대소문자.
  - API 요청은 …: "판을 정하지 않고 빌드했다", "토큰이 없다", CA를 읽는 요청에 머리가 없는 것.
  - 속성은 …: 값이 문서의 `spec`에 들어가는 것(값 바꾸기 함수만 본다), `folder`가 있는 종류.
  - 리소스 id는 …: "만들기 전의 id".
  - 계획은 …: "함께 만드는 VM 둘", "바뀌지 않은 리소스", "지우는 리소스".
  - 서버 계획의 문제는 …: "안쪽 칸과 폴더", "다시 켜야 하는 바꿈", "성공한 적용의 경고", 수준 `warning`, 글 끝의 ` (at …)`. "적용 때 막힌다"는 오류에서 계획을 꺼내는 것까지만 본다.
  - 만들기와 바꾸기는 …: "Task가 실패한다"(`TestFailedTaskAndBlockedPlan`은 이름과 달리 실패한 Task를 보지 않는다), "계획과 적용 사이", 250ms 간격(시험은 1ms로 바꿔 돈다).
  - 설정에서 뺀 칸은 …: "처음부터 적지 않은 칸", 맨 위 칸을 `null`로 보내는 것(시험은 안쪽 칸의 함수만 본다).
  - 읽기는 …: "문자열 맵 칸", "설정에 없는 폴더".
  - 밖에서 지운 객체는 …: "다른 읽기 오류".
  - 쓰기 전용 비밀은 …: "판을 올리지 않고 값만 바꾼다", "판을 올린다", "비밀 칸을 뺀다".
  - 지우기는 …: "Task가 있는 지우기", "서버가 거절한다".
  - 가져오기는 …: "열쇠가 없다", "서버에 없는 열쇠", "가져온 뒤 바꿀 것이 없다", `import` 블록의 정체성 칸.
  - 가져온 상태에는 …: 유동 IP의 주소, "기본값과 같은 수와 참".
  - 데이터 소스는 …: "없는 이름", 서버의 상태가 바뀌지 않는 것.
- **다루지 않는 것**:
  - 종류마다의 칸·필수 여부·다시 만들기 표시 — 그 `tf:` 항목을 가진 스펙: `vm-config`(전원 `state`와 템플릿 VM 지우기 포함), `volumes`, `networks`, `network-zones`, `sdn-routers`, `floating-ips`, `security-groups`, `load-balancers`,
    `folders`, `permissions`, `placement-rules`, `node-groups`, `gpu-pools`, `ha-groups`, `ha-checks`, `backup-jobs`, `backup-stores`, `acme-certificates`, `alert-rules`, `hardware-health`. 데이터 소스는 `nodes`, `storage-pools`, `image-library`,
    `templates-clones`, `networks`, `folders`
  - 서버의 계획·적용·Task `apply` — `declarative-apply`. 견주기, 레이블과 관리자 충돌 — `declarative-compare`. `GET`·`DELETE /manifests/{kind}/{key}` — `manifest-export`
  - 이력의 출처 `terraform` — `config-history`. 토큰 — `api-tokens`. Task의 읽기 권한 — `tasks`. 옛 이름의 CLI 쪽 — `node-layout`
- **남은 의문**(모두 코드로만 확인, 재현하지 않음):
  - 차이 대장에 이미 있는 것: `Q-17`(적용을 시작한 토큰이 그 Task를 읽지 못할 수 있다 — 공급자도 Task를 읽다가 오류로 끝난다), `Q-35`(지워진 객체의 Task를 좁은 권한으로 읽지 못한다 — 볼륨 지우기도 같은 꼴이라 지워졌는데 오류로 끝날 수
    있다), `Q-1662`(grant의 404), `Q-1229`·`Q-1308`·`Q-1376`(다시 만들기 표시가 없는 칸), `Q-1240`(라우터의 `policies` 속성이 없다), `Q-767`(폴더 데이터 소스), `Q-1657`·`Q-1658`(켜진 VM을 끄고 지우는 길의 권한과 차례).
  - 결함 의심: 끄는 데 2분이 넘게 걸리는 켜진 VM은 첫 지우기가 오류로 끝난다. 지금 동작 — 서버는 `DELETE /manifests/{kind}/{key}` 요청 안에서 VM이 꺼지기를 600초까지 기다리는데 공급자는 요청 하나를 2분에 끊는다. 노드는 종료를 청한 지
    `acpi_timeout_secs`(기본 60초) 뒤 강제로 끄므로 기본 설정에서는 게스트가 종료를 무시해도 보통 걸리지 않는다. 걸리는 때는 이 값을 2분 가까이나 그 위로 늘린 노드, QMP를 붙잡는 작업(메모리 스냅샷 등)이 도는 VM, 노드가 상태를 알리지 못하는 때다. 원하는
    전원은 이미 꺼짐으로 저장돼 있어 VM이 꺼진 다음 다시 지우면 된다. 의심하는 까닭 — `timeout`의 설명은 지우기 하나를 기본 20분까지 기다린다고 한다. 연결이 끊긴 뒤 서버의 처리기가 이어 도는지는 확인하지 못했다. 앵커
    `terraform/internal/client/client.go::New`, `crates/orbivisor-api/src/declarative/kinds/vm.rs::STOP_WAIT`, `crates/orbivisor-reconciler/src/worker.rs::reconcile`.
  - 결함 의심: 바꿔 만들기 계획에서도 서버의 미리 보기를 불러 계획이 막힐 수 있다. 지금 동작 — 건너뛰는 조건은 `ModifyPlan`의 답에 든 `RequiresReplace`가 비지 않은 것과 앞 상태가 있는 것뿐이다. 프레임워크가 속성의 표시를 그 답에 미리
    채워 주지 않거나 Terraform이 앞 상태를 비워 계획을 다시 부르면, 열쇠가 그대로인 바꿈(폴더, 네트워크 `vlan`, 유동 IP·부하 분산기 `network`, 영역 `backing`)은 옛 객체와 견줘 `immutable`로 막힌다. 의심하는 까닭 — 주석과 설계는 바꿔 만들 때
    미리 보기를 건너뛴다고 하고, 바꿔 만들기를 돌리는 시험이 없다. 프레임워크와 Terraform의 동작은 저장소 밖이라 확인하지 못했다. 앵커 `terraform/internal/resources/resource.go::ModifyPlan`.
  - 결함 의심: 이미 있는 객체를 만들기로 넘겨받는다. 지금 동작 — 상태에 없는 리소스의 이름이 서버에 이미 있으면 서버 계획은 `update`인데 공급자는 단계의 `action`을 보지 않아, 관리자가 없는 객체면 알리지 않고 설정대로 바꾸고 선언하지 않은 레이블을
    떼며 그 뒤의 `terraform destroy`가 지운다. 서버는 Terraform이 관리한다는 것만 알고 어느 상태인지는 몰라 다른 Terraform 상태가 관리하는 객체도 막지 않는다. 막는 것은 적용 묶음의 객체뿐이다. 의심하는 까닭 — 가져오기가 따로 있고 관리자
    충돌은 막는데 이 길에는 알림이 없다. 앵커 `terraform/internal/resources/resource.go::ModifyPlan`, `terraform/internal/client/client.go::Step`, `crates/orbivisor-api/src/declarative/plan.rs::conflict`.
  - 결함 의심: 404면 까닭을 가리지 않고 객체가 없다고 본다. 지금 동작 — 본문의 `code`를 보지 않으므로 토큰이 객체를 볼 권한을 잃었거나 주소 앞단이 404로 답해도 읽기는 리소스를 상태에서 빼고 지우기는 성공으로 끝난다. 객체는 서버에 남는다. 볼 수는
    있고 지울 권한만 없으면 404가 아니라 권한 오류다. 의심하는 까닭 — 지웠다고 알린 객체가 남는다. 앵커 `terraform/internal/client/client.go::do`, `terraform/internal/resources/resource.go::Read`, `crates/orbivisor-api/src/declarative/export.rs::find`.
  - 결함 의심: 계획 때 알려지지 않은 공급자 칸을 비운 것으로 다룬다. 지금 동작 — `endpoint`·`api_token`·`ca_pem`·`ca_fingerprint`의 값을 아직 모르면 환경 변수로 넘어가고, 그것도 없으면 `Missing endpoint`이거나 토큰·CA 없이 이어 간다.
    `timeout`과 `force_conflicts`도 모르면 기본값이 된다. 의심하는 까닭 — 설정이 가리키는 곳과 다른 서버로 계획할 수 있고 알림이 없다. 모르는 값으로 설정이 불리는지는 Terraform에 달렸다. 앵커 `terraform/internal/provider/provider.go::envOr`.
  - 결함 의심: `labels = {}`를 적으면 계획이 늘 다르다. 지금 동작 — 레이블이 없는 객체를 읽으면 빈 맵이 아니라 null을 적는 것으로 보인다(서버는 빈 레이블을 답에서 빼고, 프레임워크가 nil 맵을 null로 바꾼다는 것은 저장소 밖이라 확인하지 못했다).
    의심하는 까닭 — 코드가 앞 상태가 null이 아닌 때를 따로 갈라 둔다. 앵커 `terraform/internal/resources/resource.go::fromManifest`.
  - 결함 의심: `propagate = false`인 grant를 가져오면 상태의 `id`가 틀린 열쇠가 된다. 지금 동작 — 가져올 때는 빈 값을 뺀 spec으로 열쇠를 셈하는데 `propagate: false`도 빈 값이라 빠져 ` no-propagate`가 붙지 않는다. 다음 읽기는 없는 열쇠로 물어
    404를 받고 방금 가져온 리소스를 상태에서 뺀다. 주체·역할·대상이 같고 내려가는 grant가 따로 있으면 상태가 그쪽을 가리켜 그 뒤의 지우기가 그쪽에 닿을 수 있다. 의심하는 까닭 — 서버의 열쇠에는 붙어 있고, 만들기의 `id`에도 붙는다. 시험은 내려가는
    grant만 가져온다. 앵커 `terraform/internal/resources/resource.go::fromManifest`, `terraform/internal/resources/resource.go::strip`, `terraform/internal/resources/kinds.go::grantKey`.
  - 결함 의심: VM의 `cloud_init.user_data`를 비밀로 다루지 않는다. 지금 동작 — 서버는 `cloud_init.password`와 `cloud_init.user_data`를 비밀 칸으로 보고 둘 다 참조로 돌려주는데, 공급자의 표에는 비밀번호뿐이다. 그래서 `user_data`를 글로 적으면 설정
    검사가 막지 않아 상태에 평문으로 남고, 읽을 때는 그 자리가 참조 객체로 바뀌어 계획이 늘 다를 것으로 보인다. 가져온 상태에도 이 참조가 남는다. 의심하는 까닭 — 안내서는 가져올 때 비밀 참조를 빼고 Dynamic 칸의 평문 비밀은 오류라고 한다. 앵커
    `terraform/internal/resources/kinds.go`, `crates/orbivisor-types/src/manifest.rs::secret_fields`, `terraform/internal/resources/convert.go::liveOr`.
  - 결함 의심: Dynamic 칸의 객체 안에 `null`로 적은 칸에 서버의 값이 들어온다. 지금 동작 — 문서에서는 없는 칸으로 다루면서 읽을 때는 서버에 값이 있으면 그 값을 상태에 넣는다. 서버가 기본값을 채우는 칸이면 계획이 늘 다를 것으로 보인다. 의심하는 까닭 —
    맨 위 칸의 null은 그대로 null이고, 함수의 주석도 null인 앞 값은 null로 남는다고 한다. 앵커 `terraform/internal/resources/convert.go::project`, `terraform/internal/resources/convert.go::mapJSON`.
  - 결함 의심: grant의 `target`을 끝에 `/`가 있는 폴더 경로로 적으면 계획이 늘 다르다. 지금 동작 — 서버는 `vm:/prod/`를 받아 `vm:/prod`로 돌려주고 공급자는 `id`를 셈할 때만 다듬고 상태의 `target`에는 서버의 글을 적는다. 이 칸은 다시 만들기
    표시가 있어 계획마다 grant를 지우고 다시 만들려 할 것으로 보인다. 의심하는 까닭 — `id`를 다듬는 것으로 보아 이 꼴을 받으려는 뜻이다. 앵커 `terraform/internal/resources/kinds.go::grantKey`, `terraform/internal/resources/resource.go::typed`,
    `crates/orbivisor-api/src/declarative/kinds/grant.rs::Target`.
  - 의문: 밖에서 폴더를 옮기거나 이름을 바꾸면 그 안의 VM도 다시 만들기로 계획된다. 속성 설명과 안내서가 폴더의 다시 만들기를 적었지만 같은 안내서는 데이터를 지우는 계획이 슬쩍 생기지 않게 한다고 한다. 폴더 하나의 이름이 그 안의 VM 모두에 걸리는 것까지
    의도인지 정하지 못했다. 앵커 `terraform/internal/resources/resource.go::Schema`, `terraform/internal/resources/resource.go::fromManifest`.
  - 의문: `endpoint`가 `http://`면 `ca_pem`과 `ca_fingerprint`가 있어도 서버를 확인하지 않고 토큰을 평문으로 보내며 경고하지 않는다. `orbivisorctl login`도 https가 아니면 CA와 지문 확인을 건너뛰고 거절하지 않는다. 의도인지 정하지 못했다. 앵커
    `terraform/internal/client/client.go::New`, `crates/orbivisorctl/src/cli.rs::server_ca`.
  - 의문: 지문으로 맞춰 볼 CA를 읽는 요청만 프록시 환경 변수를 쓰지 않는다. 프록시로만 닿는 서버에서는 `ca_pem`은 되고 `ca_fingerprint`만으로는 되지 않을 것이다. 앵커 `terraform/internal/client/client.go::fetchCA`.
  - 의문: 만들기의 Task가 도중에 실패하거나 시간이 다 되면 서버에 생긴 객체가 상태에 없다. 다시 적용하면 이어지지만 그대로 `terraform destroy`를 하면 남는다. 앵커 `terraform/internal/resources/resource.go::apply`.
  - 의문: 공급자 코드에는 다시 시도가 없다. Task를 읽는 요청 하나가 연결 끊김이나 5xx로 실패하면 Task가 돌고 있어도 적용이 오류로 끝난다(`orbivisorctl`도 같다). 앵커 `terraform/internal/client/client.go::WaitTask`.
  - 의문: 지우기는 관리자 충돌을 보지 않는다. 적용 묶음이 넘겨받은 객체도 `terraform destroy`가 지운다. 바꾸기는 `managed_elsewhere`로 막는다(`Q-1646`과 같은 갈래). 앵커 `terraform/internal/client/client.go::DeleteManifest`,
    `crates/orbivisor-api/src/declarative/mod.rs::delete_manifest`.
  - 의문: 조건이 있어야 도는 시험에만 기대는 요구사항이 있다. 위 "시험이 도는 조건"의 넷과 서버 스키마 맞춤은 평소의 시험에서 돌지 않아 어긋나도 드러나지 않는다. 스키마 맞춤은 지금 돌리면 `Q-1240` 때문에 실패할 것으로 보인다(돌리지 않았다). 앵커
    `terraform/internal/provider/main_test.go::TestMain`, `terraform/internal/resources/schema_test.go::TestSchemasMatchTheServer`, `.github/workflows/ci.yml`.
