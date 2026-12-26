#!/usr/bin/env bash
# 배포 장비(실험실 Linux 노드)에서 도는 전체 시험 — GitHub CI(ci.yml)의 check·web·shell·deny 작업과 같은 단계.
# 시스템을 바꾸는 작업(linux-kvm·ldap·package·ceph·ovn …)은 넣지 않는다: x86 시험 장비가 들어오면 그곳에서 돈다.
#
#   scripts/test-all.sh            # 저장소 뿌리에서. 단계마다 "### RESULT <이름> ok|FAIL|SKIP", 끝에 "### DONE"
#   ONLY="fmt clippy" scripts/test-all.sh   # 고른 단계만
#
# 빈 자리(39 GB 디스크)에 맞게 디버그 정보를 빼고(strip) 작업 공간 시험을 orbivisor-api와 나머지로 나눠 빌드 사이에 대상을 지운다.
# 도구(pnpm·shellcheck·cargo-deny·busybox)가 없으면 그 단계는 SKIP이다. web 단계는 git 작업 사본이 있어야 한다(schema.d.ts 비교).
# shellcheck disable=SC2329 # 단계 함수는 step으로 부른다
set -u
cd "$(dirname "$0")/.." || exit 1

export CARGO_TERM_COLOR=never CARGO_INCREMENTAL=0
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
export CARGO_PROFILE_DEV_STRIP=symbols CARGO_PROFILE_TEST_STRIP=symbols
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-/var/tmp/orbivisor-test-target}
JOBS=${JOBS:-2}

failed=0
want() { [ -z "${ONLY:-}" ] || [[ " $ONLY " == *" $1 "* ]]; }
step() {
  local name=$1
  shift
  want "$name" || return 0
  echo "### $name"
  if "$@"; then echo "### RESULT $name ok"; else echo "### RESULT $name FAIL"; failed=1; fi
}
skip() { want "$1" && echo "### RESULT $1 SKIP ($2)"; }
has() { command -v "$1" >/dev/null 2>&1; }
wipe() { rm -rf "$CARGO_TARGET_DIR"; }

step fmt cargo fmt --all --check
step clippy cargo clippy -j "$JOBS" --workspace --all-targets --all-features -- -D warnings
wipe
step test-rest cargo test -j "$JOBS" --workspace --exclude orbivisor-api
# 빌드 버전을 준 빌드: 크레이트 버전(늘 0.1.0)을 제품 판으로 쓰는 곳을 잡는다.
step version env ORBIVISOR_VERSION=9.9.9~t cargo test -j "$JOBS" -p orbivisor-types -p orbivisor-agent -p orbivisord -p orbivisorctl \
  --lib --bins --test version --test smoke --test qga_compat
wipe
step test-api cargo test -j "$JOBS" -p orbivisor-api
step starve cargo test -j "$JOBS" -p orbivisord --features starve-it --test starve
step metrics cargo test -j "$JOBS" -p orbivisord --features metrics-it --test metrics_history --test alerts
step vsphere cargo test -j "$JOBS" -p orbivisor-api --features fake-vsphere --test vsphere --test vmware_api --test vmware_sync --test vmware_cutover
step scale env ORBIVISOR_SCALE_NODES=100 ORBIVISOR_SCALE_P99_MS=200 \
  cargo test -j "$JOBS" -p orbivisor-cluster --features scale-it --test scale -- --nocapture
wipe
storage() {
  cargo test -j "$JOBS" -p orbivisor-driver --features storage-it --test dir_storage &&
    cargo test -j "$JOBS" -p orbivisor-store --features storage-it --test nbd_qemu &&
    cargo test -j "$JOBS" -p orbivisor-api --features storage-it --test volumes --test downloads \
      --test backup_tasks --test backup_job_runs --test vm_import_tasks --test backup_store_tasks --test live_restore_tasks &&
    cargo test -j "$JOBS" -p orbivisor-api --features fake-vsphere,storage-it --test vmware_sync qemu_nbd &&
    cargo test -j "$JOBS" -p orbivisor-restore --features storage-it --test archive_tools
}
if has qemu-img; then step storage storage; else skip storage "no qemu-img"; fi
wipe

web() {
  cd web || return 1
  # tsc가 2.2 GB쯤 쓴다. 메모리가 작은 노드의 Node 기본 한도(메모리의 약 1/4)로는 모자란다.
  local heap=--max-old-space-size=4096
  pnpm install --frozen-lockfile && NODE_OPTIONS=$heap pnpm typecheck && pnpm lint && pnpm test &&
    pnpm gen:api && git diff --exit-code src/api/schema.d.ts && pnpm audit --prod && NODE_OPTIONS=$heap pnpm build
  local r=$?
  git checkout -q tsconfig.tsbuildinfo 2>/dev/null
  cd ..
  return "$r"
}
if has pnpm; then step web web; else skip web "no pnpm"; fi
wipe

shell() {
  shopt -s globstar
  # SC2015(A && B || C)는 새 shellcheck만 알린다. 시험의 `… || die`는 뜻한 것이다.
  shellcheck -e SC2015 packaging/**/*.sh packaging/deb/postinst packaging/deb/prerm packaging/deb/postrm .github/scripts/*.sh ||
    return 1
  for t in name build-deb update-bundle sign-rpm build-repo portal maint setup iso guest-tools restore-image; do
    bash "packaging/tests/$t-test.sh" || return 1
  done
  if has busybox; then
    ORBIVISOR_SH="busybox sh" ORBIVISOR_AWK="busybox awk" bash packaging/tests/setup-test.sh
  fi
}
if has shellcheck; then step shell shell; else skip shell "no shellcheck"; fi
if has cargo-deny; then step deny cargo deny check; else skip deny "no cargo-deny"; fi

echo "### DONE"
exit $failed
