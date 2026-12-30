// VM 상세의 다른 클러스터로 옮기는 중(계획 90-9): 단계 줄·디스크 복사 바이트·`in_doubt`·받는 중·멈춘 VM의 옮기기 단추
import { screen, within } from "@testing-library/react";

import type { Node, Task, Vm } from "@/api/types";
import { NODE, task, vm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { VmDetailPage } from "@/vms/VmDetailPage";

const NODES: Node[] = [
  { ...NODE, id: "n1", name: "node-a", status: { ...NODE.status, features: ["fleet-migrate"] } },
];

function moving(state: NonNullable<Vm["status"]["fleet_move"]>["state"]): Vm {
  const v = vm("web", "migrating");
  return {
    ...v,
    status: {
      ...v.status,
      fleet_move: { remote: "b", cluster: "busan", task: "t-fleet", state, started_at: 1 },
    },
  };
}

function open(v: Vm, tasks: Task[] = []) {
  mockLists({ vm: [v], node: NODES, task: tasks });
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: `/vms/${v.name}` });
}

it("shows the live move stages with the disk copy progress", async () => {
  const copying: Task = {
    ...task("t-fleet", "vm-fleet-migrate", moving("copying").id),
    status: {
      state: "running",
      error: null,
      progress: { stage: "copying-disks", done_bytes: 1024 ** 3, total_bytes: 4 * 1024 ** 3 },
    },
  };
  open(moving("copying"), [copying]);
  expect(await screen.findByText("Moving to cluster busan")).toBeInTheDocument();
  const stages = screen.getByRole("list", { name: "Move stages" });
  const items = within(stages).getAllByRole("listitem");
  expect(items.map((i) => i.textContent)).toEqual([
    "✓ Reserving",
    "›Copying disks",
    "›Moving memory",
    "›Committing",
    "›Cleaning up",
  ]);
  expect(items[1]).toHaveAttribute("aria-current", "step");
  expect(screen.getByText(/25%/)).toBeInTheDocument();
  // 옮기는 중에는 다른 동작을 막는다
  expect(screen.getByRole("button", { name: "Migrate" })).toHaveAttribute("aria-disabled", "true");
});

it("drops the memory stage for a powered-off move", async () => {
  const v = {
    ...moving("committing"),
    status: { ...moving("committing").status, phase: "stopped" as const },
  };
  open(v, [
    { ...task("t-fleet", "vm-fleet-move", v.id), status: { state: "running", error: null } },
  ]);
  const stages = await screen.findByRole("list", { name: "Move stages" });
  expect(within(stages).getAllByRole("listitem")).toHaveLength(4);
  expect(within(stages).getByText("Committing").closest("[role=listitem]")).toHaveAttribute(
    "aria-current",
    "step",
  );
});

it("says an in-doubt move doesn't run anywhere and links to resolving it", async () => {
  open(moving("in-doubt"));
  expect(
    await screen.findByText(
      "Move to busan is in doubt — the source is paused, and the VM may be running in the target.",
    ),
  ).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "Resolve" })).toHaveAttribute("href", "/fleet/moves");
});

it("lets a stopped VM open the move dialog when it can go to another cluster", async () => {
  open(vm("web", "stopped"));
  const button = await screen.findByRole("button", { name: "Migrate" });
  expect(button).not.toHaveAttribute("aria-disabled", "true");
});
