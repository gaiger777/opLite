import { cn } from "cn";
import { Check, ChevronRight, Plus } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate, useSearchParams } from "react-router";

import { usePermissions } from "@/auth/usePermissions";
import { PageHeader } from "@/components/PageHeader";
import { Button } from "@/components/ui/button";
import { EsxiImportDialog } from "@/imports/EsxiImportDialog";
import { DiskFlow } from "@/migrate/DiskFlow";
import type { FlowProps } from "@/migrate/flow";
import { OvaFlow } from "@/migrate/OvaFlow";
import { RemoteFlow } from "@/migrate/RemoteFlow";
import {
  type MigrateSource,
  missingPrivilege,
  SOURCE_GROUPS,
  type SourceId,
  SOURCES,
  sourceOf,
} from "@/migrate/sources";
import { WizardActions, WizardSteps } from "@/migrate/WizardSteps";
import { useRemotes } from "@/remotes/remotes";
import { useSources, type VmwareSource } from "@/vmware/api";
import { VmwareFlow } from "@/vmware/MigrationWizard";
import { SourceDialog } from "@/vmware/SourceDialog";

/** 원본마다 1단계 다음의 단계 부품(원본 표에 줄을 더하면 여기에 부품 하나) */
const FLOWS: Partial<Record<SourceId, (props: FlowProps) => React.ReactNode>> = {
  vmware: (props) => <VmwareFlow {...props} />,
  ova: (props) => <OvaFlow {...props} />,
  disk: (props) => <DiskFlow {...props} />,
  esxi: (props) => <EsxiImportDialog flow={props} onClose={() => {}} />,
  orbivisor: (props) => <RemoteFlow {...props} />,
};

/**
 * 이전 › 이전·가져오기 › 새 이전(계획 80 §5, 시안 `migrate-1440`): 1단계에서 원본 카드(가상화 플랫폼 / 파일 / Orbivisor)를
 * 고르고 오른쪽 요약에서 그 원본이 할 수 있는 일·저장된 연결을 본다. 다음부터는 원본의 단계 부품이 같은 단계 표시 아래에서
 * 잇는다. 고른 원본은 주소(`?source=`)에 둔다(옛 `/vmware-migrations/-new`가 `?source=vmware`로 온다). 늦게 읽는 조각이다.
 */
export function NewMigrationPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const navigate = useNavigate();
  const [params, setParams] = useSearchParams();
  const asked = sourceOf(params.get("source"));
  const firstUsable = SOURCES.find((s) => !s.soon && !missingPrivilege(s, perms));
  const source = asked && !asked.soon ? asked : firstUsable;
  const [flowing, setFlowing] = useState(false);
  const [index, setIndex] = useState(1);
  const [notice, setNotice] = useState<SourceId | null>(null);
  const flow = source && FLOWS[source.id];
  const blocked = source ? missingPrivilege(source, perms) : null;

  function choose(s: MigrateSource) {
    if (s.soon) {
      setNotice(s.id);
      return;
    }
    setNotice(null);
    setParams((p) => {
      p.set("source", s.id);
      return p;
    });
  }

  return (
    <div className="flex flex-col gap-5">
      <PageHeader title={t("migrations.wizard.title")} description={t("migrations.wizard.hint")} />
      <WizardSteps steps={source?.steps ?? ["source"]} current={flowing && source ? index : 0} />
      {flowing && flow ? (
        flow({ onBack: () => setFlowing(false), onStep: setIndex })
      ) : (
        <div className="grid min-w-0 gap-5 lg:grid-cols-[minmax(0,1fr)_340px]">
          <div className="flex min-w-0 flex-col gap-4">
            {SOURCE_GROUPS.map((group) => (
              <section
                key={group}
                aria-labelledby={`migrate-group-${group}`}
                className="flex flex-col gap-2"
              >
                <h2
                  id={`migrate-group-${group}`}
                  className="text-[12.5px] font-medium text-muted-foreground"
                >
                  {t(`migrations.group.${group}`)}
                </h2>
                <div
                  role="radiogroup"
                  aria-labelledby={`migrate-group-${group}`}
                  className="grid gap-3 sm:grid-cols-2 xl:grid-cols-3"
                >
                  {SOURCES.filter((s) => s.group === group).map((s) => (
                    <SourceCard
                      key={s.id}
                      source={s}
                      on={!s.soon && s.id === source?.id}
                      missing={s.soon ? null : missingPrivilege(s, perms)}
                      onChoose={() => choose(s)}
                    />
                  ))}
                </div>
              </section>
            ))}
            {notice && (
              <p
                role="status"
                className="rounded-lg border border-dashed p-3 text-sm text-muted-foreground"
              >
                {t("migrations.soon", { name: t(`migrations.source.${notice}.name`) })}
              </p>
            )}
            <WizardActions>
              <Button type="button" variant="outline" onClick={() => void navigate("/migrations")}>
                {t("common.cancel")}
              </Button>
              <Button
                type="button"
                disabled={!source || !flow || blocked !== null}
                onClick={() => {
                  setIndex(1);
                  setFlowing(true);
                }}
              >
                {t("migrations.wizard.nextTo", {
                  step: t(`migrations.step.${source?.steps[1] ?? "connect"}`),
                })}
                <ChevronRight />
              </Button>
            </WizardActions>
          </div>
          {source && <SourceSummary source={source} />}
        </div>
      )}
    </div>
  );
}

