import { builtinPrivileges, kindPrivilege, Permissions, PRIVILEGES } from "@/auth/permissions";

const A = "019a0f3c-0000-7000-8009-00000000000a";
const B = "019a0f3c-0000-7000-8009-00000000000b";
const VM = "019a0f3c-0000-7000-8000-000000000001";

const mine = {
  all: false,
  root: [],
  root_contents: [],
  folders: { [A]: ["system.read", "inventory.folder", "inventory.move", "permission.modify"] },
  contents: { [A]: ["system.read", "vm.create", "vm.power", "inventory.move"] },
  objects: [{ kind: "vm", id: VM, privileges: ["system.read", "vm.console"] }],
};

it("mirrors the server's builtin roles and kind privileges", () => {
  expect(builtinPrivileges("admin")).toEqual(PRIVILEGES);
  expect(builtinPrivileges("none")).toEqual([]);
  expect(builtinPrivileges("viewer")).toEqual(["system.read", "cluster.read", "alert.read"]);
  expect(kindPrivilege("write", "vm")).toBe("vm.config");
  expect(kindPrivilege("read", "folder")).toBe("system.read");
  expect(kindPrivilege("read", "group")).toBe("cluster.admin");
  expect(kindPrivilege("read", "node")).toBe("cluster.read");
  // VMware 이전·VM 내보내기(계획 72): vm.export는 operator에 없다.
  expect(builtinPrivileges("operator")).not.toContain("vm.export");
  // 백업 잠금(계획 78): backup.lock은 내장 admin에만 있다.
  expect(PRIVILEGES.at(-14)).toBe("backup.lock");
  expect(PRIVILEGES.at(-15)).toBe("vm.export");
  expect(builtinPrivileges("operator")).not.toContain("backup.lock");
  // AI 도우미(계획 84): assistant.use는 admin·operator에 있고 viewer에는 없다.
  expect(PRIVILEGES.at(-13)).toBe("assistant.use");
  // 볼륨 붙이기·떼기(계획 88): vm.disk는 operator에 있다.
  expect(PRIVILEGES.at(-12)).toBe("vm.disk");
  // 흐름(계획 89): network.flows는 operator에 있고 viewer에는 없다.
  expect(PRIVILEGES.at(-11)).toBe("network.flows");
  // 클러스터 사이 옮기기(계획 90): vm.fleet_move는 operator·viewer에 없다.
  expect(PRIVILEGES.at(-10)).toBe("vm.fleet_move");
  // GPU 쓰기(계획 94): gpu.use는 operator에 있고 viewer에는 없다.
  expect(PRIVILEGES.at(-9)).toBe("gpu.use");
  // 호스트 폴더(계획 101): 서버 차례대로 마지막 셋. node_group.assign만 operator에 있다.
  expect(PRIVILEGES.slice(-8, -5)).toEqual(["node_group.assign", "node.maintain", "node.power"]);
  // 컨테이너 만들기(계획 175): vm.container는 admin에만 있다.
  expect(PRIVILEGES.at(-4)).toBe("vm.container");
  expect(builtinPrivileges("operator")).not.toContain("vm.container");
  // USB 장치(계획 187): usb.use는 admin에만 있다.
  expect(PRIVILEGES.at(-3)).toBe("usb.use");
  expect(builtinPrivileges("operator")).not.toContain("usb.use");
  // 공유 폴더 붙이기(계획 194): share.use가 마지막이고 operator에도 있다.
  expect(PRIVILEGES.at(-2)).toBe("share.use");
  // 버킷의 접근 키(계획 195): 내장 operator에도 있다.
  expect(PRIVILEGES.at(-1)).toBe("bucket.keys");
  expect(builtinPrivileges("operator")).toContain("bucket.keys");
  expect(builtinPrivileges("operator")).toContain("share.use");
  expect(builtinPrivileges("viewer")).not.toContain("share.use");
  // 감사 읽기(계획 151): audit.read는 admin과 auditor에만 있다. auditor는 viewer에 그것만 더한 것이다.
  expect(PRIVILEGES.at(-5)).toBe("audit.read");
  expect(builtinPrivileges("operator")).not.toContain("audit.read");
  expect(builtinPrivileges("auditor")).toEqual([...builtinPrivileges("viewer"), "audit.read"]);
  expect(builtinPrivileges("operator")).toContain("node_group.assign");
  expect(builtinPrivileges("operator")).not.toContain("node.maintain");
  expect(builtinPrivileges("operator")).not.toContain("node.power");
  expect(builtinPrivileges("operator")).toContain("gpu.use");
  expect(builtinPrivileges("viewer")).not.toContain("gpu.use");
  expect(builtinPrivileges("operator")).not.toContain("vm.fleet_move");
  expect(builtinPrivileges("viewer")).not.toContain("vm.fleet_move");
  expect(builtinPrivileges("operator")).toContain("network.flows");
  expect(builtinPrivileges("viewer")).not.toContain("network.flows");
  expect(builtinPrivileges("operator")).toContain("vm.disk");
  expect(builtinPrivileges("viewer")).not.toContain("vm.disk");
  expect(builtinPrivileges("operator")).toContain("assistant.use");
  expect(builtinPrivileges("viewer")).not.toContain("assistant.use");
  expect(kindPrivilege("read", "vmware-source")).toBe("cluster.read");
  expect(kindPrivilege("write", "vmware-source")).toBe("cluster.admin");
  expect(kindPrivilege("read", "vmware-migration")).toBe("system.read");
  expect(kindPrivilege("read", "vmware-vm")).toBe("system.read");
  expect(kindPrivilege("read", "vm-export")).toBe("system.read");
  expect(kindPrivilege("write", "vm-export")).toBe("vm.export");
  expect(kindPrivilege("operate", "vm-export")).toBe("vm.export");
  // 선언형 적용 묶음(계획 73): 읽기 system.read, 쓰기는 기본(cluster.admin — 적용이 단계마다 본다)
  expect(kindPrivilege("read", "apply-set")).toBe("system.read");
  expect(kindPrivilege("write", "apply-set")).toBe("cluster.admin");
});

