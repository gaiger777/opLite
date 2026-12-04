import { ChevronDown } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { useIsPhone } from "@/components/data-table/DataTable";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { TabsList, TabsTrigger } from "@/components/ui/tabs";

/** 휴대폰에서 탭 줄에 두는 탭의 최대 수(나머지는 "더 보기" — 계획 85-8) */
export const PHONE_TABS = 5;
/** "더 보기" 단추의 어림 폭(재기 전) */
const MORE_WIDTH = 84;

export interface DetailTab {
  id: string;
  label: string;
}

/**
 * 상세 화면(VM·노드)의 탭 줄(계획 85 틀 T2). 넓은 화면은 탭 전부. 휴대폰은 탭 줄을 옆으로 밀지 않게 **앞의 탭 5개까지 + "더 보기"
 * 메뉴** — 폭에 다 들지 않으면 그보다 적게(탭 글 폭을 한 번 재어 둔다). 지금 탭이 메뉴 쪽이면 보이는 마지막 자리에 그 탭을 둔다
 * (어느 탭에 있는지 늘 보인다). `Tabs` 안에 둔다 — 메뉴에서 고르면 `onSelect`(탭 값을 바꾸는 쪽). "더 보기"는 탭 줄(`tablist`) 밖
 * 바로 옆에 둔다(`tablist` 안에는 탭만 — axe `aria-required-children`).
 */
export function DetailTabsList({
  tabs,
  value,
  onSelect,
  triggerClassName,
}: {
  tabs: readonly DetailTab[];
  value: string;
  onSelect(id: string): void;
  triggerClassName?: string;
}) {
  const { t } = useTranslation();
  const phone = useIsPhone();
  const ref = useRef<HTMLDivElement>(null);
  // 웹 글꼴을 받기 전에 잰 폭은 틀리므로 받은 뒤 한 번 더 잰다
  const [fonts, setFonts] = useState(() => !document.fonts || document.fonts.status === "loaded");
  useEffect(() => {
    if (fonts) return;
    let live = true;
    void document.fonts.ready.then(() => live && setFonts(true));
    return () => {
      live = false;
    };
  }, [fonts]);
  const key = `${fonts}\n${tabs.map((tab) => `${tab.id}=${tab.label}`).join("\n")}`;
  // 탭마다 잰 폭(글·글꼴이 바뀌면 다시 잰다 — 그동안은 모두 그린다)
  const [sizes, setSizes] = useState<{ key: string; widths: Record<string, number> } | null>(null);
  const [room, setRoom] = useState(Number.POSITIVE_INFINITY);
  const widths = sizes?.key === key ? sizes.widths : null;

  useLayoutEffect(() => {
    if (!phone || widths || !ref.current) {
      return;
    }
    const next: Record<string, number> = {};
    for (const el of ref.current.querySelectorAll<HTMLElement>("[data-tab]")) {
      next[el.dataset.tab!] = el.offsetWidth;
    }
    setSizes({ key, widths: next });
  }, [phone, widths, key]);

  useEffect(() => {
    const holder = ref.current?.parentElement;
    if (!phone || !holder) {
      return;
    }
    const update = () => {
      const style = getComputedStyle(holder);
      setRoom(
        holder.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight) - 8,
      );
    };
    update();
    const observer = new ResizeObserver(update);
    observer.observe(holder);
    return () => observer.disconnect();
  }, [phone]);

  let shown: readonly DetailTab[] = tabs;
  // 폭을 모르면(그리기 전·시험의 jsdom) 넓다고 본다 — 탭 수 규칙만
  const fits = room > 0 ? room : Number.POSITIVE_INFINITY;
  if (phone && widths) {
    const width = (list: readonly DetailTab[]) =>
      list.reduce((sum, tab) => sum + (widths[tab.id] ?? 0), 0);
    // 앞의 k개 — 지금 탭이 그 밖이면 마지막 자리를 지금 탭으로
    const pick = (k: number) => {
      const first = tabs.slice(0, k);
      const active = tabs.find((tab) => tab.id === value);
      if (active && !first.includes(active)) {
        first[k - 1] = active;
      }
      return first;
    };
    if (tabs.length > PHONE_TABS || width(tabs) > fits) {
      let k = Math.min(PHONE_TABS, tabs.length - 1);
      while (k > 1 && width(pick(k)) + MORE_WIDTH > fits) {
        k -= 1;
      }
      shown = pick(k);
    }
  }
  const rest = tabs.filter((tab) => !shown.includes(tab));

  return (
    <div ref={ref} className="flex max-w-full min-w-0 items-center gap-1">
      <TabsList>
        {shown.map((tab) => (
          <TabsTrigger key={tab.id} value={tab.id} data-tab={tab.id} className={triggerClassName}>
            {tab.label}
          </TabsTrigger>
        ))}
      </TabsList>
      {rest.length > 0 && (
        <DropdownMenu modal={false}>
          <DropdownMenuTrigger className="inline-flex h-8 flex-none items-center gap-1 rounded-md px-2 text-sm font-medium whitespace-nowrap text-foreground/60 outline-none hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50">
            {t("tabs.more")}
            <ChevronDown aria-hidden className="size-3.5" />
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            {rest.map((tab) => (
              <DropdownMenuItem key={tab.id} onSelect={() => onSelect(tab.id)}>
                {tab.label}
              </DropdownMenuItem>
            ))}
          </DropdownMenuContent>
        </DropdownMenu>
      )}
    </div>
  );
}
