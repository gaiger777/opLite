// 노드 상세의 "하드웨어" 탭(계획 82-6 §7.6, 늦게 읽는 조각): 위에 전체 단계 칩과 원천 줄, 아래 부품 묶음 카드(전원·팬·온도·전압·
// 메모리·디스크·RAID·그 밖 — 줄마다 이름·단계·지금 값·이유, "이 부품 경보 만들기"), PSU 이중화 띠, 메모리 ECC 수, 디스크 SMART 요약,
// 최근 하드웨어 이벤트. 지금 값은 `GET /nodes/{key}/hardware`를 10초마다(탭이 열려 있고 문서가 보일 때만 — 탭을 닫으면 이 조각이
// 사라져 멈춘다). 머리 오른쪽 "BMC 설정"(admin). 기능 `hardware-health`를 모르는 노드가 있으면 안내만 보인다.
import { useQuery } from "@tanstack/react-query";
import { cn } from "cn";
import { BellPlus, Check, Gauge, Power, Settings2, X } from "lucide-react";
import { lazy, Suspense, useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Node } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { ListPending } from "@/components/ListPending";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { clusterHas, DPM_FEATURE, POWER_FEATURE } from "@/energy/model";
import { loadEnergyStrings, useEnergyStrings } from "@/energy/strings";
import { BmcDialog } from "@/hardware/BmcDialog";
import {
  type Group,
  groupRows,
  hardwareOldNodes,
  type HwEvent,
  type HwHealth,
  type HwInfo,
  type HwRow,
  type HwStatus,
  isIgnored,
  pollInterval,
  psuState,
  RANK,
  readingText,
  ruleLink,
  SOURCE_ORDER,
  type SourceKind,
  TONE,
} from "@/hardware/model";
import { formatRelative, formatTime } from "@/lib/format";
import { type HintKey, stateHint } from "@/stateHints/stateHint";

const PART_HINT: Record<Exclude<HwHealth, "ok">, HintKey> = {
  unknown: "hardware.partUnknown",
  warning: "hardware.partWarning",
  critical: "hardware.partCritical",
};

// 전력 원천·전원 관리 대화상자(계획 93-7)는 열 때 받는다(문구와 함께)
const PowerMeterDialog = lazy(() =>
  Promise.all([import("@/nodes/PowerMeterDialog"), loadEnergyStrings()]).then(([m]) => ({
    default: m.PowerMeterDialog,
  })),
);
const NodePowerDialog = lazy(() =>
  Promise.all([import("@/nodes/NodePowerDialog"), loadEnergyStrings()]).then(([m]) => ({
    default: m.NodePowerDialog,
  })),
);

export const hardwareKey = (node: string) => ["node-hardware", node] as const;

/** 지금 값과 요약(`GET /nodes/{key}/hardware`) — 10초마다, 문서가 숨으면 멈춘다. */
export function useNodeHardware(node: string, enabled: boolean) {
  const api = useApi();
  return useQuery({
    queryKey: hardwareKey(node),
    queryFn: async () =>
      (await call(
        api.GET("/nodes/{key}/hardware", { params: { path: { key: node } } }),
      )) as unknown as HwInfo,
    refetchInterval: pollInterval,
    refetchIntervalInBackground: false,
    enabled,
  });
}

/** 전력 단추 이름: 문구(`energy.*`)는 단추가 보일 때 받는다 */
function PowerLabel({ kind }: { kind: "meter" | "power" }) {
  const { t } = useTranslation();
  const ready = useEnergyStrings();
  return ready ? <>{t(kind === "meter" ? "energy.meter.open" : "energy.dialog.open")}</> : null;
}

/** 1초마다 바뀌는 지금 시각(원천 줄의 "12초 전") */
function useNow(): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  return now;
}

