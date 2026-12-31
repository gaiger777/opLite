import { readFileSync } from "node:fs";

import { duration, ExprError, parse, parseRule, print, printRule } from "@/rules/expr";
import type { Condition, Term } from "@/rules/tree";

// 서버와 같은 시험 표(계획 82 §5.3): 트리 JSON ↔ 식이 Rust(`orbivisor-types` tests/rule_expr.rs)와 같아야 한다.
const FIXTURE = JSON.parse(
  readFileSync(
    `${import.meta.dirname}/../../../crates/orbivisor-types/tests/fixtures/rule-expr.json`,
    "utf8",
  ),
) as { cases: { expr: string; term: Term }[] };

it("prints and parses every case of the shared table like the server", () => {
  expect(FIXTURE.cases.length).toBeGreaterThan(10);
  for (const { expr, term } of FIXTURE.cases) {
    expect(print(term)).toBe(expr);
    expect(parse(expr)).toEqual(term);
    // 규칙 꼴: 맨 위 for_secs는 규칙의 것
    const { for_secs: forSecs = 0, ...condition } = term as Term & { for_secs?: number };
    if ((term as { on?: string }).on === undefined && !("within_secs" in term)) {
      expect(printRule(condition as Condition, forSecs)).toBe(expr);
      expect(parseRule(expr)).toEqual({ condition, forSecs });
    }
  }
});

it("reads units, durations and spacing like the server", () => {
  expect(parse("vm.mem_rss > 4GiB")).toEqual({
    kind: "vm_metric",
    metric: "mem_rss",
    op: "gt",
    value: 4096,
  });
  expect(parse("node.disk_write>100MiB/s for 1h30m")).toEqual({
    kind: "node_metric",
    metric: "disk_write",
    op: "gt",
    value: 100 * 1024 * 1024,
    for_secs: 5400,
  });
  expect(parse("(node.cpu > 1 and node.cpu > 2) and node.cpu > 3")).toEqual({
    kind: "all",
    of: [1, 2, 3].map((value) => ({ kind: "node_metric", metric: "cpu", op: "gt", value })),
  });
  expect(duration(90)).toBe("90s");
  expect(duration(7200)).toBe("2h");
  expect(printRule({ kind: "node_metric", metric: "cpu", op: "gt", value: 1e21 }, 0)).toBe(
    "node.cpu > 1000000000000000000000",
  );
});

it.each([
  "node_fc_port_down",
  "wire_encryption_failed",
  "port_mirror_failed",
  "router_bgp_down",
  "evpn_down",
  "os_security_updates",
  "pool_path_down",
  "ceph_fs_down",
  "ceph_fs_no_standby",
  "usb_disconnected",
  "share_nearly_full",
  "s3_down",
  "s3_gateway_down",
  "share_failed",
  "bucket_nearly_full",
  "bucket_key_expiring",
  "node_untrusted",
  "ft_unprotected",
] as const)("reads the condition %s back (Q-1506)", (kind) => {
  const term: Term = { kind, for_secs: 60 };
  expect(parse(print(term))).toEqual(term);
});

it("reports the column of a mistake", () => {
  const err = (src: string) => {
    try {
      parse(src);
    } catch (e) {
      expect(e).toBeInstanceOf(ExprError);
      return [(e as ExprError).column, (e as ExprError).message];
    }
    throw new Error(`parsed ${src}`);
  };
  expect(err("node.cpu >")).toEqual([11, "expected a number"]);
  expect(err("node.cpux > 1")).toEqual([6, expect.stringContaining("unknown node metric")]);
  expect(err("node.cpu > 9 for 5")).toEqual([18, expect.stringContaining("give a unit")]);
  expect(err("nope")).toEqual([1, 'unknown condition "nope"']);
  expect(err("node.cpu > 1 node.cpu > 2")).toEqual([
    14,
    'expected and, or or the end, found "node"',
  ]);
  expect(err("pool.usage < 3")).toEqual([6, "pool.usage only takes >"]);
  expect(err("node.cpu > 9%%")).toEqual([12, 'unit "%%" does not fit cpu']);
  expect(() => parseRule("host.cpu > 3")).toThrow("need an and/or group");
});

it("reads hardware conditions in every spelling the server reads (plan 82-6)", () => {
  expect(parse("hw_psu_failed")).toEqual({ kind: "hw_psu_failed" });
  expect(print(parse("hw_psu_failed"))).toBe("hw.psu_failed");
  expect(parse("host.hw_fan_failed")).toEqual({ kind: "hw_fan_failed", on: "host" });
  expect(print(parse("host . hw . fan_failed"))).toBe("host.hw.fan_failed");
  expect(print(parse("hw.temperature"))).toBe("hw.temperature(level=critical)");
  expect(print(parse("hw.disk_failing(wear_percent=80, level=warning)"))).toBe(
    "hw.disk_failing(level=warning, wear_percent=80)",
  );
  expect(print(parse("hw.event within 600s"))).toBe("hw.event(level=critical) within 10m");
  expect(print(parse("node.temp_max > 80C"))).toBe("node.temp_max > 80");
  // 계획 93: 전력은 W·kW만
  expect(print(parse("node.power_w > 600W"))).toBe("node.power_w > 600");
  expect(print(parse("node.power_w > 1.5kW"))).toBe("node.power_w > 1500");
  expect(() => parse("node.power_w > 5MiB/s")).toThrow(/does not fit power_w/);
  expect(print(parse("node_link_down(speed_drop=false)"))).toBe("node_link_down");
  expect(() => parse("hw.psu")).toThrow('unknown condition "hw.psu"');
  expect(() => parse("node.net_errors > 3%")).toThrow('unit "%" does not fit net_errors');
});
