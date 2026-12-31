import { render, screen } from "@testing-library/react";

import { layoutCluster } from "@/clusterMap/layout";
import { NodeCard, VmCard } from "@/clusterMap/MapCard";
import { toModel } from "@/clusterMap/model";
import { mapNode, mapVm } from "@/test/clusterMap";

it("shows the HA chip only for VMs the map treats as HA", () => {
  const name = () => "n1";
  const { rerender } = render(
    <VmCard
      vm={mapVm(1, "web", "n1", "running", { spec: { ha: true } })}
      nodeName={name}
      progress={null}
    />,
  );
  expect(screen.getByText("HA")).toBeInTheDocument();
  // `ignored`는 타일 이름·HA 레이어처럼 HA가 아니다
  rerender(
    <VmCard
      vm={mapVm(1, "web", "n1", "running", { spec: { ha: { state: "ignored" } as never } })}
      nodeName={name}
      progress={null}
    />,
  );
  expect(screen.queryByText("HA")).toBeNull();
});

it("shows a failed fencing check on the node card with the reason", () => {
  const node = mapNode(1, "n1", {
    status: { fence_check: { at: 1, by: "b", error: "ipmi: timeout" } },
  });
  const model = toModel({ nodes: [node], vms: [] });
  const scene = layoutCluster(model);
  render(<NodeCard node={model.nodes[0]!} item={scene.nodes[0]!} />);
  expect(screen.getByText("fencing check failed: ipmi: timeout")).toBeInTheDocument();
});

it("says on both tiles of a fault tolerant VM which node is active and which is standby", () => {
  const vm = mapVm(1, "web", "n1", "running", {
    status: { ft: { state: { kind: "protected" }, secondary: "n2", replicas: [] } as never },
  });
  const { rerender } = render(<VmCard vm={vm} nodeName={(id) => id ?? "—"} progress={null} />);
  expect(screen.getByText("Active n1 · Standby n2")).toBeInTheDocument();
  expect(screen.getByText("Running")).toBeInTheDocument();
  rerender(<VmCard vm={vm} nodeName={(id) => id ?? "—"} progress={null} copy />);
  expect(screen.getByText("Active n1 · Standby n2")).toBeInTheDocument();
  expect(screen.getByText("Standby")).toBeInTheDocument();
  expect(screen.getByText("In sync")).toBeInTheDocument();
  // 대기 노드는 메모리의 2배를 예약한다
  expect(screen.getByText(/ · 4 GiB$/)).toBeInTheDocument();
});
