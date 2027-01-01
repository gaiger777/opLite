import { useQueryClient } from "@tanstack/react-query";
import { Fragment, lazy, Suspense, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { CephStatusView as Status, CephView } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import {
  CEPH_KEY,
  healthTone,
  isManagedPool,
  NEARFULL,
  nodeLoss,
  osdHosts,
  pgSummary,
  recoveryProgress,
  useCephStatus,
  type HealthTone,
  type NodeLoss,
} from "@/ceph/ceph";
import { DaemonActions, OsdActions } from "@/ceph/lifecycle";
import { ClientKey } from "@/ceph/clientKey";
import { CrushSection } from "@/ceph/crush";
import { FsSection } from "@/ceph/fs";
import { PoolActions } from "@/ceph/poolPolicy";
import { ListPending } from "@/components/ListPending";
import { useRows } from "@/components/Pager";
import { UsageMeter } from "@/components/UsageMeter";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { errorMessage } from "@/i18n/errors";
import { formatBytes, formatTime } from "@/lib/format";
import { cn } from "@/lib/utils";
import { CEPH_FS, clusterHas } from "@/storage/san";
import { trackTask } from "@/tasks/tasks";

/** 휴대폰 폭에서 가로로 넘치는 표의 스크롤 상자를 키보드로 닿게(axe `scrollable-region-focusable`) — 이름은 표 제목 */
const scrollRegion = (labelledBy: string) =>
  ({ tabIndex: 0, role: "region", "aria-labelledby": labelledBy }) as const;

const TONE_BADGE = {
  ok: "default",
  warn: "secondary",
  err: "destructive",
  unknown: "outline",
} as const satisfies Record<HealthTone, string>;

const S3Section = lazy(() =>
  Promise.all([
    import("@/buckets/S3Section"),
    import("@/buckets/strings").then((s) => s.loadBucketStrings()),
  ]).then(([m]) => ({ default: m.S3Section })),
);
const cards = () => import("@/ceph/create/load").then((m) => m.loadCephCards());
const MonCard = lazy(() => cards().then((m) => ({ default: m.MonCard })));
const OsdCard = lazy(() => cards().then((m) => ({ default: m.OsdCard })));
const PoolCard = lazy(() => cards().then((m) => ({ default: m.PoolCard })));
const FsCard = lazy(() => cards().then((m) => ({ default: m.FsCard })));
const ClientsCard = lazy(() => cards().then((m) => ({ default: m.ClientsCard })));

/** 동작 단추에 붙은 빠른 카드(만들기 개편 CX-11 — 카드 조각과 문구는 처음 열 때 받는다) */
function CardButton({
  label,
  disabled,
  wide = false,
  children,
}: {
  label: string;
  disabled: boolean;
  wide?: boolean;
  children(close: () => void): ReactNode;
}) {
  const [open, setOpen] = useState(false);
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <Button variant="outline" disabled={disabled}>
          {label}
        </Button>
      </PopoverTrigger>
      <PopoverContent
        align="start"
        aria-label={label}
        className={cn(
          "max-h-[min(36rem,var(--radix-popover-content-available-height))] overflow-y-auto p-3",
          wide ? "w-[min(40rem,calc(100vw-2rem))]" : "w-[min(26rem,calc(100vw-2rem))]",
        )}
      >
        <Suspense fallback={null}>{children(() => setOpen(false))}</Suspense>
      </PopoverContent>
    </Popover>
  );
}

