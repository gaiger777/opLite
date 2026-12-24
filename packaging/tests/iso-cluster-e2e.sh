#!/bin/bash
# 설치 ISO의 응답 파일 경로와 클러스터 만들기·합류(계획 155)를 KVM으로 끝까지 본다.
#   1. 응답 파일(cluster=init)로 node1 설치 → 첫 부팅이 새 클러스터를 만든다 → 디스크에서 관리자 비밀번호 파일을 읽는다
#   2. 응답 파일(cluster=join)로 node2 설치 — 설치 화면이 묻는 합류 URL을 키보드로 넣는다 → 첫 부팅이 합류한다
#   3. 두 노드 online, 디스크에 합류 토큰·답이 남지 않음
# 쓰는 법: sudo packaging/tests/iso-cluster-e2e.sh <netinst.iso> <orbivisor_*_amd64.deb> <orbivisorctl> <작업 디렉터리>
# x86_64 Linux root. 필요: KVM, qemu-system-x86, qemu-utils, xorriso, dnsmasq-base, iptables, lvm2, jq, openssl, python3.
# 호스트에 브리지 orbe2e(10.99.0.1/24)와 NAT 규칙을 만들고 끝나면 지운다. nbd0을 쓴다. 15분쯤 걸린다.
set -euo pipefail

NETINST=$1 DEB=$2 CTL=$3 W=$4
HERE="$(cd "$(dirname "$0")" && pwd)"
BR=orbe2e NET=10.99.0
export ORBIVISOR_CONFIG="$W/orbivisorctl.json"
mkdir -p "$W"

step() { echo "== $(date +%T) $*"; }
die() {
	echo "iso-cluster-e2e: $*" >&2
	exit 1
}

# mon <node> shot <png> | key <키...> | type <글자>: QEMU 모니터
mon() {
	python3 -I - "$W/$1.mon" "${@:2}" <<'EOF'
import socket, sys, time
s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
time.sleep(0.2)
def cmd(c):
    s.sendall((c + "\n").encode())
    time.sleep(0.1)
KEYS = {":": "shift-semicolon", "/": "slash", "?": "shift-slash", "=": "equal", "&": "shift-7",
        "-": "minus", "_": "shift-minus", ".": "dot"}
what, args = sys.argv[2], sys.argv[3:]
if what == "shot":
    cmd("screendump " + args[0] + " -f png")
    time.sleep(1)
elif what == "key":
    for k in args:
        cmd("sendkey " + k)
elif what == "cmd":
    cmd(args[0])
else:
    for ch in args[0]:
        cmd("sendkey " + (KEYS.get(ch) or ("shift-" + ch.lower() if ch.isupper() else ch)))
EOF
}

running() { [ -f "$W/$1.pid" ] && kill -0 "$(cat "$W/$1.pid")" 2>/dev/null; }

# save_journal <node>: 실패한 까닭을 볼 수 있게 첫 부팅·orbivisord 저널을 남긴다(아티팩트는 공개라 토큰은 가린다).
save_journal() {
	mount_disk "$1" &&
		journalctl -D "$W/mnt/var/log/journal" -u orbivisor-firstboot -u orbivisord --no-pager |
		sed 's/oplj_[A-Za-z0-9_-]*/oplj_***/g' >"$W/$1-journal.log"
	unmount_disk "$1"
}

cleanup() {
	local code=$?
	unmount_disk node1 || true
	unmount_disk node2 || true
	for n in node1 node2; do
		if running $n; then
			mon $n shot "$W/$n-last.png" || true
			mon $n cmd system_powerdown || true
			for _ in $(seq 1 30); do
				running $n || break
				sleep 2
			done
			if running $n; then kill "$(cat "$W/$n.pid")" || true; fi
			sleep 1
		fi
		if [ "$code" -ne 0 ] && [ -f "$W/$n.qcow2" ]; then save_journal $n || true; fi
	done
	[ ! -f "$W/dnsmasq.pid" ] || kill "$(cat "$W/dnsmasq.pid")" || true
	iptables -t nat -D POSTROUTING -s $NET.0/24 ! -d $NET.0/24 -j MASQUERADE || true
	iptables -D FORWARD -i $BR -j ACCEPT || true
	iptables -D FORWARD -o $BR -j ACCEPT || true
	ip link del $BR || true
}