function SourceCard({
  source,
  on,
  missing,
  onChoose,
}: {
  source: MigrateSource;
  on: boolean;
  missing: string | null;
  onChoose(): void;
}) {
  const { t } = useTranslation();
  const Icon = source.icon;
  const off = source.soon || missing !== null;
  const reasonId = `migrate-${source.id}-why`;
  return (
    <button
      type="button"
      role="radio"
      aria-checked={on}
      aria-disabled={missing !== null || undefined}
      aria-describedby={`migrate-${source.id}-desc${missing ? ` ${reasonId}` : ""}`}
      onClick={missing ? undefined : onChoose}
      className={cn(
        "relative flex min-w-0 flex-col items-start gap-2 rounded-[10px] border bg-card p-4 text-left shadow-[0_1px_2px_oklch(0_0_0/6%)] transition-colors",
        "focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:outline-none",
        on && "border-brand ring-[3px] ring-brand/15",
        !on && !off && "hover:border-foreground/20",
        source.soon && "border-dashed bg-transparent shadow-none",
        missing && "cursor-not-allowed opacity-60",
      )}
    >
      <span
        aria-hidden
        className={cn(
          "absolute top-4 right-4 grid size-[18px] place-items-center rounded-full border",
          on && "border-brand",
        )}
      >
        {on && <span className="size-2.5 rounded-full bg-brand" />}
      </span>
      <span
        aria-hidden
        className={cn(
          "grid size-9 place-items-center rounded-lg bg-muted",
          source.soon && "text-muted-foreground",
        )}
      >
        <Icon className="size-[18px]" />
      </span>
      <span className={cn("pr-6 font-semibold", source.soon && "text-muted-foreground")}>
        {t(`migrations.source.${source.id}.name`)}
      </span>
      <span id={`migrate-${source.id}-desc`} className="text-[13px] text-muted-foreground">
        {t(`migrations.source.${source.id}.description`)}
      </span>
      <span className="mt-auto flex flex-wrap gap-1.5">
        {source.badges.map((b) => (
          <span
            key={b.key}
            className={cn(
              "rounded-full px-2 py-0.5 text-xs font-medium",
              b.brand ? "bg-brand-soft text-brand-fg" : "bg-muted text-muted-foreground",
            )}
          >
            {t(`migrations.badge.${b.key}`)}
          </span>
        ))}
      </span>
      {missing && (
        <span id={reasonId} className="text-xs text-muted-foreground">
          {t("migrations.noPermission", { what: missing })}
        </span>
      )}
    </button>
  );
}

