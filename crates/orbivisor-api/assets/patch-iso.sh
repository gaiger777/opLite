# Downloads packages and security advisories from the repositories of the distribution and packs them into one ISO image.
# The servers check every signature again with the keys of the distribution, so this PC does not have to be trusted.
# shellcheck shell=sh disable=SC2154
set -eu
export LANG=C LC_ALL=C

say() { printf '%s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

. /etc/os-release
case "$(uname -m)" in
x86_64 | amd64) here=x86_64 ;;
aarch64 | arm64) here=aarch64 ;;
*) here=$(uname -m) ;;
esac
if [ "$ID" != "$OS_ID" ] || [ "${VERSION_ID%%.*}" != "$OS_MAJOR" ] || [ "$here" != "$ARCH" ]; then
    die "this file is for $OS_ID $OS_MAJOR ($ARCH), but this machine is $ID ${VERSION_ID:-?} ($here).
Run it on the same OS, or in a container of that OS:
  podman run --rm -v \"\$PWD\":/out -w /out <image of $OS_ID $OS_MAJOR> sh ${0##*/}"
fi
[ "$(id -u)" = 0 ] || die "run this as root (it installs the tools it needs): sudo sh ${0##*/}"

out=$PWD/orbivisor-patch-$OS_ID-$OS_MAJOR-$ARCH-$(date +%Y%m%d).iso
[ ! -e "$out" ] || die "$out already exists"
work=$(mktemp -d "${TMPDIR:-/var/tmp}/orbivisor-patch.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM
iso=$work/iso
mkdir -p "$iso/repos"
names | sed -n 's/^- //p' | sort -u > "$work/names"
say "Servers: $SERVERS, guest VMs: $GUESTS ($(grep -c . "$work/names") installed packages)"
[ "$SKIPPED" = 0 ] || say "warning: $SKIPPED servers did not answer and are not included. Download this file again when they are online."
[ "$CUT" = 0 ] || say "warning: the guest VMs reported too many package names; some are not included"

make_dnf() {
    dnf -q -y install dnf-plugins-core createrepo_c xorriso || die "cannot install the tools"
    # Resolve against an empty root, so that it does not matter what this PC has installed.
    mkdir "$work/root"
    set -- -q --installroot="$work/root" --releasever="$VERSION_ID" --setopt=reposdir=/etc/yum.repos.d \
        --setopt=varsdir=/etc/dnf/vars --setopt=cachedir="$work/cache"
    dnf "$@" makecache || die "cannot reach the package repositories"
    qf='%{repoid} %{name}-%{epoch}:%{version}-%{release}.%{arch}\n'
    say "Looking up the newest versions..."
    # shellcheck disable=SC2046 # the names have no spaces or shell characters
    dnf "$@" repoquery --latest-limit=1 --qf "$qf" $(cat "$work/names") | grep . | sort -u > "$work/want"
    [ -s "$work/want" ] || die "none of the packages is in the repositories of this machine"
    # shellcheck disable=SC2046
    dnf "$@" repoquery --requires --resolve --recursive --latest-limit=1 --qf "$qf" \
        $(cut -d' ' -f2 "$work/want") | grep . | sort -u > "$work/deps"
    sort -u "$work/want" "$work/deps" > "$work/all"
    say "Downloading $(grep -c . "$work/all") packages..."
    for repo in $(cut -d' ' -f1 "$work/all" | sort -u); do
        mkdir "$iso/repos/$repo"
        # shellcheck disable=SC2046
        dnf "$@" --repo="$repo" download --downloaddir="$iso/repos/$repo" \
            $(sed -n "s/^$repo //p" "$work/all") || die "the download failed"
        createrepo_c -q "$iso/repos/$repo"
        # The security advisories: they give the severity and the CVEs, and allow "security updates only".
        info=$(find "$work/cache/$repo"-* -name '*updateinfo.xml*' 2>/dev/null | head -n 1)
        if [ -n "$info" ]; then
            cp "$info" "$work/updateinfo.xml.${info##*.}"
            modifyrepo_c --mdtype=updateinfo "$work/updateinfo.xml.${info##*.}" "$iso/repos/$repo/repodata" > /dev/null
            rm -f "$work/updateinfo.xml.${info##*.}"
        fi
    done
}

make_apt() {
    apt-get -q update || die "cannot reach the package repositories"
    DEBIAN_FRONTEND=noninteractive apt-get -q -y install xorriso || die "cannot install the tools"
    say "Looking up the newest versions..."
    # shellcheck disable=SC2046
    apt-cache depends --recurse --no-recommends --no-suggests --no-conflicts --no-breaks --no-replaces \
        --no-enhances $(apt-cache pkgnames | sort | comm -12 "$work/names" -) \
        | grep -v '[ <|]' | sort -u > "$work/closure"
    apt-cache dumpavail | sed -n 's/^Package: //p' | sort -u | comm -12 "$work/closure" - > "$work/all"
    [ -s "$work/all" ] || die "none of the packages is in the repositories of this machine"
    # shellcheck disable=SC2046
    apt-get -q --print-uris download $(cat "$work/all") | sed -n "s/^'\([^']*\)' .*/\1/p" > "$work/uris"
    # Keep the signed list (InRelease) and Packages as they are: the servers check the list with the key and the packages with the list.
    apt-get indextargets --format '$(REPO_URI)|$(RELEASE)|$(COMPONENT)|$(METAKEY)' 'Created-By: Packages' \
        | sort -u > "$work/targets"
    n=0
    : > "$iso/repos/apt-sources"
    for uri in $(cut -d'|' -f1 "$work/targets" | sort -u); do
        case "$uri" in http://* | https://* | mirror://* | mirror+*) ;; *) continue ;; esac
        dir=$iso/repos/$n
        got=0
        for file in $(awk -v u="$uri" 'index($0, u) == 1 { print substr($0, length(u) + 1) }' "$work/uris"); do
            # In the address `+ ~ :` are written as `%xx`, but a file repository looks for the plain name.
            to=$dir/$(printf '%s' "$file" | sed 's/%2[bB]/+/g; s/%7[eE]/~/g; s/%3[aA]/:/g')
            mkdir -p "${to%/*}"
            fetch "$uri$file" "$to" || die "cannot download $uri$file"
            got=$((got + 1))
        done
        [ $got -gt 0 ] || continue
        say "Downloaded $got packages from $uri"
        grep -F "$uri|" "$work/targets" > "$work/here"
        while IFS='|' read -r _ release component key; do
            at=dists/$release
            mkdir -p "$dir/$at/$(dirname "$key")"
            [ -e "$dir/$at/InRelease" ] || fetch "$uri$at/InRelease" "$dir/$at/InRelease" || die "cannot download the signed list of $uri"
            # Keep it compressed: apt before 3.0 refuses an uncompressed list in a file repository.
            for z in .xz .gz ''; do
                list=$at/$key$z
                ! fetch "$uri$list" "$dir/$list" || break
            done
            [ -s "$dir/$list" ] || die "cannot download the package list of $uri"
            grep -qF "$(sha256sum < "$dir/$list" | cut -d' ' -f1)" "$dir/$at/InRelease" \
                || die "the repository $uri changed during the download; run this again"
            printf '%s %s %s\n' "$n" "$release" "$component" >> "$iso/repos/apt-sources"
        done < "$work/here"
        n=$((n + 1))
    done
    [ $n -gt 0 ] || die "this machine has no package repository on the network"
}

# fetch <address> <file>
fetch() { /usr/lib/apt/apt-helper -q download-file "$1" "$2" > /dev/null 2>&1; }

"make_$MANAGER"
{
    echo "orbivisor-patch 1"
    echo "os $OS_ID $OS_MAJOR $ARCH"
    echo "made $(date -u +%Y-%m-%dT%H:%M:%SZ)"
} > "$iso/orbivisor-patch"
say "Writing the image..."
xorriso -as mkisofs -quiet -r -J -joliet-long -V ORBIVISOR_PATCH -o "$out.part" "$iso" || die "cannot write the image"
mv "$out.part" "$out"
say "Done: $out ($(du -h "$out" | cut -f1))"
say "Take this file to the closed network and upload it in Orbivisor: Administration > Security check & patches > Security patches > Upload patch file."
