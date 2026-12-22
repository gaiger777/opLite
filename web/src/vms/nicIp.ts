// 켜진 VM의 NIC 주소 바꾸기(계획 128): 옛 주소를 함께 받는 전환이 남은 시간, 게스트 안에서 주소를 다시 올리는 명령.
import type { Network, NicSpec } from "@/api/types";
import { inCidr, parseCidr } from "@/palette/rank";
import { subnetModes } from "@/sdn/ips";

/** 서버가 켜진 VM의 NIC 주소 바꾸기를 받는 노드 기능(모든 노드가 알아야 한다) */
export const LIVE_NIC_IP = "live-nic-ip";

/**
 * 살아 있는 전환(이 켜짐에서 시작했고 시한 전)의 옛 주소와 남은 분. 다시 켠 VM에서 남은 칸이나 시한이 지난 것은 null
 * (리더가 곧 지운다).
 */
export function liveTransition(
  nic: NicSpec,
  startedAt: number | null | undefined,
  now: number,
): { oldIps: string[]; minutes: number } | null {
  const tr = nic.ip_transition;
  if (!tr || startedAt == null || tr.boot !== startedAt || tr.expires_at <= now) {
    return null;
  }
  return { oldIps: tr.old_ips, minutes: Math.ceil((tr.expires_at - now) / 60_000) };
}

/** 32비트 수를 IPv4 글로 */
function ipv4(n: number): string {
  return [24, 16, 8, 0].map((s) => Math.floor(n / 2 ** s) % 256).join(".");
}

/** 접두 길이의 넷마스크(`255.255.255.0`) */
function mask(bits: number): string {
  return ipv4(2 ** 32 - 2 ** (32 - bits));
}

/** 게스트에서 주소를 다시 올리는 명령(보이기만 — 웹은 돌리지 않는다) */
export interface RenewGuide {
  /** 주소를 DHCP로 받는 서브넷인지 */
  dhcp: boolean;
  commands: { label: string; command: string }[];
}

/**
 * 새 IPv4 주소(`ips`의 첫 IPv4)가 든 서브넷에 맞는 명령. DHCP 서브넷은 갱신, 고정 서브넷은 주소를 직접 적는 예시
 * (게이트웨이는 서브넷 것, 없으면 첫 호스트 주소). IPv4 주소가 없거나 서브넷 밖이면 null.
 */
export function renewGuide(
  network: Network | undefined,
  ips: readonly string[],
): RenewGuide | null {
  const ip = ips.find((a) => !a.includes(":"));
  const subnet = ip ? network?.spec?.subnets?.find((s) => inCidr(ip, s.cidr)) : undefined;
  const range = subnet ? parseCidr(subnet.cidr) : null;
  if (!ip || !subnet || !range) {
    return null;
  }
  const dhcp = subnetModes(network).find((m) => m.cidr === subnet.cidr)?.dhcp ?? false;
  if (dhcp) {
    return {
      dhcp,
      commands: [
        { label: "systemd-networkd", command: "sudo networkctl reconfigure <if>" },
        { label: "NetworkManager", command: "sudo nmcli device up <if>" },
        { label: "dhclient", command: "sudo dhclient -r <if> && sudo dhclient <if>" },
        { label: "Windows", command: "ipconfig /release  →  ipconfig /renew" },
      ],
    };
  }
  const gw = subnet.gateway ?? ipv4(range.base + 1);
  const cidr = `${ip}/${range.bits}`;
  return {
    dhcp,
    commands: [
      {
        label: "netplan",
        command: `addresses: [${cidr}]  →  sudo netplan apply`,
      },
      {
        label: "NetworkManager",
        command: `sudo nmcli connection modify <conn> ipv4.addresses ${cidr} ipv4.gateway ${gw} && sudo nmcli connection up <conn>`,
      },
      {
        label: "ifupdown",
        command: `address ${cidr} · gateway ${gw}  →  sudo ifdown <if> && sudo ifup <if>`,
      },
      {
        label: "Windows",
        command: `netsh interface ipv4 set address name="<name>" static ${ip} ${mask(range.bits)} ${gw}`,
      },
    ],
  };
}
