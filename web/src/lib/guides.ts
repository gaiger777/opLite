import { useSyncExternalStore } from "react";

import { PREFS_LOADED, readPref, writePref } from "@/lib/prefs";

/**
 * 설명 보기(계획 110-1): 화면마다의 소개 띠와 빈 상태 그림을 한 번에 감춘다. 익숙한 운영자가 61곳의 띠를 하나씩 닫지 않게.
 * ⓘ 도움말은 그대로 남는다. `<html data-guides="off">` 하나로 `index.css`가 감추므로 화면마다 고칠 것이 없다.
 */
export type Guides = "on" | "off";

/** 화면 안내의 "모든 화면에서 숨기기"와 사용자 메뉴가 같은 상태를 본다. */
const listeners = new Set<() => void>();

export function readGuides(): Guides {
  return readPref("guides") === "off" ? "off" : "on";
}

/** 그리기 전에도 부른다(첫 화면에 띠가 보였다 사라지지 않게). */
export function applyGuides(guides: Guides) {
  if (guides === "off") {
    document.documentElement.dataset.guides = "off";
  } else {
    delete document.documentElement.dataset.guides;
  }
  for (const listener of listeners) listener();
}

// 로그인한 사용자의 설정이 들어왔다(계획 161).
window.addEventListener(PREFS_LOADED, () => applyGuides(readGuides()));

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function setGuides(next: Guides) {
  writePref("guides", next);
  applyGuides(next);
}

export function useGuides() {
  return { guides: useSyncExternalStore(subscribe, readGuides), setGuides };
}
