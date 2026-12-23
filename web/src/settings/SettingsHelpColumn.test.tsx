import { act, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useLocation } from "react-router";

import { closeHelp, openHelp } from "@/help/help";
import { HelpPanel } from "@/help/HelpPanel";
import { useRegisterPageTopic } from "@/help/pageTopic";
import { SettingsLayout } from "@/settings/SettingsLayout";
import { renderPage } from "@/test/render";

/** 화면 머리 대신: 보안 화면은 자세한 도움말이 있는 주제, 다른 화면은 없는 주제를 알린다 */
function FakeHeader() {
  const { pathname } = useLocation();
  useRegisterPageTopic(pathname === "/settings/security" ? "security.page" : "nothing.page");
  return null;
}

// 2026-12-23 사용자: 목차를 바꾸면 오른쪽 칸이 그 화면의 자세한 도움말로 바뀌고, 없으면 쓰는 법 한 줄
it("follows the settings page in the wide help column", async () => {
  const original = window.matchMedia;
  window.matchMedia = ((query: string) => ({
    ...original(query),
    matches: query === "(min-width: 120rem)",
  })) as typeof window.matchMedia;
  try {
    const user = userEvent.setup();
    renderPage(
      <>
        <SettingsLayout />
        <FakeHeader />
        <HelpPanel />
      </>,
      { path: "/settings/*", url: "/settings" },
    );
    const help = await screen.findByRole("complementary", { name: "Settings help" });
    expect(help).toHaveTextContent("Choose a setting to see what it does here.");
    // 앞 화면에서 연 ⓘ 도움말
    act(() => openHelp({ topic: "settings.channel", label: "Update channel help" }));
    expect(
      await within(help).findByRole("heading", { name: "Update channel help" }),
    ).toBeInTheDocument();
    // 다른 화면으로 가면 닫히고 그 화면의 도움말이 보인다
    await user.click(screen.getByRole("link", { name: "Sign-in & two-factor" }));
    expect(
      await within(help).findByRole("heading", { name: "About this page" }),
    ).toBeInTheDocument();
    expect(
      await within(help).findByText("The cluster policy for who must use two-factor sign-in."),
    ).toBeInTheDocument();
    expect(help).not.toHaveTextContent("Update channel help");
    // 도움말이 없는 화면으로 돌아가면 쓰는 법 한 줄
    await user.click(screen.getByRole("link", { name: "General" }));
    expect(
      await within(help).findByText(/^Choose a setting to see what it does here\./),
    ).toBeInTheDocument();
    expect(help).not.toHaveTextContent("two-factor sign-in.");
  } finally {
    window.matchMedia = original;
    closeHelp();
  }
});
