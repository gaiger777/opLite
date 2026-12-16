import { cn } from "cn";
import { MoreHorizontal, SquarePen } from "lucide-react";
import { lazy, Suspense, useId, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useSearchParams } from "react-router";

import type { Task } from "@/api/types";
import { useList } from "@/api/live";
import { usePrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { useCalmRows } from "@/components/data-table/calm";
import { useIsPhone } from "@/components/data-table/DataTable";
import { PageHeader } from "@/components/PageHeader";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { ActiveAlertsWidget } from "@/dashboard/ActiveAlertsWidget";
import { Attention, useAttentionItems } from "@/dashboard/Attention";
import { CapacityWidget } from "@/dashboard/CapacityWidget";
import { FavoritesWidget } from "@/dashboard/FavoritesWidget";
import { FirstSteps, useFirstStepsShown } from "@/dashboard/FirstSteps";
import { HealthBadge, HealthStrip, useClusterHealth } from "@/dashboard/HealthStrip";
import {
  type HomeLayout,
  placeOf,
  readLayout,
  rowsOf,
  type WidgetId,
  withEnergy,
  withGpuCard,
  writeLayout,
} from "@/dashboard/layout";
import { NodeStripWidget } from "@/dashboard/NodeStripWidget";
import { Recent24h } from "@/dashboard/Recent24h";
import { ResourceLine } from "@/dashboard/ResourceLine";
import { RESOURCE_ROW_HOLD } from "@/dashboard/resourceRow";
import { PoolUsageWidget } from "@/dashboard/PoolUsageWidget";
import { WidgetCard } from "@/dashboard/WidgetCard";
import { hasPower } from "@/energy/gate";
import { hasGpus } from "@/gpu/use/gate";
import { uuidTime } from "@/lib/format";
import { readUserPref, writeUserPref } from "@/lib/prefs";
import { isUpgrading, useCapacity } from "@/physical/api";
import { GUIDE_KEY, SETUP_ICONS, useSetupSteps } from "@/settings/SetupGuide";
import { newestFirst, TaskTable } from "@/tasks/TaskTable";
import { RUNNING_SHOW_MS } from "@/tasks/unread";

// 노드별 현황·VM별 사용량은 늦게 읽는 조각이다(첫 화면 묶음 예산). 운영자 대시보드 문구도 함께 받는다.
const loadWidgets = () =>
  Promise.all([
    import("@/dashboard/HomeWidgets"),
    import("@/physical/strings").then((s) => s.loadPhysicalStrings()),
  ]).then(([m]) => m);
const NodesOverview = lazy(() => loadWidgets().then((m) => ({ default: m.NodesOverview })));
const VmUsageWidget = lazy(() => loadWidgets().then((m) => ({ default: m.VmUsageWidget })));
const LinkAlertsCard = lazy(() => loadWidgets().then((m) => ({ default: m.LinkAlertsCard })));
const ResourcesWidget = lazy(() => loadWidgets().then((m) => ({ default: m.ResourcesWidget })));
// 큰 클러스터 부하 차트(기본 꺼짐)도 위젯 묶음에서 받는다 — 차트 틀(`MetricChart`)은 자원 줄의 대화상자와 함께 쓴다
const ClusterChartsWidget = lazy(() =>
  loadWidgets().then((m) => ({ default: m.ClusterChartsWidget })),
);
// 용량 문구(`capacityPlan.*`)는 용량 여유 위젯을 실제로 그릴 때만 받는다
const ForecastWidget = lazy(() =>
  Promise.all([
    loadWidgets(),
    import("@/capacity/strings").then((s) => s.loadCapacityStrings()),
  ]).then(([m]) => ({ default: m.ForecastWidget })),
);
// 에너지 카드(계획 93-7)는 전력 원천이 있는 클러스터에서만 그리고, 그릴 때 문구(`energy.*`)도 받는다
const EnergyWidget = lazy(() =>
  Promise.all([loadWidgets(), import("@/energy/strings").then((s) => s.loadEnergyStrings())]).then(
    ([m]) => ({ default: m.EnergyWidget }),
  ),
);
// GPU 카드(계획 94-8b)는 GPU를 알린 노드가 있는 클러스터에서만 그리고, 그릴 때 문구(`gpuUse.*`)도 받는다
const GpuWidget = lazy(() =>
  Promise.all([
    import("@/gpu/use/GpuWidget"),
    import("@/gpu/use/strings").then((s) => s.loadGpuUseStrings()),
  ]).then(([m]) => ({ default: m.GpuWidget })),
);
// 큰 인프라 맵 서랍(`?map=1`) — 지도 문구와 끌기 틀 문구도 함께 받는다(옛 `/cluster/map` 화면과 같은 조각)
const MapDrawer = lazy(() =>
  Promise.all([
    import("@/clusterMap/MapDrawer"),
    import("@/clusterMap/strings").then((s) => s.loadMapStrings()),
    import("@/dnd/strings").then((s) => s.loadDndStrings()),
  ]).then(([m]) => ({ default: m.MapDrawer })),
);

// 대시보드에서 바로 편집(`?edit`)은 편집에 들어갈 때 읽는 조각이다 — 위젯 묶음이 연다(`HomeWidgets.loadEditMode`)
const loadEdit = () => loadWidgets().then((m) => m.loadEditMode());
const EditCanvas = lazy(() => loadEdit().then((m) => ({ default: m.EditCanvas })));
const EditToolbar = lazy(() => loadEdit().then((m) => ({ default: m.EditToolbar })));

/** 클러스터를 읽어야 보이는 위젯(노드·용량·클러스터 지표). 폴더 사용자는 상태 띠(VM·경보)·VM·경보·작업·즐겨찾기만. */
const CLUSTER_ONLY: ReadonlySet<WidgetId> = new Set([
  "resources",
  "nodes",
  "pools",
  "clusterCharts",
  "capacity",
  "energy",
  "gpu",
]);

/**
 * 홈 카드의 작업 차례: 오래 도는 것 → 실패 → 나머지, 그 안에서 최근 것부터(설계 §3 — 실패·진행 먼저). 금방 끝나는 작업(시작한
 * 지 `RUNNING_SHOW_MS` 안)은 "진행 중"으로 맨 위에 올리지 않는다 — 1초 만에 끝날 작업이 맨 위에 끼었다 빠지며 목록을 흔들었다
 * (대시보드 2차).
 */
export function recentTasks(tasks: readonly Task[], count: number, now = Date.now()): Task[] {
  const long = (task: Task) =>
    (task.status.state === "running" || task.status.state === "pending") &&
    now - (task.status.started_at ?? uuidTime(task.id).getTime()) >= RUNNING_SHOW_MS;
  const rank = (task: Task) => (long(task) ? 0 : task.status.state === "failed" ? 1 : 2);
  return newestFirst([...tasks])
    .map((task, i) => ({ task, i }))
    .sort((a, b) => rank(a.task) - rank(b.task) || a.i - b.i)
    .slice(0, count)
    .map((x) => x.task);
}

/** 홈 오른쪽 기둥의 최근 작업 수(기둥이 왼쪽 열보다 길게 늘어지지 않게) */
const RECENT_TASKS = 4;

/**
 * 최근 Task 몇 개(짧은 목록 — 줄마다 같은 모양: 이름 한 줄, 고정 자리의 상태 칩, 정확한 시각). 작업이 1초마다 드나들어도 줄이
 * 떨리지 않게 차분한 줄(`data-table/calm.ts`)로 그린다 — 줄의 드나듦은 5초에 한 번, 줄 자체는 늘 새 자료(상태)로.
 */
function RecentTasksWidget() {
  const { t } = useTranslation();
  const tasks = useList("task");
  const id = useId();
  const [box, setBox] = useState<HTMLDivElement | null>(null);
  const byId = useMemo(() => new Map((tasks.data ?? []).map((x) => [x.id, x])), [tasks.data]);
  const calm = useCalmRows(
    recentTasks(tasks.data ?? [], RECENT_TASKS),
    (task) => task.id,
    "",
    box,
    {
      root: box,
      resolve: (taskId) => byId.get(taskId),
    },
  );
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
      <div ref={setBox}>
        <TaskTable tasks={calm.rows.slice(0, RECENT_TASKS)} labelledBy={id} compact />
      </div>
    </WidgetCard>
  );
}

