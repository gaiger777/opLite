import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";

import { ForecastTab } from "@/capacity/ForecastTab";
import { HaTab } from "@/capacity/HaTab";
import { SimulateTab } from "@/capacity/SimulateTab";
import { PageHeader } from "@/components/PageHeader";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";

const TABS = ["forecast", "ha", "simulate"] as const;

/**
 * 용량 계획(`/capacity-planning`, 계획 81 — 인프라 › 노드·클러스터의 화면 탭): 예측(언제 주의·가득이 되나), HA 대비(노드마다
 * "이 노드가 죽으면"), 시뮬레이션(노드 장애·VM 더하기·노드 더하기·비우기를 겹쳐 미리 돌려 봄). 탭은 주소 `?tab=`에 둔다(홈 위젯의
 * N+1 칩·경보 링크가 탭을 골라 연다). 모두 읽기 전용이다.
 */
export function CapacityPlanningPage() {
  const { t } = useTranslation();
  const [params, setParams] = useSearchParams();
  const tab = TABS.find((id) => id === params.get("tab")) ?? "forecast";
  return (
    <div className="flex flex-col gap-5">
      {/* 머리는 다른 화면과 같은 차례(계획 85-4): 제목 · ⓘ(이 화면은?) · 접을 수 있는 소개 한 단락 → 화면 탭 → 이 화면의 탭 */}
      <PageHeader
        nav="/capacity-planning"
        help="capacityPlan"
        intro={t("capacityPlan.description")}
      />
      <Tabs
        value={tab}
        onValueChange={(value) =>
          setParams(
            (p) => {
              p.set("tab", value);
              return p;
            },
            { replace: true },
          )
        }
      >
        <TabsList>
          {TABS.map((id) => (
            <TabsTrigger key={id} value={id}>
              {t(`capacityPlan.tab.${id}`)}
            </TabsTrigger>
          ))}
        </TabsList>
        <TabsContent value="forecast" className="pt-2">
          <ForecastTab />
        </TabsContent>
        <TabsContent value="ha" className="pt-2">
          <HaTab />
        </TabsContent>
        <TabsContent value="simulate" className="pt-2">
          <SimulateTab />
        </TabsContent>
      </Tabs>
    </div>
  );
}
