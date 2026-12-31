// 보안 공지의 CVE 한 줄 설명(`kernel: ceph: fix memory leak in ceph_mds_auth_match()`)을 읽을 수 있는 말로 나눈다:
// 어느 부분인지, 무엇이 잘못됐는지, 어떤 피해가 있는지. 설명에 적힌 낱말로만 고르고, 고를 수 없으면 모른다고 한다.

/** 앞의 것부터 견준다: 좁은 뜻이 먼저다. */
const KINDS = [
  ["codeInjection", /\b(command|sql|code) injection/i],
  ["pathTraversal", /(directory|path) traversal|symlink (race|following)/i],
  ["doubleFree", /double[- ]free/i],
  [
    "useAfterFree",
    /use[- ]after[- ]free|\bUAF\b|before freeing|premature(ly)? .*free|after RCU grace|stale .*(pointer|hook)/i,
  ],
  ["uninitialized", /uninitiali[sz]ed|zero-init|\binitiali[sz]e\b/i],
  ["memoryLeak", /(?<!info )(?<!information )\bleaks?\b/i],
  [
    "outOfBoundsWrite",
    /(out[- ]of[- ](bounds|range)|\bOOB\b).*\bwrites?\b|(stack|heap|buffer)([- ]based)?( buffer)? overflow|heap corruption/i,
  ],
  ["outOfBoundsRead", /(out[- ]of[- ](bounds|range)|\bOOB\b).*\breads?\b|over-?read/i],
  ["outOfBounds", /out[- ]of[- ](bounds|range)|\bOOB\b/i],
  [
    "integer",
    /integer (overflow|underflow|wrap|truncation)|(multiplication|carry|validation|counter) (overflow|wrap)|\b(under|over)flow\b/i,
  ],
  ["outOfBounds", /bounds check/i],
  ["nullDeref", /null[- ]?(ptr|pointer)?[- ]?deref/i],
  ["typeConfusion", /type confusion/i],
  [
    "refcount",
    /ref(erence)?[- ]?count|take .*reference|hold .*(reference|conn)|\bref\b|unmatched/i,
  ],
  ["race", /\brace\b|\braces\b|TOCTOU|concurrent|serialize|synchronize|\b(un)?lock(ing|ed|s)?\b/i],
  [
    "missingCheck",
    /bypass|forged|unauthenticated|unverified|permission|CAP_[A-Z_]+|VM_MAYWRITE|admin-gate|\bpriv users\b|improper authentication/i,
  ],
  ["hang", /infinite loop|livelock|deadlock|recursion|limit recursive|\bhang\b/i],
  ["exhaustion", /unbounded|oversized|exhaustion|decompressed-size/i],
  [
    "validation",
    /\b(un)?validat|\breject\b|malformed|crafted|\binvalid\b|truncated|undersized|\bbound(ed)?\b|unsafe decode|missing .*check|recheck|robust|resilient|extreme/i,
  ],
] as const;
export type FlawKind = (typeof KINDS)[number][0] | "unknown";

/** 설명에 적힌 피해 */
const IMPACTS = [
  ["codeExecution", /(code|command) execution|\bRCE\b/i],
  ["privilege", /privilege escalation|as root\b/i],
  ["bypass", /bypass|forged|misinterpretation/i],
  ["disclosure", /(information|credential) disclosure|info(rmation)? leak|revealing/i],
  ["tampering", /arbitrary file|unauthori[sz]ed|\binjection\b|poisoning/i],
  ["corruption", /corruption/i],
  ["denial", /denial of service|\bDoS\b|\bcrash|BUG_ON/i],
] as const;
export type FlawImpact = (typeof IMPACTS)[number][0];

