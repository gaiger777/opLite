import { afterEach, expect, it, vi } from "vitest";

import { writePref } from "@/lib/prefs";
import { readTheme } from "@/lib/theme";

const pc = (dark: boolean) =>
  vi
    .spyOn(window, "matchMedia")
    .mockImplementation((query) => ({ media: query, matches: dark }) as MediaQueryList);

afterEach(() => {
  vi.restoreAllMocks();
  window.localStorage.clear();
});

it("starts in the mode of the PC until the user picks light or dark", () => {
  pc(true);
  expect(readTheme()).toBe("dark");
  pc(false);
  expect(readTheme()).toBe("light");
  // 0.1.62까지 "시스템"을 고른 사용자
  writePref("theme", "system");
  expect(readTheme()).toBe("light");
});

it("keeps the picked theme whatever the PC uses", () => {
  pc(true);
  writePref("theme", "light");
  expect(readTheme()).toBe("light");
  pc(false);
  writePref("theme", "dark");
  expect(readTheme()).toBe("dark");
});
