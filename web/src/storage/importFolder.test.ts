import type { components } from "@/api/schema";
import { importFiles, poolFileBody, sourceFormatOfImport } from "@/storage/importFolder";
import { NODE, pool, poolState } from "@/test/fixtures";

const file = (name: string, format: "qcow2" | "iso" | "unknown" = "qcow2") => ({
  name,
  size_bytes: 5,
  modified_ms: 1,
  format,
});

it("gathers the import folders of file pools from online nodes that are ready", () => {
  const nas = pool("nas", { backend: { kind: "nfs", server: "s", export: "/e" } });
  const fast = pool("fast", { backend: { kind: "lvm-thin", vg: "v", thinpool: "t" } });
  const node = (
    id: string,
    name: string,
    online: boolean,
    pools: Record<string, components["schemas"]["PoolState"]>,
  ) => ({
    ...NODE,
    id,
    name,
    status: { ...NODE.status, online, pools },
  });
  const nodes = [
    node("n2", "node-b", true, {
      nas: poolState("nas", { import_files: [file("b.qcow2"), file("a.iso", "iso")] }),
    }),
    node("n1", "node-a", true, {
      nas: poolState("nas", { import_files: [file("b.qcow2")] }),
      // 같은 이름으로 다시 만든 풀의 옛 상태, 준비되지 않은 풀은 세지 않는다
      local: poolState("local", { pool_id: "old", import_files: [file("x.qcow2")] }),
    }),
    node("n3", "node-c", false, { nas: poolState("nas", { import_files: [file("c.qcow2")] }) }),
    node("n4", "node-d", true, {
      nas: poolState("nas", { ready: false, import_files: [file("d.qcow2")] }),
    }),
  ];
  expect(importFiles([pool("local"), nas, fast], nodes, false)).toEqual([
    { pool: "nas", name: "b.qcow2", size: 5, format: "qcow2", nodes: ["node-a", "node-b"] },
  ]);
  expect(importFiles([nas], nodes, true).map((f) => f.name)).toEqual(["a.iso"]);
});

it("turns detected formats into source formats and builds the body", () => {
  expect(sourceFormatOfImport("qcow2")).toBe("qcow2");
  expect(sourceFormatOfImport("vmdk")).toBe("vmdk");
  expect(sourceFormatOfImport("iso")).toBe("raw");
  expect(sourceFormatOfImport("unknown")).toBeNull();
  const f = { pool: "nas", name: "a.iso", size: 1, format: "iso" as const, nodes: [] };
  expect(poolFileBody({ name: "a", pool: "nas", file: f }, true, "raw", "raw")).toEqual({
    name: "a",
    pool: "nas",
    source_pool: "nas",
    file: "a.iso",
    content: "iso",
  });
});
