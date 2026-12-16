import type { Node } from "@/api/types";
import i18n from "@/i18n";
import { clock, defaultTarget, eventText, haNodes, overrides, presets } from "@/ha-preview/preview";
import { NODE } from "@/test/fixtures";

const ha = (fence: number, recover: number) => ({
  fencing: "watchdog" as const,
  fence_after_secs: fence,
  recover_after_secs: recover,
});
const node = (id: string, name: string, extra: Partial<Node["status"]> = {}): Node => ({
  ...NODE,
  id,
  name,
  status: { ...NODE.status!, ha: ha(10, 22), ...extra },
});
const NODES = [
  node("1", "svc01"),
  node("2", "svc02"),
  { ...node("w", "wit"), spec: { ...NODE.spec, witness: true } },
  { ...NODE, id: "x", name: "noha" },
];

it("picks HA nodes and prefers a node that is not the leader", () => {
  expect(haNodes(NODES).map((n) => n.name)).toEqual(["svc01", "svc02"]);
  expect(defaultTarget(NODES, "1")).toBe("svc02");
  expect(defaultTarget(NODES, "2")).toBe("svc01");
  expect(defaultTarget([], "1")).toBeUndefined();
});

it("fills cut lengths from the node's own fencing times", () => {
  const list = presets(NODES, "svc02", "1");
  const by = (id: string) => list.find((p) => p.id === id)!.scenario;
  // 펜싱 10초의 절반 → 아무 일 없음, 10~22초 사이 → 같은 노드에서 다시 켬
  expect(by("short")).toEqual({ kind: "link_cut", node: "svc02", back_after_secs: 5 });
  expect(by("middle")).toEqual({ kind: "link_cut", node: "svc02", back_after_secs: 16 });
  expect(by("flap")).toMatchObject({ kind: "flap", cut_secs: 5, times: 3 });
  // 리더 장애는 리더 노드로
  expect(by("leader")).toEqual({ kind: "power_loss", node: "svc01" });
  // 대상이 리더면 리더 카드는 없다
  expect(presets(NODES, "svc01", "1").some((p) => p.id === "leader")).toBe(false);
});

it("sends only the toggles that were changed", () => {
  expect(overrides({ profile: "", power: "", witness: "" })).toEqual({});
  expect(overrides({ profile: "safe", power: "off", witness: "on" })).toEqual({
    profile: "safe",
    power_fencing: false,
    witness: true,
  });
});

it("writes events as sentences", async () => {
  await i18n.changeLanguage("en");
  expect(clock(62)).toBe("1:02");
  expect(
    eventText(i18n.t, {
      at_secs: 22,
      kind: "recover",
      node: "svc02",
      to: "svc01",
      vms: ["db", "web"],
    }),
  ).toBe("db, web from svc02 start on svc01.");
  expect(
    eventText(i18n.t, { at_secs: 0, kind: "shutdown_policy", node: "svc02", reason: "freeze" }),
  ).toContain("stay on this node");
});
