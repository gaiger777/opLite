Orbivisor guest tools
=====================

This CD installs a guest agent so Orbivisor can show guest information, shut the VM down cleanly,
freeze file systems for consistent snapshots and backups, and restore files into the guest.

Orbivisor attaches this CD and runs the installer for you when the VM was created with
"install guest agent" (guest_agent.install). To install by hand:

  Linux    sudo sh /media/<cd>/linux/install.sh [--kind auto|qemu_ga|orbivisor]
  FreeBSD  mount_cd9660 /dev/iso9660/OBVTOOLS /mnt && sh /mnt/freebsd/install.sh
  Windows  powershell -ExecutionPolicy Bypass -File D:\windows\install.ps1 [-Kind auto|qemu_ga|orbivisor]

  auto       the distribution's qemu-guest-agent, or the Orbivisor agent when it cannot be installed (default)
  qemu_ga    only the distribution's qemu-guest-agent (Windows: the MSI on the virtio-win CD)
  orbivisor  the Orbivisor agent on this CD (no network needed)

If the Orbivisor agent is already installed, the Linux installer replaces only the binary when it differs from
the one on this CD (after checking SHA256SUMS) and restarts the service; policy, hooks and the unit are kept.

Windows needs the VirtIO Serial driver; attach the virtio-win ISO if it is missing.
The log is /var/log/orbivisor-tools.log (Windows: %ProgramData%\Orbivisor\tools.log).
SHA256SUMS lists every file; SHA256SUMS.sig is its Ed25519 signature.