export function HardwareTab({ node }: { node: Node }) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const nodes = useList("node");
  const old = nodes.data ? hardwareOldNodes(nodes.data) : [];
  const witness = !!node.spec.witness;
  const ready = !!nodes.data && old.length === 0 && !witness;
  const info = useNodeHardware(node.id, ready && perms.has("cluster.read"));
  const [bmc, setBmc] = useState(false);
  const bmcButton = useRef<HTMLButtonElement>(null);
  const admin = perms.has("cluster.admin");
  // 전력(계획 93-7): 모든 노드가 `power-metrics`·`dpm`을 알 때만 단추가 있다
  const [dialog, setDialog] = useState<"meter" | "power" | null>(null);
  const meterButton = useRef<HTMLButtonElement>(null);
  const powerButton = useRef<HTMLButtonElement>(null);
  const meterOk = admin && ready && clusterHas(nodes.data, POWER_FEATURE);
  const powerOk = admin && ready && clusterHas(nodes.data, DPM_FEATURE);
  return (
    <section aria-labelledby="node-hardware" className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 id="node-hardware" className="font-medium">
          {t("hardwareUi.title")}
        </h2>
        <div className="flex flex-wrap items-center gap-2">
          {meterOk && (
            <Button
              ref={meterButton}
              variant="outline"
              size="sm"
              onClick={() => setDialog("meter")}
            >
              <Gauge />
              <PowerLabel kind="meter" />
            </Button>
          )}
          {powerOk && (
            <Button
              ref={powerButton}
              variant="outline"
              size="sm"
              onClick={() => setDialog("power")}
            >
              <Power />
              <PowerLabel kind="power" />
            </Button>
          )}
          {admin && ready && (
            <Button ref={bmcButton} variant="outline" size="sm" onClick={() => setBmc(true)}>
              <Settings2 />
              {t("hardwareUi.bmc.open")}
            </Button>
          )}
        </div>
      </div>
      {witness ? (
        <p className="text-sm text-muted-foreground">{t("hardwareUi.witness")}</p>
      ) : old.length > 0 ? (
        <p
          role="status"
          className="rounded-md border border-warning bg-warning-soft px-3 py-2 text-sm"
        >
          {t("hardwareUi.upgrading", { nodes: old.join(", ") })}
        </p>
      ) : !info.data ? (
        <ListPending error={info.error ?? nodes.error} />
      ) : (
        <HardwareBody node={node} info={info.data} />
      )}
      {bmc && <BmcDialog node={node} onClose={() => setBmc(false)} returnFocus={bmcButton} />}
      <Suspense fallback={null}>
        {dialog === "meter" && (
          <PowerMeterDialog node={node} onClose={() => setDialog(null)} returnFocus={meterButton} />
        )}
        {dialog === "power" && (
          <NodePowerDialog node={node} onClose={() => setDialog(null)} returnFocus={powerButton} />
        )}
      </Suspense>
    </section>
  );
}

/** 부품의 가장 나쁜 단계(요약이 아직 없을 때 지금 값으로 셈) */
function worst(rows: readonly HwRow[]): HwHealth {
  let w: HwHealth = rows.length > 0 ? "ok" : "unknown";
  for (const r of rows) if (!isIgnored(r) && RANK[r.health] > RANK[w]) w = r.health;
  return w;
}

function HardwareBody({ node, info }: { node: Node; info: HwInfo }) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const hw = info.hardware;
  const groups = groupRows(info);
  const rows = groups.flatMap(([, r]) => r);
  const alertable = perms.can("write", "alert-rule");
  if (!hw && !info.live) {
    return (
      <p className="text-sm text-muted-foreground">
        {t(info.live_missing === "unsupported" ? "hardwareUi.unsupported" : "hardwareUi.noData")}
      </p>
    );
  }
  const overall = hw?.overall ?? worst(rows);
  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-col gap-2 rounded-xl border bg-card px-4 py-3">
        <p className="flex flex-wrap items-center gap-2 text-sm">
          <span className="text-muted-foreground">{t("hardwareUi.overall")}</span>
          <StatusChip
            tone={TONE[overall]}
            className="h-6 px-2.5 text-sm"
            hint={overall === "unknown" && stateHint("hardware.unknown")}
          >
            {t(`hardware.health.${overall}`)}
          </StatusChip>
        </p>
        <Sources info={info} />
        {hw?.bmc && !hw.bmc.reachable && (
          <p className="text-sm text-danger-fg">
            {t("hardwareUi.bmcDown")}
            {hw.bmc.error ? ` — ${hw.bmc.error}` : ""}
          </p>
        )}
      </div>
      {info.live_missing && (
        <p role="status" className="text-sm text-muted-foreground">
          {t(`hardwareUi.liveMissing.${info.live_missing}`)}
        </p>
      )}
      {hw?.truncated && (
        <p role="status" className="text-sm text-muted-foreground">
          {t("hardwareUi.truncated")}
        </p>
      )}
      {groups.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("hardwareUi.empty")}</p>
      ) : (
        <div className="grid grid-cols-1 items-start gap-4 lg:grid-cols-2">
          {groups.map(([group, list]) => (
            <GroupCard
              key={group}
              group={group}
              rows={list}
              hw={hw}
              node={node.name}
              alertable={alertable}
            />
          ))}
        </div>
      )}
      {info.live && <Events events={info.live.events ?? []} />}
    </div>
  );
}

