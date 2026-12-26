#!/bin/bash
# 설치 ISO의 응답 파일 경로와 클러스터 만들기·합류(계획 155)를 QEMU로 끝까지 본다.
#   1. 응답 파일(cluster=init)로 node1 설치 → 첫 부팅이 새 클러스터를 만든다 → 디스크에서 관리자 비밀번호 파일을 읽는다
#   2. 응답 파일(cluster=join)로 node2 설치 — 설치 화면이 묻는 합류 URL을 키보드로 넣는다 → 첫 부팅이 합류한다
#   3. 두 노드 online, 디스크에 합류 토큰·답이 남지 않음
# 쓰는 법: packaging/tests/iso-cluster-e2e.sh <netinst.iso> <orbivisor_*_amd64.deb> <orbivisorctl> <작업 디렉터리>
# Linux root(sudo). 필요: qemu-system-x86, qemu-utils, xorriso, dnsmasq-base, iptables, e2fsprogs(debugfs), jq, openssl, python3.
# 브리지 orbe2e(10.99.0.1/24)와 NAT 규칙을 만들고 끝나면 지운다. KVM이면 15분쯤 걸린다.
# KVM이 없으면(다른 아키텍처도) TCG로 돌고 기다리는 시간을 E2E_SLOW배(기본 8)로 늘린다. E2E_MEM: 노드 메모리(MiB, 기본 3072).
# root 없이: pasta --config-net --no-map-gw -- packaging/tests/iso-cluster-e2e.sh ...(사용자·네트워크 네임스페이스 안의 root)
set -euo pipefail

NETINST=$1 DEB=$2 CTL=$3 W=$4
HERE="$(cd "$(dirname "$0")" && pwd)"
BR=orbe2e NET=10.99.0
export ORBIVISOR_CONFIG="$W/orbivisorctl.json"
mkdir -p "$W"
if [ -w /dev/kvm ] && [ "$(uname -m)" = x86_64 ]; then
	ACCEL=(-accel kvm -cpu host) SLOW=1
else
	ACCEL=(-accel "tcg,thread=multi,tb-size=256" -cpu max) SLOW=${E2E_SLOW:-8}
fi

step() { echo "== $(date +%T) $*"; }
die() {
	echo "iso-cluster-e2e: $*" >&2
	exit 1
}

