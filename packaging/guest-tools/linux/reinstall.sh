#!/bin/sh
# 다시 깔기(계획 141): cloud-init vendor-data의 boothook 부분(`text/cloud-boothook`, 부팅마다 돎)의 몸통. 호스트가 앞에 다시 깔기 표
# `token=<16자 16진>`·종류 `kind=<auto|qemu_ga|orbivisor>`와 설치 몸통 함수 `tools_bootstrap`(bootstrap.sh를 감싼 것)을 붙인다.
# 표시 파일(마지막으로 끝낸 표)이 이 표와 같으면 아무것도 하지 않는다. 아니면 자기를 떼어서(`run`) 다시 돌린다 — cloud-init을 막지
# 않는다(systemd면 systemd-run --no-block, 아니면 nohup). 설치가 성공한 뒤에만 표를 적어 실패하면 다음 부팅에 다시 한다.
# ORBIVISOR_TOOLS_ROOT(시험 전용): 쓰고 보는 경로 앞에 붙인다.
# shellcheck disable=SC2154
R=${ORBIVISOR_TOOLS_ROOT:-}
marker=$R/var/lib/orbivisor-agent/reinstall
log=$R/var/log/orbivisor-tools.log
[ "$(cat "$marker" 2>/dev/null)" = "$token" ] && exit 0
if [ "${1:-}" != run ]; then
	case $0 in
	/*) ;;
	*) echo "orbivisor-tools: reinstall script needs an absolute path" >&2; exit 1 ;;
	esac
	if [ -d "$R/run/systemd/system" ] && command -v systemd-run >/dev/null 2>&1; then
		systemd-run --no-block --quiet --collect --unit=orbivisor-tools-reinstall /bin/sh "$0" run
		exit $?
	fi
	nohup /bin/sh "$0" run </dev/null >/dev/null 2>&1 &
	exit 0
fi
echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) reinstall $token ($kind)" >>"$log" 2>/dev/null
if tools_bootstrap >/dev/null 2>>"$log"; then
	mkdir -p "${marker%/*}" && echo "$token" >"$marker.tmp" && mv -f "$marker.tmp" "$marker"
else
	echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) reinstall $token failed; retrying at next boot" >>"$log" 2>/dev/null
	exit 1
fi