/** 원천 줄: "hwmon ✓ · EDAC ✓ · SMART ✓ · BMC Redfish ✓ 12초 전 · IPMI 없음" */
function Sources({ info }: { info: HwInfo }) {
  const { t, i18n } = useTranslation();
  const now = useNow();
  const live = new Map((info.live?.sources ?? []).map((s) => [s.kind, s]));
  const list = info.live?.sources ?? info.hardware?.sources ?? [];
  const bmcKind = info.hardware?.bmc?.kind;
  const sorted = [...list].sort(
    (a, b) => SOURCE_ORDER.indexOf(a.kind) - SOURCE_ORDER.indexOf(b.kind),
  );
  if (sorted.length === 0) return null;
  const label = (kind: SourceKind) =>
    kind === "redfish" || (kind === "ipmi" && bmcKind === "ipmi")
      ? t("hardwareUi.bmcSource", { kind: t(`hardwareUi.source.${kind}`) })
      : t(`hardwareUi.source.${kind}`);
  return (
    <ul aria-label={t("hardwareUi.sources")} className="flex flex-wrap gap-x-2 gap-y-1 text-sm">
      {sorted.map((s, i) => {
        const at = live.get(s.kind)?.read_at;
        const bmcSource = s.kind === "redfish" || (s.kind === "ipmi" && bmcKind === "ipmi");
        return (
          <li key={s.kind} className="inline-flex items-center gap-1 whitespace-nowrap">
            <span className={s.state === "unavailable" ? "text-muted-foreground" : undefined}>
              {label(s.kind)}
            </span>
            {s.state === "ok" ? (
              <Check
                aria-label={t("hardwareUi.sourceState.ok")}
                className="size-3.5 text-success"
              />
            ) : s.state === "error" ? (
              <span className="inline-flex items-center text-danger-fg" title={s.error}>
                <X aria-label={t("hardwareUi.sourceState.error")} className="size-3.5" />
                {s.error && <span className="sr-only">{s.error}</span>}
              </span>
            ) : (
              <span className="text-muted-foreground">
                {t("hardwareUi.sourceState.unavailable")}
              </span>
            )}
            {bmcSource && at !== undefined && (
              <span className="text-xs text-muted-foreground">
                {formatRelative(new Date(at * 1000), now, i18n.language)}
              </span>
            )}
            {/* 나눔 점은 줄 끝에 — 줄이 꺾여도 새 줄이 "·"로 시작하지 않게 */}
            {i < sorted.length - 1 && (
              <span aria-hidden className="pl-0.5 text-muted-foreground">
                ·
              </span>
            )}
          </li>
        );
      })}
    </ul>
  );
}

/** 디스크 줄의 SMART 요약("마모 12% · 재할당 0 · 대기 섹터 0 · 38°C · SMART 통과") */
function smartText(t: (k: string, o?: Record<string, unknown>) => string, row: HwRow): string {
  const s = row.smart;
  const parts: string[] = [];
  const wear = s?.wear_percent ?? (row as { wear_percent?: number }).wear_percent;
  if (wear !== undefined) parts.push(t("hardwareUi.smart.wear", { pct: wear }));
  if (s?.reallocated !== undefined)
    parts.push(t("hardwareUi.smart.reallocated", { n: s.reallocated }));
  if (s?.pending !== undefined) parts.push(t("hardwareUi.smart.pending", { n: s.pending }));
  if (s?.temperature_c !== undefined)
    parts.push(t("hardwareUi.smart.temp", { c: Math.round(s.temperature_c) }));
  if (s?.passed !== undefined)
    parts.push(t(s.passed ? "hardwareUi.smart.passed" : "hardwareUi.smart.failed"));
  return parts.join(" · ");
}

