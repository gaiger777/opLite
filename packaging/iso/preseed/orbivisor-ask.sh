#!/bin/sh
# 설치 ISO의 preseed/early_command가 설치 맨 처음에 돌린다(계획 155): 첫 부팅에 새 클러스터를 만들지, 합류할지 묻는다.
#   sh /cdrom/preseed/orbivisor-ask.sh
# 답은 설치 환경의 램 디스크 $ANSWERS(0700)에 action·name·sdn·join-url로 두고, orbivisor-setup.sh가 대상으로 옮긴다.
# "나중에"면 아무것도 두지 않는다. 응답 파일(priority=critical)이면 orbivisor/cluster·cluster-name·sdn을 그 값으로 쓰고
# 합류 URL만 묻는다 — URL은 노드 root와 같은 비밀이라 ISO에 담지 않으며, 미리 정한 값은 지우고 묻는다.
# ORBIVISOR_ASK_LIB=1로 source하면 함수만 정의한다(packaging/tests/setup-test.sh).
set -eu

CDROM=${ORBIVISOR_CDROM:-/cdrom}
ANSWERS="${ORBIVISOR_INSTALLER_ROOT:-}/var/lib/orbivisor-setup"

# valid_cluster_name <name>: 클러스터 이름 규칙(orbivisor-types validate_name)
valid_cluster_name() {
	case $1 in
	"" | -* | *- | *[!abcdefghijklmnopqrstuvwxyz0123456789-]*) return 1 ;;
	esac
	[ "${#1}" -le 63 ]
}

# valid_join_url <url>: orbivisorctl cluster join-token이 내는 꼴. grep은 줄마다 보므로 여러 줄이면 먼저 거른다.
valid_join_url() {
	case $1 in
	*"
"*) return 1 ;;
	esac
	printf '%s\n' "$1" |
		grep -Eq '^opl-join://[][A-Za-z0-9.:-]+:[0-9]+[?]token=opl[jk]_[A-Za-z0-9_-]+&ca=sha256:[0-9a-f]{64}(&v=2)?$'
}

# save <파일> <값>
save() {
	(
		umask 077
		mkdir -p "$ANSWERS"
		printf '%s\n' "$2" >"$ANSWERS/$1"
	)
}

# ask <priority> <질문>: 묻고 값을 RET에. 뒤로 가기면 1
ask() {
	db_input "$1" "$2" || true
	db_go || return 1
	db_get "$2"
}

# complain <오류 질문>
complain() {
	db_fset "$1" seen false
	db_input critical "$1" || true
	db_go || true
}

# ask_name: 이름을 물어 저장한다. 뒤로 가기면 1. 이름은 비울 수 없으므로 값이 없으면 critical에서도 묻는다.
ask_name() {
	priority=high
	while :; do
		ask "$priority" orbivisor/cluster-name || return 1
		if valid_cluster_name "$RET"; then
			save name "$RET"
			return 0
		fi
		[ -z "$RET" ] || complain orbivisor/bad-name
		db_fset orbivisor/cluster-name seen false
		priority=critical
	done
}

# ask_join_url: 합류 URL을 물어 저장하고 debconf에서 지운다. 비우면 2, 뒤로 가기면 1
ask_join_url() {
	while :; do
		db_set orbivisor/join-url ""
		db_fset orbivisor/join-url seen false
		ask critical orbivisor/join-url || return 1
		url=$(printf '%s' "$RET" | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')
		db_set orbivisor/join-url ""
		[ -n "$url" ] || return 2
		if valid_join_url "$url"; then
			save join-url "$url"
			return 0
		fi
		complain orbivisor/bad-join-url
	done
}

main() {
	# shellcheck source=/dev/null
	. /usr/share/debconf/confmodule
	debconf-loadtemplate orbivisor "$CDROM/preseed/orbivisor.templates"
	db_settitle orbivisor/title || true
	while :; do
		# 맨 처음 질문에서 뒤로 가면 "나중에"다.
		ask high orbivisor/cluster || return 0
		code=0
		case $RET in
		init)
			ask_name || code=$?
			if [ "$code" -eq 0 ]; then
				# 보통 설치에서는 묻지 않는다(medium). 응답 파일이 끌 수 있다.
				ask medium orbivisor/sdn || true
				save sdn "$RET"
				save action init
				return 0
			fi
			;;
		join)
			ask_join_url || code=$?
			if [ "$code" -eq 0 ]; then
				save action join
				return 0
			fi
			[ "$code" -ne 2 ] || return 0
			;;
		*) return 0 ;;
		esac
		# 뒤로 가기: 고르기를 다시 보인다(응답 파일이 정했어도).
		db_fset orbivisor/cluster seen false
	done
}

if [ "${ORBIVISOR_ASK_LIB:-}" = 1 ]; then
	return 0
fi
main
