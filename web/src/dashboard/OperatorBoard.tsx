// 운영자 대시보드(계획 75 §4.1) — 홈이 늦게 읽는 칸: "물리 장애 n" 배지·링크 경보 카드, 지도(카드 폭 전체), 노드별 할당·사용 표.
// 자세히 판은 오른쪽 열이 아니라 팝업이다(사용자 요청): 지도·표에서 고르거나 지도 머리의 "클러스터 정보"를 누르면 넓은 화면은
// 가운데 대화상자, 휴대폰은 아래 서랍으로 열리고, 닫으면 고름도 풀린다. 고른 것은 지도·표·판이 함께 쓴다(`MapSelection`).
// 섞인 판(409)이면 홈이 이 칸을 읽지 않는다(`DashboardPage`).
import { Info, TriangleAlert } from "lucide-react";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import { focusBack } from "@/components/focusBack";
import { CapacityTable } from "@/dashboard/CapacityTable";
import { DetailPanel } from "@/dashboard/DetailPanel";
import { HomeMap } from "@/dashboard/HomeMap";
import { HomeMore } from "@/dashboard/HomeMore";
import { LinkAlertsCard } from "@/dashboard/LinkAlertsCard";
import { pickFault } from "@/dashboard/pick";
import { focusOf, type MapSelection } from "@/dashboard/selection";
import { WidgetCard } from "@/dashboard/WidgetCard";
import { errorMessage } from "@/i18n/errors";
import { useList } from "@/api/live";
import { useCapacity, usePhysicalTopology } from "@/physical/api";
import { faultList } from "@/physical/chain";

