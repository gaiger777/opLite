# build.sh가 넘긴다: ver(QEMU 판), rel(우리 패치의 번호), stage(설치 트리)
%global debug_package %{nil}
%global _build_id_links none
# 설치 트리를 그대로 싣는다(펌웨어 파일을 깎거나 고치지 않는다).
%global __os_install_post %{nil}

Name:           orbivisor-qemu-ft
Version:        %{ver}
Release:        %{rel}.el10
Summary:        QEMU used only by fault tolerant Orbivisor VMs
License:        GPL-2.0-or-later
URL:            https://www.qemu.org/

%description
A QEMU built with COLO support. Orbivisor starts only fault tolerant VMs with
it; every other VM keeps using the QEMU of the distribution. Both nodes of a
fault tolerant VM must have the same version.

%install
cp -a %{stage}/. %{buildroot}/

%files
%dir /opt/orbivisor
/opt/orbivisor/qemu-ft

%post
if command -v restorecon >/dev/null 2>&1; then
	restorecon -R /opt/orbivisor/qemu-ft || true
fi
