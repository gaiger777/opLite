import { Play, MoreHorizontal, RotateCcw, ShieldCheck } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate, useParams } from "react-router";
import { toast } from "sonner";

import { useApi } from "@/api/client";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { ListPending } from "@/components/ListPending";
import { ResourceHeader } from "@/components/ResourceHeader";
import { Section } from "@/components/Section";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { type Task } from "@/api/types";
import {
  applySuggestion,
  asEvidence,
  blockedCount,
  enforceSuggestion,
  type FlowSimulation,
  openedCount,
  simulateSuggestion,
} from "@/flows/actions";
import { isOldServer, useHitsOf, useSuggestion, useSuggestionWrites, wouldDeny } from "@/flows/api";
import { useFlowNames } from "@/flows/FlowTable";
import {
  closed,
  confidenceTone,
  DAY_MS,
  editable,
  type Evidence,
  type FlowSuggestion,
  peerLabel,
  remoteText,
  ruleService,
  serviceName,
  stateTone,
  type SuggestedFix,
  type SuggestedRule,
  withDrop,
  withMove,
} from "@/flows/model";
import { useScopeText } from "@/flows/SuggestionsPage";
import { errorMessage } from "@/i18n/errors";
import { formatStamp } from "@/lib/format";
import { useNow } from "@/lib/useNow";
import { useList } from "@/api/live";
import { TASK_PARAM } from "@/tasks/center";
import { trackTask } from "@/tasks/tasks";

/** 지켜보기(적용 뒤 막힘만 관측) 기본·상한 날(설계 §9.2) */
const MONITOR_DAYS = 14;
const MAX_MONITOR_DAYS = 30;

interface Member {
  vm: string;
  name: string;
  group: string;
  security_group: string;
  basis: string;
  nics: number;
}

/**
 * 제안 상세(`/flow-suggestions/:name`, 계획 89-8 — 설계 §11 T2): 상태·범위·셈한 양, 경고, 묶음 표(VM마다 "옮기기" 메뉴 — 끌기 대신
 * 휴대폰에서도), 규칙 표(확신도 칩·근거 서랍·빼기), 고치기 제안(좁히기·안 쓰는 규칙), 돌려 보기 띠, 적용(기록만/집행·지켜보기 일수),
 * 적용 뒤 "막힐 뻔한 것" 띠와 집행으로 올리기(막힐 뻔한 것이 있으면 이름 입력 확인). 고치면 서버가 다시 셈한다(같은 입력 → 같은 답).
 */
export function SuggestionPage() {
  const { t } = useTranslation();
  const { name = "" } = useParams();
  const suggestion = useSuggestion(name);
  if (!suggestion.data) {
    if (isOldServer(suggestion.error)) {
      return <p className="text-sm text-muted-foreground">{t("flows.empty.oldSuggestions")}</p>;
    }
    return <ListPending error={suggestion.error} />;
  }
  return <Detail key={suggestion.data.id} s={suggestion.data} />;
}

