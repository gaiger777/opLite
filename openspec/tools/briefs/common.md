# 공통으로 지킬 것

모든 역할(작성·정확성 검증·누락 검증·반영·나누기·도메인 교차 점검)이 따른다. `<id>`는 맡은 capability의 id이고, 결과 파일 경로는 부른 쪽이 준다.

- 저장소 루트에서 실행하고 `cd`로 디렉터리를 옮기지 않는다.
- 고치거나 만드는 파일은 역할 지침이 허락한 것뿐이다. `openspec/capabilities.toml`, `openspec/README.md`, `openspec/config.yaml`,
  `openspec/contracts/`, `openspec/tools/`, 그리고 제품 코드와 문서는 고치지 않는다. 같은 저장소에서 다른 사람이 다른 capability를
  쓰고 있으므로 남의 `openspec/specs/<다른 id>/`도 건드리지 않는다.
- `cargo`를 돌리지 않는다(빌드 잠금이 겹친다). git 상태를 바꾸는 명령(fetch, pull, checkout, stash, add, commit 등)을 쓰지 않는다.
- 동작의 근거는 코드와 시험뿐이다. 문서와 주석은 근거가 아니다(주석이 코드와 다르면 코드가 맞다).
- 비밀값(키·토큰·비밀번호의 실제 값)은 시험 코드에 있어도 옮겨 적지 않는다. 이 기계의 절대 경로(`/Users/…`)도 스펙에 적지 않는다.
- 글은 한국어로 쓴다. 코드 이름·경로·명령·오류 원문은 영문 그대로 둔다.
- `docs/index.md`는 한 줄이 수천 자다. grep 결과를 그대로 찍지 말고 `cut -c1-300`으로 자른다. 계획 문서(`docs/superpowers/plans`)는
  통독하지 않고 필요한 곳만 검색해 읽는다.
- 검사 명령: `python3 openspec/tools/check.py`, `openspec validate <id> --type spec --strict`. `openspec`이 PATH에 없으면
  `export PATH="$HOME/.nvm/versions/node/v22.23.2/bin:$PATH"`를 앞에 붙인다. `check.py`가 남의 스펙에서 내는 오류는 남이 고친다.
- 마지막 답은 5줄 이내로 쓴다: 끝났는지, 핵심 수치, 검사 결과, 결과 파일 경로. 자세한 내용은 결과 파일에만 쓴다.