# mon <node> shot <png> | key <키...> | type <글자>: QEMU 모니터
mon() {
	python3 -I - "$SLOW" "$W/$1.mon" "${@:2}" <<'EOF'
import socket, struct, sys, time, zlib
s = socket.socket(socket.AF_UNIX)
slow = int(sys.argv.pop(1))
s.connect(sys.argv[1])
time.sleep(0.2)
def cmd(c):
    s.sendall((c + "\n").encode())
    time.sleep(0.1 * slow)
KEYS = {":": "shift-semicolon", "/": "slash", "?": "shift-slash", "=": "equal", "&": "shift-7",
        "-": "minus", "_": "shift-minus", ".": "dot"}
what, args = sys.argv[2], sys.argv[3:]
if what == "shot":
    # QEMU가 PNG 없이 빌드됐을 수 있어 PPM으로 받아 바꾼다.
    ppm = args[0] + ".ppm"
    cmd("screendump " + ppm)
    time.sleep(slow)
    _, size, _, rgb = open(ppm, "rb").read().split(b"\n", 3)
    w, h = map(int, size.split())
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    rows = b"".join(b"\0" + rgb[y * w * 3:(y + 1) * w * 3] for y in range(h))
    with open(args[0], "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))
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
	read_disk "$1" &&
		journalctl -D "$W/mnt/var/log/journal" -u orbivisor-firstboot -u orbivisord --no-pager |
		sed 's/\(opl[jk]_\)[A-Za-z0-9_-]*/\1***/g' >"$W/$1-journal.log"
}

cleanup() {
	local code=$?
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
	qemu-system-x86_64 "${ACCEL[@]}" -m "${E2E_MEM:-3072}" -smp 2 -drive "file=$W/$n.qcow2,if=virtio" \
		-netdev "tap,id=n0,ifname=$BR$i,script=no,downscript=no" -device "virtio-net-pci,netdev=n0,mac=52:54:00:99:00:1$i" \
		-monitor "unix:$W/$n.mon,server,nowait" -display none -daemonize -pidfile "$W/$n.pid" "$@"
}

# wait_exit <node> <초>: QEMU가 끝날 때까지(설치가 끝나면 전원을 끈다)
wait_exit() {
	local end=$((SECONDS + $2 * SLOW))
	while running "$1"; do
		[ $SECONDS -lt $end ] || die "$1 이 $(($2 * SLOW))초 안에 꺼지지 않았다($1-last.png)"
		sleep 5
	done
}

# boot_menu <node>: 부트 메뉴(vesamenu, 640x480)가 뜨면 기본 항목을 고른다. 30초 안에 누르지 않으면 음성 합성 설치로 넘어간다.
boot_menu() {
	local end=$((SECONDS + 60 * SLOW))
	until mon "$1" shot "$W/$1-menu.png" 2>/dev/null && [ "$(sed -n 2p "$W/$1-menu.png.ppm" | tr -d '\0')" = "640 480" ]; do
		[ $SECONDS -lt $end ] || die "$1: 부트 메뉴가 뜨지 않았다($1-menu.png)"
		sleep 1
	done
	mon "$1" key ret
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

# root_offset <raw>: LVM 파티션(MBR)의 메타데이터에서 LV root가 시작하는 바이트 자리를 찾는다.
root_offset() {
	python3 -I - "$1" "$(sfdisk -J "$1" | jq '[.partitiontable.partitions[] | select(.type == "8e")][0].start * 512')" <<'EOF'
import re, struct, sys
pv = int(sys.argv[2])
with open(sys.argv[1], "rb") as f:
    f.seek(pv + 4096)
    header = f.read(512)
    assert header[4:20] == b" LVM2 x[5A%r0N*>", "LVM 메타데이터가 없다"
    offset, size = struct.unpack_from("<QQ", header, 40)
    f.seek(pv + 4096 + offset)
    text = f.read(size).decode()
extent = int(re.search(r"extent_size = (\d+)", text)[1])
pe_start = int(re.search(r"pe_start = (\d+)", text)[1])
root = text[re.search(r"\n\s*root \{", text).start():]
first = int(re.search(r'stripes = \[\s*"pv0", (\d+)', root)[1])
print(pv + (pe_start + first * extent) * 512)
EOF
}

# read_disk <node>: 꺼진 노드의 루트에서 볼 디렉터리를 $W/mnt로 꺼낸다(호스트에 붙이지 않는다). $ROOTFS는 debugfs가 읽는 자리.
read_disk() {
	rm -rf "${W:?}/mnt"
	mkdir -p "$W/mnt/var"
	qemu-img convert -O raw "$W/$1.qcow2" "$W/$1.raw"
	ROOTFS="$W/$1.raw?offset=$(root_offset "$W/$1.raw")"
	debugfs -f - "$ROOTFS" >"$W/$1-debugfs.log" 2>&1 <<EOF
rdump /etc /root $W/mnt
rdump /var/log /var/lib $W/mnt/var
EOF
	# 꺼내지 못했는데 "남은 것이 없다"로 보지 않게
	[ -s "$W/mnt/root/orbivisor-setup.log" ] && [ -s "$W/mnt/etc/fstab" ] && [ -d "$W/mnt/var/lib/dpkg" ] && [ -d "$W/mnt/var/log/journal" ]
}

# check_clean <node>: 꺼낸 디스크에 답·유닛·합류 토큰이 남지 않았고, 설치 로그의 단계가 모두 끝났다.
check_clean() {
	[ ! -e "$W/mnt/var/lib/orbivisor-firstboot" ] || die "$1: 첫 부팅 답이 남았다"
	[ ! -e "$W/mnt/etc/systemd/system/orbivisor-firstboot.service" ] || die "$1: 첫 부팅 유닛이 남았다"
	grep -q 'done firstboot' "$W/mnt/root/orbivisor-setup.log" || die "$1: 설치 로그에 firstboot 단계가 없다"
	if grep -rl 'token=opl[jk]_' "$W/mnt/var/log" "$W/mnt/var/lib/cdebconf" "$W/mnt/root/orbivisor-setup.log" "$W/mnt/etc" 2>/dev/null; then
		die "$1: 로그나 설정에 합류 토큰이 남았다"
	fi
}

# until_ok <초> <설명> <명령...>
until_ok() {
	local end=$((SECONDS + $1 * SLOW)) what=$2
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
# 네임스페이스 안에서는 사용자·그룹을 바꿀 수 없어 root로 둔다.
dnsmasq --user= --group= --conf-file=/dev/null --interface=$BR --except-interface=lo --bind-interfaces --dhcp-range=$NET.50,$NET.99 \
	--dhcp-host=52:54:00:99:00:11,$NET.11 --dhcp-host=52:54:00:99:00:12,$NET.12 \
	--dhcp-leasefile="$W/leases" --pid-file="$W/dnsmasq.pid"

step "node1 설치(cluster=init)"
answer node1 'd-i orbivisor/cluster select init' 'd-i orbivisor/cluster-name string e2e' 'd-i orbivisor/sdn boolean false'
start node1 1 -cdrom "$W/node1.iso" -boot d -no-reboot
boot_menu node1
sleep $((40 * SLOW))
mon node1 shot "$W/node1-install.png"
wait_exit node1 1500

step "node1 첫 부팅"
start node1 1
until_ok 300 "node1 API" curl -fsk "https://$NET.11:8006/api/v1/cluster/ca"
sleep $((20 * SLOW))
mon node1 shot "$W/node1-console.png"
mon node1 cmd system_powerdown
wait_exit node1 300
read_disk node1 || die "node1 디스크를 읽지 못했다(node1-debugfs.log)"
check_clean node1
out="$W/mnt/root/orbivisor-cluster-init.txt"
owner=$(debugfs -R 'stat /root/orbivisor-cluster-init.txt' "$ROOTFS" 2>/dev/null | tr -s ' ')
grep -q 'Mode: 0600 ' <<<"$owner" && grep -q '^User: 0 ' <<<"$owner" || die "비밀번호 파일 권한: $owner"
sed -n 's/^admin password (shown only once): //p' "$out" >"$W/admin-password"
fp=$(sed -n 's/^CA fingerprint: //p' "$out")
password=$(cat "$W/admin-password")
[ -n "$password" ] && [ -n "$fp" ] || die "관리자 비밀번호나 CA 지문이 없다"
if grep -rlF -- "$password" "$W/mnt/var/log" "$W/mnt/etc"; then die "관리자 비밀번호가 로그에 남았다"; fi

step "node1 다시 켜고 로그인, 합류 URL"
start node1 1
until_ok 300 "로그인" "$CTL" login --server "https://$NET.11:8006" --ca-fingerprint "$fp" --password-file "$W/admin-password"
until_ok 180 "node1 online" online 1
# CA 키가 잠긴 클러스터: 복구 코드로 node2의 인증서에 미리 서명한 토큰(계획 171)
grep -o 'OCA1-[A-Z0-9-]*' "$out" >"$W/recovery-code"
url=$("$CTL" cluster join-token --name node2 --address "$NET.12" --recovery-code-file "$W/recovery-code")

step "node2 설치(cluster=join, URL은 키보드로)"
answer node2 'd-i orbivisor/cluster select join'
if grep -aq "${url#*token=}" "$W/node2.iso"; then die "ISO에 토큰이 들어 있다"; fi
start node2 2 -cdrom "$W/node2.iso" -boot d -no-reboot
boot_menu node2
sleep $((40 * SLOW))
mon node2 shot "$W/node2-ask.png"
mon node2 type "$url"
mon node2 key ret
sleep $((10 * SLOW))
mon node2 shot "$W/node2-install.png"
wait_exit node2 1500

step "node2 첫 부팅, 합류"
start node2 2
until_ok 300 "두 노드 online" online 2
"$CTL" node list
"$CTL" cluster status
sleep $((20 * SLOW))
mon node2 shot "$W/node2-console.png"
mon node2 cmd system_powerdown
wait_exit node2 300
read_disk node2 || die "node2 디스크를 읽지 못했다(node2-debugfs.log)"
check_clean node2
[ ! -e "$W/mnt/root/orbivisor-cluster-init.txt" ] || die "합류한 노드에 비밀번호 파일이 있다"
step "통과"
