import { useQuery, useQueryClient } from "@tanstack/react-query";
import { cn } from "cn";
import { SlidersHorizontal } from "lucide-react";
import { type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useSettings } from "@/api/live";
import type { NodeLoadView, PlacementMode, PlacementMove, PlacementPolicy } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { CreateSheet } from "@/components/CreateSheet";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { Field } from "@/components/Field";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { useOpener } from "@/components/RowActions";
import { Section } from "@/components/Section";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { UsageBar } from "@/components/UsageBar";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { errorMessage } from "@/i18n/errors";
import { formatBytes, formatFromNow, formatMib } from "@/lib/format";
import { useNow } from "@/lib/useNow";
import {
  formFromSettings,
  MAX_THRESHOLD,
  MODES,
  moveReasonText,
  pausedText,
  pct,
  PLACEMENT_KEY,
  type PlacementForm,
  placementPatch,
  POLICIES,
  thresholdError,
} from "@/placement/balance";
import { patchSettings, withSettingsError } from "@/settings/save";
import { trackTask } from "@/tasks/tasks";

const REFRESH_MS = 15_000;
const MIB = 1024 * 1024;

/**
 * 최적 배치(계획 85-7 — 틀 T4 상태 화면): 위 상태 타일 한 줄(모드·정책·노드 간 차이와 기준·다음 실행, 멈췄으면 그 까닭) → 노드 부하
 * 표(공용 사용 막대) → 추천(또는 auto가 시작한 옮기기). 설정(모드·정책·기준 — 자주 바꾸지 않는다)은 머리의 "설정" 서랍(admin).
 */
