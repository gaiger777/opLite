#!/bin/bash
# 게스트 도구(계획 96): linux/install.sh가 종류·망·init마다 무엇을 하는지(가짜 apt-get·systemctl·rc-service를 PATH 앞에,
# ORBIVISOR_TOOLS_ROOT 밑에 씀), build.sh가 같은 입력에 같은 ISO를 만드는지(xorriso가 있을 때).
# 쓰는 법: bash packaging/tests/guest-tools-test.sh   (ORBIVISOR_SH="busybox sh"면 그 셸로 install.sh를 돈다)
set -eu

GT="$(cd "$(dirname "$0")/../guest-tools" && pwd)"
SH=${ORBIVISOR_SH:-sh}
WORK="$(mktemp -d)"
trap 'rm -rf "${WORK:?}"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }
sha() { if command -v sha256sum >/dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }

# 도구 CD 모양(에이전트는 가짜 바이너리)
TOOLS="$WORK/tools"
mkdir -p "$TOOLS/linux"
cp -R "$GT"/linux/. "$TOOLS/linux/"
printf '#!/bin/sh\necho fake agent\n' >"$TOOLS/linux/orbivisor-agent.x86_64"
printf '#!/bin/sh\necho fake arm agent\n' >"$TOOLS/linux/orbivisor-agent.aarch64"
echo "9.9.9" >"$TOOLS/VERSION"
(cd "$TOOLS" && sha linux/orbivisor-agent.x86_64 linux/orbivisor-agent.aarch64 linux/hooks/*) >"$TOOLS/SHA256SUMS"

# 가짜 명령: 부른 인자를 $FAKE_LOG에 한 줄씩. apt-get은 FAKE_APT=ok|fail, systemctl is-active는 FAKE_QGA=active|inactive,
# uname -m은 FAKE_ARCH(기본 x86_64).
BIN="$WORK/bin"
mkdir -p "$BIN"
for cmd in apt-get systemctl rc-service rc-update; do
	cat >"$BIN/$cmd" <<EOF
#!/bin/sh
echo "$cmd \$*" >>"\$FAKE_LOG"
case "$cmd \$1" in
"apt-get install" | "apt-get -y") [ "\${FAKE_APT:-ok}" = ok ] ;;
"apt-get -q") [ "\${FAKE_APT:-ok}" = ok ] ;;
"systemctl is-active") [ "\${FAKE_QGA:-inactive}" = active ] ;;
"rc-service qemu-guest-agent") [ "\$2" != status ] || [ "\${FAKE_QGA:-inactive}" = active ] ;;
*) true ;;
esac
EOF
	chmod 0755 "$BIN/$cmd"
done
cat >"$BIN/uname" <<'EOF'
#!/bin/sh
[ "$1" = -m ] && { echo "${FAKE_ARCH:-x86_64}"; exit 0; }
exec /usr/bin/uname "$@"
EOF
chmod 0755 "$BIN/uname"

# 한 경우를 돈다: run <이름> <init: systemd|openrc> <install.sh 인자…>. 결과: $ROOT, $FAKE_LOG, $RC
run() {
	name=$1 init=$2
	shift 2
	ROOT="$WORK/root-$name"
	FAKE_LOG="$WORK/log-$name"
	mkdir -p "$ROOT/var/log"
	: >"$FAKE_LOG"
	[ "$init" = systemd ] && mkdir -p "$ROOT/run/systemd/system"
	# openrc 경우에만 rc-service가 PATH에 보이게(systemd 경우는 지운 PATH 복사본)
	path="$BIN"
	if [ "$init" = systemd ]; then
		path="$WORK/bin-$name"
		mkdir -p "$path"
		for c in apt-get systemctl uname; do ln -sf "$BIN/$c" "$path/$c"; done
	fi
	export FAKE_LOG
	set +e
	PATH="$path:$PATH" ORBIVISOR_TOOLS_ROOT="$ROOT" $SH "$TOOLS/linux/install.sh" --tools "$TOOLS" "$@" >"$WORK/out-$name" 2>&1
	RC=$?
	set -e
}
has() { grep -qx -- "$2" "$1" || fail "$1 has no line '$2':
$(cat "$1")"; }
lacks() { ! grep -q -- "$2" "$1" || fail "$1 has '$2':
$(cat "$1")"; }

# 1. auto + 저장소에 닿음 → 배포판 qemu-guest-agent
FAKE_APT=ok run auto-online systemd --kind auto
[ $RC = 0 ] || fail "auto-online rc=$RC $(cat "$WORK/out-auto-online")"
has "$FAKE_LOG" "apt-get -y -q install qemu-guest-agent"
has "$FAKE_LOG" "systemctl restart qemu-guest-agent"
[ ! -e "$ROOT/usr/local/sbin/orbivisor-agent" ] || fail "auto-online installed the orbivisor agent"
grep -q "installed qemu-guest-agent" "$ROOT/var/log/orbivisor-tools.log" || fail "auto-online log"

# 2. auto + 망 끊김 → Orbivisor 에이전트(바이너리·정책·단위·켜기)
FAKE_APT=fail run auto-offline systemd --kind auto
[ $RC = 0 ] || fail "auto-offline rc=$RC $(cat "$WORK/out-auto-offline")"
cmp -s "$ROOT/usr/local/sbin/orbivisor-agent" "$TOOLS/linux/orbivisor-agent.x86_64" || fail "auto-offline agent binary"
[ -x "$ROOT/usr/local/sbin/orbivisor-agent" ] || fail "auto-offline agent not executable"
[ -f "$ROOT/etc/orbivisor-agent/policy.toml" ] || fail "auto-offline policy"
[ -d "$ROOT/etc/orbivisor-agent/hooks.d/pre-freeze" ] || fail "auto-offline hooks dir"
[ -f "$ROOT/etc/systemd/system/orbivisor-agent.service" ] || fail "auto-offline unit"
has "$FAKE_LOG" "systemctl enable --now orbivisor-agent"
# DB 훅의 본보기는 놓되 켜지 않는다(계획 160).
for h in postgresql mysql oracle; do
	[ -x "$ROOT/usr/local/share/orbivisor-agent/hooks/$h" ] || fail "auto-offline hook $h"
done
[ -z "$(ls "$ROOT/etc/orbivisor-agent/hooks.d/pre-freeze")" ] || fail "auto-offline enabled a hook"

# 3. qemu_ga + 망 끊김 → 실패, 에이전트 없음
FAKE_APT=fail run qga-offline systemd --kind qemu_ga
[ $RC = 1 ] || fail "qga-offline rc=$RC"
[ ! -e "$ROOT/usr/local/sbin/orbivisor-agent" ] || fail "qga-offline installed the orbivisor agent"

# 4. orbivisor → 꾸러미 관리자를 부르지 않음, aarch64 바이너리
FAKE_APT=ok FAKE_ARCH=aarch64 run oga systemd --kind orbivisor
[ $RC = 0 ] || fail "oga rc=$RC $(cat "$WORK/out-oga")"
lacks "$FAKE_LOG" "apt-get"
cmp -s "$ROOT/usr/local/sbin/orbivisor-agent" "$TOOLS/linux/orbivisor-agent.aarch64" || fail "oga aarch64 binary"

# 5. 이미 qemu-ga가 돎 → 아무것도 하지 않음
FAKE_QGA=active run running systemd --kind auto
[ $RC = 0 ] || fail "running rc=$RC"
lacks "$FAKE_LOG" "apt-get"
grep -q "already running" "$ROOT/var/log/orbivisor-tools.log" || fail "running log"

# 6. 체크섬이 다른 바이너리 → 실패
cp "$TOOLS/SHA256SUMS" "$WORK/sums"
sed 's/^[0-9a-f]\{8\}/00000000/' "$WORK/sums" >"$TOOLS/SHA256SUMS"
FAKE_APT=fail run badsum systemd --kind auto
cp "$WORK/sums" "$TOOLS/SHA256SUMS"
[ $RC = 1 ] || fail "badsum rc=$RC"
[ ! -e "$ROOT/usr/local/sbin/orbivisor-agent" ] || fail "badsum installed the agent"
grep -q "checksum mismatch" "$ROOT/var/log/orbivisor-tools.log" || fail "badsum log"

# 7. OpenRC(Alpine 모양) + 망 끊김 → init 스크립트·rc-update
FAKE_APT=fail run openrc openrc --kind auto
[ $RC = 0 ] || fail "openrc rc=$RC $(cat "$WORK/out-openrc")"
[ -x "$ROOT/etc/init.d/orbivisor-agent" ] || fail "openrc init script"
has "$FAKE_LOG" "rc-update add orbivisor-agent default"
has "$FAKE_LOG" "rc-service orbivisor-agent restart"

# 7a. 이미 깔린 에이전트가 CD와 같음 → 그대로, 다시 시작 없음
seed() { # seed <이름> <바이너리 내용>: 깔린 에이전트와 게스트 주인이 고친 정책
	mkdir -p "$WORK/root-$1/usr/local/sbin" "$WORK/root-$1/etc/orbivisor-agent"
	printf '%s' "$2" >"$WORK/root-$1/usr/local/sbin/orbivisor-agent"
	chmod 0755 "$WORK/root-$1/usr/local/sbin/orbivisor-agent"
	echo 'deny = ["file-write"]' >"$WORK/root-$1/etc/orbivisor-agent/policy.toml"
}
seed same x
cp "$TOOLS/linux/orbivisor-agent.x86_64" "$WORK/root-same/usr/local/sbin/orbivisor-agent"
run same systemd --kind auto
[ $RC = 0 ] || fail "same rc=$RC $(cat "$WORK/out-same")"
lacks "$FAKE_LOG" "systemctl restart orbivisor-agent"
grep -q "already installed" "$ROOT/var/log/orbivisor-tools.log" || fail "same log"

# 7b. 깔린 에이전트가 CD와 다름 → 바이너리만 바뀌고 다시 시작, 정책·단위는 그대로
seed newer old-agent
run newer systemd --kind auto
[ $RC = 0 ] || fail "newer rc=$RC $(cat "$WORK/out-newer")"
cmp -s "$ROOT/usr/local/sbin/orbivisor-agent" "$TOOLS/linux/orbivisor-agent.x86_64" || fail "newer agent binary"
[ -x "$ROOT/usr/local/sbin/orbivisor-agent" ] || fail "newer agent not executable"
[ ! -e "$ROOT/usr/local/sbin/orbivisor-agent.new" ] || fail "newer left .new"
grep -q 'file-write' "$ROOT/etc/orbivisor-agent/policy.toml" || fail "newer overwrote the policy"
[ ! -e "$ROOT/etc/systemd/system/orbivisor-agent.service" ] || fail "newer wrote the unit"
has "$FAKE_LOG" "systemctl restart orbivisor-agent"
lacks "$FAKE_LOG" "apt-get"
grep -q "updated orbivisor-agent" "$ROOT/var/log/orbivisor-tools.log" || fail "newer log"

# 7c. 깔린 에이전트가 다르지만 CD 체크섬이 틀림 → 그대로, 실패
seed badsum2 old-agent
cp "$TOOLS/SHA256SUMS" "$WORK/sums"
sed 's/^[0-9a-f]\{8\}/00000000/' "$WORK/sums" >"$TOOLS/SHA256SUMS"
run badsum2 systemd --kind auto
cp "$WORK/sums" "$TOOLS/SHA256SUMS"
[ $RC = 1 ] || fail "badsum2 rc=$RC"
[ "$(cat "$ROOT/usr/local/sbin/orbivisor-agent")" = old-agent ] || fail "badsum2 replaced the agent"
lacks "$FAKE_LOG" "systemctl restart orbivisor-agent"
grep -q "checksum mismatch" "$ROOT/var/log/orbivisor-tools.log" || fail "badsum2 log"

# 7d. OpenRC에서 바뀜 → rc-service로 다시 시작
seed newer-openrc old-agent
run newer-openrc openrc --kind orbivisor
[ $RC = 0 ] || fail "newer-openrc rc=$RC $(cat "$WORK/out-newer-openrc")"
cmp -s "$ROOT/usr/local/sbin/orbivisor-agent" "$TOOLS/linux/orbivisor-agent.x86_64" || fail "newer-openrc agent binary"
has "$FAKE_LOG" "rc-service orbivisor-agent restart"
lacks "$FAKE_LOG" "rc-update add orbivisor-agent default"

# 7e. DB 훅(계획 160): 가짜 su·ps·psql·sqlplus·mysql로 무엇을 부르는지, 실패를 알리는지
H="$GT/linux/hooks" HB="$WORK/hookbin" HL="$WORK/hook.log"
mkdir -p "$HB" "$WORK/ora/bin" "$WORK/hookconf"
# su OWNER -s SHELL -c CMD [이름 인자…] → 그 셸로 그냥 돈다
cat >"$HB/su" <<'EOF'
#!/bin/sh
echo "su $1" >>"$HL"; shift; sh=$2; shift 3; cmd=$1; shift
exec "$sh" -c "$cmd" "$@"
EOF
cat >"$HB/psql" <<'EOF'
#!/bin/sh
echo "psql $*" >>"$HL"; [ "${FAKE_DB:-ok}" = ok ]
EOF
cat >"$HB/ps" <<'EOF'
#!/bin/sh
me=$(id -un); echo "$me ora_pmon_ORCL"; echo "grid asm_pmon_+ASM"; echo "$me ora_pmon_RAC1"; echo "nobody ora_pmon_ORCL"
EOF
# timeout -k N SECS CMD…(맥에는 없다)
cat >"$HB/timeout" <<'EOF'
#!/bin/sh
echo "timeout $3" >>"$HL"; shift 3; exec "$@"
EOF
: >"$WORK/ora/bin/oracle"
cat >"$WORK/ora/bin/sqlplus" <<'EOF'
#!/bin/sh
echo "sqlplus $ORACLE_SID $*" >>"$HL"; cat >>"$HL"; [ "${FAKE_DB:-ok}" = ok ]
EOF
chmod 0755 "$HB"/* "$WORK/ora/bin/sqlplus"
printf '# 설명\nORCL:%s:N\nRAC:%s:N\n' "$WORK/ora" "$WORK/ora" >"$WORK/oratab"
export HL
hook() { : >"$HL"; PATH="$HB:$PATH" ORBIVISOR_HOOK_CONF="$WORK/hookconf" ORBIVISOR_HOOK_RUN="$WORK/hookrun" ORBIVISOR_HOOK_ORATAB="$WORK/oratab" $SH "$H/$1" "$2" </dev/null; }
hook postgresql freeze || fail "postgresql hook"
grep -q "^psql .*-p 5432 -c CHECKPOINT" "$HL" || fail "postgresql: $(cat "$HL")"
if FAKE_DB=down hook postgresql freeze; then fail "postgresql hook hid a failure"; fi
hook postgresql thaw && [ ! -s "$HL" ] || fail "postgresql thaw did something"
hook oracle freeze || fail "oracle hook"
[ "$(grep -c '^sqlplus ' "$HL")" = 2 ] || fail "oracle instances: $(cat "$HL")"
has "$HL" "sqlplus RAC1 -S -L / as sysdba"
has "$HL" "timeout 15"
lacks "$HL" "su nobody"
grep -q "alter system checkpoint" "$HL" || fail "oracle checkpoint"
lacks "$HL" "begin backup"
if FAKE_DB=down hook oracle freeze >/dev/null; then fail "oracle hook hid a failure"; fi
# MySQL은 잠금을 쥔 접속을 남기고 녹일 때 끝낸다(/proc·setsid가 있는 Linux에서만).
if [ -d /proc/self ] && command -v setsid >/dev/null; then
	cat >"$HB/mysql" <<'EOF'
#!/bin/sh
echo "mysql $*" >>"$HL"
while read -r l; do
	echo "$l" >>"$HL"
	case "$l" in "SELECT 'locked';") [ "${FAKE_DB:-ok}" = ok ] || exit 1; echo locked ;; esac
done
EOF
	chmod 0755 "$HB/mysql"
	hook mysql freeze || fail "mysql hook"
	has "$HL" "FLUSH TABLES WITH READ LOCK;"
	lacks "$HL" "SLEEP"
	pid=$(cat "$WORK/hookrun/pid")
	kill -0 "$pid" || fail "mysql hook does not hold the lock"
	hook mysql thaw || fail "mysql thaw"
	for _ in 1 2 3 4 5; do kill -0 "$pid" 2>/dev/null || break; sleep 1; done
	if kill -0 "$pid" 2>/dev/null; then fail "mysql lock left"; fi
	if pgrep -f "^sleep 180$" >/dev/null; then fail "mysql client left"; fi
	[ ! -e "$WORK/hookrun" ] || fail "mysql run dir left"
	if FAKE_DB=down hook mysql freeze >/dev/null; then fail "mysql hook hid a failure"; fi
	[ ! -e "$WORK/hookrun" ] || fail "mysql run dir left after a failure"
fi

# 8. 잘못된 종류
run badkind systemd --kind vmware
[ $RC = 2 ] || fail "badkind rc=$RC"

# 9. 다시 깔기 boothook(계획 141): 호스트가 만드는 모양(표·종류·설치 몸통 함수 + reinstall.sh 몸통)으로 맞춰 돈다.
# 설치 몸통은 가짜(FAKE_BOOT=ok|fail), systemd-run은 가짜(부른 인자를 남김).
# shellcheck disable=SC2016
boothook() {
	{
		printf '#!/bin/sh\ntoken=%s\nkind=orbivisor\ntools_bootstrap() (\nset -- "$kind"\n' "$1"
		printf 'echo "bootstrap $1" >>"$FAKE_LOG"; [ "${FAKE_BOOT:-ok}" = ok ]\n)\n'
		sed '/^#/d' "$GT/linux/reinstall.sh"
	} >"$WORK/boothook.sh"
	chmod 0755 "$WORK/boothook.sh"
}
# shellcheck disable=SC2016
printf '#!/bin/sh\necho "systemd-run $*" >>"$FAKE_LOG"\n' >"$BIN/systemd-run"
chmod 0755 "$BIN/systemd-run"
RB="$WORK/reinstall-root"
mkdir -p "$RB/run/systemd/system" "$RB/var/log"
export FAKE_LOG="$WORK/reinstall.log"
: >"$FAKE_LOG"
boothook 0123456789abcdef
# 표시 파일이 없으면 systemd-run으로 자기를 떼어 돈다(설치는 아직 안 함).
PATH="$BIN:$PATH" ORBIVISOR_TOOLS_ROOT="$RB" $SH "$WORK/boothook.sh" || fail "reinstall launch"
has "$FAKE_LOG" "systemd-run --no-block --quiet --collect --unit=orbivisor-tools-reinstall /bin/sh $WORK/boothook.sh run"
lacks "$FAKE_LOG" "bootstrap"
# 떼어 돈 쪽: 설치가 실패하면 표를 적지 않는다(다음 부팅에 다시).
if PATH="$BIN:$PATH" ORBIVISOR_TOOLS_ROOT="$RB" FAKE_BOOT=fail $SH "$WORK/boothook.sh" run; then fail "failed reinstall rc"; fi
has "$FAKE_LOG" "bootstrap orbivisor"
[ ! -e "$RB/var/lib/orbivisor-agent/reinstall" ] || fail "marker after a failed reinstall"
grep -q "failed; retrying at next boot" "$RB/var/log/orbivisor-tools.log" || fail "failed reinstall log"
# 성공하면 표를 적고, 그 뒤 부팅에는 아무것도 하지 않는다.
PATH="$BIN:$PATH" ORBIVISOR_TOOLS_ROOT="$RB" $SH "$WORK/boothook.sh" run || fail "reinstall run"
[ "$(cat "$RB/var/lib/orbivisor-agent/reinstall")" = 0123456789abcdef ] || fail "marker"
: >"$FAKE_LOG"
PATH="$BIN:$PATH" ORBIVISOR_TOOLS_ROOT="$RB" $SH "$WORK/boothook.sh" || fail "reinstall again"
PATH="$BIN:$PATH" ORBIVISOR_TOOLS_ROOT="$RB" $SH "$WORK/boothook.sh" run || fail "reinstall run again"
[ ! -s "$FAKE_LOG" ] || fail "reran with the same token: $(cat "$FAKE_LOG")"
# 새 표(다시 다시 깔기)면 다시 돈다. systemd가 없으면 nohup으로 떼어 돈다.
boothook fedcba9876543210
rmdir "$RB/run/systemd/system"
PATH="$BIN:$PATH" ORBIVISOR_TOOLS_ROOT="$RB" $SH "$WORK/boothook.sh" || fail "nohup launch"
for _ in 1 2 3 4 5 6 7 8 9 10; do
	[ "$(cat "$RB/var/lib/orbivisor-agent/reinstall")" = fedcba9876543210 ] && break
	sleep 1
done
[ "$(cat "$RB/var/lib/orbivisor-agent/reinstall")" = fedcba9876543210 ] || fail "nohup reinstall marker"
lacks "$FAKE_LOG" "systemd-run"
# 상대 경로로는 떼어 돌지 않는다.
boothook 00000000000000aa
if (cd "$WORK" && PATH="$BIN:$PATH" ORBIVISOR_TOOLS_ROOT="$RB" $SH boothook.sh 2>/dev/null); then fail "relative path"; fi

# 10. build.sh: 같은 입력이면 같은 ISO, 이름표 OBVTOOLS, 체크섬 목록에 모든 파일
if command -v xorriso >/dev/null; then
	agents="$WORK/agents"
	mkdir -p "$agents"
	for f in orbivisor-agent.x86_64 orbivisor-agent.aarch64 orbivisor-agent.amd64 orbivisor-agent-x64.msi orbivisor-agent-arm64.msi; do
		echo "$f" >"$agents/$f"
	done
	SOURCE_DATE_EPOCH=1700000000 bash "$GT/build.sh" --out "$WORK/iso1" --agents "$agents" --version 9.9.9 >/dev/null
	SOURCE_DATE_EPOCH=1700000000 bash "$GT/build.sh" --out "$WORK/iso2" --agents "$agents" --version 9.9.9 >/dev/null
	cmp "$WORK/iso1/orbivisor-guest-tools-9.9.9.iso" "$WORK/iso2/orbivisor-guest-tools-9.9.9.iso" || fail "ISO not reproducible"
	xorriso -indev "$WORK/iso1/orbivisor-guest-tools-9.9.9.iso" -pvd_info 2>/dev/null | grep -q "Volume Id *: OBVTOOLS" || fail "volume label"
	xorriso -osirrox on -indev "$WORK/iso1/orbivisor-guest-tools-9.9.9.iso" -extract / "$WORK/x" >/dev/null 2>&1
	(cd "$WORK/x" && sha -c SHA256SUMS >/dev/null) || fail "SHA256SUMS does not match"
	grep -q " windows/orbivisor-agent-arm64.msi$" "$WORK/x/SHA256SUMS" || fail "SHA256SUMS misses the MSI"
	if bash "$GT/build.sh" --out "$WORK/iso3" --version 9.9.9 >/dev/null 2>&1; then fail "build.sh without agents succeeded"; fi
else
	echo "skip: xorriso not found (build.sh not tested)"
fi
echo "guest-tools-test: ok"