/** 오른쪽 요약: 고른 원본이 할 수 있는 일, 저장된 연결(상태 점), 새 연결 */
function SourceSummary({ source }: { source: MigrateSource }) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const vmware = source.id === "vmware";
  const remote = source.id === "orbivisor";
  const sources = useSources(vmware && perms.reads("vmware-source"));
  const remotes = useRemotes(remote && perms.reads("remote"));
  const [adding, setAdding] = useState(false);
  const admin = perms.has("cluster.admin");
  const connections: { id: string; name: string; detail: string; ok: boolean | null }[] = vmware
    ? (sources.data ?? []).map((s: VmwareSource) => ({
        id: s.id,
        name: s.name,
        detail: [s.spec.host, s.status.version && `vSphere ${s.status.version}`]
          .filter(Boolean)
          .join(" · "),
        ok: s.status.error ? false : s.status.checked_at ? true : null,
      }))
    : remote
      ? (remotes.data ?? []).map((r) => ({
          id: r.id,
          name: r.name,
          detail: r.url,
          ok: r.status.error ? false : r.status.checked_at ? true : null,
        }))
      : [];

  return (
    <aside
      aria-labelledby="migrate-summary-title"
      className="flex h-fit flex-col gap-3 rounded-[10px] border bg-card p-5 shadow-[0_1px_2px_oklch(0_0_0/6%)] lg:sticky lg:top-4"
    >
      <span className="self-start rounded-full bg-brand-soft px-2 py-0.5 text-xs font-medium text-brand-fg">
        {t("migrations.summary.chosen")}
      </span>
      <div>
        <h2 id="migrate-summary-title" className="font-semibold">
          {t(`migrations.source.${source.id}.name`)}
        </h2>
        <p className="text-[13px] text-muted-foreground">
          {t(`migrations.source.${source.id}.sub`)}
        </p>
      </div>
      <ul className="flex flex-col gap-2 text-sm">
        {Array.from({ length: source.can }, (_, i) => (
          <li key={i} className="flex items-start gap-2">
            <Check aria-hidden className="mt-0.5 size-4 shrink-0 text-success" />
            {t(`migrations.source.${source.id}.can.${i}`)}
          </li>
        ))}
      </ul>
      {(vmware || remote) && (
        <div className="flex flex-col gap-2">
          <h3 className="text-[12.5px] font-medium text-muted-foreground">
            {t("migrations.summary.saved")}
          </h3>
          {connections.length === 0 ? (
            <p className="text-sm text-muted-foreground">{t("migrations.summary.none")}</p>
          ) : (
            <ul className="flex flex-col gap-2">
              {connections.map((c) => (
                <li key={c.id} className="flex items-center gap-3 rounded-lg border p-3 text-sm">
                  <span
                    aria-hidden
                    className={cn(
                      "size-2 shrink-0 rounded-full",
                      c.ok === true && "bg-success",
                      c.ok === false && "bg-danger",
                      c.ok === null && "bg-muted-foreground/40",
                    )}
                  />
                  <span className="flex min-w-0 flex-1 flex-col">
                    <span className="truncate font-medium">{c.name}</span>
                    <span className="truncate text-xs text-muted-foreground">{c.detail}</span>
                  </span>
                  <span
                    className={cn(
                      "rounded-full px-2 py-0.5 text-xs font-medium",
                      c.ok === true && "bg-success-soft text-success-fg",
                      c.ok === false && "bg-danger-soft text-danger-fg",
                      c.ok === null && "bg-muted text-muted-foreground",
                    )}
                  >
                    {t(
                      `migrations.summary.state.${c.ok === true ? "ok" : c.ok === false ? "error" : "unknown"}`,
                    )}
                  </span>
                </li>
              ))}
            </ul>
          )}
          {admin &&
            (vmware ? (
              <Button
                type="button"
                variant="outline"
                className="w-full"
                onClick={() => setAdding(true)}
              >
                <Plus />
                {t("migrations.summary.newConnection")}
              </Button>
            ) : (
              <Button variant="outline" className="w-full" asChild>
                <Link to="/remotes/-manage">
                  <Plus />
                  {t("migrations.summary.newConnection")}
                </Link>
              </Button>
            ))}
        </div>
      )}
      {adding && (
        <SourceDialog
          taken={(sources.data ?? []).map((s) => s.name)}
          onClose={() => setAdding(false)}
        />
      )}
    </aside>
  );
}
