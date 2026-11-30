import type { Page } from "@playwright/test";

/**
 * 왼쪽 사이드바에서 항목을 연다(계획 80 — 위 메뉴는 스크롤, 관리는 아래 고정). 창이 낮으면(Playwright 기본 1280×720 —
 * 880px 미만) 지금 화면이 아닌 묶음은 접혀 있으므로 접힌 묶음을 먼저 모두 펼친다(리뷰 1·2). `tab`을 주면 그 항목의 화면 안
 * 탭을 더 누른다. 이동 경로에도 같은 이름의 링크가 있으므로 사이드바 안에서 찾는다.
 */
export async function openItem(page: Page, item: string, tab?: string) {
  const nav = page.getByRole("navigation", { name: "Main" });
  const folded = nav.locator('button[aria-controls^="nav-list-"][aria-expanded="false"]');
  while ((await folded.count()) > 0) {
    await folded.first().click();
  }
  // 숫자가 붙은 항목은 이름 뒤에 " (울리는 경보 n개)"가 붙는다 — 이름 앞부분으로 찾는다.
  const escaped = item.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  await nav.getByRole("link", { name: new RegExp(`^${escaped}( \\(.*\\))?$`) }).click();
  if (tab) {
    await openPageTab(page, item, tab);
  }
}

/** 한 항목의 화면 안 탭(라우터 | 공인 IP 등) */
export async function openPageTab(page: Page, item: string, tab: string) {
  await page
    .getByRole("navigation", { name: `${item} pages` })
    .getByRole("link", { name: tab, exact: true })
    .click();
}
