// 통합 폴더 화면(계획 83) 시험의 가짜 세상: `inventoryFake.ts`를 msw로 잇는다.
import { http, HttpResponse } from "msw";

import { folder, folderId } from "@/test/fixtures";
import { type FakeItem, fakeInventory, type FakeWorld } from "@/test/inventoryFake";
import { apiUrl, server } from "@/test/server";

const PREFIX = new URL(apiUrl("/")).pathname.replace(/\/$/, "");

/** 이 세상을 API로 낸다(가짜가 모르는 요청은 다른 처리기로 넘긴다). */
export function useFakeInventory(world: FakeWorld) {
  const handle = fakeInventory(world);
  server.use(
    http.all(`${apiUrl("")}/*`, async ({ request }) => {
      const url = new URL(request.url);
      const body =
        request.method === "POST" || request.method === "PATCH"
          ? await request
              .clone()
              .json()
              .catch(() => undefined)
          : undefined;
      const res = handle(request.method, url.pathname.slice(PREFIX.length), url.searchParams, body);
      return res ? HttpResponse.json(res.body as object, { status: res.status }) : undefined;
    }),
  );
  return world;
}

export const TEAM_A = folderId("team-a");
export const PROD = folderId("prod");
export const LEGACY = folderId("legacy");
export const INFRA = folderId("infra");
export const DMZ = folderId("dmz");
export const CEPH = folderId("ceph");

const item = (
  kind: FakeItem["kind"],
  name: string,
  where?: string,
  summary: FakeItem["summary"] = {},
): FakeItem => ({
  kind,
  id: `019a0f3c-0000-7000-800c-${name.padStart(12, "0").slice(-12)}`,
  name,
  ...(where && { folder: where }),
  summary,
});

/** 공간 team-a(하위 공간 prod·VM 폴더 legacy)와 종류 폴더 infra·dmz·ceph, 섞인 자원 */
export function teamWorld(): FakeWorld {
  return {
    folders: [
      folder("team-a", "workspace", undefined, { quota: { vcpus: 16 } }),
      folder("prod", "workspace", "team-a"),
      folder("legacy", "vm", "team-a"),
      folder("infra", "vm"),
      folder("dmz", "network"),
      folder("ceph", "storage"),
    ],
    items: [
      item("vm", "a-gateway", TEAM_A, { phase: "running", vcpus: 2, memory_mib: 4096 }),
      item("vm", "a-bastion", TEAM_A, { phase: "stopped", vcpus: 1, memory_mib: 2048 }),
      item("vm", "a-rocky10-base", TEAM_A, { template: true }),
      item("network", "a-lan", TEAM_A, { type: "sdn", cidr: "10.20.0.0/24" }),
      item("router", "a-router", TEAM_A, { network: "ext-1" }),
      item("storage-pool", "a-ceph-ssd", TEAM_A, { type: "rbd" }),
      item("vm", "web", PROD, { phase: "running", vcpus: 2 }),
      item("vm", "old-app", LEGACY, { phase: "stopped", vcpus: 1 }),
      item("vm", "db-01", undefined, { phase: "running", vcpus: 4 }),
      item("vm", "db-02", INFRA, { phase: "running", vcpus: 4 }),
      item("network", "a-backend", DMZ, { type: "vlan" }),
      item("storage-pool", "ceph-hdd", undefined, { type: "rbd" }),
      item("vm", "locked-vm", undefined, { phase: "stopped", vcpus: 1 }),
    ],
    users: [
      { id: "00000000-0000-0000-0000-0000000000a1", name: "alice", groups: [] },
      { id: "00000000-0000-0000-0000-000000000001", name: "admin", role: "admin" },
    ],
    groups: [{ id: "00000000-0000-0000-0000-0000000000b1", name: "team-a-ops", members: 4 }],
  };
}
