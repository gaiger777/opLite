// 경보 › AI 조치 제안(계획 204): 경보를 조사해 낸 제안과, 무엇을 조사할지 정하는 정책. 둘은 화면 탭 줄의 보기다(`?tab=policies`).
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
import { PoliciesView } from "@/remediations/PoliciesView";
import { PolicyForm } from "@/remediations/PolicyForm";
import { ProposalsView } from "@/remediations/ProposalsView";
import { AI_REMEDIATION, type Policy, usePolicies } from "@/remediations/remediations";

const VIEWS = ["proposals", "policies"] as const;

export function RemediationsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const readsPolicies = perms.reads("remediation-policy");
  const policies = usePolicies(readsPolicies);
  const feature = useClusterFeature(AI_REMEDIATION);
  const write = perms.can("write", "remediation-policy") && feature !== "no";
  const [params] = useSearchParams();
  const views = VIEWS.filter((id) => id !== "policies" || readsPolicies);
  const view = views.find((id) => id === params.get("tab")) ?? "proposals";
  usePageViews(
    views.map((id) => ({ id, label: t(`remediation.view.${id}`) })),
    view,
  );
  const [editing, setEditing] = useState<{ policy?: Policy }>();
  const opener = useOpener();
  useCreateParam(() => setEditing({}), write, policies.isSuccess);
  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="remediations-title"
        nav="/remediations"
        intro={t("help.remediations.intro")}
        actions={
          write && (
            <Button
              disabled={!policies.isSuccess}
              onClick={(e) => opener.from(e.currentTarget, () => setEditing({}))}
            >
              <Plus />
              {t("remediation.add")}
            </Button>
          )
        }
      />
      {feature === "no" && (
        <p
          role="status"
          className="rounded-md border border-warning bg-warning-soft px-3 py-2 text-sm"
        >
          {t("remediation.oldNodes")}
        </p>
      )}
      {view === "proposals" ? (
        <ProposalsView noPolicies={policies.isSuccess && policies.data.length === 0} />
      ) : (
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
