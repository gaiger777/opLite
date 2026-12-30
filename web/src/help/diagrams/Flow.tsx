import { cn } from "cn";
import { ArrowRight } from "lucide-react";
import { Fragment } from "react";
import { useTranslation } from "react-i18next";

import { type Flow, type FlowId, FLOWS, type FlowTone } from "@/help/diagrams/flows";

const TONE: Record<FlowTone, string> = {
  plain: "border-border bg-card",
  brand: "border-brand bg-info-soft",
  ok: "border-success bg-success-soft",
  warn: "border-warning bg-warning-soft",
  bad: "border-danger bg-danger-soft",
};

function Arrow({ label }: { label?: string }) {
  return (
    <div
      className={cn(
        "flex shrink-0 flex-col items-center justify-center gap-0.5 text-center text-[10px] leading-tight break-keep text-muted-foreground",
        label ? "w-12" : "w-6",
      )}
    >
      {label && <span>{label}</span>}
      <ArrowRight className="size-3.5" />
    </div>
  );
}

/** 흐름 그림(계획 198): `flows.ts`의 자료를 왼쪽부터 칸 → 화살표 → 칸으로 그린다. 글은 칸 안에서 줄을 바꾼다. */
export function FlowDiagram({ id }: { id: FlowId }) {
  const { t, i18n } = useTranslation();
  const base = `helpInfo.diagram.${id}`;
  const flow: Flow = FLOWS[id];
  return (
    <div
      role="img"
      data-diagram={id}
      aria-label={t(`${base}.alt`)}
      className="flex w-full max-w-[460px] flex-col gap-2 text-foreground"
    >
      <div className="flex items-stretch">
        {flow.map((part, i) =>
          typeof part === "string" ? (
            <Arrow key={i} label={t(`${base}.${part}`)} />
          ) : (
            <Fragment key={i}>
              {i > 0 && typeof flow[i - 1] !== "string" && <Arrow />}
              <div className="flex min-w-0 flex-1 flex-col justify-center gap-1.5">
                {part.map(([box, Icon, tone = "plain"]) => (
                  <div
                    key={box}
                    className={cn(
                      "flex flex-col items-center gap-0.5 rounded-md border px-1 py-1.5 text-center break-keep",
                      TONE[tone],
                    )}
                  >
                    <Icon className="size-4 shrink-0" />
                    <span className="text-[11px] leading-tight font-medium text-balance">
                      {t(`${base}.${box}`)}
                    </span>
                    {i18n.exists(`${base}.${box}Sub`) && (
                      <span className="text-[10px] leading-tight text-balance text-muted-foreground">
                        {t(`${base}.${box}Sub`)}
                      </span>
                    )}
                  </div>
                ))}
              </div>
            </Fragment>
          ),
        )}
      </div>
      <p className="text-center text-[11px] leading-snug break-keep text-balance text-muted-foreground">
        {t(`${base}.note`)}
      </p>
    </div>
  );
}
