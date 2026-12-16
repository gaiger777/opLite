import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";

import { api, call } from "@/api/client";
import { useSettings } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { PageHeader } from "@/components/PageHeader";
import { CatalogView } from "@/images/CatalogView";
import { DiskImagesView } from "@/images/DiskImagesView";
import { IsoView } from "@/isos/IsoView";
import { usePageViews } from "@/layout/pageViews";

/** 카탈로그 닿음 질의 키 */
export const REACH_KEY = ["image-catalog", "reachability"] as const;

/** 보기 차례: 디스크 이미지 · ISO · 카탈로그(인터넷에 닿을 때만) */
const VIEWS = ["disk", "iso", "catalog"] as const;
type View = (typeof VIEWS)[number];

/**
 * 이미지(계획 116 — 설계 §2 "한 대상, 한 집"): OS를 담은 것은 모두 여기서 올리고 고른다. 보기 셋 — **디스크 이미지**(qcow2·raw·img·
 * vmdk — 풀의 이미지 볼륨, VM은 복사해 쓴다), **ISO**(설치 매체), **카탈로그**(인터넷에서 받기). 폐쇄망(설정 `images.offline`)이거나
 * 이 노드가 카탈로그 주소에 닿지 않으면 카탈로그 보기를 감추고 한 줄로 알린다. 옛 `/isos`는 ISO 보기로 넘긴다.
 */
export function ImagesPage() {
  const { t } = useTranslation();
  const [params] = useSearchParams();
  const perms = usePermissions();
  const settings = useSettings();
  const offline = settings.data?.spec.images?.offline === true;
  const reach = useQuery({
    queryKey: REACH_KEY,
    queryFn: () => call(api.GET("/image-catalog/reachability")),
    staleTime: 10 * 60_000,
    retry: false,
    // 섞인 판(옛 노드)은 이 경로를 모른다 — 그때는 카탈로그를 그대로 보인다
    enabled: perms.has("system.read") && !offline,
  });
  // 닿지 않는다고 확인했을 때만 감춘다(묻는 중·모름은 보인다)
  const unreachable = offline || reach.data?.reachable === false;
  const asked = params.get("tab");
  const views: View[] = VIEWS.filter((v) => v !== "catalog" || !unreachable || asked === v);
  const view: View = views.find((v) => v === asked) ?? "disk";
  usePageViews(
    views.map((id) => ({ id, label: t(`imageLib.view.${id}`) })),
    view,
  );
  const header = (actions: React.ReactNode) => (
    <PageHeader
      id="images-title"
      nav="/images"
      help="images"
      intro={t("imageLib.intro")}
      actions={actions}
    />
  );
  return (
    <div className="flex flex-col gap-4">
      {view === "disk" && <DiskImagesView header={header} unreachable={unreachable} />}
      {view === "iso" && <IsoView header={header} />}
      {view === "catalog" && <CatalogView header={header} />}
    </div>
  );
}