function GroupCard({
  group,
  rows,
  hw,
  node,
  alertable,
}: {
  group: Group;
  rows: HwRow[];
  hw: HwStatus | undefined;
  node: string;
  alertable: boolean;
}) {
  const { t } = useTranslation();
  const id = useId();
  const psu = group === "psu" ? psuState(rows, hw?.psu_redundancy) : null;
  const memory = group === "memory" ? hw?.memory : undefined;
  return (
    <section
      aria-labelledby={id}
      data-group={group}
      className="flex min-w-0 flex-col overflow-hidden rounded-xl border bg-card"
    >
      <div className="flex items-center justify-between gap-2 border-b px-4 py-2.5">
        <h3 id={id} className="text-sm font-semibold">
          {t(`hardwareUi.group.${group}`)}
        </h3>
        <span className="text-xs text-muted-foreground">
          {t("hardwareUi.count", { count: rows.length })}
        </span>
      </div>
      {psu && psu.total > 0 && (
        <p
          data-psu-band
          className={cn(
            "flex flex-wrap items-center gap-x-2 border-b px-4 py-2 text-sm font-medium",
            psu.lost ? "bg-danger-soft text-danger-fg" : "bg-success-soft text-success-fg",
          )}
        >
          <span>{t("hardwareUi.psu", { total: psu.total, ok: psu.ok })}</span>
          <span aria-hidden>·</span>
          <span>{t(psu.lost ? "hardwareUi.redundancyLost" : "hardwareUi.redundancyOk")}</span>
        </p>
      )}
      {memory && (
        <p
          data-ecc
          className={cn(
            "border-b px-4 py-2 text-sm",
            memory.uncorrected_total > 0
              ? "bg-danger-soft text-danger-fg"
              : memory.corrected_1h > 0
                ? "bg-warning-soft text-warning-fg"
                : "text-muted-foreground",
          )}
        >
          {t("hardwareUi.ecc", {
            hour: memory.corrected_1h,
            uncorrected: memory.uncorrected_total,
          })}
        </p>
      )}
      <ul className="flex flex-col divide-y">
        {rows.map((row) => (
          <PartRow key={`${row.kind}/${row.id}`} row={row} node={node} alertable={alertable} />
        ))}
      </ul>
    </section>
  );
}

function PartRow({ row, node, alertable }: { row: HwRow; node: string; alertable: boolean }) {
  const { t } = useTranslation();
  const ignored = isIgnored(row);
  const value = readingText(row);
  const smart = row.kind === "disk" ? smartText(t, row) : "";
  // 서버의 마모·SMART 판정 이유("wear 93 %"·"SMART overall-health FAILED")는 SMART 요약과 같으므로 요약이 있으면 뺀다.
  const reason =
    ignored || (smart && /^(wear\b|SMART overall)/.test(row.reason ?? ""))
      ? ""
      : (row.reason ?? "");
  const note = [reason, smart].filter(Boolean).join(" · ");
  return (
    <li
      data-part={row.id}
      data-ignored={ignored || undefined}
      className={cn(
        "flex flex-wrap items-center gap-x-3 gap-y-0.5 px-4 py-2",
        ignored && "opacity-60",
      )}
    >
      <span className="min-w-0 flex-1 truncate text-sm font-medium" title={row.id}>
        {row.id}
      </span>
      {ignored ? (
        <StatusChip tone="neutral" hint={stateHint("hardware.ignored")}>
          {t("hardwareUi.ignored")}
        </StatusChip>
      ) : (
        <StatusChip
          tone={TONE[row.health]}
          hint={row.health !== "ok" && stateHint(PART_HINT[row.health])}
        >
          {t(`hardware.health.${row.health}`)}
        </StatusChip>
      )}
      <span className="min-w-[4.5rem] text-right text-sm tabular-nums">{value || "—"}</span>
      {alertable && (
        <Button asChild variant="ghost" size="icon-sm" className="-my-1 -mr-2">
          <Link
            to={ruleLink(node, row)}
            aria-label={t("hardwareUi.alertFor", { id: row.id })}
            title={t("hardwareUi.alert")}
          >
            <BellPlus />
          </Link>
        </Button>
      )}
      {note && <p className="basis-full text-xs text-muted-foreground">{note}</p>}
    </li>
  );
}

function Events({ events }: { events: HwEvent[] }) {
  const { t, i18n } = useTranslation();
  return (
    <section aria-labelledby="hw-events" className="flex flex-col gap-2">
      <h3 id="hw-events" className="text-sm font-semibold">
        {t("hardwareUi.events")}
      </h3>
      {events.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("hardwareUi.noEvents")}</p>
      ) : (
        <ul className="flex flex-col divide-y rounded-xl border bg-card">
          {events.map((e, i) => (
            <li key={i} className="flex flex-wrap items-center gap-x-3 gap-y-1 px-4 py-2 text-sm">
              <time
                dateTime={new Date(e.at * 1000).toISOString()}
                className="text-xs text-muted-foreground tabular-nums"
              >
                {formatTime(new Date(e.at * 1000), i18n.language)}
              </time>
              <StatusChip tone={TONE[e.level]}>{t(`hardware.health.${e.level}`)}</StatusChip>
              <span className="text-xs text-muted-foreground">
                {t(`hardwareUi.source.${e.source}`)}
              </span>
              <span className="basis-full break-words sm:basis-auto sm:flex-1">{e.text}</span>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
