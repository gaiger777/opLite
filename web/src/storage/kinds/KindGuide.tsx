// 스토리지 종류 안내(계획 116 — 설계 §3): 세 질문(노드 수 · 공유 저장 장치 · HA)으로 고르는 추천과 종류마다의 그림·비교 표.
// 풀 화면의 "종류 안내" 보기다. 추천 종류의 [이 종류로 풀 만들기]는 풀 작성기를 그 종류로 연다(`?create=1&kind=`).
import { Check, Minus, X } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { Button } from "@/components/ui/button";
import { POOL_KINDS, type PoolKind } from "@/storage/create/pool";
import { KindPicture } from "@/storage/kinds/KindDiagram";
import { type Answers, CAPABILITIES, type Cell, recommend, TABLE } from "@/storage/kinds/kinds";
import { usePoolKindStrings } from "@/storage/kinds/strings";

function Mark({ cell, kind, cap }: { cell: Cell; kind: PoolKind; cap: string }) {
  const { t } = useTranslation();
  if (cell === "text") return <>{t(`poolKinds.cell.${kind}.${cap}`)}</>;
  const Icon = cell === "yes" ? Check : cell === "no" ? X : Minus;
  return (
    <span className="flex items-start gap-1.5">
      <Icon
        aria-hidden
        className={
          cell === "yes"
            ? "mt-0.5 size-4 shrink-0 text-success-fg"
            : cell === "no"
              ? "mt-0.5 size-4 shrink-0 text-muted-foreground"
              : "mt-0.5 size-4 shrink-0 text-warning-fg"
        }
      />
      <span>
        {t(`poolKinds.mark.${cell}`)}
        {cell === "some" && (
          <span className="block text-xs text-muted-foreground">
            {t(`poolKinds.cell.${kind}.${cap}`)}
          </span>
        )}
      </span>
    </span>
  );
}

/** 하나 고르기(라디오 묶음) */
function Question<V extends string>({
  name,
  label,
  value,
  options,
  onChange,
}: {
  name: string;
  label: string;
  value: V;
  options: readonly V[];
  onChange(v: V): void;
}) {
  const { t } = useTranslation();
  return (
    <fieldset className="flex flex-col gap-1.5">
      <legend className="mb-1 text-sm font-medium">{label}</legend>
      <div className="flex flex-wrap gap-x-4 gap-y-1">
        {options.map((o) => (
          <label key={o} className="flex items-center gap-2 text-sm">
            <input
              type="radio"
              name={name}
              value={o}
              checked={value === o}
              onChange={() => onChange(o)}
              className="accent-[var(--brand)]"
            />
            {t(`poolKinds.q.${name}.${o}`)}
          </label>
        ))}
      </div>
    </fieldset>
  );
}

export function KindGuide({ canCreate }: { canCreate: boolean }) {
  const { t } = useTranslation();
  const ready = usePoolKindStrings();
  const [a, setA] = useState<Answers>({ nodes: "two", device: "none", ha: true });
  if (!ready) return null;
  const advice = recommend(a);
  return (
    <div className="flex flex-col gap-6" data-kind-guide>
      <section
        aria-labelledby="kind-questions"
        className="flex flex-col gap-4 rounded-lg border px-4 py-3"
      >
        <h2 id="kind-questions" className="font-medium">
          {t("poolKinds.questions")}
        </h2>
        <div className="grid gap-4 md:grid-cols-3">
          <Question
            name="nodes"
            label={t("poolKinds.q.nodes.label")}
            value={a.nodes}
            options={["one", "two", "more"] as const}
            onChange={(nodes) => setA({ ...a, nodes })}
          />
          <Question
            name="device"
            label={t("poolKinds.q.device.label")}
            value={a.device}
            options={["none", "nas", "san"] as const}
            onChange={(device) => setA({ ...a, device })}
          />
          <Question
            name="ha"
            label={t("poolKinds.q.ha.label")}
            value={a.ha ? "yes" : "no"}
            options={["yes", "no"] as const}
            onChange={(v) => setA({ ...a, ha: v === "yes" })}
          />
        </div>
        <div
          data-advice={advice.kind}
          className="flex flex-wrap items-center gap-4 rounded-md bg-muted/50 px-3 py-3"
        >
          <KindPicture kind={advice.kind} className="w-64 shrink-0" />
          <div className="flex min-w-0 flex-1 flex-col gap-1 text-sm">
            <p className="font-medium">
              {t("poolKinds.advice", { kind: t(`pools.kinds.${advice.kind}`) })}
            </p>
            <p className="text-muted-foreground">{t(`poolKinds.why.${advice.reason}`)}</p>
            {advice.also.length > 0 && (
              <p className="text-xs text-muted-foreground">
                {t("poolKinds.also", {
                  kinds: advice.also.map((k) => t(`pools.kinds.${k}`)).join(", "),
                })}
              </p>
            )}
            {canCreate && (
              <div className="pt-1">
                <Button size="sm" asChild>
                  <Link to={`/storage-pools?create=1&preset=kind:${advice.kind}`}>
                    {t("poolKinds.createThis")}
                  </Link>
                </Button>
              </div>
            )}
          </div>
        </div>
      </section>
      <section aria-labelledby="kind-table" className="flex flex-col gap-3">
        <h2 id="kind-table" className="font-medium">
          {t("poolKinds.compare")}
        </h2>
        <div className="overflow-x-auto rounded-lg border">
          <table aria-labelledby="kind-table" className="w-full min-w-[720px] text-sm">
            <thead>
              <tr className="border-b">
                <th scope="col" className="px-3 py-2 text-left font-medium text-muted-foreground">
                  <span className="sr-only">{t("poolKinds.capability")}</span>
                </th>
                {POOL_KINDS.map((k) => (
                  <th key={k} scope="col" className="px-3 py-2 text-left align-bottom font-medium">
                    {/* 마우스를 올리면 위 추천 그림(w-64)과 같은 크기가 된다: 256 / 144 = 16/9 */}
                    <KindPicture
                      kind={k}
                      className="mb-1 w-36 origin-top hover:scale-[calc(16/9)] [th:last-child>&]:origin-top-right"
                    />
                    {t(`pools.kinds.${k}`)}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {CAPABILITIES.map((cap) => (
                <tr key={cap} className="border-b last:border-0">
                  <th scope="row" className="px-3 py-2 text-left align-top font-medium">
                    {t(`poolKinds.cap.${cap}`)}
                  </th>
                  {POOL_KINDS.map((k) => (
                    <td key={k} className="px-3 py-2 align-top">
                      <Mark cell={TABLE[k][cap]} kind={k} cap={cap} />
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </section>
    </div>
  );
}