function Detail({ s }: { s: FlowSuggestion }) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const client = useApi();
  const perms = usePermissions();
  const writes = useSuggestionWrites();
  const scopeText = useScopeText();
  const { names } = useFlowNames();
  const vms = useList("vm");
  const state = s.status.state;
  const canEdit = editable(state) && perms.anywhere("network.flows");
  // 적용·집행은 그룹 쓰기(루트 `network.config`) + NIC를 바꾸는 VM마다 `vm.config` — VM 몫은 서버가 본다
  const canApply = perms.has("network.config");
  const [evidence, setEvidence] = useState<{ title: string; rows: Evidence[] } | null>(null);
  const [moving, setMoving] = useState<Member | null>(null);
  const [applying, setApplying] = useState(false);
  const [enforcing, setEnforcing] = useState(false);
  const [dismissing, setDismissing] = useState(false);
  const [simulation, setSimulation] = useState<FlowSimulation | "running" | null>(null);
  const [simError, setSimError] = useState<string | null>(null);
  const groups = s.status.groups ?? [];
  const rules = s.status.rules ?? [];
  const fixes = s.status.fixes ?? [];
  const dropped = s.spec.edits?.drop ?? [];
  const members: Member[] = groups.flatMap((g) =>
    g.members.map((m) => ({
      vm: m.vm,
      name: m.name,
      group: g.name,
      security_group: g.security_group,
      basis: g.basis,
      nics: m.nics.length,
    })),
  );

  async function patch(edits: Parameters<typeof withDrop>[0]) {
    try {
      await writes.patch(s, { edits });
      toast.success(t("flows.suggestion.recomputing"));
    } catch (err) {
      toast.error(errorMessage(t, err));
    }
  }

  async function recompute() {
    try {
      await writes.patch(s, { recompute: true });
      toast.success(t("flows.suggestion.recomputing"));
    } catch (err) {
      toast.error(errorMessage(t, err));
    }
  }

  async function simulate() {
    setSimulation("running");
    setSimError(null);
    try {
      setSimulation(await simulateSuggestion(s.id, undefined, client));
    } catch (err) {
      setSimulation(null);
      setSimError(errorMessage(t, err));
    }
  }

  const evidenceFor = (title: string, rows: Evidence[] | undefined) => () =>
    setEvidence({ title, rows: rows ?? [] });

  const memberColumns: Column<Member>[] = [
    {
      id: "vm",
      header: t("flows.columns.vm"),
      value: (m) => m.name,
      className: "font-medium",
      cell: (m) => (
        <Link
          to={`/vms/${encodeURIComponent(m.name)}`}
          className="underline-offset-4 hover:underline"
        >
          {m.name}
        </Link>
      ),
    },
    {
      id: "group",
      header: t("flows.suggestion.newGroup"),
      value: (m) => m.security_group,
      cell: (m) => <span className="font-mono text-xs">{m.security_group}</span>,
    },
    {
      id: "basis",
      header: t("flows.suggestion.basis"),
      priority: 2,
      cell: (m) => <span className="text-muted-foreground">{m.basis}</span>,
    },
    {
      id: "nics",
      header: t("flows.suggestion.nics"),
      numeric: true,
      priority: 3,
      value: (m) => m.nics,
      cell: (m) => m.nics,
    },
    {
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: (m) =>
        canEdit ? (
          <MoveMenu
            member={m}
            groups={groups.map((g) => g.name)}
            onMove={(to) => void patch(withMove(s.spec.edits, m.vm, to, m.group))}
            onNew={() => setMoving(m)}
          />
        ) : null,
    },
  ];

  const ruleColumns: Column<SuggestedRule>[] = [
    {
      id: "group",
      header: t("flows.suggestion.newGroup"),
      value: (r) => r.group,
      cell: (r) => <span className="font-mono text-xs">{r.group}</span>,
    },
    {
      id: "rule",
      header: t("flows.suggestion.rule"),
      cell: (r) => <RuleText rule={r.rule} />,
    },
    {
      id: "confidence",
      header: t("flows.suggestion.confidence"),
      value: (r) => r.score,
      cell: (r) => (
        <span className="flex flex-wrap items-center gap-1">
          <StatusChip
            tone={confidenceTone(r.confidence)}
            title={t("flows.suggestion.score", { score: r.score })}
          >
            {t(`flows.confidence.${r.confidence}`)}
          </StatusChip>
          {(r.flags ?? []).map((f) => (
            <span key={f} className="text-xs text-warning-fg" title={t(`flows.flag.${f}Help`)}>
              {t(`flows.flag.${f}`)}
            </span>
          ))}
        </span>
      ),
    },
    {
      id: "seen",
      header: t("flows.suggestion.seen"),
      priority: 2,
      cell: (r) =>
        t("flows.suggestion.seenValue", { days: r.days, seen: r.members_seen, members: r.members }),
    },
    {
      id: "connections",
      header: t("flows.columns.count"),
      numeric: true,
      priority: 2,
      value: (r) => r.connections,
      cell: (r) => r.connections.toLocaleString(),
    },
    {
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: (r) => (
        <span className="flex justify-end gap-1">
          <Button
            variant="ghost"
            size="sm"
            onClick={evidenceFor(
              `${r.group} · ${ruleService(r.rule, t("flows.anyProto"))}`,
              r.evidence,
            )}
          >
            {t("flows.suggestion.evidence")}
          </Button>
          {canEdit && (
            <Button
              variant="ghost"
              size="sm"
              aria-label={t("flows.suggestion.dropRule", { key: r.key })}
              onClick={() => void patch(withDrop(s.spec.edits, r.key, true))}
            >
              {t("flows.suggestion.drop")}
            </Button>
          )}
        </span>
      ),
    },
  ];

  const fixColumns: Column<SuggestedFix>[] = [
    {
      id: "group",
      header: t("flows.suggestion.existingGroup"),
      value: (f) => f.group,
      cell: (f) => (
        <Link
          to={`/security-groups/${encodeURIComponent(f.group)}`}
          className="underline-offset-4 hover:underline"
        >
          {f.group} #{f.index + 1}
        </Link>
      ),
    },
    {
      id: "kind",
      header: t("flows.suggestion.fixKind"),
      cell: (f) => (
        <StatusChip tone={f.kind === "remove" ? "warning" : "info"}>
          {t(`flows.fix.${f.kind}`)}
        </StatusChip>
      ),
    },
    {
      id: "change",
      header: t("flows.suggestion.change"),
      cell: (f) => (
        <span className="flex flex-col gap-0.5">
          <span className="text-muted-foreground line-through">
            <RuleText rule={f.rule} />
          </span>
          {(f.replacement ?? []).map((r, i) => (
            <RuleText key={i} rule={r} />
          ))}
        </span>
      ),
    },
    {
      id: "confidence",
      header: t("flows.suggestion.confidence"),
      priority: 2,
      value: (f) => f.score,
      cell: (f) => (
        <StatusChip tone={confidenceTone(f.confidence)}>
          {t(`flows.confidence.${f.confidence}`)}
        </StatusChip>
      ),
    },
    {
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: (f) => (
        <span className="flex justify-end gap-1">
          {f.kind === "narrow" && (
            <Button
              variant="ghost"
              size="sm"
              onClick={evidenceFor(`${f.group} #${f.index + 1}`, f.evidence)}
            >
              {t("flows.suggestion.evidence")}
            </Button>
          )}
          {canEdit && (
            <Button
              variant="ghost"
              size="sm"
              aria-label={t("flows.suggestion.dropRule", { key: f.key })}
              onClick={() => void patch(withDrop(s.spec.edits, f.key, true))}
            >
              {t("flows.suggestion.drop")}
            </Button>
          )}
        </span>
      ),
    },
  ];

  const stats = s.status.stats;
  return (
    <div className="flex flex-col gap-5">
      <ResourceHeader
        name={s.name}
        status={
          <StatusChip tone={stateTone(state)} busy={state === "computing" || state === "applying"}>
            {t(`flows.state.${state}`)}
          </StatusChip>
        }
        summary={[
          { label: t("flows.suggestion.scope"), value: scopeText(s.spec.scope) },
          {
            label: t("flows.suggestion.window"),
            value: (
              <span>
                <Stamp time={new Date(s.spec.window.from * 1000)} /> –{" "}
                <Stamp time={new Date(s.spec.window.to * 1000)} />
              </span>
            ),
          },
          { label: t("flows.suggestion.groupBy"), value: s.status.group_by || s.spec.group_by },
          {
            label: t("flows.suggestion.observed"),
            value: t("flows.suggestion.observedValue", {
              observed: stats.nics_observed,
              nics: stats.nics,
              connections: stats.connections.toLocaleString(),
            }),
          },
        ]}
        actions={
          <div className="flex flex-wrap gap-2">
            {(state === "stale" || state === "failed") && perms.anywhere("network.flows") && (
              <Button variant="outline" onClick={() => void recompute()}>
                <RotateCcw />
                {t("flows.suggestion.recompute")}
              </Button>
            )}
            {state === "ready" && (
              <Button
                variant="outline"
                disabled={simulation === "running"}
                onClick={() => void simulate()}
              >
                <Play />
                {t("flows.simulate.run")}
              </Button>
            )}
            {state === "ready" && canApply && (
              <Button onClick={() => setApplying(true)}>{t("flows.apply.open")}</Button>
            )}
            {state === "applied" && canApply && (
              <Button onClick={() => setEnforcing(true)}>
                <ShieldCheck />
                {t("flows.enforce.open")}
              </Button>
            )}
            {!closed(state) &&
              state !== "applied" &&
              state !== "applying" &&
              perms.anywhere("network.flows") && (
                <Button variant="ghost" onClick={() => setDismissing(true)}>
                  {t("flows.suggestion.dismiss")}
                </Button>
              )}
          </div>
        }
      />
      <StateBand s={s} />
      {(s.status.warnings ?? []).length > 0 && (
        <ul className="flex flex-col gap-1 text-[13px] text-warning-fg">
          {s.status.warnings.map((w, i) => (
            <li key={i}>
              {t(`flows.warning.${w.code}`, {
                defaultValue: w.message,
                group: w.group ?? "",
                message: w.message,
              })}
            </li>
          ))}
        </ul>
      )}
      {simError && (
        <p role="alert" className="text-sm text-destructive">
          {simError}
        </p>
      )}
      {simulation && simulation !== "running" && (
        <SimulateBand
          result={simulation}
          onShow={evidenceFor(
            t("flows.simulate.title"),
            simulation.groups.flatMap((g) => g.would_block.map(asEvidence)),
          )}
        />
      )}
      {s.status.applied && <AppliedBand s={s} />}
      {state === "applied" && <WouldDenyBand s={s} />}
      <Section title={t("flows.suggestion.groupsTitle", { count: groups.length })}>
        <DataTable
          id="suggestion-members"
          label={t("flows.suggestion.groupsTitle", { count: groups.length })}
          rows={members}
          columns={memberColumns}
          rowId={(m) => m.vm}
          rowName={(m) => m.name}
          empty={t("flows.suggestion.noGroups")}
          columnMenu={false}
          rowGroups={{
            of: (m) => m.group,
            order: groups.map((g) => g.name),
            label: (key, rows) => {
              const g = groups.find((x) => x.name === key);
              return t("flows.suggestion.groupHead", {
                name: g?.security_group ?? key,
                count: rows.length,
                remote: g?.sdn_only
                  ? t("flows.suggestion.remoteGroup")
                  : t("flows.suggestion.remoteCidr"),
              });
            },
          }}
        />
      </Section>
      <Section title={t("flows.suggestion.rulesTitle", { count: rules.length })}>
        <DataTable
          id="suggestion-rules"
          pageSize={10}
          label={t("flows.suggestion.rulesTitle", { count: rules.length })}
          rows={rules}
          columns={ruleColumns}
          rowId={(r) => r.key}
          empty={t("flows.suggestion.noRules")}
          columnMenu={false}
        />
        {dropped.length > 0 && (
          <div className="mt-2 flex flex-wrap items-center gap-2 text-[13px] text-muted-foreground">
            <span>{t("flows.suggestion.dropped", { count: dropped.length })}</span>
            {canEdit &&
              dropped.map((key) => (
                <Button
                  key={key}
                  variant="outline"
                  size="sm"
                  onClick={() => void patch(withDrop(s.spec.edits, key, false))}
                  aria-label={t("flows.suggestion.restoreRule", { key })}
                >
                  <RotateCcw />
                  <span className="max-w-48 truncate font-mono text-xs">{key}</span>
                </Button>
              ))}
          </div>
        )}
      </Section>
      {fixes.length > 0 && (
        <Section title={t("flows.suggestion.fixesTitle", { count: fixes.length })}>
          <DataTable
            id="suggestion-fixes"
            pageSize={10}
            label={t("flows.suggestion.fixesTitle", { count: fixes.length })}
            rows={fixes}
            columns={fixColumns}
            rowId={(f) => f.key}
            empty="—"
            columnMenu={false}
          />
        </Section>
      )}
      {evidence && (
        <EvidenceDrawer
          title={evidence.title}
          rows={evidence.rows}
          names={names}
          vmName={(id) => vms.data?.find((v) => v.id === id)?.name}
          onClose={() => setEvidence(null)}
        />
      )}
      {moving && (
        <NewGroupDialog
          member={moving}
          taken={groups.map((g) => g.name)}
          onClose={() => setMoving(null)}
          onSubmit={(to) => patch(withMove(s.spec.edits, moving.vm, to, moving.group))}
        />
      )}
      {applying && <ApplyDialog s={s} onClose={() => setApplying(false)} />}
      <EnforceDialog s={s} open={enforcing} onOpenChange={setEnforcing} />
      <ConfirmDialog
        open={dismissing}
        onOpenChange={setDismissing}
        title={t("flows.suggestion.dismissTitle", { name: s.name })}
        description={t("flows.suggestion.dismissDescription")}
        confirmLabel={t("flows.suggestion.dismiss")}
        onConfirm={async () => {
          await writes.dismiss(s);
          toast.success(t("flows.suggestion.dismissed", { name: s.name }));
          void navigate("/flow-suggestions");
        }}
      />
    </div>
  );
}