export function PlacementPage() {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const status = useQuery({
    queryKey: PLACEMENT_KEY,
    queryFn: () => call(api.GET("/placement")),
    refetchInterval: REFRESH_MS,
    // 15초마다 다시 읽으므로 리더에 묻지 못한 503(`placement_unavailable`)을 곧바로 보인다.
    retry: false,
  });
  const [applying, setApplying] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);
  const opener = useOpener();
  const now = useNow(30_000);
  const operate = perms.anywhere("vm.migrate");
  const admin = perms.can("write", "settings");
  const reload = () => queryClient.invalidateQueries({ queryKey: PLACEMENT_KEY });
  const s = status.data;
  const settings = formFromSettings(s?.settings);
  // auto는 추천 대신 시작한 옮기기(그 Task)를 보인다.
  const auto = settings.mode === "auto";
  const moves = s?.recommendations ?? [];
  const stamp = (secs: number | null | undefined, future = false) =>
    secs == null ? (
      "—"
    ) : (
      <Stamp
        time={new Date(secs * 1000)}
        hint={future ? formatFromNow(new Date(secs * 1000), now, i18n.language) : undefined}
      />
    );

  async function apply(move: PlacementMove) {
    setApplying(move.id);
    try {
      const task = await call(
        api.POST("/placement/recommendations/{id}/apply", { params: { path: { id: move.id } } }),
      );
      trackTask(task, t("placement.applyOp", { vm: move.vm_name, node: move.to_name }));
    } catch (err) {
      toast.error(errorMessage(t, err));
    } finally {
      setApplying(null);
      await reload();
    }
  }

  const nodeColumns: Column<NodeLoadView>[] = [
    {
      id: "node",
      header: t("common.node"),
      value: (n) => n.name,
      className: "font-medium",
      cell: (n) => n.name,
    },
    {
      id: "cpu",
      header: t("placement.cpu"),
      value: (n) => n.cpu_use_pct ?? -1,
      // CPU 몫의 합이라 100 %를 넘을 수 있다 — 막대는 100 %에서 멈추고 글이 실제 값이다
      cell: (n) =>
        n.cpu_use_pct == null ? (
          "—"
        ) : (
          <UsageBar label={`${n.name} ${t("placement.cpu")}`} value={n.cpu_use_pct} total={1000} />
        ),
    },
    {
      id: "cpu1",
      header: t("placement.cpu1"),
      numeric: true,
      priority: 3,
      value: (n) => n.cpu1_pct ?? -1,
      cell: (n) => pct(n.cpu1_pct),
    },
    {
      id: "cpu5",
      header: t("placement.cpu5"),
      numeric: true,
      priority: 3,
      value: (n) => n.cpu5_pct ?? -1,
      cell: (n) => pct(n.cpu5_pct),
    },
    {
      id: "memUsed",
      header: t("placement.memUsed"),
      group: "memory",
      value: (n) => n.mem_use_pct ?? -1,
      cell: (n) =>
        n.mem_use_pct == null ? (
          "—"
        ) : (
          <UsageBar
            label={`${n.name} ${t("placement.memory")}`}
            value={n.mem_use_pct}
            total={1000}
            text={n.mem_used_mib == null ? "—" : formatBytes(n.mem_used_mib * MIB)}
          />
        ),
    },
    {
      id: "memAllocated",
      header: t("placement.memAllocated"),
      group: "memory",
      // 1024에서는 펼침 줄로(표 안 가로 스크롤 없이)
      priority: 3,
      value: (n) => (n.mem_total_mib > 0 ? n.mem_allocated_mib / n.mem_total_mib : -1),
      cell: (n) => (
        <UsageBar
          label={`${n.name} ${t("placement.memory")}`}
          kind="alloc"
          value={n.mem_allocated_mib}
          total={n.mem_total_mib}
          text={`${formatBytes(n.mem_allocated_mib * MIB)} / ${formatBytes(n.mem_total_mib * MIB)}`}
        />
      ),
    },
    {
      id: "vms",
      header: t("placement.vms"),
      numeric: true,
      value: (n) => n.vms,
      cell: (n) => n.vms,
    },
    {
      id: "age",
      header: t("placement.age"),
      priority: 2,
      value: (n) => n.age_secs ?? Number.MAX_SAFE_INTEGER,
      cell: (n) =>
        n.age_secs != null ? (
          <span className="tabular-nums">{t("placement.ageSecs", { n: n.age_secs })}</span>
        ) : (
          <StatusChip tone="neutral" hint={t("placement.noSummaryHint")}>
            {t("placement.noSummary")}
          </StatusChip>
        ),
    },
  ];

  const moveColumns: Column<PlacementMove>[] = [
    {
      id: "vm",
      header: t("placement.vm"),
      value: (m) => m.vm_name,
      className: "font-medium",
      cell: (m) => m.vm_name,
    },
    {
      id: "from",
      header: t("placement.from"),
      value: (m) => m.from_name,
      cell: (m) => m.from_name,
    },
    { id: "to", header: t("placement.to"), value: (m) => m.to_name, cell: (m) => m.to_name },
    {
      id: "reason",
      header: t("placement.reason"),
      className: "whitespace-normal",
      cell: (m) => (
        <span className="inline-flex flex-wrap items-center gap-x-2 gap-y-1">
          <StatusChip tone="neutral">{t(`placement.reasons.${m.reason}`)}</StatusChip>
          <span className="text-xs text-muted-foreground">{moveReasonText(t, m)}</span>
        </span>
      ),
    },
    {
      id: "cost",
      header: t("placement.cost"),
      numeric: true,
      priority: 2,
      value: (m) => m.cost_mib,
      cell: (m) => formatMib(m.cost_mib),
    },
    auto
      ? {
          id: "task",
          header: t("placement.task"),
          // UUIDv7은 앞부분이 만든 시각이라 한 회차의 Task끼리 같으므로 모두 보인다.
          cell: (m) => (m.task ? <span className="font-mono text-xs">{m.task}</span> : "—"),
        }
      : {
          id: "actions",
          header: t("vms.actions"),
          actions: true,
          cell: (m) =>
            operate && (
              <Button
                variant="outline"
                size="sm"
                aria-label={t("placement.applyNamed", { vm: m.vm_name, node: m.to_name })}
                disabled={applying !== null}
                onClick={() => void apply(m)}
              >
                {t("placement.apply")}
              </Button>
            ),
        },
  ];

  return (
    <div className="flex flex-col gap-5">
      <PageHeader
        nav="/placement"
        intro={t("help.placement.intro")}
        actions={
          admin && (
            <Button
              variant="outline"
              onClick={(e) => opener.from(e.currentTarget, () => setEditing(true))}
            >
              <SlidersHorizontal />
              {t("placement.settingsButton")}
            </Button>
          )
        }
      />
      {!s ? (
        // 리더에 묻지 못하면(503 `placement_unavailable`) 그 문구를 보인다.
        <ListPending error={status.error} />
      ) : (
        <>
          <dl data-placement-tiles className="grid grid-cols-2 gap-3 lg:grid-cols-4">
            <Tile label={t("placement.mode")}>
              <span className="font-medium">{t(`placement.modes.${settings.mode}`)}</span>
            </Tile>
            <Tile label={t("placement.policy")}>
              <span className="font-medium">{t(`placement.policies.${settings.policy}`)}</span>
            </Tile>
            <Tile label={t("placement.imbalance")}>
              <span className="font-medium tabular-nums">
                {s.imbalance ? pct(s.imbalance.total_pct) : "—"}
                <span className="font-normal text-muted-foreground">
                  {" / "}
                  {t("placement.thresholdShort", { n: settings.threshold })}
                </span>
              </span>
              {s.imbalance && (
                <span className="text-xs text-muted-foreground tabular-nums">
                  {t("placement.imbalanceParts", {
                    cpu: pct(s.imbalance.cpu_pct),
                    mem: pct(s.imbalance.mem_pct),
                  })}
                </span>
              )}
            </Tile>
            <Tile label={t("placement.nextRun")}>
              <span className="font-medium">{stamp(s.next_run, true)}</span>
              <span className="text-xs text-muted-foreground">
                {t("placement.lastRun")} {stamp(s.last_run)}
              </span>
            </Tile>
            {s.paused && (
              <Tile label={t("placement.paused")} wide>
                <span className="text-warning-fg">{pausedText(t, s.paused)}</span>
              </Tile>
            )}
          </dl>
          <Section title={t("placement.nodes")}>
            <DataTable
              id="placement-nodes"
              pageSize={10}
              label={t("placement.nodes")}
              rows={s.nodes}
              columns={nodeColumns}
              groups={[{ id: "memory", label: t("placement.memory"), tone: "use" }]}
              rowId={(n) => n.node}
              rowName={(n) => n.name}
              query={status}
              empty={t("placement.noNodes")}
              columnMenu={false}
            />
          </Section>
          <Section title={t(auto ? "placement.applied" : "placement.recommendations")}>
            <DataTable
              id="placement-moves"
              pageSize={10}
              label={t(auto ? "placement.applied" : "placement.recommendations")}
              rows={moves}
              columns={moveColumns}
              rowId={(m) => m.id}
              rowName={(m) => m.vm_name}
              query={status}
              empty={t("placement.empty")}
              columnMenu={false}
            />
          </Section>
        </>
      )}
      {editing && (
        <SettingsSheet
          returnFocus={opener.ref}
          onClose={() => setEditing(false)}
          onSaved={reload}
        />
      )}
    </div>
  );
}

