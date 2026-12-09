import { ApiError } from "@/api/client";
import i18n from "@/i18n";
import { specOf } from "@/gpu/PoolDialog";
import {
  deviceName,
  instanceText,
  isMigProfile,
  isNpu,
  migBlocks,
  migSlices,
  modelsOf,
  parseLayout,
  poolErrorText,
  poolModels,
} from "@/gpu/model";
import { A100, L40S, POOLS, ROWS } from "@/gpu/testFixtures";

it("groups found devices by PCI id with their types and MIG profiles", () => {
  const vf = {
    node: "n2",
    node_name: "node-b",
    device: { ...L40S, address: "0000:81:00.4", vf_of: L40S.address },
  };
  expect(modelsOf([...ROWS, vf])).toEqual([
    {
      key: "10de:20b5",
      vendorId: "10de",
      deviceId: "20b5",
      model: A100.model,
      count: 2,
      nodes: ["node-a"],
      vgpuTypes: [],
      migTypes: ["A100D-3-40C"],
      migProfiles: ["3g.40gb", "2g.20gb"],
      mig: true,
      npu: false,
    },
    {
      key: "10de:26b9",
      vendorId: "10de",
      deviceId: "26b9",
      model: "NVIDIA L40S",
      // VF는 세지 않는다
      count: 1,
      nodes: ["node-b"],
      vgpuTypes: ["L40S-12Q", "L40S-4Q"],
      migTypes: [],
      migProfiles: [],
      mig: false,
      npu: false,
    },
  ]);
  expect(poolModels(POOLS[0]!, ROWS)).toEqual([A100.model]);
  expect(poolModels(POOLS[0]!, [])).toEqual(["10de:20b5"]);
});

it("places MIG blocks on seven slices", () => {
  expect(migSlices("3g.40gb")).toBe(3);
  expect(migSlices("1g.10gb+me")).toBe(1);
  expect(parseLayout(" 3g.40gb,2g.20gb  2g.20gb,")).toEqual(["3g.40gb", "2g.20gb", "2g.20gb"]);
  expect(migBlocks(["3g.40gb", "2g.20gb", "2g.20gb"])).toEqual({
    blocks: [
      { start: 0, size: 3, profile: "3g.40gb" },
      { start: 3, size: 2, profile: "2g.20gb" },
      { start: 5, size: 2, profile: "2g.20gb" },
    ],
    slots: 7,
  });
  // 노드가 알린 시작 칸을 쓴다 · 넘치면 칸을 늘린다
  expect(migBlocks([{ profile: "4g.40gb", placement: 4 }]).slots).toBe(8);
});

it("keeps fields the dialog does not show when editing a pool", () => {
  const base = {
    mode: "passthrough" as const,
    enabled: true,
    allowed_folders: ["f1"],
    select: { vendor_id: "10de", device_ids: ["20b5"], nodes: ["node-a"], vf: true },
  };
  const draft = {
    name: "a100",
    mode: "vgpu" as const,
    model: "10de:20b5",
    nodeGroup: "gpu-nodes",
    vgpuTypes: [],
    layout: "",
    description: " ",
    enabled: false,
    folders: ["f1"],
    pick: "model" as const,
    devices: [],
  };
  expect(specOf(draft, base)).toEqual({
    mode: "vgpu",
    enabled: false,
    allowed_folders: ["f1"],
    select: { vendor_id: "10de", device_ids: ["20b5"], nodes: ["node-a"], node_group: "gpu-nodes" },
  });
  // 손으로 고른 장치 풀은 셀렉터를 만들지 않고, 모델로 바꾸면 손 목록을 뺀다
  const manual = {
    mode: "passthrough" as const,
    enabled: true,
    devices: [{ node: "node-a", address: A100.address }],
  };
  const byHand = {
    ...draft,
    mode: "passthrough" as const,
    folders: [],
    pick: "devices" as const,
    devices: [`node-a/${A100.address}`, "node-b/0000:81:00.0"],
  };
  expect(JSON.parse(JSON.stringify(specOf(byHand, manual)))).toEqual({
    mode: "passthrough",
    enabled: false,
    devices: [...manual.devices, { node: "node-b", address: "0000:81:00.0" }],
  });
  expect(
    JSON.parse(JSON.stringify(specOf({ ...byHand, pick: "model", nodeGroup: "" }, manual))),
  ).toEqual({
    mode: "passthrough",
    enabled: false,
    select: { vendor_id: "10de", device_ids: ["20b5"] },
  });
});

it("words instances and pool conflicts", () => {
  expect(instanceText({ pool: "p", node: "n1", address: "a", mig: { gi: 1, ci: 0 } })).toBe(
    "GI 1 / CI 0",
  );
  expect(
    instanceText({
      pool: "p",
      node: "n1",
      address: "a",
      vgpu: { type_id: "L40S-4Q", vf: "0000:81:00.4" },
    }),
  ).toBe("L40S-4Q · 0000:81:00.4");
  const t = i18n.t;
  expect(poolErrorText(t, new ApiError(409, "gpu_pool_in_use", "x", { vms: ["train"] }))).toBe(
    "VM train uses this pool. Change or remove its GPU first.",
  );
  // details가 없으면 서버 글
  expect(poolErrorText(t, new ApiError(409, "gpu_pool_in_use", "pool busy"))).toBe("pool busy");
});

// 계획 95: NPU와 이름 없는 장치, 모델별 MIG 프로필 꼴
it("names NPUs and unnamed devices and groups them as their own model", () => {
  const rngd = {
    ...L40S,
    address: "0000:4e:00.0",
    vendor: "furiosa" as const,
    vendor_id: "1ed2",
    device_id: "0001",
    kind: "npu" as const,
    model: "FuriosaAI RNGD",
    vgpu_types: [],
  };
  const ascend = {
    ...rngd,
    address: "0000:4f:00.0",
    vendor: "huawei" as const,
    vendor_id: "19e5",
    device_id: "d500",
    model: "",
  };
  expect(isNpu(rngd)).toBe(true);
  expect(isNpu(A100)).toBe(false);
  expect(deviceName(A100)).toBe(A100.model);
  expect(deviceName(ascend)).toBe("Huawei 19e5:d500");
  expect(deviceName({ ...ascend, vendor: "other", vendor_id: "1234", device_id: "5678" })).toBe(
    "1234:5678",
  );
  const models = modelsOf([
    { node: "n1", node_name: "node-a", device: rngd },
    { node: "n1", node_name: "node-a", device: ascend },
  ]);
  expect(models.map((m) => [m.key, m.model, m.npu])).toEqual([
    ["1ed2:0001", "FuriosaAI RNGD", true],
    ["19e5:d500", "Huawei 19e5:d500", true],
  ]);
});

it("accepts the MIG profile shapes of every supported GPU", () => {
  for (const ok of [
    "3g.40gb",
    "1g.10gb+me",
    "7g.141gb",
    "3g.135gb",
    "7g.269gb",
    "1g.24gb+me.all",
    "1g.24gb-me",
    "2g.48gb+gfx",
  ]) {
    expect(isMigProfile(ok)).toBe(true);
  }
  for (const bad of ["", "3g.40GB", "3g.40gb+mex", "1g.24gb+gfx+me", "1g.24gb-gfx", "g.40gb"]) {
    expect(isMigProfile(bad)).toBe(false);
  }
});
