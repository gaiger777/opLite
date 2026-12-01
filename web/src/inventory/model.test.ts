import i18n from "@/i18n";
import {
  alreadyThere,
  buildInventory,
  CLUSTER,
  dropRefusal,
  kindRoot,
  visibleFolder,
} from "@/inventory/model";
import { folder, folderId } from "@/test/fixtures";

const inv = buildInventory([
  folder("team-a", "workspace"),
  folder("infra", "vm"),
  folder("ceph", "storage"),
]);
const t = i18n.t.bind(i18n);
const TEAM_A = folderId("team-a");
const INFRA = folderId("infra");
const CEPH = folderId("ceph");

it("says why a drop is refused, by place and by kind", () => {
  const vm = { kind: "vm" };
  const net = { kind: "network" };
  const pool = { kind: "storage-pool" };
  // 클러스터(루트)와 공간 묶음 맨 위는 자리 자체가 받지 않는다(종류 까닭이 아니다).
  expect(dropRefusal(t, inv, CLUSTER, [vm])).toBe(
    "Resources cannot sit on the cluster itself — drop onto a folder or a top level",
  );
  expect(dropRefusal(t, inv, kindRoot("workspace"), [vm])).toBe(
    "Only workspaces sit at the top of Workspaces — drop onto a workspace",
  );
  // 한 종류
  expect(dropRefusal(t, inv, CEPH, [vm])).toBe("A VM cannot go in a Storage folder");
  // 종류 트리 맨 위는 그 묶음 이름으로
  expect(dropRefusal(t, inv, kindRoot("vm"), [net])).toBe(
    "A Network cannot go in VMs and templates (top)",
  );
  // 섞였으면 들 수 없는 종류만(맨 앞 것이 아니라)
  expect(dropRefusal(t, inv, INFRA, [vm, net, pool, net])).toBe(
    "Some of the chosen (Network, Storage pool) cannot go in a VM folder",
  );
  expect(dropRefusal(t, inv, INFRA, [vm, net])).toBe(
    "Some of the chosen (Network) cannot go in a VM folder",
  );
  // 공간은 모두 받는다
  expect(dropRefusal(t, inv, TEAM_A, [vm, net, pool])).toBeNull();
});

it("says when everything chosen is already there", () => {
  expect(alreadyThere(t, INFRA, [{ folder: INFRA }])).toBe(i18n.t("folders.reason.already"));
  expect(alreadyThere(t, kindRoot("vm"), [{ folder: null }])).not.toBeNull();
  expect(alreadyThere(t, INFRA, [{ folder: INFRA }, { folder: null }])).toBeNull();
});

it("shows a resource in a folder you cannot see at the top of its kind", () => {
  expect(visibleFolder(inv, INFRA, "vm")).toBe(INFRA);
  expect(visibleFolder(inv, folderId("hidden"), "vm")).toBe("root-vm");
  expect(visibleFolder(inv, folderId("hidden"), "network")).toBe("root-network");
  expect(visibleFolder(inv, null, "storage-pool")).toBe("root-storage");
});
