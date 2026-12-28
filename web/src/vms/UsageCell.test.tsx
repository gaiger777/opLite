import { render } from "@testing-library/react";
import { expect, it } from "vitest";

import type { VmUsage } from "@/dashboard/usage";
import { vm } from "@/test/fixtures";
import { UsageCell } from "@/vms/UsageCell";
import type { GuestInfoResponse } from "@/vms/guest";

const GiB = 1024 ** 3;
const web = vm("web", "running");
// 할당(1 GiB)보다 큰 노드 사용량: QEMU의 몫과 내결함성 사본
const usage = {
  vm: web.id,
  name: "web",
  phase: "running",
  usage: "ok",
  alloc: { vcpus: 1, memory_mib: 1024, disk_bytes: 0 },
  samples: [{ t: 1, cpu: 1, mem_rss_mib: 1725 }],
} as unknown as VmUsage;
const answered = {
  state: "answered",
  info: { collected_at: 1, metrics: { mem_total: GiB, mem_available: GiB / 4 } },
} as unknown as GuestInfoResponse;

it("shows the guest percentage beside the node use, and no percentage without an agent", () => {
  const cell = (guest?: GuestInfoResponse) =>
    render(<UsageCell vm={web} usage={usage} guest={guest} resource="mem" />).container;
  expect(cell(answered)).toHaveTextContent("75 %node 1.7 GiB");
  for (const guest of [undefined, { state: "no_agent" } as GuestInfoResponse]) {
    const text = cell(guest).textContent;
    expect(text).toContain("node 1.7 GiB");
    expect(text).not.toContain("%");
  }
});
