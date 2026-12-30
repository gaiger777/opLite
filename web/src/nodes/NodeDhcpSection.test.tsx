import { render, screen } from "@testing-library/react";
import { TooltipProvider } from "@/components/ui/tooltip";

import { NodeDhcpSection } from "@/nodes/NodeDhcpSection";
import { NODE } from "@/test/fixtures";

// 계획 107-3: 노드의 내장 DHCP 상태(`status.dhcp`) — 기능 `kernel-dhcp`를 알린 노드만
it("shows how many taps the node's built-in DHCP serves and the taps it could not open", () => {
  const { rerender } = render(<NodeDhcpSection node={NODE} />, { wrapper: TooltipProvider });
  expect(screen.queryByRole("heading", { name: "Built-in DHCP" })).not.toBeInTheDocument();
  rerender(
    <NodeDhcpSection node={{ ...NODE, status: { ...NODE.status, features: ["kernel-dhcp"] } }} />,
  );
  expect(screen.getByRole("heading", { name: "Built-in DHCP" })).toBeInTheDocument();
  expect(screen.getByText("OK")).toBeInTheDocument();
  expect(screen.getByText(/Answering on 0 VM taps/)).toBeInTheDocument();
  rerender(
    <NodeDhcpSection
      node={{
        ...NODE,
        status: {
          ...NODE.status,
          features: ["kernel-dhcp"],
          dhcp: { serving: 1, errors: ["tap0a1b2c3d: Operation not permitted"] },
        },
      }}
    />,
  );
  expect(screen.getByText("Errors")).toBeInTheDocument();
  expect(screen.getByText(/Answering on 1 VM tap$/)).toBeInTheDocument();
  expect(screen.getByText("tap0a1b2c3d: Operation not permitted")).toBeInTheDocument();
});
