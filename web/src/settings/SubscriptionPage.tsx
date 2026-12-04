import { useTranslation } from "react-i18next";

import { usePermissions } from "@/auth/usePermissions";
import { PageHeader } from "@/components/PageHeader";
import { SaveBar, SettingsDraftProvider } from "@/settings/draft";
import { SubscriptionSection } from "@/settings/SubscriptionSection";

/** 설정 › 구독(계획 85-7 — 설정 틀: 줄 + 저장 막대). 누구나 상태를 읽고 admin만 키를 넣고 지운다. */
export function SubscriptionPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  return (
    <SettingsDraftProvider>
      <div className="flex flex-col gap-3.5">
        <PageHeader
          nav="/settings/subscription"
          help="subscription"
          intro={t("help.subscription.intro")}
        />
        <SubscriptionSection write={perms.can("write", "settings")} />
        <SaveBar />
      </div>
    </SettingsDraftProvider>
  );
}
