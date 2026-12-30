#!/usr/bin/env bash
# 폐쇄망 패치 파일의 확인(계획 199): 배포판마다 `patch-iso.sh`로 ISO를 만들고, 네트워크가 없는 같은 OS의 컨테이너에서 그 ISO만으로 찾고
# 설치한 뒤, 바꿔치기한 패키지는 거절되는지 본다. 배포판의 저장소에 닿아야 하므로 CI가 아니라 스크립트나 인자를 바꿀 때 손으로 돌린다.
# 쓰는 법: scripts/test-patch-iso.sh [이미지…]   (docker가 있어야 한다. 하나에 1~3분)
set -euo pipefail
cd "$(dirname "$0")/.."
script=$PWD/crates/orbivisor-api/assets/patch-iso.sh
[ $# -gt 0 ] || set -- debian:bookworm-20260610 debian:13 ubuntu:22.04 ubuntu:24.04 rockylinux:9 rockylinux/rockylinux:10
dir=$(mktemp -d "${TMPDIR:-/tmp}/patch-iso.XXXXXX")
trap 'rm -rf "$dir"' EXIT

cat >"$dir/make.sh" <<'IN'
set -eu
. /etc/os-release
case $(uname -m) in aarch64 | arm64) arch=aarch64 ;; *) arch=x86_64 ;; esac
if command -v dnf >/dev/null; then m=dnf; names=$(rpm -qa --qf '%{NAME}\n'); else
    # 컨테이너에는 커널이 없다. 진짜 시스템의 패치는 대부분 커널이고, 커널은 새 패키지로 들어오며 추천 패키지가 딸려 있다.
    m=apt; names=$(dpkg-query -W -f '${Package}\n'; case $ID in ubuntu) echo linux-virtual ;; *) echo "linux-image-cloud-$(dpkg --print-architecture)" ;; esac)
fi
{
    echo "OS_ID='$ID' OS_MAJOR='${VERSION_ID%%.*}' ARCH='$arch' MANAGER='$m' SERVERS='1' GUESTS='0' SKIPPED='0' CUT='0'"
    echo "names() { cat <<'NAMES'"
    echo "$names" | sort -u | sed 's/^/- /'
    printf 'NAMES\n}\n'
    cat /patch-iso.sh
} >/tmp/make.sh
cd /tmp && sh make.sh >/out/log 2>&1 || { tail -5 /out/log; exit 1; }
mkdir /out/x && cd /out/x && xorriso -osirrox on -indev /tmp/*.iso -extract / . >/dev/null 2>&1
chmod -R a+rX,u+w .
IN

# 노드와 게스트가 쓰는 것과 같은 인자(`orbivisor-types/src/os_patch_cmd.rs`)
cat >"$dir/use.sh" <<'IN'
set -eu
export LANG=C LC_ALL=C DEBIAN_FRONTEND=noninteractive
cp -r /in/x /m
fail() { echo "FAIL: $*"; exit 1; }
if command -v dnf >/dev/null; then
    set -- --disablerepo='*' --setopt=gpgcheck=1 --setopt='*.gpgcheck=1' --setopt=localpkg_gpgcheck=1
    n=0; for d in /m/repos/*/; do set -- "$@" --repofrompath="orbivisor-patch-$n,file://${d%/}"; n=$((n + 1)); done
    set -- "$@" --setopt="orbivisor-patch-*.gpgkey=$(for k in /etc/pki/rpm-gpg/*; do case $k in *[Tt]esting* | *[Bb]eta* | *[Dd]ebug*) ;; *) printf 'file://%s ' "$k" ;; esac; done | sed 's/ $//')"
    count() { dnf -q "$@" repoquery --upgrades --latest-limit=1 --qf '%{name}\n' | grep -c . || true; }
    before=$(count "$@"); [ "$before" -gt 0 ] || fail "nothing to upgrade: use an older image"
    echo "advisories: $(dnf -q "$@" updateinfo list --security | grep -c .)"
    p=$(dnf -q "$@" repoquery --upgrades --latest-limit=1 --qf '%{name}\n' | head -1)
    cp -r /m /bad; f=$(find /bad/repos -name "$p-[0-9]*.rpm" | head -1); printf x >>"$f"
    if dnf -y -q "$(printf %s --disablerepo='*')" --setopt=gpgcheck=1 --setopt=localpkg_gpgcheck=1 upgrade "$f" >/tmp/o 2>&1; then fail "a changed package was installed"; fi
    dnf -y -q "$@" upgrade >/tmp/o 2>&1 || { tail -5 /tmp/o; fail upgrade; }
    after=$(count "$@")
