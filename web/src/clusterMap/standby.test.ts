import { layoutCluster } from "@/clusterMap/layout";
import { mapLabels } from "@/clusterMap/labels";
import { toModel } from "@/clusterMap/model";
import i18n from "@/i18n";
import { mapNode } from "@/test/clusterMap";

const on = mapNode(1, "n1");
const asleep = mapNode(2, "n2", { status: { online: false }, spec: { maintenance: true } });
const dead = mapNode(3, "n3", { status: { online: false } });

it("draws a node in standby as standby, not as an offline failure (plan 93-7)", () => {
  const model = toModel({ nodes: [on, asleep, dead], vms: [], standby: new Set([asleep.id]) });
  expect(model.nodes.find((n) => n.id === asleep.id)?.standby).toBe(true);
  expect(model.nodes.find((n) => n.id === dead.id)?.standby).toBe(false);
  const scene = layoutCluster(model);
  const tags = (id: string) => scene.nodes.find((n) => n.id === id)?.tags;
  expect(tags(asleep.id)).toContain("standby");
  expect(tags(asleep.id)).not.toContain("offline");
  expect(tags(dead.id)).toContain("offline");
  const labels = mapLabels(i18n.getFixedT("en"), model, scene);
  expect(labels.get(`node:${asleep.id}`)).toMatch(/^Node n2, standby, maintenance, /);
  expect(labels.get(`node:${dead.id}`)).toMatch(/offline/);
});

it("keeps the old picture without power phases", () => {
  const scene = layoutCluster(toModel({ nodes: [asleep], vms: [] }));
  expect(scene.nodes[0]?.tags).toContain("offline");
});