/** 맨 위 상태 타일 하나(이름 작게 + 값) — SDN 상태 화면과 같은 모양 */
function Tile({
  label,
  wide = false,
  children,
}: {
  label: string;
  wide?: boolean;
  children: React.ReactNode;
}) {
  return (
    <Card className={cn("min-w-0 gap-1 px-3.5 py-3", wide && "col-span-2 lg:col-span-4")}>
      <dt className="text-xs text-muted-foreground">{label}</dt>
      <dd className="flex min-w-0 flex-col items-start gap-0.5 text-sm">{children}</dd>
    </Card>
  );
}

/** 균형 조정기 설정 서랍(admin). 연 때의 서버 값에서 고치고, 바뀐 것만 보낸다. 저장하면 상태도 다시 읽는다. */
function SettingsSheet({
  returnFocus,
  onClose,
  onSaved,
}: {
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
  onSaved(): Promise<void>;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const settings = useSettings();
  // 고치기 전에는 서버의 값을 보인다.
  const [edited, setEdited] = useState<PlacementForm | null>(null);
  const [shown, setShown] = useState<string | null>(null);
  const current = formFromSettings(settings.data?.spec.placement);
  const values = edited ?? current;
  const change = (part: Partial<PlacementForm>) => setEdited({ ...values, ...part });
  const patch = placementPatch(values, current);
  const unchanged = Object.keys(patch).length === 0;

  async function save() {
    const invalid = thresholdError(values.threshold);
    setShown(invalid);
    if (invalid || !settings.data) {
      return false;
    }
    const revision = settings.data.revision;
    await withSettingsError(t, () => patchSettings(queryClient, revision, { placement: patch }));
    toast.success(t("placement.saved"));
    await onSaved();
  }

  return (
    <CreateSheet
      title={t("placement.settings")}
      description={t("placement.settingsDescription")}
      submitLabel={t("placement.save")}
      submitDisabled={!settings.data || unchanged}
      dirty={!unchanged}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={save}
    >
      <Field
        id="placement-mode"
        label={t("placement.mode")}
        help={t(`placement.modeHint.${values.mode}`)}
        info="placement.mode"
      >
        {(a11y) => (
          <NativeSelect
            id="placement-mode"
            value={values.mode}
            onChange={(e) => change({ mode: e.target.value as PlacementMode })}
            {...a11y}
          >
            {MODES.map((m) => (
              <NativeSelectOption key={m} value={m}>
                {t(`placement.modes.${m}`)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      <Field
        id="placement-policy"
        label={t("placement.policy")}
        help={t(`placement.policyHint.${values.policy}`)}
        info="placement.policy"
      >
        {(a11y) => (
          <NativeSelect
            id="placement-policy"
            value={values.policy}
            onChange={(e) => change({ policy: e.target.value as PlacementPolicy })}
            {...a11y}
          >
            {POLICIES.map((p) => (
              <NativeSelectOption key={p} value={p}>
                {t(`placement.policies.${p}`)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      <Field
        id="placement-threshold"
        label={t("placement.threshold")}
        error={shown ?? undefined}
        help={t("placement.thresholdHint")}
        info="placement.threshold"
      >
        {(a11y) => (
          <Input
            id="placement-threshold"
            type="number"
            min={1}
            max={MAX_THRESHOLD}
            value={values.threshold}
            onChange={(e) => change({ threshold: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
    </CreateSheet>
  );
}