else
    # 도커 이미지의 apt는 번역 목록을 받지 않게 해 두었다. 진짜 시스템처럼 그것과 다른 목록(Ubuntu 서버의 command-not-found)도 받게 한다.
    rm -f /etc/apt/apt.conf.d/docker-*
    # shellcheck disable=SC2016
    printf 'Acquire::IndexTargets::deb::%s { MetaKey "$(COMPONENT)/%s-$(ARCHITECTURE)"; ShortDescription "%s"; Description "x"; };\n' Contents-deb Contents Contents >/etc/apt/apt.conf.d/50more
    key=$(ls /usr/share/keyrings/debian-archive-keyring.gpg /usr/share/keyrings/ubuntu-archive-keyring.gpg 2>/dev/null | head -1)
    sources() { while read -r n rel comp; do echo "deb [target=Packages signed-by=$key] file:$1/repos/$n $rel $comp"; done <"$1/repos/apt-sources"; }
    apt() { # <폴더> <인자…>
        at=$1; shift; mkdir -p "/tmp/l$at/partial"; sources "$at" >"/tmp/l$at.list"
        apt-get -q -o "Dir::Etc::sourcelist=/tmp/l$at.list" -o Dir::Etc::sourceparts=- -o "Dir::State::lists=/tmp/l$at" \
            -o Acquire::Check-Valid-Until=false -o APT::Install-Recommends=false -o APT::Update::Error-Mode=any "$@"
    }
    apt /m update >/tmp/o 2>&1 || { tail -12 /tmp/o; fail update; }
    names=$(apt /m -s dist-upgrade | sed -n 's/^Inst \([^ ]*\) .*/\1/p'); before=$(echo "$names" | grep -c . || true)
    [ "$before" -gt 0 ] || fail "nothing to upgrade: use an older image"
    p=$(echo "$names" | head -1); cp -r /m /bad; for f in $(find /bad/repos -name "${p}_*.deb"); do printf x >>"$f"; done
    apt /bad update >/dev/null 2>&1
    if apt /bad -y install --only-upgrade "$p" >/tmp/o 2>&1; then fail "a changed package was installed"; fi
    # shellcheck disable=SC2086
    apt /m -y install --only-upgrade $names >/tmp/o 2>&1 || { tail -5 /tmp/o; fail upgrade; }
    after=$(apt /m -s dist-upgrade | grep -c '^Inst ' || true)
    if [ -e /usr/share/keyrings/ubuntu-archive-keyring.gpg ]; then kernel=linux-virtual; else kernel=linux-image-cloud-$(dpkg --print-architecture); fi
    apt /m -y install "$kernel" >/tmp/o 2>&1 || { tail -5 /tmp/o; fail "install $kernel"; }
fi
[ "$after" = 0 ] || fail "$after updates are left"
echo "ok: $before updates installed without a network"
IN

bad=0
for image in "$@"; do
    out=$dir/$(echo "$image" | tr ':/' '__'); mkdir "$out"
    if docker run --rm -v "$out:/out" -v "$dir/make.sh:/make.sh:ro" -v "$script:/patch-iso.sh:ro" "$image" sh /make.sh &&
        docker run --rm --network none -v "$out:/in:ro" -v "$dir/use.sh:/use.sh:ro" "$image" sh /use.sh; then
        echo "== $image: ok"
    else
        echo "== $image: FAILED"; bad=1
    fi
done
exit $bad
