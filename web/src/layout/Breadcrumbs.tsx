import { useQuery } from "@tanstack/react-query";
import { cn } from "cn";
import { ChevronLeft, ChevronRight } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link, useLocation } from "react-router";

import { fetchList, listKey } from "@/api/live";
import { useNavUser } from "@/auth/usePermissions";
import { crumbsOf, placeOf } from "@/layout/nav";

/**
 * 머리줄 왼쪽의 `묶음 › 항목 › 리소스`. 묶음 이름은 링크가 아니다. 768px 아래에서는 지금 화면 이름 하나와, 위 단계가 링크면 그리로
 * 가는 "‹" 단추만 보인다.
 */
export function Breadcrumbs() {
  const { t } = useTranslation();
  const me = useNavUser();
  const location = useLocation();
  const { pathname } = location;
  const place = placeOf(location);
  // 백업 파일 찾아보기(계획 69)의 백업 id는 백업 이름으로 보인다. 그 화면에서만, 백업을 읽을 수 있을 때만 백업 목록을 읽는다
  // (화면이 이미 읽는다). 읽을 수 없으면 id 그대로다.
  const onBackup = pathname.startsWith("/backups/") && me.gate.reads("backup");
  const backups = useQuery({
    queryKey: listKey("backup"),
    queryFn: () => fetchList("backup"),
    staleTime: Infinity,
    select: (list) => list.items,
    enabled: onBackup,
  });
  let crumbs = crumbsOf(place, me.gate, t, (prefix, segment) =>
    prefix === "/backups" ? backups.data?.find((b) => b.id === segment)?.name : undefined,
  );
  if (place !== pathname) {
    // 진단: 대상의 목록 화면으로 돌아가는 링크 뒤에 이 화면 이름
    crumbs = [
      ...crumbs.slice(0, -1),
      { ...crumbs.at(-1)!, to: place },
      { label: t("diagnoseEntry.open") },
    ];
  }
  if (crumbs.length === 0) {
    return null;
  }
  // 휴대폰에서 숨긴 위 단계 가운데 가장 가까운 링크(상세 → 목록)
  const up = crumbs
    .slice(0, -1)
    .reverse()
    .find((c) => c.to);
  return (
    <nav aria-label={t("nav.breadcrumb")} className="flex min-w-0 items-center gap-1">
      {up?.to && (
        <Link
          to={up.to}
          aria-label={t("nav.backTo", { name: up.label })}
          className="-ml-1 shrink-0 rounded-md p-1 text-muted-foreground hover:text-foreground md:hidden"
        >
          <ChevronLeft className="size-4" aria-hidden />
        </Link>
      )}
      <ol className="flex min-w-0 items-center gap-1 text-sm">
        {crumbs.map((crumb, i) => (
          <li
            key={i}
            className={cn(
              "flex min-w-0 items-center gap-1",
              // 휴대폰은 지금 화면 이름 하나만(계획 77-6 — "Settin… › Gene…"처럼 둘 다 잘리던 것)
              i < crumbs.length - 1 && "hidden md:flex",
            )}
          >
            {i > 0 && (
              <ChevronRight
                className={cn(
                  "size-3.5 shrink-0 text-muted-foreground",
                  i === crumbs.length - 1 && "max-md:hidden",
                )}
                aria-hidden
              />
            )}
            {crumb.to ? (
              <Link
                to={crumb.to}
                className="truncate text-muted-foreground underline-offset-4 hover:text-foreground hover:underline"
              >
                {crumb.label}
              </Link>
            ) : i === crumbs.length - 1 ? (
              <span aria-current="page" className="truncate font-medium">
                {crumb.label}
              </span>
            ) : (
              <span className="truncate text-muted-foreground">{crumb.label}</span>
            )}
          </li>
        ))}
      </ol>
    </nav>
  );
}