/** 규칙 한 줄 글: `들어옴 허용 TCP 443 ← @sg-web` */
function RuleText({ rule }: { rule: SuggestedRule["rule"] }) {
  const { t } = useTranslation();
  const dir = rule.direction === "out" ? "→" : "←";
  return (
    // 휴대폰 카드에서 줄을 넘기게(주소는 한 덩이)
    <span>
      {t(`securityGroups.${rule.direction}`)} {t(`securityGroups.${rule.action}`)}{" "}
      <span className="font-medium">{ruleService(rule, t("flows.anyProto"))}</span> {dir}{" "}
      <span className="font-mono text-xs break-all">
        {remoteText(rule, t("flows.peer.anywhere"))}
      </span>
    </span>
  );
}

/** 셈 중·실패·낡음·버림·적용 중(Task 링크)·적용·집행 띠, 되돌린 적용의 오류 */
function StateBand({ s }: { s: FlowSuggestion }) {
  const { t } = useTranslation();
  const state = s.status.state;
  if (state === "ready") {
    // 실패해 되돌린 적용은 `ready` + 오류(Task 오류와 같은 글)
    return s.status.error ? (
      <p role="status" className="text-sm text-destructive">
        {t("flows.band.undone", { error: s.status.error })}
      </p>
    ) : null;
  }
  if (state === "applying") {
    return (
      <p role="status" className="text-sm text-muted-foreground">
        {t("flows.band.state.applying")}{" "}
        {s.status.task && (
          <Link to={`?${TASK_PARAM}=${s.status.task}`} className="underline underline-offset-4">
            {t("flows.band.task")}
          </Link>
        )}
      </p>
    );
  }
  const tone =
    state === "failed"
      ? "text-destructive"
      : state === "stale"
        ? "text-warning-fg"
        : "text-muted-foreground";
  return (
    <p role="status" className={`text-sm ${tone}`}>
      {t(`flows.band.state.${state}`)}
      {state === "failed" && s.status.error && ` — ${s.status.error}`}
    </p>
  );
}

