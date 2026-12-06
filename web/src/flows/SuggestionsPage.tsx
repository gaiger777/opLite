import { Plus, Sparkles } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate } from "react-router";
import { toast } from "sonner";

import { usePermissions } from "@/auth/usePermissions";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { CreateSheet } from "@/components/CreateSheet";
import { Field } from "@/components/Field";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Checkbox } from "@/components/ui/checkbox";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import {
  FLOW_SUGGESTIONS,
  isForbidden,
  isOldServer,
  useClusterFeature,
  useSuggestions,
  useSuggestionWrites,
} from "@/flows/api";
import { FirewallHeader } from "@/flows/FirewallHeader";
import {
  DAY_MS,
  type FlowSuggestion,
  type FlowWatchScope,
  PREFERRED_LABELS,
  type Scope,
  stateTone,
  watchScopeKind,
  watchScopeOf,
} from "@/flows/model";
import { ScopePicker, useScopeTargets } from "@/flows/WatchDialog";
import { useFolderPaths } from "@/folders/useFolderPaths";
import { validName } from "@/vms/form";

/** 제안 기간 상한(서버 — 흐름 보관 90일 안에서 30일) */
const MAX_DAYS = 30;
const GROUP_BYS = [
  "auto",
  "folder",
  "behavior",
  "none",
  ...PREFERRED_LABELS.map((k) => `label:${k}`),
];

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
 * 제안 목록(`/flow-suggestions`, 계획 89-8 — 설계 §11 T1): 이름·범위·상태·묶음·규칙 수·마지막 바뀜, "새 제안"(만들기 단계 둘 —
 * 범위·기간 → 묶기·선택). 셈 중인 제안이 있으면 2초마다 다시 읽는다.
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
  const [creating, setCreating] = useState(false);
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
        <StatusChip tone={stateTone(s.status.state)} busy={s.status.state === "computing"}>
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
    <Button onClick={() => setCreating(true)}>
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
              action={create}
            />
          }
        />
      )}
      {creating && <CreateSuggestionDialog onClose={() => setCreating(false)} />}
    </div>
  );
}

/**
 * 새 제안(설계 §8.1 — 만들기 단계 둘): 1) 범위·기간(지난 n일), 2) 묶기(auto·레이블·폴더·행동·VM마다)·나가기 규칙·막힌 흐름 넣기·
 * 이름. 만들면 셈 Task가 돌고 상세 화면으로 간다.
 */
