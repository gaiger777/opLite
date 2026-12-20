import { byPriority, emptyPolicy, policyError, toPolicy } from "@/routing/policies";

const form = (change: Partial<ReturnType<typeof emptyPolicy>>) => ({
  ...emptyPolicy(),
  priority: "100",
  ...change,
});

it("checks a policy form like the server", () => {
  expect(policyError(form({ priority: "0", fromNetwork: "t1" }), [])?.key).toBe(
    "router.policy.errors.priority",
  );
  expect(policyError(form({ priority: "32768", fromNetwork: "t1" }), [])?.key).toBe(
    "router.policy.errors.priority",
  );
  expect(policyError(form({ fromNetwork: "t1" }), [100])?.key).toBe(
    "router.policy.errors.priorityTaken",
  );
  expect(policyError(form({ nexthop: "10.0.0.1" }), [])?.field).toBe("condition");
  expect(policyError(form({ source: "10.0.0.0/33", nexthop: "10.0.0.1" }), [])?.field).toBe(
    "source",
  );
  expect(policyError(form({ protocol: "icmp", ports: "80", action: "drop" }), [])?.key).toBe(
    "router.policy.errors.portsProtocol",
  );
  expect(policyError(form({ protocol: "tcp", ports: "80-", action: "drop" }), [])?.key).toBe(
    "router.policy.errors.ports",
  );
  expect(policyError(form({ fromNetwork: "t1", nexthop: "" }), [])?.field).toBe("nexthop");
  expect(policyError(form({ destination: "2001:db8::/32", nexthop: "10.0.0.1" }), [])?.key).toBe(
    "router.policy.errors.family",
  );
  expect(
    policyError(form({ fromNetwork: "t1", destination: "0.0.0.0/0", nexthop: "10.30.0.5" }), []),
  ).toBeNull();
  expect(policyError(form({ protocol: "icmp", action: "allow" }), [])).toBeNull();
});

it("sends only the given fields", () => {
  expect(
    toPolicy(
      form({
        fromNetwork: "t1",
        destination: " 0.0.0.0/0 ",
        protocol: "tcp",
        ports: "80-443",
        nexthop: "10.30.0.5",
        description: "fw",
      }),
    ),
  ).toEqual({
    priority: 100,
    from_network: "t1",
    destination: "0.0.0.0/0",
    protocol: "tcp",
    ports: "80-443",
    action: { type: "reroute", nexthop: "10.30.0.5" },
    description: "fw",
  });
  expect(toPolicy(form({ source: "10.0.0.0/8", action: "drop", nexthop: "x" }))).toEqual({
    priority: 100,
    source: "10.0.0.0/8",
    action: { type: "drop" },
  });
  expect(
    byPriority([
      { priority: 1, action: { type: "drop" } },
      { priority: 9, action: { type: "allow" } },
    ]).map((p) => p.priority),
  ).toEqual([9, 1]);
});
