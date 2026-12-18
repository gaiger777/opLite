// 배치 규칙 미리보기(계획 120): 서버가 판정한 위반을 문장으로
import { render, screen } from "@testing-library/react";

import { PlacementPreview, type RulePreview } from "@/placement/create/PlacementPreview";
import i18n from "@/i18n";

const v = (name: string, patch: Partial<RulePreview["violations"][number]>) => ({
  vm: name,
  vm_name: name,
  node: "svc01",
  hard: true,
  running: true,
  ...patch,
});

it("says which VMs break the rule and where they would move", () => {
  render(
    <PlacementPreview
      t={i18n.t}
      preview={{
        mode: "auto",
        matched: 4,
        loads_known: true,
        hidden_vms: 1,
        violations: [
          v("web1", { move_to: "svc02" }),
          v("web2", { stays: "pinned" }),
          v("web3", { running: false }),
          v("web4", { hard: false }),
        ],
      }}
    />,
  );
  expect(
    screen.getByText("4 of 4 picked VMs break this rule on their node now (1 can move)."),
  ).toBeInTheDocument();
  expect(screen.getByText("web1 · svc01 → svc02 (optimal placement moves it)")).toBeInTheDocument();
  expect(
    screen.getByText("web2 · svc01 — stays: pinned (optimal placement does not move it)."),
  ).toBeInTheDocument();
  expect(screen.getByText(/web3 · svc01 — stopped/)).toBeInTheDocument();
  expect(
    screen.getByText(/web4 · svc01 — a preferred rule only adds a penalty/),
  ).toBeInTheDocument();
  expect(screen.getByText(/optimal placement live-migrates them/)).toBeInTheDocument();
  expect(screen.getByText("1 VM you cannot see also breaks this rule.")).toBeInTheDocument();
});

it("says nothing moves when every VM follows the rule", () => {
  render(
    <PlacementPreview
      t={i18n.t}
      preview={{ mode: "off", matched: 2, loads_known: false, hidden_vms: 0, violations: [] }}
    />,
  );
  expect(
    screen.getByText("The 2 VMs this rule picks already follow it. Nothing moves."),
  ).toBeInTheDocument();
});
