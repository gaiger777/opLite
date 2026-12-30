// 계획 106: 노드 개요의 "기밀 컴퓨팅" 카드 — 기술마다 상태 칩·자리·펌웨어, disabled 까닭, TDX quote 서비스 없음 경고.
import { render, screen } from "@testing-library/react";

import type { Node } from "@/api/types";
import { TooltipProvider } from "@/components/ui/tooltip";
import { NodeConfidentialCard } from "@/nodes/NodeConfidentialCard";
import { NODE } from "@/test/fixtures";

function node(confidential?: Node["status"]["confidential"]): Node {
  return { ...NODE, status: { ...NODE.status, confidential } };
}

it("shows each technology with its state, slots, firmware and reason", () => {
  render(
    <NodeConfidentialCard
      node={node({
        sev_snp: {
          state: "ready",
          slots: 509,
          firmware: "/usr/share/edk2/ovmf/OVMF.amdsev.fd",
          firmware_sha256: "c".repeat(64),
        },
        tdx: { state: "disabled", reason: "kvm_intel tdx is off (boot with kvm_intel.tdx=1)" },
      })}
    />,
    { wrapper: TooltipProvider },
  );
  expect(screen.getByRole("heading", { name: "Confidential computing" })).toBeInTheDocument();
  expect(screen.getByText("Ready")).toBeInTheDocument();
  expect(screen.getByText("509 slots")).toBeInTheDocument();
  expect(screen.getByText(/Firmware \/usr\/share\/edk2\/ovmf\/OVMF.amdsev.fd/)).toBeInTheDocument();
  expect(screen.getByText("· cccccccc…cccccccc")).toBeInTheDocument();
  expect(screen.getByText("Not set up")).toBeInTheDocument();
  expect(screen.getByText("kvm_intel tdx is off (boot with kvm_intel.tdx=1)")).toBeInTheDocument();
  expect(screen.queryByText(/No quote service/)).toBeNull();
});

it("warns when TDX is ready without a quote service and draws nothing without capabilities", () => {
  const { unmount } = render(
    <NodeConfidentialCard
      node={node({ sev_snp: { state: "unsupported" }, tdx: { state: "ready" } })}
    />,
    { wrapper: TooltipProvider },
  );
  expect(screen.getByText("Not supported")).toBeInTheDocument();
  expect(screen.getByText(/No quote service \(QGS\) is set/)).toBeInTheDocument();
  unmount();
  const { container } = render(<NodeConfidentialCard node={node()} />);
  expect(container).toBeEmptyDOMElement();
});
