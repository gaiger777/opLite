// 보호 › 보안 패치(계획 199): 노드와 게스트 OS에 남은 보안 업데이트를 보고, 노드는 하나씩 비워 가며, VM은 스냅샷을 만든 뒤 패치한다.
// 인터넷이 없으면 패치 파일(ISO)을 쓴다. 위의 "지금 할 일"이 가장 급한 것 하나를 알린다.
import { CircleCheck, Lightbulb, ShieldCheck, Upload } from "lucide-react";
import { lazy, type ReactNode, Suspense, useState } from "react";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList, useSettings } from "@/api/live";
import type { Node, Vm } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { PageHeader } from "@/components/PageHeader";
import { ReasonButton, ReasonList } from "@/components/Reason";
import { RowActions, useOpener } from "@/components/RowActions";
import { Stamp } from "@/components/Stamp";
import { Button } from "@/components/ui/button";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { useClusterFeature } from "@/flows/feature";
import { errorMessage } from "@/i18n/errors";
import { isIso } from "@/isos/isos";
import { AdvisoriesSheet } from "@/patches/AdvisoriesSheet";
import { ComponentsTab } from "@/patches/ComponentsTab";
import { FilesTab } from "@/patches/FilesTab";
import {
  guests,
  hosts,
  isPatchFile,
  nextStep,
  OS_PATCHING,
  osLabel,
  osSlugs,
  type PatchState,
  type Report,
  reportState,
  urgent,
  total,
  vmBlock,
  vmState,
} from "@/patches/model";
import { NodePatchDialog } from "@/patches/NodePatchDialog";
import { Counts, RebootCell, StateCell } from "@/patches/parts";
import { VmPatchDialog } from "@/patches/VmPatchDialog";
import { Progress, unfinished, useUpgrades } from "@/settings/ClusterUpgradeSection";
import { trackTask } from "@/tasks/tasks";

/** ISO 업로드 카드(늦게 받는 조각 — 문구와 함께) */
const ImageCard = lazy(() => import("@/storage/create/load").then((m) => m.loadImageCard()));

const TABS = ["hosts", "guests", "components", "files"] as const;
type Tab = (typeof TABS)[number];

/** 패치가 필요하다. 마지막 확인이 실패했어도 그전에 찾은 공지가 있으면 센다(타일의 공지 수와 같은 자료다). */
const need = (r: Report | null | undefined) => r?.checked_at != null && total(r) > 0;

function Tile({ title, children, foot }: { title: string; children: ReactNode; foot: ReactNode }) {
  return (
    <section
      aria-label={title}
      className="flex min-w-0 flex-col gap-1.5 rounded-lg border bg-card p-4 text-sm"
    >
      <h2 className="text-[13px] text-muted-foreground">{title}</h2>
      <div className="font-medium break-words">{children}</div>
      <div className="text-xs break-keep text-muted-foreground">{foot}</div>
    </section>
  );
}

/** 상태마다의 수를 한 줄로 */
function Summary({
  states,
  reports,
}: {
  states: readonly PatchState[];
  reports: readonly (Report | null | undefined)[];
}) {
  const { t } = useTranslation();
  const count = (of: (s: PatchState) => boolean) => states.filter(of).length;
  const reboot = count((s) => s === "reboot");
  const failed = count((s) => s === "failed");
  const kept = states.some((s, i) => s === "failed" && need(reports[i]));
  const unknown = count((s) => s === "off" || s === "noAgent");
  const never = count((s) => s === "never");
  const blind = count((s) => s === "noAdvisories");
  const outdated = count((s) => s === "oldFile");
  return [
    t("patches.tile.need", { count: reports.filter(need).length, total: states.length }),
    reboot > 0 && t("patches.tile.reboot", { count: reboot }),
    failed > 0 && t(kept ? "patches.tile.failedKept" : "patches.tile.failed", { count: failed }),
    unknown > 0 && t("patches.tile.unknown", { count: unknown }),
    never > 0 && t("patches.tile.never", { count: never }),
    blind > 0 && t("patches.tile.noAdvisories", { count: blind }),
    outdated > 0 && t("patches.tile.oldFile", { count: outdated }),
  ]
    .filter(Boolean)
    .join(" · ");
}

