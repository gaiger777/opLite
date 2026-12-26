// 설정 › 보안 점검(계획 104 §4.3): `GET /security-baseline`의 점수 고리와 실패·경고 수, 탭 "노드 / VM / 클러스터"의 표 —
// 줄마다 대상과 항목별 칩(통과·실패·경고·모름). 실패·경고 칩을 누르면 고칠 것 글과 이동 단추(잠금 모드 설정·VM 고치기·VM
// 암호화 대화상자·키 공급자·2단계 인증). 항목 이름과 고칠 것은 `check` id로 번역한다(서버는 id와 짧은 영어 detail만).
// 늦게 읽는 조각이다(문구 `securityBaseline.*`와 함께 — `security/strings.ts`).
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { components } from "@/api/schema";
import type { Vm } from "@/api/types";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Switch } from "@/components/ui/switch";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Label } from "@/components/ui/label";
import { usePermissions } from "@/auth/usePermissions";
import { AdvisoriesCard } from "@/security/AdvisoriesCard";
import { VmEncryptDialog } from "@/vms/VmEncryptDialog";

type Schemas = components["schemas"];
export type BaselineItem = Schemas["BaselineItem"];
type Result = Schemas["BaselineResult"];
type TargetKind = Schemas["TargetKind"];

export const BASELINE_KEY = ["security-baseline"] as const;

const KINDS: TargetKind[] = ["node", "vm", "cluster"];

const TONE: Record<Result, StatusTone> = {
  pass: "success",
  fail: "danger",
  warn: "warning",
  unknown: "neutral",
};

/** 대상마다 항목(서버 차례 그대로: 클러스터 → 노드 이름 순 → VM 이름 순, 대상 안은 항목 표 순서) */
export function byTarget(items: readonly BaselineItem[], kind: TargetKind) {
  const rows = new Map<string, BaselineItem[]>();
  for (const item of items) {
    if (item.target.kind === kind) {
      rows.set(item.target.name, [...(rows.get(item.target.name) ?? []), item]);
    }
  }
  return [...rows.entries()].map(([name, list]) => ({ name, items: list }));
}

/** 결과마다 수 */
export function countResults(items: readonly BaselineItem[]): Record<Result, number> {
  const counts: Record<Result, number> = { pass: 0, fail: 0, warn: 0, unknown: 0 };
  for (const item of items) {
    counts[item.result] += 1;
  }
  return counts;
}

const problem = (item: BaselineItem) => item.result === "fail" || item.result === "warn";

/** 점수 고리(0~100). 70 미만은 위험 색, 90 미만은 경고 색 */
function ScoreRing({ score }: { score: number }) {
  const { t } = useTranslation();
  const r = 34;
  const length = 2 * Math.PI * r;
  const tone = score >= 90 ? "text-success" : score >= 70 ? "text-warning" : "text-danger";
  return (
    <div
      role="img"
      aria-label={t("securityBaseline.scoreLabel", { score })}
      className="relative size-24 shrink-0"
    >
      <svg viewBox="0 0 80 80" className="size-full -rotate-90" aria-hidden>
        <circle cx="40" cy="40" r={r} fill="none" strokeWidth="8" className="stroke-muted" />
        <circle
          cx="40"
          cy="40"
          r={r}
          fill="none"
          strokeWidth="8"
          strokeLinecap="round"
          stroke="currentColor"
          className={tone}
          strokeDasharray={`${(length * score) / 100} ${length}`}
        />
      </svg>
      <span className="absolute inset-0 flex flex-col items-center justify-center">
        <span className="text-2xl leading-none font-semibold">{score}</span>
        <span className="text-[11px] text-muted-foreground">{t("securityBaseline.score")}</span>
      </span>
    </div>
  );
}

