import { createContext, useContext, useEffect, useState } from "react";

import { PREFS_LOADED, readPref, writePref } from "@/lib/prefs";

export type Theme = "light" | "dark";

const DARK = "(prefers-color-scheme: dark)";

/** 고른 테마. 고른 적이 없으면(0.1.62까지의 "시스템"도) PC가 지금 쓰는 모드로 시작한다. */
export function readTheme(): Theme {
  const saved = readPref("theme");
  if (saved === "light" || saved === "dark") {
    return saved;
  }
  return window.matchMedia(DARK).matches ? "dark" : "light";
}

/** `<html>`의 `dark` 클래스로 테마를 바꾼다. 첫 화면이 깜빡이지 않게 그리기 전에도 부른다. */
export function applyTheme(theme: Theme) {
  document.documentElement.classList.toggle("dark", theme === "dark");
}

const ThemeContext = createContext<{ theme: Theme; setTheme(theme: Theme): void } | null>(null);

export function ThemeProvider({ children }: { children: React.ReactNode }) {
  const [theme, setThemeState] = useState<Theme>(readTheme);

  useEffect(() => applyTheme(theme), [theme]);

  // 로그인한 사용자의 설정이 들어왔다(계획 161).
  useEffect(() => {
    const reload = () => setThemeState(readTheme());
    window.addEventListener(PREFS_LOADED, reload);
    return () => window.removeEventListener(PREFS_LOADED, reload);
  }, []);

  const setTheme = (next: Theme) => {
    writePref("theme", next);
    setThemeState(next);
  };
  return <ThemeContext value={{ theme, setTheme }}>{children}</ThemeContext>;
}

export function useTheme() {
  const value = useContext(ThemeContext);
  if (!value) {
    throw new Error("useTheme outside ThemeProvider");
  }
  return value;
}
