import { render, screen, within } from "@testing-library/react";

import { NODE_CHARTS } from "@/charts/metrics";
import { ChartBasis } from "@/dashboard/ChartBasis";
import { expectNoAxeViolations } from "@/test/axe";

const [CPU, , , NETWORK] = NODE_CHARTS;
const rows = () => screen.getAllByRole("row").map((r) => r.textContent);

it("weights CPU by the cores of each node, and leaves out a node without a value", async () => {
  const parts = [
    { name: "n1", cpus: 8, values: { cpu: 10 } },
    { name: "n2", cpus: 24, values: { cpu: 30 } },
    { name: "n3", cpus: 64, values: { cpu: null } },
  ];
  const { container } = render(
    <ChartBasis spec={CPU!} range="hour" stepMs={15_000} parts={parts} nodes={3} />,
  );
  expect(rows()).toEqual([
    "Now by nodeUseLogical coresCores in use",
    "n110 %80.80",
    "n230 %247.20",
    "n3—64—",
    "Cluster25 %328.00",
  ]);
  await expectNoAxeViolations(container);
});

it("does not call the sum of the busiest nodes the cluster", () => {
  const parts = [{ name: "n1", cpus: 8, values: { net_rx: 1024, net_tx: 2048 } }];
  render(<ChartBasis spec={NETWORK!} range="week" stepMs={5_400_000} parts={parts} nodes={40} />);
  expect(rows()).toEqual(["Average by nodeReceivedSent", "n11 KiB/s2 KiB/s"]);
  const basis = screen.getByRole("region", { name: "How it is calculated" });
  expect(basis).toHaveTextContent("All 40 nodes are counted. Only the 1 with the highest CPU use");
  expect(within(basis).getByText(/averaged over 1.5 h per point/)).toBeInTheDocument();
});
