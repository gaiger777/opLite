import { useQueryClient } from "@tanstack/react-query";
import { Pencil, Plus } from "lucide-react";
import { lazy, Suspense, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { formatValue } from "@/charts/format";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { EmptyState } from "@/components/EmptyState";
import { ConfigRowActions } from "@/components/ConfigRowActions";
import { useOpener } from "@/components/RowActions";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { PageHeader } from "@/components/PageHeader";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Sparkline } from "@/dashboard/Sparkline";
import { useFolderPaths } from "@/folders/useFolderPaths";
import { KubernetesChip, KubernetesDeleteWarning } from "@/kubernetes/chip";
import { type CreateParams, useCreateParam, useOpenParam } from "@/lib/createParam";
import {
  healthCounts,
  listenerName,
  type LoadBalancer,
  type LbState,
  refreshLbs,
  useLoadBalancers,
} from "@/lb/lb";
import { useLbRates } from "@/lb/monitor/monitor";
import { PermissionsSheet } from "@/permissions/PermissionsSheet";
import { serverText } from "@/routing/routing";
import { sdnReady, useSdn } from "@/sdn/sdn";
import { Rehearse } from "@/rehearsal/lazy";

// 만들기·고치기 작성기는 늦게 받는다(작성기 조각·문구 — 만들기 개편 CX-4)
const LbCreate = lazy(async () => {
  const [m] = await Promise.all([
    import("@/lb/create/LbCreate"),
    import("@/networks/create/strings").then((x) => x.loadNetCreateStrings()),
    import("@/lb/autoscale/strings").then((x) => x.loadAutoscaleStrings()),
  ]);
  return { default: m.LbCreate };
});

// 자동 확장 칸은 서랍을 열 때 받는다(조각·문구 — 계획 156)
const AutoscaleSection = lazy(async () => {
  const [m] = await Promise.all([
    import("@/lb/autoscale/AutoscaleSection"),
    import("@/lb/autoscale/strings").then((x) => x.loadAutoscaleStrings()),
  ]);
  return { default: m.AutoscaleSection };
});

// 모니터 탭은 열 때 받는다(차트·문구 — 계획 178)
const MonitorTab = lazy(async () => {
  const [m] = await Promise.all([
    import("@/lb/monitor/MonitorTab"),
    import("@/lb/monitor/strings").then((x) => x.loadMonitorStrings()),
  ]);
  return { default: m.MonitorTab };
});

const HEALTH_TONE: Record<string, StatusTone> = {
  online: "success",
  offline: "danger",
  error: "danger",
  unchecked: "neutral",
  missing: "warning",
};

/** VIP·바깥 VIP의 상태 칩 */
function StateChip({ state }: { state: LbState }) {
  const { t } = useTranslation();
  return state.state === "ready" ? (
    <StatusChip tone="success">{t("lb.state.ready")}</StatusChip>
  ) : (
    <span className="flex flex-col items-start gap-0.5">
      <StatusChip tone="warning">{t("lb.state.unrouted")}</StatusChip>
      <span className="text-xs text-muted-foreground">{serverText(t, state.reason)}</span>
    </span>
  );
}

/** 멤버 건강 막대(살아 있음·죽음·검사 없음·닿지 않음의 몫) */
export function HealthBar({ lb }: { lb: LoadBalancer }) {
  const { t } = useTranslation();
  const c = healthCounts(lb.members);
  const total = lb.members.length;
  if (total === 0) {
    return <span className="text-muted-foreground">{t("lb.noMembers")}</span>;
  }
  const parts: [number, string][] = [
    [c.online, "bg-success"],
    [c.offline, "bg-danger"],
    [c.missing, "bg-warning"],
    [c.unchecked, "bg-muted-foreground/40"],
  ];
  return (
    <span className="flex flex-col gap-1">
      <span
        role="img"
        aria-label={t("lb.healthSummary", { ...c, total })}
        className="flex h-1.5 w-28 overflow-hidden rounded-full bg-muted"
      >
        {parts.map(([n, cls], i) =>
          n > 0 ? (
            <span key={i} className={cls} style={{ width: `${(n / total) * 100}%` }} />
          ) : null,
        )}
      </span>
      <span className="text-xs text-muted-foreground">
        {t("lb.healthSummary", { ...c, total })}
      </span>
    </span>
  );
}

/**
 * 네트워크 › 부하 분산(계획 67 §7): 목록(이름·VIP·바깥 VIP·리스너·멤버 건강 막대)과 서랍(리스너 표·멤버
 * 건강·보안 그룹 경고·바깥 VIP), 만들기·고치기 대화상자. SDN을 세우기 전에는 빈 상태와 안내만 보인다.
 */
/** VIP·외부 VIP 칸이 주소 + 네트워크 두 줄이다 */
const FIT = { rowHeight: 52 };

