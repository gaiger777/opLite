import i18n from "@/i18n";
import { explain, impactRank, PACKAGES } from "@/patches/flaws";

// svc01(Rocky Linux 10.3)의 공지에서 2026-12-31에 읽은 설명
it.each([
  ["kernel: ceph: fix memory leak in ceph_mds_auth_match()", "ceph", "memoryLeak", []],
  [
    "kernel: libceph: prevent potential out-of-bounds writes in handle_auth_session_key()",
    "ceph",
    "outOfBoundsWrite",
    [],
  ],
  [
    "kernel: net: usb: qmi_wwan: initialize MAC header offset in qmimux_rx_fixup",
    "usb",
    "uninitialized",
    [],
  ],
  [
    "kernel: kernel: Denial of Service via out-of-bounds write in Ceph encrypted symlink decoding",
    "ceph",
    "outOfBoundsWrite",
    ["denial"],
  ],
  [
    "kernel: kernel: Memory corruption in nvme-rdma via improper remote key invalidation",
    "nvme",
    "unknown",
    ["corruption"],
  ],
  [
    "kernel: scsi: qla2xxx: Zero-init bsg stack buffers to avoid info leak",
    "scsi",
    "uninitialized",
    ["disclosure"],
  ],
  [
    "kernel: net: sit: require CAP_NET_ADMIN in the device netns for changelink",
    "tunnel",
    "missingCheck",
    [],
  ],
  // 고친 내용만 적힌 것은 종류를 지어내지 않는다
  ["kernel: nfsd: release OPEN-decoded posix ACLs via op_release", "nfs", "unknown", []],
])("%s", (summary, kernel, kind, impacts) => {
  expect(explain(summary)).toMatchObject({ component: "kernel", area: { kernel }, kind, impacts });
});

it("reads the package name once and does not guess unknown packages", () => {
  const ssh = explain("openssh: openssh: Command injection via unvalidated command-line username");
  expect(ssh).toMatchObject({ area: { package: "openssh" }, kind: "codeInjection" });
  expect(ssh.text).toBe("Command injection via unvalidated command-line username");
  expect(explain("python3.12: crash").area).toEqual({ package: "python" });
  expect(explain("frobnicator: a crash").area).toBeUndefined();
  expect(explain("no package at all")).toMatchObject({ component: undefined, kind: "unknown" });
});

it("puts the worst stated impact first", () => {
  const order = ["a: x", "a: denial of service", "a: privilege escalation", "a: code execution"];
  const ranks = order.map(impactRank);
  expect(ranks).toEqual([...ranks].sort((x, y) => y - x));
});

it("explains every package in both languages", () => {
  for (const lng of ["en", "ko"]) {
    for (const name of PACKAGES) {
      expect(i18n.exists(`patches.flaw.packageText.${name}`, { lng }), name).toBe(true);
    }
  }
});
