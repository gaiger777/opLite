import type { Page } from "@playwright/test";

/**
 * 왼쪽 사이드바에서 항목을 연다(계획 80 — 위 메뉴는 스크롤, 관리는 아래 고정). 창이 낮으면(Playwright 기본 1280×720 —
 * 880px 미만) 지금 화면이 아닌 묶음은 접혀 있고 한 번에 한 묶음만 열린다(다른 묶음을 열면 먼저 연 묶음이 닫힘). 그래서
 * 항목이 보일 때까지 접힌 묶음을 하나씩 펼쳐 본다(접힌 묶음은 항목을 그리지 않아 어느 묶음에 있는지 미리 알 수 없다).
 * `tab`을 주면 그 항목의 화면 안 탭을 더 누른다. 이동 경로에도 같은 이름의 링크가 있으므로 사이드바 안에서 찾는다.
 */
export async function openItem(page: Page, item: string, tab?: string) {
  const nav = page.getByRole("navigation", { name: "Main" });
  // 숫자가 붙은 항목은 이름 뒤에 " (울리는 경보 n개)"가 붙는다 — 이름 앞부분으로 찾는다.
  const escaped = item.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const link = nav.getByRole("link", { name: new RegExp(`^${escaped}( \\(.*\\))?$`) });
  const groups = nav.locator('button[aria-controls^="nav-list-"]');
  // 화면을 막 옮긴 뒤면 사이드바가 아직 없을 수 있다 — 항목이나 접기 단추가 보일 때까지 기다린다.
  await link.or(groups).first().waitFor();
  const count = await groups.count();
  for (let i = 0; i < count && !(await link.isVisible()); i += 1) {
    const group = groups.nth(i);
    if ((await group.getAttribute("aria-expanded")) === "false") {
      await group.click();
      // 펼친 목록이 그려진 뒤에 항목을 본다.
      await nav.locator(`#${await group.getAttribute("aria-controls")}`).waitFor();
    }
  }
  await link.click();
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

/** 한 화면의 보기(계획 116 — 탭 줄 아래 보기 고르기 `?tab=`: 경보의 규칙 | 보낸 알림, 사용량의 VM별 | 붙지 않은 볼륨) */
export function pageView(page: Page, view: string) {
  return page
    .getByRole("navigation", { name: "Views of this page", includeHidden: true })
    .getByRole("link", { name: view, exact: true, includeHidden: true });
}
