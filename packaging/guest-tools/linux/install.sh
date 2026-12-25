#!/bin/sh
# Orbivisor 게스트 도구 설치(계획 96 설계 §4.2) — 도구 CD(OBVTOOLS)의 /linux/install.sh.
#
# 쓰는 법: sh install.sh [--kind auto|qemu_ga|orbivisor] [--tools DIR] [--log FILE]
#   auto(기본)  배포판 qemu-guest-agent를 깔아 보고, 저장소에 못 닿거나 꾸러미가 없으면 Orbivisor 에이전트
#   qemu_ga     배포판 qemu-guest-agent만(못 깔면 실패)
#   orbivisor   이 CD의 Orbivisor 에이전트(망 필요 없음)
# 이미 에이전트가 돌면 아무것도 하지 않는다. 단, 깔린 Orbivisor 에이전트가 이 CD의 것과 다르면 바이너리만 바꾸고
# 다시 시작한다(계획 140 — 정책·훅·서비스 파일은 그대로). 확인은 호스트가 한다(에이전트의 첫 답) — 종료 코드는 기록일 뿐이다.
# POSIX sh만 쓴다(busybox ash·dash·bash). FreeBSD는 /freebsd/install.sh를 쓴다.
# ORBIVISOR_TOOLS_ROOT(시험 전용): 쓰고 보는 모든 경로 앞에 붙인다.
set -u
R=${ORBIVISOR_TOOLS_ROOT:-}

KIND=auto
TOOLS=$(cd "$(dirname "$0")/.." 2>/dev/null && pwd)
LOG=$R/var/log/orbivisor-tools.log
PM_TIMEOUT=300

while [ $# -gt 0 ]; do
	case "$1" in
	--kind) KIND=$2; shift 2 ;;
	--tools) TOOLS=$2; shift 2 ;;
	--log) LOG=$2; shift 2 ;;
	*) echo "unknown argument: $1" >&2; exit 2 ;;
	esac
done
case "$KIND" in auto | qemu_ga | orbivisor) ;; *) echo "bad --kind: $KIND" >&2; exit 2 ;; esac

log() {
	echo "orbivisor-tools: $*"
	echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) $*" >>"$LOG" 2>/dev/null || true
}

have() { command -v "$1" >/dev/null 2>&1; }

# 시간 제한(있으면 timeout, 없으면 그냥)
limited() {
	if have timeout; then timeout "$PM_TIMEOUT" "$@"; else "$@"; fi
}

init_system() {
	if [ -d "$R/run/systemd/system" ]; then echo systemd
	elif have rc-service; then echo openrc
	else echo sysv
	fi
}

qga_running() {
	case $(init_system) in
	systemd) systemctl is-active --quiet qemu-guest-agent 2>/dev/null ;;
	openrc) rc-service qemu-guest-agent status >/dev/null 2>&1 ;;
	*) pgrep -x qemu-ga >/dev/null 2>&1 ;;
	esac
}

oga_installed() { [ -x "$R/usr/local/sbin/orbivisor-agent" ]; }

start_qga() {
	case $(init_system) in
	systemd)
		# Debian·Ubuntu 단위는 장치가 보이면 udev가 켠다(enable이 "static"이라 실패해도 된다).
		systemctl enable qemu-guest-agent >/dev/null 2>&1 || true
		systemctl restart qemu-guest-agent ;;
	openrc)
		rc-update add qemu-guest-agent default >/dev/null 2>&1 || true
		rc-service qemu-guest-agent restart ;;
	*)
		if have update-rc.d; then update-rc.d qemu-guest-agent defaults >/dev/null 2>&1 || true; fi
		if have chkconfig; then chkconfig qemu-guest-agent on >/dev/null 2>&1 || true; fi
		"$R/etc/init.d/qemu-guest-agent" restart ;;
	esac
}

# 배포판 꾸러미 관리자로 qemu-guest-agent를 깐다.
install_qga() {
	if have apt-get; then
		DEBIAN_FRONTEND=noninteractive limited apt-get -y -q install qemu-guest-agent ||
			{ limited apt-get -q update && DEBIAN_FRONTEND=noninteractive limited apt-get -y -q install qemu-guest-agent; }
	elif have dnf; then limited dnf -y -q install qemu-guest-agent
	elif have yum; then limited yum -y -q install qemu-guest-agent
	elif have zypper; then limited zypper --non-interactive -q install qemu-guest-agent
	elif have apk; then limited apk add -q qemu-guest-agent
	elif have pacman; then limited pacman -S --noconfirm --needed qemu-guest-agent
	else
		log "no known package manager"
		return 1
	fi
}

arch() {
	case $(uname -m) in
	x86_64 | amd64) echo x86_64 ;;
	aarch64 | arm64) echo aarch64 ;;
	*) return 1 ;;
	esac
}

sha256_of() {
	if have sha256sum; then sha256sum "$1" | cut -d' ' -f1
	elif have shasum; then shasum -a 256 "$1" | cut -d' ' -f1
	else openssl dgst -sha256 "$1" | sed 's/.*= //'
	fi
}

