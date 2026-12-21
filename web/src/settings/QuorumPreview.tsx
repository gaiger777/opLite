import { cn } from "cn";
import { ChevronDown } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";

import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { type Outcome, type QuorumInput, type Role, quorumPreview } from "@/settings/quorumModel";

const TONE: Record<Outcome, StatusTone> = {
  ok: "success",
  takeover: "info",
  manual: "warning",
  stops: "danger",
};

/** 역할마다 점의 모양(색은 상태 토큰) */
const DOT: Record<Role, string> = {
  voter: "fill-brand",
  witness: "fill-brand/50",
  learner: "fill-background stroke-brand",
  observer: "fill-muted-foreground/40",
};

const NODE_COUNTS = [1, 2, 3, 4, 5, 6, 7, 8, 9];
const R = 11;
const GAP = 34;

/**
 * 정족수 미리보기(계획 142-5): 노드 수·투표 멤버 상한·위트니스·강제 차단을 바꿔 보며 멤버의 역할(점)과 장애 경우마다의
 * 결과를 본다. 저장하지 않는다. 처음 값은 지금 클러스터.
 */
export function QuorumPreview({ initial }: { initial: QuorumInput }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [input, setInput] = useState(initial);
  const id = useId();
  const preview = quorumPreview(input);
  const change = (patch: Partial<QuorumInput>) => setInput((old) => ({ ...old, ...patch }));
  const count = (role: Role) => preview.roles.filter((r) => r === role).length;
  // 노드 2대 넘겨받기 모드에서는 투표 멤버가 주 노드, learner가 대기 노드다
  const roleName = (role: Role) =>
    preview.pair && role === "voter"
      ? "primary"
      : preview.pair && role === "learner"
        ? "standby"
        : role;
  return (
    <div data-quorum-preview className="flex flex-col gap-2 text-xs">
      <button
        type="button"
        aria-expanded={open}
        aria-controls={`${id}-body`}
        onClick={() => setOpen(!open)}
        className="inline-flex w-fit items-center gap-1 font-medium text-foreground hover:underline"
      >
        <ChevronDown
          aria-hidden
          className={cn("size-3.5 transition-transform", !open && "-rotate-90")}
        />
        {t("settingsUi.quorumPreview.title")}
      </button>
      {open && (
        <div
          id={`${id}-body`}
          role="group"
          aria-label={t("settingsUi.quorumPreview.title")}
          className="flex flex-col gap-3 rounded-lg bg-muted/50 px-3 py-2.5"
        >
          <p className="text-muted-foreground">{t("settingsUi.quorumPreview.intro")}</p>
          <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
            <div className="flex items-center gap-2">
              <Label htmlFor={`${id}-nodes`} className="text-[12.5px] font-medium">
                {t("settingsUi.quorumPreview.nodes")}
              </Label>
              <NativeSelect
                id={`${id}-nodes`}
                value={String(input.nodes)}
                onChange={(e) => change({ nodes: Number(e.target.value) })}
              >
                {NODE_COUNTS.map((n) => (
                  <NativeSelectOption key={n} value={String(n)}>
                    {n}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </div>
            <div className="flex items-center gap-2">
              <Label htmlFor={`${id}-limit`} className="text-[12.5px] font-medium">
                {t("settingsUi.voters.name")}
              </Label>
              <NativeSelect
                id={`${id}-limit`}
                value={String(input.limit)}
                onChange={(e) => change({ limit: Number(e.target.value) })}
              >
                {[3, 5].map((n) => (
                  <NativeSelectOption key={n} value={String(n)}>
                    {n}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </div>
            <div className="flex items-center gap-2">
              <Checkbox
                id={`${id}-witness`}
                checked={input.witness}
                onCheckedChange={(on) => change({ witness: on === true })}
              />
              <Label htmlFor={`${id}-witness`} className="text-[12.5px] font-medium">
                {t("settingsUi.quorumPreview.witness")}
              </Label>
            </div>
            <div className="flex items-center gap-2">
              <Checkbox
                id={`${id}-fencing`}
                checked={input.fencing}
                onCheckedChange={(on) => change({ fencing: on === true })}
              />
              <Label htmlFor={`${id}-fencing`} className="text-[12.5px] font-medium">
                {t("settingsUi.quorumPreview.fencing")}
              </Label>
            </div>
          </div>
          <svg
            role="img"
            aria-label={t("settingsUi.quorumPreview.summary", {
              voters: count("voter") + count("witness"),
              learners: count("learner"),
              observers: count("observer"),
            })}
            width={preview.roles.length * GAP}
            height={2 * R + 4}
            className="max-w-full"
          >
            {preview.roles.map((role, i) => (
              <circle
                key={i}
                data-role={role}
                cx={i * GAP + R + 2}
                cy={R + 2}
                r={role === "witness" ? R - 4 : R}
                strokeWidth={2}
                className={cn("stroke-brand", DOT[role])}
              />
            ))}
          </svg>
          <ul className="flex flex-wrap gap-x-3 gap-y-1 text-muted-foreground">
            {(["voter", "witness", "learner", "observer"] as const)
              .filter((role) => count(role) > 0)
              .map((role) => (
                <li key={role} className="inline-flex items-center gap-1">
                  <svg aria-hidden width={12} height={12}>
                    <circle
                      cx={6}
                      cy={6}
                      r={4.5}
                      strokeWidth={1.5}
                      className={cn("stroke-brand", DOT[role])}
                    />
                  </svg>
                  {t(`settingsUi.quorumPreview.role.${roleName(role)}`, { count: count(role) })}
                </li>
              ))}
          </ul>
          <ul aria-label={t("settingsUi.quorumPreview.cases")} className="flex flex-col gap-1.5">
            {preview.cases.map((c) => (
              <li key={c.id} className="flex flex-col gap-0.5">
                <span className="flex flex-wrap items-center gap-2">
                  <span className="font-medium text-foreground">
                    {t(`settingsUi.quorumPreview.case.${c.id}`)}
                  </span>
                  <StatusChip tone={TONE[c.outcome]}>
                    {t(`settingsUi.quorumPreview.outcome.${c.outcome}`)}
                  </StatusChip>
                </span>
                <span className="text-muted-foreground">
                  {t(`settingsUi.quorumPreview.why.${c.id}.${c.outcome}`)}
                </span>
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}
