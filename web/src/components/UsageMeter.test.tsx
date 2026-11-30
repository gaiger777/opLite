import { render, screen, within } from "@testing-library/react";

import { meterLevel, percentText, UsageMeter } from "@/components/UsageMeter";
import { expectNoAxeViolations } from "@/test/axe";

it("turns a value into a percentage and a level (80 % warning, 95 % critical)", () => {
  expect(percentText(1, 4)).toBe("25 %");
  expect(percentText(1, 1000)).toBe("<1 %");
  expect(percentText(0, 10)).toBe("0 %");
  expect(percentText(3, 0)).toBe("—");
  expect(meterLevel({ value: 79, total: 100 })).toBe("ok");
  expect(meterLevel({ value: 80, total: 100 })).toBe("warn");
  expect(meterLevel({ value: 95, total: 100 })).toBe("danger");
  // 한도 배수(공유 vCPU ×4): 200 %는 정상, 320 %부터 주의
  expect(meterLevel({ value: 2, total: 1, limit: 4 })).toBe("ok");
  expect(meterLevel({ value: 3.2, total: 1, limit: 4 })).toBe("warn");
  // 전체가 0인데 값이 있으면 위험
  expect(meterLevel({ value: 1, total: 0 })).toBe("danger");
});

it("draws one bar per value with its name, a big percentage and the amount", async () => {
  const { container } = render(
    <UsageMeter
      label="Memory"
      rows={[
        { name: "Allocated", value: 512, total: 2048, text: "512 MiB / 2 GiB" },
        { name: "Used", value: 1900, total: 2048, text: "1.9 GiB / 2 GiB" },
      ]}
      note="hugepages 1 GiB"
    />,
  );
  const allocated = screen.getByRole("meter", { name: "Memory Allocated" });
  expect(allocated).toHaveAttribute("aria-valuenow", "25");
  expect(allocated).toHaveAttribute("aria-valuetext", "Allocated 25 %, 512 MiB / 2 GiB");
  expect(within(allocated).getByText("25 %")).toBeInTheDocument();
  expect(within(allocated).getByText("512 MiB / 2 GiB")).toBeInTheDocument();
  // 93 %는 주의: 색과 함께 글
  const used = screen.getByRole("meter", { name: "Memory Used" });
  expect(used).toHaveAttribute("data-level", "warn");
  expect(within(used).getByText("Warning")).toBeInTheDocument();
  expect(screen.getByText("Memory")).toBeInTheDocument();
  expect(screen.getByText("hugepages 1 GiB")).toBeInTheDocument();
  await expectNoAxeViolations(container, { disable: ["region"] });
});

it("fills an overcommitted bar with hatching and says by how much", async () => {
  const { container } = render(
    <UsageMeter
      size="sm"
      hideLabel
      label="CPU of node-a"
      rows={[
        { name: "Allocated", value: 6, total: 4, text: "6 / 4", limit: 4 },
        { name: "Memory", value: 3, total: 2 },
        // 사용률처럼 100 %를 넘을 수 있는 값은 넘침 글 없이 수준만
        { name: "Used", value: 1200, total: 1000, overText: "" },
      ]}
    />,
  );
  expect(screen.queryByText("CPU of node-a")).toBeNull();
  const cpu = screen.getByRole("meter", { name: "CPU of node-a Allocated" });
  expect(cpu).toHaveAttribute("data-level", "ok");
  expect(cpu).toHaveAttribute("aria-valuenow", "100");
  expect(cpu.querySelector("[data-part=over]")).not.toBeNull();
  expect(within(cpu).getByText("×1.5 overcommitted")).toBeInTheDocument();
  const memory = screen.getByRole("meter", { name: "CPU of node-a Memory" });
  expect(memory).toHaveAttribute("data-level", "danger");
  expect(memory).toHaveAttribute("aria-valuetext", "Memory 150 %, ×1.5 overcommitted, Critical");
  const use = screen.getByRole("meter", { name: "CPU of node-a Used" });
  expect(use).toHaveAttribute("aria-valuetext", "Used 120 %, Critical");
  expect(within(use).queryByText(/overcommitted/)).toBeNull();
  // 작은 것: 절대값 글은 아래 한 줄
  expect(screen.getByText("Allocated 6 / 4")).toHaveAttribute("title", "Allocated 6 / 4");
  await expectNoAxeViolations(container, { disable: ["region"] });
});
