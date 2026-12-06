import { render } from "@testing-library/react";

import { FlowGraph } from "@/flows/FlowGraph";
import type { Graph, GraphBox } from "@/flows/model";

const box = (id: string, rank: number): GraphBox => ({
  id,
  kind: "group",
  label: id,
  vms: [id],
  count: 1,
  rank,
});

/** 선이 지나는 y 값들(경로의 수 중 홀수 번째 자리 — `M x,y`·`H x`·`V y`·`Q x,y x,y`에서 y만) */
function ys(d: string): number[] {
  const out: number[] = [];
  for (const [, cmd, args] of d.matchAll(/([MCQHV])([^MCQHV]*)/g)) {
    const n = (args ?? "").split(/[ ,]+/).filter(Boolean).map(Number);
    if (cmd === "V") out.push(...n);
    else if (cmd !== "H") out.push(...n.filter((_, i) => i % 2 === 1));
  }
  return out;
}

describe("FlowGraph", () => {
  // 계획 89-9 실험실: 한 줄로 선 web → app → db에서 web → db(막힘) 선이 app 상자 밑으로 지나 보이지 않았다.
  it("routes an edge that skips a column below the boxes, not through them", () => {
    const graph: Graph = {
      boxes: [box("web", 0), box("app", 1), box("db", 2)],
      edges: [
        { from: "web", to: "app", services: ["TCP 8080"], count: 10, denied: false },
        { from: "app", to: "db", services: ["TCP 5432"], count: 10, denied: false },
        { from: "web", to: "db", services: ["TCP 5432"], count: 2, denied: true },
      ],
      groupsOnly: false,
    };
    const { container } = render(<FlowGraph graph={graph} />);
    const paths = [...container.querySelectorAll("svg path[fill='none']")];
    expect(paths).toHaveLength(3);
    const skip = paths.find((p) => p.getAttribute("stroke-dasharray"))!;
    const boxBottom = Math.max(
      ...[...container.querySelectorAll("svg rect")].map((r) => Number(r.getAttribute("height"))),
    );
    // 밑으로 내려가 상자들 아래를 지난다
    expect(Math.max(...ys(skip.getAttribute("d")!))).toBeGreaterThan(boxBottom);
    // 바로 옆 단으로 가는 선은 그대로 상자 높이 안
    const near = paths.filter((p) => p !== skip);
    for (const p of near) {
      expect(Math.max(...ys(p.getAttribute("d")!))).toBeLessThanOrEqual(boxBottom);
    }
    // 밑으로 지나는 선이 보이도록 그림 높이가 늘었다
    const [, , , vh] = container
      .querySelector("svg")!
      .getAttribute("viewBox")!
      .split(" ")
      .map(Number);
    expect(vh).toBeGreaterThan(Math.max(...ys(skip.getAttribute("d")!)));
  });
});
