import { cn } from "cn";
import { type ComponentProps, useState } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { Link, useLocation } from "react-router";

import { usePermissions } from "@/auth/usePermissions";
import { PageHeader } from "@/components/PageHeader";
import { FLOW_OBSERVE, FLOW_SUGGESTIONS, useClusterFeature } from "@/flows/api";
import { TabsSlotContext } from "@/layout/PageTabs";

/** 방화벽 화면 안 탭(계획 89-8 — 메뉴 항목 하나 "방화벽" 안 보안 그룹 · 흐름 · 제안) */
export const FIREWALL_TABS = [
  { to: "/security-groups", key: "flows.tabs.groups" },
  { to: "/flows", key: "flows.tabs.flows" },
  { to: "/flow-suggestions", key: "flows.tabs.suggestions" },
] as const;

/**
 * 보일 탭: 보안 그룹은 그 종류를 읽을 수 있으면, 흐름·제안은 `network.flows`가 어디엔가 있고 그 기능을 모르는 노드가 없을 때
 * (노드를 읽을 수 없으면 보이고 화면이 답으로 알린다, 노드를 읽는 중이면 아직 감춘다 — 보였다 사라지지 않게).
 */
export function useFirewallTabs() {
  const perms = usePermissions();
  const observe = useClusterFeature(FLOW_OBSERVE);
  const suggest = useClusterFeature(FLOW_SUGGESTIONS);
  const flows = perms.anywhere("network.flows");
  return FIREWALL_TABS.filter((tab) =>
    tab.to === "/security-groups"
      ? perms.reads("security-group")
      : flows &&
        (tab.to === "/flows"
          ? observe === "yes" || observe === "unknown"
          : suggest === "yes" || suggest === "unknown"),
  );
}

/**
 * 방화벽 화면의 머리: 제목은 메뉴 항목 이름("방화벽" — 이동 경로 끝과 같다), 그 아래 화면 안 탭. 셸의 화면 안 탭(`PageTabs`)과
 * 같은 꼴·자리(제목·설명 아래)이고 탭 이름은 늦게 받는 문구라 셸이 아니라 이 조각이 그린다(첫 화면 묶음 예산). 보이는 탭이
 * 하나뿐이면 없다.
 */
export function FirewallHeader(
  props: Omit<ComponentProps<typeof PageHeader>, "title" | "nav" | "guide">,
) {
  const { t } = useTranslation();
  const [slot, setSlot] = useState<HTMLElement | null>(null);
  const { pathname } = useLocation();
  const tabs = useFirewallTabs();
  const header =
    pathname === "/security-groups" ? (
      <PageHeader {...props} nav="/security-groups" />
    ) : (
      <PageHeader {...props} title={t("nav.menu.firewall")} guide={pathname} />
    );
  return (
    <>
      <TabsSlotContext.Provider value={setSlot}>{header}</TabsSlotContext.Provider>
      {slot &&
        tabs.length > 1 &&
        createPortal(
          <nav
            aria-label={t("nav.pageTabs", { item: t("nav.menu.firewall") })}
            className="overflow-x-auto"
          >
            <ul className="flex min-w-max gap-1 shadow-[inset_0_-1px_0_var(--color-border)]">
              {tabs.map((tab) => (
                <li key={tab.to}>
                  <Link
                    to={tab.to}
                    aria-current={pathname === tab.to ? "page" : undefined}
                    className={cn(
                      "flex h-10 items-center border-b-2 border-transparent px-3 text-sm whitespace-nowrap text-muted-foreground hover:text-foreground",
                      "aria-[current=page]:border-brand aria-[current=page]:font-medium aria-[current=page]:text-foreground",
                    )}
                  >
                    {t(tab.key)}
                  </Link>
                </li>
              ))}
            </ul>
          </nav>,
          slot,
        )}
    </>
  );
}
