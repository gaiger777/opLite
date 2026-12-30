import { Plus, Sparkles } from "lucide-react";
import { lazy, Suspense, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { usePermissions } from "@/auth/usePermissions";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import {
  FLOW_SUGGESTIONS,
  isForbidden,
  isOldServer,
  useClusterFeature,
  useSuggestions,
} from "@/flows/api";
import { FirewallHeader } from "@/flows/FirewallHeader";
import { type FlowSuggestion, type FlowWatchScope, stateTone, watchScopeKind } from "@/flows/model";
import { useScopeTargets } from "@/flows/scope";
import { useFolderPaths } from "@/folders/useFolderPaths";
import { stateHint } from "@/stateHints/stateHint";

/** 그대로 쓸 수 없거나 할 일이 남은 제안의 까닭 */
function suggestionHint(state: FlowSuggestion["status"]["state"]) {
  return (
    (state === "failed" || state === "stale" || state === "applied" || state === "dismissed") &&
    stateHint(`flows.${state}`)
  );
}

// 새 제안 빠른 카드는 처음 펼칠 때 받는다(옛 두 단계 서랍을 한 카드로 — 만들기 개편 CX-7)
const SuggestionCard = lazy(() =>
  import("@/flows/create/load").then((m) => m.loadSuggestionCard()),
);

/** 제안 범위의 보일 글(이름 풀이) */
export function useScopeText(): (scope: FlowWatchScope) => string {
  const { t } = useTranslation();
  const folderPath = useFolderPaths();
  const vms = useScopeTargets("vm");
  const networks = useScopeTargets("network");
  const groups = useScopeTargets("security_group");
  const name = (list: { value: string; label: string }[], id: string) =>
    list.find((o) => o.value === id)?.label ?? id.slice(-8);
  return (scope) => {
    const kind = watchScopeKind(scope);
    switch (kind) {
      case "folder":
        return t("flows.scope.folderOf", { path: folderPath(scope.folder!) });
      case "network":
        return t("flows.scope.networkOf", { name: name(networks, scope.network!) });
      case "security_group":
        return t("flows.scope.groupOf", { name: name(groups, scope.security_group!) });
      case "labels":
        return Object.entries(scope.labels ?? {})
          .map(([k, v]) => `${k}=${v}`)
          .join(", ");
      case "vms":
        return (scope.vms ?? []).map((id) => name(vms, id)).join(", ");
    }
  };
}

/**
 * 제안 목록(`/flow-suggestions`, 계획 89-8 — 설계 §11 T1): 이름·범위·상태·묶음·규칙 수·마지막 바뀜, "새 제안"(목록 위 빠른 카드 —
 * 범위·기간, 묶기·선택은 칩). 셈 중인 제안이 있으면 2초마다 다시 읽는다.
 */
export function SuggestionsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const feature = useClusterFeature(FLOW_SUGGESTIONS);
  const allowed = perms.anywhere("network.flows");
  const usable = allowed && feature !== "no";
  const suggestions = useSuggestions(usable);
  const state = useTableState("flow-suggestions");
  const scopeText = useScopeText();
  // 목록 위 제자리 카드(null은 아직 연 적 없음 — 접어도 값은 카드에 남는다)
  const [creating, setCreating] = useState<boolean | null>(null);
  const opener = useRef<HTMLButtonElement>(null);
  const old = feature === "no" || isOldServer(suggestions.error);
  const forbidden = !allowed || isForbidden(suggestions.error);
  const href = (s: FlowSuggestion) => `/flow-suggestions/${encodeURIComponent(s.name)}`;

  const columns: Column<FlowSuggestion>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (s) => s.name,
      className: "font-medium",
      cell: (s) => (
        <Link to={href(s)} className="underline-offset-4 hover:underline">
          {s.name}
        </Link>
      ),
    },
    {
      id: "state",
      header: t("common.state"),
      value: (s) => s.status.state,
      cell: (s) => (
        <StatusChip
          tone={stateTone(s.status.state)}
          busy={s.status.state === "computing"}
          hint={suggestionHint(s.status.state)}
        >
          {t(`flows.state.${s.status.state}`)}
        </StatusChip>
      ),
    },
    {
      id: "scope",
      header: t("flows.suggestion.scope"),
      priority: 2,
      cell: (s) => (
        <span className="block max-w-56 truncate" title={scopeText(s.spec.scope)}>
          {scopeText(s.spec.scope)}
        </span>
      ),
    },
    {
      id: "groups",
      header: t("flows.suggestion.groups"),
      numeric: true,
      value: (s) => s.status.groups?.length ?? 0,
      cell: (s) => s.status.groups?.length ?? 0,
    },
    {
      id: "rules",
      header: t("flows.suggestion.rules"),
      numeric: true,
      value: (s) => s.status.rules?.length ?? 0,
      cell: (s) => s.status.rules?.length ?? 0,
    },
    {
      id: "since",
      header: t("flows.suggestion.since"),
      priority: 3,
      value: (s) => s.status.since,
      cell: (s) => (s.status.since > 0 ? <Stamp time={new Date(s.status.since * 1000)} /> : "—"),
    },
  ];

  const create = usable && (
    <Button ref={opener} onClick={() => setCreating(true)}>
      <Plus />
      {t("flows.create.open")}
    </Button>
  );
  return (
    <div className="flex flex-col gap-4">
      <FirewallHeader
        id="suggestions-title"
        help="flowSuggestions"
        intro={t("flows.suggestionsIntro")}
        actions={create}
      />
      {creating !== null && (
        <Suspense fallback={null}>
          <SuggestionCard
            open={creating}
            onOpenChange={(o) => {
              setCreating(o);
              if (!o) {
                setTimeout(() => opener.current?.focus());
              }
            }}
          />
        </Suspense>
      )}
      {old || forbidden ? (
        <EmptyState
          icon={Sparkles}
          title={old ? t("flows.empty.oldTitle") : t("flows.empty.forbiddenTitle")}
          description={old ? t("flows.empty.oldSuggestions") : t("flows.empty.forbidden")}
          help="flowSuggestions.page"
        />
      ) : (
        <DataTable
          id="flow-suggestions"
          labelledBy="suggestions-title"
          rows={suggestions.data ?? []}
          columns={columns}
          rowId={(s) => s.id}
          rowName={(s) => s.name}
          rowHref={href}
          query={suggestions}
          state={state}
          search={(s) => s.name}
          keys
          empty={t("flows.empty.suggestions")}
          emptyState={
            <EmptyState
              icon={Sparkles}
              title={t("flows.empty.suggestions")}
              description={t("flows.empty.suggestionsHint")}
              help="flowSuggestions.page"
            />
          }
        />
      )}
    </div>
  );
}
