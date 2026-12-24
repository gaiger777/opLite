# 계획 155 — 설치 ISO에서 처음 노드 만들기·합류

## 목표
설치한 뒤 콘솔에서 치던 `cluster init`·`cluster join`을 설치에 넣는다. 응답 파일 설치도 된다. 응답 파일 경로를 E2E로 확인한다(계획 114의 남은 것).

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
3. `packaging/tests/iso-cluster-e2e.sh`(`iso.yml`의 `cluster-e2e` 작업은 KVM, 실험실은 TCG): 응답 파일로 첫 노드 → 둘째 노드 합류 → 두 노드 online.

## 결과(2026-12-24)
실험실 서버(aarch64, x86 에뮬레이션 TCG)에서 `iso-cluster-e2e.sh`가 통과했다. 응답 파일로 설치한 첫 노드가 클러스터를 만들고, 둘째
노드가 화면에 친 합류 URL로 합류해 두 노드가 online이다(SDN 포함). 관리자 비밀번호 파일은 0600이고 로그에 비밀번호·토큰이
남지 않았으며, 합류한 노드에는 비밀번호 파일이 없다. 실제 KVM·실서버에서는 돌리지 않았다.

BIOS로 켠 설치 메뉴는 30초 안에 키를 누르지 않으면 음성 합성 설치로 넘어간다(Debian 설치기의 기본 동작). 바꾸지 않았다. UEFI 메뉴에는
시한이 없다.

## 찾은 결함
첫 E2E에서 DHCP로 예약한 주소(10.99.0.11) 대신 다른 주소(10.99.0.96)를 받아 첫 부팅의 주소 확인이 멈췄다. udev의
`MACAddressPolicy=persistent`가 `vmbr0`에 NIC와 다른 MAC을 붙이기 때문이다. 이 계획 전부터 있었고, NIC MAC으로 DHCP를 예약한 실제
노드에도 생긴다. 설치기가 `vmbr0`에 `hwaddress <NIC MAC>`을 쓰게 고쳤다(`setup-test.sh`에 시험). 이미 설치한 노드는 바뀌지 않는다.

## 보안 검토
전체 변경을 읽었고 막을 것은 없었다. 합류 URL은 ISO·debconf에 남지 않고, 답은 0700/0600에 있다가 성공·실패 모두 지워진다. 저널 오류의
토큰은 가려지고, 이름·URL은 정해진 꼴만 받는다. MAC 고침은 읽은 NIC 주소 한 줄을 더 쓸 뿐이다. 남는 것은 위 "알고 두는 것"의 `ps` 노출이다.
