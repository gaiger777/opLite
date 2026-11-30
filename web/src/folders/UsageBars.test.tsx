import { render, screen } from "@testing-library/react";

import { UsageBars, usageBars } from "@/folders/UsageBars";
import { expectNoAxeViolations } from "@/test/axe";

const A = "019a0f3c-0000-7000-8009-00000000000a";
const P = "019a0f3c-0000-7000-8009-00000000000b";

const view = {
  folder: A,
  path: "/teamA/prod",
  usage: { vcpus: 4, memory_mib: 4096, disk_bytes: 0, vms: 2 },
  limits: [
    {
      folder: A,
      path: "/teamA/prod",
      quota: { vcpus: 64 },
      usage: { vcpus: 4, memory_mib: 4096, disk_bytes: 0, vms: 2 },
    },
    {
      folder: P,
      path: "/teamA",
      quota: { vcpus: 8, vms: 2 },
      usage: { vcpus: 6, memory_mib: 6144, disk_bytes: 0, vms: 3 },
    },
  ],
  // 자식 상한(64)이 부모(8)보다 커서 부모가 묶는다.
  binding: { vcpus: P, vms: P },
};

it("shows the binding folder's usage and limit, and the parent that binds", async () => {
  expect(usageBars(view)).toEqual([
    { dim: "vcpus", used: 6, limit: 8, boundBy: "/teamA" },
    { dim: "memory_mib", used: 4096 },
    { dim: "disk_bytes", used: 0 },
    { dim: "vms", used: 3, limit: 2, boundBy: "/teamA" },
  ]);
  const { container } = render(<UsageBars view={view} />);
  // 6 / 8 = 75 % — 큰 백분율과 절대값 글, 아직 정상
  const vcpus = screen.getByRole("meter", { name: "vCPUs Used" });
  expect(vcpus).toHaveAttribute("aria-valuenow", "75");
  expect(vcpus).toHaveAttribute("aria-valuetext", "Used 75 %, 6 of 8");
  expect(vcpus).toHaveAttribute("data-level", "ok");
  expect(screen.getAllByText("Limited by /teamA")).toHaveLength(2);
  // VM 수는 상한을 넘었다(상한을 사용량 밑으로 낮췄다): 빗금으로 꽉 찬 막대, 위험, 넘침 글
  const vms = screen.getByRole("meter", { name: "VMs Used" });
  expect(vms).toHaveAttribute("data-level", "danger");
  expect(vms).toHaveAttribute("aria-valuetext", "Used 150 %, 3 of 2, Over the limit, Critical");
  expect(vms.querySelector("[data-part=over]")).not.toBeNull();
  expect(screen.getByText("Over the limit")).toBeInTheDocument();
  await expectNoAxeViolations(container, { disable: ["region"] });
  expect(screen.getAllByText("No limit")).toHaveLength(2);
});

it("shows a backup bytes bar only when backups count or have a limit", () => {
  expect(usageBars(view).some((b) => b.dim === "backup_bytes")).toBe(false);
  const withBackups = {
    ...view,
    usage: { ...view.usage, backup_bytes: 3 * 1024 ** 3 },
    limits: [
      {
        ...view.limits[0]!,
        quota: { backup_bytes: 10 * 1024 ** 3 },
        usage: { ...view.limits[0]!.usage, backup_bytes: 3 * 1024 ** 3 },
      },
    ],
    binding: { backup_bytes: A },
  };
  expect(usageBars(withBackups).find((b) => b.dim === "backup_bytes")).toEqual({
    dim: "backup_bytes",
    used: 3 * 1024 ** 3,
    limit: 10 * 1024 ** 3,
  });
  render(<UsageBars view={withBackups} />);
  expect(screen.getByRole("meter", { name: "Backups Used" })).toBeInTheDocument();
  expect(screen.getByText("3 GiB of 10 GiB")).toBeInTheDocument();
});
