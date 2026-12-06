// 원격 들어가기(계획 90-4)의 주소: 범위 머리·범위 안 링크 바꾸기·원격 쪽 경로
/** 원격 `remote` 들어가기 화면의 머리 주소 */
export function remotePrefix(remote: string) {
  return `/fleet/c/${encodeURIComponent(remote)}`;
}

/**
 * 범위 안에서 만든 절대 주소(`/vms/web`)를 범위 주소(`/fleet/c/b/vms/web`)로. 이미 범위 주소이거나 `/fleet` 아래(범위를
 * 떠나는 링크)면 그대로다. 표에 없는 화면도 범위 주소가 되어 "원격 웹에서 열기" 화면(경로 `*`)이 받는다.
 */
export function scopedPath(remote: string, path: string) {
  if (!path.startsWith("/") || path === "/fleet" || path.startsWith("/fleet/")) {
    return path;
  }
  return path === "/" ? remotePrefix(remote) : remotePrefix(remote) + path;
}

/** 범위 주소의 원격 쪽 경로(`/fleet/c/b/vms/web` → `/vms/web`) */
export function remoteSubpath(pathname: string) {
  return pathname.replace(/^\/fleet\/c\/[^/]+/, "") || "/";
}