/** 관리 Ceph의 상태: 설정, health, mon·mgr, 호스트별 OSD, PG, 사용량, 풀, admin 동작 */
export function CephStatusView({ ceph }: { ceph: CephView }) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const nodes = useList("node");
  const status = useCephStatus(ceph.mons.length > 0);
  const admin = perms.can("write", "ceph");
  const ready = ceph.phase === "ready";
  const nodeName = (id: string) => nodes.data?.find((n) => n.id === id)?.name ?? id;
  const report = status.data;
  const tasks = useList("task");
  const pools = useList("storage-pool");
  // 파일 시스템을 다 만들었으면 그 풀이 등록되어 있다(하나만 만들 수 있다).
  const fsPool = pools.data?.find(
    (p) => p.spec.backend.kind === "cephfs" && isManagedPool(p, ceph),
  );
  const cephfs = clusterHas(nodes.data, CEPH_FS);
  // mon이 서기 전에 부트스트랩 노드가 꺼졌거나 빠졌으면 다른 노드로 옮겨 다시 할 수 있다(그 노드의 Task는 버려진다).
  const initNode = nodes.data?.find((n) => n.id === ceph.init_node);
  const initOffline =
    !ready &&
    ceph.mons.length === 0 &&
    nodes.data !== undefined &&
    (initNode === undefined || !initNode.status.online);
  const busy = ceph.tasks.some(
    (id) => !(initOffline && tasks.data?.find((x) => x.id === id)?.spec.node === ceph.init_node),
  );
  const movable = (nodes.data ?? []).filter((n) => !n.spec.witness && n.status.online);
  const [moveTo, setMoveTo] = useState("");
  const retryNode = initOffline
    ? (movable.find((n) => n.id === moveTo) ?? movable[0])?.id
    : ceph.init_node;

  async function retry() {
    const node = retryNode;
    if (!node) {
      return;
    }
    try {
      const task = await call(api.POST("/ceph", { body: { node } }));
      trackTask(task, t("tasks.op.ceph-init", { node: nodeName(node) }));
    } catch (err) {
      toast.error(errorMessage(t, err));
    } finally {
      await queryClient.invalidateQueries({ queryKey: CEPH_KEY });
    }
  }

  return (
    <div className="flex flex-col gap-6">
      <dl className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3">
        <Item label={t("ceph.phase")}>{t(`ceph.phases.${ceph.phase}`)}</Item>
        <Item label={t("ceph.release")}>{ceph.release ?? "—"}</Item>
        <Item label={t("ceph.fsid")}>
          <span className="font-mono text-xs">{ceph.fsid}</span>
        </Item>
        <Item label={t("ceph.publicNetwork")}>{ceph.public_network}</Item>
        <Item label={t("ceph.clusterNetwork")}>{ceph.cluster_network ?? "—"}</Item>
        <Item label={t("ceph.managedConf")}>
          <span className="font-mono text-xs">{ceph.managed_conf}</span>
        </Item>
        {/* 노드가 RBD 풀에 붙는 이름(계획 131-3) */}
        <Item label={t("ceph.key.title")}>
          <ClientKey ceph={ceph} admin={admin && ready} />
        </Item>
        {/* 유지보수라 Orbivisor가 noout을 건 노드(계획 130-3) */}
        {(ceph.noout ?? []).length > 0 && (
          <Item label={t("ceph.noout")}>
            {(ceph.noout ?? []).map((n) => nodeName(n.node)).join(", ")}
          </Item>
        )}
      </dl>
      {!ready && (
        <div role="alert" className="flex flex-col gap-2 rounded-md border p-3 text-sm">
          <p>
            {busy
              ? t("ceph.settingUp", { node: nodeName(ceph.init_node ?? "") })
              : t("ceph.notReady")}
          </p>
          {ceph.last_error && <p className="text-destructive">{ceph.last_error}</p>}
          {admin && !busy && ceph.init_node && (
            <div className="flex flex-wrap items-center gap-2">
              {initOffline && (
                <>
                  <label htmlFor="ceph-retry-node">
                    {t("ceph.retryElsewhere", { node: nodeName(ceph.init_node) })}
                  </label>
                  <NativeSelect
                    id="ceph-retry-node"
                    value={retryNode ?? ""}
                    onChange={(e) => setMoveTo(e.target.value)}
                  >
                    {movable.map((n) => (
                      <NativeSelectOption key={n.id} value={n.id}>
                        {n.name}
                      </NativeSelectOption>
                    ))}
                  </NativeSelect>
                </>
              )}
              <Button variant="outline" disabled={!retryNode} onClick={() => void retry()}>
                {t("ceph.retry")}
              </Button>
            </div>
          )}
        </div>
      )}
      {admin && (
        <div className="flex flex-wrap gap-2">
          <CardButton label={t("ceph.mon.add")} disabled={!ready}>
            {(close) => <MonCard ceph={ceph} role="mon" onClose={close} />}
          </CardButton>
          <CardButton label={t("ceph.mgr.add")} disabled={!ready}>
            {(close) => <MonCard ceph={ceph} role="mgr" onClose={close} />}
          </CardButton>
          <CardButton label={t("ceph.osd.add")} disabled={!ready} wide>
            {(close) => <OsdCard onClose={close} />}
          </CardButton>
          <CardButton label={t("ceph.pool.create")} disabled={!ready}>
            {(close) => (
              <PoolCard
                hosts={report && !report.stale ? report.osd_hosts_up : undefined}
                osds={report && !report.stale ? report.osds : undefined}
                onClose={close}
              />
            )}
          </CardButton>
          {cephfs && (
            <CardButton label={t("ceph.mds.add")} disabled={!ready}>
              {(close) => <MonCard ceph={ceph} role="mds" onClose={close} />}
            </CardButton>
          )}
          {cephfs && pools.data && !fsPool && (
            <CardButton label={t("ceph.fs.create")} disabled={!ready}>
              {(close) => (
                <FsCard
                  ceph={ceph}
                  hosts={report && !report.stale ? report.osd_hosts_up : undefined}
                  osds={report && !report.stale ? report.osds : undefined}
                  onClose={close}
                />
              )}
            </CardButton>
          )}
          <CardButton label={t("ceph.clients.install")} disabled={false}>
            {(close) => <ClientsCard ceph={ceph} onClose={close} />}
          </CardButton>
        </div>
      )}
      {report?.stale && (
        <p role="alert" className="rounded-md border border-warning p-3 text-sm">
          {t("ceph.stale", {
            time: formatTime(new Date(report.read_at * 1000), i18n.language),
            error: report.error ?? "",
          })}
        </p>
      )}
      {!report ? (
        ceph.mons.length > 0 && <ListPending error={status.error} />
      ) : (
        <>
          <FsSection
            ceph={ceph}
            fs={report.fs}
            pool={fsPool?.name}
            admin={admin && ready}
            nodeName={nodeName}
          />
          {ready && (
            <Suspense fallback={null}>
              <S3Section admin={admin} />
            </Suspense>
          )}
          <Report report={report} admin={admin && ready} />
        </>
      )}
    </div>
  );
}

