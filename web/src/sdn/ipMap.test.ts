import { expect, test } from "vitest";

import { blocks, cells, cidrOf, ipToNum, numToIp, parseCidr, shortBy } from "@/sdn/ipMap";

test("addresses convert both ways", () => {
  expect(ipToNum("192.168.0.37")).toBe(3232235557);
  expect(numToIp(3232235557)).toBe("192.168.0.37");
  expect(ipToNum("192.168.0.256")).toBeNull();
  expect(ipToNum("10.0.0")).toBeNull();
  expect(parseCidr("192.168.0.77/24")).toEqual({ base: 3232235520, prefix: 24 });
  expect(cidrOf("192.168.5.150", 24)).toBe("192.168.5.0/24");
});

test("cells mark the edges, gateway and used addresses", () => {
  const list = cells(
    "192.168.10.0/29",
    [{ ip: "192.168.10.3", vm: "db" }, { ip: "192.168.10.4" }],
    "192.168.10.1",
  );
  expect(list.map((c) => c.state)).toEqual([
    "network",
    "gateway",
    "free",
    "used",
    "used",
    "free",
    "free",
    "broadcast",
  ]);
  expect(list[3]).toMatchObject({ ip: "192.168.10.3", label: ".3", vm: "db" });
  expect(list[4]?.vm).toBeUndefined();
});

test("several VMs take the next free addresses from the pick", () => {
  const list = cells("192.168.10.0/29", [{ ip: "192.168.10.3" }], null, "192.168.10.2", 3);
  expect(list.filter((c) => c.state === "picked").map((c) => c.label)).toEqual([".2", ".4", ".5"]);
  expect(shortBy(list, 3)).toBe(0);
  const tight = cells("192.168.10.0/29", [], null, "192.168.10.5", 4);
  expect(shortBy(tight, 4)).toBe(2);
});

test("wide ranges are chosen by /24 block first", () => {
  expect(cells("10.0.0.0/21", [], null)).toEqual([]);
  expect(blocks("10.0.0.0/21")).toHaveLength(8);
  expect(blocks("10.0.0.0/21")[1]).toBe("10.0.1.0/24");
  expect(blocks("10.0.0.0/24")).toEqual([]);
  const wide = cells("10.0.0.0/22", [], null);
  expect(wide).toHaveLength(1024);
  expect(wide[300]?.label).toBe(".1.44");
});
