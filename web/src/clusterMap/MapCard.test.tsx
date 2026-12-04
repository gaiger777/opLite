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