function Item({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="flex flex-col gap-1">
      <dt className="text-xs text-muted-foreground">{label}</dt>
      <dd className="text-sm">{children}</dd>
    </div>
  );
}

/** 사용률 막대 */
function Meter({ label, percent }: { label: string; percent: number }) {
  return (
    <div
      role="meter"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={percent}
      className="h-2 w-32 overflow-hidden rounded-full bg-muted"
    >
      <div
        className={percent > 85 ? "h-full bg-destructive" : "h-full bg-primary"}
        style={{ width: `${Math.min(100, percent)}%` }}
      />
    </div>
  );
}

/** 남은 시간(초)을 짧게: 45초, 12분, 3시간 5분 */
function duration(t: (key: string, o?: Record<string, unknown>) => string, sec: number): string {
  if (sec < 60) {
    return t("ceph.time.s", { n: sec });
  }
  if (sec < 3600) {
    return t("ceph.time.m", { n: Math.floor(sec / 60) });
  }
  return t("ceph.time.hm", { h: Math.floor(sec / 3600), m: Math.floor((sec % 3600) / 60) });
}

/** "노드 하나를 잃으면" 한 줄(계획 130-5): 다시 만들 자리가 없는 풀, 가득 참에 닿는 사용률, 아니면 견딘다 */
function NodeLossLine({ loss }: { loss: NodeLoss }) {
  const { t } = useTranslation();
  const after = Number.isFinite(loss.usedAfter) ? Math.round(loss.usedAfter * 100) : 100;
  const problems = [
    loss.noRoom.length > 0 && t("ceph.nodeLoss.noRoom", { pools: loss.noRoom.join(", ") }),
    loss.usedAfter >= NEARFULL && t("ceph.nodeLoss.full", { host: loss.host, pct: after }),
  ].filter((p): p is string => !!p);
  return (
    <p className={cn("text-sm", problems.length > 0 ? "text-warning-fg" : "text-muted-foreground")}>
      {problems.length > 0
        ? `${t("ceph.nodeLoss.prefix")} ${problems.join(" ")}`
        : t("ceph.nodeLoss.ok", { host: loss.host, pct: after })}
    </p>
  );
}

