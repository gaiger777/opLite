// 보안 점검의 "발견 내용": 서버가 쓰는 영어 한 줄(`orbivisor-types/src/baseline.rs`)을 화면 언어로.
import type { TFunction } from "i18next";

/** 서버의 글 → 문구 키(`securityBaseline.found.*`)와 값의 이름 */
const FOUND: readonly [RegExp, string, readonly string[]][] = [
  [/^not reported by the node$/, "notReported", []],
  [/^lockdown mode is off$/, "lockdownOff", []],
  [/^no role or realm requires two-factor authentication$/, "noTwoFactor", []],
  [/^some nodes do not support disk encryption$/, "oldEncryption", []],
  [/^no default key provider$/, "noKeyProvider", []],
  [/^host trust is audited but not enforced$/, "trustAudit", []],
  [/^host trust is off$/, "trustOff", []],
  [/^stored passwords and keys are not all sealed$/, "notSealed", []],
  [/^(.+) firmware differs: (.+)$/, "firmwareDiffers", ["tech", "nodes"]],
  [/^no node can run confidential VMs$/, "noCvmNode", []],
  [/^some nodes do not support the API token policy$/, "oldTokenPolicy", []],
  [/^the policy allows tokens without expiry$/, "tokenPolicy", []],
  [/^(\d+) API token\(s\) never expire$/, "tokens", ["n"]],
  [/^PDUs use SNMP v2c or SHA-1: (.+)$/, "pdus", ["names"]],
  [/^(\d+) containers share the kernel of the node$/, "containers", ["n"]],
  [/^lockdown failed: (.*)$/, "lockdownFailed", ["error"]],
  [/^lockdown is released on the node$/, "lockdownReleased", []],
  [/^sshd permits root login$/, "sshRoot", []],
  [/^sshd permits password authentication$/, "sshPassword", []],
  [/^SELinux is (.+) and AppArmor is off$/, "selinux", ["mode"]],
  [/^QEMU runs without seccomp$/, "noSeccomp", []],
  [/^QEMU runs as root$/, "qemuRoot", []],
  [/^QEMU is not confined with SELinux MCS$/, "noMcs", []],
  [/^the kernel cannot do core scheduling$/, "coreUnsupported", []],
  [/^core scheduling is turned off$/, "coreOff", []],
  [/^KSM merges VM memory$/, "ksm", []],
  [/^VM memory can be written to swap that is not encrypted$/, "plainSwap", []],
  [/^the host did not boot with Secure Boot$/, "noHostSecureBoot", []],
  [/^the clock is not synchronized$/, "clock", []],
  [/^no host firewall is active$/, "noFirewall", []],
  [/^(\d+) security advisories are not installed$/, "advisories", ["n"]],
  [/^the last check for security patches did not finish$/, "patchCheck", []],
  [/^installed patches need a reboot$/, "patchReboot", []],
  [/^the patch source has no security advisories$/, "noAdvisories", []],
  [/^the patch file was made more than 30 days ago$/, "oldFile", []],
  [/^(\d+\+?) packages can be upgraded$/, "packages", ["n"]],
  [/^updates are not checked on this node$/, "notChecked", []],
  [/^the host has no TPM$/, "noTpm", []],
  [/^TPM (.+) cannot attest \(TPM 2\.0 is needed\)$/, "oldTpm", ["version"]],
  [/^the TPM version is not known$/, "tpmVersion", []],
  [/^the firmware left no measured boot event log$/, "noBootLog", []],
  [/^IMA appraisal only logs violations$/, "imaLog", []],
  [/^IMA measures but does not appraise$/, "imaMeasure", []],
  [/^IMA is off$/, "imaOff", []],
  [/^kernel lockdown is off$/, "kernelLockdown", []],
  [/^the kernel loads unsigned modules$/, "unsignedModules", []],
  [/^the node is not trusted$/, "untrusted", []],
  [/^the node is not approved$/, "unapproved", []],
  [/^the node cannot attest \(no TPM\)$/, "cannotAttest", []],
  [/^no attestation verdict yet$/, "noVerdict", []],
  [/^containers with strong isolation run without hardware virtualization$/, "emulated", []],
  [/^the CPU supports neither SEV-SNP nor TDX$/, "noCvmCpu", []],
  [/^confidential VM: the launch measurement covers firmware$/, "cvmCovered", []],
  [/^no Secure Boot firmware on the node$/, "noVmFirmware", []],
  [/^the VM does not boot with UEFI$/, "noUefi", []],
  [/^Secure Boot is off$/, "noSecureBoot", []],
  [/^the VM has no vTPM$/, "noVtpm", []],
  [/^the VM is not encrypted$/, "notEncrypted", []],
  [/^the container may run containers inside$/, "nesting", []],
  [/^the VM is not hardened$/, "notHardened", []],
  [/^could run as a confidential VM$/, "couldCvm", []],
];

/** 글 여럿은 "; "로 이어 온다. 모르는 글(프로그램의 오류, 커널이 쓰는 이름)은 그대로 둔다. */
export function detailText(t: TFunction, text: string): string {
  const one = (part: string): string | undefined => {
    for (const [pattern, key, names] of FOUND) {
      const found = pattern.exec(part);
      if (found) {
        const values = Object.fromEntries(names.map((name, i) => [name, found[i + 1]]));
        return t(`securityBaseline.found.${key}`, values);
      }
    }
    return undefined;
  };
  return (
    one(text) ??
    text
      .split("; ")
      .map((part) => one(part) ?? part)
      .join(" · ")
  );
}
