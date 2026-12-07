#!/bin/sh
# One-node Orbivisor for the Kubernetes e2e on an x86 KVM host (CI job k8s-kvm, plan 88-11): run as
# root from the repository root after `cargo build -p orbivisord -p orbivisorctl` and `make -C k8s images
# PLATFORMS=linux/amd64 VERSION=e2e`. It sets up what the lab has (docs/guide/kubernetes.md "e2e"):
# a shared dir pool, OVN with a provider network on a NAT bridge, an SDN network behind a router, a
# network folder for the load balancers, the Ubuntu 24.04 cloud image template, an administrator token,
# and an HTTP server for the component images; then it writes the E2E_* variables to $E2E_ENV_FILE
# (GITHUB_ENV in CI). Nothing is undone — the runner is thrown away.
set -eux

BIN=${BIN:-$PWD/target/debug}
WORK=${WORK:-/srv/orbivisor-e2e}
ENV_FILE=${E2E_ENV_FILE:-$WORK/e2e.env}
ADDR=$(ip -4 route get 1.1.1.1 | sed -n 's/.* src \([0-9.]*\).*/\1/p')
UPLINK=$(ip -4 route get 1.1.1.1 | sed -n 's/.* dev \([^ ]*\).*/\1/p')
mkdir -p "$WORK/pool" "$WORK/www" /etc/orbivisor
install -m 0755 "$BIN/orbivisord" "$BIN/orbivisorctl" /usr/local/bin/

# provider network bridge with NAT (node-local)
ip link add k8sbr0 type bridge
ip addr add 10.78.0.1/24 dev k8sbr0
ip link set k8sbr0 up
sysctl -w net.ipv4.ip_forward=1
nft -f - <<NFT
table ip k8se2e {
  chain post {
    type nat hook postrouting priority srcnat; policy accept;
    ip saddr 10.78.0.0/24 oifname "$UPLINK" masquerade
  }
}
NFT
# Docker's FORWARD policy is drop
iptables -I FORWARD -i k8sbr0 -j ACCEPT
iptables -I FORWARD -o k8sbr0 -j ACCEPT

cat > /etc/orbivisor/orbivisord.toml <<TOML
name = "ci"
address = "$ADDR"
TOML
nohup orbivisord --config /etc/orbivisor/orbivisord.toml > "$WORK/orbivisord.log" 2>&1 &
for _ in $(seq 60); do [ -S /run/orbivisor/orbivisord.sock ] && break; sleep 1; done
orbivisorctl cluster init --name ci --no-sdn > "$WORK/init.txt"
sed -n 's/^admin password (shown only once): //p' "$WORK/init.txt" > "$WORK/admin.password"
FP=$(sed -n 's/^CA fingerprint: //p' "$WORK/init.txt")
export ORBIVISOR_CONFIG="$WORK/orbivisorctl.json"
orbivisorctl login --server "https://$ADDR:8006" --ca-fingerprint "$FP" --password-file "$WORK/admin.password"

orbivisorctl pool create e2e --path "$WORK/pool" --shared
orbivisorctl sdn init ci
orbivisorctl node sdn ci --physnet e2e=k8sbr0 --gateway 200
orbivisorctl network create e2e-ext --sdn --provider e2e \
  --subnet 10.78.0.0/24,gateway=10.78.0.1,pool=10.78.0.10-10.78.0.49,floating=10.78.0.50-10.78.0.99
orbivisorctl network create e2e-k8s --sdn --subnet 10.77.0.0/24,dns=8.8.8.8
orbivisorctl router create e2e-r --external e2e-ext --interface e2e-k8s
orbivisorctl folder create /k8s-e2e --kind network

# node image: the cloud image as a template (docs/guide/kubernetes.md "Node images")
orbivisorctl volume download e2e-ubuntu-2404 --pool e2e \
  --url https://cloud-images.ubuntu.com/releases/noble/release/ubuntu-24.04-server-cloudimg-amd64.img \
  --checksum-url https://cloud-images.ubuntu.com/releases/noble/release/SHA256SUMS --source-format qcow2
orbivisorctl vm create e2e-node-tmpl --disk e2e-ubuntu-2404 --nic e2e-k8s --memory 2048 --cores 2
orbivisorctl vm set e2e-node-tmpl --guest-agent on
orbivisorctl template convert e2e-node-tmpl

# component images for the nodes (not published)
docker save orbivisor-csi:e2e orbivisor-csi-node:e2e orbivisor-ccm:e2e -o "$WORK/www/node-images.tar"
docker save orbivisor-capi:e2e -o "$WORK/capi.tar"
(cd "$WORK/www" && nohup python3 -m http.server 8099 --bind 10.78.0.1 > "$WORK/http.log" 2>&1 &)

# the test runs as the invoking user (kind on its docker)
[ -n "${SUDO_USER:-}" ] && chown "$SUDO_USER" "$ORBIVISOR_CONFIG" "$WORK/capi.tar"
# the administrator's login token
TOKEN=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["token"])' "$ORBIVISOR_CONFIG")
[ -n "${GITHUB_ACTIONS:-}" ] && echo "::add-mask::$TOKEN"
cat >> "$ENV_FILE" <<ENV
ORBIVISOR_CONFIG=$ORBIVISOR_CONFIG
E2E_ORBIVISOR_URL=https://$ADDR:8006
E2E_ORBIVISOR_TOKEN=$TOKEN
E2E_ORBIVISOR_CA_FINGERPRINT=$FP
E2E_TEMPLATE=e2e-node-tmpl
E2E_POOL=e2e
E2E_NETWORK=e2e-k8s
E2E_LB_FOLDER=network:/k8s-e2e
E2E_EXTERNAL_NETWORK=e2e-ext
E2E_CAPI_IMAGE_ARCHIVE=$WORK/capi.tar
E2E_NODE_IMAGES_URL=http://10.78.0.1:8099/node-images.tar
ENV
