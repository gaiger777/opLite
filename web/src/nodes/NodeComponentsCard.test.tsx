// 계획 143-5: 노드 개요의 "구성 요소 판" 카드 — 정한 차례로 이름과 판, 판이 없으면 그리지 않음.
import { render, screen } from "@testing-library/react";

import type { Node } from "@/api/types";
import { NodeComponentsCard } from "@/nodes/NodeComponentsCard";
import { NODE } from "@/test/fixtures";

function node(components?: Record<string, string>): Node {
  return { ...NODE, status: { ...NODE.status, components } };
}

it("lists each reported component with its version in a fixed order", () => {
  render(
    <NodeComponentsCard
      node={node({ redb: "4.4.0", kernel: "6.12.0-55.el10", qemu: "9.2.0", orbivisord: "1.4.0" })}
    />,
  );
  expect(screen.getByRole("heading", { name: "Component versions" })).toBeInTheDocument();
  const terms = screen.getAllByRole("term").map((el) => el.textContent);
  expect(terms).toEqual(["orbivisord", "QEMU", "Kernel", "redb"]);
  expect(screen.getByText("6.12.0-55.el10")).toBeInTheDocument();
  expect(screen.getByText("9.2.0")).toBeInTheDocument();
});

it("draws nothing when the node reports no versions", () => {
  const { container } = render(<NodeComponentsCard node={node()} />);
  expect(container).toBeEmptyDOMElement();
});
