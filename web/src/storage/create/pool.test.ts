// 풀 만들기 요청 고정물(만들기 개편 설계 §15): 옛 서랍이 보낸 본문(바꾸기 전 `PoolsPage.test`의 단언)과 같은 바이트.
import { pool } from "@/test/fixtures";
import {
  emptyPoolForm,
  type PoolForm,
  poolErrors,
  poolFormFrom,
  poolRequest,
  POOL_PRESETS,
  withKind,
} from "@/storage/create/pool";

const base = (extra: Partial<PoolForm>): PoolForm => ({ ...emptyPoolForm(), ...extra });
const NODES = ["n1", "n2"];
const json = (form: PoolForm) => JSON.stringify(poolRequest(form, NODES));

it.each<[string, Partial<PoolForm>, string]>([
  [
    "dir on chosen nodes",
    { name: "fast", path: "/srv/fast", nodes: ["n2"] },
    '{"name":"fast","spec":{"backend":{"kind":"dir","path":"/srv/fast"},"nodes":["n2"]}}',
  ],
  [
    "shared dir",
    { name: "shared", path: "/mnt/vm", shared: true },
    '{"name":"shared","spec":{"backend":{"kind":"dir","path":"/mnt/vm"},"nodes":[],"shared":true}}',
  ],
  [
    "nfs without options (shared ignored)",
    { name: "nas", kind: "nfs", nfsServer: "fd00::5", nfsExport: "/srv/vm", shared: true },
    '{"name":"nas","spec":{"backend":{"kind":"nfs","server":"fd00::5","export":"/srv/vm"},"nodes":[]}}',
  ],
  [
    "nfs with options and backups",
    {
      name: "nas",
      kind: "nfs",
      nfsServer: "nas.lan",
      nfsExport: "/srv/vm",
      nfsOptions: "vers=4.2,hard",
      backups: true,
    },
    '{"name":"nas","spec":{"backend":{"kind":"nfs","server":"nas.lan","export":"/srv/vm","options":"vers=4.2,hard"},"nodes":[],"backups":true}}',
  ],
  [
    "lvm-thin (shared and backups ignored)",
    { name: "fast", kind: "lvm-thin", vg: "vg0", thinpool: "tp", shared: true, backups: true },
    '{"name":"fast","spec":{"backend":{"kind":"lvm-thin","vg":"vg0","thinpool":"tp"},"nodes":[]}}',
  ],
  [
    "zfs",
    { name: "tank", kind: "zfs", dataset: "tank/opl" },
    '{"name":"tank","spec":{"backend":{"kind":"zfs","dataset":"tank/opl"},"nodes":[]}}',
  ],
  [
    "rbd plain",
    { name: "ceph", kind: "rbd", cephPool: "rbd" },
    '{"name":"ceph","spec":{"backend":{"kind":"rbd","pool":"rbd"},"nodes":[]}}',
  ],
  [
    "rbd with namespace, user and conf",
    {
      name: "ceph",
      kind: "rbd",
      cephPool: "rbd",
      namespace: "opl",
      cephUser: "client.opl",
      cephConf: "/etc/ceph/other.conf",
    },
    '{"name":"ceph","spec":{"backend":{"kind":"rbd","pool":"rbd","namespace":"opl","user":"client.opl","conf":"/etc/ceph/other.conf"},"nodes":[]}}',
  ],
  [
    "lvm-shared with iSCSI",
    {
      name: "san",
      kind: "lvm-shared",
      vg: "san",
      iscsi: true,
      portal: "san.lan:3260",
      target: "iqn.2003-01.org.example:storage",
    },
    '{"name":"san","spec":{"backend":{"kind":"lvm-shared","vg":"san","iscsi":{"portal":"san.lan:3260","target":"iqn.2003-01.org.example:storage"}},"nodes":[]}}',
  ],
  [
    "lvm-shared without iSCSI (typed portal dropped)",
    { name: "san", kind: "lvm-shared", vg: "san", iscsi: false, portal: "x:1" },
    '{"name":"san","spec":{"backend":{"kind":"lvm-shared","vg":"san"},"nodes":[]}}',
  ],
  [
    "dir in a folder, dropping a node that is gone",
    { name: "f", path: "/f", nodes: ["n1", "gone"], folder: "fold-1" },
    '{"name":"f","spec":{"backend":{"kind":"dir","path":"/f"},"nodes":["n1"],"folder":"fold-1"}}',
  ],
])("sends the same body as before: %s", (_, extra, body) => {
  expect(json(base(extra))).toBe(body);
});

it("checks like the old form", () => {
  expect(poolErrors(base({ name: "Fast", path: "srv" }), NODES)).toEqual({
    name: "forms.name",
    path: "storageCreate.pools.errors.path",
  });
  expect(poolErrors(base({ kind: "lvm-shared", vg: "san", iscsi: false }), NODES)).toEqual({});
  expect(
    Object.keys(poolErrors(base({ kind: "lvm-shared", vg: "san", iscsi: true }), NODES)),
  ).toEqual(["portal", "target"]);
  expect(poolErrors(base({ path: "/p", nodes: ["gone"] }), NODES)).toEqual({
    nodes: "storageCreate.pools.errors.nodesGone",
  });
});

it("names the pool after its kind until the name is changed", () => {
  const form = emptyPoolForm(["local"]);
  expect(form.name).toBe("local-2");
  expect(withKind(form, "nfs", []).name).toBe("nfs");
  expect(withKind({ ...form, nameAuto: false, name: "mine" }, "nfs", []).name).toBe("mine");
});

it("copies a pool for create-similar without its unique place", () => {
  const nfs = pool("nas", {
    backend: { kind: "nfs", server: "nas.lan", export: "/srv/vm", options: "hard" },
    backups: true,
    nodes: ["n1"],
  });
  const form = poolFormFrom(nfs, ["nas"]);
  expect(form).toMatchObject({
    name: "nas-2",
    kind: "nfs",
    nfsServer: "nas.lan",
    nfsExport: "",
    nfsOptions: "hard",
    backups: true,
    nodes: ["n1"],
  });
  expect(poolFormFrom(pool("d", { backend: { kind: "dir", path: "/x" } }), []).path).toBe("");
});

it("fills values from the three presets", () => {
  const f = emptyPoolForm();
  const [dir, nfs, rbd] = POOL_PRESETS.map((p) => p.apply(f, []));
  expect(dir).toMatchObject({ kind: "dir", path: "/var/lib/orbivisor/pool" });
  expect(nfs).toMatchObject({ kind: "nfs", name: "nfs", backups: true });
  expect(rbd).toMatchObject({ kind: "rbd", cephPool: "rbd", name: "ceph" });
});
