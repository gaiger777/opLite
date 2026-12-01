// 템플릿 서랍(계획 82 §6.1): 규칙 대화상자(간단 모드)와 빌더 머리에서 같이 쓴다. 고르면 템플릿 식을 웹 파서로 풀어 트리를
// 채운다. 하드웨어 템플릿은 모든 노드가 `hardware-health`를 알 때만 고를 수 있다(아니면 흐리게 + 까닭).
import { LayoutTemplate } from "lucide-react";
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { parseRule } from "@/rules/expr";
import { TEMPLATES, type RuleTemplate } from "@/rules/templates";
import { type Block, fromTerm, groupBlock, HARDWARE_HEALTH, isGroup } from "@/rules/tree";

/** 모든 노드가 하드웨어 감시(`hardware-health`)를 아는지 — 모르면 하드웨어 조건을 저장할 수 없다(409) */
export function useHardwareReady(): boolean {
  const nodes = useList("node");
  return (
    nodes.isSuccess &&
    nodes.data.length > 0 &&
    nodes.data.every((n) => (n.status.features ?? []).includes(HARDWARE_HEALTH))
  );
}

/** 템플릿의 트리(맨 위는 묶음 — 조건 하나면 감싼다)와 규칙 지속 시간 */
export function templateTree(tpl: RuleTemplate): { root: Block; forSecs: number } {
  const { condition, forSecs } = parseRule(tpl.when);
  const b = fromTerm(condition);
  return { root: isGroup(b.cond) && !b.not ? b : groupBlock("all", [b]), forSecs };
}

export function TemplateMenu({
  hwReady,
  disabled,
  onPick,
}: {
  hwReady: boolean;
  disabled?: boolean;
  onPick(tpl: RuleTemplate): void;
}) {
  const { t } = useTranslation();
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button type="button" size="sm" variant="outline" disabled={disabled}>
          <LayoutTemplate />
          {t("rules.templates.open")}
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="max-w-80">
        {TEMPLATES.map((tpl) => {
          const off = tpl.hw === true && !hwReady;
          return (
            <DropdownMenuItem
              key={tpl.id}
              disabled={off}
              className="flex-col items-start gap-0.5"
              onSelect={() => onPick(tpl)}
            >
              <span className="font-medium">{t(`rules.templates.${tpl.id}.name`)}</span>
              <span className="text-xs text-muted-foreground">
                {off ? t("rules.hwOld") : t(`rules.templates.${tpl.id}.about`)}
              </span>
            </DropdownMenuItem>
          );
        })}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
