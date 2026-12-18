// 켜진 VM의 NIC 주소를 바꿀 때의 알림(계획 128): 무엇이 일어나는지와 게스트 안에서 주소를 다시 올리는 명령.
import { useTranslation } from "react-i18next";

import type { Network } from "@/api/types";
import { renewGuide } from "@/vms/nicIp";

export function NicIpNotice({ network, ips }: { network: Network | undefined; ips: string[] }) {
  const { t } = useTranslation();
  const guide = renewGuide(network, ips);
  return (
    <div role="note" className="flex flex-col gap-1.5 rounded-md border bg-muted/40 p-3 text-xs">
      <p>{t("vmForm.nicIpLive.notice")}</p>
      <p className="font-medium">{t("vmForm.nicIpLive.console")}</p>
      {guide && (
        <>
          <p className="text-muted-foreground">
            {t(guide.dhcp ? "vmForm.nicIpLive.dhcp" : "vmForm.nicIpLive.static")}
          </p>
          <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1">
            {guide.commands.map((c) => (
              <div key={c.label} className="contents">
                <dt className="whitespace-nowrap text-muted-foreground">{c.label}</dt>
                <dd className="font-mono break-all">{c.command}</dd>
              </div>
            ))}
          </dl>
          <p className="text-muted-foreground">{t("vmForm.nicIpLive.ifName")}</p>
          {!guide.dhcp && (
            <p className="text-muted-foreground">{t("vmForm.nicIpLive.cloudInit")}</p>
          )}
        </>
      )}
    </div>
  );
}
