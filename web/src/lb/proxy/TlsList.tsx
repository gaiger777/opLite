import { useTranslation } from "react-i18next";

import { StatusChip } from "@/components/StatusChip";
import { type LbListener, listenerName, type LoadBalancer } from "@/lb/lb";
import { formatDate } from "@/lib/format";
import { stateHint } from "@/stateHints/stateHint";

const TONE = { ready: "success", waiting: "warning", missing: "danger" } as const;

/** TLS 리스너에 붙은 인증서와 그 상태, HTTPS로 보내기(서랍) */
export function TlsList({ lb, listener }: { lb: LoadBalancer; listener: LbListener }) {
  const { t, i18n } = useTranslation();
  const name = listenerName(listener);
  const certs = (lb.certificates ?? []).filter((c) => c.listener === name);
  return (
    <>
      {listener.http?.redirect_https && (
        <p className="text-sm text-muted-foreground">{t("lbProxy.redirected")}</p>
      )}
      {listener.tls && (
        <>
          <ul aria-label={t("lbProxy.certificates")} className="flex flex-col gap-1 text-sm">
            {certs.map((c, i) => (
              <li key={i} className="flex flex-wrap items-center gap-2">
                <span className="font-medium">{c.name ?? t("lbProxy.hiddenCertificate")}</span>
                <StatusChip
                  tone={TONE[c.state]}
                  hint={c.state === "missing" && stateHint("lb.certMissing")}
                >
                  {t(`lbProxy.certState.${c.state}`)}
                </StatusChip>
                {c.not_after !== undefined && (
                  <span className="text-xs text-muted-foreground">
                    {t("lbProxy.certUntil", {
                      date: formatDate(new Date(c.not_after * 1000), i18n.language),
                    })}
                  </span>
                )}
              </li>
            ))}
          </ul>
          <p className="text-xs text-muted-foreground">
            {t("lbProxy.minVersion")}: TLS {listener.tls.min_version ?? "1.2"}
          </p>
          {certs.some((c) => c.state === "waiting") && (
            <p className="text-xs text-warning-fg">{t("lbProxy.waitingHint")}</p>
          )}
        </>
      )}
    </>
  );
}