/**
 * 처음 설정이 남았으면 홈 맨 위 한 줄(리뷰 1 중요 3 — 처음 로그인한 운영자는 홈에 떨어진다). "n단계 남음" 대신 남은 것 하나를
 * 이름과 까닭으로 말하고(사용자 피드백 — 무엇이 왜 남았는지 몰랐다) 그 만들기로 바로 간다. 여럿 남으면 가장 앞 단계(풀 → 네트워크 →
 * 백업 → 알림) + "남은 설정 n개 더"(설정 화면 도우미). 끝난 단계·이 사용자가 할 수 없는 단계는 세지 않는다. "나중에"는 설정
 * 화면의 "숨기기"와 같은 값이라 설정 화면·⋯ 메뉴 "처음 설정 다시 보기"로 다시 켠다. 이미 VM이 도는 클러스터에서는 눈에 덜 띄는
 * 옅은 한 줄이다(새 클러스터는 첫 걸음 카드 아래 `inline`).
 */
function SetupNudge({ inline = false }: { inline?: boolean }) {
  const { t } = useTranslation();
  const { user } = usePrincipal();
  const write = usePermissions().can("write", "settings");
  const steps = useSetupSteps();
  const [hidden, setHidden] = useState(() => readUserPref(user, GUIDE_KEY) === "hidden");
  if (!write || !steps || hidden) return null;
  // 첫 걸음 카드(새 클러스터) 안이면 카드가 이미 말하는 풀은 빼고
  const left = steps.filter((s) => s.allowed && !s.done && !(inline && s.id === "pool"));
  const top = left[0];
  if (!top) return null;
  const Icon = SETUP_ICONS[top.id];
  return (
    <div
      data-setup-nudge
      data-step={top.id}
      className={cn(
        "flex flex-wrap items-center gap-x-3 gap-y-1.5 text-sm",
        inline ? "border-t pt-3" : "rounded-lg border border-dashed px-3 py-2",
      )}
    >
      <Icon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
      {/* 휴대폰에서는 글이 한 줄을 다 쓰고 단추는 그 아래(단추 옆에 끼어 한 낱말씩 줄이 바뀌던 것 — 홈 길이) */}
      <p className="min-w-0 flex-1 text-muted-foreground max-sm:basis-[calc(100%-2rem)]">
        <span className="font-medium text-foreground">{t(`home.setupNeed.${top.id}.what`)}</span>
        {" — "}
        {t(`home.setupNeed.${top.id}.why`)}
        {left.length > 1 && (
          <>
            {" "}
            <Link to="/settings#setup-guide" className="underline underline-offset-4">
              {t("home.setupMore", { count: left.length - 1 })}
            </Link>
          </>
        )}
      </p>
      <span className="flex items-center gap-1">
        <Link
          to={top.to}
          className="rounded px-1 font-medium whitespace-nowrap text-brand-fg underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
        >
          {t(`home.setupNeed.${top.id}.action`)} →
        </Link>
        <Button
          variant="ghost"
          size="sm"
          className="text-muted-foreground"
          onClick={() => {
            writeUserPref(user, GUIDE_KEY, "hidden");
            setHidden(true);
          }}
        >
          {t("home.setupLater")}
        </Button>
      </span>
    </div>
  );
}

