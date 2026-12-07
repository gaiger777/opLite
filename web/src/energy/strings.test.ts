import en from "@/energy/i18n/en.json";
import ko from "@/energy/i18n/ko.json";

/** 잎 키 모두(복수 꼴 `_one`·`_other`는 하나로) */
function keys(value: unknown, prefix = ""): string[] {
  if (typeof value !== "object" || value === null) return [prefix.replace(/_(one|other)$/, "")];
  return Object.entries(value).flatMap(([k, v]) => keys(v, prefix ? `${prefix}.${k}` : k));
}

it("keeps the Korean and English energy strings in step", () => {
  expect([...new Set(keys(ko))].sort()).toEqual([...new Set(keys(en))].sort());
});

it("names every refusal, hold, wake reason and power source the server sends", () => {
  // 서버 enum(`DpmRefusal` 27·`OffHold` 8·`WakeReason` 7·`PowerSource` 6)
  expect(Object.keys(en.energy.refusal)).toHaveLength(27);
  expect(Object.keys(en.energy.hold)).toHaveLength(8);
  expect(Object.keys(en.energy.wakeReason)).toHaveLength(7);
  expect(Object.keys(en.energy.source)).toHaveLength(6);
});
