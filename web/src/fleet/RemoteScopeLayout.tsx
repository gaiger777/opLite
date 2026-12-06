import { ExternalLink } from "lucide-react";
import { type ReactNode, useContext, useMemo } from "react";
import { useTranslation } from "react-i18next";
import {
  Link,
  Outlet,
  type To,
  UNSAFE_DataRouterContext as DataRouterContext,
  UNSAFE_NavigationContext as NavigationContext,
  useLocation,
  useParams,
} from "react-router";

import { useOptionalPrincipal } from "@/auth/AuthProvider";
import { ListPending } from "@/components/ListPending";
import { useFleet } from "@/fleet/FleetPage";
import { remoteSubpath, scopedPath } from "@/fleet/paths";
import { useRemotes } from "@/remotes/remotes";

/** 범위 안의 절대 주소를 범위 주소로(문자열·`{pathname}` 모두) */
function scopeTo(remote: string, to: To): To {
  if (typeof to === "string") {
    return scopedPath(remote, to);
  }
  return to.pathname ? { ...to, pathname: scopedPath(remote, to.pathname) } : to;
}

/**
 * 범위 안의 링크·이동(`Link`·`useNavigate`·`Navigate`)이 만드는 절대 주소(`/vms/web`)를 범위 주소(`/fleet/c/<원격>/vms/web`)로
 * 바꾼다 — 화면 코드는 그대로 두고 라우터의 주소 만들기(`createHref`)와 이동(`router.navigate`)만 감싼다. 상대 주소는 지금 주소
 * (이미 범위 주소)에서 풀리므로 그대로다.
 */
function ScopedNavigation({ remote, children }: { remote: string; children: ReactNode }) {
  const nav = useContext(NavigationContext);
  const data = useContext(DataRouterContext);
  const navValue = useMemo(
    () => ({
      ...nav,
      navigator: {
        ...nav.navigator,
        createHref: (to: To) => nav.navigator.createHref(scopeTo(remote, to)),
        push: (to: To, ...rest: unknown[]) =>
          (nav.navigator.push as (...a: unknown[]) => void)(scopeTo(remote, to), ...rest),
        replace: (to: To, ...rest: unknown[]) =>
          (nav.navigator.replace as (...a: unknown[]) => void)(scopeTo(remote, to), ...rest),
      },
    }),
    [nav, remote],
  );
  const dataValue = useMemo(() => {
    if (!data) return null;
    // 라우터의 다른 것(상태·막기·불러오기)은 그대로 원래 라우터에서 읽는다.
    const router = Object.create(data.router) as typeof data.router;
    router.navigate = ((to: unknown, opts?: object) =>
      typeof to === "number"
        ? data.router.navigate(to)
        : data.router.navigate(
            to === null ? null : scopeTo(remote, to as To),
            opts,
          )) as typeof data.router.navigate;
    return { ...data, router };
  }, [data, remote]);
  const inner = <NavigationContext value={navValue}>{children}</NavigationContext>;
  return dataValue ? <DataRouterContext value={dataValue}>{inner}</DataRouterContext> : inner;
}

/**
 * 원격 들어가기(계획 90-4 — 설계 §7.3): `/fleet/c/<원격>/…` 아래에서 이 클러스터의 화면을 원격의 중계 위에 그대로 그린다. 캐시·
 * API 범위·중계 watch·Task 색인·VM 대화상자는 바깥 틀(`api/scope.tsx`의 `RemoteScope`)이 두고, 여기는 머리의 "원격: B" 띠·"B의
 * 웹에서 열기"와 범위 안 링크 바꾸기다. 원격 목록·요약은 이 클러스터의 것(전역 `api`)이다.
 */
export function RemoteScopeLayout() {
  const { t } = useTranslation();
  const { remote = "" } = useParams();
  const remotes = useRemotes();
  const view = remotes.data?.find((r) => r.name === remote);
  if (!remotes.data) {
    return <ListPending error={remotes.error} />;
  }
  if (!view) {
    return (
      <div className="flex flex-col items-start gap-2">
        <h1 className="text-xl font-semibold">{t("fleet.scope.notFound", { name: remote })}</h1>
        <Link to="/fleet" className="text-sm underline">
          {t("fleet.scope.back")}
        </Link>
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-4">
      <RemoteBanner remote={remote} url={view.url} version={view.status.version} />
      <ScopedNavigation remote={remote}>
        <Outlet />
      </ScopedNavigation>
    </div>
  );
}

/** 원격 웹의 같은 화면 주소 */
function remoteWebUrl(url: string, pathname: string, search: string) {
  return url.replace(/\/+$/, "") + remoteSubpath(pathname) + search;
}

/** 머리의 "원격: B(판)" 띠, 신선함, "B의 웹에서 열기"(같은 화면, 새 탭), 전체 클러스터로 돌아가기 */
function RemoteBanner({
  remote,
  url,
  version,
}: {
  remote: string;
  url: string;
  version: string | null;
}) {
  const { t } = useTranslation();
  const { pathname, search } = useLocation();
  const admin = useOptionalPrincipal()?.role === "admin";
  const fleet = useFleet();
  const cluster = fleet.data?.clusters.find((c) => c.remote === remote);
  const shownVersion = cluster?.summary?.cluster.version ?? version;
  return (
    <div
      role="region"
      aria-label={t("fleet.scope.banner", { name: remote })}
      className="flex flex-wrap items-center gap-x-4 gap-y-1 rounded-md border border-info/40 bg-info-soft px-3 py-2 text-sm text-info-fg"
    >
      <span className="flex items-center gap-2 font-medium">
        {t("fleet.scope.banner", { name: remote })}
        {shownVersion && (
          <span className="font-normal">{t("fleet.scope.version", { version: shownVersion })}</span>
        )}
      </span>
      {!admin && <span className="text-xs">{t("fleet.scope.readOnly")}</span>}
      <span className="ml-auto flex items-center gap-4">
        <a
          href={remoteWebUrl(url, pathname, search)}
          target="_blank"
          rel="noreferrer noopener"
          className="flex items-center gap-1 underline underline-offset-4"
        >
          {t("fleet.scope.openWeb", { name: remote })}
          <ExternalLink aria-hidden className="size-3.5" />
        </a>
        <Link to="/fleet" className="underline underline-offset-4">
          {t("fleet.scope.back")}
        </Link>
      </span>
    </div>
  );
}

/** 들어가기 표(`remoteRoutes.ts`)에 없는 화면: 원격 웹으로 넘긴다 */
export function RemoteElsewherePage() {
  const { t } = useTranslation();
  const { remote = "" } = useParams();
  const { pathname } = useLocation();
  return (
    <div className="flex flex-col items-start gap-2">
      <h1 className="text-xl font-semibold">{t("fleet.scope.elsewhere")}</h1>
      <p className="text-sm text-muted-foreground">{t("fleet.scope.elsewhereHint")}</p>
      <p className="font-mono text-xs text-muted-foreground">
        {t("fleet.scope.path", { path: remoteSubpath(pathname) })}
      </p>
      <Link to={`/fleet/c/${encodeURIComponent(remote)}`} className="text-sm underline">
        {t("fleet.scope.banner", { name: remote })}
      </Link>
    </div>
  );
}
