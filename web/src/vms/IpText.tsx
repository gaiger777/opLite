import { cn } from "cn";
import { useTranslation } from "react-i18next";

import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import type { IpFacts } from "@/vms/facts";

/**
 * VM 주소 한 칸(VM 목록·홈 VM 위젯): 첫 주소와 "+n"(올리거나 포커스하면 모두). 모르면 "—" 대신 짧은 까닭("에이전트 꺼짐")과,
 * 올리면 주소를 보이게 하는 길(게스트 에이전트 켜기·cloud-init 고정 IP)의 풀이.
 */
export function IpText({ facts, className }: { facts: IpFacts; className?: string }) {
  const { t } = useTranslation();
  const [first, ...rest] = facts.addresses;
  if (first !== undefined) {
    const text = (
      <span className={cn("font-mono text-xs whitespace-nowrap", className)}>
        {first}
        {rest.length > 0 && (
          <span className="ml-1 font-sans text-muted-foreground">+{rest.length}</span>
        )}
      </span>
    );
    if (rest.length === 0) return text;
    return (
      <Tooltip>
        <TooltipTrigger asChild>
          <span
            tabIndex={0}
            aria-label={t("vms.ip.all", { list: facts.addresses.join(", ") })}
            className="rounded-sm outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            {text}
          </span>
        </TooltipTrigger>
        <TooltipContent className="flex-col items-start font-mono">
          {facts.addresses.map((a) => (
            <span key={a}>{a}</span>
          ))}
        </TooltipContent>
      </Tooltip>
    );
  }
  const reason = facts.reason ?? "unknown";
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span
          tabIndex={0}
          data-ip-reason={reason}
          className={cn(
            "cursor-help rounded-sm text-xs whitespace-nowrap text-muted-foreground underline decoration-dotted underline-offset-4 outline-none focus-visible:ring-2 focus-visible:ring-ring",
            className,
          )}
        >
          {t(`vms.ip.reason.${reason}`)}
        </span>
      </TooltipTrigger>
      <TooltipContent className="max-w-72">{t(`vms.ip.tip.${reason}`)}</TooltipContent>
    </Tooltip>
  );
}
