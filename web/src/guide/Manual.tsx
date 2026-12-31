import { cn } from "cn";
import { ArrowLeft, ArrowRight, ExternalLink } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useOptionalPrincipal } from "@/auth/AuthProvider";
import { builtinPrivileges, PRIVILEGES } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { closeManual, openManual } from "@/guide/manualEntry";
import { lessonParts, pageAccess } from "@/guide/access";
import { PageLesson } from "@/guide/PageLesson";
import { CHAPTERS } from "@/guide/path";
import { HelpText } from "@/help/HelpText";
import { useMenuGate } from "@/layout/menuGate";
import { itemPresent, navOf, pageTitleKey, pageVisible } from "@/layout/nav";

/** 메뉴 이름만으로는 무엇인지 알 수 없는 화면("개요")은 그 항목의 이름으로 */
const TITLE_KEYS: Record<string, string> = { "/fleet": "nav.menu.fleet" };
/** 맨 앞 단원 "내 역할"(메뉴 화면이 아니다) */
const ROLE = "role";

interface Unit {
  /** 메뉴 화면의 주소(또는 `ROLE`) */
  to: string;
  /** 도움말 주제(`nav.ts`의 `help`) */
  help: string;
  title: string;
}

/**
 * 도움말 레이어(웹 매뉴얼): 왼쪽은 검색과 목차, 오른쪽은 고른 화면의 그림·설명·시작 단계다. 본문은 화면의 ⓘ 패널과 같은 것
 * (`PageLesson`)이라 두 벌이 없고, 사용자의 역할에 맞춘다(사용자 2026-12-31): 맨 앞에 내 역할이 할 수 있는 일, 목차에는 왼쪽 메뉴에서 열
 * 수 있는 화면만 둔다. 본문의 링크로 화면을 옮기면 닫힌다.
 */