export function LoadBalancersPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const lbs = useLoadBalancers();
  const folderPath = useFolderPaths();
  const readsSdn = perms.reads("sdn");
  const sdn = useSdn(false, readsSdn);
  const blocked = sdn.isSuccess && !sdnReady(sdn.data);
  const queryClient = useQueryClient();
  // 만들기(시작 값 — 비슷하게·프리셋·초안) — 만들기 개편 CX-4
  const [creating, setCreating] = useState<CreateParams | null>(null);
  const [editing, setEditing] = useState<LoadBalancer | null>(null);
  const [opened, setOpened] = useState<string | null>(null);
  const [deleting, setDeleting] = useState<LoadBalancer | null>(null);
  const [sharing, setSharing] = useState<LoadBalancer | null>(null);
  useOpenParam(setOpened);
  const write = perms.anywhere("network.config");
  useCreateParam((start) => setCreating(start), write && !blocked);
  const writes = (l: LoadBalancer) => perms.has("network.config", objectTarget("load-balancer", l));
  const delegates = (l: LoadBalancer) =>
    perms.has("permission.modify", objectTarget("load-balancer", l));
  const items = lbs.data ?? [];
  const rates = useLbRates(items.length > 0).data;
  const state = useTableState("load-balancers");
  const opener = useOpener();
  const openedLb = items.find((l) => l.id === opened);

  const createButton = write && (
    <Button disabled={blocked} onClick={() => setCreating({})}>
      <Plus />
      {t("lb.create")}
    </Button>
  );

  const columns: Column<LoadBalancer>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (l) => l.name,
      className: "font-medium",
      cell: (l) => (
        <button
          type="button"
          className="rounded-sm underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
          aria-label={t("lb.open", { name: l.name })}
          onClick={(e) => opener.from(e.currentTarget, () => setOpened(l.id))}
        >
          {l.name}
        </button>
      ),
    },
    {
      id: "vip",
      header: t("lb.vip"),
      cell: (l) => (
        <span className="flex flex-col">
          <span className="font-mono">{l.spec.vip ?? "—"}</span>
          <span className="text-xs text-muted-foreground">{l.spec.network}</span>
        </span>
      ),
    },
    {
      id: "external",
      header: t("lb.externalVip"),
      priority: 2,
      cell: (l) =>
        l.spec.external ? (
          <span className="flex flex-col">
            <span className="font-mono">{l.spec.external.ip ?? "—"}</span>
            <span className="text-xs text-muted-foreground">{l.spec.external.network}</span>
          </span>
        ) : (
          "—"
        ),
    },
    {
      id: "listeners",
      header: t("lb.listeners"),
      className: "font-mono text-xs",
      cell: (l) => l.spec.listeners.map(listenerName).join(", "),
    },
    { id: "health", header: t("lb.memberHealth"), cell: (l) => <HealthBar lb={l} /> },
    {
      id: "rate",
      header: t("lb.rate"),
      priority: 2,
      cell: (l) => {
        const values = rates?.items[l.id];
        return values ? (
          <Sparkline
            values={values}
            times={values.map((_, i) => rates.start + i * rates.step_ms)}
            resource="net"
            label={t("lb.rateLabel", { name: l.name })}
            format={(v) => formatValue(v, "opsRate")}
            className="w-28"
          />
        ) : (
          "—"
        );
      },
    },
    {
      id: "folder",
      header: t("folders.folder"),
      priority: 3,
      cell: (l) => (l.spec.folder ? folderPath(l.spec.folder) : "/"),
    },
    {
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: (l) => (
        <ConfigRowActions
          target={{ kind: "load-balancer", id: l.id, name: l.name }}
          primary={
            writes(l) && {
              id: "edit",
              label: t("lb.edit"),
              onSelect: (el) => opener.from(el, () => setEditing(l)),
            }
          }
          items={[
            write &&
              !blocked && {
                id: "similar",
                label: t("rowActions.similar"),
                onSelect: (el) => opener.from(el, () => setCreating({ from: l.id })),
              },
            delegates(l) && {
              id: "permissions",
              label: t("nav.permissions"),
              onSelect: (el) => opener.from(el, () => setSharing(l)),
            },
            writes(l) && {
              id: "delete",
              label: t("common.delete"),
              destructive: true,
              onSelect: (el) => opener.from(el, () => setDeleting(l)),
            },
          ]}
        />
      ),
    },
  ];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="lbs-title"
        nav="/load-balancers"
        help="lb"
        intro={t("help.lb.intro")}
        actions={createButton}
      />
      {blocked && (
        <p role="status" className="text-sm text-warning-fg">
          {t("lb.sdnNotReady")}
        </p>
      )}
      <DataTable
        id="load-balancers"
        // 줄을 누르면 연다(계획 110-6 — 줄마다 "열기" 단추를 두지 않는다)
        onRowOpen={(l, el) => opener.from(el, () => setOpened(l.id))}
        labelledBy="lbs-title"
        rows={items}
        columns={columns}
        rowId={(l) => l.id}
        rowName={(l) => l.name}
        query={{
          isPending: lbs.data === undefined && !lbs.error,
          isError: !!lbs.error,
          error: lbs.error,
        }}
        state={state}
        search={(l) => `${l.name} ${l.spec.vip ?? ""} ${l.spec.network}`}
        pageSize="fit"
        fit={FIT}
        empty={t("lb.empty.title")}
        emptyState={
          <EmptyState
            diagram="loadBalancer"
            help="lb.page"
            title={t("lb.empty.title")}
            description={t("lb.empty.description")}
          />
        }
      />
      {/* 만들기·고치기는 같은 작성기 서랍(늦게 받는다 — 만들기 개편 CX-4) */}
      {creating && (
        <Suspense fallback={null}>
          <LbCreate start={creating} onClose={() => setCreating(null)} />
        </Suspense>
      )}
      {editing && (
        <Suspense fallback={null}>
          <LbCreate
            lb={editing}
            onClose={() => {
              setEditing(null);
              opener.back();
            }}
          />
        </Suspense>
      )}
      {openedLb && (
        <LbSheet
          lb={openedLb}
          writes={writes(openedLb)}
          onEdit={() => setEditing(openedLb)}
          onClose={() => {
            setOpened(null);
            opener.back();
          }}
        />
      )}
      {sharing && (
        <PermissionsSheet
          target={objectTarget("load-balancer", sharing)}
          label={sharing.name}
          onClose={() => {
            setSharing(null);
            opener.back();
          }}
        />
      )}
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(open) => !open && setDeleting(null)}
        returnFocus={opener.ref}
        title={t("lb.deleteTitle", { name: deleting?.name })}
        description={t("lb.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const lb = deleting!;
          await call(
            api.DELETE("/load-balancers/{key}", {
              params: { path: { key: lb.id }, header: { "If-Match": lb.revision } },
            }),
          );
          await refreshLbs(queryClient);
          setOpened((id) => (id === lb.id ? null : id));
          toast.success(t("lb.deleted", { name: lb.name }));
        }}
      >
        {deleting && <KubernetesDeleteWarning labels={deleting.labels} what="lb" />}
        {deleting && <Rehearse changes={[{ load_balancer: { name: deleting.name } }]} />}
      </ConfirmDialog>
    </div>
  );
}

