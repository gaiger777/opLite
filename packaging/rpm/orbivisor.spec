# build-rpm.sh가 rpmbuild에 넘긴다: ver(판), stage(설치 트리), sbom_files(SBOM 디렉터리나 빈 값), key_files(서명 공개 키 디렉터리나 빈 값). 바이너리는 이미 빌드했다 — 여기서 컴파일하지 않는다.
# 디버그 꾸러미를 만들거나 바이너리를 다시 깎지 않는다(빌드한 바이트 그대로 싣는다).
%global debug_package %{nil}
%global __os_install_post %{nil}
%global _build_id_links none

Name:           orbivisor
Version:        %{ver}
Release:        1.el10
Summary:        Orbivisor virtualization platform node
License:        Proprietary
URL:            https://github.com/gaiger777/opLite
# 묶음 업그레이드는 받지 않고 `rpm -U`만 한다: 새 Requires는 그것이 없는 노드의 업그레이드를 막으므로 고를 수 있는 기능의 것은 Recommends에 둔다.
Requires:       qemu-kvm-core, qemu-img, iproute, iproute-tc, iputils, nftables, systemd
%ifarch aarch64
Requires:       edk2-aarch64
%else
Requires:       edk2-ovmf
%endif
Requires(post): shadow-utils
Recommends:     nfs-utils, lvm2, device-mapper-persistent-data, iscsi-initiator-utils, lvm2-lockd, sanlock, device-mapper-multipath, nvme-cli, swtpm, swtpm-tools, wireguard-tools, qemu-kvm-device-usb-redirect, usbredir-tools, frr, crun, container-selinux, e2fsprogs, xz, virtiofsd, dnf-plugins-core
%ifarch aarch64
# 배포판의 QEMU는 VM의 화면 장치를 따로 담는다(x86_64의 VGA는 qemu-kvm-core에 있다). 없으면 VM이 켜지지 않는다.
Recommends:     qemu-kvm-device-display-virtio-gpu-pci
%endif

%description
Orbivisor runs QEMU/KVM virtual machines on a cluster of Linux nodes.
This package installs the node daemon orbivisord (with the web UI), the
command line tool orbivisorctl, the systemd unit and the compatibility
names opld and oplctl.

%install
cp -a %{stage}/. %{buildroot}/

%files
%attr(0755,root,root) /usr/bin/orbivisord
%attr(0755,root,root) /usr/bin/orbivisorctl
/usr/bin/opld
/usr/bin/oplctl
%attr(0644,root,root) /usr/lib/systemd/system/orbivisord.service
/usr/lib/systemd/system/opld.service
%dir /usr/lib/systemd/system/ceph-volume@.service.d
%attr(0644,root,root) /usr/lib/systemd/system/ceph-volume@.service.d/orbivisor.conf
%attr(0644,root,root) /usr/lib/sysctl.d/60-orbivisor.conf
%dir /usr/share/orbivisor
%attr(0644,root,root) /usr/share/orbivisor/orbivisord.toml.example
%dir /usr/share/orbivisor/ceph-volume
%attr(0644,root,root) /usr/share/orbivisor/ceph-volume/sitecustomize.py
%dir /usr/share/orbivisor/selinux
%attr(0644,root,root) /usr/share/orbivisor/selinux/orbivisor.cil
%{sbom_files}
%{key_files}
%dir /usr/share/doc/orbivisor
%attr(0644,root,root) /usr/share/doc/orbivisor/copyright

%post -f %{scripts}/post
%preun -f %{scripts}/preun
%postun -f %{scripts}/postun
