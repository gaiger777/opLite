// 스토리지 균형(계획 192): 풀 화면의 "균형" 보기. 위 상태 타일(모드·이동 기준·실행) → 그룹마다 풀의 사용량과 이동 뒤 → 추천 이동과
// 적용. 적용은 볼륨 이동 API 그대로다. 설정은 화면 머리의 "설정" 서랍.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { cn } from "cn";
import { type ReactNode, type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { EmptyState } from "@/components/EmptyState";
import { ListPending } from "@/components/ListPending";
import { Section } from "@/components/Section";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { UsageBar } from "@/components/UsageBar";
import { percentText } from "@/components/UsageMeter";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { errorMessage } from "@/i18n/errors";
import { formatBytes, formatFromNow } from "@/lib/format";
import { useNow } from "@/lib/useNow";
import { pairText } from "@/physical/disks";
import { pct } from "@/placement/balance";
import { stateHint } from "@/stateHints/stateHint";
import {
  BALANCE_KEY,
  balanceForm,
  placeState,
  type StorageMove,
  type StoragePlace,
} from "@/storage/balance/balance";
import { BalanceSettings } from "@/storage/balance/BalanceSettings";
import { trackTask } from "@/tasks/tasks";

const REFRESH_MS = 15_000;
const TONES = { ok: "success", high: "warning", filling: "warning", notReady: "neutral" } as const;

export function BalanceView({
  editing,
  returnFocus,
  onClose,
}: {
  /** 설정 서랍이 열렸다(단추는 화면 머리에 있다) */
  editing: boolean;
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const pools = useList("storage-pool");
  const now = useNow(30_000);
  const [applying, setApplying] = useState<string | null>(null);
  const status = useQuery({
    queryKey: BALANCE_KEY,
    queryFn: () => call(api.GET("/storage-balance")),
    refetchInterval: REFRESH_MS,
    // 15초마다 다시 읽으므로 리더에 묻지 못한 503을 곧바로 보인다.
    retry: false,
  });
  const reload = () => queryClient.invalidateQueries({ queryKey: BALANCE_KEY });
  const s = status.data;

  // 볼륨 이동 API와 같은 권한: 두 풀의 `storage.allocate`
  const allowed = (m: StorageMove) =>
    [m.from_pool, m.to_pool].every((name) => {
      const pool = pools.data?.find((p) => p.name === name);
      return pool && perms.has("storage.allocate", objectTarget("storage-pool", pool));
    });
  const names = (m: StorageMove) => m.disks.map((d) => d.name).join(", ");

  async function apply(m: StorageMove) {
    setApplying(m.disks[0]!.volume);
    try {
      for (const d of m.disks.filter((d) => !d.task)) {
        const task = await call(
          api.POST("/volumes/{key}/move", {
            params: { path: { key: d.volume } },
            body: { pool: m.to_pool },
          }),
        );
        trackTask(task, t("tasks.op.volume-move", { target: d.name, pool: m.to_pool }));
      }
    } catch (err) {
      toast.error(errorMessage(t, err));
    } finally {
      setApplying(null);
      await reload();
    }
  }

  const placeColumns: Column<StoragePlace>[] = [
    {
      id: "pool",
      header: t("storageBalance.pool"),
      value: (p) => p.pool_name,
      className: "font-medium",
      cell: (p) => p.pool_name,
    },
    {
      id: "node",
      header: t("storageBalance.node"),
      value: (p) => p.node ?? "",
      cell: (p) => p.node ?? t("storageBalance.allNodes"),
    },
    {
      id: "usage",
      header: t("storageBalance.usage"),
      value: (p) => (p.total_bytes > 0 ? p.used_bytes / p.total_bytes : -1),
      cell: (p) =>
        p.ready ? (
          <UsageBar
            label={p.node ? `${p.pool_name} ${p.node}` : p.pool_name}
            value={p.used_bytes}
            total={p.total_bytes}
            text={pairText(p.used_bytes, p.total_bytes)}
          />
        ) : (
          "—"
        ),
    },
    {
      id: "after",
      header: t("storageBalance.after"),
      numeric: true,
      value: (p) => (p.total_bytes > 0 ? p.after_bytes / p.total_bytes : -1),
      cell: (p) =>
        p.after_bytes === p.used_bytes ? "—" : percentText(p.after_bytes, p.total_bytes),
    },
    {
      id: "fullIn",
      header: t("storageBalance.fullIn"),
      numeric: true,
      priority: 2,
      value: (p) => p.full_in_days ?? Number.MAX_SAFE_INTEGER,
      cell: (p) =>
        p.full_in_days == null
          ? "—"
          : p.full_in_days === 0
            ? t("storageBalance.underDay")
            : t("storageBalance.days", { count: p.full_in_days }),
    },
    {
      id: "state",
      header: t("storageBalance.state"),
      className: "whitespace-normal",
      value: placeState,
      cell: (p) => <PlaceState place={p} />,
    },
  ];

  const moveColumns: Column<StorageMove>[] = [
    {
      id: "disks",
      header: t("storageBalance.disks"),
      value: names,
      className: "font-medium",
      cell: (m) => (
        <span className="inline-flex flex-wrap items-center gap-x-2 gap-y-1">
          {names(m)}
          {m.splits_vm && (
            <StatusChip tone="warning" hint={t("storageBalance.splitsHint")}>
              {t("storageBalance.splits")}
            </StatusChip>
          )}
          {m.declared && (
            <StatusChip tone="warning" hint={t("storageBalance.declaredHint")}>
              {t("storageBalance.declared")}
            </StatusChip>
          )}
        </span>
      ),
    },
    {
      id: "vm",
      header: t("storageBalance.vm"),
      priority: 2,
      value: (m) => m.vm_name ?? "",
      cell: (m) => (
        <span className="inline-flex items-center gap-2">
          {m.vm_name ?? "—"}
          {m.live && <StatusChip tone="info">{t("storageBalance.live")}</StatusChip>}
        </span>
      ),
    },
    {
      id: "size",
      header: t("storageBalance.size"),
      numeric: true,
      value: (m) => m.disks.reduce((sum, d) => sum + d.bytes, 0),
      cell: (m) => formatBytes(m.disks.reduce((sum, d) => sum + d.bytes, 0)),
    },
    {
      id: "from",
      header: t("storageBalance.from"),
      value: (m) => m.from_pool,
      cell: (m) => <Change pool={m.from_pool} before={m.from_before} after={m.from_after} />,
    },
    {
      id: "to",
      header: t("storageBalance.to"),
      value: (m) => m.to_pool,
      cell: (m) => <Change pool={m.to_pool} before={m.to_before} after={m.to_after} />,
    },
    {
      id: "actions",
      header: t("vms.actions"),
      actions: true,
      cell: (m) =>
        m.disks.every((d) => d.task) ? (
          <StatusChip tone="info">{t("storageBalance.moving")}</StatusChip>
        ) : (
          allowed(m) && (
            <Button
              variant="outline"
              size="sm"
              aria-label={t("storageBalance.applyNamed", { disks: names(m), pool: m.to_pool })}
              disabled={applying !== null}
              onClick={() => void apply(m)}
            >
              {t("storageBalance.apply")}
            </Button>
          )
        ),
    },
  ];

  const sheet = editing && (
    <BalanceSettings returnFocus={returnFocus} onClose={onClose} onSaved={reload} />
  );
  if (!s) {
    return (
      <>
        <ListPending error={status.error} />
        {sheet}
      </>
    );
  }
  const form = balanceForm(s.settings);
  const stamp = (secs: number | undefined, future = false) =>
    secs == null ? (
      "—"
    ) : (
      <Stamp
        time={new Date(secs * 1000)}
        hint={future ? formatFromNow(new Date(secs * 1000), now, i18n.language) : undefined}
      />
    );
  return (
    <>
      {form.groups.length === 0 ? (
        <EmptyState title={t("storageBalance.empty")} description={t("storageBalance.emptyHint")} />
      ) : (
        <div className="flex flex-col gap-5">
          <dl className="grid grid-cols-2 gap-3 lg:grid-cols-4">
            <Tile label={t("storageBalance.mode")}>{t(`storageBalance.modes.${form.mode}`)}</Tile>
            <Tile label={t("storageBalance.criteria")}>
              <span>{t("storageBalance.criteriaUsage", { threshold: form.threshold })}</span>
              {form.days !== "0" && (
                <span>{t("storageBalance.criteriaDays", { days: form.days })}</span>
              )}
            </Tile>
            <Tile label={t("storageBalance.lastRun")}>{stamp(s.last_run)}</Tile>
            <Tile label={t("storageBalance.nextRun")}>{stamp(s.next_run, true)}</Tile>
            {s.paused && (
              <Tile label={t("storageBalance.paused")} wide>
                <span className="text-warning-fg">
                  {t(`storageBalance.pausedReasons.${s.paused.code}`, { node: s.paused.node })}
                </span>
              </Tile>
            )}
          </dl>
          {s.last_run != null && form.days !== "0" && !s.forecast && (
            <p className="text-sm text-muted-foreground">{t("storageBalance.noForecast")}</p>
          )}
          {s.groups.map((g) => {
            const title = t("storageBalance.group", { name: g.name });
            return (
              <Section key={g.name} title={title}>
                <DataTable
                  id={`storage-balance-${g.name}`}
                  pageSize={10}
                  label={title}
                  rows={g.places}
                  columns={placeColumns}
                  rowId={(p) => `${p.pool}/${p.node ?? ""}`}
                  rowName={(p) => p.pool_name}
                  query={status}
                  empty={t("pools.empty")}
                  columnMenu={false}
                />
              </Section>
            );
          })}
          <Section
            title={t("storageBalance.moves")}
            description={
              s.hidden_moves ? t("storageBalance.hidden", { count: s.hidden_moves }) : undefined
            }
          >
            <DataTable
              id="storage-balance-moves"
              pageSize={10}
              label={t("storageBalance.moves")}
              rows={s.moves}
              columns={moveColumns}
              rowId={(m) => m.disks[0]!.volume}
              rowName={names}
              query={status}
              empty={t("storageBalance.noMoves")}
              columnMenu={false}
            />
          </Section>
        </div>
      )}
      {sheet}
    </>
  );
}

function Tile({ label, wide, children }: { label: string; wide?: boolean; children: ReactNode }) {
  return (
    <Card className={cn("min-w-0 gap-1 px-3.5 py-3", wide && "col-span-2 lg:col-span-4")}>
      <dt className="text-xs text-muted-foreground">{label}</dt>
      <dd className="flex min-w-0 flex-col items-start gap-0.5 text-sm font-medium">{children}</dd>
    </Card>
  );
}

/** 풀 이름과 이 이동 앞뒤의 사용률 */
function Change({ pool, before, after }: { pool: string; before: number; after: number }) {
  return (
    <span className="flex flex-col">
      <span>{pool}</span>
      <span className="text-xs text-muted-foreground tabular-nums">
        {pct(before)} → {pct(after)}
      </span>
    </span>
  );
}

/** 상태 칩과, 다 비우지 못하면 모자란 크기와 까닭 */
function PlaceState({ place }: { place: StoragePlace }) {
  const { t } = useTranslation();
  const state = placeState(place);
  const blocked = place.blocked ?? [];
  const count = blocked.reduce((sum, b) => sum + b.count, 0);
  const lines = !place.short_bytes
    ? []
    : [
        t("storageBalance.short", { size: formatBytes(place.short_bytes) }),
        ...(place.no_room ? [t("storageBalance.noRoom")] : []),
        ...(count > 0
          ? [
              `${t("storageBalance.blocked", {
                count,
                size: formatBytes(blocked.reduce((sum, b) => sum + b.bytes, 0)),
              })}: ${blocked
                .map((b) => `${t(`storageBalance.blocks.${b.reason}`)} ${b.count}`)
                .join(", ")}`,
            ]
          : []),
      ];
  return (
    <span className="flex flex-col items-start gap-1">
      <StatusChip
        tone={TONES[state]}
        hint={
          state !== "ok" &&
          stateHint(state === "notReady" ? "pool.balanceNotReady" : `pool.${state}`)
        }
      >
        {t(`storageBalance.states.${state}`)}
      </StatusChip>
      {lines.map((line) => (
        <span key={line} className="text-xs text-muted-foreground">
          {line}
        </span>
      ))}
    </span>
  );
}
