// 계획 106: VM 상세 개요의 "기밀 VM" 카드 — 켠 VM의 값(앞뒤 8자·복사·확인·계산값 배지), 꺼진 VM은 "켜면 계산됨", 셈하지 못한
// measurement, TDX는 MRCONFIGID와 확인 수단 없음.
import { fireEvent, screen } from "@testing-library/react";

import type { Vm } from "@/api/types";
import { NODE, vm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { ConfidentialCard } from "@/vms/detail/ConfidentialCard";

const MEASUREMENT = "0123456789abcdef".repeat(6);
const HOST_DATA = "f".repeat(64);
const FIRMWARE = "a".repeat(64);

function cvm(status?: Partial<NonNullable<Vm["status"]["confidential"]>>): Vm {
  const v = vm("cvm", status ? "running" : "stopped");
  return {
    ...v,
    spec: { ...v.spec, confidential: status?.tech ?? "sev-snp" },
    status: {
      ...v.status,
      ...(status && {
        confidential: {
          tech: "sev-snp",
          node: NODE.id,
          started_at: 1_800_000_000_000,
          measurement: MEASUREMENT,
          host_data: HOST_DATA,
          firmware_sha256: FIRMWARE,
          vcpus: 4,
          policy: "0x30000",
          verified: true,
          ...status,
        },
      }),
    },
  };
}

const original = Object.getOwnPropertyDescriptor(navigator, "clipboard");
afterEach(() => {
  if (original) {
    Object.defineProperty(navigator, "clipboard", original);
  } else {
    Reflect.deleteProperty(navigator, "clipboard");
  }
});

it("shows the attestation values of a running confidential VM and copies them whole", async () => {
  mockLists({ node: [NODE] });
  const writeText = vi.fn().mockResolvedValue(undefined);
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
  renderPage(<ConfidentialCard vm={cvm({})} />);
  expect(await screen.findByText("SEV-SNP")).toBeInTheDocument();
  expect(screen.getByText("Computed — not yet verified on hardware")).toBeInTheDocument();
  expect(screen.getByText("01234567…89abcdef")).toHaveAttribute("title", MEASUREMENT);
  expect(screen.getByText("HOST_DATA")).toBeInTheDocument();
  expect(screen.getByText("Running as SEV-SNP")).toBeInTheDocument();
  expect(screen.getByText(/policy 0x30000/)).toBeInTheDocument();
  expect(await screen.findByText("node-a")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Copy Launch measurement" }));
  expect(writeText).toHaveBeenCalledWith(MEASUREMENT);
});

it("says the values are computed when a stopped VM starts", async () => {
  mockLists({ node: [NODE] });
  renderPage(<ConfidentialCard vm={cvm()} />);
  expect(await screen.findByText("Computed when the VM starts.")).toBeInTheDocument();
  expect(screen.queryByText("HOST_DATA")).toBeNull();
});

it("shows a measurement it could not compute and that TDX has no host-side check", async () => {
  mockLists({ node: [NODE] });
  renderPage(
    <ConfidentialCard
      vm={cvm({ tech: "tdx", measurement: "", verified: undefined, policy: undefined })}
    />,
  );
  expect(
    await screen.findByText("Not computed (the node could not read the firmware tables)"),
  ).toBeInTheDocument();
  expect(screen.getByText("MRCONFIGID")).toBeInTheDocument();
  expect(screen.getByText("No host-side check (TDX)")).toBeInTheDocument();
});
