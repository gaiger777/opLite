import { KeyRound, Lock, Monitor, Moon, ShieldCheck, Sun, User } from "lucide-react";
import { lazy, Suspense, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";

import { useAuth, usePrincipal } from "@/auth/AuthProvider";
import { ACTION_ICONS } from "@/components/icons";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { type Language, setLanguage } from "@/i18n";
import { type Density, useDensity } from "@/lib/density";
import { type Guides, useGuides } from "@/lib/guides";
import { type Theme, useTheme } from "@/lib/theme";

/** 비밀번호 바꾸기는 열 때 받는다(사용자 메뉴는 첫 화면 묶음에 있다) */
const ChangePasswordDialog = lazy(() =>
  import("@/accounts/ChangePasswordDialog").then((m) => ({ default: m.ChangePasswordDialog })),
);

/** 이름 앞 두 글자(아바타) */
function initials(name: string) {
  return name.replace(/@.*$/, "").slice(0, 2).toUpperCase();
}

/**
 * 사용자 메뉴(밀도·언어·테마·단축키·내 토큰·2단계 인증·비밀번호·로그아웃). 768px 이상에서는 사이드바 아래 사용자 줄
 * (`sidebar`, 접은 레일이면 `rail`)이고, 그 아래 폭에서는 머리줄(`header`)이다(계획 80 §1).
 */
export function UserMenu({
  onHelp,
  place = "header",
}: {
  onHelp(): void;
  place?: "header" | "sidebar" | "rail";
}) {
  const { t } = useTranslation();
  const { logout } = useAuth();
  const me = usePrincipal();
  const navigate = useNavigate();
  const { density, setDensity } = useDensity();
  const { guides, setGuides } = useGuides();
  const [changing, setChanging] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  return (
    <>
      {/* 메뉴에서 대화상자를 열므로 모달로 두지 않는다(닫힌 메뉴가 화면 클릭을 막지 않게). */}
      <DropdownMenu modal={false}>
        <DropdownMenuTrigger asChild>
          {place === "header" ? (
            <Button
              ref={trigger}
              variant="ghost"
              aria-label={`${t("header.account")} (${me.name})`}
            >
              <User />
              <span className="hidden sm:inline">{me.name}</span>
            </Button>
          ) : (
            <button
              ref={trigger}
              type="button"
              aria-label={`${t("header.account")} (${me.name})`}
              className="flex w-full min-w-0 items-center gap-2.5 rounded-lg p-1.5 text-left outline-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring data-[state=open]:bg-muted"
            >
              <span
                aria-hidden
                className="grid size-7 shrink-0 place-items-center rounded-full bg-brand-soft text-xs font-[650] text-brand-fg"
              >
                {initials(me.name)}
              </span>
              {place === "sidebar" && (
                <span aria-hidden className="flex min-w-0 flex-col leading-tight">
                  <span className="truncate text-[13px] font-semibold text-foreground">
                    {me.name}
                  </span>
                  <span className="truncate text-[11.5px] text-muted-foreground">
                    {t(`roles.${me.role}`)}
                  </span>
                </span>
              )}
            </button>
          )}
        </DropdownMenuTrigger>
        {/* 단추 폭에 맞추면 "내 비밀번호 변경"이 두 줄로 꺾였다(사용자 2026-11-30) — 글 폭만큼 넓히되 휴대폰 화면은 넘지 않는다. */}
        <DropdownMenuContent
          align="end"
          side={place === "header" ? "bottom" : "right"}
          className="w-max max-w-[calc(100vw-1rem)] min-w-(--radix-dropdown-menu-trigger-width)"
        >
          <DropdownMenuLabel>
            {me.name} · {t(`roles.${me.role}`)}
          </DropdownMenuLabel>
          <DropdownMenuSeparator />
          <DropdownMenuLabel className="text-xs font-normal text-muted-foreground">
            {t("header.density")}
          </DropdownMenuLabel>
          <DropdownMenuRadioGroup
            aria-label={t("header.density")}
            value={density}
            onValueChange={(v) => setDensity(v as Density)}
          >
            <DropdownMenuRadioItem value="comfortable">
              {t("header.densityComfortable")}
            </DropdownMenuRadioItem>
            <DropdownMenuRadioItem value="compact">
              {t("header.densityCompact")}
            </DropdownMenuRadioItem>
          </DropdownMenuRadioGroup>
          {/* 화면 소개 띠·빈 상태 그림을 한 번에(계획 110-1) */}
          <DropdownMenuLabel className="text-xs font-normal text-muted-foreground">
            {t("header.guides")}
          </DropdownMenuLabel>
          <DropdownMenuRadioGroup
            aria-label={t("header.guides")}
            value={guides}
            onValueChange={(v) => setGuides(v as Guides)}
          >
            <DropdownMenuRadioItem value="on">{t("header.guidesOn")}</DropdownMenuRadioItem>
            <DropdownMenuRadioItem value="off">{t("header.guidesOff")}</DropdownMenuRadioItem>
          </DropdownMenuRadioGroup>
          <LanguageItems />
          <ThemeItems />
          <DropdownMenuItem onSelect={onHelp}>
            <ACTION_ICONS.shortcuts />
            {t("shortcuts.title")}
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          {/* 내 것(토큰·2단계 인증)은 관리 메뉴가 아니라 여기서 연다(계획 77). */}
          <DropdownMenuItem onSelect={() => void navigate("/settings/tokens")}>
            <KeyRound />
            {t("nav.item.tokens")}
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={() => void navigate("/settings/account")}>
            <ShieldCheck />
            {t("nav.item.account")}
          </DropdownMenuItem>
          {/* 외부 사용자(이름에 `@<영역>`)의 비밀번호는 영역의 디렉터리가 맡는다. */}
          {!me.name.includes("@") && (
            <DropdownMenuItem onSelect={() => setChanging(true)}>
              <Lock />
              {t("accounts.changePassword")}
            </DropdownMenuItem>
          )}
          <DropdownMenuItem onSelect={() => void logout()}>
            <ACTION_ICONS.logout />
            {t("header.logout")}
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      {changing && (
        <Suspense fallback={null}>
          <ChangePasswordDialog returnFocus={trigger} onClose={() => setChanging(false)} />
        </Suspense>
      )}
    </>
  );
}

/** 사용자 메뉴의 언어 고르기 */
function LanguageItems() {
  const { t, i18n } = useTranslation();
  return (
    <DropdownMenuSub>
      <DropdownMenuSubTrigger>
        <ACTION_ICONS.language />
        {t("header.language")}
      </DropdownMenuSubTrigger>
      <DropdownMenuSubContent>
        <DropdownMenuRadioGroup
          aria-label={t("header.language")}
          value={i18n.language}
          onValueChange={(v) => setLanguage(v as Language)}
        >
          <DropdownMenuRadioItem value="ko" lang="ko">
            한국어
          </DropdownMenuRadioItem>
          <DropdownMenuRadioItem value="en" lang="en">
            English
          </DropdownMenuRadioItem>
        </DropdownMenuRadioGroup>
      </DropdownMenuSubContent>
    </DropdownMenuSub>
  );
}

/** 사용자 메뉴의 테마 고르기 */
function ThemeItems() {
  const { t } = useTranslation();
  const { theme, setTheme } = useTheme();
  const Icon = theme === "dark" ? Moon : theme === "light" ? Sun : Monitor;
  return (
    <DropdownMenuSub>
      <DropdownMenuSubTrigger>
        <Icon />
        {t("header.theme")}
      </DropdownMenuSubTrigger>
      <DropdownMenuSubContent>
        <DropdownMenuRadioGroup
          aria-label={t("header.theme")}
          value={theme}
          onValueChange={(v) => setTheme(v as Theme)}
        >
          <DropdownMenuRadioItem value="system">{t("header.themeSystem")}</DropdownMenuRadioItem>
          <DropdownMenuRadioItem value="light">{t("header.themeLight")}</DropdownMenuRadioItem>
          <DropdownMenuRadioItem value="dark">{t("header.themeDark")}</DropdownMenuRadioItem>
        </DropdownMenuRadioGroup>
      </DropdownMenuSubContent>
    </DropdownMenuSub>
  );
}
