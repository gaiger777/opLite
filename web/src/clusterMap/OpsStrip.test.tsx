import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import type { PlacementMove, Task } from "@/api/types";
import { OpsStrip, remember } from "@/clusterMap/OpsStrip";
import { mapNode, mapVm, vmId } from "@/test/clusterMap";
import { mockLists, renderPage } from "@/test/render";

const A = mapNode(1, "n1");
const DOWN = mapNode(2, "n2", { status: { online: false } });
const ha = { spec: { ha: true, power: "running" } } as const;

function recover(n: number, to: string): Task {
  return {
    id: `t${n}`,
    name: `t${n}`,
    revision: 1,
    spec: { op: { kind: "vm-ha-recover", from: DOWN.id }, target: vmId(n), node: to },
    status: { state: "succeeded", error: null, finished_at: Date.now() - 1000 },
  };
}

function strip(vms: ReturnType<typeof mapVm>[]) {
  const onOps = vi.fn();
  const onRun = vi.fn();
  const onStep = vi.fn();
  renderPage(
    <>
      <p>page</p>
      <OpsStrip
        nodes={[A, DOWN]}
        vms={vms}
        placement={null}
        onOps={onOps}
        onRun={onRun}
        onStep={onStep}
        nodeName={(id) => [A, DOWN].find((n) => n.id === id)?.name ?? id}
      />
    </>,
  );
  return { onOps, onRun, onStep };
}

it("lists an HA recovery run with its steps and reports arrows", async () => {
  mockLists({ task: [recover(2, A.id)] });
  const { onOps, onRun, onStep } = strip([
    mapVm(1, "db", DOWN.id, "stopped", ha),
    mapVm(2, "web", A.id, "starting", ha),
  ]);
  const region = await screen.findByRole("region", { name: "Operations in progress" });
  await waitFor(() => expect(region).toHaveTextContent("HA recovery · n2 · 0/2 done"));
  expect(screen.getByRole("button", { name: "db → — · waiting" })).toBeInTheDocument();
  const web = screen.getByRole("button", { name: "web → n1 · starting" });

  await waitFor(() =>
    expect(onOps).toHaveBeenLastCalledWith(
      expect.objectContaining({
        moves: [expect.objectContaining({ kind: "op", vmName: "web", stage: "starting" })],
      }),
    ),
  );
  await userEvent.click(web);
  expect(onStep).toHaveBeenCalledWith(expect.objectContaining({ vmName: "web" }), web);
  await userEvent.click(screen.getByRole("button", { name: /^HA recovery/ }));
  expect(onRun).toHaveBeenCalledWith(
    expect.objectContaining({ key: `ha:${DOWN.id}` }),
    expect.any(HTMLElement),
  );
});

it("draws nothing without operations", async () => {
  mockLists({});
  const { onOps } = strip([mapVm(1, "web", A.id, "running")]);
  await screen.findByText("page");
  expect(screen.queryByRole("region", { name: "Operations in progress" })).toBeNull();
  expect(onOps).not.toHaveBeenCalledWith(expect.objectContaining({ moves: expect.anything() }));
});

it("remembers applied placement moves until their Task is gone", () => {
  const move = (task?: string) =>
    ({ id: "p", vm: vmId(1), from: A.id, to: DOWN.id, task }) as PlacementMove;
  const m = move("t1");
  const one = remember(new Map(), [move(), m], undefined);
  expect([...one.keys()]).toEqual(["t1"]);
  // 다음 회차의 게시판에 없어도 남고, 같으면 그대로
  expect(remember(one, [], [recover(1, A.id)])).toBe(one);
  // Task가 지워지면 뺀다
  expect(remember(one, [], []).size).toBe(0);
});