/** 돌려 보기 결과 띠(89-7): "지난 기간 흐름 중 n개가 막힘"(관측 NIC만) + 목록 서랍 */
function SimulateBand({ result, onShow }: { result: FlowSimulation; onShow(): void }) {
  const { t } = useTranslation();
  const blocked = blockedCount(result);
  const opened = openedCount(result);
  return (
    <div
      role="status"
      className={`flex flex-wrap items-center gap-x-3 gap-y-1 rounded-md px-3 py-2 text-[13px] ${
        blocked > 0 ? "bg-warning-soft text-warning-fg" : "bg-success-soft text-success-fg"
      }`}
    >
      <Play aria-hidden className="size-4 shrink-0" />
      <span className="min-w-0 flex-1">
        {blocked > 0 ? t("flows.simulate.blocked", { count: blocked }) : t("flows.simulate.clean")}{" "}
        {t("flows.simulate.opened", { count: opened })}{" "}
        {result.unobserved_nics > 0 &&
          t("flows.simulate.unknown", { count: result.unobserved_nics })}{" "}
        {(result.partly_observed_nics ?? 0) > 0 &&
          t("flows.simulate.partly", { count: result.partly_observed_nics })}{" "}
        {(result.truncated || result.incomplete_nodes.length > 0) && t("flows.simulate.partial")}
      </span>
      {blocked > 0 && (
        <Button variant="link" size="sm" className="h-auto p-0" onClick={onShow}>
          {t("flows.simulate.show")}
        </Button>
      )}
    </div>
  );
}

