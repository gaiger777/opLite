import { oddVoters, quorumPreview } from "@/settings/quorumModel";

const outcomes = (p: ReturnType<typeof quorumPreview>) =>
  Object.fromEntries(p.cases.map((c) => [c.id, c.outcome]));

it("keeps voters odd like the server", () => {
  expect([1, 2, 3, 4, 5, 6, 9].map((n) => oddVoters(5, n))).toEqual([1, 1, 3, 3, 5, 5, 5]);
  expect(oddVoters(3, 9)).toBe(3);
});

it("gives two nodes a primary and a standby that takes over only with fencing", () => {
  const fenced = quorumPreview({ nodes: 2, limit: 5, witness: false, fencing: true });
  expect(fenced.pair).toBe(true);
  expect(fenced.roles).toEqual(["voter", "learner"]);
  expect(outcomes(fenced)).toEqual({
    standbyDown: "ok",
    leaderDown: "takeover",
    pairSplit: "takeover",
  });
  const bare = quorumPreview({ nodes: 2, limit: 5, witness: false, fencing: false });
  expect(outcomes(bare)).toEqual({ standbyDown: "ok", leaderDown: "manual", pairSplit: "ok" });
});

it("counts the witness as a voter and leaves the pair mode", () => {
  const p = quorumPreview({ nodes: 2, limit: 5, witness: true, fencing: false });
  expect(p.pair).toBe(false);
  expect(p.roles).toEqual(["voter", "voter", "witness"]);
  expect(outcomes(p)).toEqual({
    oneDown: "ok",
    leaderDown: "ok",
    twoDown: "stops",
    twoInTurn: "stops",
    split: "ok",
  });
});

it("survives two failures in turn when a standby learner can replace a voter", () => {
  const three = quorumPreview({ nodes: 4, limit: 3, witness: false, fencing: false });
  expect(three.roles).toEqual(["voter", "voter", "voter", "learner"]);
  expect(outcomes(three)).toMatchObject({ twoDown: "stops", twoInTurn: "ok" });
  const five = quorumPreview({ nodes: 9, limit: 5, witness: false, fencing: false });
  expect(five.voters).toBe(5);
  expect(five.roles.filter((r) => r === "learner")).toHaveLength(2);
  expect(five.roles.filter((r) => r === "observer")).toHaveLength(2);
  expect(outcomes(five)).toMatchObject({ twoDown: "ok", twoInTurn: "ok" });
});

it("stops a single node when it goes down", () => {
  const p = quorumPreview({ nodes: 1, limit: 5, witness: false, fencing: true });
  expect(p.roles).toEqual(["voter"]);
  expect(outcomes(p)).toEqual({ oneDown: "stops" });
});
