import type { Task } from "@/api/types";
import { alertHref, relatedLinks, type TargetLookup, taskTarget } from "@/tasks/target";
import { backup, NODE, task, vm, vmImport, volume } from "@/test/fixtures";

const web = vm("web", "running");
const disk = volume("web-disk0", "local");
const bk = backup("web-1", web, 1);
const imp = vmImport("esx-web", 1);

const lookup: TargetLookup = {
  vm: new Map([[web.id, web]]),
  volume: new Map([[disk.id, disk]]),
  backup: new Map([[bk.id, bk]]),
  import: new Map([[imp.id, imp]]),
  node: new Map([[NODE.id, NODE]]),
};

function op(kind: string, target: string, extra: object = {}): Task {
  const t = task("t1", "vm-start", target);
  return { ...t, spec: { ...t.spec, op: { kind, ...extra } } } as Task;
}

it("links VM tasks to the matching detail tab", () => {
  expect(taskTarget(op("vm-start", web.id), lookup)).toEqual({ name: "web", href: "/vms/web" });
  expect(taskTarget(op("snapshot-create", web.id), lookup).href).toBe("/vms/web?tab=recovery");
  expect(taskTarget(op("vm-backup", web.id, { backup: bk.id }), lookup).href).toBe(
    "/vms/web?tab=recovery#backups",
  );
  expect(taskTarget(op("vm-firmware-reset", web.id), lookup).href).toBe("/vms/web?tab=hardware");
});

it("links other targets to their screens", () => {
  expect(taskTarget(op("node-upgrade", NODE.id), lookup)).toEqual({
    name: "node-a",
    href: "/nodes/node-a",
  });
  // 노드 상세의 알맞은 탭(계획 77-6)
  expect(taskTarget(op("node-cpu-probe", NODE.id), lookup).href).toBe("/nodes/node-a?tab=cpu");
  expect(taskTarget(op("sdn-chassis-install", NODE.id), lookup).href).toBe(
    "/nodes/node-a?tab=network",
  );
  expect(taskTarget(op("volume-delete", disk.id), lookup)).toEqual({
    name: "web-disk0",
    href: "/volumes?q=web-disk0",
  });
  expect(taskTarget(op("backup-delete", bk.id), lookup)).toEqual({
    name: "web-1",
    href: `/backups?q=web-1&open=${bk.id}`,
  });
  expect(taskTarget(op("vm-import-delete", imp.id), lookup)).toEqual({
    name: imp.name,
    href: `/imports/${imp.name}`,
  });
  const gone = "019a0f3c-0000-7000-8000-00000000beef";
  expect(taskTarget(op("ceph-init", gone), lookup)).toEqual({ name: "0000beef", href: "/ceph" });
  expect(taskTarget(op("volume-delete", gone), lookup)).toEqual({ name: "0000beef" });
  // 복원의 새 VM은 끝나기 전에는 요청한 이름만 있다.
  expect(taskTarget(op("backup-restore", gone, { name: "web2" }), lookup)).toEqual({
    name: "web2",
  });
});

it("links alert subjects", () => {
  const s = { id: "x", name: "a b" };
  expect(alertHref({ ...s, kind: "node" })).toBe("/nodes/a%20b");
  expect(alertHref({ ...s, kind: "node", port: "eno1" })).toBe("/?map=1&focus=port%3Aa%20b%2Feno1");
  expect(alertHref({ ...s, kind: "vm" })).toBe("/vms/a%20b");
  expect(alertHref({ ...s, kind: "pool" })).toBe("/storage-pools?pool=a%20b");
  expect(alertHref({ ...s, kind: "backup_job" })).toBe("/backup-jobs");
  expect(alertHref({ ...s, kind: "task" })).toBe("/tasks");
  expect(alertHref({ ...s, kind: "sdn" })).toBe("/sdn");
  expect(alertHref({ ...s, kind: "router" })).toBe("/routers?open=x");
  expect(alertHref({ ...s, kind: "load_balancer" })).toBe("/load-balancers?open=x");
  expect(alertHref({ ...s, kind: "backup" })).toBe("/backups?q=a%20b&open=x");
  // 계획 85-7: 백업 저장소는 목록의 서랍(`?store=<이름>`)
  expect(alertHref({ ...s, kind: "backup_store" })).toBe("/backup-stores?store=a%20b");
  // 계획 73: 인증서는 설정 › 보안 › 인증서, 적용 묶음은 그 묶음의 상세
  expect(alertHref({ ...s, kind: "certificate" })).toBe("/settings/certificates");
  expect(alertHref({ ...s, kind: "apply_set" })).toBe("/apply-sets/a%20b");
  // 계획 76: 복구 계획은 백업·복구 › DR(재해 복구)의 그 계획
  expect(alertHref({ ...s, kind: "recovery_plan" })).toBe("/dr-plans/a%20b");
  // 계획 81: 클러스터 용량 예측은 용량 계획
  expect(alertHref({ ...s, kind: "cluster" })).toBe("/capacity-planning");
  // 계획 94: GPU 풀 소진은 GPU 화면
  expect(alertHref({ ...s, kind: "gpu_pool" })).toBe("/gpu");
});

