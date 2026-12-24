// 템플릿으로 바꿀 때·이미지를 받을 때 디스크에 게스트 에이전트를 넣는 칸(계획 96-8). 모든 노드가 알 때만 보인다.
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";

const FEATURE = "guest-tools-inject";

export function GuestToolsOption({
  id,
  checked,
  onChange,
}: {
  id: string;
  checked: boolean;
  onChange(on: boolean): void;
}) {
  const { t } = useTranslation();
  const nodes = useList("node").data ?? [];
  if (nodes.length === 0 || !nodes.every((n) => (n.status.features ?? []).includes(FEATURE))) {
    return null;
  }
  return (
    <div className="flex items-start gap-2">
      <Checkbox
        id={id}
        checked={checked}
        onCheckedChange={(on) => onChange(on === true)}
        aria-describedby={`${id}-hint`}
      />
      <div className="flex flex-col gap-0.5">
        <Label htmlFor={id}>{t("templates.guestTools")}</Label>
        <p id={`${id}-hint`} className="text-xs break-keep text-muted-foreground">
          {t("templates.guestToolsHint")}
        </p>
      </div>
    </div>
  );
}
