import { useQuery } from "@tanstack/react-query";
import { cn } from "cn";
import { LayoutDashboard, MoreHorizontal } from "lucide-react";
import { lazy, Suspense, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useSearchParams } from "react-router";

import { api, call } from "@/api/client";
import type { Task } from "@/api/types";
import { useList } from "@/api/live";
import { usePrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { useIsPhone } from "@/components/data-table/DataTable";
import { PageHeader } from "@/components/PageHeader";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { ActiveAlertsWidget } from "@/dashboard/ActiveAlertsWidget";
import { CapacityWidget } from "@/dashboard/CapacityWidget";
import { ClusterChartsWidget } from "@/dashboard/ClusterChartsWidget";
import { FavoritesWidget } from "@/dashboard/FavoritesWidget";
import { FirstSteps, useFirstStepsShown } from "@/dashboard/FirstSteps";
import { Kpis } from "@/dashboard/Kpis";
import {
  type HomeLayout,
  PLACE,
  readLayout,
  rowsOf,
  type WidgetId,
  writeLayout,
} from "@/dashboard/layout";
import { NodeStripWidget } from "@/dashboard/NodeStripWidget";
import { PoolUsageWidget } from "@/dashboard/PoolUsageWidget";
import { HOME_RANGES, type HomeRange } from "@/dashboard/usage";
import { WidgetCard } from "@/dashboard/WidgetCard";
import { readUserPref, writeUserPref } from "@/lib/prefs";
import { isUpgrading, useCapacity } from "@/physical/api";
import { GUIDE_KEY, useSetupSteps } from "@/settings/SetupGuide";
import { SubscriptionBanner } from "@/settings/SubscriptionBanner";
import { newestFirst, TaskTable } from "@/tasks/TasksPage";

// 노드별 현황·VM별 사용량·맵 축소판·화면 구성 서랍은 늦게 읽는 조각이다(첫 화면 묶음 예산). 운영자 대시보드 문구도 함께 받는다.
const loadWidgets = () =>
  Promise.all([
    import("@/dashboard/HomeWidgets"),
    import("@/physical/strings").then((s) => s.loadPhysicalStrings()),
  ]).then(([m]) => m);
const NodesOverview = lazy(() => loadWidgets().then((m) => ({ default: m.NodesOverview })));
const VmUsageWidget = lazy(() => loadWidgets().then((m) => ({ default: m.VmUsageWidget })));
const MapCard = lazy(() => loadWidgets().then((m) => ({ default: m.MapCard })));
const CustomizeDrawer = lazy(() => loadWidgets().then((m) => ({ default: m.CustomizeDrawer })));
const LinkAlertsCard = lazy(() => loadWidgets().then((m) => ({ default: m.LinkAlertsCard })));

/** 클러스터를 읽어야 보이는 위젯(노드·용량·클러스터 지표). 폴더 사용자는 VM·경보·작업·즐겨찾기만. */
const CLUSTER_ONLY: ReadonlySet<WidgetId> = new Set(["nodes", "map", "pools", "clusterCharts"]);

/** 홈 카드의 작업 차례: 진행 중 → 실패 → 나머지, 그 안에서 최근 것부터(설계 §3 — 실패·진행 먼저) */
export function recentTasks(tasks: readonly Task[], count: number): Task[] {
  const rank = (task: Task) =>
    task.status.state === "running" || task.status.state === "pending"
      ? 0
      : task.status.state === "failed"
        ? 1
        : 2;
  return newestFirst([...tasks])
    .map((task, i) => ({ task, i }))
    .sort((a, b) => rank(a.task) - rank(b.task) || a.i - b.i)
    .slice(0, count)
    .map((x) => x.task);
}

/** 홈 오른쪽 기둥의 최근 작업 수(기둥이 왼쪽 열보다 길게 늘어지지 않게) */
const RECENT_TASKS = 4;

/** 최근 Task 몇 개(작업 표와 같은 칩·깊은 링크, 짧은 목록) */
function RecentTasksWidget() {
  const { t } = useTranslation();
  const tasks = useList("task");
  const id = useId();
  return (
    <WidgetCard
      title={t("dashboard.recentTasks")}
      titleId={id}
      action={
        <Link to="/tasks" className="text-sm underline-offset-4 hover:underline">
          {t("dashboard.allTasks")}
        </Link>
      }
    >
      <TaskTable tasks={recentTasks(tasks.data ?? [], RECENT_TASKS)} labelledBy={id} compact />
    </WidgetCard>
  );
}

/**
 * 처음 설정이 남았으면 홈 맨 위 한 줄(리뷰 1 중요 3 — 처음 로그인한 운영자는 홈에 떨어진다). 설정 화면에서 도우미를 숨겼으면
 * 보이지 않는다.
 */
function SetupNudge({ inline = false }: { inline?: boolean }) {
  const { t } = useTranslation();
  const { user } = usePrincipal();
  const write = usePermissions().can("write", "settings");
  const steps = useSetupSteps();
  if (!write || !steps || readUserPref(user, GUIDE_KEY) === "hidden") return null;
  // 이 사용자가 할 수 없는 단계는 세지 않는다(늘 "남음"으로 남지 않게 — 리뷰 2 작음 9)
  const mine = steps.filter((s) => s.allowed);
  const left = mine.filter((s) => !s.done).length;
  if (left === 0) return null;
  return (
    <p
      data-setup-nudge
      className={cn(
        "flex flex-wrap items-center gap-x-3 gap-y-1 text-sm",
        inline ? "border-t pt-3" : "rounded-lg border bg-card px-4 py-2.5",
      )}
    >
      <span className="min-w-0 flex-1">
        {t(inline ? "home.setupNudgeMore" : "home.setupNudge", { left, total: mine.length })}
      </span>
      <Link
        to="/settings#setup-guide"
        className="font-medium text-brand-fg underline-offset-4 hover:underline"
      >
        {t("home.setupContinue")} →
      </Link>
    </p>
  );
}

/** 처음 설정 안내는 하나만: 새 클러스터(VM 없음)는 첫 걸음 카드 + 그 아래 남은 설정 한 줄, 아니면 남은 설정 한 줄 */
function SetupArea() {
  const first = useFirstStepsShown();
  return first ? <FirstSteps footer={<SetupNudge inline />} /> : <SetupNudge />;
}

/** 홈 기간(사용자별로 기억) */
function useHomeRange(user: string): [HomeRange, (r: HomeRange) => void] {
  const saved = readUserPref(user, "home.range");
  const [range, setRange] = useState<HomeRange>(
    HOME_RANGES.includes(saved as HomeRange) ? (saved as HomeRange) : "1h",
  );
  return [
    range,
    (r) => {
      setRange(r);
      writeUserPref(user, "home.range", r);
    },
  ];
}

/**
 * 홈(계획 80-5, 설계 §3): 인사·클러스터 한 줄과 기간 고르기·"화면 구성", 그 아래 위젯을 사용자가 고른 순서로 — 요약 숫자 5,
 * 노드별 현황(카드·표·맵), VM별 사용량, 경보, 최근 작업, 인프라 맵 축소판(기본 "운영자" 프리셋), 스토리지 풀 사용·클러스터 부하
 * 차트·즐겨찾기(켜면). 넓은 화면은 한 줄 전체 위젯과 두 열(넓은 왼쪽 + 오른쪽 기둥)이 번갈고, 휴대폰은 한 열이다. 섞인 판
 * 클러스터(`/capacity`가 409)의 노드별 현황은 지난 용량·노드 부하 위젯과 안내 한 줄이다. 배치는 `{user}.home.layout`(브라우저).
 */
export function DashboardPage() {
  // 사용자마다 배치를 읽는다 — 사용자가 바뀌면(클러스터 전환 등) 다시 읽게 새로 그린다(리뷰 C 작음)
  const { user } = usePrincipal();
  return <Dashboard key={user} />;
}

function Dashboard() {
  const { t } = useTranslation();
  const phone = useIsPhone();
  const { user, name } = usePrincipal();
  // 노드·용량·클러스터 지표는 루트 `cluster.read`가 있어야 한다. 없으면(폴더 사용자) 숨기고 한 줄로 알린다.
  const perms = usePermissions();
  const clusterRead = perms.has("cluster.read");
  const settingsWrite = perms.can("write", "settings");
  const capacity = useCapacity(clusterRead);
  const legacy = isUpgrading(capacity.error);
  const nodes = useList("node");
  const vms = useList("vm");
  const cluster = useQuery({
    queryKey: ["cluster"],
    queryFn: () => call(api.GET("/cluster")),
    enabled: clusterRead,
  });
  const [layout, setLayoutState] = useState<HomeLayout>(() => readLayout(user));
  const setLayout = (next: HomeLayout) => {
    setLayoutState(next);
    writeLayout(user, next);
  };
  const [range, setRange] = useHomeRange(user);
  const [params, setParams] = useSearchParams();
  const editing = params.has("edit");
  const setEditing = (on: boolean) =>
    setParams(
      (p) => {
        if (on) p.set("edit", "1");
        else p.delete("edit");
        return p;
      },
      { replace: true },
    );
  const unavailable = clusterRead ? new Set<WidgetId>() : CLUSTER_ONLY;
  const visible = layout.order.filter((w) => !layout.hidden.includes(w) && !unavailable.has(w));
  const loading = <p className="text-sm text-muted-foreground">{t("common.loading")}</p>;

  const widget = (id: WidgetId): React.ReactNode => {
    switch (id) {
      case "summary":
        return <Kpis clusterRead={clusterRead} />;
      case "nodes":
        if (clusterRead && capacity.isPending) return loading;
        return legacy ? (
          <div className="flex flex-col gap-3">
            <p className="text-sm text-muted-foreground">{t("dashboard.boardAfterUpgrade")}</p>
            <div className="grid grid-cols-1 gap-3 lg:grid-cols-2">
              <CapacityWidget />
              <NodeStripWidget />
            </div>
          </div>
        ) : (
          <NodesOverview phone={phone} range={range} />
        );
      case "vmUsage":
        return <VmUsageWidget phone={phone} range={range} clusterRead={clusterRead} />;
      case "alerts":
        // 링크 경보 권유는 경보 위젯 아래 한 줄(리뷰 1 중요 2 — 화면 구성으로 경보와 함께 끈다)
        return (
          <div className="flex flex-col gap-3">
            <ActiveAlertsWidget />
            {clusterRead && <LinkAlertsCard />}
          </div>
        );
      case "tasks":
        return <RecentTasksWidget />;
      case "map":
        return <MapCard />;
      case "pools":
        return <PoolUsageWidget />;
      case "clusterCharts":
        return <ClusterChartsWidget />;
      case "favorites":
        return <FavoritesWidget />;
    }
  };
  const box = (id: WidgetId) => (
    <div
      key={id}
      data-widget={id}
      className={cn(
        "min-w-0",
        editing && "rounded-xl outline-2 outline-offset-4 outline-brand/50 outline-dashed",
      )}
    >
      <Suspense fallback={loading}>{widget(id)}</Suspense>
    </div>
  );

  let content: React.ReactNode;
  if (phone) {
    content = visible.map(box);
  } else {
    content = rowsOf(visible).map((row) => {
      if (row.kind === "full") return box(row.id);
      const key = [...row.main, ...row.side].join("-");
      const column = (ids: WidgetId[]) => (
        <div className="flex min-w-0 flex-col gap-5">{ids.map(box)}</div>
      );
      if (row.main.length === 0 || row.side.length === 0) {
        // 한쪽 열만: 오른쪽 기둥 위젯이면 두 열 격자로 나란히, 왼쪽 위젯이면 한 줄씩
        const ids = row.main.length > 0 ? row.main : row.side;
        return (
          <div
            key={key}
            className={cn(
              "grid grid-cols-1 gap-5",
              PLACE[ids[0]!] === "side" && "lg:grid-cols-2 2xl:grid-cols-3",
            )}
          >
            {ids.map(box)}
          </div>
        );
      }
      // 넓은 화면(1400px~): 왼쪽 + 고정 폭 오른쪽 기둥(위끝을 맞추고 각자 제 높이 — `items-start`). 그보다 좁으면 왼쪽 열
      // 아래에 기둥 위젯을 두 열 격자로(한 줄 전체로 늘어진 좁은 카드가 되지 않게).
      return (
        <div
          key={key}
          className="grid grid-cols-1 items-start gap-5 min-[1400px]:grid-cols-[minmax(0,1fr)_17rem] 2xl:grid-cols-[minmax(0,1fr)_20rem]"
        >
          {column(row.main)}
          <div className="grid min-w-0 grid-cols-1 gap-5 md:max-[1399px]:grid-cols-2 min-[1400px]:flex min-[1400px]:flex-col">
            {row.side.map(box)}
          </div>
        </div>
      );
    });
  }

  // 리더 이름: Node 리소스, 클러스터 멤버, 그래도 없으면(합류 중) id 끝 8자
  let leader: string | undefined;
  if (cluster.data) {
    const id = cluster.data.leader;
    leader = id
      ? t("home.leaderIs", {
          name:
            (nodes.data ?? []).find((n) => n.id === id)?.name ??
            cluster.data.members.find((m) => m.id === id)?.name ??
            id.slice(-8),
        })
      : t("dashboard.noLeader");
  }
  const summary = [
    cluster.data && t("home.clusterName", { name: cluster.data.name }),
    leader,
    clusterRead && nodes.data && t("home.nodeCount", { count: nodes.data.length }),
    vms.data && t("home.vmTotal", { count: vms.data.length }),
  ]
    .filter(Boolean)
    .join(" · ");

  return (
    <div className="flex flex-col gap-5">
      <PageHeader
        title={t("home.greeting", { name })}
        description={summary || undefined}
        actions={
          <>
            <ToggleGroup
              type="single"
              variant="outline"
              size="sm"
              spacing={0}
              value={range}
              onValueChange={(v) => v && setRange(v as HomeRange)}
              aria-label={t("home.rangeLabel")}
            >
              {HOME_RANGES.map((r) => (
                <ToggleGroupItem key={r} value={r} className="px-2.5 text-xs">
                  {t(`home.range.${r}`)}
                </ToggleGroupItem>
              ))}
            </ToggleGroup>
            <Button
              variant="outline"
              size="sm"
              aria-pressed={editing}
              onClick={() => setEditing(!editing)}
            >
              <LayoutDashboard aria-hidden />
              <span className={phone ? "sr-only" : undefined}>{t("home.customize")}</span>
            </Button>
            {/* ⋯: 처음 설정 다시 보기(설계 §6) */}
            {settingsWrite && (
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button variant="outline" size="icon-sm" aria-label={t("home.more")}>
                    <MoreHorizontal aria-hidden />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end">
                  <DropdownMenuItem asChild>
                    <Link to="/settings?guide=1">{t("home.setupAgain")}</Link>
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            )}
          </>
        }
      />
      <SubscriptionBanner />
      <SetupArea />
      {content}
      {visible.length === 0 && (
        <p className="text-sm text-muted-foreground">{t("home.nothingShown")}</p>
      )}
      {!clusterRead && (
        <p className="text-sm text-muted-foreground">{t("dashboard.clusterHidden")}</p>
      )}
      {editing && (
        <Suspense fallback={null}>
          <CustomizeDrawer
            open
            onClose={() => setEditing(false)}
            layout={layout}
            onChange={setLayout}
            unavailable={unavailable}
          />
        </Suspense>
      )}
    </div>
  );
}
