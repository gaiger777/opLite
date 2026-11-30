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

function answerEach(rows: VmUsage[], asked: URLSearchParams[]) {
  server.use(
    http.get(apiUrl("/metrics/vms"), ({ request }) => {
      const q = new URL(request.url).searchParams;
      asked.push(q);
      const names = q.get("vms")!.split(",");
      const vms = rows.filter((r) => names.includes(r.vm));
      return HttpResponse.json({ vms, total: vms.length, unreachable: [], unsupported: [] });
    }),
  );
}

it("asks a new VM alone from the list window and keeps only that window", async () => {
  const now = 10 * 60 * 1000;
  const acc = new Map([["a", row("a", [now - 1_000])]]);
  const asked: URLSearchParams[] = [];
  answerEach([row("a", [now]), row("b", [now - LIST_WINDOW_MS - 5_000, now - 2_000, now])], asked);
  const out = await fetchListUsage(["a", "b"], acc, now);
  const by = Object.fromEntries(asked.map((q) => [q.get("vms"), q]));
  // 이미 물은 VM은 제 끝 점 뒤만, 처음 보는 VM만 5분 창(리뷰 C1 — 쪽 전체를 다시 받지 않음)
  expect(Object.keys(by).sort()).toEqual(["a", "b"]);
  expect(by.a!.get("since")).toBe(String(now - 1_000));
  expect(by.b!.get("since")).toBe(String(now - LIST_WINDOW_MS));
  expect(by.b!.get("limit")).toBe("1");
  // 끝 점에서 5분보다 오래된 점은 버린다.
  expect(out.get("b")!.samples.map((s) => s.t)).toEqual([now - 2_000, now]);
  expect(out.get("a")!.samples.map((s) => s.t)).toEqual([now - 1_000, now]);
});

it("does not hold since back on a VM whose node cannot answer", async () => {
  const now = 10 * 60 * 1000;
  const stuck: VmUsage = { ...row("u", []), usage: "unsupported" };
  const acc = new Map([
    ["a", row("a", [now - 1_000])],
    ["u", stuck],
  ]);
  const asked: URLSearchParams[] = [];
  answerEach([row("a", [now]), stuck], asked);
  await fetchListUsage(["a", "u"], acc, now);
  expect(asked).toHaveLength(1);
  expect(asked[0]!.get("vms")).toBe("a,u");
  expect(asked[0]!.get("since")).toBe(String(now - 1_000));
});

it("asks a VM turned off and on again from the window, not from its old point (review 2)", async () => {
  const now = 30 * 60 * 1000;
  // b의 마지막 점은 20분 전(그 사이 꺼졌다) — a의 since를 끌어내리지 않는다
  const acc = new Map([
    ["a", row("a", [now - 1_000])],
    ["b", row("b", [now - 20 * 60 * 1000])],
  ]);
  const asked: URLSearchParams[] = [];
  answerEach([row("a", [now]), row("b", [now])], asked);
  await fetchListUsage(["a", "b"], acc, now);
  const by = Object.fromEntries(asked.map((q) => [q.get("vms"), q]));
  expect(by.a!.get("since")).toBe(String(now - 1_000));
  expect(by.b!.get("since")).toBe(String(now - LIST_WINDOW_MS));
});