export function CreateSuggestionDialog({
  initial = { kind: "folder", id: "" },
  onClose,
}: {
  initial?: Scope;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const writes = useSuggestionWrites();
  const [step, setStep] = useState<1 | 2>(1);
  const [scope, setScope] = useState<Scope>(initial);
  const [days, setDays] = useState("7");
  const [groupBy, setGroupBy] = useState("auto");
  const [egress, setEgress] = useState(false);
  const [includeDenied, setIncludeDenied] = useState(false);
  const [name, setName] = useState("");
  const [errors, setErrors] = useState<Record<string, string>>({});

  async function submit() {
    const found: Record<string, string> = {};
    const n = Number(days);
    const target = watchScopeOf(scope);
    if (step === 1) {
      if (!target || (scope.kind !== "all" && scope.id === "")) {
        found.scope = "flows.watch.errors.scope";
      }
      if (!Number.isInteger(n) || n < 1 || n > MAX_DAYS) {
        found.days = "flows.create.errors.days";
      }
      setErrors(found);
      if (Object.keys(found).length === 0) {
        setStep(2);
      }
      return false;
    }
    if (name !== "" && !validName(name)) {
      found.name = "forms.name";
    }
    setErrors(found);
    if (Object.keys(found).length > 0 || !target) {
      return false;
    }
    const to = Math.floor(Date.now() / 1000);
    await writes.create({
      scope: target,
      window: { from: to - Math.round((n * DAY_MS) / 1000), to },
      group_by: groupBy,
      ...(egress && { egress }),
      ...(includeDenied && { include_denied: includeDenied }),
      ...(name !== "" && { name }),
    });
    toast.success(t("flows.create.started"));
    if (name !== "") {
      void navigate(`/flow-suggestions/${encodeURIComponent(name)}`);
    }
  }

  return (
    <CreateSheet
      title={t("flows.create.title")}
      description={t(step === 1 ? "flows.create.step1" : "flows.create.step2")}
      submitLabel={step === 1 ? t("flows.create.next") : t("common.create")}
      onClose={onClose}
      onSubmit={submit}
    >
      <ol className="flex gap-3 text-xs text-muted-foreground" aria-label={t("flows.create.steps")}>
        {[1, 2].map((s) => (
          <li
            key={s}
            aria-current={s === step ? "step" : undefined}
            className="aria-[current=step]:font-medium aria-[current=step]:text-foreground"
          >
            {t(`flows.create.stepName${s}`)}
          </li>
        ))}
      </ol>
      {step === 1 ? (
        <>
          <Field id="suggest-scope" label={t("flows.suggestion.scope")} error={errors.scope}>
            <ScopePicker id="suggest-scope" scope={scope} onChange={setScope} allowAll={false} />
          </Field>
          <Field
            id="suggest-days"
            label={t("flows.create.days")}
            error={errors.days}
            help={t("flows.create.daysHelp")}
          >
            {(a11y) => (
              <Input
                id="suggest-days"
                type="number"
                min={1}
                max={MAX_DAYS}
                className="w-28"
                value={days}
                onChange={(e) => setDays(e.target.value)}
                {...a11y}
              />
            )}
          </Field>
        </>
      ) : (
        <>
          <Field
            id="suggest-group-by"
            label={t("flows.create.groupBy")}
            help={t("flows.create.groupByHelp")}
          >
            {(a11y) => (
              <NativeSelect
                id="suggest-group-by"
                value={groupBy}
                onChange={(e) => setGroupBy(e.target.value)}
                {...a11y}
              >
                {GROUP_BYS.map((g) => (
                  <NativeSelectOption key={g} value={g}>
                    {g.startsWith("label:")
                      ? t("flows.graph.byLabel", { key: g.slice("label:".length) })
                      : t(`flows.create.by.${g}`)}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            )}
          </Field>
          <div className="flex flex-col gap-2">
            <div className="flex items-start gap-2">
              <Checkbox
                id="suggest-egress"
                checked={egress}
                onCheckedChange={(v) => setEgress(v === true)}
                className="mt-0.5"
              />
              <Label htmlFor="suggest-egress" className="flex-col items-start gap-0.5">
                {t("flows.create.egress")}
                <span className="text-xs font-normal text-muted-foreground">
                  {t("flows.create.egressHelp")}
                </span>
              </Label>
            </div>
            <div className="flex items-start gap-2">
              <Checkbox
                id="suggest-denied"
                checked={includeDenied}
                onCheckedChange={(v) => setIncludeDenied(v === true)}
                className="mt-0.5"
              />
              <Label htmlFor="suggest-denied" className="flex-col items-start gap-0.5">
                {t("flows.create.includeDenied")}
                <span className="text-xs font-normal text-muted-foreground">
                  {t("flows.create.includeDeniedHelp")}
                </span>
              </Label>
            </div>
          </div>
          <Field id="suggest-name" label={t("flows.create.name")} error={errors.name}>
            {(a11y) => (
              <Input
                id="suggest-name"
                value={name}
                onChange={(e) => setName(e.target.value)}
                {...a11y}
              />
            )}
          </Field>
          <Button
            type="button"
            variant="link"
            className="h-auto w-fit p-0"
            onClick={() => setStep(1)}
          >
            {t("common.back")}
          </Button>
        </>
      )}
    </CreateSheet>
  );
}
