// 요청 바이트 고정물(만들기 개편 CX-10): 새 이전 작성기의 다섯 원본이 옛 마법사 흐름과 같은 JSON 글자를 보낸다(키 차례까지). 옛
// 흐름이 쓰던 함수(`toSpec`·`esxiConnection`·dr `toSpec`·`toRun`·`createRequestOf`)를 그대로 부르므로 기본값에서 글자가 같다.
import type { Network } from "@/api/types";
import { diskRequest, initialDisk } from "@/migrate/create/disk";
import { esxiRequest, initialEsxi } from "@/migrate/create/esxi";
import { initialRemote, remoteRequest } from "@/migrate/create/remote";
import { initialTarget, targetRequest, type TargetWorld } from "@/migrate/create/target";
import {
  planNameOf,
  vmwareProblems,
  vmwareRequest,
  type VmwareWorld,
} from "@/migrate/create/vmware";
import { NODE, pool, remote, vmImport, volume } from "@/test/fixtures";
import { inventoryOf, invVm, vmwareSource } from "@/test/vmware";
import { emptyWizard } from "@/vmware/inventory";

const json = (x: unknown) => JSON.stringify(x);
const LAN = { id: "net1", name: "lan" } as Network;

it("sends the same disk-image VM body as the old flow", () => {
  const w = { volumes: [volume("web-disk", "fast")], networks: [LAN], nodes: [NODE], vms: [] };
  const v = { ...initialDisk(), volume: "web-disk", name: "web-disk" };
  expect(json(diskRequest(v, w))).toBe(
    '{"name":"web-disk","spec":{"cpu":{"sockets":1,"cores":2,"model":"host"},"memory_mib":2048,"firmware":"bios","machine":"q35","disks":[{"volume":"web-disk","bus":"virtio-blk","boot_order":1}],"nics":[{"network":"user","model":"virtio","mac":null}],"node":null,"power":"running","restart":"never","snapshot_schedule":null,"ha":false}}',
  );
  // 고친 값(4 GiB, lan, 끈 채로)
  expect(
    json(diskRequest({ ...v, vm: { ...v.vm, memory: "4096", nics: ["lan"] }, start: false }, w)),
  ).toBe(
    '{"name":"web-disk","spec":{"cpu":{"sockets":1,"cores":2,"model":"host"},"memory_mib":4096,"firmware":"bios","machine":"q35","disks":[{"volume":"web-disk","bus":"virtio-blk","boot_order":1}],"nics":[{"network":"lan","model":"virtio","mac":null}],"node":null,"power":"stopped","restart":"never","snapshot_schedule":null,"ha":false}}',
  );
});

// 계획 116: 이미지로도 남기면 VM은 복사본을 쓰고, 복사본 요청이 따로 나온다(VM 본문에는 없다)
it("makes the VM from a copy when the disk is also kept as an image", () => {
  const w = { volumes: [volume("upload", "fast")], networks: [LAN], nodes: [NODE], vms: [] };
  const v = { ...initialDisk(), volume: "upload", name: "web", keepImage: true };
  const { copy, spec } = diskRequest(v, w);
  expect(spec.disks?.[0]?.volume).toBe("web-disk");
  expect(copy).toMatchObject({
    name: "web-disk",
    labels: { "orbivisor.io/image": "upload" },
    spec: { pool: "fast" },
    source: { volume: "upload" },
  });
});

it("sends the same ESXi import body as the old dialog", () => {
  const v = {
    ...initialEsxi(),
    conn: {
      host: " esxi1.lab ",
      port: "443",
      user: "root",
      password: "pw",
      datacenter: "ha-datacenter",
    },
    rows: [
      { key: "datastore1/db/db.vmx", datastore: "datastore1", vm: { vmx: "db/db.vmx" } as never },
    ],
    chosen: "datastore1/db/db.vmx",
    name: "db",
  };
  expect(json(esxiRequest(v))).toBe(
    '{"name":"db","connection":{"host":"esxi1.lab","port":443,"user":"root","password":"pw","datacenter":"ha-datacenter"},"datastore":"datastore1","vmx":"db/db.vmx"}',
  );
  expect(json(esxiRequest({ ...v, fingerprint: "AA" }))).toBe(
    '{"name":"db","connection":{"host":"esxi1.lab","port":443,"user":"root","password":"pw","datacenter":"ha-datacenter","fingerprint":"AA"},"datastore":"datastore1","vmx":"db/db.vmx"}',
  );
});