/** 서랍: 상태, 리스너마다 건강 검사와 멤버 표(건강·경고) */
function LbSheet({
  lb,
  writes,
  onEdit,
  onClose,
}: {
  lb: LoadBalancer;
  writes: boolean;
  onEdit(): void;
  onClose(): void;
}) {
  const { t } = useTranslation();
  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent size="xl" className="overflow-y-auto" aria-describedby={undefined}>
        <div className="flex min-w-0 flex-wrap items-center gap-2 px-4 pt-4 pr-12">
          <SheetTitle className="min-w-0 text-lg">
            {t("lb.sheetTitle", { name: lb.name })}
          </SheetTitle>
          <KubernetesChip labels={lb.labels} />
        </div>
        <div className="flex flex-col gap-6 px-4 pb-4">
          <Tabs defaultValue="overview" className="gap-6">
            <TabsList>
              <TabsTrigger value="overview">{t("lb.tabs.overview")}</TabsTrigger>
              <TabsTrigger value="monitor">{t("lb.tabs.monitor")}</TabsTrigger>
            </TabsList>
            <TabsContent value="overview" className="flex flex-col gap-6">
              {lb.spec.description && (
                <p className="text-sm text-muted-foreground">{lb.spec.description}</p>
              )}
              {lb.live_error && (
                <p role="status" className="text-sm text-warning-fg">
                  {t("lb.liveError", { error: lb.live_error })}
                </p>
              )}
              <dl className="grid grid-cols-[auto_1fr] gap-x-6 gap-y-2 text-sm">
                <dt className="text-muted-foreground">{t("lb.vip")}</dt>
                <dd className="flex flex-wrap items-center gap-2">
                  <span className="font-mono">{lb.spec.vip ?? "—"}</span>
                  <span className="text-muted-foreground">{lb.spec.network}</span>
                  <StateChip state={lb.vip_state} />
                </dd>
                <dt className="text-muted-foreground">{t("lb.externalVip")}</dt>
                <dd className="flex flex-wrap items-center gap-2">
                  {lb.spec.external ? (
                    <>
                      <span className="font-mono">{lb.spec.external.ip ?? "—"}</span>
                      <span className="text-muted-foreground">{lb.spec.external.network}</span>
                      {lb.external_state && <StateChip state={lb.external_state} />}
                    </>
                  ) : (
                    <span className="text-muted-foreground">{t("lb.noExternal")}</span>
                  )}
                </dd>
                <dt className="text-muted-foreground">{t("lb.affinity")}</dt>
                <dd>
                  {lb.spec.affinity_secs
                    ? t("lb.affinitySecs", { secs: lb.spec.affinity_secs })
                    : t("lb.affinityOff")}
                </dd>
                {(lb.spec.monitors ?? []).length > 0 && (
                  <>
                    <dt className="text-muted-foreground">{t("lb.monitors")}</dt>
                    <dd className="font-mono text-xs">
                      {(lb.spec.monitors ?? []).map((m) => `${m.ip} (${m.network})`).join(", ")}
                    </dd>
                  </>
                )}
              </dl>
              {writes && (
                <div>
                  <Button variant="outline" size="sm" onClick={onEdit}>
                    <Pencil />
                    {t("lb.edit")}
                  </Button>
                </div>
              )}
              {lb.spec.listeners.map((l) => {
                const name = listenerName(l);
                const members = lb.members.filter((m) => m.listener === name);
                return (
                  <section
                    key={name}
                    aria-labelledby={`lb-l-${name}`}
                    className="flex flex-col gap-2"
                  >
                    <h2 id={`lb-l-${name}`} className="font-medium">
                      {t("lb.listenerTitle", { listener: name })}
                    </h2>
                    <p className="text-xs text-muted-foreground">
                      {l.health
                        ? t("lb.healthCheck", {
                            interval: l.health.interval_secs,
                            timeout: l.health.timeout_secs,
                            rise: l.health.rise,
                            fall: l.health.fall,
                          })
                        : t("lb.noHealthCheck")}
                    </p>
                    <Table aria-labelledby={`lb-l-${name}`}>
                      <TableHeader>
                        <TableRow>
                          <TableHead>{t("lb.member")}</TableHead>
                          <TableHead>{t("lb.address")}</TableHead>
                          <TableHead>{t("lb.port")}</TableHead>
                          <TableHead>{t("lb.health")}</TableHead>
                        </TableRow>
                      </TableHeader>
                      <TableBody>
                        {members.length === 0 && (
                          <TableRow>
                            <TableCell colSpan={4} className="text-muted-foreground">
                              {t("lb.noMembersReject")}
                            </TableCell>
                          </TableRow>
                        )}
                        {members.map((m, i) => (
                          <TableRow key={i}>
                            <TableCell>
                              {m.vm_name ? (
                                <span className="flex flex-col">
                                  <Link
                                    to={`/vms/${encodeURIComponent(m.vm_name)}`}
                                    className="underline"
                                  >
                                    {m.vm_name}
                                  </Link>
                                  <span className="font-mono text-xs text-muted-foreground">
                                    {m.mac}
                                  </span>
                                </span>
                              ) : m.vm || !m.ip ? (
                                // 읽을 수 없는 VM의 NIC 멤버는 서버가 `vm`·`mac`·`ip`를 비워 보낸다(리뷰 2 서버 m1).
                                <span className="text-muted-foreground">{t("lb.hiddenVm")}</span>
                              ) : (
                                t("lb.addressMember")
                              )}
                              {m.warning && (
                                <p className="mt-1 text-xs text-warning-fg">
                                  {/* 서버는 한 멤버의 경고 여럿을 "; "로 잇는다(리뷰 1 M7) */}
                                  {m.warning
                                    .split("; ")
                                    .map((w) => serverText(t, w))
                                    .join("; ")}
                                </p>
                              )}
                            </TableCell>
                            <TableCell className="font-mono text-xs">{m.ip ?? "—"}</TableCell>
                            <TableCell>{m.port}</TableCell>
                            <TableCell>
                              <span className="flex flex-col items-start gap-0.5">
                                <StatusChip tone={HEALTH_TONE[m.health] ?? "neutral"}>
                                  {t(`lb.healthState.${m.health}`)}
                                </StatusChip>
                                {m.reason && (
                                  <span className="text-xs text-muted-foreground">
                                    {serverText(t, m.reason)}
                                  </span>
                                )}
                              </span>
                            </TableCell>
                          </TableRow>
                        ))}
                      </TableBody>
                    </Table>
                  </section>
                );
              })}
              <Suspense fallback={null}>
                <AutoscaleSection lb={lb} writes={writes} />
              </Suspense>
            </TabsContent>
            <TabsContent value="monitor">
              <Suspense fallback={null}>
                <MonitorTab lb={lb} />
              </Suspense>
            </TabsContent>
          </Tabs>
        </div>
      </SheetContent>
    </Sheet>
  );
}