it("links declarative apply and ACME order tasks (plan 73)", () => {
  const set = "019a0f3c-0000-7000-8073-0000000000a1";
  expect(taskTarget(op("apply", set, { plan: "p", set }), lookup)).toEqual({
    name: set.slice(-8),
    href: "/apply-sets",
  });
  expect(taskTarget(op("apply", "p", { plan: "p" }), lookup).href).toBe("/history");
  expect(taskTarget(op("acme-order", "c", { certificate: "c" }), lookup).href).toBe(
    "/settings/certificates",
  );
});

it("names targets from lists already read and from the server's name labels (plan 77)", () => {
  const store = "019a0f3c-0000-7000-8068-000000000001";
  const set = "019a0f3c-0000-7000-8073-0000000000a1";
  const named: TargetLookup = {
    ...lookup,
    named: new Map([
      [store, { name: "lab-store", kind: "backup-store" }],
      [set, { name: "p73", kind: "apply-set" }],
    ]),
  };
  expect(taskTarget(op("backup-store-gc", store), named)).toEqual({
    name: "lab-store",
    href: "/backup-stores?store=lab-store",
  });
  // 적용 Task는 그 묶음의 상세로 간다(목록이 아니라).
  expect(taskTarget(op("apply", set, { plan: "p", set }), named)).toEqual({
    name: "p73",
    href: "/apply-sets/p73",
  });
  // 목록에 없으면 만들 때 적은 이름. 지운 VM은 화면이 없다.
  const gone = "019a0f3c-0000-7000-8000-00000000beef";
  const labelled = (kind: string, name: string, k: string) => ({
    ...op(kind, gone),
    labels: { "target-name": name, "target-kind": k },
  });
  expect(taskTarget(labelled("vm-migrate", "web-01", "vm"), lookup)).toEqual({ name: "web-01" });
  expect(taskTarget(labelled("backup-store-gc", "lab-store", "backup-store"), lookup)).toEqual({
    name: "lab-store",
    href: "/backup-stores?store=lab-store",
  });
  expect(taskTarget(labelled("apply", "p73", "apply-set"), lookup).href).toBe("/apply-sets/p73");
});

it("lists what a task is tied to besides its target", () => {
  expect(relatedLinks(op("vm-backup", web.id, { backup: bk.id }), lookup)).toEqual([
    { kind: "backup", name: "web-1", href: `/backups?q=web-1&open=${bk.id}` },
  ]);
  expect(relatedLinks(op("backup-restore", "x", { backup: bk.id, name: "w2" }), lookup)).toEqual([
    { kind: "sourceBackup", name: "web-1", href: `/backups?q=web-1&open=${bk.id}` },
  ]);
  expect(relatedLinks(op("backup-replicate", bk.id, { remote: "dr", pool: "p" }), lookup)).toEqual([
    { kind: "remote", name: "dr", href: "/remotes/dr" },
  ]);
  const set = "019a0f3c-0000-7000-8073-0000000000a1";
  const applied = {
    ...op("apply", set, { plan: "019a0f3c-0000-7000-8073-0000000000b2", set }),
    labels: { "target-name": "p73", "target-kind": "apply-set" },
  };
  // 묶음은 대상 줄에 이미 있으므로 계획만
  expect(relatedLinks(applied, lookup)).toEqual([
    { kind: "plan", name: "000000b2", href: "/history" },
  ]);
  // 대상이 묶음이 아니면 묶음 줄을 따로 둔다. 대상 이름 레이블은 묶음의 이름이 아니므로 쓰지 않는다(리뷰 S3).
  const other = {
    ...op("apply", web.id, { plan: "019a0f3c-0000-7000-8073-0000000000b2", set }),
    labels: { "target-name": "web", "target-kind": "vm" },
  };
  expect(relatedLinks(other, lookup)[0]).toEqual({
    kind: "applySet",
    name: "000000a1",
    href: "/apply-sets",
  });
  const withSets: TargetLookup = {
    ...lookup,
    named: new Map([[set, { name: "p73", kind: "apply-set" }]]),
  };
  expect(relatedLinks(other, withSets)[0]).toEqual({
    kind: "applySet",
    name: "p73",
    href: "/apply-sets/p73",
  });
  expect(relatedLinks(op("vm-start", web.id), lookup)).toEqual([]);
});
