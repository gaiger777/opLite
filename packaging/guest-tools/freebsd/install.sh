#!/bin/sh
# Orbivisor 게스트 도구 설치 — FreeBSD(계획 96 설계 §4.2). 쓰는 법은 /linux/install.sh와 같다.
# auto·qemu_ga는 `pkg install qemu-guest-agent`(rc.conf qemu_guest_agent_enable), 안 되면 이 CD의 Orbivisor 에이전트.
set -u
KIND=auto
TOOLS=$(cd "$(dirname "$0")/.." 2>/dev/null && pwd)
LOG=/var/log/orbivisor-tools.log
while [ $# -gt 0 ]; do
	case "$1" in
	--kind) KIND=$2; shift 2 ;;
	--tools) TOOLS=$2; shift 2 ;;
	--log) LOG=$2; shift 2 ;;
	*) echo "unknown argument: $1" >&2; exit 2 ;;
	esac
done
log() {
	echo "orbivisor-tools: $*"
	echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) $*" >>"$LOG" 2>/dev/null || true
}
if [ "$KIND" != orbivisor ] && service qemu-guest-agent status >/dev/null 2>&1; then
	log "qemu-guest-agent is already running"; exit 0
fi
if [ "$KIND" != qemu_ga ] && [ -x /usr/local/sbin/orbivisor-agent ]; then
	log "orbivisor-agent is already installed"; exit 0
fi
if [ "$KIND" != orbivisor ]; then
	if env ASSUME_ALWAYS_YES=yes timeout 300 pkg install -y qemu-guest-agent >/dev/null 2>&1; then
		sysrc qemu_guest_agent_enable=YES >/dev/null
		service qemu-guest-agent restart && { log "installed qemu-guest-agent"; exit 0; }
	fi
	log "could not install qemu-guest-agent from pkg"
	[ "$KIND" = qemu_ga ] && exit 1
fi
src="$TOOLS/freebsd/orbivisor-agent.amd64"
want=$(grep " freebsd/orbivisor-agent.amd64\$" "$TOOLS/SHA256SUMS" | cut -d' ' -f1)
if [ -z "$want" ] || [ "$(sha256 -q "$src")" != "$want" ]; then
	log "checksum mismatch for $src"
	exit 1
fi
install -m 0755 "$src" /usr/local/sbin/orbivisor-agent
install -m 0555 "$TOOLS/freebsd/orbivisor_agent.rc" /usr/local/etc/rc.d/orbivisor_agent
mkdir -p /usr/local/etc/orbivisor-agent
[ -f /usr/local/etc/orbivisor-agent/policy.toml ] || install -m 0644 "$TOOLS/linux/policy.toml" /usr/local/etc/orbivisor-agent/policy.toml
sysrc orbivisor_agent_enable=YES >/dev/null
service orbivisor_agent restart && { log "installed orbivisor-agent"; exit 0; }
log "failed"
exit 1
