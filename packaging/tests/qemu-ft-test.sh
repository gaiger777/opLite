#!/bin/bash
# packaging/qemu-ft/build.sh가 만든 RPM을 깔아 COLO가 되는 QEMU인지 본다. 버리는 el10 컨테이너에서 root로 돌린다.
#   docker run --rm -v "$PWD:/src:ro" -v <rpm 폴더>:/rpm:ro rockylinux/rockylinux:10 bash /src/packaging/tests/qemu-ft-test.sh /rpm
set -eu
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
RPMS=$1
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
FAILED=0
ok() { echo "ok   $1"; }
fail() {
	echo "FAIL $1"
	FAILED=1
}
check() { if eval "$2" >"$WORK/out" 2>&1; then ok "$1"; else fail "$1: $(tail -n 3 "$WORK/out")"; fi; }

VERSION=$(sed -n 's/^version=//p' "$ROOT/packaging/qemu-ft/qemu.lock")
RELEASE=$(sed -n 's/^release=//p' "$ROOT/packaging/qemu-ft/qemu.lock")
QEMU=/opt/orbivisor/qemu-ft/bin/qemu-system-$(uname -m)

# 해시가 다르면 컴파일하기 전에 멈춘다.
mkdir "$WORK/cache"
echo "not qemu" >"$WORK/cache/qemu-$VERSION.tar.xz"
if bash "$ROOT/packaging/qemu-ft/build.sh" --out "$WORK/none" --cache "$WORK/cache" 2>"$WORK/err"; then
	fail "a source with another hash was built"
else
	check "a source with another hash is refused" "grep -q 'does not match the sha256' '$WORK/err'"
fi

# 패치를 고치고 번호를 그대로 두면 멈춘다.
cp -r "$ROOT/packaging/qemu-ft" "$WORK/changed"
echo >>"$WORK/changed/pflash-dirty.patch"
if bash "$WORK/changed/build.sh" --out "$WORK/none" --cache "$WORK/cache" 2>"$WORK/err"; then
	fail "changed patches were built under the same release"
else
	check "changed patches need a new release" "grep -q 'raise release' '$WORK/err'"
fi

dnf -yq install "$RPMS/orbivisor-qemu-ft-$VERSION-$RELEASE.el10.$(uname -m).rpm" python3 >/dev/null 2>&1
check "version $VERSION release $RELEASE" "$QEMU --version | grep -qF 'version $VERSION (orbivisor-$RELEASE)'"
for object in colo-compare filter-mirror filter-redirector filter-rewriter tls-creds-x509; do
	check "object $object" "$QEMU -M none -object $object,help"
done
check "nothing outside its own directory" "! rpm -ql orbivisor-qemu-ft | grep -v '^/opt/orbivisor'"
cat >"$WORK/qmp.py" <<'PY'
import json, subprocess, sys
p = subprocess.Popen([sys.argv[1], "-M", "none", "-nodefaults", "-display", "none", "-qmp", "stdio"], stdin=-1, stdout=-1, text=True)
def ask(cmd):
    p.stdin.write(json.dumps({"execute": cmd}) + "\n"); p.stdin.flush()
    while True:
        r = json.loads(p.stdout.readline())
        if "return" in r: return r["return"]
p.stdout.readline()
ask("qmp_capabilities")
schema = ask("query-qmp-schema")
commands = {e["name"] for e in schema if e["meta-type"] == "command"}
values = {v for e in schema if e["meta-type"] == "enum" for v in e.get("values", [])}
missing = [n for n in ("x-colo-lost-heartbeat", "x-blockdev-change", "nbd-server-start") if n not in commands]
missing += [n for n in ("replication", "quorum", "x-colo") if n not in values]
ask("quit")
print(missing)
sys.exit(bool(missing))
PY
check "QMP commands and block drivers" "python3 '$WORK/qmp.py' $QEMU"
# 노드가 VM을 켤 때 쓰는 것
check "seccomp" "$QEMU -M none -sandbox on,obsolete=deny,resourcecontrol=deny,spawn=deny -display none -version"
check "devices" "for d in virtio-blk-pci virtio-net-pci virtio-scsi-pci virtio-serial-pci virtio-mem-pci pcie-root-port; do $QEMU -device help 2>&1 | grep -q \"\\\"\$d\\\"\" || { echo \$d; exit 1; }; done"
# TLS 악수를 시작하고 말이 없는 손님이 있어도 NBD 서버가 멈춘다(nbd-stop-handshake.patch).
cat >"$WORK/nbd.py" <<'PY'
import json, socket, struct, subprocess, sys, threading
p = subprocess.Popen([sys.argv[1], "-M", "none", "-nodefaults", "-display", "none", "-qmp", "stdio",
                      "-object", "tls-creds-anon,id=tls,endpoint=server"], stdin=-1, stdout=-1, text=True)
def ask(cmd, **args):
    p.stdin.write(json.dumps({"execute": cmd, "arguments": args}) + "\n"); p.stdin.flush()
    while True:
        r = json.loads(p.stdout.readline())
        if "event" not in r: return r
p.stdout.readline()
ask("qmp_capabilities")
r = ask("nbd-server-start", addr={"type": "inet", "data": {"host": "127.0.0.1", "port": "10809"}}, **{"tls-creds": "tls"})
assert "return" in r, r
s = socket.create_connection(("127.0.0.1", 10809), 5)
s.recv(18, socket.MSG_WAITALL)
s.sendall(struct.pack(">I", 3) + b"IHAVEOPT" + struct.pack(">II", 5, 0))
assert struct.unpack(">QIII", s.recv(20, socket.MSG_WAITALL))[2] == 1
t = threading.Timer(10, p.kill); t.start()
assert ask("nbd-server-stop") == {"return": {}}
t.cancel(); ask("quit")
PY
check "the NBD server stops during a TLS handshake" "python3 '$WORK/nbd.py' '$QEMU'"
exit $FAILED