it("answers per folder and per object from /permissions/mine", () => {
  const p = new Permissions(mine);
  // 루트에는 아무것도 없다(폴더 사용자).
  expect(p.has("cluster.read")).toBe(false);
  expect(p.reads("node")).toBe(false);
  // 객체마다 거르는 종류는 늘 읽는다(서버가 거른다).
  expect(p.reads("vm")).toBe(true);
  expect(p.has("inventory.folder", { type: "folder", id: A })).toBe(true);
  expect(p.has("inventory.folder", { type: "folder", id: B })).toBe(false);
  expect(p.has("vm.power", { type: "object", kind: "vm", id: VM, folder: A })).toBe(true);
  expect(p.has("vm.power", { type: "object", kind: "vm", id: VM, folder: null })).toBe(false);
  // 객체 grant는 폴더와 상관없이 더해진다.
  expect(p.has("vm.console", { type: "object", kind: "vm", id: VM, folder: null })).toBe(true);
  expect(p.has("vm.console", { type: "object", kind: "vm", id: "other", folder: A })).toBe(false);
  // 새로 둘 객체(id 없음)는 그 폴더 안의 권한이다.
  expect(p.has("vm.create", { type: "object", kind: "vm", folder: A })).toBe(true);
  expect(p.anywhere("vm.create")).toBe(true);
  expect(p.anywhere("vm.delete")).toBe(false);
  expect(p.foldersWith("vm.create")).toEqual([A]);
});

it("treats a folder it does not know (made after reading) like the root contents", () => {
  const p = new Permissions({ ...mine, root_contents: ["system.read", "vm.power"] });
  expect(p.has("vm.power", { type: "object", kind: "vm", id: VM, folder: B })).toBe(true);
});

it("gives everything to a global admin and the role's privileges everywhere otherwise", () => {
  const admin = new Permissions({ ...mine, all: true });
  expect(admin.has("cluster.admin")).toBe(true);
  expect(admin.has("vm.delete", { type: "folder", id: B })).toBe(true);
  const operator = Permissions.fromRole("operator");
  expect(operator.has("vm.power", { type: "object", kind: "vm", id: VM, folder: A })).toBe(true);
  expect(operator.can("write", "network")).toBe(false);
  expect(operator.can("write", "vm")).toBe(true);
  expect(Permissions.fromRole("none").anywhere("system.read")).toBe(false);
});

// 계획 101: 노드 목록은 루트 `cluster.read`가 없어도 위임받은 것이 있을 수 있으면 묻는다(서버가 거른다).
it("lists nodes for people with delegated folders or node grants", () => {
  const HOSTS = "019a0f3c-0000-7000-8009-0000000000c1";
  const NODE = "019a0f3c-0000-7000-8000-0000000000d1";
  const empty = { all: false, root: [], root_contents: [], folders: {}, contents: {}, objects: [] };
  expect(Permissions.fromRole("viewer").lists("node")).toBe(true);
  expect(new Permissions(empty).lists("node")).toBe(false);
  // 다른 종류는 `reads` 그대로
  expect(new Permissions(empty).lists("settings")).toBe(false);
  const delegated = new Permissions({
    ...empty,
    contents: { [HOSTS]: ["system.read", "node.maintain"] },
  });
  expect(delegated.lists("node")).toBe(true);
  expect(delegated.reads("node")).toBe(false);
  expect(
    delegated.has("node.maintain", { type: "object", kind: "node", id: NODE, folder: HOSTS }),
  ).toBe(true);
  expect(delegated.has("node.maintain", { type: "object", kind: "node", id: NODE })).toBe(false);
  const direct = new Permissions({
    ...empty,
    objects: [{ kind: "node", id: NODE, privileges: ["system.read", "node.power"] }],
  });
  expect(direct.lists("node")).toBe(true);
  expect(direct.has("node.power", { type: "object", kind: "node", id: NODE })).toBe(true);
});

// 계획 102: 루트(폴더 없음)의 네트워크·풀은 공간 구성원에게 공용(`shared`). 폴더 안의 것·새로 둘 것에는 붙지 않는다.
it("adds shared privileges to root networks and pools for space members", () => {
  const NET = "019a0f3c-0000-7000-8000-0000000000e1";
  const member = new Permissions({
    ...mine,
    shared: {
      network: ["system.read", "network.assign"],
      "storage-pool": ["system.read"],
    },
  });
  expect(member.has("network.assign", { type: "object", kind: "network", id: NET })).toBe(true);
  expect(member.has("network.config", { type: "object", kind: "network", id: NET })).toBe(false);
  expect(member.has("system.read", { type: "object", kind: "storage-pool", id: NET })).toBe(true);
  expect(
    member.has("network.assign", { type: "object", kind: "network", id: NET, folder: B }),
  ).toBe(false);
  expect(member.has("network.assign", { type: "object", kind: "network" })).toBe(false);
  expect(member.anywhere("network.assign")).toBe(true);
  expect(new Permissions(mine).anywhere("network.assign")).toBe(false);
});
