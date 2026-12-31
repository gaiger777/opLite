// 노드나 VM의 보안 공지 서랍: 공지를 펼치면 취약점(CVE)마다 어디의 무엇이 문제이고 어떤 피해가 있는지, 어떻게 해결하는지 보인다.
import { useQuery } from "@tanstack/react-query";
import { cn } from "cn";
import { ChevronRight, ExternalLink, Search } from "lucide-react";
import { type ReactNode, useId, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import { ListPending } from "@/components/ListPending";
import { StatusChip } from "@/components/StatusChip";
import { Input } from "@/components/ui/input";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";
import { type Explained, explain, impactRank } from "@/patches/flaws";
import type { Advisory, Report } from "@/patches/model";

type Flaw = NonNullable<Advisory["flaws"]>[number];

const SEVERITY = {
  critical: "danger",
  high: "warning",
  medium: "neutral",
  low: "neutral",
  unknown: "neutral",
} as const;

/** 설치하면 재부팅해야 하는 패키지(서버 `os_patch::needs_reboot`) */
const REBOOT = /^(kernel|linux-image|glibc|libc6|systemd|dbus)/;

const SITES = [
  { site: "NVD", href: (cve: string) => `https://nvd.nist.gov/vuln/detail/${cve}` },
  {
    site: "Red Hat",
    href: (cve: string) => `https://access.redhat.com/security/cve/${cve.toLowerCase()}`,
  },
];

/** 다 담지 못한 목록의 마지막 줄 */
function More({ shown, total }: { shown: number; total: number }) {
  const { t } = useTranslation();
  return total > shown ? (
    <li className="text-muted-foreground">{t("patches.drawer.more", { count: total - shown })}</li>
  ) : null;
}

/** 취약점이 든 곳의 이름과 설명 */
function usePlace({ component, area }: Explained): { name: string; text?: string } | null {
  const { t } = useTranslation();
  if (!component) return null;
  if (area && "kernel" in area) {
    return {
      name: `${t("patches.flaw.kernel")} › ${t(`patches.flaw.area.${area.kernel}.name`)}`,
      text: t(`patches.flaw.area.${area.kernel}.text`),
    };
  }
  if (component === "kernel") {
    return { name: t("patches.flaw.kernel"), text: t("patches.flaw.kernelText") };
  }
  return {
    name: t("patches.flaw.package", { name: component }),
    text: area && t(`patches.flaw.packageText.${area.package}`),
  };
}

function Fact({ name, children }: { name: string; children: ReactNode }) {
  return (
    <>
      <dt className="text-muted-foreground">{name}</dt>
      <dd className="min-w-0 break-keep wrap-anywhere">{children}</dd>
    </>
  );
}

function FlawFacts({ summary }: { summary: string }) {
  const { t } = useTranslation();
  const about = explain(summary);
  const place = usePlace(about);
  const stated = about.impacts;
  const harm = t(`patches.flaw.kind.${about.kind}.harm`);
  return (
    <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1">
      {place && (
        <Fact name={t("patches.flaw.where")}>
          <span className="font-medium">{place.name}</span>
          {place.text && <> — {place.text}</>}
        </Fact>
      )}
      <Fact name={t("patches.flaw.what")}>{t(`patches.flaw.kind.${about.kind}.what`)}</Fact>
      <Fact name={t("patches.flaw.harm")}>
        {stated.length > 0
          ? stated.map((impact) => (
              <span key={impact} className="block">
                <span className="font-medium">{t(`patches.flaw.impact.${impact}.name`)}</span>
                {" — "}
                {t(`patches.flaw.impact.${impact}.text`)}
              </span>
            ))
          : about.kind === "unknown"
            ? harm
            : t("patches.flaw.harmGuess", { text: harm })}
      </Fact>
      <Fact name={t("patches.flaw.original")}>
        <span lang="en" className="text-muted-foreground">
          {about.text}
        </span>
      </Fact>
    </dl>
  );
}

function FlawItem({ flaw: { cve, summary } }: { flaw: Flaw }) {
  const { t } = useTranslation();
  const kind = summary ? explain(summary).kind : "unknown";
  return (
    <li className="flex flex-col gap-1.5 border-t py-3">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <span className="font-medium whitespace-nowrap">{cve}</span>
        {kind !== "unknown" && (
          <StatusChip tone="neutral">{t(`patches.flaw.kind.${kind}.name`)}</StatusChip>
        )}
        {/^CVE-\d{4}-\d+$/.test(cve) && (
          <span className="ml-auto flex gap-3">
            {SITES.map(({ site, href }) => (
              <a
                key={site}
                href={href(cve)}
                target="_blank"
                rel="noreferrer noopener"
                aria-label={t("patches.flaw.openOf", { site, cve })}
                className="inline-flex items-center gap-1 text-xs whitespace-nowrap text-brand underline-offset-4 hover:underline"
              >
                {site}
                <ExternalLink aria-hidden className="size-3" />
              </a>
            ))}
          </span>
        )}
      </div>
      {summary ? (
        <FlawFacts summary={summary} />
      ) : (
        <p className="break-keep text-muted-foreground">{t("patches.flaw.noSummary")}</p>
      )}
    </li>
  );
}

/** 같은 버전으로 고치는 패키지끼리 묶는다. */
function FixedPackages({ advisory: a }: { advisory: Advisory }) {
  const byVersion = new Map<string, string[]>();
  for (const { name, fixed } of a.packages ?? []) {
    byVersion.set(fixed, [...(byVersion.get(fixed) ?? []), name]);
  }
  return (
    <ul>
      {[...byVersion].map(([fixed, names]) => (
        <li key={fixed}>
          {names.join(", ")} → <span className="font-medium">{fixed}</span>
        </li>
      ))}
      <More shown={a.packages?.length ?? 0} total={a.packages_total ?? 0} />
    </ul>
  );
}

function AdvisoryItem({
  advisory: a,
  flaws,
  whole,
  vm,
  open,
  onToggle,
}: {
  advisory: Advisory;
  /** 보일 취약점(검색하면 맞는 것만) */
  flaws: Flaw[];
  /** 담지 못한 취약점의 수를 보인다(검색하지 않을 때) */
  whole: boolean;
  vm: boolean;
  open: boolean;
  onToggle(): void;
}) {
  const { t } = useTranslation();
  const bodyId = useId();
  const severity = a.severity ?? "unknown";
  const cves = a.cves_total ?? 0;
  const counts = [
    cves > 0 && t("patches.flaw.count", { count: cves }),
    (a.packages_total ?? 0) > 0 && t("patches.flaw.packageCount", { count: a.packages_total }),
    a.issued,
  ].filter(Boolean);
  return (
    <li className="rounded-lg border">
      <button
        type="button"
        aria-expanded={open}
        aria-controls={bodyId}
        onClick={onToggle}
        className="flex w-full min-w-0 items-start gap-2 rounded-lg p-3 text-left outline-none hover:bg-muted/50 focus-visible:ring-2 focus-visible:ring-ring"
      >
        <ChevronRight
          aria-hidden
          className={cn("mt-0.5 size-4 shrink-0 text-muted-foreground", open && "rotate-90")}
        />
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span className="font-medium break-keep wrap-anywhere">{a.title || a.id}</span>
          <span className="text-xs text-muted-foreground tabular-nums">
            {[a.title && a.id, ...counts].filter(Boolean).join(" · ")}
          </span>
        </span>
        <StatusChip tone={SEVERITY[severity]}>{t(`patches.severity.${severity}`)}</StatusChip>
      </button>
      <div id={bodyId} hidden={!open} className="px-3 pb-1">
        {open && (
          <>
            <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1 pb-3">
              <Fact name={t("patches.flaw.fix")}>
                {t(vm ? "patches.flaw.fixVms" : "patches.flaw.fixNodes")}
                {a.packages?.some((p) => REBOOT.test(p.name)) && (
                  <> {t("patches.flaw.fixReboot")}</>
                )}
              </Fact>
              <Fact name={t("patches.flaw.packages")}>
                <FixedPackages advisory={a} />
              </Fact>
            </dl>
            {cves === 0 && (
              <p className="border-t py-3 break-keep text-muted-foreground">
                {t("patches.flaw.noCves")}
              </p>
            )}
            <ul>
              {flaws.map((f) => (
                <FlawItem key={f.cve} flaw={f} />
              ))}
              {whole && <More shown={flaws.length} total={cves} />}
            </ul>
          </>
        )}
      </div>
    </li>
  );
}

/** 공지의 취약점. 설명이 있는 것과 피해가 큰 것부터 보인다. 설명을 읽지 못했으면 번호만 있다. */
function flawsOf(a: Advisory): Flaw[] {
  const all: Flaw[] = a.flaws?.length ? a.flaws : (a.cves ?? []).map((cve) => ({ cve }));
  const rank = (f: Flaw) => (f.summary ? impactRank(f.summary) : Infinity);
  return all
    .map((flaw) => ({ flaw, rank: rank(flaw) }))
    .sort((x, y) => (x.rank === y.rank ? 0 : x.rank - y.rank))
    .map(({ flaw }) => flaw);
}

function Advisories({ advisories, vm }: { advisories: Advisory[]; vm: boolean }) {
  const { t } = useTranslation();
  const [query, setQuery] = useState("");
  // 가장 심각한 공지 하나는 펼쳐 둔다.
  const [open, setOpen] = useState<ReadonlySet<string>>(() => new Set([advisories[0]!.id]));
  const items = useMemo(() => advisories.map((a) => ({ a, flaws: flawsOf(a) })), [advisories]);
  const q = query.trim().toLowerCase();
  const has = (text: string | undefined) => text?.toLowerCase().includes(q) ?? false;
  const shown = items.flatMap(({ a, flaws }) => {
    if (q === "" || has(a.id) || has(a.title) || a.packages?.some((p) => has(p.name))) {
      return [{ a, flaws }];
    }
    const found = flaws.filter((f) => has(f.cve) || has(f.summary));
    return found.length > 0 ? [{ a, flaws: found }] : [];
  });
  const toggle = (id: string) => {
    const next = new Set(open);
    if (!next.delete(id)) next.add(id);
    setOpen(next);
  };
  const cves = advisories.some((a) => (a.cves_total ?? 0) > 0);
  const read = advisories.some((a) => a.flaws?.length);
  return (
    <>
      {cves && (
        <p className="text-xs break-keep text-muted-foreground">
          {t(read ? "patches.flaw.about" : "patches.flaw.notRead")}
        </p>
      )}
      <div className="relative w-full max-w-sm">
        <Search
          aria-hidden
          className="absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground"
        />
        <Input
          type="search"
          value={query}
          aria-label={t("patches.flaw.search")}
          placeholder={t("patches.flaw.search")}
          className="pl-8"
          onChange={(e) => setQuery(e.target.value)}
        />
      </div>
      {shown.length === 0 && (
        <p role="status" className="text-muted-foreground">
          {t("patches.flaw.noMatch")}
        </p>
      )}
      <ul className="flex flex-col gap-2">
        {shown.map(({ a, flaws }) => (
          <AdvisoryItem
            key={a.id}
            advisory={a}
            flaws={flaws}
            whole={q === ""}
            vm={vm}
            open={q !== "" || open.has(a.id)}
            onToggle={() => toggle(a.id)}
          />
        ))}
      </ul>
    </>
  );
}

/** 취약점의 설명은 상태에 없어 따로 읽는다(확인한 노드가 가지고 있다). */
export function AdvisoriesSheet({
  name,
  report,
  vm,
  onClose,
}: {
  name: string;
  report?: Report | null;
  vm?: string;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const list = useQuery({
    queryKey: ["os-patches", vm ?? name, vm !== undefined, report?.checked_at],
    queryFn: () =>
      vm === undefined
        ? call(api.GET("/nodes/{key}/os-patches", { params: { path: { key: name } } }))
        : call(api.GET("/vms/{key}/os-patches", { params: { path: { key: vm } } })),
  });
  const advisories = list.data?.advisories ?? [];
  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent size="xl" className="gap-3 overflow-y-auto p-5">
        <SheetTitle>{t("patches.drawer.title", { name })}</SheetTitle>
        <SheetDescription>{t("patches.drawer.text")}</SheetDescription>
        {!list.isSuccess ? (
          <ListPending error={list.error} />
        ) : (
          <>
            {advisories.length > 0 ? (
              <Advisories advisories={advisories} vm={vm !== undefined} />
            ) : (
              !list.data.truncated && (
                <p className="text-sm text-muted-foreground">{t("patches.drawer.none")}</p>
              )
            )}
            {list.data.truncated && (
              <p className="text-xs text-muted-foreground">{t("patches.drawer.truncated")}</p>
            )}
          </>
        )}
      </SheetContent>
    </Sheet>
  );
}
