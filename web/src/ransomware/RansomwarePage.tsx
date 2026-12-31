// 보호 › 백업 › 랜섬웨어 대응(계획 203): 인시던트, VM마다의 감시 상태, 정책. 셋은 화면 탭 줄의 보기다(`?tab=vms`·`?tab=policies`).
import { Plus } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";

import { usePermissions } from "@/auth/usePermissions";
import { PageHeader } from "@/components/PageHeader";
import { useOpener } from "@/components/RowActions";
import { Button } from "@/components/ui/button";
import { useClusterFeature } from "@/flows/feature";
import { usePageViews } from "@/layout/pageViews";
import { useCreateParam } from "@/lib/createParam";
import { IncidentsView } from "@/ransomware/IncidentsView";
import { PoliciesView } from "@/ransomware/PoliciesView";
import { PolicyForm } from "@/ransomware/PolicyForm";
import { type Policy, RANSOMWARE_GUARD, usePolicies } from "@/ransomware/ransomware";
import { WatchView } from "@/ransomware/WatchView";

const VIEWS = ["incidents", "vms", "policies"] as const;

export function RansomwarePage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const policies = usePolicies(perms.reads("ransomware-policy"));
  const feature = useClusterFeature(RANSOMWARE_GUARD);
  const write = perms.can("write", "ransomware-policy") && feature !== "no";
  const [params] = useSearchParams();
  const views = VIEWS.filter((id) => id !== "policies" || perms.reads("ransomware-policy"));
  const view = views.find((id) => id === params.get("tab")) ?? "incidents";
  usePageViews(
    views.map((id) => ({ id, label: t(`ransomware.view.${id}`) })),
    view,
  );
  const [editing, setEditing] = useState<{ policy?: Policy }>();
  const opener = useOpener();
  useCreateParam(() => setEditing({}), write, policies.isSuccess);
  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="ransomware-title"
        nav="/ransomware"
        intro={t("help.ransomwareResponse.intro")}
        actions={
          write && (
            <Button
              disabled={!policies.isSuccess}
              onClick={(e) => opener.from(e.currentTarget, () => setEditing({}))}
            >
              <Plus />
              {t("ransomware.add")}
            </Button>
          )
        }
      />
      {feature === "no" && (
        <p
          role="status"
          className="rounded-md border border-warning bg-warning-soft px-3 py-2 text-sm"
        >
          {t("ransomware.oldNodes")}
        </p>
      )}
      {view === "incidents" && (
        <IncidentsView noPolicies={policies.isSuccess && policies.data.length === 0} />
      )}
      {view === "vms" && <WatchView />}
      {view === "policies" && (
        <PoliciesView
          policies={policies}
          write={write}
          onEdit={(policy, el) => opener.from(el, () => setEditing({ policy }))}
        />
      )}
      {editing && (
        <PolicyForm
          policy={editing.policy}
          taken={(policies.data ?? []).map((p) => p.name)}
          returnFocus={opener.ref}
          onClose={() => setEditing(undefined)}
        />
      )}
    </div>
  );
}