/** 여러 보고의 공지 수를 더한 것(가장 많은 하나 — 같은 공지가 노드마다 있어 더하면 부풀려진다) */
function worst(reports: readonly (Report | null | undefined)[]): Report | undefined {
  return reports
    .filter((r): r is Report => r != null && r.checked_at != null)
    .sort((a, b) => urgent(b) - urgent(a) || total(b) - total(a))[0];
}

function NextStep({ nodes, vms }: { nodes: readonly Node[]; vms: readonly Vm[] }) {
  const { t } = useTranslation();
  const step = nextStep(nodes, vms);
  const states = nodes.map((n) => reportState(n.status.os_patches));
  const count =
    step === "nodes"
      ? nodes.filter((n) => need(n.status.os_patches)).length
      : step === "rebootNodes"
        ? states.filter((s) => s === "reboot").length
        : vms.filter((vm) => ["patches", "reboot"].includes(vmState(vm)) && !vmBlock(vm)).length;
  const Icon = step === "done" ? CircleCheck : Lightbulb;
  return (
    <section
      aria-label={t("patches.next.title")}
      data-next-step={step}
      className="flex items-start gap-3 rounded-lg border bg-brand-soft/40 px-4 py-3"
    >
      <Icon
        aria-hidden
        className={`mt-0.5 size-5 shrink-0 ${step === "done" ? "text-success-fg" : "text-brand-fg"}`}
      />
      <div className="flex min-w-0 flex-col gap-0.5">
        <p aria-hidden className="text-xs font-medium text-brand-fg">
          {t("patches.next.title")}
        </p>
        <p className="text-sm font-semibold">{t(`patches.next.${step}.title`, { count })}</p>
        <p className="text-[13px] break-keep text-muted-foreground">
          {t(`patches.next.${step}.text`)}
        </p>
      </div>
    </section>
  );
}

/** 마지막 확인. 패치 파일로 확인했으면 그 파일을 만든 날도 보인다(그 뒤에 나온 공지는 모른다). */
function CheckedCell({ report: r }: { report: Report | null | undefined }) {
  const { t } = useTranslation();
  if (r?.checked_at == null) return "—";
  return (
    <span className="flex flex-col">
      <Stamp time={new Date(r.checked_at * 1000)} />
      {r.source_made && (
        <span className="text-xs text-muted-foreground">
          {t("patches.sourceMade", { date: r.source_made.slice(0, 10) })}
        </span>
      )}
    </span>
  );
}

/** 노드 표와 VM 표가 함께 쓰는 칸 */
function reportColumns<T>(
  t: (key: string) => string,
  of: (row: T) => Report | null | undefined,
  state: (row: T) => PatchState,
): Column<T>[] {
  return [
    {
      id: "state",
      header: t("common.state"),
      value: state,
      cell: (r) => <StateCell state={state(r)} report={of(r)} />,
    },
    {
      id: "advisories",
      header: t("patches.col.advisories"),
      value: (r) => {
        const report = of(r);
        return report ? urgent(report) * 10_000 + total(report) : -1;
      },
      cell: (r) => <Counts report={of(r)} />,
    },
    {
      id: "reboot",
      header: t("patches.col.reboot"),
      priority: 2,
      value: (r) => (of(r)?.reboot_required ? 1 : 0),
      cell: (r) => <RebootCell report={of(r)} />,
    },
    {
      id: "os",
      header: t("patches.col.os"),
      priority: 3,
      value: (r) => of(r)?.os ?? "",
      cell: (r) => {
        const os = of(r)?.os;
        return os ? osLabel(os) : "—";
      },
    },
    {
      id: "checked",
      header: t("patches.col.checked"),
      priority: 2,
      value: (r) => of(r)?.checked_at ?? 0,
      cell: (r) => <CheckedCell report={of(r)} />,
    },
  ];
}

