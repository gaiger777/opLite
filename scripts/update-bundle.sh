#!/bin/bash
# 업데이트 묶음(계획 152)을 만든다: orbivisor-<판>.orbu = 압축하지 않은 ustar에 manifest.json, manifest.sig, 패키지들 차례로.
# 설정 › 업데이트 또는 `orbivisorctl cluster upgrade upload`로 올린다. deb·rpm, x86_64·aarch64를 섞어도 된다(노드마다 맞는 것만 쓴다).
#
# 쓰는 법: scripts/update-bundle.sh <판> <만들 디렉터리> <패키지.deb|.rpm>…
#   키: $ORBIVISOR_TOOLS_KEY(Ed25519 PEM 비밀 키 — scripts/advisories-sign.sh와 같다. 공개 키 보는 법도 거기에)
#   릴리스 노트: web/src/releases/notes/<판>.md와 앞 판들의 것(합쳐 10개까지). 없으면 만들지 않는다. 글을 직접 주려면 $NOTES
# 패키지 이름에서 아키텍처와 OS를 읽는다: *.el10.<arch>.rpm → rhel:10, *_<amd64|arm64|all>.deb → debian:13·ubuntu:24.
# 필요한 것: bash, openssl 3, python3.
set -euo pipefail

if [ $# -lt 3 ]; then
	echo "usage: $0 <version> <out dir> <package.deb|package.rpm>..." >&2
	exit 2
fi
if [ -z "${ORBIVISOR_TOOLS_KEY:-}" ]; then
	echo "update-bundle.sh: set ORBIVISOR_TOOLS_KEY to the Ed25519 PEM private key" >&2
	exit 1
fi
version=$1
out=$2
shift 2
mkdir -p "$out"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

python3 -I - "$version" "$work/manifest.json" "$(dirname "$0")/../web/src/releases/notes" "$@" <<'PY'
import datetime, hashlib, json, os, re, sys
version, dest, notes_dir, files = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4:]
NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9._+~-]*")
if not NAME.fullmatch(version) or len(version) > 64:
    sys.exit(f"update-bundle.sh: bad version {version!r}")
if len(files) > 16:
    sys.exit("update-bundle.sh: a bundle holds at most 16 packages")
notes = os.environ.get("NOTES")
if not notes:
    number = lambda v: tuple(int(n) for n in v.split("."))
    known = [f[:-3] for f in os.listdir(notes_dir) if re.fullmatch(r"\d+(\.\d+)*\.md", f)]
    if version not in known:
        sys.exit(f"update-bundle.sh: write the release notes first: web/src/releases/notes/{version}.md (or give NOTES)")
    upto = sorted((v for v in known if number(v) <= number(version)), key=number, reverse=True)[:10]
    texts = []
    for v in upto:
        with open(os.path.join(notes_dir, v + ".md"), encoding="utf-8") as f:
            texts.append(f.read())
    notes = "\n".join(texts)
packages, seen, total = [], set(), 0
for path in files:
    name = os.path.basename(path)
    if not NAME.fullmatch(name) or len(name) > 99:
        sys.exit(f"update-bundle.sh: bad package file name {name!r}")
    if name in seen:
        sys.exit(f"update-bundle.sh: {name} is given twice")
    seen.add(name)
    if m := re.search(r"\.el(\d+)\.(x86_64|aarch64|noarch)\.rpm$", name):
        kind, arch, targets = "rpm", m[2].replace("noarch", "any"), [f"rhel:{m[1]}"]
    elif m := re.search(r"_(amd64|arm64|all)\.deb$", name):
        kind = "deb"
        arch = {"amd64": "x86_64", "arm64": "aarch64", "all": "any"}[m[1]]
        targets = ["debian:13", "ubuntu:24"]
    else:
        sys.exit(f"update-bundle.sh: cannot tell the OS and architecture of {name} (expected *.el10.<arch>.rpm or *_<arch>.deb)")
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        while chunk := f.read(1 << 20):
            digest.update(chunk)
    size = os.path.getsize(path)
    total += size
    packages.append({"file": name, "kind": kind, "arch": arch, "os": targets, "size": size, "sha256": digest.hexdigest()})
if total > 2 << 30:
    sys.exit("update-bundle.sh: the packages are larger than 2 GiB")
created = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
with open(dest, "w", encoding="utf-8") as f:
    json.dump({"format": 1, "version": version, "created_at": created, "notes": notes, "packages": packages},
              f, ensure_ascii=False)
PY
{
	printf 'orbivisor-update-bundle-v1\n'
	cat "$work/manifest.json"
} >"$work/message"
openssl pkeyutl -sign -rawin -inkey "$ORBIVISOR_TOOLS_KEY" -in "$work/message" -out "$work/manifest.sig"

bundle=$out/orbivisor-$version.orbu
python3 -I - "$bundle.part" "$work/manifest.json" "$work/manifest.sig" "$@" <<'PY'
import os, sys, tarfile
with tarfile.open(sys.argv[1], "w", format=tarfile.USTAR_FORMAT) as tar:
    for path in sys.argv[2:]:
        info = tarfile.TarInfo(os.path.basename(path))
        info.size, info.mode = os.path.getsize(path), 0o644
        with open(path, "rb") as f:
            tar.addfile(info, f)
PY
mv "$bundle.part" "$bundle"
echo "$bundle"
