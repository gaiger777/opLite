#!/usr/bin/env bash
# 가짜 하드웨어 시나리오 바꾸기(계획 82 §7.7): <뿌리>(기본 /var/lib/orbivisor-test/hw)에 시나리오 트리를 만들고 sys·dev·data를
# 그것으로 가리킨다. 시나리오는 ok/ 위에 그 시나리오 디렉터리를 덮어 만든다. 가짜 smartctl·ipmitool은 <뿌리>/bin에 깐다.
# 쓰는 법: scripts/fakehw/switch.sh <ok|fan-fail|hot|ecc|md-degraded|smart-fail|nvme-wear|psu-fail> [뿌리]
# orbivisord(시험 빌드 metrics-it) 설정:
#   [test]
#   hardware_root = "/var/lib/orbivisor-test/hw"
#   hardware_path = "/var/lib/orbivisor-test/hw/bin"
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
name=${1:?usage: $0 <scenario> [root]}
root=${2:-/var/lib/orbivisor-test/hw}
[ -d "$here/$name" ] || { echo "no scenario $name (have: $(cd "$here" && ls -d */ | tr -d / | grep -v bin | tr '\n' ' '))" >&2; exit 2; }
mkdir -p "$root/scenarios" "$root/bin"
build="$root/scenarios/$name.$$"
cp -R "$here/ok" "$build"
[ "$name" = ok ] || cp -R "$here/$name/." "$build/"
rm -rf "$root/scenarios/$name"
mv "$build" "$root/scenarios/$name"
install -m 0755 "$here/bin/smartctl" "$here/bin/ipmitool" "$root/bin/"
for d in sys dev data; do
  # 처음이면 빈 디렉터리가 있을 수 있다(비어 있지 않으면 rmdir이 실패해 멈춘다 — 실제 파일을 지우지 않는다).
  if [ -d "$root/$d" ] && [ ! -L "$root/$d" ]; then rmdir "$root/$d"; fi
  ln -sfn "scenarios/$name/$d" "$root/$d"
done
echo "hardware scenario: $name ($root)"