/**
 * 홈 = 클러스터 대시보드(계획 80-5 설계 §3을 운영 화면으로 다시 짬): 머리는 클러스터 이름과 전체 상태 알약(정상·주의·위험)·
 * 리더·버전·노드·VM 수 한 줄, 기간 고르기·"화면 구성". 그 아래 위젯을 사용자가 고른 순서로 — 상태 띠(쿼럼·노드·VM·경보·장애
 * 대비·백업), 자원 줄(CPU·메모리·스토리지·네트워크와 작은 추세), 왼쪽 노드별 현황(카드·표·맵)·VM별 사용량, 오른쪽 기둥 경보·
 * 최근 작업·용량 여유·즐겨찾기(기본 "운영자" 프리셋), 스토리지 풀 사용·큰 클러스터 부하 차트(켜면). 넓은 화면은 한 줄 전체
 * 위젯과 두 열(넓은 왼쪽 + 오른쪽 기둥)이 번갈고, 휴대폰은 한 열이다. 섞인 판 클러스터(`/capacity`가 409)의 노드별 현황은 지난
 * 용량·노드 부하 위젯과 안내 한 줄이다. 배치는 `{user}.home.layout`(브라우저).
 */
export function DashboardPage() {
  // 사용자마다 배치를 읽는다 — 사용자가 바뀌면(클러스터 전환 등) 다시 읽게 새로 그린다(리뷰 C 작음)
  const { user } = usePrincipal();
  return <Dashboard key={user} />;
}