/** 원본을 골라 게스트를 확인한다: 게스트의 저장소, 또는 붙여 볼 패치 파일(네트워크가 없는 게스트). */
function CheckWithSource({
  vm,
  files,
  onClose,
}: {
  vm: Vm;
  files: readonly string[];
  onClose(): void;
}) {
  const { t } = useTranslation();
  const [file, setFile] = useState(files[0] ?? "");
  return (
    <FormDialog
      title={t("patches.checkFile.title", { name: vm.name })}
      description={t("patches.checkFile.text")}
      submitLabel={t("patches.check")}
      onClose={onClose}
      onSubmit={async () => {
        const task = await call(
          api.POST("/vms/{key}/os-patches/check", {
            params: { path: { key: vm.id } },
            body: file === "" ? {} : { source: file },
          }),
        );
        trackTask(task, t("tasks.op.vm-os-patch-check", { target: vm.name }));
      }}
    >
      <Field
        id="check-source"
        label={t("patches.vm.source")}
        help={files.length === 0 ? t("patches.checkFile.none") : undefined}
      >
        <NativeSelect id="check-source" value={file} onChange={(e) => setFile(e.target.value)}>
          <NativeSelectOption value="">{t("patches.vm.repositories")}</NativeSelectOption>
          {files.map((name) => (
            <NativeSelectOption key={name} value={name}>
              {name}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      </Field>
    </FormDialog>
  );
}

export function PatchesPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const old = useClusterFeature(OS_PATCHING) === "no";
  const nodeList = useList("node");
  const vmList = useList("vm");
  const volumes = useList("volume");
  const settings = useSettings();
  const upgrades = useUpgrades();
  const nodesTable = useTableState("patchNodes");
  const vmsTable = useTableState("patchVms");
  const opener = useOpener();
  const [params, setParams] = useSearchParams();
  const wanted = params.get("tab");
  // 노드를 볼 수 없는 사용자(폴더 사용자)에게는 자기 VM만 있다.
  const seesNodes = perms.reads("node");
  const tabs: readonly Tab[] = seesNodes ? TABS : ["guests"];
  const tab: Tab = tabs.find((x) => x === wanted) ?? tabs[0]!;
  const [uploading, setUploading] = useState<boolean | null>(null);
  const [patchingNodes, setPatchingNodes] = useState(false);
  const [patchingVms, setPatchingVms] = useState<string[] | null>(null);
  const [shown, setShown] = useState<{ name: string; report?: Report | null; vm?: string }>();
  const [checking, setChecking] = useState<Vm | null>(null);

  const nodes = hosts(nodeList.data ?? []);
  const vms = guests(vmList.data ?? []);
  const isos = (volumes.data ?? []).filter((v) => isIso(v) && v.status.phase === "ready");
  const files = isos.filter(isPatchFile);
  // 원본으로 고른 ISO는 이름이 달라도(배포판 DVD) 게스트에 쓸 수 있다.
  const source = settings.data?.spec.os_patches?.source;
  const sourceIso = isos.find((v) => v.id === source);
  const guestFiles =
    sourceIso && !files.some((v) => v.id === sourceIso.id) ? [sourceIso, ...files] : files;
  const admin = perms.can("write", "node");
  const canPatch = (vm: Vm) => {
    const target = objectTarget("vm", vm);
    return perms.has("vm.config", target) && perms.has("vm.power", target);
  };
  const mine = vms.filter(canPatch);
  const upgrade = upgrades.data?.find((u) => unfinished(u.status.state));
  const nodeStates = nodes.map((n) => reportState(n.status.os_patches));
  // 예약은 아직 아무것도 하지 않는다. 막는 것은 같지만 "진행 중"이라고 하지 않는다.
  const scheduled = upgrade?.status.state === "scheduled";
  const busy = scheduled ? "patches.booked" : "patches.busy";
  const nodeReason = upgrade
    ? busy
    : nodeStates.every((s) => s === "failed" || s === "never")
      ? "patches.unchecked"
      : null;
  const vmReason = mine.some((vm) => !vmBlock(vm)) ? null : "patches.noVms";
  const unreachable = nodes.some((n) => n.status.os_patches?.problem === "unreachable");

  async function check(path: "node" | "vm", id: string, name: string, source?: string) {
    const key = { params: { path: { key: id } } };
    try {
      const task =
        path === "node"
          ? await call(api.POST("/nodes/{key}/os-patches/check", key))
          : await call(
              api.POST("/vms/{key}/os-patches/check", { ...key, body: source ? { source } : {} }),
            );
      trackTask(task, t(`tasks.op.${path}-os-patch-check`, { target: name }));
    } catch (err) {
      toast.error(errorMessage(t, err));
    }
  }

  const nodeColumns: Column<Node>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (n) => n.name,
      className: "font-medium",
      cell: (n) => n.name,
    },
    ...reportColumns<Node>(
      t,
      (n) => n.status.os_patches,
      (n) => reportState(n.status.os_patches),
    ),
    {
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: (n) => (
        <RowActions
          name={n.name}
          primary={{
            id: "show",
            label: t("patches.show"),
            onSelect: (el) =>
              opener.from(el, () => setShown({ name: n.name, report: n.status.os_patches })),
          }}
          items={[
            admin && {
              id: "check",
              label: t("patches.check"),
              // 예약해 둔 동안에는 다시 확인할 수 있다(서버도 받는다).
              reason: upgrade && !scheduled ? t(busy) : null,
              onSelect: () => void check("node", n.id, n.name),
            },
          ]}
        />
      ),
    },
  ];
  const vmColumns: Column<Vm>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (vm) => vm.name,
      className: "font-medium",
      cell: (vm) => vm.name,
    },
    ...reportColumns<Vm>(t, (vm) => vm.status.os_patches, vmState),
    {
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: (vm) => {
        const block = vmBlock(vm);
        const why = block && t(`patches.block.${block}`);
        const cannotCheck = block === "off" || block === "noAgent" || block === "ft" ? why : null;
        return (
          <RowActions
            name={vm.name}
            primary={{
              id: "show",
              label: t("patches.show"),
              reason: vm.status.os_patches ? null : t("patches.state.never"),
              onSelect: (el) =>
                opener.from(el, () =>
                  setShown({ name: vm.name, report: vm.status.os_patches, vm: vm.id }),
                ),
            }}
            items={[
              canPatch(vm) && {
                id: "install",
                label: t("patches.install"),
                reason: why,
                onSelect: () => setPatchingVms([vm.id]),
              },
              canPatch(vm) && {
                id: "check",
                label: t("patches.check"),
                reason: cannotCheck,
                // 지난번에 패치 파일로 확인한 게스트(폐쇄망)는 그 파일로 다시 확인한다.
                onSelect: () => {
                  const last = vm.status.os_patches?.source;
                  void check("vm", vm.id, vm.name, isos.find((v) => v.id === last)?.name);
                },
              },
              canPatch(vm) && {
                id: "checkWith",
                label: t("patches.checkWith"),
                reason: cannotCheck,
                onSelect: () => setChecking(vm),
              },
            ]}
          />
        );
      },
    },
  ];

  const go = (next: string) =>
    setParams(
      (p) => {
        p.set("tab", next);
        return p;
      },
      { replace: true },
    );
  const reasons = "patch-actions";
  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="patches-title"
        nav="/patches"
        actions={
          !old && (
            <>
              {admin && perms.anywhere("storage.allocate") && (
                <span id="patch-upload">
                  <Button
                    variant="outline"
                    onClick={() => {
                      go("files");
                      setUploading(true);
                    }}
                  >
                    <Upload />
                    {t("patches.upload")}
                  </Button>
                </span>
              )}
              {mine.length > 0 && (
                <ReasonButton
                  variant="outline"
                  reasons={reasons}
                  reason={vmReason}
                  onClick={() =>
                    setPatchingVms(
                      mine
                        .filter((vm) => ["patches", "reboot"].includes(vmState(vm)))
                        .map((vm) => vm.id),
                    )
                  }
                >
                  {t("patches.patchVms")}
                </ReasonButton>
              )}
              {admin && (
                <ReasonButton
                  reasons={reasons}
                  reason={nodeReason}
                  onClick={() => setPatchingNodes(true)}
                >
                  {t("patches.patchNodes")}
                </ReasonButton>
              )}
            </>
          )
        }
      />
      {old ? (
        <EmptyState
          icon={ShieldCheck}
          title={t("patches.old")}
          description={t("patches.oldHint")}
        />
      ) : (
        <>
          <ReasonList
            base={reasons}
            reasons={[admin ? nodeReason : null, mine.length > 0 ? vmReason : null]}
          />
          {upgrade?.spec.packages === "os" ? (
            <section className="rounded-lg border bg-card text-sm">
              <Progress upgrade={upgrade} write={admin} />
            </section>
          ) : upgrade ? (
            <p role="status" className="rounded-lg border bg-muted/50 px-4 py-3 text-sm">
              {t(scheduled ? "patches.otherBooked" : "patches.otherUpgrade")}
            </p>
          ) : (
            nodeList.isSuccess && nodes.length > 0 && <NextStep nodes={nodes} vms={mine} />
          )}
          <div className="grid gap-3 md:grid-cols-3">
            {seesNodes && (
              <Tile
                title={t("patches.tile.hosts")}
                foot={
                  <Summary states={nodeStates} reports={nodes.map((n) => n.status.os_patches)} />
                }
              >
                <Counts report={worst(nodes.map((n) => n.status.os_patches))} />
              </Tile>
            )}
            <Tile
              title={t("patches.tile.guests")}
              foot={
                <Summary
                  states={vms.map(vmState)}
                  reports={vms.map((vm) => vm.status.os_patches)}
                />
              }
            >
              <Counts report={worst(vms.map((vm) => vm.status.os_patches))} />
            </Tile>
            {seesNodes && (
              <Tile
                title={t("patches.tile.source")}
                foot={t(
                  source
                    ? volumes.isSuccess && !sourceIso
                      ? "patches.tile.missing"
                      : "patches.tile.file"
                    : unreachable
                      ? "patches.tile.unreachable"
                      : "patches.tile.online",
                )}
              >
                {source ? (sourceIso?.name ?? "—") : t("patches.tile.repositories")}
              </Tile>
            )}
          </div>
          <Tabs value={tab} onValueChange={go}>
            <TabsList>
              {tabs.map((x) => (
                <TabsTrigger key={x} value={x}>
                  {t(`patches.tab.${x}`)}
                </TabsTrigger>
              ))}
            </TabsList>
            <TabsContent value="hosts">
              <DataTable
                id="patchNodes"
                label={t("patches.tab.hosts")}
                rows={nodes}
                columns={nodeColumns}
                rowId={(n) => n.id}
                rowName={(n) => n.name}
                query={nodeList}
                state={nodesTable}
                search={(n) => n.name}
                pageSize="fit"
                empty={t("patches.hostsEmpty")}
              />
            </TabsContent>
            <TabsContent value="guests">
              <DataTable
                id="patchVms"
                label={t("patches.tab.guests")}
                rows={vms}
                columns={vmColumns}
                rowId={(vm) => vm.id}
                rowName={(vm) => vm.name}
                query={vmList}
                state={vmsTable}
                search={(vm) => vm.name}
                pageSize="fit"
                bulk={
                  mine.length > 0
                    ? (picked, clear) => (
                        <Button
                          size="sm"
                          onClick={() => {
                            setPatchingVms(picked.map((vm) => vm.id));
                            clear();
                          }}
                        >
                          {t("patches.selected")}
                        </Button>
                      )
                    : undefined
                }
                empty={t("patches.guestsEmpty")}
                emptyState={
                  <EmptyState
                    icon={ShieldCheck}
                    title={t("patches.guestsEmpty")}
                    description={t("patches.guestsEmptyHint")}
                  />
                }
              />
            </TabsContent>
            <TabsContent value="components">
              <ComponentsTab />
            </TabsContent>
            <TabsContent value="files" className="flex flex-col gap-4">
              {uploading !== null && (
                <Suspense fallback={null}>
                  <ImageCard
                    content="iso"
                    open={uploading}
                    onOpenChange={(open) => {
                      setUploading(open);
                      if (!open) {
                        setTimeout(() =>
                          document.querySelector<HTMLElement>("#patch-upload button")?.focus(),
                        );
                      }
                    }}
                  />
                </Suspense>
              )}
              <FilesTab
                oses={osSlugs([
                  ...nodes.map((n) => n.status.os_patches),
                  ...vms.map((vm) => vm.status.os_patches),
                ])}
                isos={isos}
                source={source ?? undefined}
                write={admin}
              />
            </TabsContent>
          </Tabs>
        </>
      )}
      {patchingNodes && <NodePatchDialog onClose={() => setPatchingNodes(false)} />}
      {patchingVms && (
        <VmPatchDialog
          vms={mine}
          chosen={patchingVms}
          files={guestFiles}
          onClose={() => setPatchingVms(null)}
        />
      )}
      {checking && (
        <CheckWithSource
          vm={checking}
          files={guestFiles.map((f) => f.name)}
          onClose={() => setChecking(null)}
        />
      )}
      {shown && (
        <AdvisoriesSheet
          {...shown}
          onClose={() => {
            setShown(undefined);
            opener.back();
          }}
        />
      )}
    </div>
  );
}
