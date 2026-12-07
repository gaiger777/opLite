import { pushCreated, readCreated } from "@/composer/recent";

afterEach(() => localStorage.clear());

it("keeps the five newest created items per user for create similar", () => {
  for (let i = 0; i < 7; i++) {
    pushCreated("u1", { kind: "network", key: `net-${i}`, name: `net-${i}` });
  }
  pushCreated("u1", { kind: "network", key: "net-4", name: "net-4" });
  expect(readCreated("u1").map((r) => r.key)).toEqual([
    "net-4",
    "net-6",
    "net-5",
    "net-3",
    "net-2",
  ]);
  // 같은 키라도 종류가 다르면 다른 것이다
  pushCreated("u1", { kind: "pool", key: "net-4", name: "net-4" });
  expect(
    readCreated("u1")
      .map((r) => `${r.kind}/${r.key}`)
      .slice(0, 2),
  ).toEqual(["pool/net-4", "network/net-4"]);
  expect(readCreated("u2")).toEqual([]);
});

it("ignores broken entries and storage", () => {
  localStorage.setItem(
    "opl.u3.created",
    JSON.stringify([{ kind: "pool" }, { kind: "pool", key: "a", name: "a" }]),
  );
  expect(readCreated("u3")).toEqual([{ kind: "pool", key: "a", name: "a" }]);
  localStorage.setItem("opl.u3.created", "{nope");
  expect(readCreated("u3")).toEqual([]);
});