/** 실패 칩의 이동 단추: 그 항목을 고치는 화면이나 대화상자 */
function FixAction({ item, onEncrypt }: { item: BaselineItem; onEncrypt(name: string): void }) {
  const { t } = useTranslation();
  const a = (key: string) => t(`securityBaseline.action.${key}`);
  const name = encodeURIComponent(item.target.name);
  const link = (to: string, key: string) => (
    <Button asChild size="sm" variant="outline" className="self-start">
      <Link to={to}>{a(key)}</Link>
    </Button>
  );
  switch (item.check) {
    case "lockdown":
    case "ssh-root-login":
      return link("/settings#card-lockdown", "lockdown");
    case "two-factor":
      return link("/settings/security", "twoFactor");
    // API 토큰 기한(계획 122): 기한 없는 토큰은 API 토큰 화면에서 바꾸고, 정책은 관리 › 보안에서
    case "api-token-expiry":
      return link("/settings/tokens", "tokens");
    case "default-key-provider":
      return link("/settings/key-providers", "keyProviders");
    case "host-trust":
      return link("/settings#card-host-trust", "hostTrust");
    case "vm-secure-boot":
    case "vm-tpm":
    case "vm-hardened":
    case "vm-confidential":
      return link(`/vms/${name}/edit?section=security`, "vmEdit");
    case "container-nesting":
      return link(`/vms/${name}`, "vmOpen");
    case "vm-encryption":
      return (
        <Button
          type="button"
          size="sm"
          variant="outline"
          className="self-start"
          onClick={() => onEncrypt(item.target.name)}
        >
          {a("encrypt")}
        </Button>
      );
    default:
      return item.target.kind === "node" ? link(`/nodes/${name}`, "node") : null;
  }
}

/** 항목 칩 하나. 실패·경고는 눌러 고칠 것을 연다. */
function CheckChip({ item, onEncrypt }: { item: BaselineItem; onEncrypt(name: string): void }) {
  const { t } = useTranslation();
  const title = t(`securityBaseline.check.${item.check}.title`, { defaultValue: item.check });
  const result = t(`securityBaseline.result.${item.result}`);
  const chip = (
    <StatusChip tone={TONE[item.result]} title={item.detail ?? undefined}>
      {title}
    </StatusChip>
  );
  if (!problem(item)) {
    return (
      <li
        aria-label={t("securityBaseline.chipLabel", { check: title, result })}
        data-check={item.check}
      >
        {chip}
      </li>
    );
  }
  return (
    <li data-check={item.check}>
      <Popover>
        <PopoverTrigger asChild>
          <button
            type="button"
            aria-label={t("securityBaseline.chipLabel", { check: title, result })}
            className="rounded-full outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            {chip}
          </button>
        </PopoverTrigger>
        <PopoverContent align="start" className="w-80">
          <p className="font-medium">{title}</p>
          {item.detail && (
            <p className="text-xs text-muted-foreground">
              {t("securityBaseline.detail", { detail: item.detail })}
            </p>
          )}
          <p className="text-[13px]">
            <span className="sr-only">{t("securityBaseline.howToFix")}: </span>
            {t(`securityBaseline.check.${item.check}.fix`, { defaultValue: "" })}
          </p>
          <FixAction item={item} onEncrypt={onEncrypt} />
        </PopoverContent>
      </Popover>
    </li>
  );
}

function TargetName({ kind, name }: { kind: TargetKind; name: string }) {
  const { t } = useTranslation();
  if (kind === "cluster") {
    return <span className="font-medium">{t("securityBaseline.clusterName")}</span>;
  }
  return (
    <Link
      to={`/${kind === "node" ? "nodes" : "vms"}/${encodeURIComponent(name)}`}
      className="font-medium underline-offset-4 hover:underline"
    >
      {name}
    </Link>
  );
}

