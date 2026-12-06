import { matchRoutes } from "react-router";

import { appRoutes } from "@/App";
import { remotePrefix, remoteSubpath, scopedPath } from "@/fleet/paths";
import { REMOTE_ROUTES } from "@/fleet/remoteRoutes";

it("maps absolute links inside the scope to scope addresses", () => {
  expect(remotePrefix("dr site")).toBe("/fleet/c/dr%20site");
  expect(scopedPath("b", "/vms/web?tab=monitor")).toBe("/fleet/c/b/vms/web?tab=monitor");
  expect(scopedPath("b", "/")).toBe("/fleet/c/b");
  // 범위를 떠나는 링크와 이미 범위 주소인 것은 그대로
  expect(scopedPath("b", "/fleet")).toBe("/fleet");
  expect(scopedPath("b", "/fleet/c/b/nodes/n1")).toBe("/fleet/c/b/nodes/n1");
  // 상대 주소는 지금 주소에서 풀린다
  expect(scopedPath("b", "?tab=hardware")).toBe("?tab=hardware");
  expect(remoteSubpath("/fleet/c/b/vms/web")).toBe("/vms/web");
  expect(remoteSubpath("/fleet/c/b")).toBe("/");
});

/** 범위 주소가 맞는 마지막 경로 */
const leaf = (path: string) => matchRoutes(appRoutes, `/fleet/c/b${path}`)?.at(-1)?.route;

it("drills into the listed screens and sends the rest to the remote web", () => {
  for (const path of [
    "/vms",
    "/vms/web",
    "/vms/web/console",
    "/nodes/n1",
    "/storage-pools",
    "/networks",
    "/tasks",
    "/alerts",
  ]) {
    expect(leaf(path)?.path, path).not.toBe("*");
  }
  expect(leaf("")?.index).toBe(true);
  for (const path of [
    "/settings",
    "/settings/users",
    "/audit",
    "/sdn",
    "/flows",
    "/vms/web/edit",
    "/inventory",
    "/security-groups",
  ]) {
    expect(leaf(path)?.path, path).toBe("*");
  }
});

it("has a scoped route for every screen in the table, and a catch-all for the rest", () => {
  for (const route of REMOTE_ROUTES) {
    const path = `/fleet/c/b/${route.replace(":name", "x")}`;
    const ids = matchRoutes(appRoutes, path)?.map(
      (m) => m.route.path ?? (m.route.index ? "(index)" : ""),
    );
    expect(ids, path).toContain("fleet/c/:remote");
    expect(ids?.at(-1), path).toBe(route === "" ? "(index)" : route);
  }
  const other = matchRoutes(appRoutes, "/fleet/c/b/settings/users")?.map((m) => m.route.path);
  expect(other?.at(-1)).toBe("*");
  expect(other).toContain("fleet/c/:remote");
  expect(matchRoutes(appRoutes, "/fleet/c/b/vms/-new")?.at(-1)?.route.path).toBe("vms/-new");
});