/** 커널의 부분. 앞의 것부터 견준다. */
const AREAS = [
  ["otherCpu", /\b(s390x?|powerpc|vfio-ap|zcrypt)\b/i],
  ["ceph", /\b(lib)?ceph\b|\brbd\b|osdmap|\bCRUSH\b/i],
  ["bluetooth", /bluetooth/i],
  ["wireless", /\bwifi\b|\bath1[12]k\b|\bmt76|(mac|ieee)80(211|2154)/i],
  ["sound", /\bALSA\b|\baudio\b|cs46xx/i],
  ["gpu", /\bdrm\b|\bDRM\b|amdgpu|amdkfd|nouveau|vmwgfx/i],
  ["nvme", /nvme/i],
  ["nfs", /\bnfs|sunrpc|svcrdma|\bpNFS\b|\bRPC\b/i],
  ["smb", /\bsmb|\bcifs|ksmbd/i],
  ["rdma", /\bRDMA\b|\bIB\/|bnxt_re|iw_cxgb/i],
  ["scsi", /\bscsi|\biscsi|qla2xxx|mpi3mr|\bfcoe\b/i],
  ["kvm", /\bKVM\b|\bvdpa|\bvhost|hypervisor/i],
  ["iommu", /iommu|smmu/i],
  ["openvswitch", /open ?vswitch/i],
  ["firewall", /netfilter|\bnft_|conntrack|firewall/i],
  ["tunnel", /vxlan|geneve|tunnel|\bipip\b|\bsit\b|\bvti6?\b|_vti\b|\bfou\b|l2tp/i],
  ["ioUring", /io_uring/i],
  ["ktls", /\btls\b/i],
  ["filesystem", /btrfs|\bext4|\bxfs\b|erofs|overlayfs|fscrypt|iomap|NFS export/i],
  ["bpf", /\bbpf\b|tracing|\bperf\b|event filter/i],
  ["security", /selinux|landlock|\baudit\b|\btpm\b|certificate store/i],
  ["crypto", /\bcrypto\b/i],
  ["usb", /\bUSB\b|\bHID\b|wacom/i],
  [
    "network",
    /\bnet\b|\bnet\/|network|hv_netvsc|\bmana\b|\btcp\b|\budp|\bipv?[46]?\b|\bipv4\b|\bipv6\b|\binet|\bsctp\b|\bmptcp\b|\bsmc\b|\bsk[bm]|xfrm|\bbridge\b|macvlan|ipvlan|\bveth\b|nexthop|cipso|calipso|ethtool|mlx|socket|SO_REUSEPORT/i,
  ],
  [
    "memory",
    /\bmm\b|\bmm\/|huge|shmem|\bGUP\b|\bTLB\b|\bVMA\b|mremap|userfaultfd|folio|pagemap|\bpages?\b|XArray/i,
  ],
  ["block", /\bu?blk|\bblock\b|dm-thin|\bRAID\b|writeback/i],
  ["process", /process|futex|posix|cgroup|ptrace|hotplug/i],
  ["driver", /hwmon|\bi3c\b|\bserial\b|w83\d+|platform\/|\buio\b|^media\b|driver/i],
] as const;
export type KernelArea = (typeof AREAS)[number][0];

/** 뜻을 적어 둔 패키지 */
export const PACKAGES = [
  "bind",
  "bluez",
  "curl",
  "dbus",
  "dnsmasq",
  "emacs",
  "expat",
  "git",
  "glib2",
  "glibc",
  "gnutls",
  "gpgme",
  "grub2",
  "json-glib",
  "krb5",
  "libmodulemd",
  "libvirt",
  "libxml2",
  "open-iscsi",
  "openssh",
  "openssl",
  "pam",
  "perl",
  "podman",
  "python",
  "qemu-kvm",
  "rsyslog",
  "samba",
  "sqlite",
  "sudo",
  "systemd",
  "tar",
  "vim",
  "xz",
  "zlib",
] as const;
type Package = (typeof PACKAGES)[number];

export interface Explained {
  /** 겹친 머리말을 뺀 원문 */
  text: string;
  /** 패키지 이름(`kernel`, `openssl`) */
  component?: string;
  /** 뜻을 적어 둔 부분: 커널이면 그 안의 기능, 아니면 패키지 */
  area?: { kernel: KernelArea } | { package: Package };
  kind: FlawKind;
  /** 설명에 적힌 피해. 없으면 종류로 어림한다. */
  impacts: FlawImpact[];
}

const first = <T extends string>(rules: readonly (readonly [T, RegExp])[], text: string) =>
  rules.find(([, rule]) => rule.test(text))?.[0];

/** `kernel: kernel: Denial …`처럼 겹친 패키지 이름은 한 번만 뗀 것과 같게 읽는다. */
function split(summary: string): { component?: string; text: string } {
  const found = /^([A-Za-z0-9][\w.+-]*): +(.+)$/.exec(summary);
  if (!found) return { text: summary };
  const component = found[1]!;
  const text = found[2]!;
  const again = `${component}: `.toLowerCase();
  return {
    component,
    text: text.toLowerCase().startsWith(again) ? text.slice(again.length).trim() : text,
  };
}

export function explain(summary: string): Explained {
  const { component, text } = split(summary);
  const name = component?.toLowerCase();
  let area: Explained["area"];
  if (name === "kernel") {
    const kernel = first(AREAS, text);
    area = kernel && { kernel };
  } else if (name) {
    const plain = name.replace(/^python3?[\d.]*$/, "python");
    const known = PACKAGES.find((p) => p === plain);
    area = known && { package: known };
  }
  return {
    text,
    component,
    area,
    kind: first(KINDS, text) ?? "unknown",
    impacts: IMPACTS.filter(([, rule]) => rule.test(text)).map(([impact]) => impact),
  };
}

/** 피해가 큰 것이 작다(보이는 차례). 피해가 적혀 있지 않으면 맨 뒤다. */
export function impactRank(summary: string): number {
  const at = IMPACTS.findIndex(([, rule]) => rule.test(summary));
  return at < 0 ? IMPACTS.length : at;
}