export function SecurityPage() {
  const { t } = useTranslation();
  const baseline = useQuery({
    queryKey: BASELINE_KEY,
    queryFn: () => call(api.GET("/security-baseline")),
    refetchInterval: 60_000,
  });
  const vms = useList("vm");
  const [tab, setTab] = useState<TargetKind | null>(null);
  const [onlyProblems, setOnlyProblems] = useState(false);
  const [encrypting, setEncrypting] = useState<Vm | null>(null);
  // 알려진 취약점(계획 143-5b)은 루트 `cluster.admin`만
  const admin = usePermissions().has("cluster.admin");

  if (!baseline.data) {
    return (
      <div className="flex flex-col gap-4">
        <PageHeader nav="/security" intro={t("securityBaseline.intro")} />
        <ListPending error={baseline.error} />
      </div>
    );
  }
  const { score, items } = baseline.data;
  const counts = countResults(items);
  // 처음 탭: 항목이 있는 첫 종류(VM만 볼 수 있는 사용자는 VM)
  const current = tab ?? KINDS.find((k) => items.some((i) => i.target.kind === k)) ?? "node";
  const onEncrypt = (name: string) =>
    setEncrypting((vms.data ?? []).find((v) => v.name === name) ?? null);

  return (
    <div className="flex flex-col gap-4">
      <PageHeader nav="/security" intro={t("securityBaseline.intro")} />
      <section className="flex flex-wrap items-center gap-5 rounded-xl bg-card p-4 ring-1 ring-border">
        <ScoreRing score={score} />
        <ul className="flex flex-wrap gap-2" aria-label={t("securityBaseline.score")}>
          {(["fail", "warn", "unknown", "pass"] as const).map((r) => (
            <li key={r}>
              <StatusChip tone={TONE[r]}>
                {t(`securityBaseline.counts.${r}`, { count: counts[r] })}
              </StatusChip>
            </li>
          ))}
        </ul>
      </section>
      <Tabs value={current} onValueChange={(v) => setTab(v as TargetKind)}>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <TabsList variant="line">
            {KINDS.map((k) => (
              <TabsTrigger key={k} value={k}>
                {t("securityBaseline.tabCount", {
                  name: t(`securityBaseline.tabs.${k}`),
                  count: byTarget(items, k).filter((row) => row.items.some(problem)).length,
                })}
              </TabsTrigger>
            ))}
          </TabsList>
          <div className="flex items-center gap-2">
            <Switch
              id="baseline-problems"
              checked={onlyProblems}
              onCheckedChange={setOnlyProblems}
            />
            <Label htmlFor="baseline-problems" className="font-normal">
              {t("securityBaseline.onlyProblems")}
            </Label>
          </div>
        </div>
        {KINDS.map((k) => {
          const all = byTarget(items, k);
          const rows = onlyProblems
            ? all
                .map((row) => ({ ...row, items: row.items.filter(problem) }))
                .filter((row) => row.items.length > 0)
            : all;
          return (
            <TabsContent key={k} value={k}>
              {rows.length === 0 ? (
                <p className="py-6 text-sm text-muted-foreground">
                  {t(
                    all.length > 0
                      ? "securityBaseline.empty.problems"
                      : `securityBaseline.empty.${k}`,
                  )}
                </p>
              ) : (
                <table className="w-full text-sm">
                  <thead>
                    <tr className="border-b text-left text-xs text-muted-foreground">
                      <th scope="col" className="w-48 py-2 pr-3 font-medium">
                        {t("securityBaseline.target")}
                      </th>
                      <th scope="col" className="py-2 font-medium">
                        {t("securityBaseline.checks")}
                      </th>
                    </tr>
                  </thead>
                  <tbody>
                    {rows.map((row) => (
                      <tr key={row.name} data-target={row.name} className="border-b align-top">
                        <th scope="row" className="py-2.5 pr-3 text-left font-normal">
                          <TargetName kind={k} name={row.name} />
                        </th>
                        <td className="py-2">
                          <ul className="flex flex-wrap gap-1.5">
                            {row.items.map((item) => (
                              <CheckChip key={item.check} item={item} onEncrypt={onEncrypt} />
                            ))}
                          </ul>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </TabsContent>
          );
        })}
      </Tabs>
      {admin && <AdvisoriesCard />}
      {encrypting && (
        <VmEncryptDialog
          vm={encrypting}
          mode="encrypt"
          onClose={() => {
            setEncrypting(null);
            void baseline.refetch();
          }}
        />
      )}
    </div>
  );
}
