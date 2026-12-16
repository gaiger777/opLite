// 계획 116: 시뮬레이션 상황 카드 — 지금 클러스터 값으로 채우기, 결과 문장, 바꿔 보기(화면 없이)
import i18n from "@/i18n";
import type { SimStepResult } from "@/capacity/api";
import { clusterFacts, resultSentences, scenarioDefaults, tweaks } from "@/capacity/scenarios";
import { FAIL_B } from "@/test/capacity";
import { NODE, vm } from "@/test/fixtures";

const t = i18n.getFixedT("en");
const A = { ...NODE, id: "n1", name: "node-a" };
const B = { ...NODE, id: "n2", name: "node-b" };
const C = { ...NODE, id: "n3", name: "node-c" };
const on = (name: string, node: string, memory = 4096, ha = true) => {
  const v = vm(name, "running");
  return {
    ...v,
    id: name === "db1" ? "v1" : v.id,
    spec: { ...v.spec, memory_mib: memory, ha, cpu: { sockets: 1, cores: 4, model: "host" } },
    status: { ...v.status, node },
  };
};

it("fills the cards from the cluster: busiest node and the usual VM size", () => {
  const f = clusterFacts(
    [A, B, C],
    [on("a", "n2"), on("b", "n2", 8192), on("c", "n1", 2048, false)],
  );
  expect(f.hosts.map((h) => h.name)).toEqual(["node-b", "node-a", "node-c"]);
  expect(f).toMatchObject({ vcpus: 4, memoryGib: 4, ha: true });
  expect(scenarioDefaults("fail", f)).toEqual({ kind: "fail", nodes: ["node-b"], tag: "" });
  expect(scenarioDefaults("add_vms", f)).toMatchObject({
    count: "5",
    vcpus: "4",
    memoryGib: "4",
    ha: "*",
  });
  expect(scenarioDefaults("drain", f)).toEqual({ kind: "drain", node: "node-b" });
  // 다른 노드로, 둘이 함께
  expect(tweaks(scenarioDefaults("fail", f), f).map((x) => x.id)).toEqual([
    "fail-node-a",
    "fail-node-c",
    "fail-two",
  ]);
});

it("says what happens after a node failure in sentences", () => {
  const f = clusterFacts([A, B], [on("db1", "n2", 2048)]);
  const lines = resultSentences(t, FAIL_B.steps[0] as SimStepResult, scenarioDefaults("fail", f), [
    on("db1", "n2", 2048),
  ]);
  expect(lines).toEqual([
    "If node node-b fails, 1 of 2 HA VMs start on other nodes (node-a 1) and 1 cannot start — no room.",
    "The VMs that cannot start need 2 GiB of memory in all — the other nodes need that much more room to start them all.",
    "1 VM that is not HA (or set to stay off) stays off.",
    "Memory overflows on node-a (overcommitted) — it can slow down or run out of memory.",
  ]);
});