# 이 CD의 에이전트 바이너리를 CD의 SHA256SUMS로 확인한다. 결과: $src, $got(그 SHA-256)
check_oga() {
	a=$(arch) || { log "unsupported CPU $(uname -m)"; return 1; }
	src="$TOOLS/linux/orbivisor-agent.$a"
	[ -f "$src" ] || { log "missing $src"; return 1; }
	want=$(grep " linux/orbivisor-agent.$a\$" "$TOOLS/SHA256SUMS" | cut -d' ' -f1)
	got=$(sha256_of "$src")
	if [ -z "$want" ] || [ "$want" != "$got" ]; then
		log "checksum mismatch for $src"
		return 1
	fi
}

# 확인한 바이너리를 원자적으로 놓는다(.new → mv).
put_oga() {
	cp "$src" "$R/usr/local/sbin/orbivisor-agent.new" && chmod 0755 "$R/usr/local/sbin/orbivisor-agent.new" &&
		mv -f "$R/usr/local/sbin/orbivisor-agent.new" "$R/usr/local/sbin/orbivisor-agent"
}

# 데이터베이스 얼리기 훅의 본보기(계획 160)를 놓는다. 켜는 것은 게스트 주인이다(hooks.d에 링크). CD의 체크섬과 다르면 놓지 않는다.
put_hooks() {
	d="$R/usr/local/share/orbivisor-agent/hooks"
	for h in postgresql mysql oracle; do
		f="$TOOLS/linux/hooks/$h"
		[ -f "$f" ] || continue
		want=$(grep " linux/hooks/$h\$" "$TOOLS/SHA256SUMS" | cut -d' ' -f1)
		if [ -z "$want" ] || [ "$want" != "$(sha256_of "$f")" ]; then
			log "checksum mismatch for $f"
			continue
		fi
		if ! { mkdir -p "$d" && cp "$f" "$d/$h.new" && chmod 0755 "$d/$h.new" && mv -f "$d/$h.new" "$d/$h"; }; then
			log "cannot install hook $h"
		fi
	done
}

# 이미 깔린 에이전트가 CD의 것과 다르면 바이너리만 바꾸고 다시 시작한다(계획 140). 같으면 아무것도 하지 않는다.
update_oga() {
	check_oga || return 1
	put_hooks
	if [ "$(sha256_of "$R/usr/local/sbin/orbivisor-agent")" = "$got" ]; then
		log "orbivisor-agent is already installed"
		return 0
	fi
	put_oga || return 1
	case $(init_system) in
	systemd) systemctl restart orbivisor-agent ;;
	openrc) rc-service orbivisor-agent restart ;;
	*) "$R/etc/init.d/orbivisor-agent" restart ;;
	esac
	log "updated orbivisor-agent"
}

# 이 CD의 Orbivisor 에이전트를 깐다(바이너리 체크섬은 CD의 SHA256SUMS로 확인).
install_oga() {
	check_oga || return 1
	mkdir -p "$R/usr/local/sbin" "$R/etc/orbivisor-agent/hooks.d/pre-freeze" "$R/etc/orbivisor-agent/hooks.d/post-thaw" \
		"$R/etc/orbivisor-agent/health.d" || return 1
	put_oga || return 1
	put_hooks
	[ -f "$R/etc/orbivisor-agent/policy.toml" ] || cp "$TOOLS/linux/policy.toml" "$R/etc/orbivisor-agent/policy.toml"
	case $(init_system) in
	systemd)
		mkdir -p "$R/etc/systemd/system" && cp "$TOOLS/linux/orbivisor-agent.service" "$R/etc/systemd/system/orbivisor-agent.service"
		systemctl daemon-reload
		systemctl enable --now orbivisor-agent ;;
	openrc)
		mkdir -p "$R/etc/init.d" && cp "$TOOLS/linux/orbivisor-agent.openrc" "$R/etc/init.d/orbivisor-agent" && chmod 0755 "$R/etc/init.d/orbivisor-agent"
		rc-update add orbivisor-agent default >/dev/null 2>&1 || true
		rc-service orbivisor-agent restart ;;
	*)
		mkdir -p "$R/etc/init.d" && cp "$TOOLS/linux/orbivisor-agent.sysv" "$R/etc/init.d/orbivisor-agent" && chmod 0755 "$R/etc/init.d/orbivisor-agent"
		if have update-rc.d; then update-rc.d orbivisor-agent defaults >/dev/null 2>&1 || true
		elif have chkconfig; then chkconfig --add orbivisor-agent >/dev/null 2>&1 || true
		fi
		"$R/etc/init.d/orbivisor-agent" restart ;;
	esac
}

log "start: kind=$KIND tools=$TOOLS version=$(head -n1 "$TOOLS/VERSION" 2>/dev/null)"
if [ "$KIND" != orbivisor ] && qga_running; then
	log "qemu-guest-agent is already running"
	exit 0
fi
if [ "$KIND" != qemu_ga ] && oga_installed; then
	update_oga && exit 0
	log "failed"
	exit 1
fi
if [ "$KIND" != orbivisor ]; then
	if install_qga && start_qga; then
		log "installed qemu-guest-agent"
		exit 0
	fi
	log "could not install qemu-guest-agent from the distribution"
	[ "$KIND" = qemu_ga ] && exit 1
fi
if install_oga; then
	log "installed orbivisor-agent"
	exit 0
fi
log "failed"
exit 1