export function Manual({ nav }: { nav: string }) {
  const { t } = useTranslation();
  const role = useOptionalPrincipal()?.role ?? "admin";
  const gate = useMenuGate();
  const perms = usePermissions();
  const [query, setQuery] = useState("");
  const chapters = [
    {
      id: ROLE,
      title: t("pageGuide.role.title"),
      units: [{ to: ROLE, help: "", title: t(`roles.${role}`) }],
    },
    ...CHAPTERS.map((c) => ({
      id: c.id,
      title: t(`pageGuide.manual.chapter.${c.id}.title`),
      units: c.units.flatMap((to): Unit[] => {
        const hit = navOf(to);
        return hit?.page &&
          pageVisible(hit.page, gate) &&
          itemPresent(hit.item, gate) &&
          !gate.hides?.(hit.item.id)
          ? [{ to, help: hit.page.help, title: t(TITLE_KEYS[to] ?? pageTitleKey(hit)) }]
          : [];
      }),
    })),
  ]
    .filter((c) => c.units.length > 0)
    .map((c, i) => (i === 0 ? c : { ...c, title: `${i}. ${c.title}` }));
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const matches = (chapter: string, u: Unit) => {
    const text = [
      chapter,
      u.title,
      ...lessonParts(pageAccess(u.help, perms).readOnly).map((p) =>
        t(`helpInfo.${u.help}.page.${p}`, { defaultValue: "" }),
      ),
    ]
      .join("\n")
      .toLowerCase();
    return words.every((w) => text.includes(w));
  };
  const found = chapters
    .map((c) => ({ ...c, units: c.units.filter((u) => matches(c.title, u)) }))
    .filter((c) => c.units.length > 0);
  const all = chapters.flatMap((c) => c.units);
  const at = Math.max(
    all.findIndex((u) => u.to === nav),
    0,
  );
  const unit = all[at];
  return (
    <Dialog open onOpenChange={(open) => !open && closeManual()}>
      <DialogContent
        size="xl"
        aria-describedby={undefined}
        className="h-[90svh] grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)] gap-0 overflow-hidden p-0"
      >
        <DialogTitle className="border-b px-5 py-3.5 pr-12 text-base">
          {t("help.title")}
        </DialogTitle>
        <div className="grid min-h-0 grid-rows-[auto_minmax(0,1fr)] md:grid-cols-[250px_minmax(0,1fr)] md:grid-rows-[minmax(0,1fr)]">
          <div className="flex min-h-0 flex-col border-b md:border-r md:border-b-0">
            <div className="p-3">
              <Input
                type="search"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                aria-label={t("pageGuide.manual.search")}
                placeholder={t("pageGuide.manual.search")}
              />
            </div>
            <nav
              aria-label={t("pageGuide.manual.contents")}
              className="flex max-h-40 min-h-0 flex-col gap-3 overflow-y-auto px-3 pb-3 md:max-h-none"
            >
              {found.map((c) => (
                <section key={c.id} aria-label={c.title}>
                  <h2 className="px-2 pb-0.5 text-xs font-semibold text-foreground">{c.title}</h2>
                  <ul>
                    {c.units.map((u) => (
                      <li key={u.to}>
                        <button
                          type="button"
                          aria-current={u === unit ? "true" : undefined}
                          onClick={() => openManual(u.to)}
                          className={cn(
                            "w-full rounded px-2 py-1 text-left text-[13px] text-muted-foreground outline-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring",
                            "aria-[current=true]:bg-info-soft aria-[current=true]:font-medium aria-[current=true]:text-foreground",
                          )}
                        >
                          {u.title}
                        </button>
                      </li>
                    ))}
                  </ul>
                </section>
              ))}
              <p role="status" className="px-2 text-[13px] text-muted-foreground empty:hidden">
                {found.length === 0 && t("pageGuide.manual.noResult", { query })}
              </p>
            </nav>
          </div>
          {unit?.to === ROLE ? (
            <RoleLesson next={all[at + 1]} />
          ) : (
            unit && (
              <Lesson
                key={unit.to}
                unit={unit}
                chapter={chapters.find((c) => c.units.includes(unit))!}
                prev={all[at - 1]}
                next={all[at + 1]}
              />
            )
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}

function Lesson({
  unit,
  chapter,
  prev,
  next,
}: {
  unit: Unit;
  chapter: { id: string; title: string };
  prev: Unit | undefined;
  next: Unit | undefined;
}) {
  const { t } = useTranslation();
  return (
    <article
      aria-labelledby="manual-title"
      // 새 탭으로 여는 것이 아니면 화면을 옮기며 닫는다.
      onClick={(e) => {
        if (!e.metaKey && !e.ctrlKey && (e.target as Element).closest("a")) closeManual();
      }}
      className="flex min-h-0 flex-col gap-5 overflow-y-auto p-5 text-sm text-muted-foreground md:px-7"
    >
      <header className="flex flex-col gap-1">
        <p className="text-xs">{chapter.title}</p>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 id="manual-title" className="text-lg font-semibold text-foreground">
            {unit.title}
          </h2>
          <Button asChild variant="outline" size="sm">
            <Link to={unit.to}>
              <ExternalLink />
              {t("pageGuide.manual.open")}
            </Link>
          </Button>
        </div>
        <p>{t(`pageGuide.manual.chapter.${chapter.id}.goal`)}</p>
      </header>
      <PageLesson help={unit.help} nav={unit.to} />
      <Turn prev={prev} next={next} />
    </article>
  );
}

/** 앞뒤 단원 */
function Turn({ prev, next }: { prev?: Unit; next: Unit | undefined }) {
  const { t } = useTranslation();
  return (
    <footer className="mt-auto flex flex-wrap justify-between gap-2 border-t pt-4">
      {prev && (
        <Button variant="ghost" onClick={() => openManual(prev.to)}>
          <ArrowLeft />
          {t("pageGuide.manual.prev", { name: prev.title })}
        </Button>
      )}
      {next && (
        <Button variant="ghost" className="ml-auto" onClick={() => openManual(next.to)}>
          {t("pageGuide.manual.next", { name: next.title })}
          <ArrowRight />
        </Button>
      )}
    </footer>
  );
}

/** 내 역할: 할 수 있는 작업과 할 수 없는 작업, 역할 말고 따로 받은 권한, 더 필요할 때 할 일 */
function RoleLesson({ next }: { next: Unit | undefined }) {
  const { t } = useTranslation();
  const role = useOptionalPrincipal()?.role ?? "admin";
  const perms = usePermissions();
  const base = builtinPrivileges(role);
  const extra = PRIVILEGES.filter((p) => !base.includes(p) && perms.anywhere(p));
  const text = role === "none" ? "pageGuide.role.none" : `roleInfo.builtin.${role}`;
  const parts = [
    { id: "can", body: t(`${text}.can`) },
    ...(extra.length > 0
      ? [
          {
            id: "extra",
            body: extra.map((p) => t(`roleInfo.privilege.${p}.name`)).join(" · "),
          },
        ]
      : []),
    { id: "cannot", body: t(`${text}.cannot`) },
    ...(role === "admin" ? [] : [{ id: "more", body: t("pageGuide.role.ask") }]),
  ];
  return (
    <article
      aria-labelledby="manual-title"
      className="flex min-h-0 flex-col gap-5 overflow-y-auto p-5 text-sm text-muted-foreground md:px-7"
    >
      <header className="flex flex-col gap-1">
        <p className="text-xs">{t("pageGuide.role.title")}</p>
        <h2 id="manual-title" className="text-lg font-semibold text-foreground">
          {t(`roles.${role}`)}
        </h2>
        <p>{t("pageGuide.role.goal")}</p>
      </header>
      {parts.map(({ id, body }) => (
        <section key={id} className="flex flex-col gap-1">
          <h3 className="text-sm font-medium text-foreground">{t(`pageGuide.role.${id}`)}</h3>
          <HelpText text={body} />
        </section>
      ))}
      <Turn next={next} />
    </article>
  );
}
