import { Check, Waypoints } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import { useOptionalPrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { Button } from "@/components/ui/button";
import { readPref, readUserPref, writePref, writeUserPref } from "@/lib/prefs";
import { sdnBuiltin, sdnReady, useSdn } from "@/sdn/sdn";

/** 도우미의 "SDN 켜기" 제안을 "나중에"로 닫았는지(사용자별, 이 브라우저 — 서버 상태는 바꾸지 않는다) */
export const SDN_OFFER_KEY = "settings.setupGuide.sdn";

/**
 * 도우미 맨 앞 SDN 줄(계획 92-4 — 설계 §11): 단계가 아니라 켜짐 상태다 — 세우는 중(마지막 오류), 준비됨(✓), 꺼짐("SDN 켜기" →
 * SDN 화면의 서랍, "나중에"). 모든 노드가 `sdn-builtin`을 알 때만(옛 노드가 남았으면 없다).
 */
export function SdnLine() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const user = useOptionalPrincipal()?.user;
  const nodes = useList("node");
  const builtin = sdnBuiltin(nodes.data);
  const sdn = useSdn(false, builtin && perms.reads("sdn"));
  const [later, setLater] = useState(
    () => (user ? readUserPref(user, SDN_OFFER_KEY) : readPref(SDN_OFFER_KEY)) === "later",
  );
  if (!builtin || !sdn.data) {
    return null;
  }
  const view = sdn.data;
  const off = view.phase === undefined;
  if (off && later) {
    return null;
  }
  const name = t("settingsUi.guide.sdn.label");
  const linkClass =
    "shrink-0 rounded text-[12.5px] font-medium text-brand-fg underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring";
  return (
    <p
      data-setup-sdn={off ? "off" : sdnReady(view) ? "ready" : "setting-up"}
      className="flex min-h-10 flex-wrap items-center gap-x-2 gap-y-1 rounded-lg border bg-card px-2.5 py-2 text-[13px]"
    >
      <Waypoints aria-hidden className="size-4 shrink-0 text-muted-foreground" />
      <span className="font-medium">{name}</span>
      {sdnReady(view) ? (
        <span className="inline-flex items-center gap-1 text-muted-foreground">
          <Check aria-hidden className="size-3.5 text-success" />
          {t("settingsUi.guide.sdn.ready")}
        </span>
      ) : off ? (
        <>
          <span className="min-w-0 flex-1 text-muted-foreground">
            {t("settingsUi.guide.sdn.off")}
          </span>
          {perms.can("write", "sdn") && (
            <Link to="/sdn?create=1" className={linkClass}>
              {t("settingsUi.guide.sdn.turnOn")} →
            </Link>
          )}
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={() => {
              if (user) {
                writeUserPref(user, SDN_OFFER_KEY, "later");
              } else {
                writePref(SDN_OFFER_KEY, "later");
              }
              setLater(true);
            }}
          >
            {t("settingsUi.guide.sdn.later")}
          </Button>
          {/* 설명은 아래 한 줄(휴대폰에서 단추 사이에 끼어 세로로 길어지지 않게) */}
          <span className="w-full pl-6 text-xs text-muted-foreground">
            {t("settingsUi.guide.sdn.offHint")}
          </span>
        </>
      ) : (
        <>
          <span className="min-w-0 flex-1 text-muted-foreground">
            {t("settingsUi.guide.sdn.settingUp")}
          </span>
          <Link to="/sdn" className={linkClass}>
            {t("settingsUi.guide.sdn.open")} →
          </Link>
          {view.last_error && (
            <span className="w-full pl-6 text-xs break-words text-muted-foreground">
              {t("settingsUi.guide.sdn.lastError", { error: view.last_error })}
            </span>
          )}
        </>
      )}
    </p>
  );
}