function Report({ report, admin }: { report: Status; admin: boolean }) {
  const { t } = useTranslation();
  const tone = healthTone(report.health.status);
  const hosts = osdHosts(report);
  const { rows, pager } = useRows("ceph-hosts", hosts);
  const pgs = pgSummary(report.pgs);
  const recovery = recoveryProgress(report.recovery);
  const loss = nodeLoss(report);
  const usage = report.usage;
  const up = report.osds.filter((o) => o.up).length;
  const inside = report.osds.filter((o) => o.in).length;
  const managers = [report.mgr.active, ...report.mgr.standbys].filter((n): n is string => !!n);
  return (
    <>
      <section className="flex flex-col gap-2">
        <h2 className="flex items-center gap-2 font-medium">
          {t("ceph.health")}
          <Badge variant={TONE_BADGE[tone]}>{report.health.status || t("ceph.unknown")}</Badge>
        </h2>
        {report.health.checks.length > 0 && (
          <ul aria-label={t("ceph.checks")} className="flex flex-col gap-1 text-sm">
            {report.health.checks.map((c) => (
              <li key={c.code} className={c.muted ? "text-muted-foreground" : undefined}>
                <Badge variant={c.severity === "HEALTH_ERR" ? "destructive" : "secondary"}>
                  {c.severity === "HEALTH_ERR" ? "ERR" : "WRN"}
                </Badge>{" "}
                <span className="font-mono text-xs">{c.code}</span> {c.summary}
                {c.muted && ` (${t("ceph.muted")})`}
              </li>
            ))}
          </ul>
        )}
        {loss && <NodeLossLine loss={loss} />}
      </section>
      <section className="grid grid-cols-1 gap-6 lg:grid-cols-2">
        <div className="flex flex-col gap-2">
          <h2 id="ceph-mons" className="font-medium">
            {t("ceph.monitors", { n: report.mons.length, quorum: report.quorum.length })}
          </h2>
          <Table aria-labelledby="ceph-mons" containerProps={scrollRegion("ceph-mons")}>
            <TableHeader>
              <TableRow>
                <TableHead>{t("common.name")}</TableHead>
                <TableHead>{t("ceph.address")}</TableHead>
                <TableHead>{t("ceph.quorum")}</TableHead>
                {admin && (
                  <TableHead>
                    <span className="sr-only">{t("vms.actions")}</span>
                  </TableHead>
                )}
              </TableRow>
            </TableHeader>
            <TableBody>
              {report.mons.map((m) => (
                <TableRow key={m.name}>
                  <TableCell className="font-medium">{m.name}</TableCell>
                  <TableCell className="font-mono text-xs">{m.addr}</TableCell>
                  <TableCell>
                    <Badge variant={m.in_quorum ? "outline" : "destructive"}>
                      {t(m.in_quorum ? "ceph.inQuorum" : "ceph.outOfQuorum")}
                    </Badge>
                  </TableCell>
                  {admin && (
                    <TableCell className="text-right">
                      <DaemonActions kind="mon" node={m.name} count={report.mons.length} />
                    </TableCell>
                  )}
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
        <div className="flex flex-col gap-2">
          <h2 className="font-medium">{t("ceph.managers")}</h2>
          <p className="text-sm">
            {report.mgr.active
              ? t("ceph.mgrActive", { name: report.mgr.active })
              : t("ceph.mgrNone")}
            {report.mgr.standbys.length > 0 &&
              ` · ${t("ceph.mgrStandbys", { names: report.mgr.standbys.join(", ") })}`}
          </p>
          {admin && managers.length > 0 && (
            <ul aria-label={t("ceph.managers")} className="flex flex-col gap-1 text-sm">
              {managers.map((name) => (
                <li key={name} className="flex items-center justify-between gap-2">
                  <span>{name}</span>
                  <DaemonActions kind="mgr" node={name} count={managers.length} />
                </li>
              ))}
            </ul>
          )}
          <h2 className="font-medium">{t("ceph.usage")}</h2>
          <div className="max-w-md">
            <UsageMeter
              hideLabel
              label={t("ceph.usage")}
              rows={[
                {
                  name: t("meter.used"),
                  value: usage.used_bytes,
                  total: usage.total_bytes,
                  text: t("ceph.usageText", {
                    used: formatBytes(usage.used_bytes),
                    available: formatBytes(usage.available_bytes),
                    total: formatBytes(usage.total_bytes),
                  }),
                },
              ]}
            />
          </div>
          <h2 className="font-medium">{t("ceph.pgs", { n: report.pgs.total })}</h2>
          {pgs.length === 0 ? (
            <p className="text-sm text-muted-foreground">—</p>
          ) : (
            <ul aria-label={t("ceph.pgStates")} className="flex flex-col gap-1 text-sm">
              {pgs.map((p) => (
                <li key={p.state} className="flex items-center gap-2">
                  <Meter label={p.state} percent={Math.round(p.percent * 10) / 10} />
                  <span className={p.clean ? undefined : "text-warning-fg"}>
                    {`${p.count} ${p.state}`}
                  </span>
                </li>
              ))}
            </ul>
          )}
          {recovery && (
            <>
              <h2 className="font-medium">{t("ceph.recovery.title")}</h2>
              <div className="flex items-center gap-2 text-sm">
                <Meter
                  label={t("ceph.recovery.title")}
                  percent={Math.round((100 - recovery.degraded) * 10) / 10}
                />
                <span className="text-warning-fg">
                  {[
                    t("ceph.recovery.degraded", { pct: recovery.degraded.toFixed(1) }),
                    t("ceph.recovery.misplaced", { pct: recovery.misplaced.toFixed(1) }),
                    recovery.unfound > 0 && t("ceph.recovery.unfound", { n: recovery.unfound }),
                    recovery.bytesPerSec > 0 &&
                      t("ceph.recovery.speed", { speed: formatBytes(recovery.bytesPerSec) }),
                    recovery.etaSec !== null &&
                      t("ceph.recovery.eta", { time: duration(t, recovery.etaSec) }),
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </span>
              </div>
            </>
          )}
        </div>
      </section>
      <section className="flex flex-col gap-2">
        <h2 id="ceph-osds" className="font-medium">
          {t("ceph.osds", { up, in: inside, total: report.osds.length, hosts: hosts.length })}
        </h2>
        <Table aria-labelledby="ceph-osds" containerProps={scrollRegion("ceph-osds")}>
          <TableHeader>
            <TableRow>
              <TableHead>{t("ceph.osdId")}</TableHead>
              <TableHead>{t("ceph.disk.device")}</TableHead>
              <TableHead>{t("ceph.class")}</TableHead>
              <TableHead>{t("common.state")}</TableHead>
              <TableHead>{t("ceph.used")}</TableHead>
              <TableHead>{t("ceph.latency")}</TableHead>
              {admin && (
                <TableHead>
                  <span className="sr-only">{t("vms.actions")}</span>
                </TableHead>
              )}
            </TableRow>
          </TableHeader>
          <TableBody>
            {hosts.length === 0 && (
              <TableRow>
                <TableCell colSpan={admin ? 7 : 6} className="text-center text-muted-foreground">
                  {t("ceph.noOsds")}
                </TableCell>
              </TableRow>
            )}
            {rows.map((h) => (
              <Fragment key={h.host}>
                <TableRow>
                  <TableCell colSpan={admin ? 7 : 6} className="bg-muted/50 font-medium">
                    {t("ceph.host", { host: h.host, up: h.up, total: h.osds.length })}
                  </TableCell>
                </TableRow>
                {h.osds.map((o) => (
                  <TableRow key={o.id}>
                    <TableCell className="font-mono text-xs">{`osd.${o.id}`}</TableCell>
                    <TableCell className="font-mono text-xs">{o.device ?? "—"}</TableCell>
                    <TableCell>{o.class ?? "—"}</TableCell>
                    <TableCell>
                      <div className="flex gap-1">
                        <Badge variant={o.up ? "outline" : "destructive"}>
                          {t(o.up ? "ceph.up" : "ceph.down")}
                        </Badge>
                        <Badge variant={o.in ? "outline" : "secondary"}>
                          {t(o.in ? "ceph.in" : "ceph.out")}
                        </Badge>
                      </div>
                    </TableCell>
                    <TableCell>
                      {o.total_bytes > 0
                        ? `${formatBytes(o.used_bytes)} / ${formatBytes(o.total_bytes)} (${Math.round((o.used_bytes * 100) / o.total_bytes)}%)`
                        : "—"}
                    </TableCell>
                    <TableCell>
                      {o.commit_latency_ms === undefined ? "—" : `${o.commit_latency_ms} ms`}
                    </TableCell>
                    {admin && (
                      <TableCell className="text-right">
                        <OsdActions osd={o} />
                      </TableCell>
                    )}
                  </TableRow>
                ))}
              </Fragment>
            ))}
          </TableBody>
        </Table>
        {pager}
      </section>
      <CrushSection admin={admin} />
      <section className="flex flex-col gap-2">
        <h2 id="ceph-pools" className="font-medium">
          {t("ceph.pools")}
        </h2>
        <Table aria-labelledby="ceph-pools" containerProps={scrollRegion("ceph-pools")}>
          <TableHeader>
            <TableRow>
              <TableHead>{t("ceph.pool.cephPool")}</TableHead>
              <TableHead>{t("ceph.pool.storagePool")}</TableHead>
              <TableHead>{t("ceph.pool.size")}</TableHead>
              <TableHead>{t("ceph.poolChange.minSize")}</TableHead>
              <TableHead>{t("ceph.policy.domain")}</TableHead>
              <TableHead>{t("ceph.pool.stored")}</TableHead>
              <TableHead>{t("ceph.pool.available")}</TableHead>
              {admin && (
                <TableHead>
                  <span className="sr-only">{t("vms.actions")}</span>
                </TableHead>
              )}
            </TableRow>
          </TableHeader>
          <TableBody>
            {report.pools.map((p) => (
              <TableRow key={p.id}>
                <TableCell className="font-mono text-xs">{p.name}</TableCell>
                <TableCell>
                  {p.orbivisor_pool ? (
                    <Link to="/storage-pools" className="underline-offset-4 hover:underline">
                      {p.orbivisor_pool}
                    </Link>
                  ) : (
                    "—"
                  )}
                </TableCell>
                <TableCell>{p.size ?? "—"}</TableCell>
                <TableCell>{p.min_size ?? "—"}</TableCell>
                <TableCell>
                  {[
                    p.failure_domain
                      ? t(`ceph.policy.domains.${p.failure_domain}`, {
                          defaultValue: p.failure_domain,
                        })
                      : p.erasure
                        ? t("ceph.poolChange.ec")
                        : "—",
                    p.device_class,
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </TableCell>
                <TableCell>
                  {`${formatBytes(p.stored_bytes)} (${(p.percent_used * 100).toFixed(1)}%)`}
                </TableCell>
                <TableCell>{formatBytes(p.max_available_bytes)}</TableCell>
                {admin && (
                  <TableCell className="text-right">
                    <PoolActions pool={p} osds={report.osds} />
                  </TableCell>
                )}
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </section>
    </>
  );
}
