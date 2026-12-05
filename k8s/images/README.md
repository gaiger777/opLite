# Node images

Cluster API clones every Kubernetes node from a **template VM** (`ORBIVISOR_TEMPLATE`). Orbivisor does not
build images itself (design §11): use [image-builder](https://github.com/kubernetes-sigs/image-builder)'s
`qemu` target, or — in a lab — a plain cloud image with `cluster-template-lab.yaml`, which installs the
Kubernetes packages on every boot.

What the template needs:

- cloud-init (NoCloud). The provider clones with `cloud_init {hostname, instance_id: vm, user_data}`; the
  kubelet's provider ID is `orbivisor://{{ ds.meta_data.instance_id }}` (the VM id).
- qemu-guest-agent installed (the CCM reads node addresses from it when the NIC has no SDN address) and
  the template's guest agent on (`orbivisorctl vm set <template> --guest-agent on`).
- Nothing for storage: the provider gives every clone a virtio-scsi controller (`scsiController`, default
  true) for the CSI driver's LUNs, and the CSI node plugin finds disks by WWN.
- One disk (the clone grows it to `diskSizeGiB`), one NIC on the nodes' network.

## image-builder (the operator path)

| | Version |
|---|---|
| image-builder | v0.1.55 (Packer 1.9.5, Ansible, Goss) |
| Kubernetes | the workload cluster's, 1.34 or newer (1.36.4 is what `k8s/versions.env` pins for kind and the e2e) |
| containerd | image-builder's default for that release |

```bash
git clone --branch v0.1.55 https://github.com/kubernetes-sigs/image-builder
cd image-builder/images/capi
# x86_64 (arm64: build on an arm64 host with the matching *-arm64 target where image-builder has one)
PACKER_FLAGS="--var kubernetes_semver=v1.36.4 --var kubernetes_series=v1.36 --var kubernetes_deb_version=1.36.4-1.1" \
  make build-qemu-ubuntu-2404
ls output/ubuntu-2404-kube-v1.36.4/   # ubuntu-2404-kube-v1.36.4 (qcow2)
```

## From the qcow2 to a template

There is no one-step command (the design's `volume download --template` does not exist); it is four
existing commands. Upload the file from your machine:

```bash
orbivisorctl volume import k8s-1-36-4 --pool ceph --file output/ubuntu-2404-kube-v1.36.4/ubuntu-2404-kube-v1.36.4 \
  --source-format qcow2
```

or let a node fetch it from an internal web server (checked against a SHA-256):

```bash
orbivisorctl volume download k8s-1-36-4 --pool ceph --url https://images.corp/ubuntu-2404-kube-v1.36.4.qcow2 \
  --sha256 <hex> --source-format qcow2
```

then make the template VM from the volume (the firmware and machine type follow the node's architecture:
UEFI, `q35` or `virt`):

```bash
orbivisorctl vm create k8s-1-36-4 --disk k8s-1-36-4 --nic k8s-nodes --cores 2 --memory 2048
orbivisorctl vm set k8s-1-36-4 --guest-agent on
orbivisorctl template convert k8s-1-36-4
```

and name it in `orbivisorctl k8s credentials create … --template k8s-1-36-4` (the CAPI token may clone it)
and in the cluster's `ORBIVISOR_TEMPLATE`. A new Kubernetes version is a new template; roll the machines to
it by pointing a new `OrbivisorMachineTemplate` at it (Cluster API's usual upgrade).

An image you want to offer to everybody can also go into the image catalog
(`orbivisorctl image catalog add … --url … --sha256 …`, then `image get <id> --pool … --template …`) —
docs/guide/vms.md "이미지 라이브러리".

## The lab path

`cluster-template-lab.yaml` uses the plain Ubuntu 24.04 cloud image; every node installs containerd,
qemu-guest-agent and kubeadm, kubelet and kubectl from pkgs.k8s.io before kubeadm (minutes under TCG, and
the nodes need the internet):

```bash
orbivisorctl volume download ubuntu-2404-arm64 --pool e2e-nfs --source-format qcow2 \
  --url https://cloud-images.ubuntu.com/releases/noble/release/ubuntu-24.04-server-cloudimg-arm64.img \
  --checksum-url https://cloud-images.ubuntu.com/releases/noble/release/SHA256SUMS
orbivisorctl vm create e2e-node-tmpl --disk ubuntu-2404-arm64 --nic e2e-k8s --cores 2 --memory 2048
orbivisorctl vm set e2e-node-tmpl --guest-agent on
orbivisorctl template convert e2e-node-tmpl
```

This is what the e2e (`k8s/test/e2e`) uses.
