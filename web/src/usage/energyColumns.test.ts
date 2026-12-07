import type { UsageAmounts } from "@/usage/api";
import { hasEnergy, metricColumns } from "@/usage/columns";

const t = (k: string) => k;

it("adds kWh and CO2 columns only when the ledger carries energy (plan 93-7)", () => {
  const plain = { running_ms: 1 } as UsageAmounts;
  const withEnergy = { running_ms: 1, energy_kwh: 1.25, co2_kg: 0.5 } as UsageAmounts;
  expect(hasEnergy([plain])).toBe(false);
  expect(hasEnergy([plain, withEnergy])).toBe(true);
  expect(hasEnergy([], withEnergy)).toBe(true);
  const ids = (energy: boolean) =>
    metricColumns(t, "running", (r: UsageAmounts) => r, energy).map((c) => c.id);
  expect(ids(false)).not.toContain("energy");
  expect(ids(true)).toEqual(expect.arrayContaining(["energy", "co2"]));
  expect(ids(true)).toHaveLength(ids(false).length + 2);
});
