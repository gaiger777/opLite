import { Navigate, useLocation, useParams } from "react-router";

import { useNavUser, usePermissionsReady } from "@/auth/usePermissions";
import { legacyTarget, type LegacyRedirect } from "@/layout/nav";

/**
 * 옛 주소를 새 주소로 바꾼다(`replace`). `<Navigate to="...">`에 글을 주면 쿼리와 해시를 버리므로 지금 것을
 * 그대로 붙인다(`/tokens?x=1#a` → `/settings/tokens?x=1#a`, `/imports?x=1` → `/migrations?source=import&x=1`). 갈 곳이 권한에 따라 다르면(`groups`) 권한을 받은 뒤 넘긴다.
 */
export function Redirect({ redirect }: { redirect: LegacyRedirect }) {
  const { search, hash } = useLocation();
  const { gate } = useNavUser();
  const ready = usePermissionsReady();
  if (redirect.groups && !ready) {
    return null;
  }
  // 갈 곳에 쿼리가 있으면(`/migrations?source=vmware`) 지금 쿼리를 그 뒤에 잇는다.
  const [pathname, own] = legacyTarget(redirect, gate).split("?");
  let query = [own, search.replace(/^\?/, "")].filter(Boolean).join("&");
  // 옛 폴더 보기의 루트(`/vm-folders?folder=root`)는 통합 화면에서 그 종류 트리의 맨 위(`root-vm`)다(계획 83).
  const params = new URLSearchParams(query);
  if (pathname === "/inventory" && params.get("folder") === "root") {
    params.set("folder", `root-${params.get("kind") ?? "vm"}`);
    query = params.toString();
  }
  return <Navigate to={{ pathname, search: query && `?${query}`, hash }} replace />;
}

/**
 * 옛 폴더 상세(계획 62 `/vm-folders/:id?tab=`)를 통합 폴더 화면(계획 83)으로. 내용 탭은 가운데 표가 되었으므로 탭을
 * 버리고, 할당량·권한 탭은 옆 칸의 같은 탭으로 간다.
 */
export function FolderRedirect() {
  const { id = "" } = useParams();
  const { pathname, search, hash } = useLocation();
  const old = new URLSearchParams(search);
  // `/vm-folders/root` → 그 종류 트리의 맨 위 `root-vm`
  const kind = /^\/(\w+)-folders\//.exec(pathname)?.[1] ?? "vm";
  const next = new URLSearchParams({ folder: id === "root" ? `root-${kind}` : id });
  const tab = old.get("tab");
  if (tab === "quota" || tab === "permissions") {
    next.set("tab", tab);
  }
  return <Navigate to={{ pathname: "/inventory", search: `?${next.toString()}`, hash }} replace />;
}