/** 적용·집행 사실(`status.applied`): 언제·어느 모드, 만든·고친 그룹, 지켜보기 끝, 집행한 때, 경고 */
function AppliedBand({ s }: { s: FlowSuggestion }) {
  const { t } = useTranslation();
  const a = s.status.applied!;
  // 기록만 적용이면 만든 그룹은 아래 "막힐 뻔한 것" 띠가 보인다
  const groups = [...(s.status.state === "applied" ? [] : a.groups), ...(a.fixed ?? [])];
  const now = useNow(60_000);
  const stamp = (secs: number) => formatStamp(new Date(secs * 1000));
  return (
    <div className="flex flex-col gap-1 text-[13px] text-muted-foreground">
      <p>
        {t("flows.applied.facts", { at: stamp(a.at), mode: t(`flows.applied.${a.mode}`) })}
        {a.enforced_at !== undefined &&
          ` ${t("flows.applied.enforcedAt", { at: stamp(a.enforced_at) })}`}
        {a.watch &&
          a.monitor_until !== undefined &&
          ` ${t(a.monitor_until * 1000 > now ? "flows.applied.watchUntil" : "flows.applied.watchedUntil", { until: stamp(a.monitor_until) })}`}
      </p>
      {groups.length > 0 && (
        <p className="flex flex-wrap gap-x-2">
          <span>{t("flows.applied.groups")}</span>
          {groups.map((g) => (
            <Link
              key={g.id}
              to={`/security-groups/${encodeURIComponent(g.name)}`}
              className="font-mono text-xs underline-offset-4 hover:underline"
            >
              {g.name}
            </Link>
          ))}
        </p>
      )}
      {(a.warnings ?? []).length > 0 && (
        <ul className="flex flex-col gap-0.5 text-warning-fg">
          {a.warnings!.map((w, i) => (
            <li key={i}>{w}</li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** 적용 뒤(기록만): 만든 그룹의 막힐 뻔한 수(맞은 수 — 적용한 때부터, 지켜보기 상한 안) */
function useWouldDeny(s: FlowSuggestion) {
  const made = s.status.applied?.groups ?? [];
  const now = useNow(60_000);
  const to = Math.floor(now / 3_600_000) * 3_600_000 + 3_600_000 - 1;
  const from = Math.max(
    (s.status.applied?.at ?? s.status.since) * 1000,
    to + 1 - MAX_MONITOR_DAYS * DAY_MS,
  );
  const hits = useHitsOf(
    made.map((g) => g.id),
    from,
    to,
  );
  const lines = made.map((g, i) => ({ group: g, hits: hits[i]?.data }));
  const known = lines.every((l) => l.hits !== undefined);
  const total = lines.reduce((n, l) => n + (l.hits ? wouldDeny(l.hits) : 0), 0);
  return { lines, known, total };
}

function WouldDenyBand({ s }: { s: FlowSuggestion }) {
  const { t } = useTranslation();
  const { lines } = useWouldDeny(s);
  if (lines.length === 0) {
    return null;
  }
  return (
    <div
      role="status"
      className="flex flex-col gap-1 rounded-md bg-info-soft px-3 py-2 text-[13px] text-info-fg"
    >
      <span>{t("flows.applied.band")}</span>
      <ul className="flex flex-col gap-0.5">
        {lines.map(({ group, hits }) => (
          <li key={group.id}>
            <Link
              to={`/security-groups/${encodeURIComponent(group.name)}`}
              className="font-medium underline-offset-4 hover:underline"
            >
              {group.name}
            </Link>{" "}
            {hits === undefined
              ? "…"
              : t("flows.applied.wouldDeny", {
                  count: wouldDeny(hits),
                  counted: hits.counted_nics,
                  total: hits.total_nics,
                })}
          </li>
        ))}
      </ul>
    </div>
  );
}

/** 근거 서랍: 규칙을 만든 위쪽 흐름(상대·VM·서비스·수·처음·마지막) */
function EvidenceDrawer({
  title,
  rows,
  names,
  vmName,
  onClose,
}: {
  title: string;
  rows: Evidence[];
  names: ReturnType<typeof useFlowNames>["names"];
  vmName(id: string): string | undefined;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const columns: Column<Evidence>[] = [
    {
      id: "peer",
      header: t("flows.columns.peer"),
      cell: (e) => {
        const p = peerLabel(e.peer, e.peer_ref, names, t);
        return (
          <span className="flex flex-wrap items-center gap-x-2">
            <span className="max-w-40 truncate" title={p.name}>
              {p.name}
            </span>
            {p.hidden && (
              <span className="text-xs text-muted-foreground">{t("flows.peer.hidden")}</span>
            )}
          </span>
        );
      },
    },
    {
      id: "vm",
      header: t("flows.columns.vm"),
      cell: (e) => vmName(e.vm) ?? e.vm.slice(-8),
    },
    {
      id: "service",
      header: t("flows.columns.service"),
      cell: (e) => serviceName(e.proto, e.port),
    },
    {
      id: "count",
      header: t("flows.columns.count"),
      numeric: true,
      value: (e) => e.count,
      cell: (e) => e.count.toLocaleString(),
    },
    {
      id: "last",
      header: t("flows.columns.last"),
      priority: 2,
      value: (e) => e.last_ms,
      cell: (e) => <Stamp time={new Date(e.last_ms)} />,
    },
  ];
  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent size="lg" className="gap-0 overflow-y-auto">
        <SheetHeader className="pr-12">
          <SheetTitle className="min-w-0 truncate">
            {t("flows.suggestion.evidenceTitle")}
          </SheetTitle>
          <SheetDescription>{title}</SheetDescription>
        </SheetHeader>
        <div className="px-4 pb-6">
          <DataTable
            id="suggestion-evidence"
            label={t("flows.suggestion.evidenceTitle")}
            rows={rows}
            columns={columns}
            rowId={(e) => `${e.vm}|${e.nic}|${e.peer}|${e.proto}|${e.port}`}
            empty={t("flows.suggestion.noEvidence")}
            columnMenu={false}
            expand={false}
          />
        </div>
      </SheetContent>
    </Sheet>
  );
}

/** VM 옮기기 메뉴: 다른 묶음으로·새 묶음 */
function MoveMenu({
  member,
  groups,
  onMove,
  onNew,
}: {
  member: Member;
  groups: string[];
  onMove(to: string): void;
  onNew(): void;
}) {
  const { t } = useTranslation();
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          variant="ghost"
          size="sm"
          aria-label={t("flows.suggestion.moveVm", { name: member.name })}
        >
          {t("flows.suggestion.move")}
          <MoreHorizontal />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        <DropdownMenuLabel>{t("flows.suggestion.moveTo")}</DropdownMenuLabel>
        {groups
          .filter((g) => g !== member.group)
          .map((g) => (
            <DropdownMenuItem key={g} onSelect={() => onMove(g)}>
              {g}
            </DropdownMenuItem>
          ))}
        <DropdownMenuSeparator />
        <DropdownMenuItem onSelect={onNew}>{t("flows.suggestion.moveNew")}</DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

function NewGroupDialog({
  member,
  taken,
  onClose,
  onSubmit,
}: {
  member: Member;
  taken: string[];
  onClose(): void;
  onSubmit(name: string): Promise<void>;
}) {
  const { t } = useTranslation();
  const [name, setName] = useState("");
  const [error, setError] = useState<string>();
  return (
    <FormDialog
      title={t("flows.suggestion.moveNewTitle", { name: member.name })}
      submitLabel={t("flows.suggestion.move")}
      onClose={onClose}
      onSubmit={async () => {
        const v = name.trim();
        if (!/^[a-z0-9][a-z0-9-]{0,40}$/.test(v)) {
          setError("flows.suggestion.groupNameError");
          return false;
        }
        if (taken.includes(v)) {
          setError("flows.suggestion.groupNameTaken");
          return false;
        }
        await onSubmit(v);
      }}
    >
      <Field
        id="new-group"
        label={t("flows.suggestion.groupName")}
        error={error}
        help={t("flows.suggestion.groupNameHelp")}
      >
        {(a11y) => (
          <Input id="new-group" value={name} onChange={(e) => setName(e.target.value)} {...a11y} />
        )}
      </Field>
    </FormDialog>
  );
}

/**
 * 적용(89-7 — 설계 §9.2): 기록만(기본 — 막지 않고 막힐 뻔한 것을 기록)·집행, 지켜보기 일수(기본 14일), 일부 묶음만. 서버는 새 그룹을
 * 만들고 NIC에 건 뒤 지켜보기 관측을 켠다(중간 실패는 되돌림). 리비전이 바뀐 제안은 409.
 */
function ApplyDialog({ s, onClose }: { s: FlowSuggestion; onClose(): void }) {
  const { t } = useTranslation();
  const client = useApi();
  const writes = useSuggestionWrites();
  const groups = s.status.groups ?? [];
  const [mode, setMode] = useState<"audit" | "enforce">("audit");
  const [days, setDays] = useState(String(MONITOR_DAYS));
  const [picked, setPicked] = useState(() => new Set(groups.map((g) => g.name)));
  const [errors, setErrors] = useState<Record<string, string>>({});
  return (
    <FormDialog
      title={t("flows.apply.title", { name: s.name })}
      description={t("flows.apply.description")}
      submitLabel={t(mode === "audit" ? "flows.apply.submitAudit" : "flows.apply.submitEnforce")}
      destructive={mode === "enforce"}
      onClose={onClose}
      onSubmit={async () => {
        const n = Number(days);
        const found: Record<string, string> = {};
        if (days.trim() === "" || !Number.isInteger(n) || n < 0 || n > MAX_MONITOR_DAYS) {
          found.days = "flows.apply.errors.days";
        }
        if (picked.size === 0) {
          found.groups = "flows.apply.errors.groups";
        }
        setErrors(found);
        if (Object.keys(found).length > 0) {
          return false;
        }
        const task: Task = await applySuggestion(
          s,
          {
            mode,
            monitor_days: n,
            ...(picked.size < groups.length && {
              groups: groups.filter((g) => picked.has(g.name)).map((g) => g.name),
            }),
          },
          client,
        );
        // 진행·결과(경고 글 포함)는 Task 알림이, 상태(`applying` → `applied`/`enforced`)는 이 화면이 보인다
        trackTask(task, t("tasks.op.flow-suggestion-apply", { target: s.name }));
        await writes.refresh();
      }}
    >
      <fieldset className="flex flex-col gap-2">
        <legend className="mb-1 text-sm font-medium">{t("flows.apply.mode")}</legend>
        {(["audit", "enforce"] as const).map((m) => (
          <label key={m} className="flex items-start gap-2 text-sm">
            <input
              type="radio"
              name="apply-mode"
              value={m}
              checked={mode === m}
              onChange={() => setMode(m)}
              className="mt-1"
            />
            <span className="flex flex-col">
              {t(`flows.apply.${m}`)}
              <span className="text-xs text-muted-foreground">{t(`flows.apply.${m}Help`)}</span>
            </span>
          </label>
        ))}
      </fieldset>
      <Field
        id="apply-days"
        label={t("flows.apply.days")}
        error={errors.days}
        help={t("flows.apply.daysHelp")}
      >
        {(a11y) => (
          <Input
            id="apply-days"
            type="number"
            min={0}
            max={MAX_MONITOR_DAYS}
            className="w-28"
            value={days}
            onChange={(e) => setDays(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
      {groups.length > 1 && (
        <fieldset className="flex flex-col gap-2">
          <legend className="mb-1 text-sm font-medium">{t("flows.apply.groups")}</legend>
          {groups.map((g) => (
            <div key={g.name} className="flex items-center gap-2">
              <Checkbox
                id={`apply-${g.name}`}
                checked={picked.has(g.name)}
                onCheckedChange={(v) =>
                  setPicked((p) => {
                    const next = new Set(p);
                    if (v === true) next.add(g.name);
                    else next.delete(g.name);
                    return next;
                  })
                }
              />
              <Label htmlFor={`apply-${g.name}`} className="font-mono text-xs">
                {g.security_group}
              </Label>
            </div>
          ))}
          {errors.groups && <p className="text-xs text-destructive">{t(errors.groups)}</p>}
        </fieldset>
      )}
    </FormDialog>
  );
}

/**
 * 집행으로 올리기(89-7 — 설계 §9.3): 기록만 기간의 막힐 뻔한 흐름이 있으면 그 수를 보이고 제안 이름을 입력해야 진행("그래도 집행"),
 * 없으면 확인만. 저절로 올리지 않는다.
 */
function EnforceDialog({
  s,
  open,
  onOpenChange,
}: {
  s: FlowSuggestion;
  open: boolean;
  onOpenChange(open: boolean): void;
}) {
  const { t } = useTranslation();
  const client = useApi();
  const writes = useSuggestionWrites();
  const { known, total } = useWouldDeny(s);
  // 막힐 뻔한 것이 있거나 아직 모르면 이름을 입력해야 진행한다
  const risky = !known || total > 0;
  return (
    <ConfirmDialog
      open={open}
      onOpenChange={onOpenChange}
      title={t("flows.enforce.title", { name: s.name })}
      description={
        risky ? t("flows.enforce.risky", { count: total }) : t("flows.enforce.description")
      }
      confirmLabel={t("flows.enforce.submit")}
      typeToConfirm={risky ? s.name : undefined}
      onConfirm={async () => {
        await enforceSuggestion(s.id, client);
        await writes.refresh();
        toast.success(t("flows.enforce.done", { name: s.name }));
      }}
    />
  );
}
