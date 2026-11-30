// "화면 구성" 서랍(계획 80-5, 설계 §3 `?edit`): 위젯 켜기·끄기(스위치), 순서(끌기 또는 위·아래 단추 — 키보드), 프리셋(운영자·
// 용량 계획·최소)과 기본값으로. 바꾸면 바로 홈에 보이고 저장된다(`DashboardPage`가 `{user}.home.layout`에 쓴다). 서랍은 모달이
// 아니다 — 열어 둔 채 홈을 보며 고친다(밖을 눌러도 닫히지 않고 닫기·Esc로 닫는다).
import { ArrowDown, ArrowUp, GripVertical } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";
import { Switch } from "@/components/ui/switch";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import {
  DEFAULT_LAYOUT,
  type HomeLayout,
  moveTo,
  PRESETS,
  type PresetName,
  presetLayout,
  presetOf,
  toggle,
  type WidgetId,
} from "@/dashboard/layout";

export function CustomizeDrawer({
  open,
  onClose,
  layout,
  onChange,
  unavailable,
}: {
  open: boolean;
  onClose(): void;
  layout: HomeLayout;
  onChange(layout: HomeLayout): void;
  /** 이 사용자가 볼 수 없는 위젯(클러스터 읽기 없음) */
  unavailable: ReadonlySet<WidgetId>;
}) {
  const { t } = useTranslation();
  const [dragging, setDragging] = useState<WidgetId | null>(null);
  const preset = presetOf(layout);
  const last = layout.order.length - 1;
  return (
    <Sheet open={open} modal={false} onOpenChange={(o) => !o && onClose()}>
      <SheetContent
        side="right"
        className="w-full gap-3 overflow-y-auto p-4 sm:max-w-sm"
        onInteractOutside={(e) => e.preventDefault()}
      >
        <div className="flex flex-col gap-1 pr-8">
          <SheetTitle>{t("home.customize")}</SheetTitle>
          <SheetDescription>{t("home.customizeHint")}</SheetDescription>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <ToggleGroup
            type="single"
            variant="outline"
            size="sm"
            spacing={0}
            value={preset ?? ""}
            onValueChange={(v) => v && onChange(presetLayout(v as PresetName))}
            aria-label={t("home.presets")}
          >
            {(Object.keys(PRESETS) as PresetName[]).map((p) => (
              <ToggleGroupItem key={p} value={p} className="px-2.5 text-xs">
                {t(`home.preset.${p}`)}
              </ToggleGroupItem>
            ))}
          </ToggleGroup>
          <Button variant="ghost" size="sm" onClick={() => onChange(DEFAULT_LAYOUT)}>
            {t("home.resetLayout")}
          </Button>
        </div>
        <ol aria-label={t("home.widgets")} className="flex flex-col gap-2">
          {layout.order.map((id, i) => {
            const name = t(`home.widget.${id}`);
            const off = unavailable.has(id);
            return (
              <li
                key={id}
                draggable
                data-dragging={dragging === id ? "" : undefined}
                onDragStart={(e) => {
                  setDragging(id);
                  e.dataTransfer.effectAllowed = "move";
                }}
                onDragOver={(e) => {
                  if (dragging && dragging !== id) {
                    e.preventDefault();
                    onChange(moveTo(layout, dragging, i));
                  }
                }}
                onDragEnd={() => setDragging(null)}
                className="flex items-center gap-2 rounded-lg border bg-card px-2 py-2 data-[dragging]:opacity-50"
              >
                <GripVertical
                  aria-hidden
                  className="size-4 shrink-0 cursor-grab text-muted-foreground"
                />
                <div className="flex min-w-0 flex-1 flex-col">
                  <span className="text-sm font-medium">{name}</span>
                  <span className="text-xs text-muted-foreground">
                    {off ? t("home.widgetNoAccess") : t(`home.widgetHint.${id}`)}
                  </span>
                </div>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-label={t("home.moveUp", { name })}
                  disabled={i === 0}
                  onClick={() => onChange(moveTo(layout, id, i - 1))}
                >
                  <ArrowUp aria-hidden />
                </Button>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-label={t("home.moveDown", { name })}
                  disabled={i === last}
                  onClick={() => onChange(moveTo(layout, id, i + 1))}
                >
                  <ArrowDown aria-hidden />
                </Button>
                <Switch
                  aria-label={t("home.show", { name })}
                  checked={!layout.hidden.includes(id) && !off}
                  disabled={off}
                  onCheckedChange={(on) => onChange(toggle(layout, id, on))}
                />
              </li>
            );
          })}
        </ol>
        <Button className="mt-1 self-end" onClick={onClose}>
          {t("home.done")}
        </Button>
      </SheetContent>
    </Sheet>
  );
}
