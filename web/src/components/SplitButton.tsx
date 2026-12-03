import { ChevronDown } from "lucide-react";
import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";

/** 화살표 메뉴의 항목 하나 */
export interface SplitItem {
  id: string;
  label: string;
  icon?: ReactNode;
  onSelect(): void;
}

/**
 * 화면 머리의 주 단추 + 화살표 메뉴(계획 85 진단 §3.10 — "URL에서 받기 / 올리기 / 만들기" 세 단추를 주 단추 하나로). 주 단추는
 * 가장 흔한 길이고, 나머지 길은 붙은 화살표의 메뉴에 있다. `items`가 비면 주 단추만 그린다.
 */
export function SplitButton({
  label,
  icon,
  onClick,
  items,
  disabled,
}: {
  label: string;
  icon?: ReactNode;
  onClick(): void;
  items: readonly SplitItem[];
  disabled?: boolean;
}) {
  const { t } = useTranslation();
  if (items.length === 0) {
    return (
      <Button disabled={disabled} onClick={onClick}>
        {icon}
        {label}
      </Button>
    );
  }
  return (
    <span data-slot="split-button" className="inline-flex">
      <Button disabled={disabled} className="rounded-r-none" onClick={onClick}>
        {icon}
        {label}
      </Button>
      <DropdownMenu modal={false}>
        <DropdownMenuTrigger asChild>
          <Button
            disabled={disabled}
            size="icon"
            aria-label={t("splitButton.more", { action: label })}
            className="rounded-l-none border-l border-l-primary-foreground/25"
          >
            <ChevronDown />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end" className="min-w-44">
          {items.map((item) => (
            <DropdownMenuItem key={item.id} onSelect={item.onSelect}>
              {item.icon}
              {item.label}
            </DropdownMenuItem>
          ))}
        </DropdownMenuContent>
      </DropdownMenu>
    </span>
  );
}