it("sends the same recovery plan body as the old Orbivisor flow", () => {
  const w = {
    remotes: [remote("dr")],
    pools: [pool("fast")],
    nodes: [NODE],
    fleet: true,
    local: [],
  };
  // 이름·풀을 비우면 `<원격>-move`와 여유 가장 큰 풀
  const plan =
    '{"name":"dr-move","spec":{"source":"dr","pool":"fast","rpo_target_secs":86400,"on_timeout":"continue","groups":[{"name":"group-1","wait":"running","timeout_secs":600,"delay_secs":0,"vms":[{"vm":"web"}]}]}}';
  expect(json(remoteRequest({ ...initialRemote(), remote: "dr", vms: ["web"] }, w))).toBe(plan);
  // 같은 id로 옮길 수 없으면 고른 방법과 상관없이 DR 계획(계획 90-9)
  expect(
    json(
      remoteRequest(
        { ...initialRemote(), how: "live", remote: "dr", vms: ["web"] },
        { ...w, fleet: false },
      ),
    ),
  ).toBe(plan);
  expect(
    json(remoteRequest({ ...initialRemote(), how: "cold", send: "db", remote: "dr" }, w)),
  ).toBe('{"move":{"vm":"db","remote":"dr","mode":"cold"}}');
});

it("sends the same import run body as the old run form", () => {
  const w: TargetWorld = {
    imp: vmImport("web01", 1),
    pools: [pool("fast")],
    nodes: [NODE],
    networks: [LAN],
    vms: [],
    volumes: [],
    clusterCpu: false,
  };
  const v = initialTarget(w);
  expect(json(targetRequest({ ...v, vm: { ...v.vm, nics: ["lan"] } }, w))).toBe(
    '{"name":"web01","pool":"fast","networks":{"VM Network":"lan"},"disk_bus":"virtio-blk","nic_model":"virtio","firmware":"uefi","sockets":1,"cores":2,"memory_mib":1024,"keep_macs":true}',
  );
  // vCPU를 바꾸면 소켓 하나
  expect(
    json(
      targetRequest(
        { ...v, vm: { ...v.vm, cpus: "4", memory: "2048", nics: ["lan"] }, keepMacs: false },
        w,
      ),
    ),
  ).toBe(
    '{"name":"web01","pool":"fast","networks":{"VM Network":"lan"},"disk_bus":"virtio-blk","nic_model":"virtio","firmware":"uefi","sockets":1,"cores":4,"memory_mib":2048,"keep_macs":false}',
  );
});

const VC1 = vmwareSource("vc1");
const VMW: VmwareWorld = {
  sources: [VC1],
  sourcesRead: true,
  taken: [],
  inventory: inventoryOf([invVm("web01", 1), invVm("db01", 2, { datastores: ["ds2"] })]),
  inventoryError: null,
  inventoryBusy: false,
  networks: ["lan"],
  pools: ["fast"],
  nodes: [NODE],
  folders: [],
  isos: [],
  draft: null,
  preflight: null,
  admin: true,
};

it("sends the same VMware plan body as the old wizard", () => {
  const v = {
    ...emptyWizard(VC1.id),
    name: "wave1",
    selected: ["vm-1", "vm-2"],
    networks: { "VM Network": "lan" },
    defaultPool: "fast",
  };
  expect(json(vmwareRequest(v, VMW))).toBe(
    `{"name":"wave1","source":"${VC1.id}","mode":"warm","rules":{"networks":[{"from":"VM Network","to":"lan"}],"datastores":[],"default_pool":"fast","folders":{"kind":"flat"},"keep_macs":true,"reserve_ips":true,"start_after":true},"limits":{"max_parallel":4,"max_per_host":2,"max_per_node":2},"sync":{"interval_min":60,"stop_after_days":14},"cutover":{"shutdown":"guest","shutdown_timeout_s":600,"protect_source":true},"vms":[{"ref":"vm-1"},{"ref":"vm-2"}]}`,
  );
  expect(vmwareProblems(v, VMW)).toEqual([]);
  // 데이터스토어마다 풀이 없고 기본 풀도 없으면 저장소 패널에
  expect(vmwareProblems({ ...v, defaultPool: "" }, VMW).map((p) => [p.at, p.field])).toEqual([
    ["storage", "vmware-ds-0"],
    ["storage", "vmware-ds-1"],
  ]);
});

it("names the plan after the connection and the day, skipping taken names", () => {
  const day = new Date(2026, 11, 7);
  const v = emptyWizard(VC1.id);
  expect(planNameOf(v, VMW, day)).toBe("vc1-1207");
  expect(planNameOf(v, { ...VMW, taken: ["vc1-1207", "vc1-1207-2"] }, day)).toBe("vc1-1207-3");
  expect(planNameOf({ ...v, name: "wave1" }, VMW, day)).toBe("wave1");
});