export default function OperatorBoard({
  phone,
  more,
}: {
  phone: boolean;
  /** 넓은 화면에서 할당 표와 함께 "위젯 더 보기"에 접을 나머지 위젯과 그 이름(계획 77-6) */
  more?: { names: string[]; content: React.ReactNode };
}) {
  const { t } = useTranslation();
  const capacity = useCapacity();
  const physical = usePhysicalTopology();
  const nodes = useList("node");
  const [selection, setSelection] = useState<MapSelection | null>(null);
  // 고른 것 없이 클러스터 정보를 연 때(지도 머리 단추)
  const [clusterOpen, setClusterOpen] = useState(false);
  // 배지·판·표에서 고를 때마다 올린다 — 같은 포트를 다시 골라도 지도가 그리로 옮긴다(리뷰 2). 지도에서 누른 것은 옮기지 않는다.
  const [seq, setSeq] = useState(0);
  // 유지보수 노드(경보는 조용하다 — 배지에 따로 적는다, 리뷰 2)
  const maintenance = new Set(
    (nodes.data ?? []).filter((n) => n.spec.maintenance).map((n) => n.id),
  );
  // 배지는 지금 값만 센다(오프라인 노드의 마지막으로 본 장애는 판의 목록에만).
  const faults = faultList(physical.data?.nodes ?? [], maintenance).filter((f) => !f.stale);
  const quiet = faults.filter((f) => f.maintenance).length;
  // 물리 관계를 한 번도 받지 못하고 실패했으면 "장애 없음"이 아니라 "모름"이다(리뷰 1). 다시 읽다 실패하면 마지막 값을 쓰되
  // 그렇다고 적는다(리뷰 2 — 그동안 생긴 장애를 "없음"으로 보이지 않게).
  const physicalUnknown = !physical.data && physical.isError;
  const physicalStale = !!physical.data && physical.isError;
  const select = (s: MapSelection | null) => {
    setSelection(s);
    setSeq((n) => n + 1);
  };
  const open = selection !== null || clusterOpen;
  // 연 곳(지도 원소·표 단추·"클러스터 정보")으로 닫을 때 초점을 돌린다 — 여는 단추(Trigger)가 없으면 radix가 `<body>`에 둔다.
  const returnFocus = useRef<HTMLElement | null>(null);
  const focus = {
    onOpenAutoFocus: () => {
      returnFocus.current = document.activeElement as HTMLElement | null;
    },
    onCloseAutoFocus: (e: Event) => focusBack(e, returnFocus),
  };
  const close = () => {
    setClusterOpen(false);
    select(null);
  };
  const first = faults[0];

  const badge = physicalUnknown ? (
    <Button
      variant="outline"
      size="sm"
      className="text-muted-foreground"
      onClick={() => void physical.refetch()}
    >
      <TriangleAlert aria-hidden />
      <span aria-hidden>?</span> {t("physical.badgeUnknown")}
    </Button>
  ) : (
    first && (
      <Button
        variant="outline"
        size="sm"
        className="border-danger text-danger-fg"
        onClick={() => select(pickFault(first))}
      >
        <TriangleAlert aria-hidden />
        {t("physical.badge", { count: faults.length })}
        {quiet > 0 && ` · ${t("physical.badgeMaintenance", { count: quiet })}`}
      </Button>
    )
  );
  const stale = physicalStale && (
    <p role="status" className="text-xs text-warning-fg">
      {t("physical.panel.staleRefresh")}
    </p>
  );

  const map = (
    <WidgetCard
      title={t("physical.map.title")}
      action={
        <div className="flex flex-wrap items-center justify-end gap-x-3 gap-y-1">
          <Button variant="outline" size="sm" onClick={() => setClusterOpen(true)}>
            <Info aria-hidden />
            {t("physical.summary.open")}
          </Button>
          <Link to="/cluster/map" className="text-sm underline-offset-4 hover:underline">
            {t("physical.map.full")}
          </Link>
        </div>
      }
    >
      <HomeMap
        selected={selection ?? undefined}
        onSelect={setSelection}
        focus={focusOf(selection)}
        focusSeq={seq}
      />
    </WidgetCard>
  );

  const waiting = (
    <p className="text-sm text-muted-foreground">
      {capacity.isError ? errorMessage(t, capacity.error) : t("common.loading")}
    </p>
  );

  const table = capacity.data ? (
    <CapacityTable
      capacity={capacity.data}
      physical={physical.data?.nodes}
      linkPending={physical.isPending}
      selected={selection}
      onSelect={select}
      phone={phone}
    />
  ) : (
    <WidgetCard title={t("physical.table.title")}>{waiting}</WidgetCard>
  );

  const panel = capacity.data ? (
    <DetailPanel
      selection={selection}
      capacity={capacity.data}
      physical={physical.data}
      physicalError={physicalUnknown ? physical.error : undefined}
      physicalStale={physicalStale}
      maintenance={maintenance}
      onRetry={() => void physical.refetch()}
      onSelect={(s) => {
        // 고른 것이 사라져 "클러스터 보기"를 누르면 팝업을 닫지 않고 클러스터 정보로 간다(리뷰 2 웹 작음 4).
        if (s === null) {
          setClusterOpen(true);
        }
        select(s);
      }}
    />
  ) : (
    waiting
  );

  // 배지도 카드도 없으면 빈 줄을 남기지 않는다. "링크 경보 켜기" 권유는 넓은 화면은 "위젯 더 보기" 안, 휴대폰은 표 뒤다(77-6).
  const top = (
    <div className="flex flex-wrap items-center gap-(--gap) empty:hidden">
      {badge}
      {stale}
    </div>
  );

  // 제목은 판 안의 머리글(클러스터·노드 이름…)이 보이고, 대화상자 이름은 "자세히"로 한결같이 듣는다.
  const popup = phone ? (
    <Sheet open={open} onOpenChange={(o) => !o && close()}>
      <SheetContent side="bottom" className="max-h-[85svh] overflow-y-auto p-4" {...focus}>
        <SheetTitle className="sr-only">{t("physical.panel.title")}</SheetTitle>
        {panel}
      </SheetContent>
    </Sheet>
  ) : (
    <Dialog open={open} onOpenChange={(o) => !o && close()}>
      <DialogContent aria-describedby={undefined} className="gap-3 sm:max-w-3xl" {...focus}>
        <DialogTitle className="sr-only">{t("physical.panel.title")}</DialogTitle>
        {panel}
      </DialogContent>
    </Dialog>
  );

  if (phone) {
    return (
      <>
        {top}
        {map}
        {table}
        <LinkAlertsCard />
        {popup}
      </>
    );
  }
  return (
    <>
      {top}
      {map}
      {popup}
      {/* 노드별 할당은 클러스터 정보(합계)·지도 꼬리표와 겹치므로 접어 둔다(같은 정보 세 번 → 한 번, 진단 §2.1). */}
      <HomeMore names={[t("physical.table.title"), ...(more?.names ?? [])]}>
        <LinkAlertsCard />
        {table}
        {more?.content}
      </HomeMore>
    </>
  );
}
