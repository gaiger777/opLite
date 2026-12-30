// 구성도의 두 보기(통신 경로·노드 배치)가 함께 쓰는 카드와 글
import { cn } from "cn";
import { Globe, Monitor, Network, Router, Split, Waypoints } from "lucide-react";
import type { TFunction } from "i18next";
import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";

import {
  isDown,
  type Member,
  membersOf,
  networkDetail,
  powerGroup,
  type SelKind,
} from "@/topology/model";
import type { TopoLb, TopoNetwork, TopoRouter, TopoVm } from "@/topology/topology";

export const KIND_ICON = {
  outside: Globe,
  external: Waypoints,
  router: Router,
  network: Network,
  lb: Split,
  vm: Monitor,
} satisfies Record<SelKind, unknown>;

export const VM_TONE = {
  running: "text-success-fg",
  stopped: "text-muted-foreground",
  failed: "text-danger-fg",
  busy: "text-info-fg",
} as const;

/** 로드 밸런서의 색(다른 화면의 차트 색과 같은 토큰) */
export const LB_COLOR = "var(--chart-4)";

export function gatewayText(t: TFunction, gateway: TopoRouter["gateway"]): string {
  if (gateway.state === "active") {
    return gateway.node
      ? t("topology.gatewayOn", { node: gateway.node })
      : t("topology.gatewayActive");
  }
  return t(gateway.state === "no-candidate" ? "topology.noGateway" : "topology.gatewayUnknown");
}

/** "SDN · 10.10.0.0/24", 다른 것과 이어지지 않는 VXLAN은 "VXLAN · 노드 간 전용" */
export function networkText(t: TFunction, n: TopoNetwork): string {
  if (n.kind === "provider") return networkDetail(n) ?? t("topology.kind.provider");
  const detail = n.kind === "vxlan" ? t("topology.path.betweenNodes") : networkDetail(n);
  const kind = t(`topology.kind.${n.kind}`);
  return detail && detail !== kind ? `${kind} · ${detail}` : kind;
}

/** "10.10.0.50 : 80, 443" */
export function vipText(lb: TopoLb): string {
  const ports = lb.ports.join(", ");
  return [lb.vip ?? "—", ports].filter(Boolean).join(" : ");
}

/** "대상 2개 모두 정상", "대상 3개 중 2개 정상" — 건강 검사가 없으면 수만 */
export const healthText = (t: TFunction, lb: TopoLb) => membersText(t, membersOf(lb));
export function membersText(t: TFunction, members: Member[]): string {
  const online = members.filter((m) => m.health === "online").length;
  if (members.some(isDown)) return t("topology.healthy", { total: members.length, online });
  return online === members.length && online > 0
    ? t("topology.path.allHealthy", { count: online })
    : t("topology.path.targets", { count: members.length });
}

/** VM의 둘째 줄: 그 네트워크의 주소, 없으면 전원 상태 */
export function vmText(t: TFunction, vm: TopoVm, network?: string): string {
  const ips = vm.nics.filter((n) => !network || n.network === network).flatMap((n) => n.ips);
  return ips.length > 0 && vm.power === "running" ? ips.join(", ") : t(`vms.phase.${vm.power}`);
}

/** 고른 것과 이어진 카드의 강조. 나머지는 그대로 둔다. */
export const LIT = "border-brand bg-brand/10";

/** 고를 수 있는 카드. `data-key`는 선이 자리를 재는 열쇠다. */
export function Card({
  dataKey,
  icon,
  title,
  text,
  selected,
  lit,
  onSelect,
  className,
}: {
  dataKey?: string;
  icon: ReactNode;
  title: string;
  text: string;
  selected: boolean;
  lit: boolean;
  onSelect(): void;
  className?: string;
}) {
  return (
    <button
      type="button"
      data-key={dataKey}
      aria-pressed={selected}
      onClick={onSelect}
      className={cn(
        "relative flex w-full min-w-0 items-center gap-2.5 rounded-lg border bg-card px-3 py-2 text-left transition-colors outline-none hover:border-foreground/40 focus-visible:ring-2 focus-visible:ring-ring",
        lit && LIT,
        selected && "border-brand ring-2 ring-brand",
        className,
      )}
    >
      <span aria-hidden className="shrink-0 [&>svg]:size-4">
        {icon}
      </span>
      <span className="min-w-0 flex-1">
        <span className="block truncate text-sm font-medium" title={title}>
          {title}
        </span>
        <span className="block truncate text-xs text-muted-foreground tabular-nums" title={text}>
          {text}
        </span>
      </span>
    </button>
  );
}

export function VmCard({
  vm,
  network,
  floating,
  down = false,
  showNode = true,
  ...rest
}: {
  vm: TopoVm;
  network?: string;
  /** 유동 IP */
  floating?: string;
  /** 로드 밸런서의 대상인데 응답하지 않는다 */
  down?: boolean;
  showNode?: boolean;
  dataKey?: string;
  selected: boolean;
  lit: boolean;
  onSelect(): void;
}) {
  const { t } = useTranslation();
  const text = [
    down && t("topology.path.noAnswer"),
    vmText(t, vm, network),
    showNode && vm.node,
    floating && t("topology.fipItem", { address: floating }),
  ];
  return (
    <Card
      {...rest}
      icon={<Monitor className={VM_TONE[powerGroup(vm.power)]} />}
      title={vm.name}
      text={text.filter(Boolean).join(" · ")}
      className={vm.power === "failed" || down ? "border-danger" : undefined}
    />
  );
}
