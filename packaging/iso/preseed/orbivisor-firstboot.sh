#!/bin/sh
# 첫 부팅에 orbivisor-firstboot.service가 한 번 돌린다(계획 155): 설치 때 고른 대로 새 클러스터를 만들거나 합류한다.
# 답은 $DIR(0700)의 action(init|join)·name·sdn·join-url이다. 끝나면 성공이든 실패든 답(합류 토큰)과 유닛을 지운다.
# 관리자 비밀번호는 $INIT_OUT(0600)에만 쓴다 — 콘솔·저널에는 쓰지 않는다.
# 출력과 콘솔 안내는 영어 ASCII다. ROOT·간격은 시험(packaging/tests/setup-test.sh)이 바꾼다.
set -u
umask 077

ROOT=${ORBIVISOR_FIRSTBOOT_ROOT:-}
WAIT=${ORBIVISOR_FIRSTBOOT_WAIT:-2}
RETRY=${ORBIVISOR_FIRSTBOOT_RETRY:-30}
DIR="$ROOT/var/lib/orbivisor-firstboot"
INIT_OUT="$ROOT/root/orbivisor-cluster-init.txt"
ISSUE="$ROOT/etc/issue.d/orbivisor.issue"
SOCKET="$ROOT/run/orbivisor/orbivisord.sock"
CONFIG="$ROOT/etc/orbivisor/orbivisord.toml"
REASON=""

# wait_ready: 제어 소켓이 생길 때까지(60번) 기다린다.
wait_ready() {
	i=0
	until [ -e "$SOCKET" ]; do
		i=$((i + 1))
		if [ "$i" -gt 60 ]; then
			REASON="orbivisord did not start (journalctl -u orbivisord)"
			return 1
		fi
		sleep "$WAIT"
	done
}

# check_address: 설정의 address가 이 노드에 있어야 한다. DHCP가 설치 때와 다른 주소를 주었으면 멈춘다 —
# 클러스터에 들면 주소가 노드 인증서에 들어가 바꿀 수 없다.
check_address() {
	address=$(sed -n 's/^address = "\(.*\)"$/\1/p' "$CONFIG" | head -n1)
	i=0
	until ip -o addr show | awk -v a="$address" '{ sub(/\/.*/, "", $4); if ($4 == a) f = 1 } END { exit !f }'; do
		i=$((i + 1))
		if [ "$i" -gt 15 ]; then
			REASON="this node does not have the address $address set in /etc/orbivisor/orbivisord.toml"
			return 1
		fi
		sleep "$WAIT"
	done
}

# last_error: 마지막 오류 한 줄(토큰은 가린다)
last_error() {
	sed 's/\(opl[jk]_\)[A-Za-z0-9_-]*/\1***/g' "$DIR/err" | tail -n1
}

create() {
	set -- --name "$(cat "$DIR/name")"
	[ "$(cat "$DIR/sdn")" != false ] || set -- "$@" --no-sdn
	if ! orbivisorctl cluster init "$@" >"$INIT_OUT" 2>"$DIR/err"; then
		rm -f "$INIT_OUT"
		REASON=$(last_error)
		return 1
	fi
}

# join: 상대에 닿지 못한 것만 다시 한다. 거절(쓴 토큰·지난 토큰)은 다시 해도 같다.
join() {
	i=1
	until orbivisorctl cluster join "$(cat "$DIR/join-url")" 2>"$DIR/err"; do
		REASON=$(last_error)
		case $REASON in
		*"cannot reach "*) ;;
		*) return 1 ;;
		esac
		[ "$i" -lt 10 ] || return 1
		i=$((i + 1))
		sleep "$RETRY"
	done
}

# write_result <0|1>: 콘솔 로그인 화면. 실패면 까닭을 앞에 두고 손으로 하는 명령(원래 안내)을 남긴다.
write_result() {
	if [ "$1" -ne 0 ]; then
		{
			echo "Orbivisor: the first-boot cluster setup FAILED (journalctl -u orbivisor-firstboot)"
			cat "$ISSUE"
		} >"$ISSUE.new"
	else
		{
			# \4{vmbr0}는 agetty가 주소로 바꾼다.
			printf '%s\n' 'Orbivisor: https://\4{vmbr0}:8006/ (web UI and API)'
			if [ "$action" = init ]; then
				echo "  The cluster was created. Admin password, CA recovery code and fingerprint (root only):"
				echo "  /root/orbivisor-cluster-init.txt - save them, then delete the file"
			else
				echo "  This node joined its cluster."
			fi
			echo
		} >"$ISSUE.new"
	fi
	chmod 0644 "$ISSUE.new"
	mv "$ISSUE.new" "$ISSUE"
	agetty --reload || true
}

action=$(cat "$DIR/action")
code=0
case $action in
init) wait_ready && check_address && create || code=1 ;;
join) wait_ready && check_address && join || code=1 ;;
*) REASON="unknown action" code=1 ;;
esac
systemctl disable orbivisor-firstboot.service || true
rm -rf "$DIR" "$ROOT/etc/systemd/system/orbivisor-firstboot.service"
write_result "$code"
if [ "$code" -ne 0 ]; then
	echo "cluster setup ($action) failed: $REASON" >&2
	exit 1
fi
echo "cluster setup ($action) done"
