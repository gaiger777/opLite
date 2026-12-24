# 계획 155 — 설치 ISO에서 처음 노드 만들기·합류

## 목표
설치한 뒤 콘솔에서 치던 `cluster init`·`cluster join`을 설치에 넣는다. 응답 파일 설치도 된다. 응답 파일 경로를 KVM E2E로 확인한다(계획 114의 남은 것).

하지 않는 것: 비밀을 ISO에 담기, 위트니스 노드 설치, 오프라인 ISO, 손대지 않는 대량 합류(PXE).

## 고른 길
| 길 | 장단 | 판단 |
|---|---|---|
| 합류 URL을 응답 파일(ISO)에 넣음 | 묻는 것이 없음. ISO를 가진 사람이 기한(최대 7일) 안에 노드로 합류할 수 있음 = 클러스터 root | 하지 않음 |
| 둘째 매체(USB)에 합류 URL | ISO와 비밀이 나뉨. 매체를 하나 더 만들고 꽂아야 함 | 하지 않음 |
| **설치 화면이 처음에 묻고 첫 부팅이 한 번 실행** | 응답 파일 설치도 메뉴에서 Enter를 누를 사람이 어차피 있어 그 자리에서 URL을 붙여 넣음 | **고름** |

## 동작
1. `orbivisor.cfg`의 `preseed/early_command`가 `orbivisor-ask.sh`를 부른다(설치 맨 처음 — 끝까지 기다렸다 답하지 않게).
   - 보통 설치: "나중에 / 새 클러스터 / 합류"(기본 나중에). 새 클러스터면 이름, 합류면 합류 URL(비밀번호 칸이라 가려짐).
   - 응답 파일(`priority=critical`): `orbivisor/cluster`(`none`·`init`·`join`), `orbivisor/cluster-name`, `orbivisor/sdn`(기본 `true`)을 읽는다.
     `join`이면 합류 URL만 묻는다. URL은 미리 정할 수 없다(있어도 지우고 묻는다). 비우면 합류하지 않고 설치만 한다.
   - 답은 설치 환경의 램 디스크 `/var/lib/orbivisor-setup`(0700)에 두고 debconf의 URL은 바로 지운다.
2. `orbivisor-setup.sh`의 `firstboot` 단계가 답과 첫 부팅 스크립트를 대상의 `/var/lib/orbivisor-firstboot`(0700)로 옮기고 유닛을 켠다.
3. 첫 부팅 `orbivisor-firstboot.service`가 한 번 돈다. 제어 소켓을 기다리고, 설정의 `address`가 정말 이 노드에 있는지 본다(DHCP가 다른
   주소를 주었으면 멈춘다 — 클러스터에 든 뒤에는 주소를 바꿀 수 없다).
   - 새 클러스터: 출력(관리자 비밀번호·CA 지문)을 `/root/orbivisor-cluster-init.txt`(0600)에만 쓴다.
   - 합류: 상대에 닿지 못하면 30초마다 10번까지 다시 하고, 거절이면 바로 멈춘다.
   - 성공하든 실패하든 답과 토큰을 지우고 유닛을 끈다. 콘솔 로그인 화면에 결과를 쓴다. 실패면 손으로 하는 명령이 그대로 보인다.

## 보안
- ISO에는 비밀이 새로 들지 않는다. `build-iso.sh`는 `orbivisor/join-url`이 든 응답 파일을 거절한다.
- 관리자 비밀번호는 콘솔·저널에 쓰지 않고 root만 읽는 파일에 둔다. 저널에 쓰는 오류에서는 토큰(`oplj_…`)을 가린다.
- 합류 URL은 정해진 꼴만 받고 셸 코드로 읽지 않는다. 토큰은 한 번 쓰면 끝이고 기본 1시간 간다.
- 알고 두는 것: `orbivisorctl cluster join`은 URL을 인자로 받아 도는 동안 `ps`에 보인다. 첫 부팅에는 일반 사용자가 없다.
- `preseed/early_command`는 이제 응답 파일에 쓸 수 없다(ISO가 쓴다).

## 확인
1. `setup-test.sh`(sh·busybox)·`iso-test.sh`·shellcheck.
2. 실제 Debian 설치기에서 묻는 화면(Mac QEMU).
3. `packaging/tests/iso-cluster-e2e.sh`(`iso.yml`의 `cluster` 작업, KVM): 응답 파일로 첫 노드 → 둘째 노드 합류 → 두 노드 online.