function Dashboard() {
  const { t } = useTranslation();
  const phone = useIsPhone();
  const { user } = usePrincipal();
  // 노드·용량·클러스터 지표는 루트 `cluster.read`가 있어야 한다. 없으면(폴더 사용자) 숨기고 한 줄로 알린다.
  const perms = usePermissions();
  const clusterRead = perms.has("cluster.read");
  const settingsWrite = perms.can("write", "settings");
  const capacity = useCapacity(clusterRead);
  const legacy = isUpgrading(capacity.error);
  const nodes = useList("node");
  const vms = useList("vm");
  const health = useClusterHealth(clusterRead);
  const cluster = health.cluster;
  // 새 클러스터(VM 없음)는 첫 걸음 카드 + 그 안의 남은 설정 한 줄이 설정을 말하므로 목록에는 남은 설정을 넣지 않는다
  const first = useFirstStepsShown();
  // "지금 처리할 것" — 머리 배지와 목록이 같은 항목을 센다(계획 115). 미루면 다시 그려 다시 모은다.
  const items = useAttentionItems(health.tiles, !first);
  const [, setSnoozed] = useState(0);
  const onSnooze = () => setSnoozed((n) => n + 1);
  // 두 칸(지금 처리할 것 · 지난 24시간)과 자원 줄: 넓은 화면(1024px~)은 두 칸 나란히, 좁으면 차례로 쌓인다
  const now = (
    <>
      <div className="grid grid-cols-1 gap-4 lg:grid-cols-2">
        <Attention items={items} onSnooze={onSnooze} />
        <Recent24h />
      </div>
      {clusterRead && <ResourceLine />}
    </>
  );
  const [saved, setLayoutState] = useState<HomeLayout>(() => readLayout(user));
  // 에너지 카드는 전력 원천이 있는 노드가 있을 때만 배치에 든다(없는 클러스터는 계획 93 전과 같은 화면·요청)
  // GPU 카드도 같다 — GPU를 알린 노드가 있을 때만(없는 클러스터는 계획 94 전과 같은 화면·요청)
  const layout = withGpuCard(
    withEnergy(saved, clusterRead && hasPower(nodes.data)),
    clusterRead && hasGpus(nodes.data),
  );
  const setLayout = (next: HomeLayout) => {
    setLayoutState(next);
    writeLayout(user, next);
  };
  const [params, setParams] = useSearchParams();
  const editing = params.has("edit");
  const mapOpen = params.has("map");
  const closeMap = () =>
    setParams(
      (p) => {
        p.delete("map");
        p.delete("focus");
        return p;
      },
      { replace: true },
    );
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
  // 휴대폰에는 큰 클러스터 부하 차트를 그리지 않는다(좁은 폭에 맞지 않고 무겁다 — 당직 보기 설계). 자원 줄은 휴대폰에서 값만 보인다.
  const visible = layout.order.filter(
    (w) => !layout.hidden.includes(w) && !unavailable.has(w) && !(phone && w === "clusterCharts"),
  );
  const loading = <p className="text-sm text-muted-foreground">{t("common.loading")}</p>;

  const widget = (id: WidgetId): React.ReactNode => {
    switch (id) {
      case "health":
        // 상태 띠 → 두 칸 → 자원 줄(계획 115 — 출근 첫 화면이 한 화면에)
        return (
          <div className="flex flex-col gap-4">
            <HealthStrip tiles={health.tiles} versions={health.versions} />
            {now}
          </div>
        );
      case "resources":
        return <ResourcesWidget />;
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
          <NodesOverview phone={phone} />
        );
      case "vmUsage":
        return <VmUsageWidget phone={phone} clusterRead={clusterRead} />;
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
      case "pools":
        return <PoolUsageWidget />;
      case "clusterCharts":
        return <ClusterChartsWidget />;
      case "favorites":
        return <FavoritesWidget editing={editing} />;
      case "capacity":
        return <ForecastWidget />;
      case "energy":
        return <EnergyWidget />;
      case "gpu":
        return <GpuWidget />;
    }
  };
  const body = (id: WidgetId) => (
    <Suspense
      fallback={
        // 자원 줄은 받는 동안 제 높이의 빈 칸(아래 위젯이 밀리지 않게) — 카드의 최소 높이와 같은 상수에서 나온다
        id === "resources" ? (
          <div
            aria-hidden
            data-resources-hold
            className={cn("animate-pulse rounded-xl bg-muted/60", RESOURCE_ROW_HOLD)}
          />
        ) : (
          loading
        )
      }
    >
      {widget(id)}
    </Suspense>
  );
  const box = (id: WidgetId) => (
    // 그릴 것이 없는 위젯(즐겨찾기 없음)은 자리도 간격도 차지하지 않는다
    <div key={id} data-widget={id} className="min-w-0 empty:hidden">
      {body(id)}
    </div>
  );

  let content: React.ReactNode;
  if (phone) {
    content = visible.map(box);
  } else {
    content = rowsOf(visible, (id) => placeOf(layout, id)).map((row) => {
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
              placeOf(layout, ids[0]!) === "side" && "lg:grid-cols-2 2xl:grid-cols-3",
            )}
          >
            {ids.map(box)}
          </div>
        );
      }
      // 넓은 화면(1400px~): 왼쪽 + 고정 폭 오른쪽 기둥(위끝을 맞추고 각자 제 높이 — `items-start`). 그보다 좁으면 왼쪽 열
      // 아래에 기둥 위젯을 폭에 맞는 만큼 나란히(17rem부터) — 마지막 줄의 위젯은 남는 폭을 채운다(혼자 남은 카드 옆이 비지 않게).
      return (
        <div
          key={key}
          className="grid grid-cols-1 items-start gap-5 min-[1400px]:grid-cols-[minmax(0,1fr)_17rem] 2xl:grid-cols-[minmax(0,1fr)_20rem]"
        >
          {column(row.main)}
          <div className="flex min-w-0 flex-col gap-5 md:max-[1399px]:flex-row md:max-[1399px]:flex-wrap md:max-[1399px]:*:flex-[1_1_17rem]">
            {row.side.map(box)}
          </div>
        </div>
      );
    });
  }

  // `/cluster`를 다시 읽지 못했으면 옛 리더를 지금 리더처럼 말하지 않는다
  const leader =
    cluster &&
    (health.clusterStale
      ? t("home.leaderUnknown")
      : health.leader
        ? t("home.leaderIs", { name: health.leader })
        : t("dashboard.noLeader"));
  // 버전: 모두 같으면 그 버전, 섞였으면 "버전 섞임"(자세한 것은 상태 띠 아래 경고 한 줄)
  const version =
    health.versions.length > 1
      ? t("home.versionMixed")
      : health.versions[0] && t("home.versionIs", { version: health.versions[0] });
  const summary = [
    leader,
    clusterRead && version,
    clusterRead && nodes.data && t("home.nodeCount", { count: nodes.data.length }),
    vms.data && t("home.vmTotal", { count: vms.data.length }),
  ]
    .filter(Boolean)
    .join(" · ");

  return (
    <div className="flex flex-col gap-5">
      <PageHeader
        // 폴더 사용자는 `/cluster`를 읽지 못한다 — 이름·전체 상태 없이 "대시보드"
        title={cluster ? t("home.clusterName", { name: cluster.name }) : t("nav.item.dashboard")}
        // 클러스터를 아직 못 읽었어도 알약은 있다("확인 중"·"일부 알 수 없음" — 사라지지 않는다)
        badge={clusterRead && <HealthBadge tiles={health.tiles} items={items} />}
        description={summary || undefined}
        actions={
          editing ? (
            <Suspense fallback={null}>
              <EditToolbar
                layout={layout}
                onChange={setLayout}
                onDone={() => setEditing(false)}
                visible={visible}
                unavailable={unavailable}
                phone={phone}
              />
            </Suspense>
          ) : (
            <>
              <Button
                variant="outline"
                size="sm"
                onClick={() => {
                  // 편집 조각을 미리 받기 시작한다(누른 뒤 그릴 때까지 기다림을 줄인다)
                  void loadEdit();
                  setEditing(true);
                }}
              >
                <SquarePen aria-hidden />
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
          )
        }
      />
      {first && <FirstSteps footer={<SetupNudge inline />} />}
      {/* 상태 띠를 숨겨도 할 일·밤사이 일·자원 줄은 맨 위에 남는다 */}
      {!visible.includes("health") && <div className="flex flex-col gap-4">{now}</div>}
      {editing ? (
        // 편집 조각을 받는 동안은 보던 화면 그대로
        <Suspense fallback={content}>
          <EditCanvas
            layout={layout}
            onChange={setLayout}
            visible={visible}
            unavailable={unavailable}
            phone={phone}
            render={body}
          />
        </Suspense>
      ) : (
        content
      )}
      {!editing && visible.length === 0 && (
        <p className="text-sm text-muted-foreground">{t("home.nothingShown")}</p>
      )}
      {!clusterRead && (
        <p className="text-sm text-muted-foreground">{t("dashboard.clusterHidden")}</p>
      )}
      {mapOpen && (
        <Suspense fallback={null}>
          <MapDrawer onClose={closeMap} />
        </Suspense>
      )}
    </div>
  );
}
