import { http, HttpResponse } from "msw";

import type { VmUsage } from "@/dashboard/usage";
import { apiUrl, server } from "@/test/server";
import { fetchListUsage, LIST_WINDOW_MS } from "@/vms/listUsage";

const row = (vm: string, ts: number[]): VmUsage => ({
  vm,
  name: vm,
  node: "n1",
  phase: "running",
  alloc: { vcpus: 1, memory_mib: 1024, disk_bytes: 0 },
  usage: "ok",
  samples: ts.map((t) => ({ t, cpu: 1 })),
});

function answer(vms: VmUsage[], asked: URLSearchParams[]) {
  server.use(
    http.get(apiUrl("/metrics/vms"), ({ request }) => {
      asked.push(new URL(request.url).searchParams);
      return HttpResponse.json({ vms, total: vms.length, unreachable: [], unsupported: [] });
    }),
  );
}

it("asks for the shown VMs since their last point and joins the new points", async () => {
  const acc = new Map([["a", row("a", [1_000, 6_000])]]);
  const asked: URLSearchParams[] = [];
  answer([row("a", [6_000, 11_000])], asked);
  const out = await fetchListUsage(["a"], acc, 20_000);
  expect(asked[0]!.get("vms")).toBe("a");
  expect(asked[0]!.get("since")).toBe("6000");
  expect(out.get("a")!.samples.map((s) => s.t)).toEqual([1_000, 6_000, 11_000]);
});

it("starts a new VM from the list window and keeps only that window", async () => {
  const now = 10 * 60 * 1000;
  const acc = new Map([["a", row("a", [now - 1_000])]]);
  const asked: URLSearchParams[] = [];
  answer([row("b", [now - LIST_WINDOW_MS - 5_000, now - 2_000, now])], asked);
  const out = await fetchListUsage(["a", "b"], acc, now);
  expect(asked[0]!.get("since")).toBe(String(now - LIST_WINDOW_MS));
  expect(asked[0]!.get("limit")).toBe("2");
  // 끝 점에서 5분보다 오래된 점은 버린다.
  expect(out.get("b")!.samples.map((s) => s.t)).toEqual([now - 2_000, now]);
});