# start <node> <번호> [추가 QEMU 인자...]
start() {
	local n=$1 i=$2
	shift 2
	ip tuntap add dev "$BR$i" mode tap 2>/dev/null || true
	ip link set "$BR$i" master $BR up
	rm -f "$W/$n.pid"
	qemu-system-x86_64 -enable-kvm -cpu host -m 3072 -smp 2 -drive "file=$W/$n.qcow2,if=virtio" \
		-netdev "tap,id=n0,ifname=$BR$i,script=no,downscript=no" -device "virtio-net-pci,netdev=n0,mac=52:54:00:99:00:1$i" \
		-monitor "unix:$W/$n.mon,server,nowait" -display none -daemonize -pidfile "$W/$n.pid" "$@"
}

# wait_exit <node> <초>: QEMU가 끝날 때까지(설치가 끝나면 전원을 끈다)
wait_exit() {
	local end=$((SECONDS + $2))
	while running "$1"; do
		[ $SECONDS -lt $end ] || die "$1 이 $2 초 안에 꺼지지 않았다($1-last.png)"
		sleep 5
	done
}

# answer <node> <orbivisor 줄...>: 응답 파일을 쓰고 ISO를 만든다.
answer() {
	local n=$1
	shift
	{
		echo "d-i netcfg/get_hostname string $n"
		echo "d-i netcfg/get_domain string"
		echo "d-i netcfg/hostname string $n"
		echo "d-i passwd/root-password-crypted password $(openssl rand -hex 16 | openssl passwd -6 -stdin)"
		echo "d-i partman-auto/disk string /dev/vda"
		echo "d-i grub-installer/bootdev string /dev/vda"
		echo "d-i clock-setup/ntp boolean false"
		echo "d-i debian-installer/exit/poweroff boolean true"
		printf '%s\n' "$@"
	} >"$W/$n.cfg"
	"$HERE/../iso/build-iso.sh" --netinst "$NETINST" --deb "$DEB" --out "$W/$n.iso" --answer-file "$W/$n.cfg" >"$W/$n-build.log" 2>&1 ||
		die "$n ISO를 만들지 못했다: $(tail -n5 "$W/$n-build.log")"
	qemu-img create -q -f qcow2 "$W/$n.qcow2" 20G
}

# mount_disk·unmount_disk <node>: 꺼진 노드의 루트를 $W/mnt에 읽기 전용으로 붙인다.
mount_disk() {
	modprobe nbd max_part=8
	qemu-nbd -r -c /dev/nbd0 "$W/$1.qcow2"
	udevadm settle
	partprobe /dev/nbd0 || true
	vgchange -qq -ay "$1-vg"
	mkdir -p "$W/mnt"
	mount -o ro,noload "/dev/$1-vg/root" "$W/mnt"
}
unmount_disk() {
	mountpoint -q "$W/mnt" || return 0
	umount "$W/mnt"
	vgchange -qq -an "$1-vg"
	qemu-nbd -d /dev/nbd0 >/dev/null
}

# check_clean <node>: 붙인 디스크에 답·유닛·합류 토큰이 남지 않았고, 설치 로그의 단계가 모두 끝났다.
check_clean() {
	[ ! -e "$W/mnt/var/lib/orbivisor-firstboot" ] || die "$1: 첫 부팅 답이 남았다"
	[ ! -e "$W/mnt/etc/systemd/system/orbivisor-firstboot.service" ] || die "$1: 첫 부팅 유닛이 남았다"
	grep -q 'done firstboot' "$W/mnt/root/orbivisor-setup.log" || die "$1: 설치 로그에 firstboot 단계가 없다"
	if grep -rl 'token=oplj_' "$W/mnt/var/log" "$W/mnt/var/lib/cdebconf" "$W/mnt/root/orbivisor-setup.log" "$W/mnt/etc" 2>/dev/null; then
		die "$1: 로그나 설정에 합류 토큰이 남았다"
	fi
}

# until_ok <초> <설명> <명령...>
until_ok() {
	local end=$((SECONDS + $1)) what=$2
	shift 2
	until "$@" >/dev/null 2>&1; do
		[ $SECONDS -lt $end ] || die "$what: 시간 안에 되지 않았다"
		sleep 5
	done
}
online() { "$CTL" -o json node list | jq -e --argjson n "$1" '[.[] | select(.status.online == true)] | length == $n'; }

trap cleanup EXIT
step "네트워크"
ip link add $BR type bridge
ip addr add $NET.1/24 dev $BR
ip link set $BR up
sysctl -qw net.ipv4.ip_forward=1
iptables -t nat -A POSTROUTING -s $NET.0/24 ! -d $NET.0/24 -j MASQUERADE
iptables -I FORWARD -i $BR -j ACCEPT
iptables -I FORWARD -o $BR -j ACCEPT
dnsmasq --conf-file=/dev/null --interface=$BR --except-interface=lo --bind-interfaces --dhcp-range=$NET.50,$NET.99 \
	--dhcp-host=52:54:00:99:00:11,$NET.11 --dhcp-host=52:54:00:99:00:12,$NET.12 \
	--dhcp-leasefile="$W/leases" --pid-file="$W/dnsmasq.pid"

step "node1 설치(cluster=init)"
answer node1 'd-i orbivisor/cluster select init' 'd-i orbivisor/cluster-name string e2e' 'd-i orbivisor/sdn boolean false'
start node1 1 -cdrom "$W/node1.iso" -boot d -no-reboot
sleep 10
mon node1 key ret # 부트 메뉴는 시한 없이 기다린다
sleep 40
mon node1 shot "$W/node1-install.png"
wait_exit node1 1500

step "node1 첫 부팅"
start node1 1
until_ok 300 "node1 API" curl -fsk "https://$NET.11:8006/api/v1/cluster/ca"
sleep 20
mon node1 shot "$W/node1-console.png"
mon node1 cmd system_powerdown
wait_exit node1 300
mount_disk node1
check_clean node1
out="$W/mnt/root/orbivisor-cluster-init.txt"
[ "$(stat -c '%a %u' "$out")" = "600 0" ] || die "비밀번호 파일 권한: $(stat -c '%a %u' "$out")"
sed -n 's/^admin password (shown only once): //p' "$out" >"$W/admin-password"
fp=$(sed -n 's/^CA fingerprint: //p' "$out")
password=$(cat "$W/admin-password")
[ -n "$password" ] && [ -n "$fp" ] || die "관리자 비밀번호나 CA 지문이 없다"
if grep -rlF -- "$password" "$W/mnt/var/log" "$W/mnt/etc"; then die "관리자 비밀번호가 로그에 남았다"; fi
unmount_disk node1

step "node1 다시 켜고 로그인, 합류 URL"
start node1 1
until_ok 300 "로그인" "$CTL" login --server "https://$NET.11:8006" --ca-fingerprint "$fp" --password-file "$W/admin-password"
until_ok 180 "node1 online" online 1
url=$("$CTL" cluster join-token)

step "node2 설치(cluster=join, URL은 키보드로)"
answer node2 'd-i orbivisor/cluster select join'
if grep -aq "${url#*token=}" "$W/node2.iso"; then die "ISO에 토큰이 들어 있다"; fi
start node2 2 -cdrom "$W/node2.iso" -boot d -no-reboot
sleep 10
mon node2 key ret
sleep 40
mon node2 shot "$W/node2-ask.png"
mon node2 type "$url"
mon node2 key ret
sleep 10
mon node2 shot "$W/node2-install.png"
wait_exit node2 1500

step "node2 첫 부팅, 합류"
start node2 2
until_ok 300 "두 노드 online" online 2
"$CTL" node list
"$CTL" cluster status
sleep 20
mon node2 shot "$W/node2-console.png"
mon node2 cmd system_powerdown
wait_exit node2 300
mount_disk node2
check_clean node2
[ ! -e "$W/mnt/root/orbivisor-cluster-init.txt" ] || die "합류한 노드에 비밀번호 파일이 있다"
unmount_disk node2
step "통과"
